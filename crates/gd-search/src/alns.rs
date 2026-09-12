//! Adaptive Large Neighborhood Search (ALNS) — the whole-build search
//! controller. The operators themselves (six destroys, nine repairs) live on
//! `SearchEngine` in `search.rs`; this module owns the adaptive machinery:
//! weighted roulette operator selection, segment-based rank-driven weight
//! updates, SA-style temperature acceptance, and the per-operator
//! measurement the harness reports (success rates, evals, runtimes).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::archive::FrontierMetric;

/// Why a row in the static destroy/repair matrix was not offered to a
/// controller.  These reasons describe search-domain applicability only;
/// they are not kernel or evaluator failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InapplicabilityReason {
    UnsupportedPair,
    DestroyDomainFrozen,
    NoMutableSlots,
    NoEquippedItems,
    NoSetMembers,
    NoSkillPoints,
    NoDevotions,
    NoAddons,
    NoCandidatePool,
    KernelScopeTooSmall,
    RepairDomainFrozen,
    StageNotPermitted,
    PolicyConflict,
}

impl InapplicabilityReason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::UnsupportedPair => "unsupported_pair",
            Self::DestroyDomainFrozen => "destroy_domain_frozen",
            Self::NoMutableSlots => "no_mutable_slots",
            Self::NoEquippedItems => "no_equipped_items",
            Self::NoSetMembers => "no_set_members",
            Self::NoSkillPoints => "no_skill_points",
            Self::NoDevotions => "no_devotions",
            Self::NoAddons => "no_addons",
            Self::NoCandidatePool => "no_candidate_pool",
            Self::KernelScopeTooSmall => "kernel_scope_too_small",
            Self::RepairDomainFrozen => "repair_domain_frozen",
            Self::StageNotPermitted => "stage_not_permitted",
            Self::PolicyConflict => "policy_conflict",
        }
    }
}

impl std::fmt::Display for InapplicabilityReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The explicitly bounded scope made available to a kernel gear action.
/// Keeping this separate from `KernelRepairConfig` lets applicability be
/// checked without coupling the controller to solver execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelActionScope {
    pub free_slots: BTreeSet<gd_model::items::Slot>,
    pub min_free_slots: usize,
    pub max_free_slots: usize,
    pub permitted_stages: crate::constraint_kernel::CompositionStages,
}

/// Inputs used to construct an applicable joint-action pool.  `mutable_gear`
/// and `locked_gear` are resolved by the search engine, where item names and
/// legacy lock fragments are available.  This keeps the applicability layer
/// independent of item-name semantics while still making lock state explicit.
pub struct NeighborhoodApplicabilityContext<'a> {
    pub selected_subsystems: &'a BTreeSet<gd_model::build_policy::Subsystem>,
    pub policy: Option<&'a gd_model::build_policy::CompiledBuildPolicy>,
    pub build: &'a gd_model::build_spec::Build,
    pub pools: &'a crate::search::Pools,
    pub mutable_gear: BTreeSet<gd_model::items::Slot>,
    /// Slots whose current candidate pool remains legal after applying any
    /// item-name lock fragments. This is distinct from `mutable_gear`: a
    /// locked slot can stay mutable when a same-name candidate exists.
    pub legal_gear: BTreeSet<gd_model::items::Slot>,
    pub locked_gear: BTreeSet<gd_model::items::Slot>,
    pub set_members: &'a BTreeSet<String>,
    pub kernel_scope: Option<&'a KernelActionScope>,
}

/// One matrix row and its applicability outcome.  Inapplicable rows are kept
/// for diagnostics; callers should select only `applicable` from the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionApplicability {
    pub action: NeighborhoodAction,
    pub reason: Option<InapplicabilityReason>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NeighborhoodApplicabilityReport {
    pub applicable: Vec<NeighborhoodAction>,
    pub inapplicable: Vec<ActionApplicability>,
}

impl NeighborhoodApplicabilityReport {
    pub fn all_rows(&self) -> impl Iterator<Item = ActionApplicability> + '_ {
        self.applicable
            .iter()
            .copied()
            .map(|action| ActionApplicability {
                action,
                reason: None,
            })
            .chain(self.inapplicable.iter().copied())
    }
}

/// Deterministically enumerate the static descriptor matrix and retain only
/// rows whose destroy scope, repair, policy and candidate domains can be
/// exercised by the current build.
pub fn applicable_neighborhood_actions(
    context: &NeighborhoodApplicabilityContext<'_>,
) -> NeighborhoodApplicabilityReport {
    let mut report = NeighborhoodApplicabilityReport::default();
    for destroy in DestroyKind::ALL {
        for repair in RepairKind::ALL {
            let action = NeighborhoodAction::new(destroy, repair);
            if let Some(reason) = action_inapplicability(context, action) {
                report.inapplicable.push(ActionApplicability {
                    action,
                    reason: Some(reason),
                });
            } else {
                report.applicable.push(action);
            }
        }
    }
    report
}

fn selected(
    context: &NeighborhoodApplicabilityContext<'_>,
    subsystem: gd_model::build_policy::Subsystem,
) -> bool {
    context.selected_subsystems.is_empty() || context.selected_subsystems.contains(&subsystem)
}

fn policy_domain_frozen(
    context: &NeighborhoodApplicabilityContext<'_>,
    subsystem: gd_model::build_policy::Subsystem,
) -> bool {
    let Some(policy) = context.policy else {
        return false;
    };
    match subsystem {
        gd_model::build_policy::Subsystem::Attributes => matches!(
            policy.attributes,
            gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(_)
        ),
        gd_model::build_policy::Subsystem::Devotions => policy.devotions.frozen_layout.is_some(),
        gd_model::build_policy::Subsystem::Components => {
            policy.components.frozen.len() >= gd_model::items::SLOTS.len()
        }
        gd_model::build_policy::Subsystem::Augments => {
            policy.augments.frozen.len() >= gd_model::items::SLOTS.len()
        }
        gd_model::build_policy::Subsystem::Gear => gd_model::items::SLOTS.iter().all(|slot| {
            matches!(
                policy.gear.base.get(slot),
                Some(gd_model::build_policy::CompiledSlotBase::Frozen(_))
            )
        }),
        gd_model::build_policy::Subsystem::Ascended => {
            policy.gear.ascended.len() >= gd_model::items::SLOTS.len()
        }
        // A compiled skills map may contain ordinary pins.  Pins are not a
        // frozen domain, so selected-subsystems is the authoritative gate.
        gd_model::build_policy::Subsystem::Skills => false,
    }
}

fn slot_index(slot: gd_model::items::Slot) -> usize {
    gd_model::items::SLOTS
        .iter()
        .position(|candidate| *candidate == slot)
        .expect("canonical slot")
}

fn gear_slots(context: &NeighborhoodApplicabilityContext<'_>) -> BTreeSet<gd_model::items::Slot> {
    // Locks constrain the names that may replace a piece. They do not turn
    // the slot into a frozen domain: owning repair stages may still consider
    // a same-name replacement, while destroy implementations enforce the
    // lock when they clear slots.
    context.mutable_gear.clone()
}

fn has_gear_pool(
    context: &NeighborhoodApplicabilityContext<'_>,
    slots: &BTreeSet<gd_model::items::Slot>,
) -> bool {
    !slots.is_empty()
        && slots.iter().all(|slot| {
            context.legal_gear.contains(slot) && !context.pools.items[slot_index(*slot)].is_empty()
        })
}

fn addon_slot_is_free(
    context: &NeighborhoodApplicabilityContext<'_>,
    slot: gd_model::items::Slot,
    subsystem: gd_model::build_policy::Subsystem,
) -> bool {
    let Some(policy) = context.policy else {
        return true;
    };
    match subsystem {
        gd_model::build_policy::Subsystem::Components => {
            !policy.components.frozen.contains_key(&slot)
        }
        gd_model::build_policy::Subsystem::Augments => !policy.augments.frozen.contains_key(&slot),
        _ => false,
    }
}

fn has_addon_pool(
    context: &NeighborhoodApplicabilityContext<'_>,
    subsystem: gd_model::build_policy::Subsystem,
) -> bool {
    gd_model::items::SLOTS.iter().enumerate().any(|(i, slot)| {
        if !selected(context, subsystem) {
            return false;
        }
        let pool = match subsystem {
            gd_model::build_policy::Subsystem::Components => &context.pools.components[i],
            gd_model::build_policy::Subsystem::Augments => &context.pools.augments[i],
            _ => return false,
        };
        !pool.is_empty()
            && addon_slot_is_free(context, *slot, subsystem)
            && match subsystem {
                gd_model::build_policy::Subsystem::Components => {
                    context.build.gear.component.contains_key(slot)
                }
                gd_model::build_policy::Subsystem::Augments => {
                    context.build.gear.augment.contains_key(slot)
                }
                _ => false,
            }
    })
}

fn policy_conflict(
    context: &NeighborhoodApplicabilityContext<'_>,
    slots: &BTreeSet<gd_model::items::Slot>,
) -> bool {
    let Some(policy) = context.policy else {
        return false;
    };
    slots.iter().any(|slot| {
        let Some(state) = policy.gear.base.get(slot) else {
            return false;
        };
        match state {
            // A required item is a permitted repair target, so a currently
            // different item is not itself a policy conflict.  The kernel
            // validates that target against its canonical candidate domain.
            gd_model::build_policy::CompiledSlotBase::Required(_) => false,
            gd_model::build_policy::CompiledSlotBase::Frozen(Some(path)) => context
                .build
                .gear
                .items
                .get(slot)
                .is_some_and(|current| current != path),
            gd_model::build_policy::CompiledSlotBase::Frozen(None) => {
                context.build.gear.items.contains_key(slot)
            }
            gd_model::build_policy::CompiledSlotBase::Free => false,
        }
    })
}

fn action_inapplicability(
    context: &NeighborhoodApplicabilityContext<'_>,
    action: NeighborhoodAction,
) -> Option<InapplicabilityReason> {
    if !action.is_compatible() {
        return Some(InapplicabilityReason::UnsupportedPair);
    }

    let gear_destroy = matches!(
        action.destroy,
        DestroyKind::RandomSlots | DestroyKind::ResistDeficit | DestroyKind::SetPackage
    );
    let gear_repair = matches!(
        action.repair,
        RepairKind::ConstraintFirst
            | RepairKind::SetCompletion
            | RepairKind::GearBeam
            | RepairKind::AttrsGearJoint
            | RepairKind::FarmabilityRepair
            | RepairKind::KernelGear
    );
    let skills = matches!(action.destroy, DestroyKind::SkillBranch)
        || matches!(
            action.repair,
            RepairKind::SkillsExact | RepairKind::SkillsGreedy
        );
    let devotions = matches!(action.destroy, DestroyKind::DevotionRegion)
        || matches!(action.repair, RepairKind::Devotions);
    let addons = matches!(action.destroy, DestroyKind::ComponentsAugments);

    let destroy_domain = if gear_destroy {
        Some(gd_model::build_policy::Subsystem::Gear)
    } else if skills && matches!(action.destroy, DestroyKind::SkillBranch) {
        Some(gd_model::build_policy::Subsystem::Skills)
    } else if devotions && matches!(action.destroy, DestroyKind::DevotionRegion) {
        Some(gd_model::build_policy::Subsystem::Devotions)
    } else {
        None
    };
    if let Some(domain) = destroy_domain
        && (!selected(context, domain) || policy_domain_frozen(context, domain))
    {
        return Some(InapplicabilityReason::DestroyDomainFrozen);
    }
    if addons
        && (!selected(context, gd_model::build_policy::Subsystem::Components)
            && !selected(context, gd_model::build_policy::Subsystem::Augments))
    {
        return Some(InapplicabilityReason::DestroyDomainFrozen);
    }

    let repair_domain = if gear_repair {
        Some(gd_model::build_policy::Subsystem::Gear)
    } else if matches!(
        action.repair,
        RepairKind::SkillsExact | RepairKind::SkillsGreedy
    ) {
        Some(gd_model::build_policy::Subsystem::Skills)
    } else if matches!(action.repair, RepairKind::Devotions) {
        Some(gd_model::build_policy::Subsystem::Devotions)
    } else if matches!(action.repair, RepairKind::Attributes) {
        Some(gd_model::build_policy::Subsystem::Attributes)
    } else {
        None
    };
    if let Some(domain) = repair_domain
        && (!selected(context, domain) || policy_domain_frozen(context, domain))
    {
        return Some(InapplicabilityReason::RepairDomainFrozen);
    }
    if action.repair == RepairKind::AttrsGearJoint
        && (!selected(context, gd_model::build_policy::Subsystem::Attributes)
            || policy_domain_frozen(context, gd_model::build_policy::Subsystem::Attributes))
    {
        return Some(InapplicabilityReason::RepairDomainFrozen);
    }

    let mutable_gear = gear_slots(context);
    if gear_destroy && context.build.gear.items.is_empty() {
        return Some(InapplicabilityReason::NoEquippedItems);
    }
    if (gear_destroy || gear_repair) && mutable_gear.is_empty() {
        return Some(InapplicabilityReason::NoMutableSlots);
    }
    if (action.destroy == DestroyKind::SetPackage || action.repair == RepairKind::SetCompletion)
        && context.set_members.is_empty()
    {
        return Some(InapplicabilityReason::NoSetMembers);
    }
    if skills
        && context
            .build
            .skills
            .points
            .values()
            .all(|points| *points == 0)
    {
        return Some(InapplicabilityReason::NoSkillPoints);
    }
    if devotions
        && context.build.devotions.constellations.is_empty()
        && context.build.devotions.stars.is_empty()
    {
        return Some(InapplicabilityReason::NoDevotions);
    }
    if addons && context.build.gear.component.is_empty() && context.build.gear.augment.is_empty() {
        return Some(InapplicabilityReason::NoAddons);
    }
    if addons
        && (!has_addon_pool(context, gd_model::build_policy::Subsystem::Components)
            && !has_addon_pool(context, gd_model::build_policy::Subsystem::Augments))
    {
        return Some(InapplicabilityReason::NoCandidatePool);
    }
    // Kernel actions validate their generated scope below. Do not let an
    // unrelated empty slot in the broad mutable domain make a scoped action
    // appear inapplicable.
    if (gear_destroy || gear_repair) && action.repair != RepairKind::KernelGear {
        if !has_gear_pool(context, &mutable_gear) {
            return Some(InapplicabilityReason::NoCandidatePool);
        }
        if policy_conflict(context, &mutable_gear) {
            return Some(InapplicabilityReason::PolicyConflict);
        }
    }
    if action.repair == RepairKind::KernelGear {
        let stages = action.downstream_stages();
        if stages.addons
            && !gd_model::items::SLOTS.iter().any(|slot| {
                (selected(context, gd_model::build_policy::Subsystem::Components)
                    && addon_slot_is_free(
                        context,
                        *slot,
                        gd_model::build_policy::Subsystem::Components,
                    ))
                    || (selected(context, gd_model::build_policy::Subsystem::Augments)
                        && addon_slot_is_free(
                            context,
                            *slot,
                            gd_model::build_policy::Subsystem::Augments,
                        ))
            })
        {
            return Some(InapplicabilityReason::RepairDomainFrozen);
        }
        if stages.attributes
            && (!selected(context, gd_model::build_policy::Subsystem::Attributes)
                || policy_domain_frozen(context, gd_model::build_policy::Subsystem::Attributes))
        {
            return Some(InapplicabilityReason::RepairDomainFrozen);
        }
        if stages.skills
            && (!selected(context, gd_model::build_policy::Subsystem::Skills)
                || policy_domain_frozen(context, gd_model::build_policy::Subsystem::Skills))
        {
            return Some(InapplicabilityReason::RepairDomainFrozen);
        }
        let Some(scope) = context.kernel_scope else {
            return Some(InapplicabilityReason::StageNotPermitted);
        };
        if scope.free_slots.len() < scope.min_free_slots {
            return Some(InapplicabilityReason::KernelScopeTooSmall);
        }
        if scope.free_slots.len() > scope.max_free_slots {
            return Some(InapplicabilityReason::PolicyConflict);
        }
        if scope
            .free_slots
            .iter()
            .any(|slot| !mutable_gear.contains(slot))
        {
            return Some(InapplicabilityReason::DestroyDomainFrozen);
        }
        if !has_gear_pool(context, &scope.free_slots) {
            return Some(InapplicabilityReason::NoCandidatePool);
        }
        if stages != scope.permitted_stages {
            return Some(InapplicabilityReason::StageNotPermitted);
        }
    }
    None
}

