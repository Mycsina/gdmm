//! Production Layer-1 feasibility service.
//!
//! This module is the adapter between the ordinary gdmm model and the
//! solver-independent model in `gd-constraints`.  The adapter owns all game
//! data projection and all authoritative gates.  The backend only sees a
//! binary model and can never become an alternate game validator.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use gd_constraints::{
    BackendDiagnostics, CANONICAL_SLOTS, FeasibilityBackend, GearAssignment, GearCandidate,
    KernelOutcome, KernelTelemetry, Layer1Request, RESISTANCES, Resistance, ResourceVector,
    SetTier, SolveLimits, WeaponKind,
};
use gd_evaluator::build::{Evaluator, fold_build_base};
use gd_evaluator::quality::{BuildConstraints, ConstraintReport};
use gd_model::build_policy::{CompiledBuildPolicy, CompiledSlotBase};
use gd_model::build_spec::Build;
use gd_model::charsheet::{self, CharConfig};
use gd_model::damage;
use gd_model::items::{self, Item, ItemDb, SetRecord, Slot};
use gd_model::validation::{BuildValidator, BuildViolation};

/// Candidate input for one canonical slot.  Candidate semantics always come
/// from the authoritative `ItemDb`; callers provide record paths only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer1Candidates(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layer1Error {
    InvalidRequest { code: &'static str, message: String },
    UnsupportedPolicy { code: &'static str, message: String },
    UnsupportedConstraint { code: &'static str, message: String },
    UnsupportedField { code: &'static str, message: String },
    Translation { code: &'static str, message: String },
    AuthoritativeRejection { code: &'static str, message: String },
}

impl std::fmt::Display for Layer1Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest { code, message }
            | Self::UnsupportedPolicy { code, message }
            | Self::UnsupportedConstraint { code, message }
            | Self::UnsupportedField { code, message }
            | Self::Translation { code, message }
            | Self::AuthoritativeRejection { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

impl std::error::Error for Layer1Error {}

/// All context needed to solve and validate one Layer-1 request.
pub struct Layer1ServiceRequest<'a> {
    pub template: Build,
    pub candidates: BTreeMap<Slot, Layer1Candidates>,
    /// Base decisions fixed by the caller (for repair, usually the slots not
    /// selected for destruction). Policy pins are merged with these and a
    /// conflicting pin is rejected before solver work begins.
    pub fixed: BTreeMap<Slot, String>,
    pub policy: Option<&'a CompiledBuildPolicy>,
    pub baseline: Option<&'a Build>,
    pub constraints: &'a BuildConstraints,
    pub evaluator: &'a Evaluator<'a>,
    pub character: &'a CharConfig,
    pub validator: &'a BuildValidator<'a>,
    pub limits: SolveLimits,
}

/// Disposition of non-modeled per-slot state during translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateDisposition {
    PreservedFrozen,
    PreservedIndependentlyFrozen,
    ClearedFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotDisposition {
    pub prefix: StateDisposition,
    pub suffix: StateDisposition,
    pub component: StateDisposition,
    pub augment: StateDisposition,
    pub rolls: StateDisposition,
    pub relic_bonus: StateDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranslationDisposition {
    pub slots: BTreeMap<Slot, SlotDisposition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthoritativeGates {
    pub complete: bool,
    pub validator: bool,
    pub policy: bool,
    pub requirements: bool,
    pub constraint_report: bool,
    pub set_parity: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Layer1Validated {
    pub build: Build,
    pub gates: AuthoritativeGates,
    pub translation: TranslationDisposition,
    pub constraint_report: ConstraintReport,
    pub telemetry: KernelTelemetry,
}

#[derive(Debug, Clone)]
pub enum Layer1Outcome {
    Validated(Layer1Validated),
    InvalidRequest {
        error: Layer1Error,
    },
    Infeasible {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
    Limit {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
    BackendFailure {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
    TranslationFailure {
        error: Layer1Error,
        telemetry: KernelTelemetry,
    },
    AuthoritativeRejection {
        error: Layer1Error,
        gates: AuthoritativeGates,
        build: Build,
        translation: TranslationDisposition,
        telemetry: KernelTelemetry,
    },
}

/// Solver-independent service boundary.  `B` is deliberately supplied by
/// the caller so tests and a future backend can replace HiGHS without
/// changing model extraction or authoritative validation.
#[derive(Debug, Clone)]
pub struct ConstraintKernel<B> {
    backend: B,
}

impl<B> ConstraintKernel<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B: FeasibilityBackend> ConstraintKernel<B> {
    pub fn solve(&mut self, request: &Layer1ServiceRequest<'_>) -> Layer1Outcome {
        let started = Instant::now();
        let model_request = match extract_request(request) {
            Ok(r) => r,
            Err(error) => return Layer1Outcome::InvalidRequest { error },
        };
        let mut sink = gd_constraints::VecEventSink::default();
        let solved = match gd_constraints::solve_layer1(
            &model_request,
            &mut self.backend,
            request.limits,
            &mut sink,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return Layer1Outcome::InvalidRequest {
                    error: Layer1Error::InvalidRequest {
                        code: "MODEL_REQUEST",
                        message: error.to_string(),
                    },
                };
            }
        };
        match solved {
            KernelOutcome::Infeasible {
                diagnostics,
                telemetry,
            } => Layer1Outcome::Infeasible {
                diagnostics,
                telemetry,
            },
            KernelOutcome::Limit {
                diagnostics,
                telemetry,
            } => Layer1Outcome::Limit {
                diagnostics,
                telemetry,
            },
            KernelOutcome::BackendFailure {
                diagnostics,
                telemetry,
            } => Layer1Outcome::BackendFailure {
                diagnostics,
                telemetry,
            },
            KernelOutcome::Solved {
                assignment,
                telemetry,
            } => {
                let (build, disposition) = match translate_build(request, &assignment) {
                    Ok(value) => value,
                    Err(error) => {
                        return Layer1Outcome::TranslationFailure { error, telemetry };
                    }
                };
                let (gates, report) = authoritative_gates(request, &model_request, &build);
                if gates.complete
                    && gates.validator
                    && gates.policy
                    && gates.requirements
                    && gates.constraint_report
                    && gates.set_parity
                {
                    Layer1Outcome::Validated(Layer1Validated {
                        build,
                        gates,
                        translation: disposition,
                        constraint_report: report.expect("complete gate computes a report"),
                        telemetry,
                    })
                } else {
                    Layer1Outcome::AuthoritativeRejection {
                        error: Layer1Error::AuthoritativeRejection {
                            code: "GATE_FAILED",
                            message: gates.violations.join("; "),
                        },
                        gates,
                        build,
                        translation: disposition,
                        telemetry,
                    }
                }
            }
        }
        .with_elapsed(started.elapsed())
    }
}

// Keep the timing observation available to callers without adding timing to
// the stable backend telemetry contract.  The current implementation records
// backend wall time there; this helper intentionally does not change outcomes.
trait OutcomeElapsed {
    fn with_elapsed(self, _elapsed: std::time::Duration) -> Self;
}
impl OutcomeElapsed for Layer1Outcome {
    fn with_elapsed(self, _elapsed: std::time::Duration) -> Self {
        self
    }
}

fn extract_request(request: &Layer1ServiceRequest<'_>) -> Result<Layer1Request, Layer1Error> {
    reject_unsupported(request)?;
    let mut domains = BTreeMap::new();
    for &slot in CANONICAL_SLOTS {
        let Some(input) = request.candidates.get(&slot) else {
            return Err(Layer1Error::InvalidRequest {
                code: "MISSING_DOMAIN",
                message: format!("missing candidate domain for {}", slot.name()),
            });
        };
        let mut candidates = input
            .0
            .iter()
            .map(|path| {
                authoritative_candidate(request.evaluator, request.evaluator.vocab, slot, path)
            })
            .collect::<Result<Vec<_>, _>>()?;
        filter_fixed_addons(request, slot, &mut candidates)?;
        if candidates.is_empty() {
            return Err(Layer1Error::InvalidRequest {
                code: "EMPTY_DOMAIN",
                message: format!("empty candidate domain for {}", slot.name()),
            });
        }
        domains.insert(slot, candidates);
    }

    let mut fixed = BTreeMap::new();
    let mut forbidden = BTreeSet::new();
    if let Some(policy) = request.policy {
        for (&slot, state) in &policy.gear.base {
            match state {
                CompiledSlotBase::Free => {}
                CompiledSlotBase::Frozen(path) => {
                    let Some(path) = path else {
                        return Err(Layer1Error::UnsupportedPolicy {
                            code: "FROZEN_EMPTY_BASE",
                            message: format!("policy requires an item in {}", slot.name()),
                        });
                    };
                    fixed.insert(slot, path.clone());
                }
                CompiledSlotBase::Required(path) => {
                    fixed.insert(slot, path.clone());
                }
            }
        }
    }
    for (slot, path) in &request.fixed {
        if let Some(existing) = fixed.get(slot)
            && existing != path
        {
            return Err(Layer1Error::InvalidRequest {
                code: "CONFLICTING_FIXED_DECISION",
                message: format!(
                    "fixed decision for {} conflicts with compiled policy",
                    slot.name()
                ),
            });
        }
        fixed.insert(*slot, path.clone());
    }
    // A baseline is used only for the neutral change-count tie-break.  The
    // policy itself remains authoritative after translation.
    let baseline = request
        .baseline
        .map(|build| {
            CANONICAL_SLOTS
                .iter()
                .filter_map(|slot| build.gear.items.get(slot).map(|p| (*slot, p.clone())))
                .collect()
        })
        .unwrap_or_default();
    let mut base_resistances = [0_i64; 9];
    let mut base = vec![0.0; request.evaluator.vocab.len()];
    charsheet::fold_character(&mut base, request.evaluator.vocab, request.character);
    request
        .evaluator
        .fold_skills(&mut base, &mut [], &request.template);
    request
        .evaluator
        .fold_devotions(&mut base, &mut [], &request.template);
    add_resistance_vector(&mut base_resistances, &base, request.evaluator);
    add_fixed_state_resistances(&mut base_resistances, request)?;
    let mut resistance_floors = [0_i64; 9];
    let adjustment = request.constraints.difficulty.resistance_adjustment();
    for (index, &resistance) in RESISTANCES.iter().enumerate() {
        let damage_type = resistance_damage_type(resistance);
        let floor = request.constraints.min_resists[damage_type as usize];
        resistance_floors[index] = if floor <= 0.0 {
            0
        } else {
            ((floor - adjustment[damage_type as usize]) * 1000.0).round() as i64
        };
    }
    let set_tiers = extract_set_tiers(request.evaluator.sets, request.evaluator.vocab, &domains)?;
    // The explicit model has no representation for legacy fragment locks.
    // Keep all candidate identities available and let the authoritative policy
    // gate reject a violating complete build.
    let _ = &mut forbidden;
    let max_base_changes = request
        .policy
        .and_then(|p| p.change_budgets.max_gear_base_changes);
    model_request_for(
        domains,
        fixed,
        forbidden,
        baseline,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    )
}

fn model_request_for(
    domains: BTreeMap<Slot, Vec<GearCandidate>>,
    fixed: BTreeMap<Slot, String>,
    forbidden: BTreeSet<String>,
    baseline: BTreeMap<Slot, String>,
    max_base_changes: Option<u32>,
    base_resistances: ResourceVector,
    resistance_floors: ResourceVector,
    set_tiers: BTreeMap<String, Vec<SetTier>>,
) -> Result<Layer1Request, Layer1Error> {
    Ok(Layer1Request {
        domains,
        fixed,
        forbidden,
        baseline,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    })
}

fn reject_unsupported(request: &Layer1ServiceRequest<'_>) -> Result<(), Layer1Error> {
    let c = request.constraints;
    let mut fixed_base = vec![0.0; request.evaluator.vocab.len()];
    charsheet::fold_character(&mut fixed_base, request.evaluator.vocab, request.character);
    request
        .evaluator
        .fold_skills(&mut fixed_base, &mut [], &request.template);
    request
        .evaluator
        .fold_devotions(&mut fixed_base, &mut [], &request.template);
    for (index, value) in fixed_base.iter().enumerate() {
        let name = request.evaluator.vocab.name(index as u16);
        if *value != 0.0 && name.starts_with("defensive") && name.ends_with("Modifier") {
            return Err(Layer1Error::UnsupportedField {
                code: "FIXED_DEFENSIVE_MODIFIER",
                message: format!("{name} is not exact in the additive Layer-1 model"),
            });
        }
    }
    let unsupported_constraint = c.min_overcap.iter().any(|v| *v != 0.0)
        || c.max_overcap.iter().any(|v| *v != 0.0)
        || c.min_life != 0.0
        || c.min_da != 0.0
        || c.min_armor != 0.0
        || c.min_absorption != 0.0
        || c.max_energy_deficit_per_second.is_some()
        || c.max_burst_deficit_seconds.is_some()
        || c.max_recovery_seconds.is_some()
        || c.actives_range.is_some()
        || c.max_rotation_buttons.is_some()
        || c.max_ground_targeted.is_some()
        || c.require_movement_skill
        || c.max_apm.is_some();
    if unsupported_constraint {
        return Err(Layer1Error::UnsupportedConstraint {
            code: "NON_LAYER1_FLOOR",
            message: "Layer 1 supports only the nine additive resistance floors".into(),
        });
    }
    if let Some(policy) = request.policy {
        if policy.change_budgets.max_component_changes.is_some()
            || policy.change_budgets.max_augment_changes.is_some()
        {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "NON_BASE_CHANGE_BUDGET",
                message: "Layer 1 models only the base-gear change budget".into(),
            });
        }
        if !policy.gear.legacy_locks.is_empty() {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "LEGACY_LOCK",
                message: "legacy item-name locks are not represented by Layer 1".into(),
            });
        }
        if policy
            .gear
            .relic_bonus
            .as_ref()
            .is_some_and(|_| !is_base_fixed(request, Slot::Relic))
        {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "FREE_RELIC_BONUS",
                message: "a frozen relic bonus with a free relic base is unsupported".into(),
            });
        }
        for (&slot, expected) in &policy.gear.prefix {
            if request.template.gear.prefix.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_PREFIX_MISMATCH",
                    message: format!("template prefix in {} does not match policy", slot.name()),
                });
            }
        }
        for (&slot, expected) in &policy.gear.suffix {
            if request.template.gear.suffix.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_SUFFIX_MISMATCH",
                    message: format!("template suffix in {} does not match policy", slot.name()),
                });
            }
        }
        for (&slot, expected) in &policy.components.frozen {
            if request.template.gear.component.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_COMPONENT_MISMATCH",
                    message: format!(
                        "template component in {} does not match policy",
                        slot.name()
                    ),
                });
            }
        }
        for (&slot, expected) in &policy.augments.frozen {
            if request.template.gear.augment.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_AUGMENT_MISMATCH",
                    message: format!("template augment in {} does not match policy", slot.name()),
                });
            }
        }
    }
    for &slot in CANONICAL_SLOTS {
        let has_roll_identity = request
            .template
            .rolls
            .keys()
            .any(|name| slot.name().eq_ignore_ascii_case(name));
        let preserve_roll_identity = is_full_frozen(request, slot)
            || (request
                .policy
                .is_some_and(|policy| policy.gear.prefix.contains_key(&slot))
                && request
                    .policy
                    .is_some_and(|policy| policy.gear.suffix.contains_key(&slot)));
        if has_roll_identity && preserve_roll_identity {
            return Err(Layer1Error::UnsupportedField {
                code: "IMPORTED_ROLL_IDENTITY",
                message: format!(
                    "imported roll identity must be preserved in {}",
                    slot.name()
                ),
            });
        }
    }
    Ok(())
}

