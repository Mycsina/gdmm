//! Reusable production substrate for skeleton portfolio discovery.
//!
//! This module owns neither loaded-runtime lifetime nor checkpoint files.  It
//! only composes the existing feasibility kernel, compatible uniform-LNS
//! search, and authoritative archive replay into typed operation results.
//! Callers provide the evaluator and model references and own persistence.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use gd_constraints::{HighsBackend, SolveLimits};
use gd_evaluator::{
    build::{Build, Evaluator},
    quality::BuildConstraints,
};
use gd_model::{
    build_policy::{
        self, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SkillPin, SkillPinKind, UserPolicy,
    },
    build_spec::{DevotionSet, GearChoice, SkillPoints},
    charsheet::CharConfig,
    devotions::DevotionDb,
    items::{ItemDb, SLOTS, Slot},
    skeleton::BuildSkeleton,
    skills::ClassTree,
    validation::BuildValidator,
};

use crate::{
    alns::{JointActionSelector, KernelRepairConfig, SearchMode},
    archive::{Archive, ArchiveConfig, ArchiveEntry, ArchiveRejection, ArchiveReplayStats},
    constraint_kernel::{
        AuthoritativeGates, ConstraintKernel, Layer1Candidates, Layer1Outcome, RepairOutcome,
        RestrictedRepairRequest,
    },
    search::{SearchConfig, SearchEngine, SearchOutcome},
};

/// The variants materialized for one skeleton by the initial production
/// portfolio.  Their slot topology is deliberately fixed and small: the
/// kernel remains capped at four free slots per request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum StartVariant {
    S0,
    S1,
    S2,
}

impl StartVariant {
    pub const ALL: [Self; 3] = [Self::S0, Self::S1, Self::S2];

    pub const fn label(self) -> &'static str {
        match self {
            Self::S0 => "S0",
            Self::S1 => "S1",
            Self::S2 => "S2",
        }
    }
}

/// Stable local replicas used by the accepted M27 portfolio contract.
pub const LOCAL_SEEDS: [u64; 2] = [17, 41];

/// Stable portfolio identity derived from the ordered declaration list.
/// Length prefixes prevent ambiguous concatenation of ids and source hashes.
pub fn portfolio_seed(
    source_hash: &str,
    ordered_skeleton_variants: &[(String, Vec<StartVariant>)],
) -> u64 {
    let mut identity = String::from("m30/portfolio/v1\0");
    append_part(&mut identity, source_hash);
    for (skeleton, variants) in ordered_skeleton_variants {
        append_part(&mut identity, skeleton);
        identity.push_str(&variants.len().to_string());
        identity.push(':');
        for variant in variants {
            append_part(&mut identity, variant.label());
        }
    }
    gd_evaluator::hashes::hash_str(0, &identity)
}

/// Stable start identity derived from the portfolio seed and declaration.
pub fn start_seed(portfolio: u64, skeleton_id: &str, variant: StartVariant) -> u64 {
    let mut identity = String::from("m30/start/v1\0");
    identity.push_str(
        &portfolio
            .to_le_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    );
    identity.push('\0');
    append_part(&mut identity, skeleton_id);
    append_part(&mut identity, variant.label());
    gd_evaluator::hashes::hash_str(0, &identity)
}

fn append_part(identity: &mut String, value: &str) {
    identity.push_str(&value.len().to_string());
    identity.push(':');
    identity.push_str(value);
    identity.push('\0');
}

/// Structural identity retained with one materialized start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartProvenance {
    pub skeleton_id: String,
    pub mastery_pair: [u8; 2],
    pub main_skill: String,
    pub variant: StartVariant,
    pub portfolio_seed: u64,
    pub start_seed: u64,
    pub canonical_hash: u64,
    pub policy_identity: u64,
    pub changed_slots: Vec<Slot>,
    pub gates: AuthoritativeGates,
}

/// One ordinary complete build accepted by the start gate.
#[derive(Debug, Clone)]
pub struct PortfolioStart {
    pub provenance: StartProvenance,
    pub build: Build,
    pub policy: CompiledBuildPolicy,
}

/// Typed start-materialization failures.  Each variant is evaluated
/// independently; a failed S1/S2 does not erase a valid S0 or another start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartRejection {
    PolicyCompile {
        variant: StartVariant,
        message: String,
    },
    BaselineUnavailable {
        variant: StartVariant,
        message: String,
    },
    Kernel {
        variant: StartVariant,
        status: &'static str,
        message: String,
    },
    Gate {
        variant: StartVariant,
        gates: AuthoritativeGates,
    },
    DuplicateCanonicalHash {
        variant: StartVariant,
        canonical_hash: u64,
        first_variant: StartVariant,
    },
}

/// A typed result for one requested start.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum StartOutcome {
    Accepted(PortfolioStart),
    Rejected {
        variant: StartVariant,
        reason: StartRejection,
    },
}

/// All variant outcomes for one skeleton, in S0/S1/S2 order.
#[derive(Debug, Clone)]
pub struct StartMaterialization {
    pub skeleton_id: String,
    pub outcomes: Vec<StartOutcome>,
}

impl StartMaterialization {
    pub fn accepted(&self) -> impl Iterator<Item = &PortfolioStart> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            StartOutcome::Accepted(start) => Some(start),
            StartOutcome::Rejected { .. } => None,
        })
    }

    pub fn rejected(&self) -> impl Iterator<Item = (&StartVariant, &StartRejection)> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            StartOutcome::Accepted(_) => None,
            StartOutcome::Rejected { variant, reason } => Some((variant, reason)),
        })
    }

    pub fn distinct_hashes(&self) -> BTreeSet<u64> {
        self.accepted()
            .map(|start| start.provenance.canonical_hash)
            .collect()
    }
}

/// A duplicate accepted start discovered across skeleton materializations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossSkeletonDuplicate {
    pub duplicate: StartProvenance,
    pub first: StartProvenance,
}

/// Distinct accepted starts and explicit cross-skeleton duplicate evidence.
pub struct PortfolioStartSet<'a> {
    pub starts: Vec<&'a PortfolioStart>,
    pub duplicates: Vec<CrossSkeletonDuplicate>,
}

/// Preserve the first accepted start for each canonical hash while reporting
/// duplicates from later skeletons instead of silently dropping them.
pub fn deduplicate_materialized_starts<'a>(
    materializations: &'a [StartMaterialization],
) -> PortfolioStartSet<'a> {
    let mut first_by_hash = HashMap::<u64, &PortfolioStart>::new();
    let mut starts = Vec::new();
    let mut duplicates = Vec::new();
    for materialization in materializations {
        for start in materialization.accepted() {
            let hash = start.provenance.canonical_hash;
            if let Some(first) = first_by_hash.get(&hash) {
                duplicates.push(CrossSkeletonDuplicate {
                    duplicate: start.provenance.clone(),
                    first: first.provenance.clone(),
                });
            } else {
                first_by_hash.insert(hash, start);
                starts.push(start);
            }
        }
    }
    PortfolioStartSet { starts, duplicates }
}