/// Opt-in bounds for the solver-backed gear repair used by the adequacy
/// study. Ordinary ALNS runs leave this absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelRepairConfig {
    pub min_free_slots: usize,
    pub max_free_slots: usize,
    pub min_base_changes: u32,
    pub max_base_changes: u32,
    pub limits: gd_constraints::SolveLimits,
    /// Selector used by the opt-in adequacy study. Adaptive preserves the
    /// ordinary ALNS roulette; the other modes are controls only.
    pub selector: KernelSelector,
    /// Fixed study cap; absent from the default search because this config is
    /// itself opt-in.
    pub max_iterations: u64,
    pub max_evaluator_requests: u64,
    /// Common cap for allocator probes in the joint-action path. The legacy
    /// kernel study does not consult this field.
    pub max_allocator_probes: u64,
    pub max_restarts: u32,
    /// Optional study-only witness. A crossing is recorded only when the
    /// accepted candidate matches these exact slot/item and stage predicates.
    pub witness: Option<KernelWitnessPredicate>,
    /// Optional deterministic study scope. Production callers leave this
    /// unset; studies use it to exercise a named repair topology.
    pub study_free_slots: Option<&'static [gd_model::items::Slot]>,
    pub study_kernel_only: bool,
    /// Replace independent destroy/repair selection with the typed
    /// compatibility matrix. `false` preserves the legacy study path.
    pub joint_actions: bool,
    /// Selector used by the compatible joint-action path. `None` keeps the
    /// legacy `KernelSelector` mapping for callers that only set the older
    /// fields.
    pub joint_selector: Option<JointActionSelector>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelWitnessPredicate {
    pub expected_slots: &'static [(gd_model::items::Slot, &'static str)],
    pub required_stages: &'static [crate::constraint_kernel::CompositionStage],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KernelSelector {
    #[default]
    Adaptive,
    Uniform,
    RoundRobin,
}

impl Default for KernelRepairConfig {
    fn default() -> Self {
        Self {
            min_free_slots: 2,
            max_free_slots: 4,
            min_base_changes: 2,
            max_base_changes: 4,
            limits: gd_constraints::SolveLimits::default(),
            selector: KernelSelector::Adaptive,
            max_iterations: 128,
            max_evaluator_requests: 2_000,
            max_allocator_probes: 20_000,
            max_restarts: 1,
            witness: None,
            study_free_slots: None,
            study_kernel_only: false,
            joint_actions: false,
            joint_selector: None,
        }
    }
}

impl KernelRepairConfig {
    pub fn validate(self) -> Result<(), &'static str> {
        if self.min_free_slots < 2 || self.max_free_slots > 4 {
            return Err("kernel ALNS free-slot bounds must be within 2..=4");
        }
        if self.min_free_slots > self.max_free_slots {
            return Err("kernel ALNS minimum free slots exceed its maximum");
        }
        if self.min_base_changes == 0 || self.min_base_changes > self.max_base_changes {
            return Err("kernel ALNS base-change bounds are invalid");
        }
        if self.min_base_changes as usize > self.max_free_slots {
            return Err("kernel ALNS minimum changes exceed its largest free scope");
        }
        if self.max_base_changes as usize > self.max_free_slots {
            return Err("kernel ALNS maximum changes exceed its largest free scope");
        }
        if self.max_iterations == 0 || self.max_restarts == 0 {
            return Err("kernel ALNS iteration and restart caps must be positive");
        }
        if self.max_evaluator_requests < 2 {
            return Err("kernel ALNS evaluator cap must allow the mandatory kernel gates");
        }
        if self.joint_actions && self.max_allocator_probes == 0 {
            return Err("joint-action allocator probe cap must be positive");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct KernelRepairStats {
    pub attempts: u64,
    pub repaired: u64,
    pub unique_repaired: u64,
    pub duplicate_repaired: u64,
    pub evaluated: u64,
    pub evaluation_reuses: u64,
    pub accepted: u64,
    pub improving: u64,
    pub new_best: u64,
    pub archive_insertions: u64,
    pub statuses: std::collections::BTreeMap<KernelRepairStatus, u64>,
    pub requested_free_slot_signatures: std::collections::BTreeMap<String, u64>,
    pub changed_slot_counts: std::collections::BTreeMap<usize, u64>,
    pub changed_slot_signatures: std::collections::BTreeMap<String, u64>,
    pub stage_traces: std::collections::BTreeMap<String, u64>,
    pub destroy_repair_attempts: std::collections::BTreeMap<String, u64>,
    pub kernel_wall_time: Duration,
    pub backend_wall_time: Duration,
    pub evaluator_wall_time: Duration,
    pub cheap_gate_wall_time: Duration,
    /// Categorized requests made by the kernel service itself, including
    /// solve, translation, and its authoritative gates.
    pub kernel_work: gd_evaluator::cache::WorkSnapshot,
    /// Categorized requests made by the post-kernel addon/attribute/skill
    /// repair and its gates.
    pub specialized_repair_work: gd_evaluator::cache::WorkSnapshot,
    /// Categorized requests made by the final candidate evaluation and
    /// report before ALNS acceptance.
    pub final_evaluation_work: gd_evaluator::cache::WorkSnapshot,
    /// Categorized requests made while finalizing a repaired candidate
    /// between specialized repair and final evaluation, such as spending
    /// unallocated skill points.
    pub finalization_work: gd_evaluator::cache::WorkSnapshot,
    pub work: gd_evaluator::cache::WorkSnapshot,
    pub chain_best_events: Vec<(u64, Duration, f32)>,
    pub first_cross_event: Option<(u64, String, String)>,
    pub frontier_cells: std::collections::BTreeSet<String>,
    pub frontier_hashes: std::collections::BTreeSet<u64>,
    pub initial_hash: Option<u64>,
    pub initial_score: Option<f32>,
    pub final_hash: Option<u64>,
    pub final_score: Option<f32>,
    pub best_hash: Option<u64>,
    pub best_score: Option<f32>,
    pub mutation_wall_time: Duration,
    pub hash_wall_time: Duration,
    pub specialized_wall_time: Duration,
    pub finalization_wall_time: Duration,
    pub archive_wall_time: Duration,
    pub controller_wall_time: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct JointRunStats {
    pub initial_hash: Option<u64>,
    pub initial_score: Option<f32>,
    pub final_hash: Option<u64>,
    pub final_score: Option<f32>,
    pub best_hash: Option<u64>,
    pub best_score: Option<f32>,
    pub frontier_cells: std::collections::BTreeSet<String>,
    pub frontier_hashes: std::collections::BTreeSet<u64>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum KernelRepairStatus {
    Repaired,
    NonGearDestroyScope,
    InsufficientMutableSlots,
    Infeasible,
    Limit,
    BackendFailure,
    InvalidBaseline,
    InvalidRequest,
    TranslationFailure,
    AuthoritativeRejection,
    SpecializedRepairFailure,
    PostRepairGateFailure,
    InsufficientChangedSlots,
}

/// The typed result of one compatible neighborhood action attempt.
///
/// This is evidence-only data.  It is deliberately separate from the
/// controller's aggregate counters so a study can inspect heterogeneous
/// action cost and movement without making action count a work proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ActionAttemptOutcome {
    Rejected,
    Accepted,
    Improved,
    NewBest,
}

/// Why an action attempt was censored before a complete candidate reached
/// the ordinary acceptance boundary. `None` means the action completed its
/// normal candidate evaluation path; a repair status keeps failure causes
/// typed instead of collapsing them into a generic failed attempt.
pub type ActionAttemptCensorReason = KernelRepairStatus;

impl KernelRepairStats {
    fn merge(&mut self, other: &Self) {
        self.attempts += other.attempts;
        self.repaired += other.repaired;
        self.unique_repaired += other.unique_repaired;
        self.duplicate_repaired += other.duplicate_repaired;
        self.evaluated += other.evaluated;
        self.evaluation_reuses += other.evaluation_reuses;
        self.accepted += other.accepted;
        self.improving += other.improving;
        self.new_best += other.new_best;
        self.archive_insertions += other.archive_insertions;
        for (name, count) in &other.statuses {
            *self.statuses.entry(*name).or_default() += count;
        }
        for (signature, uses) in &other.requested_free_slot_signatures {
            *self
                .requested_free_slot_signatures
                .entry(signature.clone())
                .or_default() += uses;
        }
        for (count, uses) in &other.changed_slot_counts {
            *self.changed_slot_counts.entry(*count).or_default() += uses;
        }
        for (signature, uses) in &other.changed_slot_signatures {
            *self
                .changed_slot_signatures
                .entry(signature.clone())
                .or_default() += uses;
        }
        for (trace, uses) in &other.stage_traces {
            *self.stage_traces.entry(trace.clone()).or_default() += uses;
        }
        for (pair, uses) in &other.destroy_repair_attempts {
            *self
                .destroy_repair_attempts
                .entry(pair.clone())
                .or_default() += uses;
        }
        self.kernel_wall_time += other.kernel_wall_time;
        self.backend_wall_time += other.backend_wall_time;
        self.evaluator_wall_time += other.evaluator_wall_time;
        self.cheap_gate_wall_time += other.cheap_gate_wall_time;
        self.kernel_work.add_assign(other.kernel_work);
        self.specialized_repair_work
            .add_assign(other.specialized_repair_work);
        self.final_evaluation_work
            .add_assign(other.final_evaluation_work);
        self.finalization_work.add_assign(other.finalization_work);
        self.work.add_assign(other.work);
        self.chain_best_events
            .extend(other.chain_best_events.iter().copied());
        self.chain_best_events.sort_by_key(|event| event.1);
        if other.first_cross_event.as_ref().is_some_and(|event| {
            self.first_cross_event
                .as_ref()
                .is_none_or(|current| event.0 < current.0)
        }) {
            self.first_cross_event = other.first_cross_event.clone();
        }
        self.frontier_cells
            .extend(other.frontier_cells.iter().cloned());
        self.frontier_hashes
            .extend(other.frontier_hashes.iter().copied());
        if self.initial_hash.is_none() {
            self.initial_hash = other.initial_hash;
            self.initial_score = other.initial_score;
        }
        self.final_hash = other.final_hash.or(self.final_hash);
        self.final_score = other.final_score.or(self.final_score);
        if other
            .best_score
            .is_some_and(|score| self.best_score.is_none_or(|old| score > old))
        {
            self.best_hash = other.best_hash;
            self.best_score = other.best_score;
        }
        self.mutation_wall_time += other.mutation_wall_time;
        self.hash_wall_time += other.hash_wall_time;
        self.specialized_wall_time += other.specialized_wall_time;
        self.finalization_wall_time += other.finalization_wall_time;
        self.archive_wall_time += other.archive_wall_time;
        self.controller_wall_time += other.controller_wall_time;
    }
}

/// The top-level search architecture. `Coordinate` is the pre- phase
/// pipeline (restarts of skills -> devotions -> attributes -> gear -> set
/// repair -> affixes -> spend); `Alns` is the destroy/repair loop with
/// adaptive operator selection; `Optimize` fixes a spec build's gear,
/// skills, devotions, and attributes exactly and searches only the addon
/// layer (components, augments, relic completion bonus). `Coordinate` stays
/// the default so existing runs and the benchmark contract are unchanged
/// unless the mode flag is passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Coordinate,
    Alns,
    Optimize,
    /// Run only the selected existing coordinate phase.
    Subsystem,
}

impl SearchMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "coordinate" => Some(Self::Coordinate),
            "alns" => Some(Self::Alns),
            "optimize" => Some(Self::Optimize),
            "subsystem" => Some(Self::Subsystem),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Coordinate => "coordinate",
            Self::Alns => "alns",
            Self::Optimize => "optimize",
            Self::Subsystem => "subsystem",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorKind {
    Destroy,
    Repair,
}

impl OperatorKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Destroy => "destroy",
            Self::Repair => "repair",
        }
    }
}

/// The destroy neighborhoods exposed by the ALNS controller.
///
/// These discriminants are deliberately explicit.  They are part of the
/// stable identity of a neighborhood action; do not renumber an existing
/// variant when adding a new operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum DestroyKind {
    RandomSlots = 1,
    ResistDeficit = 2,
    SetPackage = 3,
    SkillBranch = 4,
    DevotionRegion = 5,
    ComponentsAugments = 6,
}

impl DestroyKind {
    pub const ALL: [Self; 6] = [
        Self::RandomSlots,
        Self::ResistDeficit,
        Self::SetPackage,
        Self::SkillBranch,
        Self::DevotionRegion,
        Self::ComponentsAugments,
    ];

    pub const fn stable_id(self) -> u8 {
        self as u8
    }

    pub const fn id(self) -> u8 {
        self.stable_id()
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::RandomSlots => "random_slots",
            Self::ResistDeficit => "resist_deficit",
            Self::SetPackage => "set_package",
            Self::SkillBranch => "skill_branch",
            Self::DevotionRegion => "devotion_region",
            Self::ComponentsAugments => "components_augments",
        }
    }

    pub const fn operator_name(self) -> &'static str {
        self.name()
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// The repair neighborhoods exposed by the ALNS controller.
///
/// `KernelGear` is an opt-in composed repair.  The other variants are the
/// existing production operators and retain their independent ALNS behavior.
/// As with [`DestroyKind`], explicit discriminants are stable serialization
/// and telemetry identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum RepairKind {
    ConstraintFirst = 1,
    SetCompletion = 2,
    SkillsExact = 3,
    SkillsGreedy = 4,
    Devotions = 5,
    GearBeam = 6,
    Attributes = 7,
    Energy = 8,
    ButtonBurden = 9,
    AttrsGearJoint = 10,
    FarmabilityRepair = 11,
    KernelGear = 12,
}

impl RepairKind {
    pub const ALL: [Self; 12] = [
        Self::ConstraintFirst,
        Self::SetCompletion,
        Self::SkillsExact,
        Self::SkillsGreedy,
        Self::Devotions,
        Self::GearBeam,
        Self::Attributes,
        Self::Energy,
        Self::ButtonBurden,
        Self::AttrsGearJoint,
        Self::FarmabilityRepair,
        Self::KernelGear,
    ];

    pub const EXISTING: [Self; 11] = [
        Self::ConstraintFirst,
        Self::SetCompletion,
        Self::SkillsExact,
        Self::SkillsGreedy,
        Self::Devotions,
        Self::GearBeam,
        Self::Attributes,
        Self::Energy,
        Self::ButtonBurden,
        Self::AttrsGearJoint,
        Self::FarmabilityRepair,
    ];

    pub const fn stable_id(self) -> u8 {
        self as u8
    }