fn is_base_fixed(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    request.fixed.contains_key(&slot)
        || request
            .policy
            .and_then(|policy| policy.gear.base.get(&slot))
            .is_some_and(|state| !matches!(state, CompiledSlotBase::Free))
}

fn is_full_frozen(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    request
        .policy
        .and_then(|policy| policy.gear.base.get(&slot))
        .is_some_and(|state| matches!(state, CompiledSlotBase::Frozen(_)))
        && request
            .policy
            .is_some_and(|policy| policy.components.frozen.contains_key(&slot))
        && request
            .policy
            .is_some_and(|policy| policy.augments.frozen.contains_key(&slot))
}

fn preserve_affixes(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    is_full_frozen(request, slot)
        || request
            .policy
            .is_some_and(|policy| policy.gear.prefix.contains_key(&slot))
        || request
            .policy
            .is_some_and(|policy| policy.gear.suffix.contains_key(&slot))
}

fn filter_fixed_addons(
    request: &Layer1ServiceRequest<'_>,
    slot: Slot,
    candidates: &mut Vec<GearCandidate>,
) -> Result<(), Layer1Error> {
    let Some(policy) = request.policy else {
        return Ok(());
    };
    let prefix = policy.gear.prefix.get(&slot);
    let suffix = policy.gear.suffix.get(&slot);
    let component = policy.components.frozen.get(&slot);
    let augment = policy.augments.frozen.get(&slot);
    let fixed_base = is_base_fixed(request, slot);
    let old = std::mem::take(candidates);
    let mut filtered = Vec::with_capacity(old.len());
    for candidate in old {
        let Some(item) = find_item(request.evaluator.items, &candidate.id) else {
            continue;
        };
        let affix_ok =
            |value: Option<&Option<String>>, is_prefix: bool| -> Result<bool, Layer1Error> {
                let Some(value) = value else { return Ok(true) };
                let Some(path) = value else { return Ok(true) };
                let Some(affix) = request.evaluator.find_affix(path) else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "UNKNOWN_AFFIX",
                        message: format!("frozen affix {path} is not in ItemDb"),
                    });
                };
                Ok(
                    items::affix_reachable(request.evaluator.items, path, is_prefix, item)
                        && items::ascended_affix_allowed_on(request.evaluator.items, path, item)
                        && matches!(
                            item.classification,
                            items::Classification::Common
                                | items::Classification::Magical
                                | items::Classification::Rare
                        )
                        && affix.jitter >= 0.0,
                )
            };
        let addon_ok = |value: Option<&Option<String>>, pool: &str| -> Result<bool, Layer1Error> {
            let Some(value) = value else { return Ok(true) };
            let Some(path) = value else { return Ok(true) };
            let addon = if pool == "component" {
                request.evaluator.find_component(path)
            } else {
                request.evaluator.find_augment(path)
            }
            .ok_or_else(|| Layer1Error::InvalidRequest {
                code: "UNKNOWN_ADDON",
                message: format!("frozen {pool} {path} is not in ItemDb"),
            })?;
            Ok(items::addon_matches_item(addon, item))
        };
        if !affix_ok(prefix, true)?
            || !affix_ok(suffix, false)?
            || !addon_ok(component, "component")?
            || !addon_ok(augment, "augment")?
        {
            continue;
        }
        // A caller-fixed base is a base-only decision.  Independent policy
        // addon pins still apply, but stale template addons are not retained.
        let _ = fixed_base;
        filtered.push(candidate);
    }
    if filtered.is_empty() {
        return Err(Layer1Error::InvalidRequest {
            code: "ADDON_FILTER_EMPTY",
            message: format!(
                "fixed addon policy leaves no candidates for {}",
                slot.name()
            ),
        });
    }
    *candidates = filtered;
    Ok(())
}