/// Materialize S0/S1/S2 for one generic model skeleton.  The returned builds
/// have crossed the kernel's ordinary canonical gate; this function does not
/// score them and does not choose a Pareto representative.
#[allow(clippy::too_many_arguments)]
pub fn materialize_starts<'a>(
    skeleton_id: &str,
    skeleton: &BuildSkeleton,
    portfolio: u64,
    evaluator: &'a Evaluator<'a>,
    devotions: &'a DevotionDb,
    constraints: &'a BuildConstraints,
    validator: &'a BuildValidator<'a>,
    limits: SolveLimits,
) -> StartMaterialization {
    let policy = compile_skeleton_policy(skeleton, evaluator.trees, evaluator.items, devotions);
    let domains = player_domains(evaluator.items);
    let mut outcomes = Vec::with_capacity(StartVariant::ALL.len());
    let mut accepted_hashes: HashMap<u64, (StartVariant, usize)> = HashMap::new();
    let mut s0: Option<Build> = None;

    for variant in StartVariant::ALL {
        let policy = match &policy {
            Ok(policy) => policy.clone(),
            Err(error) => {
                outcomes.push(StartOutcome::Rejected {
                    variant,
                    reason: StartRejection::PolicyCompile {
                        variant,
                        message: error.clone(),
                    },
                });
                continue;
            }
        };
        let result = match variant {
            StartVariant::S0 => solve_s0(
                skeleton,
                &policy,
                &domains,
                evaluator,
                constraints,
                validator,
                limits,
            ),
            StartVariant::S1 => match s0.as_ref() {
                Some(base) => repair_s1(
                    base,
                    &policy,
                    &domains,
                    evaluator,
                    constraints,
                    validator,
                    limits,
                ),
                None => Err(StartRejection::BaselineUnavailable {
                    variant,
                    message: "S0 did not produce an accepted canonical baseline".to_string(),
                }),
            },
            StartVariant::S2 => match s0.as_ref() {
                Some(base) => repair_s2(
                    base,
                    &policy,
                    &domains,
                    evaluator,
                    constraints,
                    validator,
                    limits,
                ),
                None => Err(StartRejection::BaselineUnavailable {
                    variant,
                    message: "S0 did not produce an accepted canonical baseline".to_string(),
                }),
            },
        };
        match result {
            Ok((build, gates, changed_slots)) => {
                if variant == StartVariant::S0 {
                    s0 = Some(build.clone());
                }
                let canonical_hash = evaluator.build_hash(&build);
                if let Some((first_variant, _)) = accepted_hashes.get(&canonical_hash) {
                    outcomes.push(StartOutcome::Rejected {
                        variant,
                        reason: StartRejection::DuplicateCanonicalHash {
                            variant,
                            canonical_hash,
                            first_variant: *first_variant,
                        },
                    });
                    continue;
                }
                accepted_hashes.insert(canonical_hash, (variant, outcomes.len()));
                outcomes.push(StartOutcome::Accepted(PortfolioStart {
                    provenance: StartProvenance {
                        skeleton_id: skeleton_id.to_string(),
                        mastery_pair: skeleton.mastery_pair,
                        main_skill: skeleton.main_skill.clone(),
                        variant,
                        portfolio_seed: portfolio,
                        start_seed: start_seed(portfolio, skeleton_id, variant),
                        canonical_hash,
                        policy_identity: policy_identity(&policy),
                        changed_slots,
                        gates,
                    },
                    build,
                    policy,
                }));
            }
            Err(reason) => outcomes.push(StartOutcome::Rejected { variant, reason }),
        }
    }
    StartMaterialization {
        skeleton_id: skeleton_id.to_string(),
        outcomes,
    }
}