    pub const fn id(self) -> u8 {
        self.stable_id()
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::ConstraintFirst => "constraint_first",
            Self::SetCompletion => "set_completion",
            Self::SkillsExact => "skills_exact",
            Self::SkillsGreedy => "skills_greedy",
            Self::Devotions => "devotions",
            Self::GearBeam => "gear_beam",
            Self::Attributes => "attributes",
            Self::Energy => "energy",
            Self::ButtonBurden => "button_burden",
            Self::AttrsGearJoint => "attrs_gear_joint",
            Self::FarmabilityRepair => "farmability_repair",
            Self::KernelGear => "kernel_gear",
        }
    }

    pub const fn operator_name(self) -> &'static str {
        self.name()
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub const fn descriptor(self) -> NeighborhoodDescriptor {
        match self {
            Self::ConstraintFirst => NEIGHBORHOOD_COMPATIBILITY[0],
            Self::SetCompletion => NEIGHBORHOOD_COMPATIBILITY[1],
            Self::SkillsExact => NEIGHBORHOOD_COMPATIBILITY[2],
            Self::SkillsGreedy => NEIGHBORHOOD_COMPATIBILITY[3],
            Self::Devotions => NEIGHBORHOOD_COMPATIBILITY[4],
            Self::GearBeam => NEIGHBORHOOD_COMPATIBILITY[5],
            Self::Attributes => NEIGHBORHOOD_COMPATIBILITY[6],
            Self::Energy => NEIGHBORHOOD_COMPATIBILITY[7],
            Self::ButtonBurden => NEIGHBORHOOD_COMPATIBILITY[8],
            Self::AttrsGearJoint => NEIGHBORHOOD_COMPATIBILITY[9],
            Self::FarmabilityRepair => NEIGHBORHOOD_COMPATIBILITY[10],
            Self::KernelGear => NEIGHBORHOOD_COMPATIBILITY[11],
        }
    }
}

/// A typed destroy/repair pair.  The action ID is derived from the two
/// explicit operator IDs, rather than from the order of a runtime pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NeighborhoodAction {
    pub destroy: DestroyKind,
    pub repair: RepairKind,
}

impl NeighborhoodAction {
    pub const fn new(destroy: DestroyKind, repair: RepairKind) -> Self {
        Self { destroy, repair }
    }

    /// Stable, process-independent action identifier.  The high byte is the
    /// destroy ID and the low byte is the repair ID, leaving room for future
    /// operators without changing existing action identities.
    pub const fn stable_id(self) -> u16 {
        ((self.destroy.stable_id() as u16) << 8) | self.repair.stable_id() as u16
    }

    pub const fn id(self) -> u16 {
        self.stable_id()
    }

    pub const fn name(self) -> (&'static str, &'static str) {
        (self.destroy.name(), self.repair.name())
    }

    pub const fn descriptor(self) -> NeighborhoodCompatibility {
        compatibility_descriptor(self.destroy, self.repair)
    }

    pub const fn is_compatible(self) -> bool {
        self.descriptor().compatible
    }

    pub const fn downstream_stages(self) -> crate::constraint_kernel::CompositionStages {
        self.descriptor().downstream_stages
    }
}

/// Counters for one stable joint-action key.  Applicability counters are
/// recorded before selection; outcome/work counters are intentionally
/// available for the later controller without making this module select or
/// execute actions.
#[derive(Debug, Clone)]
pub struct NeighborhoodActionTelemetry {
    pub action: NeighborhoodAction,
    pub considered: u64,
    pub applicable: u64,
    pub inapplicable: BTreeMap<InapplicabilityReason, u64>,
    pub selected: u64,
    /// Reward attributed to this joint action.  This is kept on the stable
    /// action row rather than on the currently applicable pool, so an action
    /// can disappear and later return without losing its history.
    pub reward: f32,
    /// Reward under the bounded UCB scale (1.0/0.6/0.2).
    pub ucb_reward: f32,
    /// Reward accumulated since the most recent ALNS segment boundary.
    pub segment_reward: f32,
    pub attempts: u64,
    pub failed_repairs: u64,
    pub no_ops: u64,
    pub successful_repairs: u64,
    pub distinct_candidates: u64,
    pub duplicate_proposals: u64,
    pub accepted: u64,
    pub improvements: u64,
    pub new_best: u64,
    pub kernel_solves: u64,
    pub specialized_repairs: u64,
    pub evaluator_requests: u64,
    pub allocator_probes: u64,
    pub work_units: u64,
    pub wall_time: Duration,
}

impl NeighborhoodActionTelemetry {
    pub fn new(action: NeighborhoodAction) -> Self {
        Self {
            action,
            considered: 0,
            applicable: 0,
            inapplicable: BTreeMap::new(),
            selected: 0,
            reward: 0.0,
            ucb_reward: 0.0,
            segment_reward: 0.0,
            attempts: 0,
            failed_repairs: 0,
            no_ops: 0,
            successful_repairs: 0,
            distinct_candidates: 0,
            duplicate_proposals: 0,
            accepted: 0,
            improvements: 0,
            new_best: 0,
            kernel_solves: 0,
            specialized_repairs: 0,
            evaluator_requests: 0,
            allocator_probes: 0,
            work_units: 0,
            wall_time: Duration::ZERO,
        }
    }

    pub fn record_applicability(&mut self, reason: Option<InapplicabilityReason>) {
        self.considered += 1;
        match reason {
            Some(reason) => *self.inapplicable.entry(reason).or_default() += 1,
            None => self.applicable += 1,
        }
    }

    pub fn merge(&mut self, other: &Self) -> Result<(), String> {
        if self.action != other.action {
            return Err(format!(
                "cannot reconcile action {} with {}",
                self.action.stable_id(),
                other.action.stable_id()
            ));
        }
        self.considered += other.considered;
        self.applicable += other.applicable;
        for (reason, count) in &other.inapplicable {
            *self.inapplicable.entry(*reason).or_default() += count;
        }
        self.selected += other.selected;
        self.reward += other.reward;
        self.ucb_reward += other.ucb_reward;
        self.segment_reward += other.segment_reward;
        self.attempts += other.attempts;
        self.failed_repairs += other.failed_repairs;
        self.no_ops += other.no_ops;
        self.successful_repairs += other.successful_repairs;
        self.distinct_candidates += other.distinct_candidates;
        self.duplicate_proposals += other.duplicate_proposals;
        self.accepted += other.accepted;
        self.improvements += other.improvements;
        self.new_best += other.new_best;
        self.kernel_solves += other.kernel_solves;
        self.specialized_repairs += other.specialized_repairs;
        self.evaluator_requests += other.evaluator_requests;
        self.allocator_probes += other.allocator_probes;
        self.work_units += other.work_units;
        self.wall_time += other.wall_time;
        Ok(())
    }
}

/// Raw counters attributed to one named repair boundary. These are explicit
/// projections of WorkMeter, not a weighted unit or a copied snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActionStageTelemetry {
    pub calls: u64,
    pub allocator_probes: u64,
    pub full_evaluator_requests: u64,
    pub fast_evaluator_requests: u64,
    pub kernel_solve_requests: u64,
    pub wall_time: Duration,
}

/// Archive insertion accounting for one action.  Rejections include the
/// archive's ordinary duplicate/dominated/cell outcomes and insertion errors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionArchiveTelemetry {
    pub attempts: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub wall_time: Duration,
}

/// Stage-level attribution for one completed or censored compatible action.
/// The whole-action `work` field on [`ActionAttemptObservation`] remains the
/// authoritative raw total. Stage work is a named boundary slice and may
/// overlap with evaluator/cache counters by design.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActionStageBreakdown {
    pub kernel_solve: ActionStageTelemetry,
    pub attribute_repair: ActionStageTelemetry,
    pub skill_repair: ActionStageTelemetry,
    pub addon_repair: ActionStageTelemetry,
    /// Composed repair APIs currently expose one aggregate specialized span;
    /// retain it once instead of fabricating per-stage splits.
    #[serde(default)]
    pub specialized_repair_unattributed: ActionStageTelemetry,
    pub evaluator: ActionStageTelemetry,
    pub evaluator_timing: gd_evaluator::cache::TimingSnapshot,
    pub duplicate_proposals: u64,
    pub archive: ActionArchiveTelemetry,
    pub total_wall_time: Duration,
}

/// One opt-in observation of a compatible action execution.
///
/// `work` is the categorized delta between the action boundary snapshots;
/// it is intentionally not reduced to a weighted scalar.  Hashes identify
/// canonical builds and the objective values use the configured search
/// objective supplied to the engine.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionAttemptObservation {
    pub action_id: u16,
    pub outcome: ActionAttemptOutcome,
    pub censor_reason: Option<ActionAttemptCensorReason>,
    pub before_hash: u64,
    pub after_hash: Option<u64>,
    pub before_fitness: f32,
    pub after_fitness: Option<f32>,
    pub fitness_delta: Option<f32>,
    pub before_objective: f32,
    pub after_objective: Option<f32>,
    pub objective_delta: Option<f32>,
    pub work: gd_evaluator::cache::WorkSnapshot,
    pub wall_time: Duration,
    pub distinct_candidate: bool,
    pub improving: bool,
    pub accepted: bool,
    /// Explicit named stage/cache/archive attribution for this action.
    #[serde(default)]
    pub stages: ActionStageBreakdown,
}

/// Stable-keyed telemetry for an action pool.  The map is initialized from
/// the matrix in stable order, which makes reports and cross-run merges
/// independent of hash-map or operator-pool order.
#[derive(Debug, Clone, Default)]
pub struct NeighborhoodTelemetry {
    pub actions: BTreeMap<u16, NeighborhoodActionTelemetry>,
    /// Lazily allocated because per-attempt observations are only needed by
    /// opt-in evidence studies, not by normal search or aggregate telemetry.
    pub attempt_observations: Option<Vec<ActionAttemptObservation>>,
}

impl NeighborhoodTelemetry {
    /// Enable the detailed per-attempt evidence stream for this controller.
    pub fn enable_attempt_observations(&mut self) {
        self.attempt_observations.get_or_insert_with(Vec::new);
    }

    pub fn record_attempt_observation(&mut self, observation: ActionAttemptObservation) {
        if let Some(observations) = self.attempt_observations.as_mut() {
            observations.push(observation);
        }
    }

    pub fn from_report(report: &NeighborhoodApplicabilityReport) -> Self {
        let mut telemetry = Self::default();
        for row in report.all_rows() {
            let entry = telemetry
                .actions
                .entry(row.action.stable_id())
                .or_insert_with(|| NeighborhoodActionTelemetry::new(row.action));
            entry.record_applicability(row.reason);
        }
        telemetry
    }

    pub fn record_applicability(
        &mut self,
        action: NeighborhoodAction,
        reason: Option<InapplicabilityReason>,
    ) {
        self.actions
            .entry(action.stable_id())
            .or_insert_with(|| NeighborhoodActionTelemetry::new(action))
            .record_applicability(reason);
    }

    pub fn action_mut(&mut self, action: NeighborhoodAction) -> &mut NeighborhoodActionTelemetry {
        self.actions
            .entry(action.stable_id())
            .or_insert_with(|| NeighborhoodActionTelemetry::new(action))
    }

    pub fn merge(&mut self, other: &Self) -> Result<(), String> {
        for (key, row) in &other.actions {
            if *key != row.action.stable_id() {
                return Err(format!("telemetry key mismatch for action {key}"));
            }
            self.actions
                .entry(*key)
                .or_insert_with(|| NeighborhoodActionTelemetry::new(row.action))
                .merge(row)?;
        }
        if let Some(observations) = &other.attempt_observations {
            self.attempt_observations
                .get_or_insert_with(Vec::new)
                .extend(observations.iter().copied());
        }
        Ok(())
    }

    pub fn reconcile(&mut self, other: &Self) -> Result<(), String> {
        self.merge(other)
    }
}

/// Conservative compatibility metadata for a typed neighborhood action.
///
/// Existing operators remain pairable with every existing destroy.  The
/// solver-backed `kernel_gear` repair is deliberately restricted to the three
/// gear destroy scopes that provide a meaningful mutable base-gear domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeighborhoodCompatibility {
    pub destroy: DestroyKind,
    pub repair: RepairKind,
    pub compatible: bool,
    /// Specialized stages authorized after a provisional kernel assignment.
    /// Non-composed actions have an empty mask.
    pub downstream_stages: crate::constraint_kernel::CompositionStages,
}

/// One row in [`NEIGHBORHOOD_COMPATIBILITY`].  The row is repair-centric:
/// `allowed_destroys` is the complete set of destroy scopes for which that
/// repair is currently defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeighborhoodDescriptor {
    pub repair: RepairKind,
    pub allowed_destroys: &'static [DestroyKind],
    pub downstream_stages: crate::constraint_kernel::CompositionStages,
}

const ALL_DESTROYS: [DestroyKind; 6] = DestroyKind::ALL;

pub const KERNEL_GEAR_DESTROYS: [DestroyKind; 3] = [
    DestroyKind::RandomSlots,
    DestroyKind::ResistDeficit,
    DestroyKind::SetPackage,
];

/// The descriptor table is indexed by repair kind.  Keeping the table at the
/// typed boundary makes compatibility auditable and prevents selectors from
/// accidentally pairing a composed repair with a non-gear destroy.
pub const NEIGHBORHOOD_COMPATIBILITY: [NeighborhoodDescriptor; 12] = [
    descriptor_for_all(RepairKind::ConstraintFirst),
    descriptor_for_all(RepairKind::SetCompletion),
    descriptor_for_all(RepairKind::SkillsExact),
    descriptor_for_all(RepairKind::SkillsGreedy),
    descriptor_for_all(RepairKind::Devotions),
    descriptor_for_all(RepairKind::GearBeam),
    descriptor_for_all(RepairKind::Attributes),
    descriptor_for_all(RepairKind::Energy),
    descriptor_for_all(RepairKind::ButtonBurden),
    descriptor_for_all(RepairKind::AttrsGearJoint),
    descriptor_for_all(RepairKind::FarmabilityRepair),
    NeighborhoodDescriptor {
        repair: RepairKind::KernelGear,
        allowed_destroys: &KERNEL_GEAR_DESTROYS,
        downstream_stages: crate::constraint_kernel::CompositionStages {
            addons: true,
            attributes: true,
            skills: true,
        },
    },
];

const fn descriptor_for_all(repair: RepairKind) -> NeighborhoodDescriptor {
    NeighborhoodDescriptor {
        repair,
        allowed_destroys: &ALL_DESTROYS,
        downstream_stages: crate::constraint_kernel::CompositionStages {
            addons: false,
            attributes: false,
            skills: false,
        },
    }
}

const fn compatibility_descriptor(
    destroy: DestroyKind,
    repair: RepairKind,
) -> NeighborhoodCompatibility {
    let descriptor = repair.descriptor();
    NeighborhoodCompatibility {
        destroy,
        repair,
        compatible: allows_destroy(descriptor.allowed_destroys, destroy),
        downstream_stages: descriptor.downstream_stages,
    }
}

const fn allows_destroy(allowed: &[DestroyKind], destroy: DestroyKind) -> bool {
    let mut index = 0;
    while index < allowed.len() {
        if destroy_kind_equal(allowed[index], destroy) {
            return true;
        }
        index += 1;
    }
    false
}

const fn destroy_kind_equal(left: DestroyKind, right: DestroyKind) -> bool {
    matches!(
        (left, right),
        (DestroyKind::RandomSlots, DestroyKind::RandomSlots)
            | (DestroyKind::ResistDeficit, DestroyKind::ResistDeficit)
            | (DestroyKind::SetPackage, DestroyKind::SetPackage)
            | (DestroyKind::SkillBranch, DestroyKind::SkillBranch)
            | (DestroyKind::DevotionRegion, DestroyKind::DevotionRegion)
            | (
                DestroyKind::ComponentsAugments,
                DestroyKind::ComponentsAugments
            )
    )
}