fn add_fixed_state_resistances(
    output: &mut ResourceVector,
    request: &Layer1ServiceRequest<'_>,
) -> Result<(), Layer1Error> {
    for &slot in CANONICAL_SLOTS {
        let base_fixed = is_base_fixed(request, slot);
        let policy = request.policy;
        // Frozen slots preserve all state. BaseFrozen preserves only
        // independently frozen layers. A required/request-fixed base clears
        // non-modeled state unless a layer is independently frozen by policy.
        let fully_frozen = policy
            .and_then(|p| p.gear.base.get(&slot))
            .is_some_and(|state| matches!(state, CompiledSlotBase::Frozen(_)))
            && policy.is_some_and(|p| {
                p.components.frozen.contains_key(&slot) && p.augments.frozen.contains_key(&slot)
            });
        let keep_prefix = fully_frozen || policy.is_some_and(|p| p.gear.prefix.contains_key(&slot));
        let keep_suffix = fully_frozen || policy.is_some_and(|p| p.gear.suffix.contains_key(&slot));
        let keep_component =
            fully_frozen || policy.is_some_and(|p| p.components.frozen.contains_key(&slot));
        let keep_augment =
            fully_frozen || policy.is_some_and(|p| p.augments.frozen.contains_key(&slot));
        if !base_fixed && !(keep_prefix || keep_suffix || keep_component || keep_augment) {
            continue;
        }
        if keep_prefix {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.prefix.get(&slot),
                "prefix",
            )?;
        }
        if keep_suffix {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.suffix.get(&slot),
                "suffix",
            )?;
        }
        if keep_component {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.component.get(&slot),
                "component",
            )?;
        }
        if keep_augment {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.augment.get(&slot),
                "augment",
            )?;
        }
        if slot == Slot::Relic
            && (fully_frozen || policy.is_some_and(|p| p.gear.relic_bonus.is_some()))
        {
            if let Some(path) = request.template.gear.relic_bonus.as_deref() {
                let Some(item) = request
                    .evaluator
                    .items
                    .relic_bonuses
                    .iter()
                    .find(|i| i.path == path)
                else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "UNKNOWN_RELIC_BONUS",
                        message: format!("frozen relic bonus {path} is not in ItemDb"),
                    });
                };
                add_raw_resistances(output, &item.stats, request.evaluator.vocab)?;
            }
        }
    }
    Ok(())
}