fn compile_skeleton_policy(
    skeleton: &BuildSkeleton,
    trees: &[ClassTree],
    items: &ItemDb,
    devotions: &DevotionDb,
) -> Result<CompiledBuildPolicy, String> {
    let [a, b] = skeleton.mastery_pair;
    let user = UserPolicy {
        masteries: MasteryPolicy::Fixed([a, b]),
        skills: build_policy::SkillPolicy {
            pins: vec![SkillPin {
                skill: skeleton.main_skill.clone(),
                kind: SkillPinKind::Minimum(1),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: None,
            trees,
            items,
            devotions,
        },
    )
    .map_err(|error| error.to_string())
}

fn policy_identity(policy: &CompiledBuildPolicy) -> u64 {
    // The compiled policy's Debug representation is composed entirely of
    // canonical semantic fields (BTree collections are ordered). Include a
    // version prefix so future policy-schema changes cannot collide silently.
    gd_evaluator::hashes::hash_str(0, &format!("m30/compiled-policy/v1/{policy:?}"))
}

fn template(skeleton: &BuildSkeleton) -> Build {
    let mut skills = SkillPoints::default();
    skills.points.insert(skeleton.main_skill.clone(), 1);
    Build {
        level: 100,
        classes: skeleton.mastery_pair,
        mastery: [50, 50],
        attributes: [0, 0, 0],
        skills,
        devotions: DevotionSet::default(),
        gear: GearChoice::default(),
        main_skill: Some(skeleton.main_skill.clone()),
        ..Build::default()
    }
}

fn player_domains(items: &ItemDb) -> BTreeMap<Slot, Layer1Candidates> {
    SLOTS
        .iter()
        .map(|slot| {
            let paths = items.by_slot[*slot as usize]
                .iter()
                .filter_map(|id| items.items.get(*id as usize))
                .filter(|item| items.is_player_usable(&item.path))
                .map(|item| item.path.clone())
                .collect();
            (*slot, Layer1Candidates(paths))
        })
        .collect()
}

fn gates_pass(gates: &AuthoritativeGates) -> bool {
    gates.complete
        && gates.validator
        && gates.policy
        && gates.requirements
        && gates.constraint_report
        && gates.set_parity
}

fn start_error(
    variant: StartVariant,
    outcome: Layer1Outcome,
) -> Result<(Build, AuthoritativeGates, Vec<Slot>), StartRejection> {
    match outcome {
        Layer1Outcome::Validated(value) if gates_pass(&value.gates) => {
            Ok((value.build, value.gates, Vec::new()))
        }
        Layer1Outcome::Validated(value) => Err(StartRejection::Gate {
            variant,
            gates: value.gates,
        }),
        Layer1Outcome::InvalidRequest { error }
        | Layer1Outcome::TranslationFailure { error, .. } => Err(StartRejection::Kernel {
            variant,
            status: "invalid-request",
            message: error.to_string(),
        }),
        Layer1Outcome::Infeasible { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "infeasible",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
        Layer1Outcome::Limit { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "limit",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
        Layer1Outcome::BackendFailure { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "backend-failure",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
        Layer1Outcome::AuthoritativeRejection { gates, error, .. } => {
            if gates_pass(&gates) {
                Err(StartRejection::Kernel {
                    variant,
                    status: "authoritative-rejection",
                    message: error.to_string(),
                })
            } else {
                Err(StartRejection::Gate { variant, gates })
            }
        }
    }
}

fn solve_s0<'a>(
    skeleton: &BuildSkeleton,
    policy: &CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &'a Evaluator<'a>,
    constraints: &'a BuildConstraints,
    validator: &'a BuildValidator<'a>,
    limits: SolveLimits,
) -> Result<(Build, AuthoritativeGates, Vec<Slot>), StartRejection> {
    let character = CharConfig::from_allocations(100, [0, 0, 0], [50, 50]);
    let request = crate::constraint_kernel::Layer1ServiceRequest {
        template: template(skeleton),
        candidates: domains.clone(),
        fixed: BTreeMap::new(),
        preserve_all: BTreeSet::new(),
        policy: Some(policy),
        baseline: None,
        constraints,
        evaluator,
        character: &character,
        validator,
        limits,
    };
    let outcome = ConstraintKernel::new(HighsBackend::new()).solve(&request);
    start_error(StartVariant::S0, outcome)
}

fn excluded_domains(
    domains: &BTreeMap<Slot, Layer1Candidates>,
    slots: &BTreeSet<Slot>,
    baseline: &Build,
) -> BTreeMap<Slot, Layer1Candidates> {
    slots
        .iter()
        .filter_map(|slot| {
            let old = baseline.gear.items.get(slot);
            let candidates = domains
                .get(slot)?
                .0
                .iter()
                .filter(|path| Some(*path) != old)
                .cloned()
                .collect();
            Some((*slot, Layer1Candidates(candidates)))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn repair<'a>(
    variant: StartVariant,
    baseline: &'a Build,
    policy: &'a CompiledBuildPolicy,
    domains: BTreeMap<Slot, Layer1Candidates>,
    free_slots: BTreeSet<Slot>,
    evaluator: &'a Evaluator<'a>,
    constraints: &'a BuildConstraints,
    validator: &'a BuildValidator<'a>,
    limits: SolveLimits,
) -> Result<(Build, AuthoritativeGates, Vec<Slot>), StartRejection> {
    let character =
        CharConfig::from_allocations(baseline.level, baseline.attributes, baseline.mastery);
    let request = RestrictedRepairRequest {
        baseline,
        free_slots,
        candidates: domains,
        policy: Some(policy),
        constraints,
        evaluator,
        character: &character,
        validator,
        limits,
        min_base_changes: Some(4),
        max_base_changes: Some(4),
    };
    match ConstraintKernel::new(HighsBackend::new()).repair(&request) {
        RepairOutcome::Repaired(value) if gates_pass(&value.gates) => Ok((
            value.build,
            value.gates,
            value
                .changed_slots
                .into_iter()
                .map(|slot| slot.slot)
                .collect(),
        )),
        RepairOutcome::Repaired(value) => Err(StartRejection::Gate {
            variant,
            gates: value.gates,
        }),
        RepairOutcome::InvalidBaseline { error } | RepairOutcome::InvalidRequest { error } => {
            Err(StartRejection::Kernel {
                variant,
                status: "invalid-request",
                message: error.to_string(),
            })
        }
        RepairOutcome::TranslationFailure { error, .. }
        | RepairOutcome::AuthoritativeRejection { error, .. } => Err(StartRejection::Kernel {
            variant,
            status: "authoritative-rejection",
            message: error.to_string(),
        }),
        RepairOutcome::Infeasible { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "infeasible",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
        RepairOutcome::Limit { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "limit",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
        RepairOutcome::BackendFailure { diagnostics, .. } => Err(StartRejection::Kernel {
            variant,
            status: "backend-failure",
            message: format!("{}: {}", diagnostics.code, diagnostics.message),
        }),
    }
}

fn repair_s1<'a>(
    baseline: &'a Build,
    policy: &'a CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &'a Evaluator<'a>,
    constraints: &'a BuildConstraints,
    validator: &'a BuildValidator<'a>,
    limits: SolveLimits,
) -> Result<(Build, AuthoritativeGates, Vec<Slot>), StartRejection> {
    let slots = BTreeSet::from([Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Legs]);
    repair(
        StartVariant::S1,
        baseline,
        policy,
        excluded_domains(domains, &slots, baseline),
        slots,
        evaluator,
        constraints,
        validator,
        limits,
    )
}

fn repair_s2<'a>(
    baseline: &'a Build,
    policy: &'a CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &'a Evaluator<'a>,
    constraints: &'a BuildConstraints,
    validator: &'a BuildValidator<'a>,
    limits: SolveLimits,
) -> Result<(Build, AuthoritativeGates, Vec<Slot>), StartRejection> {
    let first_slots = BTreeSet::from([Slot::Feet, Slot::Hands, Slot::Ring1, Slot::Ring2]);
    let first = repair(
        StartVariant::S2,
        baseline,
        policy,
        excluded_domains(domains, &first_slots, baseline),
        first_slots,
        evaluator,
        constraints,
        validator,
        limits,
    )?;
    let second_slots = BTreeSet::from([Slot::Waist, Slot::Amulet, Slot::Medal, Slot::Relic]);
    let second = repair(
        StartVariant::S2,
        &first.0,
        policy,
        excluded_domains(domains, &second_slots, baseline),
        second_slots,
        evaluator,
        constraints,
        validator,
        limits,
    )?;
    let mut changed = first.2;
    changed.extend(second.2);
    Ok((second.0, second.1, changed))
}

/// The exact per-branch budgets used by the compatible uniform LNS adapter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UniformLnsBudget {
    pub evaluator_requests: u64,
    pub allocator_probes: u64,
    pub iterations: u64,
    pub restarts: u32,
    pub timeout: Duration,
    pub local_seed: u64,
}

impl Default for UniformLnsBudget {
    fn default() -> Self {
        Self {
            evaluator_requests: 2_000,
            allocator_probes: 20_000,
            iterations: 128,
            restarts: 1,
            timeout: Duration::from_secs(60),
            local_seed: LOCAL_SEEDS[0],
        }
    }
}

/// Build one SearchConfig for an ordinary accepted start.  This only fills
/// the existing SearchEngine configuration boundary; it does not add a
/// second evaluator or search controller.
pub fn uniform_lns_config(
    mut base: SearchConfig,
    start: &PortfolioStart,
    budget: UniformLnsBudget,
) -> Result<SearchConfig, String> {
    if budget.evaluator_requests < 2 {
        return Err("uniform LNS evaluator budget must allow kernel gates".to_string());
    }
    if budget.allocator_probes == 0 || budget.iterations == 0 || budget.restarts == 0 {
        return Err("uniform LNS diagnostic and iteration budgets must be positive".to_string());
    }
    if budget.timeout.is_zero() {
        return Err("uniform LNS wall-clock budget must be positive".to_string());
    }
    if base.diverse.is_some() {
        return Err("uniform portfolio branches cannot own a diverse sink".to_string());
    }
    base.classes = start.build.classes;
    base.level = start.build.level;
    base.main_skill = start.build.main_skill.clone();
    base.budget_evals = Some(budget.evaluator_requests);
    base.timeout = budget.timeout;
    base.seed = budget.local_seed;
    base.search_mode = SearchMode::Alns;
    base.initial_build = Some(start.build.clone());
    base.preserve_initial_build = true;
    base.policy = Some(start.policy.clone());
    base.archive = Some(base.archive.unwrap_or_default());
    base.kernel_repair = Some(KernelRepairConfig {
        min_free_slots: 2,
        max_free_slots: 4,
        min_base_changes: 2,
        max_base_changes: 4,
        limits: SolveLimits::default(),
        selector: crate::alns::KernelSelector::Uniform,
        max_iterations: budget.iterations,
        max_evaluator_requests: budget.evaluator_requests,
        // The portfolio ceiling is observational only. The existing joint
        // path requires a positive field, but this deliberately does not
        // feed the requested ceiling into SearchEngine as a hard max.
        max_allocator_probes: u64::MAX,
        max_restarts: budget.restarts,
        witness: None,
        study_free_slots: None,
        study_kernel_only: false,
        joint_actions: true,
        joint_selector: Some(JointActionSelector::Uniform),
    });
    base.validate_frontier()
        .map_err(|error| format!("uniform LNS configuration invalid: {error}"))?;
    Ok(base)
}

/// Structural identity of one local branch and its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchProvenance {
    pub start: StartProvenance,
    pub local_seed: u64,
}

/// Terminal local branch outcome. The allocator ceiling is not a terminal
/// status because the existing operation does not enforce that diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalBranchStatus {
    LocalCompleted,
    LocalEvaluatorBudgetExhausted,
    LocalWallStopped,
}

/// Non-terminal local-run diagnostics. These observations never stop a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalBranchDiagnostic {
    LocalAllocatorDiagnosticCeilingObserved,
}

/// One completed or stopped SearchEngine branch.
pub struct BranchResult {
    pub provenance: BranchProvenance,
    pub status: LocalBranchStatus,
    pub allocator_diagnostic_ceiling_observed: bool,
    pub diagnostics: Vec<LocalBranchDiagnostic>,
    pub classifications: Vec<LocalOperationClassification>,
    pub telemetry: crate::search::SearchTelemetry,
    pub outcome: SearchOutcome,
    pub budget: UniformLnsBudget,
}

/// Schema marker for the compact, evidence-only projection of one branch.
/// The projection deliberately keeps the proposal domains separate: the
/// joint-action counters are sampled from the compatible action controller,
/// while `all_search_unique_proposals` is the search-wide proposal stream.
pub const BRANCH_TELEMETRY_PROJECTION_SCHEMA: &str = "gdmm/branch-telemetry/v1";

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BranchTelemetryProjection {
    pub schema: String,
    /// Search-wide unique canonical proposals, including initializer and
    /// non-joint search proposals when broad telemetry was enabled.
    pub all_search_unique_proposals: u64,
    /// Globally unique canonical proposals emitted by joint actions. This is
    /// not a per-action sum and is distinct from incumbent movement below.
    pub joint_action_unique_proposals: u64,
    /// Joint-action proposals whose canonical hash differs from the
    /// incumbent hash at the action boundary.
    pub joint_action_incumbent_distinct_proposals: u64,
    pub joint_action_duplicate_proposals: u64,
    /// Number of action selections recorded by the controller.
    pub action_selections: u64,
    /// Number of action observations with a normal completed candidate path.
    /// This is observed work, not the size of the compatible action domain.
    pub completed_actions: u64,
    pub censored_actions: u64,
    /// Selected actions for which no attempt observation was emitted before
    /// the branch stopped.
    pub unfinished_actions: u64,
    pub applicability: Vec<ActionApplicabilityProjection>,
    pub actions: Vec<ActionWorkProjection>,
    pub attempts: Vec<ActionAttemptProjection>,
    /// Existing search-defined front events. A caller with a baseline can
    /// compute the actual objective delta; this projection invents no
    /// improvement threshold.
    pub front_improvement_events: Vec<FrontImprovementProjection>,
    /// Final local-archive hashes with an existing first-retained timestamp.
    /// This is intentionally local; pooled retention is decided by replay.
    pub local_archive_found_at: BTreeMap<u64, Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionApplicabilityProjection {
    pub action_id: u16,
    pub destroy: String,
    pub repair: String,
    /// These are applicability samples observed while constructing action
    /// pools, not exhaustive counts over the legal action domain.
    pub considered: u64,
    pub applicable: u64,
    pub inapplicable: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionWorkProjection {
    pub action_id: u16,
    pub destroy: String,
    pub repair: String,
    pub selected: u64,
    pub attempts: u64,
    pub failed_repairs: u64,
    pub no_ops: u64,
    pub successful_repairs: u64,
    /// This aggregate is globally unique across the joint-action controller.
    pub globally_unique_proposals: u64,
    pub duplicate_proposals: u64,
    pub accepted: u64,
    pub improvements: u64,
    pub new_best: u64,
    pub evaluator_requests: u64,
    pub allocator_probes: u64,
    pub work_units: u64,
    pub wall_time: Duration,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionAttemptProjection {
    pub action_id: u16,
    pub outcome: crate::alns::ActionAttemptOutcome,
    pub censor_reason: Option<crate::alns::ActionAttemptCensorReason>,
    pub before_hash: u64,
    pub after_hash: Option<u64>,
    pub accepted: bool,
    pub improving: bool,
    pub distinct_candidate: bool,
    /// Per-action local archive acceptance. It is not pooled retention.
    pub local_archive_accepted: u64,
    pub wall_time: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrontImprovementProjection {
    pub evaluation: u64,
    pub elapsed: Duration,
    pub hash: Option<u64>,
}

/// Project branch telemetry without re-evaluating builds or recomputing
/// canonical hashes. Hashes are copied from SearchEngine and Archive, which
/// use the same canonical identity helper at their respective boundaries.
pub fn project_branch_telemetry(branch: &BranchResult) -> BranchTelemetryProjection {
    let mut applicability = Vec::new();
    let mut actions = Vec::new();
    let mut attempts = Vec::new();
    let mut action_selections = 0;
    let mut joint_action_unique_proposals = 0;
    let mut joint_action_duplicate_proposals = 0;

    if let Some(stats) = branch.outcome.alns_stats.as_ref() {
        if let Some(joint) = stats.joint_actions.as_ref() {
            for row in joint.actions.values() {
                let (destroy, repair) = row.action.name();
                let inapplicable = row
                    .inapplicable
                    .iter()
                    .map(|(reason, count)| (format!("{reason:?}"), *count))
                    .collect();
                applicability.push(ActionApplicabilityProjection {
                    action_id: row.action.stable_id(),
                    destroy: destroy.to_string(),
                    repair: repair.to_string(),
                    considered: row.considered,
                    applicable: row.applicable,
                    inapplicable,
                });
                action_selections += row.selected;
                joint_action_unique_proposals += row.distinct_candidates;
                joint_action_duplicate_proposals += row.duplicate_proposals;
                actions.push(ActionWorkProjection {
                    action_id: row.action.stable_id(),
                    destroy: destroy.to_string(),
                    repair: repair.to_string(),
                    selected: row.selected,
                    attempts: row.attempts,
                    failed_repairs: row.failed_repairs,
                    no_ops: row.no_ops,
                    successful_repairs: row.successful_repairs,
                    globally_unique_proposals: row.distinct_candidates,
                    duplicate_proposals: row.duplicate_proposals,
                    accepted: row.accepted,
                    improvements: row.improvements,
                    new_best: row.new_best,
                    evaluator_requests: row.evaluator_requests,
                    allocator_probes: row.allocator_probes,
                    work_units: row.work_units,
                    wall_time: row.wall_time,
                });
            }
            if let Some(observations) = joint.attempt_observations.as_ref() {
                attempts.extend(
                    observations
                        .iter()
                        .map(|observation| ActionAttemptProjection {
                            action_id: observation.action_id,
                            outcome: observation.outcome,
                            censor_reason: observation.censor_reason,
                            before_hash: observation.before_hash,
                            after_hash: observation.after_hash,
                            accepted: observation.accepted,
                            improving: observation.improving,
                            distinct_candidate: observation.distinct_candidate,
                            local_archive_accepted: observation.stages.archive.accepted,
                            wall_time: observation.wall_time,
                        }),
                );
            }
        }
    }

    let censored_actions = attempts
        .iter()
        .filter(|attempt| attempt.censor_reason.is_some())
        .count() as u64;
    let completed_actions = (attempts.len() as u64).saturating_sub(censored_actions);
    let unfinished_actions = action_selections.saturating_sub(attempts.len() as u64);
    let local_archive_found_at = branch
        .outcome
        .archive
        .iter()
        .filter_map(|entry| {
            branch
                .outcome
                .found_at
                .get(&entry.hash)
                .copied()
                .map(|found_at| (entry.hash, found_at))
        })
        .collect();

    BranchTelemetryProjection {
        schema: BRANCH_TELEMETRY_PROJECTION_SCHEMA.to_string(),
        all_search_unique_proposals: branch.telemetry.unique_proposal_hashes,
        joint_action_unique_proposals,
        joint_action_incumbent_distinct_proposals: attempts
            .iter()
            .filter(|attempt| {
                attempt
                    .after_hash
                    .is_some_and(|after| after != attempt.before_hash)
            })
            .count() as u64,
        joint_action_duplicate_proposals,
        action_selections,
        completed_actions,
        censored_actions,
        unfinished_actions,
        applicability,
        actions,
        attempts,
        front_improvement_events: branch
            .telemetry
            .front_improvements
            .iter()
            .map(|event| FrontImprovementProjection {
                evaluation: event.evaluation,
                elapsed: event.elapsed,
                hash: event.hash,
            })
            .collect(),
        local_archive_found_at,
    }
}

/// Typed operation errors for a local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalBranchError {
    InvalidConfiguration(String),
    SearchConstruction(String),
}

/// Operation-level classifications derived from existing search results and
/// authoritative restart-final gate counters. These are observations; they
/// do not alter search or archive semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalOperationClassification {
    LocalNoFeasibleStart,
    LocalNoFeasibleArchive,
    LocalFinalizationConstraintInfeasible,
}

fn classify_local_evidence(
    accepted_feasible_start: bool,
    feasible_restarts: u32,
    archive_empty: bool,
    constraint_infeasible: u64,
) -> Vec<LocalOperationClassification> {
    if !accepted_feasible_start {
        return vec![LocalOperationClassification::LocalNoFeasibleStart];
    }
    if feasible_restarts == 0 && archive_empty && constraint_infeasible > 0 {
        return vec![LocalOperationClassification::LocalFinalizationConstraintInfeasible];
    }
    if archive_empty {
        return vec![LocalOperationClassification::LocalNoFeasibleArchive];
    }
    Vec::new()
}

/// Classify one completed local operation from the fields already emitted by
/// SearchEngine. No classification feeds back into the operation.
pub fn classify_local_operation(
    accepted_feasible_start: bool,
    outcome: &SearchOutcome,
    telemetry: &crate::search::SearchTelemetry,
) -> Vec<LocalOperationClassification> {
    classify_local_evidence(
        accepted_feasible_start,
        outcome.feasible_restarts,
        outcome.archive.is_empty(),
        telemetry.restart_gate_rejections.constraint_infeasible,
    )
}

fn allocator_ceiling_observed(
    work: gd_evaluator::cache::WorkSnapshot,
    diagnostic_ceiling: u64,
) -> bool {
    work.allocator_probes >= diagnostic_ceiling
}

/// Typed branch result, including constructor/search failures.
pub enum BranchOutcome {
    LocalCompleted(BranchResult),
    LocalEvaluatorBudgetExhausted(BranchResult),
    LocalWallStopped(BranchResult),
    LocalFailed {
        provenance: BranchProvenance,
        error: LocalBranchError,
        budget: UniformLnsBudget,
    },
}

/// Run one existing SearchEngine branch from an ordinary accepted start.
pub fn run_uniform_lns_branch<'a>(
    evaluator: Evaluator<'a>,
    items: &'a ItemDb,
    base: SearchConfig,
    start: &PortfolioStart,
    budget: UniformLnsBudget,
) -> BranchOutcome {
    let provenance = BranchProvenance {
        start: start.provenance.clone(),
        local_seed: budget.local_seed,
    };
    let config = match uniform_lns_config(base, start, budget) {
        Ok(config) => config,
        Err(error) => {
            return BranchOutcome::LocalFailed {
                provenance,
                error: LocalBranchError::InvalidConfiguration(error),
                budget,
            };
        }
    };
    let mut engine = match SearchEngine::try_new(evaluator, config) {
        Ok(engine) => engine,
        Err(error) => {
            return BranchOutcome::LocalFailed {
                provenance,
                error: LocalBranchError::SearchConstruction(error.to_string()),
                budget,
            };
        }
    };
    // Reporting is observer-only. These streams expose sampled action work
    // and search-wide proposal identity without changing the existing
    // evaluator budget or stop classification below.
    engine.enable_telemetry();
    engine.enable_action_observations();
    let outcome = engine.run(items);
    let telemetry = engine.telemetry_snapshot();
    // PortfolioStart is admitted only after all authoritative start gates.
    let classifications = classify_local_operation(true, &outcome, &telemetry);
    let status = if outcome.evals >= budget.evaluator_requests {
        LocalBranchStatus::LocalEvaluatorBudgetExhausted
    } else if outcome.elapsed >= budget.timeout {
        LocalBranchStatus::LocalWallStopped
    } else {
        LocalBranchStatus::LocalCompleted
    };
    let diagnostics: Vec<LocalBranchDiagnostic> =
        allocator_ceiling_observed(outcome.work, budget.allocator_probes)
            .then_some(LocalBranchDiagnostic::LocalAllocatorDiagnosticCeilingObserved)
            .into_iter()
            .collect();
    let allocator_diagnostic_ceiling_observed = !diagnostics.is_empty();
    let result = BranchResult {
        provenance,
        status,
        allocator_diagnostic_ceiling_observed,
        diagnostics,
        classifications,
        telemetry,
        outcome,
        budget,
    };
    match status {
        LocalBranchStatus::LocalCompleted => BranchOutcome::LocalCompleted(result),
        LocalBranchStatus::LocalEvaluatorBudgetExhausted => {
            BranchOutcome::LocalEvaluatorBudgetExhausted(result)
        }
        LocalBranchStatus::LocalWallStopped => BranchOutcome::LocalWallStopped(result),
    }
}

/// Provenance for one entry in an ordered pooled replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntryProvenance {
    pub branch: BranchProvenance,
    pub emission_index: usize,
    pub canonical_hash: u64,
}

/// Pooled archive plus the exact ordered structural provenance supplied to
/// `Archive::replay_diagnosed`.
pub struct PooledArchive {
    pub archive: Archive,
    pub stats: ArchiveReplayStats,
    pub entries: Vec<ArchiveEntry>,
    pub provenance: Vec<ArchiveEntryProvenance>,
}

/// Persistable branch projection used when an operation resumes from a local
/// checkpoint. It keeps the same structural provenance as a live branch while
/// avoiding a second search or evaluator path.
#[derive(Debug, Clone)]
pub struct ArchivedBranch {
    pub provenance: BranchProvenance,
    pub entries: Vec<ArchiveEntry>,
}

fn replay_archived_branches(
    config: ArchiveConfig,
    branches: &[ArchivedBranch],
) -> Result<PooledArchive, ArchiveRejection> {
    let mut entries = Vec::new();
    let mut provenance = Vec::new();
    for branch in branches {
        for (emission_index, entry) in branch.entries.iter().cloned().enumerate() {
            provenance.push(ArchiveEntryProvenance {
                branch: branch.provenance.clone(),
                emission_index,
                canonical_hash: entry.hash,
            });
            entries.push(entry);
        }
    }
    let mut archive = Archive::new(config);
    let stats = archive.replay_diagnosed(entries.clone())?;
    Ok(PooledArchive {
        archive,
        stats,
        entries,
        provenance,
    })
}

/// Replay persisted branch archives in the same ordered authoritative path as
/// live branches.
pub fn replay_ordered_archived_branches(
    config: ArchiveConfig,
    branches: &[ArchivedBranch],
) -> Result<PooledArchive, ArchiveRejection> {
    replay_archived_branches(config, branches)
}

/// Replay branch archives in caller-provided stable order.  No alternate
/// archive predicate is used; the returned statistics come directly from
/// `Archive::replay_diagnosed`.
pub fn replay_ordered_branches(
    config: ArchiveConfig,
    branches: &[BranchResult],
) -> Result<PooledArchive, ArchiveRejection> {
    replay_archived_branches(
        config,
        &branches
            .iter()
            .map(|branch| ArchivedBranch {
                provenance: branch.provenance.clone(),
                entries: branch.outcome.archive.clone(),
            })
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ArchivePoint;
    use crate::bench;
    use gd_model::devotions::DevotionRules;
    fn fake_start(variant: StartVariant, hash: u64) -> PortfolioStart {
        PortfolioStart {
            provenance: StartProvenance {
                skeleton_id: "fixture".into(),
                mastery_pair: [1, 2],
                main_skill: "main".into(),
                variant,
                portfolio_seed: 7,
                start_seed: start_seed(7, "fixture", variant),
                canonical_hash: hash,
                policy_identity: 8,
                changed_slots: Vec::new(),
                gates: AuthoritativeGates {
                    complete: true,
                    validator: true,
                    policy: true,
                    requirements: true,
                    constraint_report: true,
                    set_parity: true,
                    violations: Vec::new(),
                },
            },
            build: Build::default(),
            policy: CompiledBuildPolicy::default(),
        }
    }

    #[test]
    fn seed_domains_are_stable_and_independent() {
        let declaration = vec![("a".to_string(), StartVariant::ALL.to_vec())];
        let p1 = portfolio_seed("source", &declaration);
        let p2 = portfolio_seed("source", &declaration);
        assert_eq!(p1, p2);
        assert_ne!(p1, portfolio_seed("other", &declaration));
        assert_ne!(
            start_seed(p1, "a", StartVariant::S0),
            start_seed(p1, "a", StartVariant::S1)
        );
        assert_eq!(LOCAL_SEEDS, [17, 41]);
    }

    #[test]
    fn compiled_policy_identity_tracks_effective_semantics() {
        let free = CompiledBuildPolicy::default();
        let mut fixed = free.clone();
        fixed.masteries = MasteryPolicy::Fixed([1, 2]);
        assert_ne!(policy_identity(&free), policy_identity(&fixed));
        assert_eq!(policy_identity(&free), policy_identity(&free));
    }

    #[test]
    fn local_operation_classification_reports_no_start_archive_and_finalization() {
        assert_eq!(
            classify_local_evidence(false, 0, true, 0),
            vec![LocalOperationClassification::LocalNoFeasibleStart]
        );
        assert_eq!(
            classify_local_evidence(true, 0, true, 0),
            vec![LocalOperationClassification::LocalNoFeasibleArchive]
        );
        assert_eq!(
            classify_local_evidence(true, 0, true, 1),
            vec![LocalOperationClassification::LocalFinalizationConstraintInfeasible]
        );
        assert_eq!(
            classify_local_evidence(true, 1, true, 1),
            vec![LocalOperationClassification::LocalNoFeasibleArchive]
        );
        assert!(classify_local_evidence(true, 0, false, 1).is_empty());
    }

    #[test]
    fn allocator_ceiling_is_observed_without_becoming_a_stop_condition() {
        let work = gd_evaluator::cache::WorkSnapshot {
            allocator_probes: 2,
            ..Default::default()
        };
        assert!(allocator_ceiling_observed(work, 2));
        assert!(!allocator_ceiling_observed(work, 3));
        let config = uniform_lns_config(
            bench::archive_front_instance().search_config(Duration::from_secs(1), 17, false),
            &fake_start(StartVariant::S0, 3),
            UniformLnsBudget::default(),
        )
        .unwrap();
        assert_eq!(config.kernel_repair.unwrap().max_allocator_probes, u64::MAX);
    }

    #[test]
    fn kernel_materialization_fails_closed_on_actual_request() {
        let instance = bench::archive_front_instance();
        let model = instance.synthetic.as_ref().unwrap();
        let devotions = DevotionDb {
            constellations: model.constellations.clone(),
            names: model.devotion_names.clone(),
            star_stats: model.star_stats.clone(),
            affinity: model.affinity.clone(),
            procs: model.procs.clone(),
        };
        let evaluator = instance.evaluator();
        let validator = BuildValidator::new(
            &model.trees,
            &model.items,
            DevotionRules::new(
                &devotions.constellations,
                &devotions.affinity,
                &devotions.names,
            ),
        );
        let skeleton = BuildSkeleton {
            mastery_pair: instance.classes,
            main_skill: instance.main_skill.clone(),
            skill_name: instance.main_skill.clone(),
            playstyle: gd_model::skeleton::Playstyle::Caster,
            weapon_requirement: gd_model::skeleton::WeaponRequirement::Unknown,
            notes: None,
        };
        let materialized = materialize_starts(
            "fixture",
            &skeleton,
            7,
            &evaluator,
            &devotions,
            &instance.constraints,
            &validator,
            SolveLimits::default(),
        );
        assert_eq!(materialized.outcomes.len(), StartVariant::ALL.len());
        assert!(matches!(
            &materialized.outcomes[0],
            StartOutcome::Rejected {
                reason: StartRejection::Kernel { .. },
                ..
            }
        ));
        assert!(
            materialized
                .rejected()
                .skip(1)
                .all(|(_, reason)| matches!(reason, StartRejection::BaselineUnavailable { .. }))
        );
    }

    #[test]
    fn cross_skeleton_duplicates_are_reported() {
        let mut duplicate = fake_start(StartVariant::S1, 11);
        duplicate.provenance.skeleton_id = "second".into();
        let first = StartMaterialization {
            skeleton_id: "first".into(),
            outcomes: vec![StartOutcome::Accepted(fake_start(StartVariant::S0, 11))],
        };
        let second = StartMaterialization {
            skeleton_id: "second".into(),
            outcomes: vec![StartOutcome::Accepted(duplicate)],
        };
        let materials = [first, second];
        let set = deduplicate_materialized_starts(&materials);
        assert_eq!(set.starts.len(), 1);
        assert_eq!(set.duplicates.len(), 1);
        assert_eq!(set.duplicates[0].duplicate.canonical_hash, 11);
        assert_eq!(set.duplicates[0].first.canonical_hash, 11);
    }

    #[test]
    fn start_gate_and_distinctness_helpers_are_fail_closed() {
        let good = AuthoritativeGates {
            complete: true,
            validator: true,
            policy: true,
            requirements: true,
            constraint_report: true,
            set_parity: true,
            violations: Vec::new(),
        };
        assert!(gates_pass(&good));
        let mut bad = good.clone();
        bad.policy = false;
        assert!(!gates_pass(&bad));
        let first = fake_start(StartVariant::S0, 11);
        let second = fake_start(StartVariant::S1, 11);
        let materialized = StartMaterialization {
            skeleton_id: "fixture".into(),
            outcomes: vec![
                StartOutcome::Accepted(first),
                StartOutcome::Accepted(second),
            ],
        };
        assert_eq!(materialized.distinct_hashes().len(), 1);
    }

    #[test]
    fn uniform_config_uses_existing_joint_uniform_path() {
        let instance = bench::archive_front_instance();
        let start = fake_start(StartVariant::S0, 3);
        let budget = UniformLnsBudget {
            local_seed: 41,
            timeout: Duration::from_secs(1),
            ..Default::default()
        };
        let config = uniform_lns_config(
            instance.search_config(budget.timeout, 1, false),
            &start,
            budget,
        )
        .unwrap();
        let kernel = config.kernel_repair.unwrap();
        assert_eq!(config.search_mode, SearchMode::Alns);
        assert_eq!(config.seed, 41);
        assert_eq!(config.initial_build.unwrap(), start.build);
        assert!(config.preserve_initial_build);
        assert!(kernel.joint_actions);
        assert_eq!(kernel.joint_selector, Some(JointActionSelector::Uniform));
        assert_eq!(kernel.max_iterations, 128);
        assert_eq!(kernel.max_allocator_probes, u64::MAX);
    }

    #[test]
    fn archive_replay_retains_structural_provenance() {
        let instance = bench::archive_front_instance();
        let mut base = instance.search_config(Duration::from_secs(1), 17, false);
        base.archive = Some(ArchiveConfig::default());
        let mut engine = SearchEngine::new(instance.evaluator(), base);
        let outcome = engine.run(&instance.synthetic.as_ref().unwrap().items);
        let branch = BranchResult {
            provenance: BranchProvenance {
                start: fake_start(StartVariant::S0, 3).provenance,
                local_seed: 17,
            },
            status: LocalBranchStatus::LocalCompleted,
            allocator_diagnostic_ceiling_observed: false,
            diagnostics: Vec::new(),
            classifications: Vec::new(),
            telemetry: crate::search::SearchTelemetry::default(),
            outcome,
            budget: UniformLnsBudget::default(),
        };
        let pooled = replay_ordered_branches(ArchiveConfig::default(), &[branch]).unwrap();
        assert_eq!(pooled.entries.len(), pooled.provenance.len());
        assert_eq!(pooled.stats.inserted, pooled.archive.len());
        assert!(pooled.provenance.iter().all(|row| row.canonical_hash != 0));

        let mut direct = Archive::new(ArchiveConfig::default());
        let direct_stats = direct.replay_diagnosed(pooled.entries.clone()).unwrap();
        assert_eq!(pooled.stats, direct_stats);
        assert_eq!(
            pooled
                .archive
                .entries()
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>(),
            direct
                .entries()
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn telemetry_projection_is_observer_only_and_keeps_canonical_identity() {
        fn run(inst: &bench::Instance, telemetry: bool) -> (Vec<(u32, u64)>, Vec<u64>, u64) {
            let items = &inst.synthetic.as_ref().expect("synthetic instance").items;
            let mut config = inst.search_config(Duration::from_secs(10), 73, false);
            // A request budget, rather than a wall deadline, makes the
            // identity comparison independent of instrumentation overhead.
            config.budget_evals = Some(8);
            let mut engine = SearchEngine::new(inst.evaluator(), config);
            if telemetry {
                engine.enable_telemetry();
                engine.enable_action_observations();
            }
            let outcome = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .expect("search pool")
                .install(|| engine.run(items));
            let builds = outcome
                .builds
                .iter()
                .map(|(rank, build, _)| (rank.to_bits(), engine.ev.build_hash(build)))
                .collect();
            let archive = outcome.archive.iter().map(|entry| entry.hash).collect();
            (builds, archive, outcome.evals)
        }

        let instance = bench::archive_front_instance();
        let without = run(&instance, false);
        let with = run(&instance, true);
        assert_eq!(without, with);
    }

    #[test]
    fn archived_replay_is_deterministic_for_exact_checkpoint_reuse() {
        let branch = ArchivedBranch {
            provenance: BranchProvenance {
                start: fake_start(StartVariant::S1, 3).provenance,
                local_seed: 41,
            },
            entries: vec![ArchiveEntry {
                hash: 9,
                build: Build::default(),
                point: ArchivePoint::new([2.0; 8]),
            }],
        };
        let first = replay_ordered_archived_branches(
            ArchiveConfig::default(),
            std::slice::from_ref(&branch),
        )
        .unwrap();
        let second = replay_ordered_archived_branches(
            ArchiveConfig::default(),
            std::slice::from_ref(&branch),
        )
        .unwrap();
        assert_eq!(first.stats, second.stats);
        assert_eq!(
            first
                .archive
                .entries()
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>(),
            second
                .archive
                .entries()
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>()
        );
        assert_eq!(first.provenance, second.provenance);
    }

    #[test]
    fn replay_reports_duplicate_dominated_and_same_cell_categories() {
        let config = ArchiveConfig {
            epsilons: [10.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        };
        let entry = |hash, dps| ArchiveEntry {
            hash,
            build: Build::default(),
            point: crate::archive::ArchivePoint::new([dps, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        let mut archive = Archive::new(config.clone());
        let stats = archive
            .replay_diagnosed([
                entry(1, 101.0),
                entry(1, 102.0),
                entry(2, 95.0),
                entry(3, 109.0),
                entry(4, 103.0),
            ])
            .unwrap();
        assert_eq!(
            stats,
            ArchiveReplayStats {
                inserted: 2,
                duplicate_hash: 1,
                dominated: 1,
                same_cell: 1,
            }
        );
    }

    #[test]
    fn one_branch_matches_direct_uniform_search_path() {
        let instance = bench::archive_front_instance();
        let mut start = fake_start(StartVariant::S0, 3);
        start.build.classes = instance.classes;
        start.build.level = instance.level;
        start.build.mastery = [50, 50];
        start.build.main_skill = Some(instance.main_skill.clone());
        start
            .build
            .skills
            .points
            .insert(instance.main_skill.clone(), 1);
        start.provenance.mastery_pair = instance.classes;
        start.provenance.main_skill = instance.main_skill.clone();
        let budget = UniformLnsBudget {
            evaluator_requests: 2,
            allocator_probes: 2,
            iterations: 1,
            restarts: 1,
            timeout: Duration::from_secs(2),
            local_seed: 17,
        };
        let base = instance.search_config(budget.timeout, budget.local_seed, false);

        let direct_config = uniform_lns_config(base, &start, budget).unwrap();
        let mut direct_engine = SearchEngine::try_new(instance.evaluator(), direct_config).unwrap();
        let direct = direct_engine.run(&instance.synthetic.as_ref().unwrap().items);

        let wrapped = run_uniform_lns_branch(
            instance.evaluator(),
            &instance.synthetic.as_ref().unwrap().items,
            instance.search_config(budget.timeout, budget.local_seed, false),
            &start,
            budget,
        );
        let wrapped = match wrapped {
            BranchOutcome::LocalCompleted(result)
            | BranchOutcome::LocalEvaluatorBudgetExhausted(result)
            | BranchOutcome::LocalWallStopped(result) => result,
            BranchOutcome::LocalFailed { error, .. } => {
                panic!("branch construction failed: {error:?}")
            }
        };
        assert_eq!(
            wrapped.classifications,
            classify_local_operation(true, &wrapped.outcome, &wrapped.telemetry)
        );
        assert_eq!(
            wrapped
                .diagnostics
                .contains(&LocalBranchDiagnostic::LocalAllocatorDiagnosticCeilingObserved),
            wrapped.outcome.work.allocator_probes >= budget.allocator_probes
        );
        assert_eq!(
            wrapped.allocator_diagnostic_ceiling_observed,
            wrapped.outcome.work.allocator_probes >= budget.allocator_probes
        );
        assert_eq!(wrapped.outcome.evals, direct.evals);
        assert_eq!(
            wrapped
                .outcome
                .archive
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>(),
            direct
                .archive
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn independent_branch_configuration_failure_does_not_hide_start() {
        let start = fake_start(StartVariant::S0, 3);
        let base = SearchConfig::default();
        let budget = UniformLnsBudget {
            evaluator_requests: 1,
            ..Default::default()
        };
        let instance = bench::archive_front_instance();
        let failed = run_uniform_lns_branch(
            instance.evaluator(),
            &instance.synthetic.as_ref().unwrap().items,
            base,
            &start,
            budget,
        );
        assert!(matches!(failed, BranchOutcome::LocalFailed { .. }));
        assert_eq!(start.provenance.canonical_hash, 3);
    }

    #[test]
    fn failed_branch_does_not_corrupt_successful_branch_replay() {
        let start = fake_start(StartVariant::S0, 3);
        let instance = bench::archive_front_instance();
        let failed = run_uniform_lns_branch(
            instance.evaluator(),
            &instance.synthetic.as_ref().unwrap().items,
            SearchConfig::default(),
            &start,
            UniformLnsBudget {
                evaluator_requests: 1,
                ..Default::default()
            },
        );
        assert!(matches!(failed, BranchOutcome::LocalFailed { .. }));

        let successful = ArchivedBranch {
            provenance: BranchProvenance {
                start: start.provenance,
                local_seed: 17,
            },
            entries: vec![ArchiveEntry {
                hash: 11,
                build: Build::default(),
                point: ArchivePoint::new([3.0; 8]),
            }],
        };
        let pooled = replay_ordered_archived_branches(
            ArchiveConfig::default(),
            std::slice::from_ref(&successful),
        )
        .unwrap();
        assert_eq!(pooled.stats.inserted, 1);
        assert_eq!(pooled.archive.entries().len(), 1);
        assert_eq!(pooled.provenance[0].branch.local_seed, 17);
    }
}