/// Per-operator measurement: how often a destroy+repair pair containing this
/// operator improved the incumbent / set a new chain best / was accepted,
/// plus the evaluations and wall time the operator consumed. The success
/// rates are `improved / uses`, `new_best / uses`, `accepted / uses`.
///
/// `trap_uses` / `trap_closes` count the pairs that ran while a
/// requirements trap held on the incumbent (some candidate-pool item's
/// requirements unmet at the incumbent's attributes) and the pairs that
/// moved the incumbent out of the trap. The trap is the joint attrs+gear
/// deadlock the oracle repairs (see `crate::oracle`).
#[derive(Debug, Clone, Copy)]
pub struct OperatorStat {
    pub name: &'static str,
    pub kind: OperatorKind,
    pub uses: u64,
    pub improved: u64,
    pub new_best: u64,
    pub accepted: u64,
    pub evals: u64,
    pub runtime: Duration,
    pub trap_uses: u64,
    pub trap_closes: u64,
}

impl OperatorStat {
    fn new(name: &'static str, kind: OperatorKind) -> Self {
        Self {
            name,
            kind,
            uses: 0,
            improved: 0,
            new_best: 0,
            accepted: 0,
            evals: 0,
            runtime: Duration::ZERO,
            trap_uses: 0,
            trap_closes: 0,
        }
    }
}