fn add_optional_addon(
    output: &mut ResourceVector,
    request: &Layer1ServiceRequest<'_>,
    slot: Slot,
    path: Option<&String>,
    kind: &str,
) -> Result<(), Layer1Error> {
    let Some(path) = path else { return Ok(()) };
    let item = match kind {
        "prefix" | "suffix" => request.evaluator.find_affix(path),
        "component" => request.evaluator.find_component(path),
        "augment" => request.evaluator.find_augment(path),
        _ => None,
    }
    .ok_or_else(|| Layer1Error::InvalidRequest {
        code: "UNKNOWN_ADDON",
        message: format!("{kind} {path} in {} is not in ItemDb", slot.name()),
    })?;
    add_raw_resistances(output, &item.stats, request.evaluator.vocab)
}

fn authoritative_candidate(
    evaluator: &Evaluator<'_>,
    vocab: &gd_model::vocab::StatVocab,
    slot: Slot,
    path: &str,
) -> Result<GearCandidate, Layer1Error> {
    let items = evaluator.items;
    let item = find_item(items, path).ok_or_else(|| Layer1Error::InvalidRequest {
        code: "UNKNOWN_ITEM",
        message: format!("unknown item path {path}"),
    })?;
    if !items::item_fills_slot(item, slot) {
        return Err(Layer1Error::InvalidRequest {
            code: "SLOT_MISMATCH",
            message: format!("item {path} cannot fill {}", slot.name()),
        });
    }
    if !items.is_player_usable(&item.path) {
        return Err(Layer1Error::InvalidRequest {
            code: "NON_PLAYER_ITEM",
            message: format!("item {path} is not player-usable"),
        });
    }
    let mut resistances = [0_i64; 9];
    add_item_resistances(&mut resistances, &item.stats, vocab)?;
    let weapon_kind = items::one_hand_weapon_kind(item).map(|kind| match kind {
        items::OneHandWeaponKind::Melee => WeaponKind::Melee,
        items::OneHandWeaponKind::Ranged => WeaponKind::Ranged,
    });
    Ok(GearCandidate {
        id: item.path.clone(),
        slot,
        resistances,
        // Item::set is a denormalized convenience field. The evaluator's
        // precomputed SetRecord.members index is authoritative for all
        // memberships, including items in more than one set.
        set_memberships: evaluator
            .item_sets
            .get(&item.path)
            .cloned()
            .unwrap_or_default(),
        set: None,
        weapon_kind,
        two_handed: item.two_hand,
        dual_wield_melee: item.dual_wield_melee,
        dual_wield_ranged: item.dual_wield_ranged,
    })
}