/// One segment-end weight snapshot (the acceptance criterion requires the
/// evolution to be observable).
#[derive(Debug, Clone)]
pub struct WeightSample {
    pub iteration: u64,
    pub destroy: Vec<(&'static str, f32)>,
    pub repair: Vec<(&'static str, f32)>,
}

/// The measurement block, returned in `SearchOutcome.alns_stats` and
/// aggregated by the benchmark harness across seeds/restarts. The trap
/// counters (see `OperatorStat`) feed the per-repair-class failure table.
#[derive(Debug, Clone)]
pub struct AlnsStats {
    pub iterations: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub restarts: u32,
    /// Coordinate warm-ups begun before the ALNS loop.
    pub initializations_started: u64,
    /// Coordinate warm-ups that reached a fully evaluated incumbent before
    /// the deadline.
    pub initializations_completed: u64,
    /// Completed warm-up incumbents that failed the chain's hard constraints.
    pub infeasible_initializations: u64,
    /// Fully repaired and evaluated ALNS candidates.
    pub candidates_generated: u64,
    /// Generated candidates that failed the chain's hard constraints.
    pub infeasible_candidates: u64,
    /// Feasible, rejected candidates whose cheap archive projection was
    /// already occupied, so a full archive insertion was unnecessary.
    pub projection_skips: u64,
    /// restarts whose first incumbent was an injected warm-start build
    /// (the study's parent-stage best) instead of a coordinate warm-up.
    pub seeded_restarts: u64,
    /// Wall time spent in coordinate warm-up initialization.
    pub initialization_runtime: Duration,
    /// Wall time spent in ALNS candidate loops.
    pub search_runtime: Duration,
    pub operators: Vec<OperatorStat>,
    pub weight_samples: Vec<WeightSample>,
    /// Final destroy weights (the roulette shares at the last segment).
    pub final_destroy_weights: Vec<(&'static str, f32)>,
    /// Final repair weights.
    pub final_repair_weights: Vec<(&'static str, f32)>,
    /// iterations whose incumbent held a requirements trap.
    pub trap_iterations: u64,
    /// trap iterations whose pair moved the incumbent out of the trap.
    pub trap_closures: u64,
    /// how many times the chain's direction bias was (re)set by the
    /// target-cell repair.
    pub bias_events: u64,
    /// how many times the chain re-seeded its incumbent from a
    /// shared-archive entry chosen by the target-cell repair.
    pub reseeds: u64,
    /// the oracle-usefulness measurement block (`None` in coordinate
    /// mode, or when oracle telemetry was not requested).
    pub oracle: Option<crate::oracle::OracleTelemetry>,
    /// Solver-backed repair measurements. Absent on the default ALNS path.
    pub kernel_repairs: Option<KernelRepairStats>,
    /// Per-action applicability, selection, outcome, and work telemetry.
    /// Absent on the default independent-operator path.
    pub joint_actions: Option<NeighborhoodTelemetry>,
}

impl AlnsStats {
    pub fn new(destroy_names: &[&'static str], repair_names: &[&'static str]) -> Self {
        let mut operators = Vec::with_capacity(destroy_names.len() + repair_names.len());
        operators.extend(
            destroy_names
                .iter()
                .map(|n| OperatorStat::new(n, OperatorKind::Destroy)),
        );
        operators.extend(
            repair_names
                .iter()
                .map(|n| OperatorStat::new(n, OperatorKind::Repair)),
        );
        Self {
            iterations: 0,
            accepted: 0,
            rejected: 0,
            restarts: 0,
            initializations_started: 0,
            initializations_completed: 0,
            infeasible_initializations: 0,
            candidates_generated: 0,
            infeasible_candidates: 0,
            projection_skips: 0,
            seeded_restarts: 0,
            initialization_runtime: Duration::ZERO,
            search_runtime: Duration::ZERO,
            operators,
            weight_samples: Vec::new(),
            final_destroy_weights: Vec::new(),
            final_repair_weights: Vec::new(),
            trap_iterations: 0,
            trap_closures: 0,
            bias_events: 0,
            reseeds: 0,
            oracle: None,
            kernel_repairs: None,
            joint_actions: None,
        }
    }

    pub fn operator(&self, name: &str) -> Option<&OperatorStat> {
        self.operators.iter().find(|o| o.name == name)
    }

    /// Sum another chain's counters into this one (operator rows align by
    /// index; the two chains must use the same operator lists).
    pub fn merge(&mut self, other: &AlnsStats) {
        self.iterations += other.iterations;
        self.accepted += other.accepted;
        self.rejected += other.rejected;
        self.restarts += other.restarts;
        self.initializations_started += other.initializations_started;
        self.initializations_completed += other.initializations_completed;
        self.infeasible_initializations += other.infeasible_initializations;
        self.candidates_generated += other.candidates_generated;
        self.infeasible_candidates += other.infeasible_candidates;
        self.projection_skips += other.projection_skips;
        self.seeded_restarts += other.seeded_restarts;
        self.initialization_runtime += other.initialization_runtime;
        self.search_runtime += other.search_runtime;
        self.trap_iterations += other.trap_iterations;
        self.trap_closures += other.trap_closures;
        self.bias_events += other.bias_events;
        self.reseeds += other.reseeds;
        match (&mut self.oracle, other.oracle) {
            (Some(a), Some(b)) => a.merge(&b),
            (a @ None, Some(b)) => *a = Some(b),
            _ => {}
        }
        match (&mut self.kernel_repairs, &other.kernel_repairs) {
            (Some(a), Some(b)) => a.merge(b),
            (a @ None, Some(b)) => *a = Some(b.clone()),
            _ => {}
        }
        match (&mut self.joint_actions, &other.joint_actions) {
            (Some(a), Some(b)) => a.merge(b).expect("joint action telemetry rows must align"),
            (a @ None, Some(b)) => *a = Some(b.clone()),
            _ => {}
        }
        for (a, b) in self.operators.iter_mut().zip(other.operators.iter()) {
            debug_assert_eq!(a.name, b.name);
            a.uses += b.uses;
            a.improved += b.improved;
            a.new_best += b.new_best;
            a.accepted += b.accepted;
            a.evals += b.evals;
            a.runtime += b.runtime;
            a.trap_uses += b.trap_uses;
            a.trap_closes += b.trap_closes;
        }
        // Keep the sampled evolution bounded: prefer later samples (the
        // evolution "settles" toward the final weights).
        if other.weight_samples.len() > self.weight_samples.len() {
            self.weight_samples = other.weight_samples.clone();
        }
        self.final_destroy_weights = other.final_destroy_weights.clone();
        self.final_repair_weights = other.final_repair_weights.clone();
    }

    /// The rendered per-operator + weight table (used by `gdmm search` and
    /// the benchmark report).
    pub fn render(&self) -> String {
        let mut out = String::new();
        let accepted_rate = if self.iterations > 0 {
            self.accepted as f64 / self.iterations as f64 * 100.0
        } else {
            0.0
        };
        out.push_str(&format!(
            "ALNS: {} iterations, {} accepted ({:.1}%), {} rejected, {} restarts\n",
            self.iterations, self.accepted, accepted_rate, self.rejected, self.restarts
        ));
        if self.bias_events > 0 || self.reseeds > 0 {
            out.push_str(&format!(
                "  direction bias: {} (re)sets, {} incumbent re-seeds\n",
                self.bias_events, self.reseeds
            ));
        }
        if self.seeded_restarts > 0 {
            out.push_str(&format!(
                "  seeded restarts: {} (warm-start injections)\n",
                self.seeded_restarts
            ));
        }
        out.push_str(&format!(
            "  {:<20} {:<8} {:>7} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}\n",
            "operator",
            "kind",
            "uses",
            "improved",
            "new-best",
            "accepted",
            "evals",
            "avg-ms",
            "trap-use",
            "trap-close"
        ));
        for op in &self.operators {
            let avg_ms = if op.uses > 0 {
                op.runtime.as_millis() as f64 / op.uses as f64
            } else {
                0.0
            };
            out.push_str(&format!(
                "  {:<20} {:<8} {:>7} {:>9} {:>9} {:>9} {:>9} {:>9.2} {:>9} {:>9}\n",
                op.name,
                op.kind.name(),
                op.uses,
                op.improved,
                op.new_best,
                op.accepted,
                op.evals,
                avg_ms,
                op.trap_uses,
                op.trap_closes
            ));
        }
        let fmt_weights = |w: &[(&'static str, f32)]| {
            w.iter()
                .map(|(n, v)| format!("{n}={v:.3}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        out.push_str(&format!(
            "  final destroy weights: {}\n",
            fmt_weights(&self.final_destroy_weights)
        ));
        out.push_str(&format!(
            "  final repair weights: {}\n",
            fmt_weights(&self.final_repair_weights)
        ));
        if !self.weight_samples.is_empty() {
            out.push_str("  weight evolution (iteration | destroy | repair):\n");
            for s in &self.weight_samples {
                out.push_str(&format!(
                    "    {:<8} {:<50} {}\n",
                    s.iteration,
                    fmt_weights(&s.destroy),
                    fmt_weights(&s.repair)
                ));
            }
        }
        if let Some(oracle) = &self.oracle {
            out.push_str(&oracle.render());
        }
        if let Some(kernel) = &self.kernel_repairs {
            out.push_str(&format!(
                "  kernel repair: attempts={} repaired={} unique={} duplicate={} evaluated={} reused={} accepted={} improving={} new-best={} archive={} repair-ms={:.2} backend-ms={:.2} evaluator-ms={:.2} cheap-gate-ms={:.2}\n",
                kernel.attempts,
                kernel.repaired,
                kernel.unique_repaired,
                kernel.duplicate_repaired,
                kernel.evaluated,
                kernel.evaluation_reuses,
                kernel.accepted,
                kernel.improving,
                kernel.new_best,
                kernel.archive_insertions,
                kernel.kernel_wall_time.as_secs_f64() * 1000.0,
                kernel.backend_wall_time.as_secs_f64() * 1000.0,
                kernel.evaluator_wall_time.as_secs_f64() * 1000.0,
                kernel.cheap_gate_wall_time.as_secs_f64() * 1000.0,
            ));
            out.push_str(&format!(
                "  kernel statuses: {:?}\n  kernel requested free scopes: {:?}\n  kernel changed scopes: {:?}\n",
                kernel.statuses,
                kernel.requested_free_slot_signatures,
                kernel.changed_slot_signatures
            ));
            out.push_str(&format!(
                "  kernel stage traces: {:?}\n",
                kernel.stage_traces
            ));
            out.push_str(&format!(
                "  kernel work split: kernel={:?} specialized={:?} finalization={:?} final={:?}\n",
                kernel.kernel_work,
                kernel.specialized_repair_work,
                kernel.finalization_work,
                kernel.final_evaluation_work
            ));
            out.push_str(&format!(
                "  kernel timing: mutation-ms={:.2} hash-ms={:.2} specialized-ms={:.2} finalization-ms={:.2} archive-ms={:.2} controller-ms={:.2}\n",
                kernel.mutation_wall_time.as_secs_f64() * 1000.0,
                kernel.hash_wall_time.as_secs_f64() * 1000.0,
                kernel.specialized_wall_time.as_secs_f64() * 1000.0,
                kernel.finalization_wall_time.as_secs_f64() * 1000.0,
                kernel.archive_wall_time.as_secs_f64() * 1000.0,
                kernel.controller_wall_time.as_secs_f64() * 1000.0,
            ));
        }
        out
    }

    /// The failure table per repair class records the measurement
    /// deliverable). Each class aggregates its serving operators' counters;
    /// `failure-rate` is the pair-level failure share (`1 - improved/uses`)
    /// and the trap columns count the joint attrs+gear deadlock
    /// (`trap-uses` = pairs that ran while a requirements trap held,
    /// `trap-closes` = pairs that moved the incumbent out of the trap).
    pub fn render_failures(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "repair-class failures: {} trapped iterations, {} trap closures, {} operators\n",
            self.trap_iterations,
            self.trap_closures,
            self.operators.len()
        ));
        out.push_str(&format!(
            "  {:<24} {:<52} {:>7} {:>9} {:>10} {:>9} {:>9}\n",
            "class", "operators", "uses", "improved", "failure%", "trap-use", "trap-close"
        ));
        for (class, ops) in REPAIR_CLASSES {
            let mut uses = 0u64;
            let mut improved = 0u64;
            let mut trap_uses = 0u64;
            let mut trap_closes = 0u64;
            for op in &self.operators {
                if ops.contains(&op.name) {
                    uses += op.uses;
                    improved += op.improved;
                    trap_uses += op.trap_uses;
                    trap_closes += op.trap_closes;
                }
            }
            let failure = if uses > 0 {
                (uses - improved) as f64 / uses as f64 * 100.0
            } else {
                0.0
            };
            out.push_str(&format!(
                "  {:<24} {:<52} {:>7} {:>9} {:>9.2}% {:>9} {:>9}\n",
                class,
                ops.join(", "),
                uses,
                improved,
                failure,
                trap_uses,
                trap_closes
            ));
        }
        out
    }
}

/// The candidate repair classes map to their serving ALNS
/// repair operators (a class may be served by several operators; the
/// `requirements` class is the one the oracle joins).
pub const REPAIR_CLASSES: [(&str, &[&str]); 9] = [
    ("resistance_completion", &["constraint_first"]),
    ("slot_compatibility", &["gear_beam"]),
    ("set_counts", &["set_completion"]),
    (
        "requirements",
        &["attrs_gear_joint", "attributes", "gear_beam"],
    ),
    ("skill_budgets", &["skills_exact", "skills_greedy"]),
    ("addon_legality", &["constraint_first"]),
    ("energy", &["energy"]),
    ("button_burden", &["button_burden"]),
    ("devotion_layout", &["devotions"]),
];

/// the per-chain direction bias. The chain's target-cell repair
/// (see `crate::diverse`) sets a direction vector over the eight archive
/// dimensions plus a strength; the controller then modulates the operator
/// roulette by each operator's signature overlap with the direction. The
/// adaptive weights themselves are untouched — the bias is applied at
/// selection time, so the weight update machinery keeps its semantics.
#[derive(Debug, Clone, Copy)]
pub struct DirectionBias {
    /// Per-archive-dimension deficiency direction (all entries >= 0,
    /// normalized so they sum to 1 when non-neutral).
    pub direction: [f32; 8],
    /// A typed selected-frontier metric when it has no honest legacy
    /// dimension (for example life, DA, armor, or change cost).
    pub frontier_metric: Option<FrontierMetric>,
    /// The roulette-shift magnitude: the selection weight of an operator
    /// whose signature fully overlaps the direction is multiplied by
    /// `1 + strength` (0 = neutral).
    pub strength: f32,
}

impl DirectionBias {
    pub fn neutral() -> Self {
        Self {
            direction: [0.0; 8],
            frontier_metric: None,
            strength: 0.0,
        }
    }

    pub fn is_neutral(&self) -> bool {
        self.strength <= 0.0
    }

    /// The overlap of an operator's signature with the direction: the dot
    /// product `sum_d direction[d] * signature[d]` (both normalized, so the
    /// overlap lies in 0..=1).
    pub fn overlap(&self, signature: &[f32; 8]) -> f32 {
        self.direction
            .iter()
            .zip(signature.iter())
            .map(|(d, s)| d * s)
            .sum()
    }

    fn frontier_signature(metric: FrontierMetric) -> [f32; 8] {
        match metric {
            FrontierMetric::Life | FrontierMetric::Survival => {
                [0.2, 0.0, 0.8, 0.0, 0.0, 0.0, 0.0, 0.0]
            }
            FrontierMetric::Da | FrontierMetric::Armor => [0.0, 0.0, 0.7, 0.0, 0.0, 0.0, 0.3, 0.0],
            FrontierMetric::ChangeCost => [0.0, 0.0, 0.2, 0.0, 0.0, 0.0, 0.0, 0.8],
            FrontierMetric::Clear => [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            FrontierMetric::Buttons | FrontierMetric::Apm => {
                [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0]
            }
            FrontierMetric::Farm => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            FrontierMetric::Energy => [0.0, 0.0, 0.4, 0.0, 0.6, 0.0, 0.0, 0.0],
            FrontierMetric::Dps
            | FrontierMetric::PracticalDps
            | FrontierMetric::StaticDps
            | FrontierMetric::Burst => [0.7, 0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        }
    }

    pub fn frontier_overlap(&self, signature: &[f32; 8]) -> f32 {
        self.frontier_metric
            .map(|metric| {
                Self::frontier_signature(metric)
                    .iter()
                    .zip(signature.iter())
                    .map(|(d, s)| d * s)
                    .sum()
            })
            .unwrap_or_else(|| self.overlap(signature))
    }

    /// Build a normalized direction from a raw per-dimension deficiency
    /// vector (negative entries are clamped to zero; a zero vector yields a
    /// neutral bias).
    pub fn normalize(raw: [f32; 8]) -> [f32; 8] {
        let total: f32 = raw.iter().map(|v| v.max(0.0)).sum();
        if total <= 1e-9 {
            return [0.0; 8];
        }
        raw.map(|v| v.max(0.0) / total)
    }
}

/// each operator's signature over the eight archive dimensions
/// (aligned with `crate::archive::DIMENSIONS` order): how strongly the
/// operator opens up the structure that dimension lives on. Signatures are
/// qualitative (documented per row), normalized to sum 1, and only ever used
/// as the overlap of the direction bias. `(name, signature)`; names must
/// match the operator pools of `crate::search::SearchEngine`.
pub const OPERATOR_SIGNATURES: [(&str, [f32; 8]); 17] = [
    // Destroys.
    ("random_slots", [0.0, 0.0, 0.2, 0.0, 0.0, 0.2, 0.0, 0.6]), // clearing slots clears affixes
    ("resist_deficit", [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]), // closes resist deficits
    ("set_package", [0.4, 0.0, 0.4, 0.0, 0.0, 0.0, 0.0, 0.2]), // set restructures carry dps/survival
    ("skill_branch", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0]), // rotation branches removed
    ("devotion_region", [0.3, 0.3, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0]), // devotions grant all three
    (
        "components_augments",
        [0.0, 0.0, 0.5, 0.0, 0.5, 0.0, 0.0, 0.0],
    ), // resists/regen addons
    // Repairs.
    ("constraint_first", [0.0, 0.0, 0.6, 0.0, 0.0, 0.0, 0.0, 0.4]), // resist completion + affix re-pick
    ("set_completion", [0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),   // set tiers
    ("skills_exact", [0.6, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), // allocator plants main-line/AoE modifiers
    ("skills_greedy", [0.6, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("devotions", [0.3, 0.4, 0.3, 0.0, 0.0, 0.0, 0.0, 0.0]), // layout search
    ("gear_beam", [0.5, 0.0, 0.3, 0.0, 0.0, 0.0, 0.0, 0.2]), // item selection
    ("attributes", [0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]), // attributes grant damage + life/DA
    ("energy", [0.0, 0.0, 0.4, 0.0, 0.6, 0.0, 0.0, 0.0]),
    ("button_burden", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0]),
    ("attrs_gear_joint", [0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]), // requirements closure
    (
        "farmability_repair",
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
    ), // affix burden re-pick
];

/// The signature of an operator by name (`[0.0; 8]` when unknown — an
/// operator without a row is never biased).
pub fn operator_signature(name: &str) -> [f32; 8] {
    OPERATOR_SIGNATURES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
        .unwrap_or([0.0; 8])
}

/// Per-outcome segment score: a pair that sets a new chain best scores
/// highest, an incumbent improvement less, a mere acceptance least, and a
/// rejection nothing. The weight update normalizes these so the roulette
/// shares track observed performance (rank-driven in the sense of ref [6]:
/// the operator with the best score-per-use gets the full increment).
const SCORE_NEW_BEST: f32 = 3.0;
const SCORE_IMPROVED: f32 = 1.5;
const SCORE_ACCEPTED: f32 = 0.5;
const SCORE_NONE: f32 = 0.0;

/// Weight floor: every operator keeps a nonzero roulette share, so a
/// currently-unproductive operator is never starved out permanently (weights
/// can recover when the search state changes).
const MIN_WEIGHT: f32 = 0.05;
/// Segment length (iterations between weight updates).
const SEGMENT_LEN: u64 = 100;
/// Uses an operator needs before its cumulative efficiency is trusted at
/// full strength (below this the efficiency is confidence-scaled, so a
/// one-use one-new-best operator cannot dominate the roulette on noise).
const CONFIDENCE_USES: u64 = 30;
/// SA cooling per iteration (geometric).
const COOLING: f32 = 0.9995;
/// Initial temperature as a fraction of the warm-up incumbent's fitness
/// magnitude. Hot enough at the start to accept a joint-restructure
/// intermediate (e.g. R8's "attributes switched, gear not yet refit"
/// state, which sits ~15% below the incumbent), cooling geometrically
/// toward greedy acceptance.
const T0_FRACTION: f32 = 0.10;
/// Floor of the fitness magnitude used for the temperature (an infeasible
/// warm-up scores ~-1..-5, so a tiny absolute floor would freeze the chain).
const T0_FLOOR: f32 = 5.0;

/// The outcome of one destroy+repair pair, attributed to both operators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// The pair produced no accepted candidate (rejected or unchanged).
    Rejected,
    /// Accepted without improving the incumbent.
    Accepted,
    /// Accepted and improved the incumbent (not a new chain best).
    Improved,
    /// Set a new best for the chain.
    NewBest,
}

/// Selection policies for the compatible joint-action bake-off.  These are
/// deliberately separate from [`KernelSelector`]: the latter is a legacy
/// study control for independent destroy/repair pools and its behavior must
/// remain unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointActionSelector {
    /// Sample uniformly from the currently applicable action slice.
    Uniform,
    /// Use the segment-adaptive action weights maintained by the controller.
    Adaptive,
    /// Use an upper-confidence-bound score over the action history.
    Ucb,
}

/// Short compatibility alias for callers that name the policy after the
/// neighborhood rather than the controller.
pub type NeighborhoodActionSelector = JointActionSelector;

/// A typed failure for a joint-action selection request.  An empty
/// applicability report is a normal search outcome, not an invalid index or
/// a panic-worthy controller state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointActionSelectionError {
    EmptyApplicableSet,
}

impl std::fmt::Display for JointActionSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyApplicableSet => f.write_str("no applicable neighborhood actions"),
        }
    }
}

impl std::error::Error for JointActionSelectionError {}

const fn joint_action_reward(outcome: Outcome) -> f32 {
    match outcome {
        Outcome::NewBest => SCORE_NEW_BEST,
        Outcome::Improved => SCORE_IMPROVED,
        Outcome::Accepted => SCORE_ACCEPTED,
        Outcome::Rejected => SCORE_NONE,
    }
}

const fn joint_action_ucb_reward(outcome: Outcome) -> f32 {
    match outcome {
        Outcome::NewBest => 1.0,
        Outcome::Improved => 0.6,
        Outcome::Accepted => 0.2,
        Outcome::Rejected => 0.0,
    }
}

/// Stable controller state for one joint action.  The map owning these rows
/// is never rebuilt from the current applicability slice; this is what keeps
/// adaptive/UCB evidence when an action becomes temporarily inapplicable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointActionState {
    pub action: NeighborhoodAction,
    pub weight: f32,
    pub selected: u64,
    pub outcomes: u64,
    pub reward: f32,
    /// UCB uses a bounded reward scale independent of adaptive ALNS scores.
    pub ucb_reward: f32,
    pub segment_reward: f32,
    pub segment_outcomes: u64,
}

impl JointActionState {
    fn new(action: NeighborhoodAction) -> Self {
        Self {
            action,
            weight: 1.0,
            selected: 0,
            outcomes: 0,
            reward: 0.0,
            ucb_reward: 0.0,
            segment_reward: 0.0,
            segment_outcomes: 0,
        }
    }
}

/// The ALNS controller: operator selection, acceptance, and adaptation.
/// Owns its own deterministic RNG (seeded per restart) so the operator
/// stream is reproducible per seed without disturbing the phase RNGs.
pub struct AlnsController {
    rng: StdRng,
    destroy_weights: Vec<f32>,
    repair_weights: Vec<f32>,
    /// Operators available to the current narrow improve preset. Disabled
    /// operators are excluded at selection time instead of being retired
    /// through mutable zero weights (which can otherwise be resurrected by
    /// the weight update floor).
    destroy_enabled: Vec<bool>,
    repair_enabled: Vec<bool>,
    /// Segment-local score accumulator per operator (destroy then repair).
    segment_scores: Vec<f32>,
    /// Segment-local use counter per operator.
    segment_uses: Vec<u64>,
    /// Cumulative score per operator since the chain started (feeds the
    /// efficiency-based weight update; a segment with no scoring cannot
    /// decay a successful operator's weight).
    total_scores: Vec<f32>,
    /// Cumulative use counter per operator.
    total_uses: Vec<u64>,
    temperature: f32,
    /// the chain's direction bias (set by the target-cell repair;
    /// neutral in single-objective mode, where the roulette is unchanged).
    bias: DirectionBias,
    debug: bool,
    stats: AlnsStats,
    round_robin_destroy: usize,
    round_robin_repair: usize,
    /// Stable-keyed state for compatible joint actions.  Unlike the legacy
    /// operator vectors, this map is intentionally independent of the
    /// currently applicable action slice.
    joint_actions: BTreeMap<u16, JointActionState>,
    joint_telemetry: NeighborhoodTelemetry,
}

impl AlnsController {
    pub fn new(
        seed: u64,
        initial_fitness: f32,
        destroy_names: &[&'static str],
        repair_names: &[&'static str],
        debug: bool,
    ) -> Self {
        let n = destroy_names.len() + repair_names.len();
        let temperature = T0_FRACTION * initial_fitness.abs().max(T0_FLOOR);
        Self {
            rng: StdRng::seed_from_u64(seed),
            destroy_weights: vec![1.0; destroy_names.len()],
            repair_weights: vec![1.0; repair_names.len()],
            destroy_enabled: vec![true; destroy_names.len()],
            repair_enabled: vec![true; repair_names.len()],
            segment_scores: vec![0.0; n],
            segment_uses: vec![0; n],
            total_scores: vec![0.0; n],
            total_uses: vec![0; n],
            temperature,
            bias: DirectionBias::neutral(),
            debug,
            stats: AlnsStats::new(destroy_names, repair_names),
            round_robin_destroy: 0,
            round_robin_repair: 0,
            joint_actions: BTreeMap::new(),
            joint_telemetry: NeighborhoodTelemetry::default(),
        }
    }

    pub fn stats(&self) -> &AlnsStats {
        &self.stats
    }

    pub fn destroy_weights(&self) -> &[f32] {
        &self.destroy_weights
    }

    pub fn repair_weights(&self) -> &[f32] {
        &self.repair_weights
    }

    /// Restrict roulette selection to operators that can modify an open
    /// domain in a narrow improve run. At least one operator must remain
    /// enabled in each pool; invalid all-disabled requests fail closed to the
    /// first operator so the controller never divides by zero.
    pub fn set_operator_availability(&mut self, name: &str, enabled: bool) {
        if let Some(index) = self
            .stats
            .operators
            .iter()
            .position(|operator| operator.name == name)
        {
            if index < self.destroy_enabled.len() {
                self.destroy_enabled[index] = enabled;
            } else {
                self.repair_enabled[index - self.destroy_enabled.len()] = enabled;
            }
        }
        if self.destroy_enabled.iter().all(|enabled| !enabled) {
            self.destroy_enabled[0] = true;
        }
        if self.repair_enabled.iter().all(|enabled| !enabled) {
            self.repair_enabled[0] = true;
        }
    }

    /// The chain's current direction bias.
    pub fn bias(&self) -> &DirectionBias {
        &self.bias
    }

    /// set the chain's direction bias (the target-cell repair's
    /// outcome). The bias modulates the operator roulette at selection time;
    /// the adaptive weights are untouched. A neutral direction resets the
    /// chain to the unbiased roulette.
    pub fn set_bias(&mut self, direction: [f32; 8], strength: f32) {
        let direction = DirectionBias::normalize(direction);
        // A zero direction (or a zero strength) resets the chain to the
        // unbiased roulette.
        let strength = if direction.iter().all(|d| *d == 0.0) {
            0.0
        } else {
            strength
        };
        self.bias = DirectionBias {
            direction,
            frontier_metric: None,
            strength,
        };
        self.stats.bias_events += 1;
    }

    /// Set a typed frontier signal when no legacy archive dimension can
    /// represent the selected metric. The signal still changes ALNS
    /// operator selection through the metric's documented operator profile.
    pub fn set_frontier_bias(&mut self, metric: FrontierMetric, strength: f32) {
        self.bias = DirectionBias {
            direction: [0.0; 8],
            frontier_metric: Some(metric),
            strength: strength.max(0.0),
        };
        self.stats.bias_events += 1;
    }

    /// record one incumbent re-seed from a shared-archive entry (the
    /// target-cell repair's nearest-build selection).
    pub fn record_reseed(&mut self) {
        self.stats.reseeds += 1;
    }

    /// The biased selection multiplier of one operator: `1 + strength *
    /// overlap` (1.0 when the chain is unbiased).
    pub fn selection_multiplier(&self, name: &str) -> f32 {
        if self.bias.is_neutral() {
            return 1.0;
        }
        1.0 + self.bias.strength * self.bias.frontier_overlap(&operator_signature(name))
    }

    /// Weighted roulette over `weights` with the direction bias applied.
    /// `offset` is 0 for destroys and `n_destroy` for repairs (the operator
    /// names live in `stats.operators`).
    fn choose(&mut self, weights: &[f32], enabled: &[bool], offset: usize) -> usize {
        let mut total = 0.0f32;
        let mut scaled: Vec<f32> = Vec::with_capacity(weights.len());
        for (i, w) in weights.iter().enumerate() {
            if !enabled[i] {
                scaled.push(0.0);
                continue;
            }
            let name = self.stats.operators[offset + i].name;
            let s = w * self.selection_multiplier(name);
            scaled.push(s);
            total += s;
        }
        let mut r = self.rng.gen_range(0.0..total);
        for (i, s) in scaled.iter().enumerate() {
            r -= s;
            if r <= 0.0 {
                return i;
            }
        }
        enabled.iter().rposition(|enabled| *enabled).unwrap_or(0)
    }

    pub fn choose_destroy(&mut self) -> usize {
        let weights = self.destroy_weights.clone();
        self.choose(&weights, &self.destroy_enabled.clone(), 0)
    }

    pub fn choose_repair(&mut self) -> usize {
        let n_destroy = self.destroy_weights.len();
        let weights = self.repair_weights.clone();
        self.choose(&weights, &self.repair_enabled.clone(), n_destroy)
    }

    fn choose_uniform_from(&mut self, enabled: &[bool]) -> usize {
        let choices: Vec<usize> = enabled
            .iter()
            .enumerate()
            .filter_map(|(index, enabled)| enabled.then_some(index))
            .collect();
        if choices.is_empty() {
            return 0;
        }
        choices[self.rng.gen_range(0..choices.len())]
    }

    fn choose_round_robin_from(enabled: &[bool], cursor: &mut usize) -> usize {
        if enabled.is_empty() {
            return 0;
        }
        for _ in 0..enabled.len() {
            let index = *cursor % enabled.len();
            *cursor = (*cursor + 1) % enabled.len();
            if enabled[index] {
                return index;
            }
        }
        0
    }

    /// Select both sides of one study iteration. Uniform and round-robin are
    /// controls: they use the same enabled operators, repair code, acceptance
    /// rule, and budgets as adaptive selection.
    pub fn choose_pair(&mut self, selector: KernelSelector) -> (usize, usize) {
        match selector {
            KernelSelector::Adaptive => (self.choose_destroy(), self.choose_repair()),
            KernelSelector::Uniform => (
                self.choose_uniform_from(&self.destroy_enabled.clone()),
                self.choose_uniform_from(&self.repair_enabled.clone()),
            ),
            KernelSelector::RoundRobin => (
                Self::choose_round_robin_from(
                    &self.destroy_enabled.clone(),
                    &mut self.round_robin_destroy,
                ),
                Self::choose_round_robin_from(
                    &self.repair_enabled.clone(),
                    &mut self.round_robin_repair,
                ),
            ),
        }
    }

    fn ensure_joint_action(&mut self, action: NeighborhoodAction) -> &mut JointActionState {
        self.joint_actions
            .entry(action.stable_id())
            .or_insert_with(|| JointActionState::new(action))
    }

    /// Return the stable, sorted view used by every joint-action selector.
    /// Applicability is computed by the search engine; selectors only choose
    /// from the supplied rows and never re-interpret repair compatibility.
    fn sorted_joint_actions(applicable: &[NeighborhoodAction]) -> Vec<NeighborhoodAction> {
        let mut actions = applicable.to_vec();
        actions.sort_by_key(|action| action.stable_id());
        actions
    }

    fn joint_action_multiplier(&self, action: NeighborhoodAction) -> f32 {
        self.selection_multiplier(action.destroy.name())
            * self.selection_multiplier(action.repair.name())
    }

    /// Select one action from the currently applicable sorted action slice.
    /// The returned action is the same typed value that must be passed to the
    /// repair dispatcher; no independent destroy/repair selection occurs.
    pub fn choose_joint_action(
        &mut self,
        selector: JointActionSelector,
        applicable: &[NeighborhoodAction],
    ) -> Result<NeighborhoodAction, JointActionSelectionError> {
        let actions = Self::sorted_joint_actions(applicable);
        if actions.is_empty() {
            return Err(JointActionSelectionError::EmptyApplicableSet);
        }
        let action = match selector {
            JointActionSelector::Uniform => {
                let index = self.rng.gen_range(0..actions.len());
                actions[index]
            }
            JointActionSelector::Adaptive => {
                let mut total = 0.0f32;
                let mut weights = Vec::with_capacity(actions.len());
                for action in &actions {
                    let base_weight = self.ensure_joint_action(*action).weight;
                    let weight = base_weight.max(MIN_WEIGHT)
                        * self.joint_action_multiplier(*action).max(0.0);
                    weights.push(weight);
                    total += weight;
                }
                if total <= f32::EPSILON {
                    actions[0]
                } else {
                    let mut draw = self.rng.gen_range(0.0..total);
                    let mut selected = actions[0];
                    for (action, weight) in actions.iter().zip(weights) {
                        draw -= weight;
                        if draw <= 0.0 {
                            selected = *action;
                            break;
                        }
                    }
                    selected
                }
            }
            JointActionSelector::Ucb => {
                for action in &actions {
                    self.ensure_joint_action(*action);
                }
                let total_pulls: u64 = self
                    .joint_actions
                    .values()
                    .map(|state| state.selected)
                    .sum();
                // Standard UCB cold-start behavior is deterministic.  This
                // also gives a newly re-applicable action its one required
                // exploration before it competes on reward.
                if let Some(action) = actions
                    .iter()
                    .find(|action| self.ensure_joint_action(**action).selected == 0)
                {
                    *action
                } else {
                    let ln_n = (total_pulls.max(1) as f32).ln();
                    actions
                        .iter()
                        .copied()
                        .max_by(|left, right| {
                            let left_score = self.joint_ucb_score(*left, ln_n);
                            let right_score = self.joint_ucb_score(*right, ln_n);
                            left_score
                                .partial_cmp(&right_score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                // max_by otherwise picks the later equal
                                // value; stable action IDs pick the earlier.
                                .then_with(|| right.stable_id().cmp(&left.stable_id()))
                        })
                        .expect("non-empty joint action slice")
                }
            }
        };
        self.ensure_joint_action(action).selected += 1;
        self.joint_telemetry.action_mut(action).selected += 1;
        Ok(action)
    }

    /// Alias used by callers that refer to a neighborhood action simply as
    /// an action.  It intentionally has the same typed empty-set result.
    pub fn choose_action(
        &mut self,
        selector: JointActionSelector,
        applicable: &[NeighborhoodAction],
    ) -> Result<NeighborhoodAction, JointActionSelectionError> {
        self.choose_joint_action(selector, applicable)
    }

    fn joint_ucb_score(&self, action: NeighborhoodAction, ln_n: f32) -> f32 {
        let state = self
            .joint_actions
            .get(&action.stable_id())
            .expect("joint action was registered before scoring");
        let mean = state.ucb_reward / state.selected.max(1) as f32;
        mean + (2.0 * ln_n / state.selected.max(1) as f32).sqrt()
    }

    /// Inspect the current UCB score for diagnostics and deterministic
    /// selector tests.  Unseen actions have no score until selected once.
    pub fn joint_action_ucb_score(&self, action: NeighborhoodAction) -> Option<f32> {
        let state = self.joint_actions.get(&action.stable_id())?;
        if state.selected == 0 {
            return None;
        }
        let total_pulls: u64 = self
            .joint_actions
            .values()
            .map(|state| state.selected)
            .sum();
        Some(self.joint_ucb_score(action, (total_pulls.max(1) as f32).ln()))
    }

    pub fn joint_action_weight(&self, action: NeighborhoodAction) -> Option<f32> {
        self.joint_actions
            .get(&action.stable_id())
            .map(|state| state.weight)
    }

    /// Record the outcome of a previously selected joint action.  Reward
    /// values are deliberately the existing ALNS outcome mapping, so the
    /// acceptance and cooling machinery remains untouched.
    pub fn record_joint_action(&mut self, action: NeighborhoodAction, outcome: Outcome) {
        let reward = joint_action_reward(outcome);
        let ucb_reward = joint_action_ucb_reward(outcome);
        let state = self.ensure_joint_action(action);
        state.outcomes += 1;
        state.reward += reward;
        state.ucb_reward += ucb_reward;
        state.segment_outcomes += 1;
        state.segment_reward += reward;
        let row = self.joint_telemetry.action_mut(action);
        row.attempts += 1;
        row.reward += reward;
        row.ucb_reward += ucb_reward;
        row.segment_reward += reward;
        match outcome {
            Outcome::Rejected => {}
            Outcome::Accepted => row.accepted += 1,
            Outcome::Improved => {
                row.accepted += 1;
                row.improvements += 1;
            }
            Outcome::NewBest => {
                row.accepted += 1;
                row.improvements += 1;
                row.new_best += 1;
            }
        }
    }

    /// Alias for callers that already use the generic action vocabulary.
    pub fn record_action(&mut self, action: NeighborhoodAction, outcome: Outcome) {
        self.record_joint_action(action, outcome);
    }

    /// Stable joint-action controller state, including actions absent from
    /// the current applicability slice.
    pub fn joint_action_states(&self) -> &BTreeMap<u16, JointActionState> {
        &self.joint_actions
    }

    /// Per-action selection/outcome telemetry owned by this controller.
    pub fn joint_action_telemetry(&self) -> &NeighborhoodTelemetry {
        &self.joint_telemetry
    }

    /// Mutable action telemetry sink used by the search execution boundary.
    /// Selection and outcome bookkeeping remain owned by this controller;
    /// the engine supplies applicability and categorized work observations.
    pub fn joint_action_telemetry_mut(&mut self) -> &mut NeighborhoodTelemetry {
        &mut self.joint_telemetry
    }

    /// Enable the lazily allocated per-attempt evidence stream.
    pub fn enable_action_observations(&mut self) {
        self.joint_telemetry.enable_attempt_observations();
    }

    /// Update compatible-action weights at the same segment boundaries as
    /// legacy ALNS weights.  Histories are cumulative; only segment-local
    /// counters are cleared.
    fn update_joint_action_weights(&mut self) {
        let mut best_efficiency = 1e-9f32;
        let mut efficiencies = BTreeMap::new();
        for (id, state) in &mut self.joint_actions {
            if state.segment_outcomes > 0 {
                let efficiency = state.reward / state.outcomes.max(1) as f32;
                best_efficiency = best_efficiency.max(efficiency);
                efficiencies.insert(*id, efficiency);
            }
        }
        for (id, state) in &mut self.joint_actions {
            if let Some(efficiency) = efficiencies.get(id) {
                // Keep the existing floor semantics without normalizing by
                // action count: the full compatibility matrix can contain
                // more actions than the legacy destroy/repair pools.
                state.weight = MIN_WEIGHT + efficiency / best_efficiency;
            }
            state.segment_reward = 0.0;
            state.segment_outcomes = 0;
        }
        for row in self.joint_telemetry.actions.values_mut() {
            row.segment_reward = 0.0;
        }
    }

    /// SA acceptance on the fitness delta of the candidate vs the incumbent.
    /// Improving moves are always accepted; regressions follow the standard
    /// Boltzmann criterion at the current temperature.
    pub fn accept(&mut self, delta: f32) -> bool {
        if delta >= 0.0 {
            return true;
        }
        if self.temperature <= 1e-9 {
            return false;
        }
        let p = (delta / self.temperature).exp();
        p > self.rng.gen_range(0.0..1.0)
    }

    pub fn cool(&mut self) {
        self.temperature *= COOLING;
    }

    /// Record one iteration for the destroy/repair pair: segment scores,
    /// per-operator counters, and the chain-wide counters. `trapped` is
    /// whether a requirements trap held on the incumbent when the pair
    /// started; `still` whether it held on the pair's candidate.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        destroy_idx: usize,
        repair_idx: usize,
        outcome: Outcome,
        destroy_evals: u64,
        repair_evals: u64,
        destroy_runtime: Duration,
        repair_runtime: Duration,
        trapped: bool,
        still: bool,
    ) {
        self.stats.iterations += 1;
        match outcome {
            Outcome::Rejected => self.stats.rejected += 1,
            _ => self.stats.accepted += 1,
        }
        let closed = trapped && outcome != Outcome::Rejected && !still;
        if trapped {
            self.stats.trap_iterations += 1;
            if closed {
                self.stats.trap_closures += 1;
            }
        }
        let score = match outcome {
            Outcome::NewBest => SCORE_NEW_BEST,
            Outcome::Improved => SCORE_IMPROVED,
            Outcome::Accepted => SCORE_ACCEPTED,
            Outcome::Rejected => SCORE_NONE,
        };
        let n_destroy = self.destroy_weights.len();
        let mut pair = |idx: usize, kind_off: usize| {
            self.segment_scores[kind_off + idx] += score;
            self.segment_uses[kind_off + idx] += 1;
            let op = &mut self.stats.operators[kind_off + idx];
            op.uses += 1;
            op.runtime += if kind_off == 0 {
                destroy_runtime
            } else {
                repair_runtime
            };
            if trapped {
                op.trap_uses += 1;
                if closed {
                    op.trap_closes += 1;
                }
            }
            match outcome {
                Outcome::Rejected => {}
                Outcome::Accepted => op.accepted += 1,
                Outcome::Improved => {
                    op.accepted += 1;
                    op.improved += 1;
                }
                Outcome::NewBest => {
                    op.accepted += 1;
                    op.improved += 1;
                    op.new_best += 1;
                }
            }
            if kind_off == 0 {
                op.evals += destroy_evals;
            } else {
                op.evals += repair_evals;
            }
        };
        pair(destroy_idx, 0);
        pair(repair_idx, n_destroy);
    }

    /// The per-operator counters after `iteration` iterations: called at
    /// segment ends (and once at the end of a chain) to adapt the weights
    /// from the segment's observed scores and record the evolution sample.
    pub fn update_weights(&mut self, iteration: u64) {
        self.update_joint_action_weights();
        let n_destroy = self.destroy_weights.len();
        let n = self.segment_scores.len();
        for i in 0..n {
            if self.segment_uses[i] > 0 {
                self.total_scores[i] += self.segment_scores[i];
                self.total_uses[i] += self.segment_uses[i];
            }
        }
        // Rank-based update: the weights are proportional to each operator's
        // cumulative efficiency (score per use since the chain started),
        // confidence-scaled until an operator has enough uses to be trusted,
        // and floored so no operator starves. Monotone in cumulative
        // performance: a segment where nobody scores cannot decay the
        // successful operators, so the roulette shares visibly shift toward
        // the operators that actually improve the incumbent.
        let mut best_eff = 1e-9f32;
        let mut eff: Vec<f32> = Vec::with_capacity(n);
        for i in 0..n {
            if self.total_uses[i] == 0 {
                eff.push(0.0);
                continue;
            }
            let raw = self.total_scores[i] / self.total_uses[i] as f32;
            let conf = (self.total_uses[i] as f32 / CONFIDENCE_USES as f32).min(1.0);
            let e = raw * conf;
            eff.push(e);
            best_eff = best_eff.max(e);
        }
        let span = 1.0 - n as f32 * MIN_WEIGHT;
        for (i, e) in eff.iter().enumerate() {
            let w = MIN_WEIGHT + span * (e / best_eff);
            if i < n_destroy {
                self.destroy_weights[i] = w;
            } else {
                self.repair_weights[i - n_destroy] = w;
            }
        }
        let sample = WeightSample {
            iteration,
            destroy: self
                .destroy_weights
                .iter()
                .enumerate()
                .map(|(i, w)| (self.stats.operators[i].name, *w))
                .collect(),
            repair: self
                .repair_weights
                .iter()
                .enumerate()
                .map(|(i, w)| (self.stats.operators[n_destroy + i].name, *w))
                .collect(),
        };
        if self.debug {
            eprintln!(
                "[alns] weights @ iter {iteration}: destroy {:?} repair {:?}",
                sample
                    .destroy
                    .iter()
                    .map(|(n, w)| format!("{n}={w:.2}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                sample
                    .repair
                    .iter()
                    .map(|(n, w)| format!("{n}={w:.2}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        // Keep the evolution bounded: retain the first, the last, and every
        // other sample once the list exceeds the cap.
        self.stats.weight_samples.push(sample);
        const SAMPLE_CAP: usize = 48;
        if self.stats.weight_samples.len() > SAMPLE_CAP {
            let mut kept = Vec::with_capacity(SAMPLE_CAP);
            kept.push(self.stats.weight_samples[0].clone());
            for i in (1..self.stats.weight_samples.len() - 1).step_by(2) {
                kept.push(self.stats.weight_samples[i].clone());
            }
            kept.push(self.stats.weight_samples.last().unwrap().clone());
            self.stats.weight_samples = kept;
        }
        self.segment_scores.iter_mut().for_each(|s| *s = 0.0);
        self.segment_uses.iter_mut().for_each(|u| *u = 0);
    }

    /// Called every iteration: cool the temperature and run the segment-end
    /// weight update when the segment length is reached.
    pub fn iteration(&mut self) {
        self.cool();
        if self.stats.iterations.is_multiple_of(SEGMENT_LEN) {
            self.update_weights(self.stats.iterations);
        }
    }

    /// Finalize a chain: flush the partial segment's weights into the stats
    /// and record the final weight vectors.
    pub fn finish_chain(&mut self) {
        self.update_weights(self.stats.iterations);
        self.stats.restarts += 1;
        self.stats.final_destroy_weights = self
            .destroy_weights
            .iter()
            .enumerate()
            .map(|(i, w)| (self.stats.operators[i].name, *w))
            .collect();
        self.stats.final_repair_weights = self
            .repair_weights
            .iter()
            .enumerate()
            .map(|(i, w)| {
                (
                    self.stats.operators[self.destroy_weights.len() + i].name,
                    *w,
                )
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action_test_pools() -> crate::search::Pools {
        crate::search::Pools {
            items: std::array::from_fn(|_| vec![1]),
            augments: std::array::from_fn(|_| vec![1]),
            components: std::array::from_fn(|_| vec![1]),
        }
    }

    #[test]
    fn applicability_is_deterministic_and_reports_matrix_rows() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        build.skills.points.insert("skill".into(), 1);
        build.devotions.constellations.push("constellation".into());
        build
            .gear
            .component
            .insert(gd_model::items::Slot::Head, "component".into());
        let selected = gd_model::build_policy::Subsystem::ALL.into_iter().collect();
        let mutable: BTreeSet<_> = gd_model::items::SLOTS.iter().copied().collect();
        let set_members = ["set".to_string()].into_iter().collect();
        let pools = action_test_pools();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: mutable.clone(),
            legal_gear: mutable,
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let first = applicable_neighborhood_actions(&context);
        let second = applicable_neighborhood_actions(&context);
        assert_eq!(first, second);
        assert_eq!(first.applicable.first().unwrap().stable_id(), 0x0101);
        assert!(first.inapplicable.iter().any(|row| {
            row.action.repair == RepairKind::KernelGear
                && row.reason == Some(InapplicabilityReason::StageNotPermitted)
        }));
        assert_eq!(first.applicable.len() + first.inapplicable.len(), 72);
    }

    #[test]
    fn applicability_distinguishes_empty_state_and_frozen_domain() {
        let build = gd_model::build_spec::Build::default();
        let selected = gd_model::build_policy::Subsystem::ALL.into_iter().collect();
        let pools = action_test_pools();
        let set_members = BTreeSet::new();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: BTreeSet::new(),
            legal_gear: BTreeSet::new(),
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let report = applicable_neighborhood_actions(&context);
        assert_eq!(
            report
                .inapplicable
                .iter()
                .find(|row| row.action
                    == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam))
                .and_then(|row| row.reason),
            Some(InapplicabilityReason::NoEquippedItems)
        );

        let mut frozen = gd_model::build_policy::CompiledBuildPolicy::default();
        for slot in gd_model::items::SLOTS {
            frozen.gear.base.insert(
                *slot,
                gd_model::build_policy::CompiledSlotBase::Frozen(None),
            );
        }
        let mut equipped = gd_model::build_spec::Build::default();
        equipped
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        let mutable: BTreeSet<_> = gd_model::items::SLOTS.iter().copied().collect();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: Some(&frozen),
            build: &equipped,
            pools: &pools,
            mutable_gear: mutable.clone(),
            legal_gear: mutable,
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam)
                && row.reason == Some(InapplicabilityReason::DestroyDomainFrozen)
        }));
    }

    #[test]
    fn kernel_scope_and_stage_policy_are_typed_reasons() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        let selected = gd_model::build_policy::Subsystem::ALL.into_iter().collect();
        let mutable: BTreeSet<_> = gd_model::items::SLOTS.iter().copied().collect();
        let pools = action_test_pools();
        let set_members = ["set".to_string()].into_iter().collect();
        let scope = KernelActionScope {
            free_slots: [gd_model::items::Slot::Head].into_iter().collect(),
            min_free_slots: 2,
            max_free_slots: 4,
            permitted_stages: crate::constraint_kernel::CompositionStages::default(),
        };
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: mutable.clone(),
            legal_gear: mutable,
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: Some(&scope),
        };
        let report = applicable_neighborhood_actions(&context);
        let kernel_row = report
            .inapplicable
            .iter()
            .find(|row| {
                row.action
                    == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear)
            })
            .unwrap();
        assert_eq!(
            kernel_row.reason,
            Some(InapplicabilityReason::KernelScopeTooSmall)
        );

        let scope = KernelActionScope {
            free_slots: [gd_model::items::Slot::Head, gd_model::items::Slot::Chest]
                .into_iter()
                .collect(),
            min_free_slots: 2,
            max_free_slots: 4,
            permitted_stages: crate::constraint_kernel::CompositionStages::default(),
        };
        let context = NeighborhoodApplicabilityContext {
            kernel_scope: Some(&scope),
            ..context
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear)
                && row.reason == Some(InapplicabilityReason::StageNotPermitted)
        }));
    }

    #[test]
    fn locks_and_candidate_pool_state_bound_the_gear_domain() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        let selected = [gd_model::build_policy::Subsystem::Gear]
            .into_iter()
            .collect();
        let set_members = BTreeSet::new();
        let pools = action_test_pools();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: [gd_model::items::Slot::Head].into_iter().collect(),
            legal_gear: [gd_model::items::Slot::Head].into_iter().collect(),
            locked_gear: [gd_model::items::Slot::Head].into_iter().collect(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.applicable.contains(&NeighborhoodAction::new(
            DestroyKind::RandomSlots,
            RepairKind::GearBeam
        )));

        // A raw pool alone is not enough for a lock-bound slot. The search
        // engine supplies `legal_gear` only after applying name fragments;
        // an empty filtered domain is typed as unavailable while a positive
        // same-name domain above remains applicable.
        let context = NeighborhoodApplicabilityContext {
            legal_gear: BTreeSet::new(),
            ..context
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam)
                && row.reason == Some(InapplicabilityReason::NoCandidatePool)
        }));

        let empty_pools = crate::search::Pools {
            items: std::array::from_fn(|_| Vec::new()),
            augments: std::array::from_fn(|_| Vec::new()),
            components: std::array::from_fn(|_| Vec::new()),
        };
        let context = NeighborhoodApplicabilityContext {
            pools: &empty_pools,
            locked_gear: BTreeSet::new(),
            ..context
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam)
                && row.reason == Some(InapplicabilityReason::NoCandidatePool)
        }));
    }

    #[test]
    fn gear_action_requires_a_candidate_pool_for_every_mutable_slot() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Chest, "chest".into());
        let selected = [gd_model::build_policy::Subsystem::Gear]
            .into_iter()
            .collect();
        let set_members = BTreeSet::new();
        let mut pools = action_test_pools();
        pools.items[slot_index(gd_model::items::Slot::Chest)].clear();
        let mutable: BTreeSet<_> = [gd_model::items::Slot::Head, gd_model::items::Slot::Chest]
            .into_iter()
            .collect();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: mutable.clone(),
            legal_gear: mutable,
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action == NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam)
                && row.reason == Some(InapplicabilityReason::NoCandidatePool)
        }));
    }

    #[test]
    fn addon_action_uses_either_selected_domain_but_rejects_frozen_only_state() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        build
            .gear
            .augment
            .insert(gd_model::items::Slot::Head, "augment".into());
        let selected = [gd_model::build_policy::Subsystem::Augments]
            .into_iter()
            .collect();
        let set_members = BTreeSet::new();
        let pools = action_test_pools();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: None,
            build: &build,
            pools: &pools,
            mutable_gear: BTreeSet::new(),
            legal_gear: BTreeSet::new(),
            locked_gear: BTreeSet::new(),
            set_members: &set_members,
            kernel_scope: None,
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.applicable.contains(&NeighborhoodAction::new(
            DestroyKind::ComponentsAugments,
            RepairKind::Energy
        )));

        let mut policy = gd_model::build_policy::CompiledBuildPolicy::default();
        policy
            .augments
            .frozen
            .insert(gd_model::items::Slot::Head, Some("frozen-augment".into()));
        policy
            .components
            .frozen
            .insert(gd_model::items::Slot::Head, Some("frozen-component".into()));
        let selected = gd_model::build_policy::Subsystem::ALL.into_iter().collect();
        let context = NeighborhoodApplicabilityContext {
            selected_subsystems: &selected,
            policy: Some(&policy),
            ..context
        };
        let report = applicable_neighborhood_actions(&context);
        assert!(report.inapplicable.iter().any(|row| {
            row.action
                == NeighborhoodAction::new(DestroyKind::ComponentsAugments, RepairKind::Energy)
                && row.reason == Some(InapplicabilityReason::NoCandidatePool)
        }));
    }

    #[test]
    fn neighborhood_telemetry_merges_by_stable_action_key() {
        let action = NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear);
        let mut left = NeighborhoodTelemetry::default();
        left.record_applicability(action, None);
        left.action_mut(action).accepted = 2;
        let mut right = NeighborhoodTelemetry::default();
        right.record_applicability(action, Some(InapplicabilityReason::NoCandidatePool));
        right.action_mut(action).accepted = 3;
        left.reconcile(&right).unwrap();
        let row = &left.actions[&action.stable_id()];
        assert_eq!(row.considered, 2);
        assert_eq!(row.applicable, 1);
        assert_eq!(row.inapplicable[&InapplicabilityReason::NoCandidatePool], 1);
        assert_eq!(row.accepted, 5);

        let mismatch = NeighborhoodAction::new(DestroyKind::ResistDeficit, RepairKind::KernelGear);
        let mut other = NeighborhoodActionTelemetry::new(mismatch);
        other.accepted = 1;
        assert!(left.action_mut(action).merge(&other).is_err());
    }

    #[test]
    fn action_attempt_observation_preserves_typed_result_and_work_delta() {
        let action = NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear);
        let before = gd_evaluator::cache::WorkSnapshot {
            allocator_probes: 7,
            full_evaluator_requests: 2,
            ..Default::default()
        };
        let after = gd_evaluator::cache::WorkSnapshot {
            allocator_probes: 19,
            full_evaluator_requests: 5,
            ..Default::default()
        };
        let observation = ActionAttemptObservation {
            action_id: action.stable_id(),
            outcome: ActionAttemptOutcome::Improved,
            censor_reason: None,
            before_hash: 11,
            after_hash: Some(29),
            before_fitness: 2.0,
            after_fitness: Some(3.5),
            fitness_delta: Some(1.5),
            before_objective: 4.5,
            after_objective: Some(7.25),
            objective_delta: Some(2.75),
            work: after.saturating_delta(before),
            wall_time: Duration::from_millis(13),
            distinct_candidate: true,
            improving: true,
            accepted: true,
            stages: ActionStageBreakdown::default(),
        };
        let mut telemetry = NeighborhoodTelemetry::default();
        telemetry.enable_attempt_observations();
        telemetry.record_attempt_observation(observation);
        let recorded = &telemetry.attempt_observations.as_ref().unwrap()[0];
        assert_eq!(recorded.action_id, action.stable_id());
        assert_eq!(recorded.outcome, ActionAttemptOutcome::Improved);
        assert_eq!(recorded.before_hash, 11);
        assert_eq!(recorded.after_hash, Some(29));
        assert_eq!(recorded.before_fitness, 2.0);
        assert_ne!(
            recorded.before_fitness, recorded.before_objective,
            "controller fitness and raw objective must remain distinct"
        );
        assert_eq!(recorded.after_fitness, Some(3.5));
        assert_eq!(recorded.fitness_delta, Some(1.5));
        assert_eq!(recorded.after_objective, Some(7.25));
        assert_eq!(recorded.objective_delta, Some(2.75));
        assert_eq!(recorded.work.allocator_probes, 12);
        assert_eq!(recorded.work.full_evaluator_requests, 3);
        assert!(recorded.distinct_candidate && recorded.improving && recorded.accepted);
        let encoded = serde_json::to_vec(recorded).expect("action telemetry JSON");
        let decoded: ActionAttemptObservation =
            serde_json::from_slice(&encoded).expect("action telemetry JSON round trip");
        assert_eq!(*recorded, decoded);
        let mut legacy = serde_json::to_value(recorded).expect("legacy action telemetry JSON");
        legacy
            .as_object_mut()
            .expect("action observation object")
            .remove("stages");
        let legacy_decoded: ActionAttemptObservation =
            serde_json::from_value(legacy).expect("legacy action telemetry compatibility");
        assert_eq!(legacy_decoded.stages, ActionStageBreakdown::default());

        let censored = ActionAttemptObservation {
            action_id: action.stable_id(),
            outcome: ActionAttemptOutcome::Rejected,
            censor_reason: Some(KernelRepairStatus::Limit),
            before_hash: 29,
            after_hash: None,
            before_fitness: 3.5,
            after_fitness: None,
            fitness_delta: None,
            before_objective: 7.25,
            after_objective: None,
            objective_delta: None,
            work: Default::default(),
            wall_time: Duration::ZERO,
            distinct_candidate: false,
            improving: false,
            accepted: false,
            stages: ActionStageBreakdown::default(),
        };
        assert!(censored.after_hash.is_none());
        assert!(censored.after_fitness.is_none());
        assert!(censored.fitness_delta.is_none());
        assert!(censored.after_objective.is_none());
        assert!(censored.objective_delta.is_none());

        let mut disabled = NeighborhoodTelemetry::default();
        disabled.record_attempt_observation(observation);
        assert!(
            disabled.attempt_observations.is_none(),
            "disabled observation collection must not retain objective records"
        );

        let mut merged = NeighborhoodTelemetry::default();
        merged.enable_attempt_observations();
        merged.merge(&telemetry).unwrap();
        assert_eq!(merged.attempt_observations.unwrap().len(), 1);
    }

    #[test]
    fn neighborhood_kind_ids_are_explicit_and_stable() {
        assert_eq!(DestroyKind::RandomSlots.stable_id(), 1);
        assert_eq!(DestroyKind::ComponentsAugments.stable_id(), 6);
        assert_eq!(RepairKind::ConstraintFirst.stable_id(), 1);
        assert_eq!(RepairKind::FarmabilityRepair.stable_id(), 11);
        assert_eq!(RepairKind::KernelGear.stable_id(), 12);

        let first = NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear);
        let second = NeighborhoodAction::new(DestroyKind::ResistDeficit, RepairKind::KernelGear);
        assert_eq!(first.stable_id(), 0x010c);
        assert_eq!(second.stable_id(), 0x020c);
        assert_ne!(first.stable_id(), second.stable_id());
        assert_eq!(first.name(), ("random_slots", "kernel_gear"));
    }

    #[test]
    fn kernel_gear_compatibility_is_limited_to_gear_destroy_scopes() {
        for destroy in KERNEL_GEAR_DESTROYS {
            assert!(
                NeighborhoodAction::new(destroy, RepairKind::KernelGear).is_compatible(),
                "kernel_gear should accept {}",
                destroy.name()
            );
        }
        for destroy in [
            DestroyKind::SkillBranch,
            DestroyKind::DevotionRegion,
            DestroyKind::ComponentsAugments,
        ] {
            assert!(
                !NeighborhoodAction::new(destroy, RepairKind::KernelGear).is_compatible(),
                "kernel_gear must reject {}",
                destroy.name()
            );
        }

        // Existing operators retain the current independent Cartesian pool.
        for destroy in DestroyKind::ALL {
            for repair in RepairKind::EXISTING {
                assert!(NeighborhoodAction::new(destroy, repair).is_compatible());
            }
        }
    }

    #[test]
    fn kernel_gear_descriptor_has_explicit_downstream_stage_mask() {
        let mask = NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::KernelGear)
            .downstream_stages();
        assert!(mask.allows(crate::constraint_kernel::CompositionStage::Addons));
        assert!(mask.allows(crate::constraint_kernel::CompositionStage::Attributes));
        assert!(mask.allows(crate::constraint_kernel::CompositionStage::Skills));

        let ordinary = NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam)
            .downstream_stages();
        assert!(!ordinary.allows(crate::constraint_kernel::CompositionStage::Addons));
        assert!(!ordinary.allows(crate::constraint_kernel::CompositionStage::Attributes));
        assert!(!ordinary.allows(crate::constraint_kernel::CompositionStage::Skills));
    }

    /// the direction bias multiplies the roulette selection of the
    /// operators whose signature overlaps the direction, so the four
    /// target-cell bias menus (survival -> defensive slot packages, buttons
    /// -> rotation branches, farm -> affix burden, clear -> AoE
    /// skills/devotions) demonstrably shift the operator distribution.
    #[test]
    fn direction_bias_shifts_operator_selection_weights() {
        let destroys = [
            "random_slots",
            "resist_deficit",
            "set_package",
            "skill_branch",
            "devotion_region",
            "components_augments",
        ];
        let repairs = [
            "constraint_first",
            "set_completion",
            "skills_exact",
            "skills_greedy",
            "devotions",
            "gear_beam",
            "attributes",
            "energy",
            "button_burden",
            "attrs_gear_joint",
            "farmability_repair",
        ];
        let neutral = AlnsController::new(1, 100.0, &destroys, &repairs, false);
        let multiplier = |ctl: &AlnsController, name: &str| ctl.selection_multiplier(name);
        let over = |dir: [f32; 8]| {
            let mut c = AlnsController::new(1, 100.0, &destroys, &repairs, false);
            c.set_bias(dir, 4.0);
            c
        };
        // Menu 1: survival direction boosts the defensive-slot-package ops.
        let mut surv = [0.0f32; 8];
        surv[2] = 1.0;
        let c = over(surv);
        assert_eq!(multiplier(&neutral, "resist_deficit"), 1.0);
        assert_eq!(multiplier(&neutral, "skill_branch"), 1.0);
        assert!(multiplier(&c, "resist_deficit") > multiplier(&c, "skill_branch"));
        assert!(
            (multiplier(&c, "resist_deficit") - 5.0).abs() < 1e-6,
            "1 + 4 x 1.0"
        );
        // Menu 2: buttons direction boosts the rotation-branch ops.
        let mut btn = [0.0f32; 8];
        btn[5] = 1.0;
        let c = over(btn);
        assert!(
            multiplier(&c, "skill_branch") > multiplier(&c, "set_completion"),
            "rotation branches over set structure"
        );
        // Menu 3: farm direction boosts the affix-burden ops (the
        // farmability repair's signature is farm-only).
        let mut farm = [0.0f32; 8];
        farm[7] = 1.0;
        let c = over(farm);
        assert!(
            multiplier(&c, "farmability_repair") > multiplier(&c, "skills_exact"),
            "farmability repair is the farm menu's spearhead"
        );
        // Menu 4: clear direction boosts the AoE-skill/devotion ops.
        let mut clear = [0.0f32; 8];
        clear[1] = 1.0;
        let c = over(clear);
        assert!(
            multiplier(&c, "devotions") > multiplier(&c, "gear_beam"),
            "devotions over the gear beam under the clear direction"
        );
        // A neutral direction is a no-op, and a zero vector resets the bias.
        let mut c = over(surv);
        c.set_bias([0.0f32; 8], 4.0);
        assert!(c.bias().is_neutral());
        assert_eq!(c.selection_multiplier("resist_deficit"), 1.0);
        // The biased roulette actually samples: a heavily biased controller
        // picks the target operator overwhelmingly often.
        let mut c = over(farm);
        let mut uses = 0u64;
        for _ in 0..2000 {
            if c.choose_repair()
                == repairs
                    .iter()
                    .position(|n| *n == "farmability_repair")
                    .unwrap()
            {
                uses += 1;
            }
        }
        assert!(
            uses > 400,
            "the farm direction must dominate the roulette: {uses}/2000"
        );
        assert_eq!(c.stats().bias_events, 1, "one bias event recorded");
    }

    #[test]
    fn operator_signatures_cover_the_full_pools() {
        let destroys = [
            "random_slots",
            "resist_deficit",
            "set_package",
            "skill_branch",
            "devotion_region",
            "components_augments",
        ];
        let repairs = [
            "constraint_first",
            "set_completion",
            "skills_exact",
            "skills_greedy",
            "devotions",
            "gear_beam",
            "attributes",
            "energy",
            "button_burden",
            "attrs_gear_joint",
            "farmability_repair",
        ];
        for name in destroys.iter().chain(repairs.iter()) {
            let sig = operator_signature(name);
            assert!(
                sig.iter().any(|v| *v > 0.0),
                "{name} must carry a documented direction signature"
            );
            let total: f32 = sig.iter().sum();
            assert!((total - 1.0).abs() < 1e-6, "{name} signature normalizes");
        }
        assert_eq!(operator_signature("bogus"), [0.0; 8]);
    }

    #[test]
    fn typed_frontier_signals_bias_nonlegacy_metrics() {
        let destroys = ["random_slots", "resist_deficit", "set_package"];
        let repairs = ["attributes", "gear_beam", "farmability_repair"];
        for metric in [
            FrontierMetric::Life,
            FrontierMetric::Da,
            FrontierMetric::Armor,
            FrontierMetric::ChangeCost,
        ] {
            let mut controller = AlnsController::new(1, 100.0, &destroys, &repairs, false);
            controller.set_frontier_bias(metric, 4.0);
            assert_eq!(controller.bias().direction, [0.0; 8]);
            assert_eq!(controller.bias().frontier_metric, Some(metric));
            assert!(
                controller
                    .selection_multiplier("attributes")
                    .max(controller.selection_multiplier("gear_beam"))
                    .max(controller.selection_multiplier("farmability_repair"))
                    > 1.0,
                "typed signal must affect {metric:?}"
            );
        }
    }

    #[test]
    fn operator_availability_excludes_frozen_domains_from_roulette() {
        let destroys = ["gear", "skills"];
        let repairs = ["gear-repair", "skill-repair"];
        let mut controller = AlnsController::new(7, 100.0, &destroys, &repairs, false);
        controller.set_operator_availability("skills", false);
        controller.set_operator_availability("skill-repair", false);
        for _ in 0..128 {
            assert_eq!(controller.choose_destroy(), 0);
            assert_eq!(controller.choose_repair(), 0);
        }
    }

    #[test]
    fn study_selectors_use_the_same_enabled_operator_set() {
        let destroys = ["d0", "d1", "d2"];
        let repairs = ["r0", "r1", "r2"];
        let mut uniform = AlnsController::new(7, 100.0, &destroys, &repairs, false);
        uniform.set_operator_availability("d1", false);
        uniform.set_operator_availability("r1", false);
        for _ in 0..128 {
            let (destroy, repair) = uniform.choose_pair(KernelSelector::Uniform);
            assert_ne!(destroy, 1);
            assert_ne!(repair, 1);
        }
        let mut round_robin = AlnsController::new(7, 100.0, &destroys, &repairs, false);
        round_robin.set_operator_availability("d1", false);
        round_robin.set_operator_availability("r1", false);
        let observed: Vec<_> = (0..4)
            .map(|_| round_robin.choose_pair(KernelSelector::RoundRobin))
            .collect();
        assert_eq!(observed, vec![(0, 0), (2, 2), (0, 0), (2, 2)]);
    }

    fn joint_actions() -> [NeighborhoodAction; 3] {
        [
            NeighborhoodAction::new(DestroyKind::RandomSlots, RepairKind::GearBeam),
            NeighborhoodAction::new(DestroyKind::ResistDeficit, RepairKind::GearBeam),
            NeighborhoodAction::new(DestroyKind::SetPackage, RepairKind::KernelGear),
        ]
    }

    fn joint_controller(seed: u64) -> AlnsController {
        AlnsController::new(
            seed,
            100.0,
            &["random_slots", "resist_deficit"],
            &["gear_beam"],
            false,
        )
    }

    #[test]
    fn uniform_joint_selection_is_seed_deterministic_and_typed_on_empty() {
        let actions = joint_actions();
        let mut left = joint_controller(44);
        let mut right = joint_controller(44);
        let left_choices: Vec<_> = (0..32)
            .map(|_| {
                left.choose_joint_action(JointActionSelector::Uniform, &actions)
                    .unwrap()
            })
            .collect();
        let right_choices: Vec<_> = (0..32)
            .map(|_| {
                right
                    .choose_joint_action(JointActionSelector::Uniform, &actions)
                    .unwrap()
            })
            .collect();
        assert_eq!(left_choices, right_choices);
        assert!(
            left.choose_joint_action(JointActionSelector::Uniform, &[])
                .is_err_and(|error| error == JointActionSelectionError::EmptyApplicableSet)
        );
    }

    #[test]
    fn adaptive_joint_weights_follow_segments_and_keep_a_floor() {
        let actions = joint_actions();
        let mut controller = joint_controller(45);
        let winner = controller
            .choose_joint_action(JointActionSelector::Adaptive, &actions)
            .unwrap();
        controller.record_joint_action(winner, Outcome::NewBest);
        let loser = actions
            .iter()
            .copied()
            .find(|action| *action != winner)
            .unwrap();
        controller
            .choose_joint_action(JointActionSelector::Adaptive, &[loser])
            .unwrap();
        controller.record_joint_action(loser, Outcome::Rejected);
        assert_eq!(controller.joint_action_weight(winner), Some(1.0));
        for _ in 0..99 {
            controller.record(
                0,
                0,
                Outcome::Rejected,
                0,
                0,
                Duration::ZERO,
                Duration::ZERO,
                false,
                false,
            );
            controller.iteration();
        }
        assert_eq!(controller.joint_action_weight(winner), Some(1.0));
        controller.record(
            0,
            0,
            Outcome::Rejected,
            0,
            0,
            Duration::ZERO,
            Duration::ZERO,
            false,
            false,
        );
        controller.iteration();
        assert!(controller.joint_action_weight(winner).unwrap() > MIN_WEIGHT);
        assert_eq!(controller.joint_action_weight(loser), Some(MIN_WEIGHT));
        assert_eq!(
            controller.joint_action_telemetry().actions[&winner.id()].reward,
            3.0
        );
    }

    #[test]
    fn ucb_cold_starts_in_action_id_order_and_uses_bounded_rewards() {
        let actions = joint_actions();
        let mut controller = joint_controller(46);
        let first = controller
            .choose_joint_action(JointActionSelector::Ucb, &actions)
            .unwrap();
        assert_eq!(first, actions[0]);
        controller.record_joint_action(first, Outcome::NewBest);
        let second = controller
            .choose_joint_action(JointActionSelector::Ucb, &actions)
            .unwrap();
        assert_eq!(second, actions[1]);
        controller.record_joint_action(second, Outcome::Accepted);
        let third = controller
            .choose_joint_action(JointActionSelector::Ucb, &actions)
            .unwrap();
        assert_eq!(third, actions[2]);
        controller.record_joint_action(third, Outcome::Improved);

        let expected = 1.0 + (2.0 * (3.0f32).ln()).sqrt();
        assert!((controller.joint_action_ucb_score(first).unwrap() - expected).abs() < 1e-6);
        // Make all scores equal to exercise the stable lower-ID tie break.
        let mut tie = joint_controller(47);
        for action in actions {
            tie.choose_joint_action(JointActionSelector::Ucb, &[action])
                .unwrap();
            tie.record_joint_action(action, Outcome::Rejected);
        }
        assert_eq!(
            tie.choose_joint_action(JointActionSelector::Ucb, &actions)
                .unwrap(),
            actions[0]
        );
    }

    #[test]
    fn joint_action_history_survives_temporary_inapplicability() {
        let actions = joint_actions();
        let mut controller = joint_controller(48);
        let action = controller
            .choose_joint_action(JointActionSelector::Ucb, &actions[..1])
            .unwrap();
        controller.record_joint_action(action, Outcome::NewBest);
        assert!(
            controller
                .choose_joint_action(JointActionSelector::Ucb, &actions[1..])
                .is_ok()
        );
        assert_eq!(controller.joint_action_states()[&action.id()].selected, 1);
        let selected = controller
            .choose_joint_action(JointActionSelector::Ucb, &actions[..1])
            .unwrap();
        assert_eq!(selected, action);
        assert_eq!(controller.joint_action_states()[&action.id()].reward, 3.0);
    }

    #[test]
    fn all_joint_selectors_use_only_the_same_applicable_set() {
        let actions = joint_actions();
        let subset = [actions[0], actions[2]];
        for selector in [
            JointActionSelector::Uniform,
            JointActionSelector::Adaptive,
            JointActionSelector::Ucb,
        ] {
            let mut controller = joint_controller(49);
            for _ in 0..64 {
                assert!(
                    subset.contains(&controller.choose_joint_action(selector, &subset).unwrap())
                );
            }
        }
    }

    #[test]
    fn kernel_repair_is_opt_in_and_bounds_are_checked() {
        assert!(
            crate::search::SearchConfig::default()
                .kernel_repair
                .is_none()
        );
        assert!(KernelRepairConfig::default().validate().is_ok());
        assert!(
            KernelRepairConfig {
                min_free_slots: 1,
                ..KernelRepairConfig::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            KernelRepairConfig {
                max_base_changes: 5,
                ..KernelRepairConfig::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            KernelRepairConfig {
                max_evaluator_requests: 1,
                max_allocator_probes: 1,
                ..KernelRepairConfig::default()
            }
            .validate()
            .is_err()
        );
        assert_eq!(
            crate::search::SearchEngine::REPAIR_OPERATORS.last(),
            Some(&"farmability_repair")
        );
        assert_eq!(
            crate::search::SearchEngine::KERNEL_REPAIR_OPERATORS.last(),
            Some(&"kernel_gear")
        );
    }

    #[test]
    fn kernel_stats_merge_keeps_chain_best_time_order() {
        let mut first = KernelRepairStats::default();
        first
            .chain_best_events
            .push((3, Duration::from_millis(8), 11.0));
        let mut second = KernelRepairStats {
            attempts: 2,
            ..Default::default()
        };
        second
            .chain_best_events
            .push((7, Duration::from_millis(15), 12.0));
        first.merge(&second);
        assert_eq!(first.attempts, 2);
        assert_eq!(first.chain_best_events.len(), 2);
        assert!(first.chain_best_events[0].1 <= first.chain_best_events[1].1);
        assert!(first.chain_best_events[0].2 < first.chain_best_events[1].2);
    }

    #[test]
    fn kernel_stats_merge_keeps_earliest_crossing() {
        let mut first = KernelRepairStats {
            first_cross_event: Some((8, "a".into(), "a".into())),
            ..Default::default()
        };
        let second = KernelRepairStats {
            first_cross_event: Some((3, "b".into(), "b".into())),
            ..Default::default()
        };
        first.merge(&second);
        assert_eq!(
            first.first_cross_event.as_ref().map(|event| event.0),
            Some(3)
        );
    }
}