fn extract_set_tiers(
    sets: &std::collections::HashMap<String, SetRecord>,
    vocab: &gd_model::vocab::StatVocab,
    domains: &BTreeMap<Slot, Vec<GearCandidate>>,
) -> Result<BTreeMap<String, Vec<SetTier>>, Layer1Error> {
    let used: BTreeSet<String> = domains
        .values()
        .flat_map(|domain| {
            domain
                .iter()
                .flat_map(|candidate| candidate.set_memberships.iter().cloned())
        })
        .collect();
    used.into_iter()
        .map(|path| {
            let record = sets.get(&path).ok_or_else(|| Layer1Error::InvalidRequest {
                code: "UNKNOWN_SET",
                message: format!("candidate set {path} has no SetRecord"),
            })?;
            let tiers = record
                .stats
                .iter()
                .enumerate()
                .map(|(index, stats)| -> Result<SetTier, Layer1Error> {
                    let mut resistances = [0_i64; 9];
                    // Set tiers are part of the same exact Layer-1 projection.
                    add_raw_resistances(&mut resistances, stats, vocab)?;
                    Ok(SetTier {
                        pieces: (index + 1) as u16,
                        resistances,
                        dual_wield_melee: record
                            .dual_wield_melee
                            .get(index)
                            .copied()
                            .unwrap_or(false),
                        dual_wield_ranged: record
                            .dual_wield_ranged
                            .get(index)
                            .copied()
                            .unwrap_or(false),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((path, tiers))
        })
        .collect()
}

fn add_item_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) -> Result<(), Layer1Error> {
    add_raw_resistances(output, stats, vocab)
}

fn add_raw_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) -> Result<(), Layer1Error> {
    for &(index, value) in stats {
        let name = vocab.name(index);
        if name.starts_with("defensive") && name.ends_with("Modifier") {
            return Err(Layer1Error::UnsupportedField {
                code: "DEFENSIVE_MODIFIER",
                message: format!("{name} is not additive in Layer 1"),
            });
        }
        add_resistance_stat(output, name, value);
    }
    Ok(())
}

fn add_resistance_stat(output: &mut ResourceVector, name: &str, value: f32) {
    let factor = (value * 1000.0).round() as i64;
    let all = |out: &mut ResourceVector, v: i64| out.iter_mut().for_each(|x| *x += v);
    if name == "defensiveAllResistance" {
        all(output, factor);
    } else if name == "defensiveElementalResistance" {
        for index in [0, 1, 2] {
            output[index] += factor;
        }
    } else {
        let index = match name {
            "defensiveFire" => Some(0),
            "defensiveCold" => Some(1),
            "defensiveLightning" => Some(2),
            "defensivePoison" => Some(3),
            "defensivePierce" => Some(4),
            "defensiveAether" => Some(5),
            "defensiveChaos" => Some(6),
            "defensiveLife" => Some(7),
            "defensiveBleeding" => Some(8),
            _ => None,
        };
        if let Some(index) = index {
            output[index] += factor;
        }
    }
}

fn add_resistance_vector(output: &mut ResourceVector, base: &[f32], evaluator: &Evaluator<'_>) {
    for (index, resistance) in RESISTANCES.iter().enumerate() {
        let name = match resistance {
            Resistance::Fire => "defensiveFire",
            Resistance::Cold => "defensiveCold",
            Resistance::Lightning => "defensiveLightning",
            Resistance::Poison => "defensivePoison",
            Resistance::Pierce => "defensivePierce",
            Resistance::Aether => "defensiveAether",
            Resistance::Chaos => "defensiveChaos",
            Resistance::Vitality => "defensiveLife",
            Resistance::Bleeding => "defensiveBleeding",
        };
        let direct = evaluator
            .vocab
            .get(name)
            .map(|i| base[i as usize])
            .unwrap_or(0.0);
        let elemental = (index < 3)
            .then(|| {
                evaluator
                    .vocab
                    .get("defensiveElementalResistance")
                    .map(|i| base[i as usize])
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let all = evaluator
            .vocab
            .get("defensiveAllResistance")
            .map(|i| base[i as usize])
            .unwrap_or(0.0);
        output[index] = ((direct + elemental + all) * 1000.0).round() as i64;
    }
}

fn resistance_damage_type(resistance: Resistance) -> u8 {
    match resistance {
        Resistance::Fire => damage::FIRE,
        Resistance::Cold => damage::COLD,
        Resistance::Lightning => damage::LIGHTNING,
        Resistance::Poison => damage::POISON,
        Resistance::Pierce => damage::PIERCE,
        Resistance::Aether => damage::AETHER,
        Resistance::Chaos => damage::CHAOS,
        Resistance::Vitality => damage::VITALITY,
        Resistance::Bleeding => damage::BLEEDING,
    }
}

fn translate_build(
    request: &Layer1ServiceRequest<'_>,
    assignment: &GearAssignment,
) -> Result<(Build, TranslationDisposition), Layer1Error> {
    let mut build = request.template.clone();
    let mut disposition = TranslationDisposition::default();
    for &slot in CANONICAL_SLOTS {
        let Some(path) = assignment.choices.get(&slot) else {
            return Err(Layer1Error::Translation {
                code: "MISSING_SLOT",
                message: format!("assignment omitted {}", slot.name()),
            });
        };
        let full_frozen = is_full_frozen(request, slot);
        let preserve_prefix = preserve_affixes(request, slot)
            && request
                .policy
                .is_some_and(|p| p.gear.prefix.contains_key(&slot) || full_frozen);
        let preserve_suffix = preserve_affixes(request, slot)
            && request
                .policy
                .is_some_and(|p| p.gear.suffix.contains_key(&slot) || full_frozen);
        let preserve_component = full_frozen
            || request
                .policy
                .is_some_and(|p| p.components.frozen.contains_key(&slot));
        let preserve_augment = full_frozen
            || request
                .policy
                .is_some_and(|p| p.augments.frozen.contains_key(&slot));
        build.gear.items.insert(slot, path.clone());
        if full_frozen {
            disposition.slots.insert(
                slot,
                SlotDisposition {
                    prefix: StateDisposition::PreservedFrozen,
                    suffix: StateDisposition::PreservedFrozen,
                    component: StateDisposition::PreservedFrozen,
                    augment: StateDisposition::PreservedFrozen,
                    rolls: StateDisposition::PreservedFrozen,
                    relic_bonus: StateDisposition::PreservedFrozen,
                },
            );
        } else {
            if !preserve_prefix {
                build.gear.prefix.remove(&slot);
            }
            if !preserve_suffix {
                build.gear.suffix.remove(&slot);
            }
            if !preserve_augment {
                build.gear.augment.remove(&slot);
            }
            if !preserve_component {
                build.gear.component.remove(&slot);
            }
            let rolls = if !(preserve_prefix && preserve_suffix) {
                build
                    .rolls
                    .retain(|name, _| !slot.name().eq_ignore_ascii_case(name));
                StateDisposition::ClearedFree
            } else {
                StateDisposition::PreservedIndependentlyFrozen
            };
            let relic_bonus = if slot == Slot::Relic
                && request.policy.is_none_or(|p| p.gear.relic_bonus.is_none())
            {
                build.gear.relic_bonus = None;
                StateDisposition::ClearedFree
            } else {
                StateDisposition::PreservedIndependentlyFrozen
            };
            disposition.slots.insert(
                slot,
                SlotDisposition {
                    prefix: if preserve_prefix {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    suffix: if preserve_suffix {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    component: if preserve_component {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    augment: if preserve_augment {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    rolls,
                    relic_bonus,
                },
            );
        }
    }
    Ok((build, disposition))
}

fn authoritative_gates(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
) -> (AuthoritativeGates, Option<ConstraintReport>) {
    let mut gates = AuthoritativeGates {
        complete: CANONICAL_SLOTS
            .iter()
            .all(|slot| build.gear.items.contains_key(slot)),
        ..AuthoritativeGates::default()
    };
    if !gates.complete {
        gates.violations.push("missing required gear slot".into());
        return (gates, None);
    }
    let violations = request.validator.validate(build);
    gates.validator = violations
        .iter()
        .all(|v| v.severity != gd_model::validation::Severity::Error);
    record_violations(&mut gates, violations);
    gates.policy = request.policy.is_none_or(|policy| {
        policy.is_valid(
            build,
            request.evaluator.items,
            request.evaluator.trees,
            request.evaluator.constellations,
        )
    });
    if !gates.policy {
        gates
            .violations
            .push("compiled build policy rejected build".into());
    }

    gates.requirements = build.gear.items.iter().all(|(slot, path)| {
        let Some(item) = find_item(request.evaluator.items, path) else {
            return false;
        };
        let mut without_item = build.clone();
        // Requirements are evaluated against the complete candidate with the
        // item under test removed. This preserves the existing search rule:
        // an item cannot satisfy its own requirement, but other equipped
        // gear, sets, skills, and devotions may do so.
        without_item.gear.items.remove(slot);
        let (base, _, _) = fold_build_base(request.evaluator, &without_item, request.character);
        crate::search::item_requirements_met(
            item,
            &base,
            request.evaluator.vocab,
            request.character.level,
        )
    });
    if !gates.requirements {
        gates
            .violations
            .push("authoritative item requirements rejected build".into());
    }

    if gates.validator && gates.policy && gates.requirements {
        // Quality is evaluator-owned and is reached only after every cheap
        // structural/policy/requirements gate passes.
        let result = request.evaluator.evaluate_target(
            build,
            build.main_skill.as_deref(),
            &gd_model::damage::TargetProfile::default(),
            request.character,
        );
        let report = request.constraints.evaluate(&result);
        gates.constraint_report = report.feasible;
        if !gates.constraint_report {
            gates
                .violations
                .push("authoritative constraint report rejected build".into());
        }
        gates.set_parity = set_parity(request, model_request, build);
        if !gates.set_parity {
            gates
                .violations
                .push("set-tier projection differs from evaluator fold".into());
        }
        (gates, Some(report))
    } else {
        (gates, None)
    }
}

fn set_parity(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
) -> bool {
    let (base, _, _) = fold_build_base(request.evaluator, build, request.character);
    let mut expected = model_request.base_resistances;
    for path in build.gear.items.values() {
        if let Some(candidate) = model_request
            .domains
            .values()
            .flat_map(|domain| domain.iter())
            .find(|candidate| &candidate.id == path)
        {
            for (idx, value) in candidate.resistances.iter().enumerate() {
                expected[idx] += value;
            }
        }
    }
    let mut counts = BTreeMap::<String, usize>::new();
    for path in build.gear.items.values() {
        if let Some(sets) = request.evaluator.item_sets.get(path) {
            for set in sets {
                *counts.entry(set.clone()).or_default() += 1;
            }
        }
    }
    for (set, count) in counts {
        if let Some(tier) = model_request
            .set_tiers
            .get(&set)
            .and_then(|tiers| tiers.get(count.saturating_sub(1)))
        {
            for (idx, value) in tier.resistances.iter().enumerate() {
                expected[idx] += value;
            }
        }
    }
    let sheet =
        charsheet::compute_sheet_refs(&base, &charsheet::sheet_refs(request.evaluator.vocab));
    RESISTANCES.iter().enumerate().all(|(idx, resistance)| {
        let type_index = resistance_damage_type(*resistance) as usize;
        (sheet.resists[type_index] * 1000.0 - expected[idx] as f32).abs() <= 1.0
    })
}

fn record_violations(gates: &mut AuthoritativeGates, violations: Vec<BuildViolation>) {
    gates
        .violations
        .extend(violations.into_iter().map(|v| v.to_string()));
}

fn find_item<'a>(items: &'a ItemDb, path: &str) -> Option<&'a Item> {
    items.items.iter().find(|item| {
        item.path == path
            || item.path.strip_suffix(".dbr").is_some_and(|head| {
                head.len() > path.len()
                    && head.ends_with(path)
                    && head.as_bytes()[head.len() - path.len() - 1] == b'/'
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_one_resistance_projection_matches_canonical_expansion() {
        let mut values = [0_i64; 9];
        add_resistance_stat(&mut values, "defensiveFire", 10.0);
        add_resistance_stat(&mut values, "defensiveLife", 11.0);
        add_resistance_stat(&mut values, "defensiveElementalResistance", 12.0);
        add_resistance_stat(&mut values, "defensiveAllResistance", 13.0);
        assert_eq!(values[0], 35_000);
        assert_eq!(values[1], 25_000);
        assert_eq!(values[2], 25_000);
        assert_eq!(values[7], 24_000);
        assert_eq!(values[8], 13_000);
    }

    #[test]
    fn defensive_modifiers_are_not_accepted_as_additive_fields() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let index = vocab.intern("defensiveFireModifier");
        let mut values = [0_i64; 9];
        let error = add_raw_resistances(&mut values, &[(index, 5.0)], &vocab).unwrap_err();
        assert!(matches!(
            error,
            Layer1Error::UnsupportedField {
                code: "DEFENSIVE_MODIFIER",
                ..
            }
        ));
    }
}
