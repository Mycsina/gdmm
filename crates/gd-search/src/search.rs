//! The minmax search engine: beam search over gear (sets couple slots),
//! simulated annealing over skills/attributes, beam search over devotions,
//! iterated coordinate descent with restarts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::allocator::{AttributeAllocator, SkillAllocator};
use crate::alns::{AlnsController, AlnsStats, SearchMode};
use gd_evaluator::quality::{BuildConstraints, ConstraintReport};
use gd_model::charsheet::{self, CharConfig};
#[cfg(test)]
use gd_model::clear::ClearMeta;
#[cfg(test)]
use gd_model::damage;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions::DevotionRules;
use gd_model::items::{self, ItemDb, SLOTS, SetRecord, Slot};
use gd_model::validation::{BuildValidator, Severity};

use gd_evaluator::build::{Build, BuildResult, Evaluator};

pub use gd_model::build_spec::{CandidateBuild, CandidateProvenance};

#[derive(Debug, Clone, Copy, Default)]
struct KernelRepairWork {
    kernel: gd_evaluator::cache::WorkSnapshot,
    specialized: gd_evaluator::cache::WorkSnapshot,
    backend_wall_time: Duration,
    specialized_wall_time: Duration,
}

#[derive(Debug, Clone, Copy)]
struct JointWorkCap {
    full_evaluator_limit: u64,
    allocator_probe_limit: u64,
}

/// Atomic reservations used by opt-in parallel specialist scans. Reserving
/// both counters before a candidate operation prevents workers from passing
/// the same last-cap check concurrently. Sequential specialists still use
/// the ordinary work-meter checks.
pub(crate) struct JointWorkBudget {
    full_evaluator: std::sync::atomic::AtomicU64,
    allocator_probe: std::sync::atomic::AtomicU64,
}

impl JointWorkBudget {
    pub(crate) fn new(full_evaluator: u64, allocator_probe: u64) -> Self {
        Self {
            full_evaluator: std::sync::atomic::AtomicU64::new(full_evaluator),
            allocator_probe: std::sync::atomic::AtomicU64::new(allocator_probe),
        }
    }

    pub(crate) fn reserve_full(&self) -> bool {
        let mut current = self
            .full_evaluator
            .load(std::sync::atomic::Ordering::Acquire);
        loop {
            if current == 0 {
                return false;
            }
            match self.full_evaluator.compare_exchange_weak(
                current,
                current - 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => current = observed,
            }
        }
    }

    pub(crate) fn reserve(&self) -> bool {
        let mut full = self
            .full_evaluator
            .load(std::sync::atomic::Ordering::Acquire);
        loop {
            if full == 0 {
                return false;
            }
            match self.full_evaluator.compare_exchange_weak(
                full,
                full - 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => full = observed,
            }
        }
        let mut probes = self
            .allocator_probe
            .load(std::sync::atomic::Ordering::Acquire);
        loop {
            if probes == 0 {
                self.full_evaluator
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
                return false;
            }
            match self.allocator_probe.compare_exchange_weak(
                probes,
                probes - 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => probes = observed,
            }
        }
    }
}

type KernelRepairResult = Result<
    (
        Build,
        Vec<Slot>,
        Duration,
        Duration,
        gd_evaluator::cache::WorkSnapshot,
        gd_evaluator::cache::WorkSnapshot,
        EvalOutcome,
        Vec<crate::constraint_kernel::CompositionStage>,
    ),
    (crate::alns::KernelRepairStatus, Box<KernelRepairWork>),
>;

fn sum_kernel_work(
    kernel: gd_evaluator::cache::WorkSnapshot,
    specialized: gd_evaluator::cache::WorkSnapshot,
    finalization: gd_evaluator::cache::WorkSnapshot,
    final_evaluation: gd_evaluator::cache::WorkSnapshot,
) -> gd_evaluator::cache::WorkSnapshot {
    let mut total = kernel;
    total.add_assign(specialized);
    total.add_assign(finalization);
    total.add_assign(final_evaluation);
    total
}

fn split_kernel_work(
    total: gd_evaluator::cache::WorkSnapshot,
) -> (
    gd_evaluator::cache::WorkSnapshot,
    gd_evaluator::cache::WorkSnapshot,
) {
    let mut kernel = total;
    kernel.constraint_checks = 0;
    kernel.validation_checks = 0;
    kernel.allocator_probes = 0;
    kernel.fast_evaluator_requests = 0;
    kernel.full_evaluator_requests = 0;
    kernel.rotation_evaluations = 0;
    kernel.fold_requests = 0;
    kernel.score_requests = 0;
    kernel.ledger_requests = 0;
    kernel.imported_roll_requests = 0;
    kernel.fold_cache_hits = 0;
    kernel.score_cache_hits = 0;
    kernel.ledger_cache_hits = 0;
    kernel.imported_roll_cache_hits = 0;
    kernel.constraint_cache_hits = 0;
    kernel.policy_cache_hits = 0;
    let mut specialized = total;
    specialized.kernel_model_builds = 0;
    specialized.kernel_solve_requests = 0;
    specialized.kernel_infeasible = 0;
    specialized.kernel_limits = 0;
    specialized.kernel_backend_failures = 0;
    specialized.kernel_translations = 0;
    specialized.kernel_completeness_gates = 0;
    specialized.kernel_validator_gates = 0;
    specialized.kernel_policy_gates = 0;
    specialized.kernel_requirement_gates = 0;
    specialized.kernel_constraint_report_gates = 0;
    specialized.kernel_set_parity_checks = 0;
    specialized.kernel_repair_requests = 0;
    (kernel, specialized)
}

/// Baseline sheet/dps values the `Balanced` objective normalizes against.
/// The natural choice is the player's own build, so the combined score is
/// "how much better is this build than mine" — 1.0 means equal, >1 better.
#[derive(Debug, Clone, Copy)]
pub struct Baseline {
    pub dps: f32,
    pub life: f32,
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
}

impl Default for Baseline {
    fn default() -> Self {
        // Model-side values of the acceptance build.
        // DPS baseline values for the acceptance build.
        Self {
            dps: 207_908.0,
            life: 12_006.0,
            da: 2_446.0,
            armor: 1_779.0,
            absorption: 78.0,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Objective {
    Dps,
    /// Weighted product of the DPS ratio and the survivability ratio, both
    /// normalized against the `SearchConfig::baseline` build. Equal to the
    /// geometric mean when both weights are 1. The survival ratio is the
    /// geometric mean of the life, DA, and effective-armor (armor x
    /// absorption) ratios.
    Balanced {
        dps_weight: f32,
        survival_weight: f32,
    },
    /// The ensemble objective: the per-profile DPS scores of the configured
    /// profile list, aggregated per `EnsembleConfig::aggregation`. The
    /// robustness floor, per-profile minimums, and the clear floor are
    /// constraints (see `EnsembleConfig`).
    Ensemble(gd_evaluator::ensemble::EnsembleConfig),
    /// Maximize the aggregated clear score over the
    /// clear-relevant profiles (dense trash pack, SR boss room). The clear
    /// score is the separate AoE model (`gd_model::clear`), never collapsed
    /// into single-target DPS.
    Clear(gd_evaluator::ensemble::EnsembleConfig),
    /// The scenario ensemble over the per-scenario
    /// TTW-with-sustain scores from the configured scenario ensemble. The
    /// per-scenario floors are hard constraints.
    Survival(gd_survival::SurvivalConfig),
    /// The scalarized objective of one diverse chain — a weight vector
    /// over the eight archive dimensions plus optional hard floors. The
    /// per-dimension score is the same fixed transform the hypervolume uses
    /// (`(v − reference) / epsilon` for maximized dimensions, the negated
    /// form for minimized ones), so the chain's fitness is expressed in
    /// epsilon cells above the reference. Weights on maximized dimensions
    /// add; weights on minimized dimensions subtract (fewer buttons is
    /// better). The floors fold into the constraint report as hard
    /// violations, so a chain never trades them away.
    Diverse(DiverseScalar),
}

/// One diverse chain's scalarization (see `Objective::Diverse`). The
/// driver constructs one per chain from the canonical chain list (see
/// `crate::diverse::canonical_chains`); `epsilons` and `reference` are the
/// archive's grid and the fixed per-dimension hypervolume reference,
/// declared before the run.
#[derive(Debug, Clone)]
pub struct DiverseScalar {
    /// Per-archive-dimension weights (aligned with
    /// `crate::archive::DIMENSIONS`).
    pub weights: [f32; 8],
    /// The archive epsilons of the run (the scalarization's grid).
    pub epsilons: [f32; 8],
    /// The fixed per-dimension reference of the run.
    pub reference: [f32; 8],
    /// Hard worst-scenario TTW-with-sustain floor (seconds) when set.
    pub survival_floor: Option<f32>,
    /// Hard aggregated-clear floor when set.
    pub clear_floor: Option<f32>,
    /// Hard rotation-button ceiling when set.
    pub max_buttons: Option<f32>,
    /// Hard APM ceiling when set.
    pub max_apm: Option<f32>,
    /// Hard farmability-cost ceiling when set.
    pub max_farm: Option<f32>,
    /// Survival ensemble used by this scalarization. `None` preserves the
    /// existing default six-scenario worst-profile behavior.
    pub survival_config: Option<gd_survival::SurvivalConfig>,
}

impl DiverseScalar {
    /// Whether the scalarization reads the clear dimension (a nonzero clear
    /// weight or a clear floor): the eval must produce the default ensemble.
    pub fn uses_clear(&self) -> bool {
        self.weights[crate::archive::Dimension::Clear as usize] > 0.0 || self.clear_floor.is_some()
    }

    /// Whether the scalarization reads the survival/burst dimensions (a
    /// nonzero weight or a survival floor): the eval must produce the
    /// default scenario ensemble.
    pub fn uses_survival(&self) -> bool {
        self.weights[crate::archive::Dimension::Survival as usize] > 0.0
            || self.weights[crate::archive::Dimension::Burst as usize] > 0.0
            || self.survival_floor.is_some()
            || self.survival_config.is_some()
    }

    /// The scalarized score of a build's eight archive-dimension values: the
    /// weight-weighted sum of the fixed normalized transforms.
    pub fn score(&self, values: &[f32; 8]) -> f32 {
        let mut score = 0.0f32;
        for dim in crate::archive::DIMENSIONS {
            let w = self.weights[dim as usize];
            if w == 0.0 {
                continue;
            }
            let v = values[dim as usize];
            let t = crate::diverse::oriented_value(
                v,
                dim,
                self.epsilons[dim as usize],
                self.reference[dim as usize],
            );
            score += w * t;
        }
        score
    }

    /// Epsilon-scaled shortfall from a floor or ceiling. `target` is the
    /// acceptable boundary; a positive result means `value` is worse than
    /// that boundary, irrespective of the dimension's raw direction.
    pub fn deficit(&self, value: f32, target: f32, dim: crate::archive::Dimension) -> f32 {
        let epsilon = self.epsilons[dim as usize];
        let reference = self.reference[dim as usize];
        (crate::diverse::oriented_value(target, dim, epsilon, reference)
            - crate::diverse::oriented_value(value, dim, epsilon, reference))
        .max(0.0)
    }

    /// The normalized dimension values of an outcome (the eval-computed
    /// ensemble/survival feed the clear/survival/burst slots; `None` reads
    /// zero, so a fast path that did not evaluate them contributes nothing).
    pub fn values(&self, out: &EvalOutcome) -> [f32; 8] {
        let result = &out.result;
        let life = result.sheet.life;
        let burst = out
            .survival
            .as_ref()
            .map(|s| {
                s.outcomes
                    .iter()
                    .map(|o| life / o.burst_damage_percentile.max(1.0))
                    .fold(f32::INFINITY, f32::min)
            })
            .unwrap_or(0.0);
        [
            out.execution_aggregate
                .unwrap_or_else(|| result.dps_total()),
            out.ensemble
                .as_ref()
                .map(|e| e.clear_aggregate)
                .unwrap_or(0.0),
            out.survival.as_ref().map(|s| s.aggregate).unwrap_or(0.0),
            burst,
            (result.sheet.energy_regen - result.energy_cost_per_sec)
                / result
                    .sheet
                    .energy_regen
                    .max(result.energy_cost_per_sec)
                    .max(1.0),
            f32::from(result.metrics.rotation_buttons),
            result.metrics.estimated_apm,
            out.farm.unwrap_or(0.0),
        ]
    }
}

pub struct SearchConfig {
    pub classes: [u8; 2],
    /// Path of the main skill (damage source).
    pub main_skill: Option<String>,
    /// Soft target for complete-build candidate evaluations counted by the
    /// search engine. Atomic initialization or operator steps can overshoot
    /// it before the next stop check. `None` keeps pure wall-clock
    /// termination.
    pub budget_evals: Option<u64>,
    pub objective: Objective,
    /// Baseline used by the `Balanced` objective (ignored otherwise).
    pub baseline: Baseline,
    /// Build viability requirements. The damage objective is considered only
    /// after these constraints are satisfied.
    pub constraints: BuildConstraints,
    pub level: u32,
    pub enemy_resist: [f32; N_TYPES],
    pub enemy_da: f32,
    pub enemy_armor: f32,
    pub enemy_absorption: f32,
    /// Whether the target can be frozen; freeze-bound debuff RR (Olexra's
    /// Flash Freeze) is ignored unless set.
    pub enemy_freeze_eligible: bool,
    /// Pack size of the configured single target (1 = isolated target; the
    /// clear score needs a pack profile to be nonzero).
    pub enemy_pack_size: f32,
    /// Pack spread radius (meters) of the configured single target.
    pub enemy_pack_radius: f32,
    pub beam_width: usize,
    pub timeout: Duration,
    pub top_n: usize,
    pub seed: u64,
    /// Stat roll mode under which candidates are evaluated. The result set is
    /// scored under this mode; `rerank` re-scores a saved result under
    /// another mode without re-running the search.
    pub roll_mode: gd_model::rolls::RollMode,
    /// Skill/mastery point budget of the instance
    /// the search runs on. `None` keeps the level-derived budget (250 at
    /// level 100). Setting it does not change any search algorithm; it
    /// re-scopes the feasible set to the configured instance's own space so
    /// the search and the exhaustive solver agree on the optimum.
    pub skill_budget: Option<u32>,
    /// Attribute point budget of the instance.
    /// `None` keeps the level-derived budget (109 at level 100). An instance
    /// whose space has no attribute dimension sets this to 0 (the single
    /// zero distribution); an instance with attribute interactions sets a
    /// small budget the exhaustive solver can enumerate jointly.
    pub attribute_budget: Option<u32>,
    /// Devotion star-point budget of the instance.
    /// `None` keeps the standard 55.
    pub devotion_budget: Option<u32>,
    /// When set, every evaluation replaces the static
    /// per-skill rate DPS with the rotation scheduler's DPS on the action
    /// stream (rotation-aware proc binding included). `None` keeps the
    /// static model.
    pub rotation: Option<gd_rotation::RotationConfig>,
    /// Optional target×execution aggregation used by the search objective.
    /// The archive dimensions remain unchanged.
    pub execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    pub execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    /// Primary target and execution names for the selected matrix.
    pub execution_primary_target: Option<String>,
    pub execution_primary: Option<String>,
    /// Minimum ratio for every non-primary matrix cell.
    pub execution_floor: Option<f32>,
    /// Top-level search architecture. `SearchMode::Coordinate` is the
    /// default phase pipeline; `SearchMode::Alns` runs the destroy/repair
    /// loop with adaptive operator selection. The coordinate pipeline remains
    /// available for comparison.
    pub search_mode: SearchMode,
    /// Experimental solver-backed gear repair for the ALNS adequacy gate.
    /// `None` preserves the existing ALNS operator set and trajectory.
    pub kernel_repair: Option<crate::alns::KernelRepairConfig>,
    /// Pareto archive: when set, every restart-final constraint-feasible
    /// build is inserted into the epsilon-dominance archive (see
    /// `crate::archive`). `None` keeps the search free of the archive
    /// evaluation cost.
    pub archive: Option<crate::archive::ArchiveConfig>,
    /// Optional query-selected frontier schema. `None` keeps the legacy
    /// eight-dimension archive exactly unchanged.
    pub frontier_schema: Option<crate::archive::FrontierSchema>,
    pub frontier_cost_weights: Option<gd_model::build_policy::ChangeCostWeights>,
    pub frontier_baseline: Option<Build>,
    /// Diverse-chain sink — the shared epsilon-dominance archive
    /// plus the target-cell repair parameters (see `crate::diverse`). When
    /// set, the chain archives every accepted incumbent and every candidate
    /// whose cheap signature lands in a new epsilon cell into the shared
    /// archive, and re-weights its operator roulette toward the
    /// underrepresented region at a fixed interval.
    pub diverse: Option<DiverseSink>,
    /// Injected starting incumbent. When set, ALNS restart 0 skips its own
    /// coordinate warm-up and enters the destroy/repair loop from this build
    /// directly. The injected build still passes spend/legalize and the full
    /// constraint report on entry, so injection cannot bypass the chain's
    /// constraints. `None` keeps the chain's own random-init warm-up
    /// (unchanged behavior).
    pub initial_build: Option<Build>,
    /// Exact candidate sidecar for the injected incumbent. When supplied,
    /// search carries this identity through non-gear operators and uses it
    /// as the authoritative row for the initial gear state.
    pub initial_candidate: Option<CandidateBuild>,
    /// Improve mode: keep the injected baseline exact before ALNS starts.
    /// Ordinary warm starts keep the legacy spend, legalize, and lock steps.
    pub preserve_initial_build: bool,
    /// Per-restart wall-clock bound of the
    /// coordinate warm-up (ALNS only). When the cap expires mid-init, the
    /// chain proceeds to the destroy/repair loop with the partial build as
    /// its starting incumbent instead of aborting. `None` keeps the whole
    /// budget available to init (unchanged behavior).
    pub init_budget_seconds: Option<f64>,
    /// Gear locks: hard requirements on equipped base items. A
    /// candidate build satisfies a lock when at least `count` equipped
    /// items' base names contain `fragment` (case-insensitive substring).
    /// The lock is enforced three ways: the init force-equips matching
    /// items (highest tier first), base-item removals and replacements are
    /// lock-checked (a locked item can be replaced only by another item
    /// matching the same fragments), and the constraint report marks builds
    /// that lose a locked piece infeasible.
    /// Empty (the default) keeps the search exactly as before.
    pub locked_items: Vec<LockSpec>,
    /// Compatibility base-path restriction for callers that cannot provide
    /// exact physical rows. New owned searches should use `search_source` so
    /// every mutable gear layer is constrained by the player's exact rows.
    /// `None` keeps the full game database for hypothetical searches.
    pub item_pool: Option<std::collections::HashSet<String>>,
    /// Source universe for every mutable gear layer. Hypothetical mode
    /// derives legal leaves from each candidate base; owned mode carries
    /// exact physical rows for base items, affixes, components, augments,
    /// and ascended/relic layers.
    pub search_source: SearchSource,
    /// Compiled build policy (canonical IDs only, baseline-
    /// anchored). `None` (the default) means unrestricted and behaves
    /// `None` (the default) means unrestricted. The policy is enforced during
    /// candidate validation.
    pub policy: Option<gd_model::build_policy::CompiledBuildPolicy>,
    /// Narrow phase selection. This is set only with `SearchMode::Subsystem`.
    pub improve_subsystems: Option<Vec<gd_model::build_policy::Subsystem>>,
    /// Optimize mode requires at least one replacement of an existing
    /// component or augment before it can return a result. Empty-slot fills
    /// may accompany that replacement but cannot qualify by themselves.
    pub optimize_replacements_only: bool,
}

#[derive(Debug, Clone, Default)]
pub enum SearchSource {
    #[default]
    Hypothetical,
    Owned {
        items: Vec<gd_model::inventory::OwnedItemInstance>,
        source_fingerprints: BTreeMap<String, String>,
    },
}

/// Compatibility name for callers compiled against the Stage A API. The
/// source is now orthogonal to the ascended layer and applies to all mutable
/// gear layers.
pub type AscendedSource = SearchSource;

/// One gear-lock requirement (see [`LockSpec`]). The type is the
/// absorbed policy definition (`gd_model::build_policy::LockSpec`);
/// re-exported here so `gd_search::search::LockSpec` keeps resolving for
/// existing call sites while callers route locks through
/// `BuildPolicy`.
pub use gd_model::build_policy::LockSpec;

/// One lock's resolved match report against the gear pool (the search
/// header's per-lock line).
#[derive(Debug, Clone, PartialEq)]
pub struct LockMatch {
    pub fragment: String,
    pub count: u32,
    /// Every base item whose name contains the fragment: (name, level, slot).
    pub matched: Vec<(String, u8, Slot)>,
}

/// A diverse chain's hook into the shared archive (see
/// `crate::diverse::SharedArchive`). One per chain; the archive is shared
/// across chains behind a mutex (the simplest correct design; the archive's
/// own invariants are insertion-order independent, the cap/eviction policy
/// is not — documented there).
pub struct DiverseSink {
    /// The chain's index (0-based), used for the per-chain insert counters.
    pub chain: usize,
    /// The shared archive all chains write into.
    pub shared: std::sync::Arc<std::sync::Mutex<crate::diverse::SharedArchive>>,
    /// Fail-closed run signal. A checkpoint failure sets this immediately;
    /// every chain checks it at its search-loop boundary.
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Target-cell repair cadence: every N ALNS iterations the chain picks
    /// an absent, one-step improvement neighbor of the current/recent cells,
    /// re-seeds from the nearest hard-floor-compatible archive build, and
    /// biases its roulette toward the stepped axis. 0 disables the repair.
    pub repair_interval: u64,
    /// Exact suffix length of recent accepted inserts used for local-density
    /// ranking. 0 fails closed and selects no target.
    pub recent_window: usize,
    /// The direction-bias strength (the operator roulette multiplier is
    /// `1 + strength × overlap`).
    pub bias_strength: f32,
    /// User-named target dimensions (positive per-dimension weights select
    /// eligible oriented axes; `None` permits every active grid axis).
    pub bias_dims: Option<[f32; 8]>,
    /// Product improve mode rejects unsupported headline mechanics before
    /// pooled dominance can evict a supported entry. Legacy diverse search
    /// leaves this disabled.
    pub confidence_gate: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            classes: [1, 2],
            main_skill: None,
            budget_evals: None,
            objective: Objective::Dps,
            baseline: Baseline::default(),
            constraints: BuildConstraints::default(),
            level: 100,
            enemy_resist: [0.0; N_TYPES],
            enemy_da: 0.0,
            enemy_armor: 0.0,
            enemy_absorption: 0.0,
            enemy_freeze_eligible: false,
            enemy_pack_size: 1.0,
            enemy_pack_radius: 6.0,
            beam_width: 64,
            timeout: Duration::from_secs(60),
            top_n: 5,
            seed: 42,
            roll_mode: gd_model::rolls::RollMode::Nominal,
            skill_budget: None,
            attribute_budget: None,
            devotion_budget: None,
            rotation: None,
            execution_profiles: Vec::new(),
            execution_aggregation: None,
            execution_primary_target: None,
            execution_primary: None,
            execution_floor: None,
            search_mode: SearchMode::Coordinate,
            kernel_repair: None,
            archive: None,
            frontier_schema: None,
            frontier_cost_weights: None,
            frontier_baseline: None,
            diverse: None,
            initial_build: None,
            initial_candidate: None,
            preserve_initial_build: false,
            init_budget_seconds: None,
            locked_items: Vec::new(),
            item_pool: None,
            search_source: SearchSource::Hypothetical,
            policy: None,
            improve_subsystems: None,
            optimize_replacements_only: false,
        }
    }
}

impl SearchConfig {
    /// Validate query-selected metrics before search starts. This keeps an
    /// unavailable practical result from being silently treated as static DPS.
    pub fn validate_frontier(&self) -> Result<(), String> {
        if let SearchSource::Owned {
            items,
            source_fingerprints,
        } = &self.search_source
        {
            if source_fingerprints.is_empty() {
                return Err("owned SearchSource requires source fingerprints".to_string());
            }
            for item in items {
                item.validate_identity()
                    .map_err(|error| format!("invalid owned SearchSource row: {error}"))?;
            }
        }
        if let Some(config) = self.kernel_repair {
            config.validate().map_err(str::to_string)?;
            if self.search_mode != SearchMode::Alns {
                return Err("kernel repair is available only in ALNS mode".into());
            }
        }
        let Some(schema) = self.frontier_schema else {
            return Ok(());
        };
        schema.validate()?;
        for axis in schema.axes() {
            match axis.metric {
                crate::archive::FrontierMetric::PracticalDps
                    if self.rotation.is_none()
                        || self.execution_profiles.is_empty()
                        || self.execution_aggregation.is_none() =>
                {
                    return Err(
                        "practical_dps requires a selected execution profile and aggregation"
                            .to_string(),
                    );
                }
                crate::archive::FrontierMetric::ChangeCost
                    if self.frontier_baseline.is_none() || self.frontier_cost_weights.is_none() =>
                {
                    return Err(
                        "change_cost requires an immutable baseline and typed weights".to_string(),
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub struct SearchEngine<'a> {
    pub ev: Evaluator<'a>,
    pub cfg: SearchConfig,
    /// Counters for acceptance callers. These count evaluation requests,
    /// including requests served by the evaluator cache.
    pub telemetry: std::sync::Arc<std::sync::Mutex<SearchTelemetry>>,
    /// Whether diagnostic counters and timers are collected. Disabled
    /// telemetry leaves the search path unchanged apart from this branch.
    telemetry_enabled: bool,
    telemetry_start: Option<Instant>,
    /// True only while the coordinate initializer is producing candidates.
    /// Diagnostic hooks use this to exclude later ALNS repair work.
    initializer_active: bool,
    /// Collect one typed observation for each compatible action attempt.
    /// Disabled by default because this is evidence-only detail.
    action_observations_enabled: bool,
    /// When set, every successful archive insertion records its wall-clock
    /// offset in `SearchOutcome::found_at`. Improve enables this to report
    /// time-to-first-improvement and time-to-current-best.
    timing_start: Option<Instant>,
    /// Engine-wide evaluation counter. `budget_evals` stops every run mode
    /// once this reaches the configured value.
    evals_used: std::sync::atomic::AtomicU64,
    /// Temporary absolute work limits for one opt-in joint action. Repair
    /// loops consult `out_of_budget`, so specialist paths cannot continue
    /// after the common action cap is exhausted.
    joint_work_cap: Option<JointWorkCap>,
    joint_work_budget: Option<std::sync::Arc<JointWorkBudget>>,
    /// One merged policy for this run. Legacy lock flags are absorbed once
    /// at construction; hot paths borrow this value and never clone it.
    compiled_policy: Option<gd_model::build_policy::CompiledBuildPolicy>,
    pub rng: StdRng,
    /// Optional caller-owned stop signal observed at existing search gates.
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Next gear slot visited by the bounded ALNS gear repair. Each repair
    /// scans one slot's complete eligible pool, so later slots are reachable
    /// even when a full multi-slot beam cannot finish before the deadline.
    gear_swap_cursor: usize,
    /// Per-vocab-id weights for the cheap gear pre-score. Each item's score
    /// is a weighted stat sum approximating its value to the sheet/DPS; the
    /// per-slot pools are truncated to the top-K before the expensive exact
    /// evaluation. Set members, conversions, and main-skill bonuses are
    /// exempt and always survive.
    approx_weights: Vec<f32>,
    /// Paths of set members whose set has a meaningful tier bonus (any tier
    /// beyond the first with stats/conversions/skill bonuses). Only these
    /// members are exempt from the pre-score: completing such a set can win
    /// even when its pieces are individually weak. Members of sets with no
    /// tier bonus are scored like any item.
    set_members: std::collections::HashSet<String>,
    /// Per-family prefix pools (indices into `ev.items.prefixes`), derived
    /// from the `LootRandomizerTable` leaf maps so the search only ever rolls
    /// affixes the game can actually place on the equipped item.
    affix_prefix_pools: [Vec<u32>; items::AffixFamily::COUNT],
    /// Per-family suffix pools (indices into `ev.items.suffixes`).
    affix_suffix_pools: [Vec<u32>; items::AffixFamily::COUNT],
    /// Coordinate pass index (0, 1, 2) of the current restart; the exact
    /// skill allocator runs a wide first pass and narrower refinement passes.
    pass_index: u8,
    /// Final-layout devotion legality shared with the validator, so the
    /// search never produces a layout the validator rejects.
    devotion_rules: gd_model::devotions::DevotionRules<'a>,
    /// Sorted constellation paths (deterministic move order).
    devotion_paths: Vec<String>,
    /// constellation path -> star point cost
    devotion_cost: HashMap<String, u32>,
    /// constellation path -> Zobrist hash of its allocated stars
    devotion_hash: HashMap<String, u64>,
    /// constellation path -> sorted sparse stat vector (sum of its stars,
    /// `_skill.dbr` payloads excluded, matching `fold_devotions`); feeds the
    /// dominance pruner.
    devotion_stats: HashMap<String, Vec<(u16, f32)>>,
    /// Constraint-report memo, keyed by the canonical full build hash
    /// (only whole-build `EvalOutcome`s carry a hash). Shared by the rayon
    /// workers, hence the mutex.
    constraint_cache: std::sync::Mutex<HashMap<u64, ConstraintReport>>,
    /// Policy validity memo, keyed by the same canonical full-build hash as
    /// the evaluation and constraint caches.
    policy_cache: std::sync::Mutex<HashMap<u64, bool>>,
    /// Per-slot runner-ups of the most recent gear pass,
    /// captured per reported build by `run` (purely additive bookkeeping —
    /// the beam's decisions never read this field).
    runner_ups: Vec<SlotRunnerUps>,
    /// Candidate sidecar emitted by the most recent gear beam. Subsequent
    /// non-gear operators carry it forward, while a gear mutation drops the
    /// changed slot before the next source resolution.
    candidate_state: Option<CandidateBuild>,
    /// Base-record projection of an owned source. This is the internal loot
    /// pool for owned searches; `SearchConfig::item_pool` remains only a
    /// compatibility input for callers that still provide path sets.
    owned_base_paths: std::collections::HashSet<String>,
    /// Record oracle-usefulness telemetry during ALNS runs (the
    /// exact trap classification and the leftover-placement agree-rate
    /// measurement). Off by default: the search trajectory, `evals`, and
    /// outputs are unchanged while false.
    pub oracle_telemetry: bool,
    /// Why restart-final builds failed the archive-eligibility gate
    /// (constraints / validator / user policy). This does not affect search
    /// decisions.
    pub(crate) restart_gate_rejections: RestartGateRejections,
    /// Test-only observation that an otherwise archive-eligible candidate was
    /// stopped by the structural validator. This keeps archive-gate tests
    /// from passing only because no candidate reached the insertion branch.
    #[cfg(test)]
    pub(crate) archive_gate_rejections: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SearchTelemetry {
    pub evaluation_requests: u64,
    pub baseline_evaluation_requests: u64,
    pub warm_start_identity: Option<bool>,
    /// The improve dispatcher path. Ordinary searches leave this unset.
    pub dispatch_path: Option<String>,
    pub skills_phase_calls: u64,
    pub devotions_phase_calls: u64,
    pub attributes_phase_calls: u64,
    pub gear_phase_calls: u64,
    pub addon_phase_calls: u64,
    /// Restart-final archive-gate totals, kept separate from pre-evaluation
    /// proposal rejections because these happen after a completed restart.
    pub restart_gate_rejections: RestartGateRejections,
    /// Counts of proposals rejected before an evaluator request, keyed by a
    /// stable reason name.
    pub pre_evaluation_rejections: std::collections::BTreeMap<String, u64>,
    /// Initializer phase timing and pool observations, keyed by phase name.
    pub initializer_phases: std::collections::BTreeMap<String, InitializerPhaseTelemetry>,
    pub initializer_pool_sizes: std::collections::BTreeMap<String, PoolSizeTelemetry>,
    /// Early initializer stops, with their accumulated wall and evaluator
    /// cost. A partial build can still become the ALNS incumbent.
    pub initializer_stops: std::collections::BTreeMap<String, InitializerFailureTelemetry>,
    /// Final initializer outcomes that were not feasible, with their
    /// accumulated wall and evaluator cost.
    pub initializer_failures: std::collections::BTreeMap<String, InitializerFailureTelemetry>,
    /// First feasible build produced by initialization, separate from the
    /// restart-final `SearchOutcome::first_feasible` event.
    pub initializer_first_feasible: Option<FrontImprovementTelemetry>,
    /// Wall time split by search pipeline stage.
    /// Destroy-operator wall time (the existing ALNS destroy boundary).
    pub mutation_wall_time: Duration,
    /// Legalization plus repair-operator wall time for ALNS proposals.
    pub legality_repair_wall_time: Duration,
    pub hashing_wall_time: Duration,
    /// Evaluator compute timings. Cache hits do not add compute time.
    pub evaluator_timing: gd_evaluator::cache::TimingSnapshot,
    /// Structural validation plus raw archive insertion.
    pub archive_wall_time: Duration,
    /// Number of distinct canonical proposal hashes observed before exact
    /// evaluation.
    pub unique_proposal_hashes: u64,
    #[serde(skip)]
    proposal_hashes: std::collections::HashSet<u64>,
    /// Evaluator count and elapsed offset for each observed front improvement.
    pub front_improvements: Vec<FrontImprovementTelemetry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InitializerPhaseTelemetry {
    pub calls: u64,
    pub wall_time: Duration,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSizeTelemetry {
    pub samples: u64,
    pub total: u64,
    pub max: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InitializerFailureTelemetry {
    pub count: u64,
    pub evaluations: u64,
    pub wall_time: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrontImprovementTelemetry {
    pub evaluation: u64,
    pub elapsed: Duration,
    pub hash: Option<u64>,
}

pub(crate) fn record_shared_pre_evaluation_rejection(
    telemetry: &std::sync::Arc<std::sync::Mutex<SearchTelemetry>>,
    reason: &'static str,
) {
    let mut telemetry = telemetry.lock().unwrap();
    *telemetry
        .pre_evaluation_rejections
        .entry(reason.to_string())
        .or_default() += 1;
}

pub(crate) fn record_shared_initializer_pool(
    telemetry: &std::sync::Arc<std::sync::Mutex<SearchTelemetry>>,
    name: &'static str,
    size: usize,
) {
    let mut telemetry = telemetry.lock().unwrap();
    let pool = telemetry
        .initializer_pool_sizes
        .entry(name.to_string())
        .or_default();
    pool.samples += 1;
    pool.total += size as u64;
    pool.max = pool.max.max(size as u64);
}

pub(crate) fn observe_shared_proposal_hash(
    telemetry: &std::sync::Arc<std::sync::Mutex<SearchTelemetry>>,
    ev: &Evaluator<'_>,
    build: &Build,
) -> u64 {
    let started = Instant::now();
    let hash = ev.build_hash(build);
    let mut telemetry = telemetry.lock().unwrap();
    telemetry.hashing_wall_time += started.elapsed();
    if telemetry.proposal_hashes.insert(hash) {
        telemetry.unique_proposal_hashes += 1;
    }
    hash
}

/// Approximate per-point weight of a vocab-named stat in the cheap gear
/// pre-score. Coarse but stable: a strong flat/% bonus, life, resists, DA,
/// CDR, or +speed always outranks weak filler. `0.0` means "no value in the
/// pre-score" (such stats neither help nor hurt survival of the top-K).
fn approx_stat_weight(name: &str) -> f32 {
    if name.is_empty() {
        return 0.0;
    }
    // Flat damage: offensive{Type}Min/Max for any type.
    if let Some(rest) = name.strip_prefix("offensive")
        && (rest.ends_with("Min") || rest.ends_with("Max"))
    {
        return 1.0;
    }
    // Weapon base damage (offensivePhysical) feeds only the small
    // weapon-damage portion of the hit; keep a token weight so strong
    // weapons still surface.
    if name == "offensivePhysical" {
        return 0.05;
    }
    if name.ends_with("Modifier") {
        if name.starts_with("offensive") {
            return match name {
                "offensiveDamageMultModifier" => 2_000.0,
                "offensiveTotalDamageModifier" => 40.0,
                "offensiveDamageModifier" => 30.0,
                "offensiveElementalModifier" => 25.0,
                "offensiveTotalResistance" => 300.0,
                _ => 20.0,
            };
        }
        return match name {
            "characterLifeModifier" => 100.0,
            "characterLifeRegenModifier" => 100.0,
            "characterAttackSpeedModifier"
            | "characterSpellCastSpeedModifier"
            | "characterTotalSpeedModifier"
            | "characterRunSpeedModifier" => 300.0,
            "characterDefensiveAbilityModifier" => 300.0,
            _ => 0.0,
        };
    }
    match name {
        "characterLife" | "characterLifeRegen" => 1.0,
        "characterOffensiveAbility" | "characterDefensiveAbility" => 3.0,
        "skillCooldownReduction" => 300.0,
        "skillManaCostReduction" => 100.0,
        "defensiveAbsorption" => 20.0,
        "defensiveAllResistance" => 120.0,
        "defensiveElementalResistance" => 90.0,
        "defensiveAllMaxResist" => 500.0,
        _ => {
            if name.starts_with("defensiveProtection") {
                // Armor: defensiveProtection (flat) and Modifier (percent).
                return if name.ends_with("Modifier") {
                    300.0
                } else {
                    0.5
                };
            }
            if name.starts_with("defensive") && !name.ends_with("Modifier") && !name.contains("Max")
            {
                // Per-type resists.
                return 15.0;
            }
            0.0
        }
    }
}

/// Per-slot candidate pools.
pub struct Pools {
    /// Item ids per slot.
    pub items: [Vec<u32>; 14],
    /// Augment ids per slot (by slot applicability flags).
    pub augments: [Vec<u32>; 14],
    /// Component ids per slot.
    pub components: [Vec<u32>; 14],
}

/// How many rejected candidates per slot a gear pass retains for the
/// per-slot runner-up table. Retention reads
/// the already-computed scan scores and never influences beam decisions, so
/// search results are unchanged (only extra memory).
pub const RUNNER_UP_CAP: usize = 8;

/// One retained candidate of a gear-slot scan: the item id and the rank key
/// it scored in that scan (the objective value for feasible builds; the
/// feasibility deficit tuple for infeasible ones).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunnerUp {
    /// Index into `ItemDb::items` (`u32::MAX` never appears: the
    /// two-handed offhand-empty sentinel is not a candidate item).
    pub item_id: u32,
    pub rank: RankKey,
}

/// The retained per-slot runner-ups of one gear pass.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotRunnerUps {
    pub slot: Slot,
    /// The pass-final build's item for this slot when the scan saw it
    /// (`None` when the slot came out empty or a later repair swapped in an
    /// item the scan never evaluated).
    pub chosen: Option<RunnerUp>,
    /// The top rejected candidates of the slot's scan, best rank first.
    pub runner_ups: Vec<RunnerUp>,
}

pub struct SearchOutcome {
    pub builds: Vec<(f32, Build, BuildResult)>,
    /// Per-build ensemble scores (aligned with `builds`; `None` when no
    /// ensemble objective is configured).
    pub ensemble_scores: Vec<Option<gd_evaluator::ensemble::EnsembleScores>>,
    /// Per-build survival scores (aligned with `builds`; `None` when no
    /// survival objective is configured).
    pub survival_scores: Vec<Option<gd_survival::SurvivalScores>>,
    pub evals: u64,
    pub elapsed: Duration,
    /// Wall-clock time from `run` start to the first restart whose final
    /// build is constraint-feasible (`None` when no feasible build was
    /// found).
    pub first_feasible: Option<Duration>,
    /// Total restarts whose final build was constraint-feasible.
    pub feasible_restarts: u32,
    /// Incremental-evaluation cache hits (the sum of every tier's hits).
    pub cache_hits: u64,
    /// Per-tier cache counters (requests/hits per fold/score/ledger
    /// cache, plus evictions).
    pub cache_stats: gd_evaluator::cache::CacheStats,
    /// Raw categorized work counts. These are diagnostic requests, not
    /// weighted units, and can overlap when one operation contains others.
    pub work: gd_evaluator::cache::WorkSnapshot,
    /// Per-build per-slot runner-up tables (aligned with
    /// `builds`), retained from the gear pass that produced each build.
    pub slot_runner_ups: Vec<Vec<SlotRunnerUps>>,
    /// ALNS measurement block (per-operator success rates, evals,
    /// runtimes, and the weight evolution samples). `None` in coordinate
    /// mode.
    pub alns_stats: Option<AlnsStats>,
    /// Pareto archive built over the restart-final feasible builds
    /// (empty when no archive is configured). Entries are unique by the
    /// canonical build hash and epsilon-nondominated over the archive
    /// dimensions (see `crate::archive`).
    pub archive: Vec<crate::archive::ArchiveEntry>,
    /// Optimize-mode report (baseline vs final plus the per-slot
    /// addon changes with marginal score deltas). `None` outside optimize
    /// mode.
    pub optimize: Option<OptimizeReport>,
    /// A fail-closed rejection for an imported optimize-mode build. Normal
    /// search paths leave this unset and report only valid candidates.
    pub rejection: Option<String>,
    /// The policy status of the first returned build, or of the rejected
    /// imported build when no result was returned. Policy failures stay
    /// separate from game constraint deficits.
    pub policy_report: Option<gd_model::build_policy::PolicyReport>,
    /// Per-candidate wall-clock offsets from run start, recorded when
    /// result timing is enabled and the candidate enters the archive (or,
    /// in subsystem mode, when its exact phase completes). Hashes missing
    /// from this map were produced without a stamp.
    pub found_at: std::collections::BTreeMap<u64, Duration>,
    /// Candidate provenance keyed by the identity hash. Legacy searches keep
    /// this empty; owned candidate paths populate it at the output boundary.
    pub candidate_provenance: BTreeMap<u64, CandidateProvenance>,
    /// Complete candidate sidecars aligned with `candidate_provenance`. This
    /// keeps interaction consumers from reconstructing a physical row from a
    /// returned structural build.
    pub candidate_builds: BTreeMap<u64, CandidateBuild>,
    /// Candidate sidecars aligned one-for-one with `builds`. Consumers that
    /// present or compare the returned rows must use this index rather than
    /// searching by structural `Build` equality.
    pub candidate_builds_aligned: Vec<Option<CandidateBuild>>,
}

/// Optimize-mode report: the spec build's baseline evaluation, the final
/// build's evaluation, and the per-slot addon changes with their marginal
/// score deltas (each measured in the final context — the final build with
/// that one change reverted).
#[derive(Debug, Clone)]
pub struct OptimizeReport {
    pub baseline_dps: f32,
    /// The spec build's constraint violations (before any change).
    pub baseline_violations: u32,
    pub final_dps: f32,
    pub changes: Vec<AddonChange>,
    /// Spec gear paths that do not resolve in the item db (the slot is left
    /// unequipped; the report must name them).
    pub unresolved_gear: Vec<(Slot, String)>,
    pub trace: OptimizeTrace,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OptimizeScenario {
    pub scenario: String,
    pub no_heal_ttw: f32,
    pub sustain_ttw: f32,
    pub sustain_per_sec: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OptimizeObservation {
    pub dps: f32,
    pub life: f32,
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
    pub scenarios: Vec<OptimizeScenario>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OptimizeStep {
    /// Mutable domain that produced this accepted move.
    #[serde(default = "default_optimize_domain")]
    pub domain: String,
    pub round: u32,
    pub slot: String,
    pub before_component: Option<String>,
    pub after_component: Option<String>,
    pub before_augment: Option<String>,
    pub after_augment: Option<String>,
    /// Addon Cartesian candidate upper bound before applicability/deadline
    /// pruning. Non-addon phase steps currently emit zero here.
    pub candidates_possible: u64,
    pub before: OptimizeObservation,
    pub after: OptimizeObservation,
    pub rank_reason: String,
}

fn default_optimize_domain() -> String {
    "addons".to_string()
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OptimizeTrace {
    pub baseline: OptimizeObservation,
    pub final_state: OptimizeObservation,
    pub steps: Vec<OptimizeStep>,
}

/// One addon-layer change of the optimize mode: the slot, the changeable
/// kind, the spec's choice, the optimized choice, and the marginal score.
#[derive(Debug, Clone)]
pub struct AddonChange {
    pub slot: Slot,
    pub kind: AddonKind,
    pub before: Option<String>,
    pub after: Option<String>,
    /// The final build's DPS with this change reverted (the marginal before).
    /// NaN when the deadline expired before the marginal was measured.
    pub restored_dps: f32,
    /// The final build's DPS (the marginal after).
    pub final_dps: f32,
}

fn has_addon_replacement(spec: &Build, build: &Build) -> bool {
    SLOTS
        .iter()
        .filter(|&&slot| slot != Slot::Relic)
        .any(|&slot| {
            matches!(
                (
                    spec.gear.component.get(&slot),
                    build.gear.component.get(&slot)
                ),
                (Some(before), Some(after)) if before != after
            ) || matches!(
                (spec.gear.augment.get(&slot), build.gear.augment.get(&slot)),
                (Some(before), Some(after)) if before != after
            )
        })
}

/// Restart-final gate accounting: why completed restarts' final builds
/// failed the archive-eligibility test (game constraints, structural
/// validity, user policy). This does not affect search decisions; it
/// never influences search decisions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RestartGateRejections {
    /// Finals whose game constraints were not met.
    pub constraint_infeasible: u64,
    /// Constraint-feasible finals the structural validator rejects.
    pub validator_invalid: u64,
    /// Feasible+valid finals the compiled user policy rejects.
    pub policy_invalid: u64,
}

/// The changeable addon layer of the optimize mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddonKind {
    Component,
    Augment,
    RelicBonus,
}

/// One entry of the search's reported-top list: the rank, the build, its
/// primary result, the per-profile/survival scores when configured, and the
/// gear pass's per-slot runner-up retention.
type TopEntry = (
    RankKey,
    Build,
    BuildResult,
    Option<gd_evaluator::ensemble::EnsembleScores>,
    Option<f32>,
    Option<f32>,
    Option<gd_survival::SurvivalScores>,
    Vec<SlotRunnerUps>,
);

#[derive(Debug, Clone)]
pub struct EvalOutcome {
    /// Whether this outcome is a score or an explicit candidate rejection.
    /// Rejected candidates must be handled by rank/archive callers and are
    /// never represented as a hypothetical score.
    pub status: EvaluationStatus,
    pub result: BuildResult,
    /// Independently evaluated static DPS for a selected static frontier axis.
    pub static_dps: Option<f32>,
    pub ensemble: Option<gd_evaluator::ensemble::EnsembleScores>,
    /// Selected target×execution objective value, when configured.
    pub execution_aggregate: Option<f32>,
    /// Matrix floor deficit, when configured.
    pub execution_floor_deficit: Option<f32>,
    /// Survival scores when the objective is `Objective::Survival`.
    pub survival: Option<gd_survival::SurvivalScores>,
    /// The build's farmability cost when the outcome came from a
    /// whole-build evaluation (the cheap per-build affix scan; `None` on the
    /// gear beam's fast-path outcomes).
    pub farm: Option<f32>,
    /// Canonical full build hash when the outcome came from a whole-build
    /// evaluation ([`SearchEngine::eval`]); `None` for the gear beam's
    /// fast-path outcomes, whose pre-folded base is not a function of the
    /// build. The constraint-report cache is keyed on it.
    pub hash: Option<u64>,
    /// The gear-lock fragments this build violates (empty when all
    /// locks are satisfied or no locks are configured). Computed from the
    /// build's gear at evaluation time and folded into the constraint
    /// report as hard violations.
    pub lock_violations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvaluationStatus {
    Valid,
    CandidateRejected(String),
}

impl EvalOutcome {
    fn candidate_rejected(reason: impl Into<String>) -> Self {
        Self {
            status: EvaluationStatus::CandidateRejected(reason.into()),
            result: BuildResult::default(),
            static_dps: None,
            ensemble: None,
            execution_aggregate: None,
            execution_floor_deficit: None,
            survival: None,
            farm: None,
            hash: None,
            lock_violations: Vec::new(),
        }
    }

    fn is_valid(&self) -> bool {
        matches!(self.status, EvaluationStatus::Valid)
    }
}

/// Evaluation output retaining candidate-local provenance. Structural
/// consumers can continue using [`EvalOutcome`]; cache/archive owners use
/// `identity` when exact physical copies must remain distinct.
#[derive(Debug, Clone)]
pub struct CandidateEvaluation {
    pub candidate: CandidateBuild,
    pub outcome: EvalOutcome,
    /// Full identity: structural build hash plus serialized physical
    /// provenance. This string, together with the sidecar, is authoritative;
    /// `identity_hash` is only a map/index convenience.
    pub identity: String,
    pub identity_hash: u64,
}

/// Equipped set piece counts per set record path, tracked by each partial
/// beam state so the exact `SetRecord` tier can be folded when a piece that
/// belongs to a set is added (replacing the previous tier, never accumulating).
type SetCounts = HashMap<String, u32>;

/// A devotion layout-search beam state: the build plus its sorted
/// constellation layout and point cost (the granted stat vector is derived
/// on demand for the dominance pruner).
struct DevotionState {
    build: Build,
    /// The exact physical sidecar for this layout. Devotion moves are
    /// non-gear mutations, so the selected rows remain authoritative across
    /// the whole layout beam.
    candidate: Option<CandidateBuild>,
    layout: Vec<String>,
    cost: u32,
}

/// Non-dominated layout signature kept by the dominance pruner.
struct DomEntry {
    cost: u32,
    stats: Vec<(u16, f32)>,
}

/// Total star point cost of a layout.
fn layout_cost(layout: &[String], cost: &HashMap<String, u32>) -> u32 {
    layout
        .iter()
        .map(|p| cost.get(p).copied().unwrap_or(0))
        .sum()
}

/// True iff `a`'s granted stats cover `b`'s componentwise over the union of
/// stat indices (a missing index reads as 0; a negative extra stat in `a`
/// breaks coverage).
fn stats_cover(a: &[(u16, f32)], b: &[(u16, f32)]) -> bool {
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() || j < b.len() {
        let ai = a.get(i).map(|x| x.0).unwrap_or(u16::MAX);
        let bi = b.get(j).map(|x| x.0).unwrap_or(u16::MAX);
        if ai == bi {
            if a[i].1 < b[j].1 {
                return false;
            }
            i += 1;
            j += 1;
        } else if ai < bi {
            if a[i].1 < 0.0 {
                return false;
            }
            i += 1;
        } else if b[j].1 > 0.0 {
            return false;
        } else {
            j += 1;
        }
    }
    true
}

// The beam state carries the expensive maps behind `Arc`: the per-candidate
// hot loop bumps refcounts instead of cloning HashMaps, and only a candidate
// that actually changes a map (equips a set piece, gains a skill level)
// pays the clone (via make_mut). The `Build` is cloned once per kept
// candidate, not per evaluated item.
type BeamState = (
    Build,
    Vec<f32>,
    Arc<SetCounts>,
    Arc<HashMap<String, u8>>,
    Arc<Vec<gd_model::vocab::SparseStat>>,
    Option<CandidateBuild>,
);
type ScoredBeamState = (
    RankKey,
    // Candidate item id (`u32::MAX` = keep the prefix state without this
    // slot, i.e. the two-handed offhand-empty case).
    u32,
    Option<gd_model::inventory::OwnedItemInstance>,
    Arc<SetCounts>,
    Arc<HashMap<String, u8>>,
);

/// One gear-scan task's output: the materialized beam states plus the
/// retained top scored candidates.
type PrefixScanResult = (Vec<BeamState>, Vec<(RankKey, u32)>);

/// Feasibility is lexicographically dominant. For infeasible builds the next
/// keys minimize violation count and normalized deficit; for feasible builds
/// they maximize the configured objective and use defensive margin only as a
/// deterministic tie-breaker.
pub type RankKey = (u8, f32, f32, f32);

#[derive(Debug, Clone, Copy)]
struct OptimizeRank {
    feasible: bool,
    no_heal_ttw: [f32; 6],
    sustain_per_sec: [f32; 6],
    tie: RankKey,
}

impl OptimizeRank {
    fn cmp_rank(a: RankKey, b: RankKey) -> std::cmp::Ordering {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.total_cmp(&b.2))
            .then_with(|| a.3.total_cmp(&b.3))
    }
}

impl PartialEq for OptimizeRank {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for OptimizeRank {}

impl PartialOrd for OptimizeRank {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OptimizeRank {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.feasible, other.feasible) {
            (false, false) => Self::cmp_rank(self.tie, other.tie),
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (true, true) => self
                .no_heal_ttw
                .iter()
                .zip(other.no_heal_ttw)
                .map(|(a, b)| a.total_cmp(&b))
                .find(|ordering| *ordering != std::cmp::Ordering::Equal)
                .unwrap_or_else(|| {
                    self.sustain_per_sec
                        .iter()
                        .zip(other.sustain_per_sec)
                        .map(|(a, b)| a.total_cmp(&b))
                        .find(|ordering| *ordering != std::cmp::Ordering::Equal)
                        .unwrap_or_else(|| Self::cmp_rank(self.tie, other.tie))
                }),
        }
    }
}

/// Result of the bounded, deterministic repairs allowed after one gear
/// slot replacement.
#[derive(Debug, Clone)]
pub struct LocalGearRepair {
    pub build: Build,
    /// Final stage-chain state, even when no legal strict improvement was
    /// found. Pair advice uses this to carry a tier-1/2 state into the next
    /// slot's repair without discarding a not-yet-improving intermediate.
    pub working: Build,
    /// Highest repair layer that changed the final stage-chain state.
    pub working_tier: u8,
    pub highest_tier: u8,
    pub evaluations: u64,
    pub secondary_changes: Vec<String>,
    /// Changes in the final stage-chain state. Pair advice consumes this
    /// state after both replacements have been repaired together.
    pub working_secondary_changes: Vec<String>,
    pub rejection: Option<String>,
    /// The specialized stage that hit its bounded repair context, if any.
    pub limit_stage: Option<crate::constraint_kernel::CompositionStage>,
}

#[derive(Debug, Clone, Copy)]
struct RepairContext {
    deadline: Option<Instant>,
    evaluator_limit: Option<u64>,
    allocator_probe_limit: Option<u64>,
    evaluator_start: u64,
    allocator_probe_start: u64,
}

impl RepairContext {
    fn deadline_exhausted(self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

/// Input for a composition-aware solver-backed gear repair. The caller must
/// name every specialized stage that the repair is allowed to use.
pub struct ComposedGearRepairRequest<'a> {
    pub baseline: &'a Build,
    pub free_slots: BTreeSet<Slot>,
    pub candidates: BTreeMap<Slot, crate::constraint_kernel::Layer1Candidates>,
    pub stages: crate::constraint_kernel::CompositionStages,
    pub limits: gd_constraints::SolveLimits,
    pub min_base_changes: Option<u32>,
    pub max_base_changes: Option<u32>,
    /// Absolute wall-clock bound for all downstream specialized stages.
    pub deadline: Option<Instant>,
    /// Maximum number of full evaluator requests made by those stages.
    pub evaluator_limit: Option<u64>,
    /// Maximum allocator probes made by those stages.
    pub allocator_probe_limit: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ComposedGearRepair {
    pub build: Build,
    pub changed_slots: Vec<Slot>,
    pub stages_run: Vec<crate::constraint_kernel::CompositionStage>,
    /// Backend timing and status from the exact kernel request. The study
    /// reports this value directly; it is not inferred from outer timing.
    pub kernel_telemetry: gd_constraints::KernelTelemetry,
    /// Wall time spent in the named addon/attribute/skill stages after the
    /// kernel returned its provisional assignment.
    pub specialized_wall_time: Duration,
    /// The single final evaluator result for this composed candidate.
    /// Callers must reuse it for scoring and reports.
    pub evaluation: EvalOutcome,
}

#[derive(Debug, Clone)]
pub enum ComposedGearRepairFailure {
    Kernel {
        code: String,
        message: String,
        kernel_telemetry: Option<gd_constraints::KernelTelemetry>,
    },
    StageNotPermitted {
        stage: crate::constraint_kernel::CompositionStage,
        message: String,
        specialized_wall_time: Duration,
        kernel_telemetry: Option<gd_constraints::KernelTelemetry>,
    },
    StageFailure {
        stage: crate::constraint_kernel::CompositionStage,
        message: String,
        specialized_wall_time: Duration,
        kernel_telemetry: Option<gd_constraints::KernelTelemetry>,
    },
    Limit {
        stage: crate::constraint_kernel::CompositionStage,
        message: String,
        specialized_wall_time: Duration,
        kernel_telemetry: Option<gd_constraints::KernelTelemetry>,
    },
    FinalAuthoritativeRejection {
        gates: crate::constraint_kernel::AuthoritativeGates,
        specialized_wall_time: Duration,
        kernel_telemetry: Option<gd_constraints::KernelTelemetry>,
    },
}

#[derive(Debug, Clone)]
pub enum ComposedGearRepairOutcome {
    Repaired(Box<ComposedGearRepair>),
    Failed(ComposedGearRepairFailure),
}

fn error_code(error: &crate::constraint_kernel::Layer1Error) -> &'static str {
    match error {
        crate::constraint_kernel::Layer1Error::InvalidRequest { code, .. }
        | crate::constraint_kernel::Layer1Error::UnsupportedPolicy { code, .. }
        | crate::constraint_kernel::Layer1Error::UnsupportedConstraint { code, .. }
        | crate::constraint_kernel::Layer1Error::UnsupportedField { code, .. }
        | crate::constraint_kernel::Layer1Error::Translation { code, .. }
        | crate::constraint_kernel::Layer1Error::AuthoritativeRejection { code, .. } => code,
    }
}

fn skill_signature(ev: &gd_evaluator::build::Evaluator<'_>, build: &Build) -> Vec<(String, u8)> {
    let mut signature = Vec::new();
    for tree in ev.trees {
        signature.push((
            tree.mastery.path.clone(),
            ev.gear_skill_bonus(build, &tree.mastery.path),
        ));
        signature.extend(
            tree.skills
                .iter()
                .map(|skill| (skill.path.clone(), ev.gear_skill_bonus(build, &skill.path))),
        );
    }
    signature.sort();
    signature
}

fn local_secondary_changes(baseline: &Build, candidate: &Build) -> Vec<String> {
    let mut changes = Vec::new();
    if baseline.attributes != candidate.attributes {
        changes.push(format!(
            "attributes: {:?} -> {:?}",
            baseline.attributes, candidate.attributes
        ));
    }
    if baseline.mastery != candidate.mastery {
        changes.push(format!(
            "mastery: {:?} -> {:?}",
            baseline.mastery, candidate.mastery
        ));
    }
    let skill_paths: std::collections::BTreeSet<String> = baseline
        .skills
        .points
        .keys()
        .chain(candidate.skills.points.keys())
        .cloned()
        .collect();
    for path in skill_paths {
        let before = baseline.skills.points.get(&path).copied().unwrap_or(0);
        let after = candidate.skills.points.get(&path).copied().unwrap_or(0);
        if before != after {
            changes.push(format!("skill {path}: {before} -> {after}"));
        }
    }
    if baseline.devotions.stars != candidate.devotions.stars {
        changes.push(format!(
            "devotion stars: {:?} -> {:?}",
            baseline.devotions.stars, candidate.devotions.stars
        ));
    }
    if baseline.devotions.constellations != candidate.devotions.constellations {
        changes.push(format!(
            "devotion constellations: {:?} -> {:?}",
            baseline.devotions.constellations, candidate.devotions.constellations
        ));
    }
    for slot in gd_model::items::SLOTS {
        if baseline.gear.component.get(slot) != candidate.gear.component.get(slot) {
            changes.push(format!(
                "{slot:?} component: {:?} -> {:?}",
                baseline.gear.component.get(slot),
                candidate.gear.component.get(slot)
            ));
        }
        if baseline.gear.augment.get(slot) != candidate.gear.augment.get(slot) {
            changes.push(format!(
                "{slot:?} augment: {:?} -> {:?}",
                baseline.gear.augment.get(slot),
                candidate.gear.augment.get(slot)
            ));
        }
        if baseline.gear.prefix.get(slot) != candidate.gear.prefix.get(slot) {
            changes.push(format!(
                "{slot:?} prefix: {:?} -> {:?}",
                baseline.gear.prefix.get(slot),
                candidate.gear.prefix.get(slot)
            ));
        }
        if baseline.gear.suffix.get(slot) != candidate.gear.suffix.get(slot) {
            changes.push(format!(
                "{slot:?} suffix: {:?} -> {:?}",
                baseline.gear.suffix.get(slot),
                candidate.gear.suffix.get(slot)
            ));
        }
        if baseline.gear.ascended.get(slot) != candidate.gear.ascended.get(slot) {
            changes.push(format!(
                "{slot:?} Ascended bonus: {:?} -> {:?}",
                baseline.gear.ascended.get(slot),
                candidate.gear.ascended.get(slot)
            ));
        }
    }
    if baseline.gear.relic_bonus != candidate.gear.relic_bonus {
        changes.push(format!(
            "relic bonus: {:?} -> {:?}",
            baseline.gear.relic_bonus, candidate.gear.relic_bonus
        ));
    }
    changes
}

impl<'a> SearchEngine<'a> {
    /// Construct an engine after validating query-selected frontier
    /// requirements. Product boundaries should use this constructor so an
    /// invalid practical or change-cost request becomes a normal error.
    pub fn try_new(ev: Evaluator<'a>, cfg: SearchConfig) -> Result<Self, String> {
        cfg.validate_frontier()?;
        Ok(Self::new(ev, cfg))
    }

    /// Construct an engine for existing library callers. This compatibility
    /// constructor does not panic on invalid frontier configuration; callers
    /// that accept user configuration must use [`Self::try_new`].
    pub fn new(ev: Evaluator<'a>, cfg: SearchConfig) -> Self {
        let owned_base_paths = match &cfg.search_source {
            SearchSource::Owned { items, .. } => {
                items.iter().map(|item| item.base_record.clone()).collect()
            }
            SearchSource::Hypothetical => std::collections::HashSet::new(),
        };
        let mut compiled_policy = cfg.policy.clone();
        if !cfg.locked_items.is_empty() {
            let p = compiled_policy.get_or_insert_with(Default::default);
            for lock in &cfg.locked_items {
                if !p.gear.legacy_locks.contains(lock) {
                    p.gear.legacy_locks.push(lock.clone());
                }
            }
        }
        let approx_weights = (0..ev.vocab.len())
            .map(|i| approx_stat_weight(ev.vocab.name(i as u16)))
            .collect();
        let mut set_members = std::collections::HashSet::new();
        for set in ev.sets.values() {
            let interesting = set.stats.iter().skip(1).any(|tier| !tier.is_empty())
                || set.conversions.iter().skip(1).any(|c| *c != (0, 0, 0.0))
                || set
                    .skill_bonuses
                    .iter()
                    .skip(1)
                    .any(|tier| !tier.is_empty());
            if interesting {
                set_members.extend(set.members.iter().cloned());
            }
        }
        let (affix_prefix_pools, affix_suffix_pools) = build_affix_pools(ev.items);
        let devotion_rules = gd_model::devotions::DevotionRules::new(
            ev.constellations,
            ev.affinity,
            ev.devotion_names,
        );
        let devotion_rules = DevotionRules {
            budget: cfg
                .devotion_budget
                .unwrap_or(gd_model::devotions::DEVOTION_POINT_BUDGET),
            ..devotion_rules
        };
        // Zobrist hashes keying the transposition table: one u64 per
        // constellation over its allocated stars, so a layout hashes to the
        // XOR of its members' values (equal to the hash of its star set).
        // The scheme is reusable by the incremental-evaluation cache.
        let devotion_hasher =
            gd_model::devotions::DevotionHasher::new(ev.star_stats.keys().cloned());
        let mut devotion_paths: Vec<String> = ev.constellations.keys().cloned().collect();
        devotion_paths.sort();
        let devotion_cost = devotion_paths
            .iter()
            .map(|p| (p.clone(), ev.constellations[p].len() as u32))
            .collect();
        let devotion_hash = devotion_paths
            .iter()
            .map(|p| {
                let stars = ev.constellations[p]
                    .iter()
                    .filter(|s| !s.ends_with("_skill.dbr"))
                    .map(String::as_str);
                (p.clone(), devotion_hasher.hash_stars(stars))
            })
            .collect();
        let devotion_stats = devotion_paths
            .iter()
            .map(|p| {
                let mut stats: Vec<(u16, f32)> = Vec::new();
                for star in &ev.constellations[p] {
                    if star.ends_with("_skill.dbr") {
                        continue;
                    }
                    if let Some(star_stats) = ev.star_stats.get(star) {
                        for &(i, v) in star_stats {
                            match stats.binary_search_by(|&(idx, _)| idx.cmp(&i)) {
                                Ok(pos) => stats[pos].1 += v,
                                Err(pos) => stats.insert(pos, (i, v)),
                            }
                        }
                    }
                }
                (p.clone(), stats)
            })
            .collect();
        let mut ev = ev;
        // A physical source carries the authoritative roll identity even
        // when the starting BuildSpec omitted a roll table.  Keep nominal
        // behavior for the empty/non-owned path, but make every exact owned
        // candidate enter the evaluator's imported-roll path.
        if matches!(cfg.search_source, SearchSource::Owned { .. }) {
            ev.roll_mode = gd_model::rolls::RollMode::Imported;
        } else {
            ev.roll_mode = cfg.roll_mode;
        }
        ev.cache.enable_work_meter();
        Self {
            ev,
            cfg,
            telemetry: std::sync::Arc::new(std::sync::Mutex::new(SearchTelemetry::default())),
            telemetry_enabled: false,
            telemetry_start: None,
            initializer_active: false,
            action_observations_enabled: false,
            timing_start: None,
            evals_used: std::sync::atomic::AtomicU64::new(0),
            joint_work_cap: None,
            joint_work_budget: None,
            compiled_policy,
            rng: StdRng::seed_from_u64(0),
            stop: None,
            gear_swap_cursor: 0,
            approx_weights,
            set_members,
            affix_prefix_pools,
            affix_suffix_pools,
            pass_index: 0,
            devotion_rules,
            devotion_paths,
            devotion_cost,
            devotion_hash,
            devotion_stats,
            constraint_cache: Default::default(),
            policy_cache: Default::default(),
            runner_ups: Vec::new(),
            candidate_state: None,
            owned_base_paths,
            oracle_telemetry: false,
            restart_gate_rejections: RestartGateRejections::default(),
            #[cfg(test)]
            archive_gate_rejections: 0,
        }
    }

    pub fn build_pools(&self, items: &ItemDb) -> Pools {
        build_pools(items, self.effective_item_pool())
    }

    fn effective_item_pool(&self) -> Option<&std::collections::HashSet<String>> {
        self.cfg
            .item_pool
            .as_ref()
            .or_else(|| (!self.owned_base_paths.is_empty()).then_some(&self.owned_base_paths))
    }

    pub fn telemetry_snapshot(&self) -> SearchTelemetry {
        let mut telemetry = self.telemetry.lock().unwrap().clone();
        telemetry.restart_gate_rejections = self.restart_gate_rejections;
        if self.telemetry_enabled {
            telemetry.evaluator_timing = self.ev.cache.timing_snapshot();
        }
        telemetry
    }

    /// Return the raw categorized work counts for this search session.
    pub fn work_snapshot(&self) -> gd_evaluator::cache::WorkSnapshot {
        self.ev.cache.work_snapshot()
    }

    /// Enable raw work accounting without changing search behavior.
    pub fn enable_work_meter(&self) {
        self.ev.cache.enable_work_meter();
    }

    /// Disable raw work accounting without changing search behavior.
    pub fn disable_work_meter(&self) {
        self.ev.cache.disable_work_meter();
    }

    /// Enable the detailed search instrumentation. It is opt-in because
    /// timers and proposal tracking add observer overhead to the hot path.
    pub fn enable_telemetry(&mut self) {
        self.ev.cache.reset_timing();
        self.ev.cache.enable_timing();
        self.telemetry_enabled = true;
    }

    /// Enable opt-in per-attempt compatible-action observations. This adds
    /// only evidence records and does not alter controller, evaluator, or
    /// acceptance behavior.
    pub fn enable_action_observations(&mut self) {
        self.action_observations_enabled = true;
        // Action records carry evaluator compute timing even when the
        // broader run telemetry stream is not enabled. Timing remains
        // opt-in and does not affect evaluation semantics.
        self.ev.cache.enable_timing();
    }

    /// Disable and discard per-attempt compatible-action observations.
    pub fn disable_action_observations(&mut self) {
        self.action_observations_enabled = false;
        if !self.telemetry_enabled {
            self.ev.cache.disable_timing();
        }
    }

    /// Disable detailed search instrumentation and discard its observations.
    pub fn disable_telemetry(&mut self) {
        self.telemetry_enabled = false;
        self.ev.cache.reset_timing();
        if self.action_observations_enabled {
            self.ev.cache.enable_timing();
        } else {
            self.ev.cache.disable_timing();
        }
        self.telemetry_start = None;
        *self.telemetry.lock().unwrap() = SearchTelemetry::default();
    }

    #[inline]
    fn telemetry_update(&self, update: impl FnOnce(&mut SearchTelemetry)) {
        if self.telemetry_enabled {
            update(&mut self.telemetry.lock().unwrap());
        }
    }

    #[inline]
    fn legacy_telemetry_update(&self, update: impl FnOnce(&mut SearchTelemetry)) {
        update(&mut self.telemetry.lock().unwrap());
    }

    fn record_pre_evaluation_rejection(&self, reason: &'static str) {
        self.record_pre_evaluation_rejections(reason, 1);
    }

    fn record_pre_evaluation_rejections(&self, reason: &'static str, count: usize) {
        if count == 0 {
            return;
        }
        self.telemetry_update(|telemetry| {
            *telemetry
                .pre_evaluation_rejections
                .entry(reason.to_string())
                .or_default() += count as u64;
        });
    }

    fn record_initializer_phase(&self, name: &'static str, elapsed: Duration) {
        self.telemetry_update(|telemetry| {
            let phase = telemetry
                .initializer_phases
                .entry(name.to_string())
                .or_default();
            phase.calls += 1;
            phase.wall_time += elapsed;
        });
    }

    fn record_initializer_pool(&self, name: impl Into<String>, size: usize) {
        self.telemetry_update(|telemetry| {
            let pool = telemetry
                .initializer_pool_sizes
                .entry(name.into())
                .or_default();
            pool.samples += 1;
            pool.total += size as u64;
            pool.max = pool.max.max(size as u64);
        });
    }

    fn record_initializer_failure(
        &self,
        reason: &'static str,
        evaluations: u64,
        wall_time: Duration,
    ) {
        self.telemetry_update(|telemetry| {
            let failure = telemetry
                .initializer_failures
                .entry(reason.to_string())
                .or_default();
            failure.count += 1;
            failure.evaluations += evaluations;
            failure.wall_time += wall_time;
        });
    }

    fn record_initializer_stop(&self, reason: &'static str, evaluations: u64, wall_time: Duration) {
        self.telemetry_update(|telemetry| {
            let stop = telemetry
                .initializer_stops
                .entry(reason.to_string())
                .or_default();
            stop.count += 1;
            stop.evaluations += evaluations;
            stop.wall_time += wall_time;
        });
    }

    fn record_stage_time(&self, stage: &'static str, elapsed: Duration) {
        self.telemetry_update(|telemetry| match stage {
            "mutation" => telemetry.mutation_wall_time += elapsed,
            "legality_repair" => telemetry.legality_repair_wall_time += elapsed,
            "archive" => telemetry.archive_wall_time += elapsed,
            _ => {}
        });
    }

    #[inline]
    fn observe_proposal_hash(&self, build: &Build) -> u64 {
        if !self.telemetry_enabled {
            return self.ev.build_hash(build);
        }
        observe_shared_proposal_hash(&self.telemetry, &self.ev, build)
    }

    /// Record one successful `ImprovementFront` insertion. The caller owns
    /// the front; this hook deliberately does not observe ordinary archive
    /// insertions.
    pub fn record_front_improvement(&self, hash: Option<u64>) {
        if !self.telemetry_enabled {
            return;
        }
        self.telemetry_update(|telemetry| {
            telemetry
                .front_improvements
                .push(FrontImprovementTelemetry {
                    evaluation: self.evals_used(),
                    elapsed: self
                        .timing_start
                        .or(self.telemetry_start)
                        .map_or(Duration::ZERO, |start| start.elapsed()),
                    hash,
                });
        });
    }

    fn record_initializer_first_feasible(&self, hash: Option<u64>) {
        self.telemetry_update(|telemetry| {
            if telemetry.initializer_first_feasible.is_none() {
                telemetry.initializer_first_feasible = Some(FrontImprovementTelemetry {
                    evaluation: self.evals_used(),
                    elapsed: self
                        .timing_start
                        .or(self.telemetry_start)
                        .map_or(Duration::ZERO, |start| start.elapsed()),
                    hash,
                });
            }
        });
    }

    fn initializer_stop_reason(&self, pools: &Pools, deadline: Instant) -> &'static str {
        if self.out_of_budget() {
            "eval_budget"
        } else if Instant::now() >= deadline {
            "deadline"
        } else if pools.items.iter().all(|pool| pool.is_empty()) {
            "empty_frontier"
        } else {
            "phase_aborted"
        }
    }

    /// Record the narrow improve path selected by the CLI dispatcher.
    pub fn set_dispatch_path(&self, path: &str) {
        self.legacy_telemetry_update(|telemetry| telemetry.dispatch_path = Some(path.to_string()));
    }

    /// Evaluate one complete build for a baseline-relative result.
    ///
    /// The improve workflow uses this method before it starts ALNS. The
    /// method does not add the build to a search result or archive.
    pub fn evaluate_once(&self, build: &Build) -> EvalOutcome {
        self.eval(build)
    }

    /// Evaluate a candidate while preserving its physical source identity.
    /// The existing evaluator reconstructs imported rolls from the build's
    /// seed table; this boundary installs the candidate's exact row seeds
    /// before evaluation and returns the sidecar alongside the result.
    pub fn evaluate_candidate_once(
        &self,
        candidate: &CandidateBuild,
    ) -> Result<CandidateEvaluation, String> {
        let outcome = self.evaluate_candidate_outcome(candidate)?;
        let mut evaluated_candidate = candidate.clone();
        if candidate.is_owned() {
            evaluated_candidate.build.rolls = candidate.roll_seeds();
        }
        let build_hash = self.ev.build_hash(&evaluated_candidate.build);
        let identity = format!("{build_hash:016x}:{}", candidate.provenance_identity());
        let identity_hash = gd_evaluator::hashes::combine(build_hash, candidate.provenance_hash());
        Ok(CandidateEvaluation {
            candidate: evaluated_candidate,
            outcome,
            identity,
            identity_hash,
        })
    }

    /// Rank an exact Tier-0 evaluation for a one-slot repair beam.
    ///
    /// This key keeps the exact configured objective, including waste terms,
    /// ahead of constraint margins. The caller rejects independently illegal
    /// loadouts and policies before the beam. Repairable gear requirements are
    /// handled by the coupled repair after selection.
    pub fn tier0_rank_for_outcome(&self, out: &EvalOutcome) -> RankKey {
        let report = self.constraint_report(out);
        (
            0,
            self.objective_with_waste(out, &report),
            report.minimum_normalized_margin,
            out.result.dps_total(),
        )
    }

    /// Return the build form that the evaluator and archive must use.
    /// Imported seeds are kept only for unchanged base, prefix, and suffix
    /// records from the injected baseline.
    pub fn normalize_build_for_evaluation(&self, build: &Build) -> Build {
        self.normalize_imported_rolls(build)
    }

    /// Build the current archive point for one evaluated build.
    ///
    /// The point uses the same configured dimensions and epsilon semantics as
    /// the ordinary search archive.
    pub fn archive_point_for_build(
        &self,
        build: &Build,
        outcome: &EvalOutcome,
    ) -> Result<crate::archive::ArchivePoint, String> {
        self.archive_point_for(build, outcome)
    }

    /// Build one compact, baseline-relative report from two scored states.
    /// The rotation arguments are explicit. Both comparison paths pass the
    /// same static value for both sides.
    #[allow(clippy::too_many_arguments)]
    pub fn actionable_delta(
        &self,
        current: &Build,
        current_outcome: &EvalOutcome,
        current_point: crate::archive::ArchivePoint,
        candidate: &Build,
        candidate_outcome: &EvalOutcome,
        candidate_point: crate::archive::ArchivePoint,
        current_rotation: Option<&gd_rotation::RotationConfig>,
        candidate_rotation: Option<&gd_rotation::RotationConfig>,
    ) -> crate::delta::ActionableDelta {
        self.actionable_delta_with_practical(
            current,
            current_outcome,
            current_point,
            candidate,
            candidate_outcome,
            candidate_point,
            current_rotation,
            candidate_rotation,
            None,
        )
    }

    /// Build a report with post-search practical DPS while retaining the
    /// actual search outcomes and rotations for structural and confidence
    /// reporting.
    #[allow(clippy::too_many_arguments)]
    pub fn actionable_delta_with_practical(
        &self,
        current: &Build,
        current_outcome: &EvalOutcome,
        current_point: crate::archive::ArchivePoint,
        candidate: &Build,
        candidate_outcome: &EvalOutcome,
        candidate_point: crate::archive::ArchivePoint,
        current_rotation: Option<&gd_rotation::RotationConfig>,
        candidate_rotation: Option<&gd_rotation::RotationConfig>,
        practical: Option<crate::delta::PracticalDpsPair>,
    ) -> crate::delta::ActionableDelta {
        crate::delta::ActionableDelta::from_evaluated_with_practical(
            &self.ev,
            current,
            &current_outcome.result,
            current_point,
            candidate,
            &candidate_outcome.result,
            candidate_point,
            current_rotation.or(self.cfg.rotation.as_ref()),
            candidate_rotation.or(self.cfg.rotation.as_ref()),
            current
                .main_skill
                .as_deref()
                .or(self.cfg.main_skill.as_deref()),
            candidate
                .main_skill
                .as_deref()
                .or(self.cfg.main_skill.as_deref()),
            practical,
        )
    }

    /// Repair one candidate with the deliberately narrow tier ladder used by
    /// gear advice. Addons are searched only on `affected_slot`; attributes
    /// and skills are the only build-wide allocations permitted. Devotions
    /// are never changed by this API. Tier 4 is intentionally a no-op:
    /// gear cannot alter devotion legality in the current model.
    pub fn repair_one_slot(
        &self,
        baseline: &Build,
        candidate: &Build,
        affected_slot: Slot,
        max_tier: u8,
    ) -> LocalGearRepair {
        self.repair_gear_slots(baseline, candidate, &[affected_slot], max_tier)
    }

    /// Repair a complete one- or two-slot replacement through the narrow,
    /// deterministic ladder. Addons are optimized once for every affected
    /// slot, attributes once for the whole state, and skills once when the
    /// combined effective gear-skill signature changes. The stage state is
    /// carried forward even when it is temporarily illegal or not yet a
    /// strict improvement. Devotions and unrelated gear slots are never
    /// rewritten.
    pub fn repair_gear_slots(
        &self,
        baseline: &Build,
        candidate: &Build,
        affected_slots: &[Slot],
        max_tier: u8,
    ) -> LocalGearRepair {
        self.repair_gear_slots_inner(
            baseline,
            candidate,
            affected_slots,
            max_tier,
            None,
            None,
            None,
        )
    }

    /// Budgeted form used by pair advice. No evaluator call made by the
    /// repair ladder can consume more than `eval_budget` slots.
    pub fn repair_gear_slots_bounded(
        &self,
        baseline: &Build,
        candidate: &Build,
        affected_slots: &[Slot],
        max_tier: u8,
        eval_budget: u64,
    ) -> LocalGearRepair {
        self.repair_gear_slots_inner(
            baseline,
            candidate,
            affected_slots,
            max_tier,
            Some(eval_budget),
            None,
            None,
        )
    }

    /// Compose a solver-backed base-gear assignment with explicitly
    /// authorized addon, attribute, and skill repair stages. This method
    /// does not alter the default search or the strict kernel repair path.
    pub fn repair_gear_slots_composed(
        &self,
        request: &ComposedGearRepairRequest<'_>,
    ) -> ComposedGearRepairOutcome {
        let character = self.char_config(request.baseline);
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        let repair_evaluator_start = self.work_snapshot().full_evaluator_requests;
        let kernel_request = crate::constraint_kernel::CompositionRepairRequest {
            repair: crate::constraint_kernel::RestrictedRepairRequest {
                baseline: request.baseline,
                free_slots: request.free_slots.clone(),
                candidates: request.candidates.clone(),
                policy: self.effective_policy(),
                constraints: &self.cfg.constraints,
                evaluator: &self.ev,
                character: &character,
                validator: &validator,
                limits: request.limits,
                min_base_changes: request.min_base_changes,
                max_base_changes: request.max_base_changes,
            },
            stages: request.stages,
        };
        let mut kernel =
            crate::constraint_kernel::ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let pending = match kernel.repair_composed(&kernel_request) {
            crate::constraint_kernel::CompositionKernelOutcome::Candidate(candidate) => *candidate,
            crate::constraint_kernel::CompositionKernelOutcome::StageNotPermitted {
                stage,
                message,
            } => {
                return ComposedGearRepairOutcome::Failed(
                    ComposedGearRepairFailure::StageNotPermitted {
                        stage,
                        message,
                        specialized_wall_time: Duration::ZERO,
                        kernel_telemetry: None,
                    },
                );
            }
            crate::constraint_kernel::CompositionKernelOutcome::Infeasible {
                diagnostics,
                telemetry,
            } => {
                return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
                    code: diagnostics.code,
                    message: diagnostics.message,
                    kernel_telemetry: Some(telemetry),
                });
            }
            crate::constraint_kernel::CompositionKernelOutcome::Limit {
                diagnostics,
                telemetry,
            } => {
                return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
                    code: diagnostics.code,
                    message: diagnostics.message,
                    kernel_telemetry: Some(telemetry),
                });
            }
            crate::constraint_kernel::CompositionKernelOutcome::BackendFailure {
                diagnostics,
                telemetry,
            } => {
                return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
                    code: diagnostics.code,
                    message: diagnostics.message,
                    kernel_telemetry: Some(telemetry),
                });
            }
            crate::constraint_kernel::CompositionKernelOutcome::InvalidRequest { error } => {
                return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
                    code: error_code(&error).to_string(),
                    message: error.to_string(),
                    kernel_telemetry: None,
                });
            }
            crate::constraint_kernel::CompositionKernelOutcome::KernelRejection {
                error,
                telemetry,
                ..
            } => {
                return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
                    code: error_code(&error).to_string(),
                    message: error.to_string(),
                    kernel_telemetry: Some(telemetry),
                });
            }
        };

        let mut stages_run = Vec::new();
        let specialized_start = Instant::now();
        let context = RepairContext {
            deadline: request.deadline,
            evaluator_limit: request.evaluator_limit,
            allocator_probe_limit: request.allocator_probe_limit,
            evaluator_start: repair_evaluator_start,
            allocator_probe_start: self.work_snapshot().allocator_probes,
        };
        let skill_changed = skill_signature(&self.ev, request.baseline)
            != skill_signature(&self.ev, &pending.build);
        if !pending.attribute_deficits.is_empty() && !request.stages.attributes {
            return ComposedGearRepairOutcome::Failed(
                ComposedGearRepairFailure::StageNotPermitted {
                    stage: crate::constraint_kernel::CompositionStage::Attributes,
                    message: "the repair requires attribute changes, but the attribute stage is not authorized".into(),
                    specialized_wall_time: specialized_start.elapsed(),
                    // The kernel telemetry remains visible even when the
                    // downstream stage is deliberately not permitted.
                    // The status is still fail-closed.
                    // (The backend time is reported by the ALNS caller.)
                    kernel_telemetry: Some(pending.telemetry.clone()),
                },
            );
        }
        if skill_changed && !request.stages.skills {
            return ComposedGearRepairOutcome::Failed(
                ComposedGearRepairFailure::StageNotPermitted {
                    stage: crate::constraint_kernel::CompositionStage::Skills,
                    message: "the repair changes effective skill bonuses, but the skill stage is not authorized".into(),
                    specialized_wall_time: specialized_start.elapsed(),
                    kernel_telemetry: Some(pending.telemetry.clone()),
                },
            );
        }
        let affected: Vec<Slot> = request.free_slots.iter().copied().collect();
        let remaining_eval_limit = request.evaluator_limit.map(|limit| {
            limit.saturating_sub(
                self.work_snapshot()
                    .full_evaluator_requests
                    .saturating_sub(context.evaluator_start),
            )
        });
        let staged = self.repair_gear_slots_inner(
            request.baseline,
            &pending.build,
            &affected,
            3,
            remaining_eval_limit,
            Some(request.stages),
            Some(context),
        );
        if let Some(stage) = staged.limit_stage {
            return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Limit {
                stage,
                message: format!("{stage:?} repair limit reached"),
                specialized_wall_time: specialized_start.elapsed(),
                kernel_telemetry: Some(pending.telemetry.clone()),
            });
        }
        if self.repair_context_exhausted(Some(context)) {
            let stage = if request.stages.addons {
                crate::constraint_kernel::CompositionStage::Addons
            } else if request.stages.attributes {
                crate::constraint_kernel::CompositionStage::Attributes
            } else {
                crate::constraint_kernel::CompositionStage::Skills
            };
            return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Limit {
                stage,
                message: format!("{stage:?} repair limit reached"),
                specialized_wall_time: specialized_start.elapsed(),
                kernel_telemetry: Some(pending.telemetry.clone()),
            });
        }
        if request.stages.addons {
            stages_run.push(crate::constraint_kernel::CompositionStage::Addons);
        }
        if request.stages.attributes {
            stages_run.push(crate::constraint_kernel::CompositionStage::Attributes);
        }
        if request.stages.skills && skill_changed {
            stages_run.push(crate::constraint_kernel::CompositionStage::Skills);
        }
        let working = staged.working;
        // Specialized stages produce only a provisional Build. Do not send
        // it to the evaluator until every cheap authoritative gate passes.
        // In particular, allocator output can exceed a change policy even
        // when the kernel assignment itself was policy-valid.
        let complete = gd_model::items::SLOTS
            .iter()
            .all(|slot| *slot == Slot::OffHand || working.gear.items.contains_key(slot));
        let validator_ok = self.validator_is_valid(&validator, &working);
        let policy_ok = self.policy_is_valid(&working);
        let requirements_ok = self.gear_requirements_met(&working);
        let loadout_ok = gd_model::items::loadout_legal(self.ev.items, &working.gear.items);
        if !complete || !validator_ok || !policy_ok || !requirements_ok || !loadout_ok {
            let stage = if !pending.attribute_deficits.is_empty() {
                crate::constraint_kernel::CompositionStage::Attributes
            } else if skill_changed {
                crate::constraint_kernel::CompositionStage::Skills
            } else {
                crate::constraint_kernel::CompositionStage::Addons
            };
            return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::StageFailure {
                stage,
                message: staged.rejection.unwrap_or_else(|| {
                    let mut failures = Vec::new();
                    if !complete {
                        failures.push("incomplete build");
                    }
                    if !validator_ok {
                        failures.push("authoritative validator rejection");
                    }
                    if !policy_ok {
                        failures.push("compiled build policy rejection");
                    }
                    if !requirements_ok {
                        failures.push("item requirements rejection");
                    }
                    if !loadout_ok {
                        failures.push("loadout legality rejection");
                    }
                    if failures.is_empty() {
                        "the authorized repair stage did not produce a legal build".into()
                    } else {
                        failures.join("; ")
                    }
                }),
                specialized_wall_time: specialized_start.elapsed(),
                kernel_telemetry: Some(pending.telemetry.clone()),
            });
        }
        if self.repair_context_exhausted(Some(context)) {
            let stage = if request.stages.addons {
                crate::constraint_kernel::CompositionStage::Addons
            } else if request.stages.attributes {
                crate::constraint_kernel::CompositionStage::Attributes
            } else {
                crate::constraint_kernel::CompositionStage::Skills
            };
            return ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Limit {
                stage,
                message: format!("{stage:?} repair limit reached before final evaluation"),
                specialized_wall_time: specialized_start.elapsed(),
                kernel_telemetry: Some(pending.telemetry.clone()),
            });
        }
        let out = self.eval(&working);
        let report = self.constraint_report(&out);
        let kernel_set_parity = pending.gates.set_parity;
        let mut gates = pending.gates;
        gates.complete = complete;
        gates.validator = validator_ok;
        gates.policy = policy_ok;
        gates.requirements = requirements_ok;
        gates.constraint_report = report.feasible;
        gates.set_parity = kernel_set_parity;
        if !gates.complete {
            gates.violations.push("missing required gear slot".into());
        }
        if !gates.validator {
            gates
                .violations
                .push("authoritative validator rejected build".into());
        }
        if !gates.policy {
            gates
                .violations
                .push("compiled build policy rejected build".into());
        }
        if !gates.requirements {
            gates
                .violations
                .push("authoritative item requirements rejected build".into());
        }
        if !gates.constraint_report {
            gates
                .violations
                .push("authoritative constraint report rejected build".into());
        }
        if !gates.set_parity {
            gates
                .violations
                .push("set-tier projection differs from evaluator fold".into());
        }
        if gates.complete
            && gates.validator
            && gates.policy
            && gates.requirements
            && gates.constraint_report
            && gates.set_parity
        {
            let changed_slots = request
                .free_slots
                .iter()
                .copied()
                .filter(|slot| {
                    request.baseline.gear.items.get(slot) != working.gear.items.get(slot)
                })
                .collect();
            ComposedGearRepairOutcome::Repaired(Box::new(ComposedGearRepair {
                build: working,
                changed_slots,
                stages_run,
                kernel_telemetry: pending.telemetry,
                specialized_wall_time: specialized_start.elapsed(),
                evaluation: out,
            }))
        } else {
            ComposedGearRepairOutcome::Failed(
                ComposedGearRepairFailure::FinalAuthoritativeRejection {
                    gates,
                    specialized_wall_time: specialized_start.elapsed(),
                    kernel_telemetry: Some(pending.telemetry.clone()),
                },
            )
        }
    }

    fn repair_context_exhausted(&self, context: Option<RepairContext>) -> bool {
        context.is_some_and(|ctx| {
            ctx.deadline_exhausted()
                || ctx.evaluator_limit.is_some_and(|limit| {
                    self.work_snapshot()
                        .full_evaluator_requests
                        .saturating_sub(ctx.evaluator_start)
                        >= limit
                })
                || ctx.allocator_probe_limit.is_some_and(|limit| {
                    self.work_snapshot()
                        .allocator_probes
                        .saturating_sub(ctx.allocator_probe_start)
                        >= limit
                })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn repair_gear_slots_inner(
        &self,
        baseline: &Build,
        candidate: &Build,
        affected_slots: &[Slot],
        max_tier: u8,
        eval_limit: Option<u64>,
        composition_stages: Option<crate::constraint_kernel::CompositionStages>,
        context: Option<RepairContext>,
    ) -> LocalGearRepair {
        let mut affected_slots = affected_slots.to_vec();
        affected_slots.sort_by_key(|slot| gd_model::items::slot_index(*slot));
        affected_slots.dedup();
        if self.repair_context_exhausted(context) {
            return LocalGearRepair {
                build: candidate.clone(),
                working: candidate.clone(),
                working_tier: 0,
                highest_tier: 0,
                evaluations: 0,
                secondary_changes: Vec::new(),
                working_secondary_changes: local_secondary_changes(baseline, candidate),
                rejection: Some("repair context exhausted before baseline evaluation".into()),
                limit_stage: Some(crate::constraint_kernel::CompositionStage::Addons),
            };
        }
        let mut evaluations = 0u64;
        let baseline_out = self.eval(baseline);
        if context.is_some() {
            evaluations = 1;
        }
        let baseline_rank = self.rank(&baseline_out);
        // `working` is the stage chain. It advances even when a stage is
        // illegal or does not yet beat baseline; `best_legal` is kept
        // separately for final selection.
        let mut working = candidate.clone();
        let mut working_tier = 0u8;
        let mut best_legal: Option<(Build, RankKey, u8)> = None;
        let mut rejection = None;
        let mut limit_stage = None;

        let candidate_legal = |build: &Build| {
            self.policy_is_valid(build)
                && self.gear_requirements_met(build)
                && gd_model::items::loadout_legal(self.ev.items, &build.gear.items)
        };
        if candidate_legal(&working)
            && !self.repair_context_exhausted(context)
            && eval_limit.is_none_or(|limit| evaluations < limit)
        {
            let out = self.eval(&working);
            evaluations += 1;
            let rank = self.rank(&out);
            if rank > baseline_rank {
                best_legal = Some((working.clone(), rank, 0));
            }
        } else {
            rejection = Some("tier 0 candidate is not legal".to_string());
        }

        let allow_addons = composition_stages.is_none_or(|stages| stages.addons);
        let allow_attributes = composition_stages.is_none_or(|stages| stages.attributes);
        let allow_skills = composition_stages.is_none_or(|stages| stages.skills);
        if max_tier >= 1 && allow_addons {
            let pools = self.build_pools(self.ev.items);
            let mut repaired = working.clone();
            for slot in &affected_slots {
                let atomic = std::sync::atomic::AtomicU64::new(0);
                let slot_index = gd_model::items::slot_index(*slot);
                let (augment, component) = self.pick_addon_best_with_deadline(
                    *slot,
                    &pools.augments[slot_index],
                    &pools.components[slot_index],
                    &repaired,
                    &atomic,
                    context.and_then(|ctx| ctx.deadline),
                    context
                        .and_then(|ctx| ctx.evaluator_limit)
                        .or(eval_limit)
                        .map(|limit| limit.saturating_sub(evaluations)),
                );
                evaluations += atomic.load(std::sync::atomic::Ordering::Relaxed);
                if !self
                    .effective_policy()
                    .is_some_and(|p| p.augments.frozen.contains_key(slot))
                {
                    match augment {
                        Some(path) => {
                            repaired.gear.augment.insert(*slot, path);
                        }
                        None => {
                            repaired.gear.augment.remove(slot);
                        }
                    }
                }
                if !self
                    .effective_policy()
                    .is_some_and(|p| p.components.frozen.contains_key(slot))
                {
                    match component {
                        Some(path) => {
                            repaired.gear.component.insert(*slot, path);
                        }
                        None => {
                            repaired.gear.component.remove(slot);
                        }
                    }
                }
                if self.repair_context_exhausted(context) {
                    limit_stage = Some(crate::constraint_kernel::CompositionStage::Addons);
                    break;
                }
            }
            if repaired != working {
                working_tier = working_tier.max(1);
            }
            working = repaired;
            if candidate_legal(&working)
                && !self.repair_context_exhausted(context)
                && eval_limit.is_none_or(|limit| evaluations < limit)
            {
                let out = self.eval(&working);
                evaluations += 1;
                let rank = self.rank(&out);
                if rank > baseline_rank
                    && best_legal
                        .as_ref()
                        .is_none_or(|(_, best_rank, _)| rank > *best_rank)
                {
                    best_legal = Some((working.clone(), rank, 1));
                }
            }
        }

        if limit_stage.is_none() && self.repair_context_exhausted(context) {
            limit_stage = Some(crate::constraint_kernel::CompositionStage::Addons);
        }

        if limit_stage.is_none() && max_tier >= 2 && allow_attributes {
            let mut allocator = crate::allocator::AttributeAllocator::new(
                &self.ev,
                &self.cfg.constraints,
                self.cfg.objective.clone(),
                self.cfg.baseline,
                self.target(),
                self.cfg.main_skill.as_deref(),
                self.cfg.level,
            );
            allocator.budget = self.cfg.attribute_budget;
            allocator.eval_limit = eval_limit.map(|limit| limit.saturating_sub(evaluations));
            allocator.deadline = context.and_then(|ctx| ctx.deadline);
            let mut allocator_evals = 0;
            let before = working.clone();
            let repaired = allocator.allocate(&working, &mut allocator_evals);
            evaluations += allocator_evals;
            working = repaired;
            if working != before {
                working_tier = working_tier.max(2);
            }
            if candidate_legal(&working)
                && !self.repair_context_exhausted(context)
                && eval_limit.is_none_or(|limit| evaluations < limit)
            {
                let out = self.eval(&working);
                evaluations += 1;
                let rank = self.rank(&out);
                if rank > baseline_rank
                    && best_legal
                        .as_ref()
                        .is_none_or(|(_, best_rank, _)| rank > *best_rank)
                {
                    best_legal = Some((working.clone(), rank, 2));
                }
            }
            if self.repair_context_exhausted(context) {
                limit_stage = Some(crate::constraint_kernel::CompositionStage::Attributes);
            }
        }

        if limit_stage.is_none()
            && max_tier >= 3
            && allow_skills
            && skill_signature(&self.ev, baseline) != skill_signature(&self.ev, &working)
        {
            let mut allocator = crate::allocator::SkillAllocator::new(
                &self.ev,
                &self.cfg.constraints,
                self.cfg.objective.clone(),
                self.cfg.baseline,
                self.target(),
                self.cfg.main_skill.as_deref(),
                self.cfg.level,
                self.skill_budget(),
                gd_evaluator::hashes::hash_str(
                    self.ev.build_hash(&working),
                    &serde_json::to_string(&working.rolls).unwrap_or_default(),
                ) ^ affected_slots.iter().fold(0u64, |seed, slot| {
                    seed ^ u64::from(gd_model::items::slot_index(*slot) as u8)
                }),
                self.cfg.classes,
            );
            allocator.eval_limit = eval_limit.map(|limit| limit.saturating_sub(evaluations));
            allocator.beam_width = 3;
            allocator.max_rounds = 4;
            allocator.improvements_per_round = 2;
            let mut allocator_evals = 0;
            let before = working.clone();
            let mut repaired = if let Some(deadline) = context.and_then(|ctx| ctx.deadline) {
                allocator.allocate(&working, &mut allocator_evals, deadline)
            } else {
                allocator.allocate_unbounded(&working, &mut allocator_evals)
            };
            // The one-slot repair is deliberately not allowed to rewrite
            // devotion layout or any other gear slot. Reapply only the
            // skill/mastery pins after the allocator's finite search.
            self.seed_skill_policy(&mut repaired);
            evaluations += allocator_evals;
            working = repaired;
            if working != before {
                working_tier = working_tier.max(3);
            }
            if candidate_legal(&working)
                && !self.repair_context_exhausted(context)
                && eval_limit.is_none_or(|limit| evaluations < limit)
            {
                let out = self.eval(&working);
                evaluations += 1;
                let rank = self.rank(&out);
                if rank > baseline_rank
                    && best_legal
                        .as_ref()
                        .is_none_or(|(_, best_rank, _)| rank > *best_rank)
                {
                    best_legal = Some((working.clone(), rank, 3));
                }
            }
            if self.repair_context_exhausted(context) {
                limit_stage = Some(crate::constraint_kernel::CompositionStage::Skills);
            }
        }

        let Some((best, _, highest_tier)) = best_legal else {
            let working_secondary_changes = local_secondary_changes(baseline, &working);
            return LocalGearRepair {
                build: candidate.clone(),
                working,
                working_tier,
                highest_tier: 0,
                evaluations,
                secondary_changes: Vec::new(),
                working_secondary_changes,
                rejection: rejection
                    .or_else(|| Some("candidate does not strictly improve baseline".into())),
                limit_stage,
            };
        };
        let working_secondary_changes = local_secondary_changes(baseline, &working);
        LocalGearRepair {
            secondary_changes: local_secondary_changes(baseline, &best),
            build: best,
            working,
            working_tier,
            highest_tier,
            evaluations,
            working_secondary_changes,
            rejection: None,
            limit_stage,
        }
    }

    /// Return the one policy used by all search paths. The old CLI lock flag
    /// is copied into this policy at the boundary, so legacy callers and
    /// BuildPolicy callers cannot create two different lock semantics.
    fn effective_policy(&self) -> Option<&gd_model::build_policy::CompiledBuildPolicy> {
        self.compiled_policy.as_ref()
    }

    fn policy_baseline_seed(&self) -> Option<Build> {
        self.effective_policy()
            .and_then(|policy| policy.baseline.clone())
    }

    /// Keep imported seeds only for slots whose rolled records did not
    /// change from the pristine improve baseline.
    fn normalize_imported_rolls(&self, build: &Build) -> Build {
        if !self.cfg.preserve_initial_build
            || self.cfg.roll_mode != gd_model::rolls::RollMode::Imported
        {
            return build.clone();
        }
        let Some(baseline) = self.cfg.initial_build.as_ref() else {
            return build.clone();
        };
        if baseline.rolls.is_empty() {
            return build.clone();
        }
        let mut normalized = build.clone();
        normalized.rolls.retain(|slot, _| {
            let Some(parsed) = gd_model::items::SLOTS
                .iter()
                .find(|candidate| candidate.name().eq_ignore_ascii_case(slot))
                .copied()
            else {
                return false;
            };
            baseline
                .rolls
                .keys()
                .any(|name| name.eq_ignore_ascii_case(slot))
                && baseline.gear.items.get(&parsed) == build.gear.items.get(&parsed)
                && baseline.gear.prefix.get(&parsed) == build.gear.prefix.get(&parsed)
                && baseline.gear.suffix.get(&parsed) == build.gear.suffix.get(&parsed)
        });
        normalized
    }

    fn legacy_locks(&self) -> &[LockSpec] {
        self.effective_policy()
            .map_or(&[], |policy| policy.gear.legacy_locks.as_slice())
    }

    /// The search engine owns normal/shared archive insertion. This final
    /// check keeps the raw archive storage API from becoming a policy bypass.
    fn submit_shared_candidate(
        &self,
        shared: &std::sync::Arc<std::sync::Mutex<crate::diverse::SharedArchive>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: crate::archive::ArchivePoint,
        confidence_ok: bool,
    ) -> Result<crate::diverse::InsertResult, String> {
        let (identity_hash, candidate) = self.candidate_for_admission(hash, &build)?;
        if self
            .cfg
            .diverse
            .as_ref()
            .is_some_and(|sink| sink.confidence_gate)
            && !confidence_ok
        {
            return Ok(crate::diverse::InsertResult::Rejected);
        }
        if !self.telemetry_enabled {
            if !self.policy_is_valid(&build) {
                return Err("candidate rejected by compiled build policy".to_string());
            }
            let result = crate::diverse::SharedArchive::submit_candidate(
                shared,
                chain,
                identity_hash,
                candidate,
                point,
            );
            if matches!(
                result,
                Ok(crate::diverse::InsertResult::Accepted)
                    | Ok(crate::diverse::InsertResult::AcceptedEvicted)
            ) {
                self.record_front_improvement(Some(identity_hash));
            }
            return result;
        }
        if !self.policy_is_valid(&build) {
            return Err("candidate rejected by compiled build policy".to_string());
        }
        let (result, admission_wall_time) =
            crate::diverse::SharedArchive::submit_candidate_with_admission_timing(
                shared,
                chain,
                identity_hash,
                candidate,
                point,
            )?;
        self.record_stage_time("archive", admission_wall_time);
        if matches!(
            result,
            crate::diverse::InsertResult::Accepted | crate::diverse::InsertResult::AcceptedEvicted
        ) {
            self.record_front_improvement(Some(identity_hash));
        }
        Ok(result)
    }

    fn submit_shared_candidate_timed(
        &self,
        shared: &std::sync::Arc<std::sync::Mutex<crate::diverse::SharedArchive>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: crate::archive::ArchivePoint,
        confidence_ok: bool,
    ) -> Result<(crate::diverse::InsertResult, Duration), String> {
        if self
            .cfg
            .diverse
            .as_ref()
            .is_some_and(|sink| sink.confidence_gate)
            && !confidence_ok
        {
            return Ok((crate::diverse::InsertResult::Rejected, Duration::ZERO));
        }
        let (identity_hash, candidate) = self.candidate_for_admission(hash, &build)?;
        if !self.policy_is_valid(&build) {
            return Err("candidate rejected by compiled build policy".to_string());
        }
        let (result, admission_wall_time) =
            crate::diverse::SharedArchive::submit_candidate_with_admission_timing(
                shared,
                chain,
                identity_hash,
                candidate,
                point,
            )?;
        if matches!(
            result,
            crate::diverse::InsertResult::Accepted | crate::diverse::InsertResult::AcceptedEvicted
        ) {
            self.record_front_improvement(Some(identity_hash));
        }
        Ok((result, admission_wall_time))
    }

    fn candidate_for_admission(
        &self,
        hash: u64,
        build: &Build,
    ) -> Result<(u64, CandidateBuild), String> {
        let candidate = match self.candidate_for_build(build)? {
            Some(candidate) => candidate,
            None => CandidateBuild::new(build.clone()),
        };
        let identity_hash = if candidate.is_owned() {
            gd_evaluator::hashes::combine(hash, candidate.provenance_hash())
        } else {
            hash
        };
        Ok((identity_hash, candidate))
    }

    fn confidence_supported_for_product(&self, build: &Build, result: &BuildResult) -> bool {
        let components = gd_evaluator::confidence::build_confidence_components(
            &self.ev,
            build,
            build
                .main_skill
                .as_deref()
                .or(self.cfg.main_skill.as_deref()),
            result,
        );
        !gd_evaluator::confidence::ConfidenceReport::new(components)
            .absolute()
            .is_blocking()
    }

    /// Check a candidate without adding its result to the ordinary game
    /// constraint report. This is the central fail-closed policy boundary.
    pub fn policy_report(&self, build: &Build) -> Option<gd_model::build_policy::PolicyReport> {
        let policy = self.effective_policy()?;
        self.ev.cache.record_validation_check();
        if policy.change_budgets.max_added_buttons.is_some() {
            if let Some((baseline_buttons, candidate_buttons)) = self.policy_button_counts(build) {
                Some(policy.validate_with_button_counts(
                    build,
                    self.ev.items,
                    self.ev.trees,
                    self.ev.constellations,
                    baseline_buttons,
                    candidate_buttons,
                ))
            } else {
                Some(policy.validate(build, self.ev.items, self.ev.trees, self.ev.constellations))
            }
        } else {
            Some(policy.validate(build, self.ev.items, self.ev.trees, self.ev.constellations))
        }
    }

    /// Check the structural and compiled-policy legality used by local gear
    /// repair. Pair advice uses this after carrying both slot chains forward.
    pub fn gear_build_is_legal(&self, build: &Build) -> bool {
        self.policy_is_valid(build)
            && self.gear_requirements_met(build)
            && gd_model::items::loadout_legal(self.ev.items, &build.gear.items)
    }

    /// Whether replacing this slot is independently forbidden by the active
    /// base-item policy. Other policy constraints can depend on both slots
    /// and must be checked only after a pair has been assembled.
    pub fn gear_slot_is_fixed(&self, build: &Build, slot: Slot) -> bool {
        self.slot_gear_fixed(build, slot)
    }

    /// Describe every secondary field changed by a repaired build.
    pub fn gear_secondary_changes(&self, baseline: &Build, candidate: &Build) -> Vec<String> {
        local_secondary_changes(baseline, candidate)
    }

    fn policy_is_valid(&self, build: &Build) -> bool {
        if self.effective_policy().is_none() {
            return true;
        }
        let hash = self.ev.build_hash(build);
        self.policy_is_valid_hash(build, hash)
    }

    fn policy_is_valid_partial(&self, build: &Build) -> bool {
        let Some(policy) = self.effective_policy() else {
            return true;
        };
        self.ev.cache.record_validation_check();
        policy.is_valid_partial(build, self.ev.items, self.ev.trees, self.ev.constellations)
    }

    /// Restore a candidate when a policy-aware repair would leave it outside
    /// the compiled policy. The no-policy path does no clone or validation.
    fn rollback_if_policy_invalid(&self, build: &mut Build, original: Build) {
        if self.effective_policy().is_some() && !self.policy_is_valid(build) {
            *build = original;
        }
    }

    fn policy_is_valid_hash(&self, build: &Build, hash: u64) -> bool {
        let Some(policy) = self.effective_policy() else {
            return true;
        };
        self.ev.cache.record_validation_check();
        if let Some(valid) = self.cached_policy_result(hash) {
            return valid;
        }
        let valid = if policy.change_budgets.max_added_buttons.is_some() {
            self.policy_button_counts(build)
                .is_some_and(|(baseline, candidate)| {
                    policy.is_valid_with_button_counts(
                        build,
                        self.ev.items,
                        self.ev.trees,
                        self.ev.constellations,
                        baseline,
                        candidate,
                    )
                })
        } else {
            policy.is_valid(build, self.ev.items, self.ev.trees, self.ev.constellations)
        };
        self.policy_cache.lock().unwrap().insert(hash, valid);
        valid
    }

    /// Read the search-side policy memo and account for a successful lookup.
    /// Rank and fitness intentionally treat a missing entry as valid because
    /// their caller has not requested a fresh policy validation; only hits are
    /// represented by this helper.
    fn cached_policy_result(&self, hash: u64) -> Option<bool> {
        let result = self.policy_cache.lock().unwrap().get(&hash).copied();
        if result.is_some() {
            self.ev.cache.record_policy_cache_hit();
        }
        result
    }

    /// Count native and evaluator-resolved granted buttons against the
    /// immutable structural baseline captured by `CompiledBuildPolicy`.
    fn policy_button_counts(&self, build: &Build) -> Option<(u32, u32)> {
        let policy = self.effective_policy()?;
        let baseline = policy.baseline.as_ref()?;
        let native = |b: &Build| gd_model::skills::count_button_metrics(b, self.ev.trees, None);
        let baseline_buttons = native(baseline)
            .merged_with(&self.ev.grant_button_metrics(baseline))
            .total_buttons();
        let candidate_buttons = native(build)
            .merged_with(&self.ev.grant_button_metrics(build))
            .total_buttons();
        Some((baseline_buttons, candidate_buttons))
    }

    fn resolved_button_count(&self, build: &Build) -> u32 {
        gd_model::skills::count_button_metrics(build, self.ev.trees, None)
            .merged_with(&self.ev.grant_button_metrics(build))
            .total_buttons()
    }

    /// Count each diagnostic structural validation entry at one boundary.
    /// These checks are separate from evaluator requests and do not alter the
    /// validator's result.
    fn validator_is_valid(&self, validator: &BuildValidator<'_>, build: &Build) -> bool {
        self.ev.cache.record_validation_check();
        validator.is_valid(build)
    }

    fn validator_validate(
        &self,
        validator: &BuildValidator<'_>,
        build: &Build,
    ) -> Vec<gd_model::validation::BuildViolation> {
        self.ev.cache.record_validation_check();
        validator.validate(build)
    }

    /// Insert only a candidate that passed both structural and policy
    /// validation. This keeps raw archive insertion out of search result
    /// paths.
    fn insert_valid_archive_candidate(
        &self,
        validator: &BuildValidator<'_>,
        archive: &mut crate::archive::Archive,
        hash: u64,
        build: Build,
        point: crate::archive::ArchivePoint,
    ) -> bool {
        self.insert_valid_archive_candidate_timed(
            validator,
            archive,
            hash,
            build,
            point,
            self.telemetry_enabled,
        )
        .0
    }

    /// Reattach owned rows to a complete build when the search source can
    /// prove every represented gear layer came from one exact physical copy.
    /// A changed slot simply has no sidecar row; this preserves provenance for
    /// untouched slots while allowing ordinary hypothetical candidates.
    fn candidate_for_build(&self, build: &Build) -> Result<Option<CandidateBuild>, String> {
        if let Some(candidate) = self.cfg.initial_candidate.as_ref()
            && let Ok(carried) = candidate.with_mutated_build(build.clone())
            && build
                .gear
                .items
                .keys()
                .all(|slot| carried.owned_items.contains_key(slot))
        {
            return Ok(Some(carried));
        }
        if let Some(candidate) = self.candidate_state.as_ref()
            && let Ok(carried) = candidate.with_mutated_build(build.clone())
            && build
                .gear
                .items
                .keys()
                .all(|slot| carried.owned_items.contains_key(slot))
        {
            return Ok(Some(carried));
        }
        let SearchSource::Owned {
            items,
            source_fingerprints,
        } = &self.cfg.search_source
        else {
            return Ok(None);
        };
        let mut owned = BTreeMap::new();
        let mut used_instance_ids = std::collections::BTreeSet::new();
        for slot in SLOTS {
            let base = build.gear.items.get(slot).map(String::as_str).unwrap_or("");
            if base.is_empty() {
                continue;
            }
            let prefix = build
                .gear
                .prefix
                .get(slot)
                .map(String::as_str)
                .unwrap_or("");
            let suffix = build
                .gear
                .suffix
                .get(slot)
                .map(String::as_str)
                .unwrap_or("");
            let component = build
                .gear
                .component
                .get(slot)
                .map(String::as_str)
                .unwrap_or("");
            let augment = build
                .gear
                .augment
                .get(slot)
                .map(String::as_str)
                .unwrap_or("");
            let ascended = build
                .gear
                .ascended
                .get(slot)
                .map(String::as_str)
                .unwrap_or("");
            let relic_bonus = if *slot == Slot::Relic {
                build.gear.relic_bonus.as_deref().unwrap_or("")
            } else {
                ""
            };
            let expected_roll = build.rolls.get(slot.name());
            let Some(row) = items.iter().find(|row| {
                row.base_record == base
                    && row.prefix_record == prefix
                    && row.suffix_record == suffix
                    && row.component_record == component
                    && row.augment_record == augment
                    && row.ascended_affix_record == ascended
                    && row.relic_completion_bonus_record == relic_bonus
                    && expected_roll.is_none_or(|roll| {
                        row.item_seed == roll.item_seed
                            && row.component_seed == roll.component_seed
                            && row.augment_seed == roll.augment_seed
                            && row.seed_rerolls == roll.seed_rerolls
                            && row.affix_rerolls == roll.affix_rerolls
                    })
                    && !used_instance_ids.contains(&row.instance_id)
            }) else {
                return Err(format!(
                    "owned source has no distinct physical row for {}",
                    slot.name()
                ));
            };
            used_instance_ids.insert(row.instance_id.clone());
            owned.insert(*slot, row.clone());
        }
        CandidateBuild::from_owned_complete(build.clone(), owned, source_fingerprints.clone())
            .map(Some)
    }

    fn insert_valid_archive_candidate_timed(
        &self,
        validator: &BuildValidator<'_>,
        archive: &mut crate::archive::Archive,
        hash: u64,
        build: Build,
        point: crate::archive::ArchivePoint,
        measure_admission: bool,
    ) -> (bool, Duration) {
        if !self.validator_is_valid(validator, &build) || !self.policy_is_valid(&build) {
            return (false, Duration::ZERO);
        }
        let archive_start = measure_admission.then(Instant::now);
        let candidate = match self.candidate_for_build(&build) {
            Ok(Some(candidate)) => candidate,
            Ok(None) => CandidateBuild::new(build),
            Err(_) => return (false, Duration::ZERO),
        };
        let identity_hash = if candidate.is_owned() {
            gd_evaluator::hashes::combine(hash, candidate.provenance_hash())
        } else {
            hash
        };
        let inserted = archive
            .insert_candidate(identity_hash, candidate, point)
            .is_ok();
        let admission_wall_time = archive_start.map_or(Duration::ZERO, |start| start.elapsed());
        if measure_admission {
            self.record_stage_time("archive", admission_wall_time);
        }
        if inserted {
            self.record_front_improvement(Some(identity_hash));
        }
        (inserted, admission_wall_time)
    }

    /// Apply fixed and required choices before a search operator runs. Free
    /// domains remain untouched. A later candidate still passes the central
    /// validator, so this helper is only an operator guard, not a trust
    /// boundary.
    fn seed_policy(&self, build: &mut Build) {
        self.seed_skill_policy(build);
        let Some(policy) = self.effective_policy() else {
            return;
        };
        if let gd_model::build_policy::MasteryPolicy::Fixed(classes) = policy.masteries {
            build.classes = classes;
        }
        if policy.devotions.frozen_layout.is_none()
            && (!policy.devotions.required.is_empty() || !policy.devotions.forbidden.is_empty())
        {
            if !build.devotions.stars.is_empty() && !build.devotions.constellations.is_empty() {
                build.devotions.stars.clear();
            }
            if build.devotions.stars.is_empty() {
                build
                    .devotions
                    .constellations
                    .retain(|path| !policy.devotions.forbidden.contains(path));
                for required in &policy.devotions.required {
                    if !build
                        .devotions
                        .constellations
                        .iter()
                        .any(|path| path == required)
                    {
                        build.devotions.constellations.push(required.clone());
                    }
                }
                build.devotions.constellations.sort();
                build.devotions.constellations.dedup();
            }
        }
        if let Some(layout) = &policy.devotions.frozen_layout {
            build.devotions.constellations.clear();
            build.devotions.stars = layout.clone();
            build.devotions.points_spent = layout.len() as u32;
        }
        for (slot, state) in &policy.gear.base {
            match state {
                gd_model::build_policy::CompiledSlotBase::Free => {}
                gd_model::build_policy::CompiledSlotBase::Frozen(path) => match path {
                    Some(path) => {
                        build.gear.items.insert(*slot, path.clone());
                    }
                    None => {
                        build.gear.items.remove(slot);
                    }
                },
                gd_model::build_policy::CompiledSlotBase::Required(path) => {
                    build.gear.items.insert(*slot, path.clone());
                }
            }
        }
        for (slot, path) in &policy.components.frozen {
            match path {
                Some(path) => {
                    build.gear.component.insert(*slot, path.clone());
                }
                None => {
                    build.gear.component.remove(slot);
                }
            }
        }
        for (slot, path) in &policy.augments.frozen {
            match path {
                Some(path) => {
                    build.gear.augment.insert(*slot, path.clone());
                }
                None => {
                    build.gear.augment.remove(slot);
                }
            }
        }
        if let Some(path) = &policy.gear.relic_bonus {
            build.gear.relic_bonus = path.clone();
        }
        if let gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(attrs) =
            policy.attributes
        {
            build.attributes = attrs;
        }
        if let gd_model::build_policy::CompiledRotationPolicy::FrozenToBaseline {
            main_skill, ..
        } = &policy.rotation
        {
            build.main_skill = main_skill.clone();
        }
    }

    /// Reapply only mastery and skill pins. One-slot gear repair uses this
    /// narrow helper so policy restoration cannot silently alter devotions or
    /// an unrelated gear slot.
    fn seed_skill_policy(&self, build: &mut Build) {
        let Some(policy) = self.effective_policy() else {
            return;
        };
        for (path, pins) in &policy.skills.pins {
            let mut rank = build.skills.points.get(path).copied().unwrap_or(0);
            if let Some(tree_idx) = self.ev.trees.iter().position(|t| t.mastery.path == *path) {
                let value = pins.iter().find_map(|pin| match pin {
                    gd_model::build_policy::SkillPinKind::Exact(n) => Some(*n),
                    _ => None,
                });
                if let Some(value) = value {
                    if let Some(slot) = build.mastery.get_mut(tree_idx) {
                        *slot = u16::from(value);
                    }
                    continue;
                }
            }
            for pin in pins {
                match pin {
                    gd_model::build_policy::SkillPinKind::Exact(n) => rank = *n,
                    gd_model::build_policy::SkillPinKind::Minimum(n) => rank = rank.max(*n),
                    gd_model::build_policy::SkillPinKind::Maximum(n) => rank = rank.min(*n),
                    gd_model::build_policy::SkillPinKind::Required => rank = rank.max(1),
                    gd_model::build_policy::SkillPinKind::Forbidden => rank = 0,
                }
            }
            if rank == 0 {
                build.skills.points.remove(path);
            } else {
                build.skills.points.insert(path.clone(), rank);
            }
        }
    }

    /// Whether the equipped base item `path` satisfies any lock fragment
    /// (case-insensitive substring of the item's base name).
    pub(crate) fn item_matches_lock(&self, path: &str) -> bool {
        let locks = self.legacy_locks();
        if locks.is_empty() {
            return false;
        }
        let Some(name) = self
            .ev
            .items
            .by_path
            .get(path)
            .and_then(|&id| self.ev.items.items.get(id as usize))
            .map(|i| i.name.as_str())
        else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        locks
            .iter()
            .any(|lock| lower.contains(&lock.fragment.to_ascii_lowercase()))
    }

    /// The fragments of the locks an equipped base item's name satisfies
    /// (case-insensitive substring, one lowercase entry per fragment).
    /// Empty when the item matches nothing.
    fn lock_fragments_for(&self, path: &str) -> Vec<String> {
        let Some(name) = self
            .ev
            .items
            .by_path
            .get(path)
            .and_then(|&id| self.ev.items.items.get(id as usize))
            .map(|i| i.name.as_str())
        else {
            return Vec::new();
        };
        let lower = name.to_ascii_lowercase();
        self.legacy_locks()
            .iter()
            .filter(|lock| lower.contains(&lock.fragment.to_ascii_lowercase()))
            .map(|lock| lock.fragment.to_ascii_lowercase())
            .collect()
    }

    /// Whether `slot` currently holds an item matching a lock fragment. A
    /// locked slot is protected from operators with no lock-checkable
    /// replacement (destroys, set repair, the oracle): the lock is a name
    /// constraint, not a slot pin, so the gear beam re-decides such slots
    /// from a fragment-filtered pool instead of freezing them.
    fn slot_is_locked(&self, build: &Build, slot: Slot) -> bool {
        build
            .gear
            .items
            .get(&slot)
            .is_some_and(|path| self.item_matches_lock(path))
    }

    /// The number of equipped base items whose names contain `fragment`
    /// (case-insensitive).
    fn locked_count(&self, build: &Build, fragment: &str) -> u32 {
        let lower = fragment.to_ascii_lowercase();
        build
            .gear
            .items
            .values()
            .filter(|path| {
                self.ev
                    .items
                    .by_path
                    .get(*path)
                    .and_then(|&id| self.ev.items.items.get(id as usize))
                    .is_some_and(|i| i.name.to_ascii_lowercase().contains(&lower))
            })
            .count() as u32
    }

    /// The fragments of the locks this gear loadout violates (each missing
    /// piece is one violation). Empty when every lock is satisfied.
    pub fn lock_violations_for(
        &self,
        gear: &std::collections::HashMap<Slot, String>,
    ) -> Vec<String> {
        let mut build = Build {
            level: self.cfg.level,
            classes: self.cfg.classes,
            ..Default::default()
        };
        build.gear.items = gear.clone();
        self.legacy_locks()
            .iter()
            .filter(|lock| self.locked_count(&build, &lock.fragment) < lock.count)
            .map(|lock| lock.fragment.clone())
            .collect()
    }

    /// Resolve every lock fragment against the gear pool (fail-closed): a
    /// fragment matching zero base items is an error. Under an item pool
    /// restriction the match set is intersected with the owned base records,
    /// so a lock the stash cannot satisfy fails here. The returned per-lock
    /// match lists back the search header's lock lines.
    pub fn lock_report(&self, items: &ItemDb) -> Result<Vec<LockMatch>, String> {
        validate_locks(self.legacy_locks(), items, self.effective_item_pool())
    }

    /// Init force-equip: for each unsatisfied lock, equip a matching
    /// pool item into a legal slot of the current loadout. The legality is
    /// the same the repair phase applies (`loadout_legal` plus per-item
    /// requirements against the character fold). A lock that cannot be
    /// placed stays unsatisfied; the constraint report then keeps the build
    /// infeasible.
    ///
    /// The pool iterates highest `itemLevel` first (path ascending on
    /// ties) instead of path order, so a locked search starts on the best
    /// tier of each match. Path order is used only to break equal-level ties,
    /// so the highest-level match is selected.
    fn force_equip_locks(&mut self, build: &mut Build, items: &ItemDb) {
        let locks = self.legacy_locks();
        if locks.is_empty() {
            return;
        }
        let debug = gd_evaluator::build::dbg_enabled();
        for lock in locks {
            let lower = lock.fragment.to_ascii_lowercase();
            let mut pool: Vec<u32> = items
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| items.is_player_usable(&i.path))
                .filter(|(_, i)| i.name.to_ascii_lowercase().contains(&lower))
                .map(|(id, _)| id as u32)
                .collect();
            pool.sort_by(|a, b| {
                items.items[*b as usize]
                    .level
                    .cmp(&items.items[*a as usize].level)
                    .then_with(|| {
                        items.items[*a as usize]
                            .path
                            .cmp(&items.items[*b as usize].path)
                    })
            });
            let mut satisfied = self.locked_count(build, &lock.fragment);
            while satisfied < lock.count {
                let Some(&item_id) = pool.first() else {
                    break;
                };
                if self.equip_lock_item(build, items, item_id) {
                    satisfied += 1;
                    if debug {
                        eprintln!(
                            "[search] lock {:?}: force-equipped {} (lvl {}) in {:?} ({} matching pool items)",
                            lock.fragment,
                            items.items[item_id as usize].name,
                            items.items[item_id as usize].level,
                            items.items[item_id as usize].slot,
                            pool.len()
                        );
                    }
                }
                // Remove the item from the pool either way so a failed
                // placement cannot stall the loop on the same item.
                pool.remove(0);
            }
        }
    }

    /// Try to equip one matching pool item into a legal slot: the item's
    /// native slot first (one-hand weapons may use the offhand, rings the
    /// second ring), never clobbering another locked slot, and never
    /// creating an illegal loadout (a two-handed main hand additionally
    /// clears a free offhand). Requirements must be met against the current
    /// character fold.
    fn equip_lock_item(&self, build: &mut Build, items: &ItemDb, item_id: u32) -> bool {
        let item = &items.items[item_id as usize];
        let mut slots: Vec<Slot> = vec![item.slot];
        if item.slot == Slot::MainHand && !item.two_hand {
            slots.push(Slot::OffHand);
        }
        if item.slot == Slot::Ring1 {
            slots.push(Slot::Ring2);
        }
        let base = {
            let cfg = self.char_config(build);
            let mut base = vec![0.0; self.ev.vocab.len()];
            charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
            self.ev.fold_skills(&mut base, &mut [], build);
            self.ev.fold_devotions(&mut base, &mut [], build);
            base
        };
        if !item_requirements_met(item, &base, self.ev.vocab, self.cfg.level) {
            self.record_pre_evaluation_rejection("lock_item_requirements");
            return false;
        }
        for slot in slots {
            if self.slot_is_locked(build, slot) {
                self.record_pre_evaluation_rejection("lock_slot_occupied");
                continue;
            }
            let mut cand = build.gear.items.clone();
            cand.insert(slot, item.path.clone());
            if loadout_legal(items, &cand) {
                if self.effective_policy().is_none() {
                    build.gear.items = cand;
                    return true;
                }
                let mut proposed = build.clone();
                proposed.gear.items = cand.clone();
                if self.policy_is_valid_partial(&proposed) {
                    *build = proposed;
                    return true;
                }
                self.record_pre_evaluation_rejection("lock_policy");
            } else {
                self.record_pre_evaluation_rejection("lock_loadout_illegal");
            }
            if slot == Slot::MainHand
                && item.two_hand
                && let Some(off) = build.gear.items.get(&Slot::OffHand)
                && !self.item_matches_lock(off)
            {
                let mut cand = cand.clone();
                cand.remove(&Slot::OffHand);
                if loadout_legal(items, &cand) {
                    if self.effective_policy().is_none() {
                        build.gear.items = cand;
                        return true;
                    }
                    let mut proposed = build.clone();
                    proposed.gear.items = cand.clone();
                    if self.policy_is_valid_partial(&proposed) {
                        *build = proposed;
                        return true;
                    }
                    self.record_pre_evaluation_rejection("lock_policy");
                } else {
                    self.record_pre_evaluation_rejection("lock_loadout_illegal");
                }
            }
        }
        false
    }

    fn target(&self) -> TargetProfile {
        TargetProfile {
            resists: self.cfg.enemy_resist,
            da: self.cfg.enemy_da,
            armor: self.cfg.enemy_armor,
            absorption: self.cfg.enemy_absorption,
            freeze_eligible: self.cfg.enemy_freeze_eligible,
            pack_size: 1.0,
            pack_radius: self.cfg.enemy_pack_radius,
        }
    }

    /// The configured ensemble (both `Objective::Ensemble` and
    /// `Objective::Clear` carry one).
    fn ensemble_config(&self) -> Option<&gd_evaluator::ensemble::EnsembleConfig> {
        match &self.cfg.objective {
            Objective::Ensemble(cfg) | Objective::Clear(cfg) => Some(cfg),
            Objective::Dps
            | Objective::Balanced { .. }
            | Objective::Survival(_)
            | Objective::Diverse(_) => None,
        }
    }

    /// The ensemble profiles' target list (the single-profile case keeps the
    /// configured target). Under the diverse objective the fast paths
    /// score the configured target plus the default ensemble's profiles when
    /// the chain's scalarization reads the clear dimension (the beam's
    /// candidate ranking then sees the clear signal; the survival signal
    /// reaches the beam only through the whole-build evaluation, exactly
    /// like the survival objective's beam).
    fn ensemble_targets(&self) -> Vec<TargetProfile> {
        match self.ensemble_config() {
            Some(cfg) => cfg.profiles.iter().map(|p| p.target).collect(),
            None => match &self.cfg.objective {
                Objective::Diverse(sc) if sc.uses_clear() => {
                    let mut out = vec![self.target()];
                    let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
                    out.extend(ecfg.profiles.iter().map(|p| p.target));
                    out
                }
                _ => vec![self.target()],
            },
        }
    }

    /// Full evaluation: one stat fold plus one DPS pass per profile. The
    /// primary result (first profile, or the primary when named) backs the
    /// constraint report; the sheet/energy fields are target-independent.
    /// The evaluation cache serves repeats of the identical build.
    /// In rotation mode the DPS pass is the rotation scheduler's:
    /// the action stream replaces the static per-skill rate model. The
    /// stream is deterministic per build, so the cache hash
    /// covers both arms.
    /// Shared scoring entry. In owned mode, attach and project the exact
    /// physical rows before any full evaluation so candidate-local seeds are
    /// part of the build consumed by every downstream cache and rank path.
    fn eval(&self, build: &Build) -> EvalOutcome {
        if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
            match self.candidate_for_build(build) {
                Ok(Some(candidate)) => {
                    return self
                        .evaluate_candidate_outcome(&candidate)
                        .unwrap_or_else(|error| {
                            EvalOutcome::candidate_rejected(format!(
                                "owned source candidate rejected: {error}"
                            ))
                        });
                }
                Ok(None) => {}
                Err(error) => {
                    return EvalOutcome::candidate_rejected(format!(
                        "owned source candidate rejected: {error}"
                    ));
                }
            }
        }
        self.eval_raw(build)
    }

    fn evaluate_candidate_outcome(
        &self,
        candidate: &CandidateBuild,
    ) -> Result<EvalOutcome, String> {
        candidate.validate()?;
        if candidate.is_owned() {
            let expected = match &self.cfg.search_source {
                SearchSource::Owned {
                    source_fingerprints,
                    ..
                } => source_fingerprints,
                SearchSource::Hypothetical => {
                    return Err("owned candidate requires an owned SearchConfig source".to_string());
                }
            };
            candidate.validate_source_fingerprints(expected)?;
        }
        let mut scored = candidate.build.clone();
        if candidate.is_owned() {
            scored.rolls = candidate.roll_seeds();
        }
        Ok(self.eval_raw(&scored))
    }

    fn eval_raw(&self, build: &Build) -> EvalOutcome {
        self.evals_used
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let normalized = self
            .cfg
            .preserve_initial_build
            .then(|| self.normalize_imported_rolls(build));
        // An empty candidate-local roll set is authoritative.  Keep the
        // legacy evaluator fallback available for callers that construct a
        // bare Build, but prevent it from leaking the baseline's imported
        // values into a changed candidate.  The marker is evaluation-only
        // and never reaches reports or saved specs.
        let normalized = normalized.map(|mut candidate| {
            if candidate.rolls.is_empty()
                && self.cfg.roll_mode == gd_model::rolls::RollMode::Imported
                && !self.ev.imported_slot_rolls.is_empty()
            {
                candidate
                    .rolls
                    .insert("__gdmm_nominal_candidate__".to_string(), Default::default());
            }
            candidate
        });
        let build = normalized.as_ref().unwrap_or(build);
        if self.cfg.preserve_initial_build {
            self.legacy_telemetry_update(|telemetry| {
                telemetry.evaluation_requests += 1;
                if self
                    .cfg
                    .initial_build
                    .as_ref()
                    .is_some_and(|baseline| self.normalize_imported_rolls(baseline) == *build)
                {
                    telemetry.baseline_evaluation_requests += 1;
                }
            });
        }
        let build_hash = self.observe_proposal_hash(build);
        self.policy_is_valid_hash(build, build_hash);
        let cfg = self.char_config(build);
        // The build's own main-skill selection wins (random_init plants it);
        // the configured skill is the fallback. This mirrors the fast path's
        // `score_target_inner_prepared` resolution.
        let main_skill = build
            .main_skill
            .as_deref()
            .or(self.cfg.main_skill.as_deref());
        let static_dps = self.cfg.frontier_schema.and_then(|schema| {
            schema
                .axes()
                .iter()
                .any(|axis| axis.metric == crate::archive::FrontierMetric::StaticDps)
                .then(|| {
                    self.ev
                        .evaluate_target(build, main_skill, &self.target(), &cfg)
                        .dps_total()
                })
        });
        if let Objective::Survival(scfg) = &self.cfg.objective {
            let report = gd_survival::evaluate_survival(
                &self.ev,
                build,
                main_skill,
                &cfg,
                scfg,
                self.cfg.rotation.as_ref(),
            );
            let primary = gd_survival::survival_primary_result(
                &self.ev,
                build,
                main_skill,
                &cfg,
                scfg,
                self.cfg.rotation.as_ref(),
            );
            return EvalOutcome {
                status: EvaluationStatus::Valid,
                result: primary,
                static_dps,
                ensemble: None,
                execution_aggregate: None,
                execution_floor_deficit: None,
                survival: Some(report.scores),
                farm: Some(crate::archive::farmability_score(&self.ev, build)),
                hash: Some(build_hash),
                lock_violations: self.lock_violations_for(&build.gear.items),
            };
        }
        // The scalarized chain's whole-build evaluation. The primary
        // result is the configured target's (the archive's dps dimension);
        // the default ensemble and the default scenario ensemble are
        // evaluated exactly when the scalarization reads them, so the
        // outcome's pieces are exactly the archive's clear/survival/burst
        // dimensions (the archive insert reuses them).
        if let Objective::Diverse(sc) = &self.cfg.objective {
            let primary = match &self.cfg.rotation {
                Some(rot) => gd_rotation::evaluate_rotation_targets(
                    &self.ev,
                    build,
                    main_skill,
                    &[self.target()],
                    &cfg,
                    rot,
                )
                .into_iter()
                .next()
                .unwrap(),
                None => self
                    .ev
                    .evaluate_target(build, main_skill, &self.target(), &cfg),
            };
            let ensemble = if sc.uses_clear() {
                Some(self.diverse_ensemble_scores(build, main_skill, &cfg))
            } else {
                None
            };
            let survival = if sc.uses_survival() {
                let scfg = sc.survival_config.clone().unwrap_or_default();
                let report = gd_survival::evaluate_survival(
                    &self.ev,
                    build,
                    main_skill,
                    &cfg,
                    &scfg,
                    self.cfg.rotation.as_ref(),
                );
                Some(report.scores)
            } else {
                None
            };
            let execution = self.execution_scores(build, main_skill, &cfg);
            return EvalOutcome {
                status: EvaluationStatus::Valid,
                result: primary,
                static_dps,
                ensemble,
                execution_aggregate: execution.map(|scores| scores.0),
                execution_floor_deficit: execution.map(|scores| scores.1),
                survival,
                farm: Some(crate::archive::farmability_score(&self.ev, build)),
                hash: Some(build_hash),
                lock_violations: self.lock_violations_for(&build.gear.items),
            };
        }
        let targets = self.ensemble_targets();
        let results = match &self.cfg.rotation {
            Some(rot) => gd_rotation::evaluate_rotation_targets(
                &self.ev, build, main_skill, &targets, &cfg, rot,
            ),
            None => self.ev.evaluate_targets(build, main_skill, &targets, &cfg),
        };
        let mut outcome = self.bundle_results(
            results,
            Some(self.ev.build_hash(build)),
            &build.gear.items,
            Some(build),
        );
        outcome.static_dps = static_dps;
        outcome
    }

    /// Assemble the ensemble scores and the primary result from per-profile
    /// evaluations. The first result is the primary unless a primary profile
    /// is named. `hash` is the canonical build hash when the results came
    /// from a whole-build evaluation (the gear beam's fast path passes
    /// `None`: its pre-folded base is not a function of the build, so its
    /// constraint reports must not be cached under the build hash).
    fn bundle_results(
        &self,
        results: Vec<BuildResult>,
        hash: Option<u64>,
        gear: &std::collections::HashMap<Slot, String>,
        build: Option<&Build>,
    ) -> EvalOutcome {
        let execution = build.and_then(|build| {
            let cfg = self.char_config(build);
            let main_skill = build
                .main_skill
                .as_deref()
                .or(self.cfg.main_skill.as_deref());
            self.execution_scores(build, main_skill, &cfg)
        });
        let execution_aggregate = execution.map(|scores| scores.0);
        let execution_floor_deficit = execution.map(|scores| scores.1);
        let Some(ecfg) = self.ensemble_config() else {
            // The diverse fast path (the gear beam) scores the
            // configured target plus the default ensemble's profiles (the
            // split is the scalarization's clear need; the beam is
            // survival-blind exactly like the survival beam). The
            // survival/farm slots stay `None` on the fast path (zero in the
            // scalarization); the whole-build evaluation carries them.
            if let Objective::Diverse(sc) = &self.cfg.objective {
                let mut it = results.into_iter();
                let primary = it.next().unwrap();
                let ensemble = if sc.uses_clear() {
                    let rest: Vec<BuildResult> = it.collect();
                    let profile_dps: Vec<f32> = rest.iter().map(|r| r.dps_total()).collect();
                    let profile_clear: Vec<f32> = rest.iter().map(|r| r.clear.score).collect();
                    let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
                    Some(gd_evaluator::ensemble::EnsembleScores::compute(
                        &ecfg,
                        &profile_dps,
                        &profile_clear,
                    ))
                } else {
                    None
                };
                return EvalOutcome {
                    status: EvaluationStatus::Valid,
                    result: primary,
                    static_dps: None,
                    ensemble,
                    execution_aggregate,
                    execution_floor_deficit,
                    survival: None,
                    farm: None,
                    hash,
                    lock_violations: self.lock_violations_for(gear),
                };
            }
            return EvalOutcome {
                status: EvaluationStatus::Valid,
                result: results.into_iter().next().unwrap(),
                static_dps: None,
                ensemble: None,
                execution_aggregate,
                execution_floor_deficit,
                survival: None,
                farm: None,
                hash,
                lock_violations: self.lock_violations_for(gear),
            };
        };
        let primary = ecfg
            .primary_index()
            .and_then(|i| results.get(i))
            .unwrap_or(&results[0]);
        let profile_dps: Vec<f32> = results.iter().map(|r| r.dps_total()).collect();
        let profile_clear: Vec<f32> = results.iter().map(|r| r.clear.score).collect();
        let scores =
            gd_evaluator::ensemble::EnsembleScores::compute(ecfg, &profile_dps, &profile_clear);
        EvalOutcome {
            status: EvaluationStatus::Valid,
            result: primary.clone(),
            static_dps: None,
            ensemble: Some(scores),
            execution_aggregate,
            execution_floor_deficit,
            survival: None,
            farm: None,
            hash,
            lock_violations: self.lock_violations_for(gear),
        }
    }

    /// The default ensemble's aggregated clear score of a build (the
    /// chains' clear dimension; the same evaluation the archive point
    /// performs).
    fn diverse_ensemble_scores(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        cfg: &CharConfig,
    ) -> gd_evaluator::ensemble::EnsembleScores {
        let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
        let targets: Vec<TargetProfile> = ecfg.profiles.iter().map(|p| p.target).collect();
        let results = match &self.cfg.rotation {
            Some(rot) => gd_rotation::evaluate_rotation_targets(
                &self.ev, build, main_skill, &targets, cfg, rot,
            ),
            None => self.ev.evaluate_targets(build, main_skill, &targets, cfg),
        };
        let profile_dps: Vec<f32> = results.iter().map(|r| r.dps_total()).collect();
        let profile_clear: Vec<f32> = results.iter().map(|r| r.clear.score).collect();
        gd_evaluator::ensemble::EnsembleScores::compute(&ecfg, &profile_dps, &profile_clear)
    }

    /// Evaluate and aggregate the configured execution profiles through the
    /// same scheduler. This value is an objective aid only; `ArchivePoint`
    /// keeps its existing eight dimensions.
    fn execution_scores(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        cfg: &CharConfig,
    ) -> Option<(f32, f32)> {
        let rotation = self.cfg.rotation.as_ref()?;
        let aggregation = self.cfg.execution_aggregation?;
        if self.cfg.execution_profiles.is_empty() {
            return None;
        }
        let targets = self
            .ensemble_config()
            .map(|ensemble| ensemble.profiles.clone())
            .unwrap_or_else(|| {
                vec![gd_evaluator::ensemble::ProfileSpec {
                    name: "selected-target",
                    target: self.target(),
                    weight: 1.0,
                }]
            });
        let matrix_cfg = gd_evaluator::ensemble::EvaluationMatrixConfig {
            targets,
            executions: self.cfg.execution_profiles.clone(),
            aggregation,
            primary_target: self.cfg.execution_primary_target.clone(),
            primary_execution: self.cfg.execution_primary.clone(),
            floor: self.cfg.execution_floor,
        };
        debug_assert!(
            matrix_cfg.validate().is_ok(),
            "execution matrix validation must happen before search"
        );
        let executions: Vec<_> = matrix_cfg
            .executions
            .iter()
            .map(|spec| spec.profile.clone())
            .collect();
        let results = gd_rotation::evaluate_rotation_execution_matrix(
            &self.ev,
            build,
            main_skill,
            &matrix_cfg
                .targets
                .iter()
                .map(|profile| profile.target)
                .collect::<Vec<_>>(),
            &executions,
            cfg,
            rotation,
        );
        let values: Vec<f32> = if matches!(self.cfg.objective, Objective::Clear(_)) {
            results.iter().map(|result| result.clear.score).collect()
        } else {
            results.iter().map(BuildResult::dps_total).collect()
        };
        let scores = gd_evaluator::ensemble::EvaluationMatrixScores::compute(&matrix_cfg, &values);
        Some((scores.aggregate, scores.floor_deficit))
    }

    /// Survivability ratio vs the baseline: geometric mean of the life,
    /// DA, and effective-armor (armor x absorption) ratios.
    pub fn survival_ratio(&self, result: &BuildResult) -> f32 {
        let b = self.cfg.baseline;
        let armor_eff = result.sheet.armor * (result.sheet.absorption / 100.0);
        let base_armor_eff = b.armor * (b.absorption / 100.0);
        let life_r = result.sheet.life / b.life;
        let da_r = result.sheet.da / b.da;
        let armor_r = armor_eff / base_armor_eff;
        (life_r * da_r * armor_r).powf(1.0 / 3.0)
    }

    /// Raw objective value (unconstrained). The DPS terms include the
    /// pet-scaling pets' DPS: a build that allocates the summon
    /// scores its pet damage, exactly like the archetype fixture row.
    pub(crate) fn objective(&self, out: &EvalOutcome) -> f32 {
        match &self.cfg.objective {
            Objective::Dps => out
                .execution_aggregate
                .unwrap_or_else(|| out.result.dps_total()),
            Objective::Balanced {
                dps_weight,
                survival_weight,
            } => {
                let dps = out
                    .execution_aggregate
                    .unwrap_or_else(|| out.result.dps_total());
                let dps_ratio = dps / self.cfg.baseline.dps;
                dps_ratio.powf(*dps_weight)
                    * self.survival_ratio(&out.result).powf(*survival_weight)
            }
            Objective::Ensemble(_) => out
                .execution_aggregate
                .or_else(|| out.ensemble.as_ref().map(|e| e.aggregate))
                .unwrap_or_else(|| out.result.dps_total()),
            Objective::Clear(_) => out
                .execution_aggregate
                .or_else(|| out.ensemble.as_ref().map(|e| e.clear_aggregate))
                .unwrap_or(0.0),
            Objective::Survival(_) => out.survival.as_ref().map(|s| s.aggregate).unwrap_or(0.0),
            Objective::Diverse(sc) => sc.score(&sc.values(out)),
        }
    }

    /// Objective score discounted by the soft waste terms: excess overcap
    /// beyond the configured ceiling and excess button complexity over the
    /// soft ceilings each cost 50% of their normalized amount in score,
    /// so the search prefers not wasting resistance budget or player input
    /// without ever rejecting an otherwise good build for it.
    fn objective_with_waste(&self, out: &EvalOutcome, report: &ConstraintReport) -> f32 {
        let raw = self.objective(out);
        let waste = report.overcap_waste + report.complexity_waste;
        raw * (1.0 - 0.5 * waste).max(0.05)
    }

    /// The archive's `dps` dimension of an outcome: the objective's primary
    /// DPS (the main-target DPS the objective ranks by — the first profile's
    /// DPS for the ensemble objectives, the primary result's DPS for the
    /// survival objective).
    fn archive_dps(&self, out: &EvalOutcome) -> f32 {
        match &self.cfg.objective {
            Objective::Dps | Objective::Balanced { .. } | Objective::Diverse(_) => out
                .execution_aggregate
                .unwrap_or_else(|| out.result.dps_total()),
            Objective::Ensemble(_) => out
                .execution_aggregate
                .or_else(|| {
                    out.ensemble
                        .as_ref()
                        .map(|e| e.primary_dps)
                        .filter(|v| *v > 0.0)
                })
                .unwrap_or_else(|| out.result.dps_total()),
            Objective::Clear(_) => out
                .ensemble
                .as_ref()
                .map(|e| e.primary_dps)
                .filter(|v| *v > 0.0)
                .unwrap_or_else(|| out.result.dps_total()),
            Objective::Survival(_) => out.result.dps_total(),
        }
    }

    /// The archive point of a final build: the objective's primary DPS
    /// plus the default-ensemble clear score, the default-scenario
    /// survival ensemble (worst-scenario TTW-with-sustain and the
    /// worst-scenario burst-window survival margin), the sustained energy
    /// surplus, the A button metrics, and the farmability proxy. The
    /// evaluation mode (rotation vs static) matches the search's own.
    fn archive_point(
        &self,
        build: &Build,
        out: &EvalOutcome,
    ) -> Result<crate::archive::ArchivePoint, String> {
        if let EvaluationStatus::CandidateRejected(reason) = &out.status {
            return Err(format!("cannot archive rejected candidate: {reason}"));
        }
        let resolved_build = self.resolved_build_for_evaluation(build)?;
        let build = &resolved_build;
        let main_skill = build
            .main_skill
            .as_deref()
            .or(self.cfg.main_skill.as_deref());
        let cfg = self.char_config(build);
        let needs_expensive = self.cfg.frontier_schema.is_none_or(|schema| {
            schema.axes().iter().any(|axis| {
                matches!(
                    axis.metric,
                    crate::archive::FrontierMetric::Clear
                        | crate::archive::FrontierMetric::Survival
                        | crate::archive::FrontierMetric::Burst
                )
            })
        });
        let point = if needs_expensive {
            let survival_config = match &self.cfg.objective {
                Objective::Survival(config) => config.clone(),
                Objective::Diverse(scalar) => scalar.survival_config.clone().unwrap_or_default(),
                _ => gd_survival::SurvivalConfig::default(),
            };
            crate::archive::archive_point_with_survival(
                &self.ev,
                build,
                main_skill,
                &cfg,
                self.cfg.rotation.as_ref(),
                self.archive_dps(out),
                &out.result.metrics,
                out.result.sheet.energy_regen,
                out.result.energy_cost_per_sec,
                out.result.sheet.life,
                &survival_config,
            )
        } else {
            let energy = (out.result.sheet.energy_regen - out.result.energy_cost_per_sec)
                / out
                    .result
                    .sheet
                    .energy_regen
                    .max(out.result.energy_cost_per_sec)
                    .max(1.0);
            crate::archive::ArchivePoint::new([
                self.archive_dps(out),
                0.0,
                0.0,
                0.0,
                energy,
                f32::from(out.result.metrics.rotation_buttons),
                out.result.metrics.estimated_apm,
                out.farm
                    .unwrap_or_else(|| crate::archive::farmability_score(&self.ev, build)),
            ])
        };
        self.with_frontier_projection(build, point, out)
    }

    fn with_frontier_projection(
        &self,
        build: &Build,
        point: crate::archive::ArchivePoint,
        out: &EvalOutcome,
    ) -> Result<crate::archive::ArchivePoint, String> {
        let Some(schema) = self.cfg.frontier_schema else {
            return Ok(point);
        };
        let change_cost_requested = schema
            .axes()
            .iter()
            .any(|axis| axis.metric == crate::archive::FrontierMetric::ChangeCost);
        let change_cost = if change_cost_requested {
            let baseline = self
                .cfg
                .frontier_baseline
                .as_ref()
                .ok_or_else(|| "change_cost requires an immutable baseline".to_string())?;
            let counts = gd_model::build_policy::ChangeCounts::between(
                baseline,
                build,
                self.ev.trees,
                self.ev.constellations,
            );
            let weights = self
                .cfg
                .frontier_cost_weights
                .as_ref()
                .ok_or_else(|| "change_cost requires typed weights".to_string())?;
            let resolved_added_buttons = self
                .resolved_button_count(build)
                .saturating_sub(self.resolved_button_count(baseline));
            Some(
                gd_model::build_policy::WeightedChangeCost::between_with_resolved_buttons(
                    baseline,
                    build,
                    counts,
                    resolved_added_buttons,
                    weights,
                )?
                .total,
            )
        } else {
            None
        };
        let metrics = crate::archive::FrontierMetrics {
            practical_dps: out.execution_aggregate,
            static_dps: out.static_dps,
            life: Some(out.result.sheet.life),
            da: Some(out.result.sheet.da),
            armor: Some(out.result.sheet.armor),
            change_cost,
        };
        schema
            .project(&point, metrics)
            .map(|projection| point.with_projection(projection))
    }

    /// The archive point derivable from a chain's own `EvalOutcome`
    /// alone (dps, energy, buttons, apm, farm). The clear/survival/burst
    /// slots read zero — this point is only ever used for the cheap
    /// signature gate: a candidate whose cheap signature lands in an
    /// epsilon-cell no current archive entry occupies is *guaranteed* to
    /// land in a new full cell (a full-cell match would imply a matching
    /// projection), so the gate never misses a genuine new-cell candidate.
    fn archive_point_cheap(
        &self,
        build: &Build,
        out: &EvalOutcome,
    ) -> Result<crate::archive::ArchivePoint, String> {
        if let EvaluationStatus::CandidateRejected(reason) = &out.status {
            return Err(format!("cannot archive rejected candidate: {reason}"));
        }
        let resolved_build = self.resolved_build_for_evaluation(build)?;
        let build = &resolved_build;
        if let Some(schema) = self.cfg.frontier_schema
            && schema.axes().iter().any(|axis| {
                matches!(
                    axis.metric,
                    crate::archive::FrontierMetric::Clear
                        | crate::archive::FrontierMetric::Survival
                        | crate::archive::FrontierMetric::Burst
                        | crate::archive::FrontierMetric::Life
                        | crate::archive::FrontierMetric::Da
                        | crate::archive::FrontierMetric::Armor
                )
            })
        {
            return Err(
                "selected frontier metrics are not available in the cheap evaluation".to_string(),
            );
        }
        let energy = (out.result.sheet.energy_regen - out.result.energy_cost_per_sec)
            / out
                .result
                .sheet
                .energy_regen
                .max(out.result.energy_cost_per_sec)
                .max(1.0);
        let point = crate::archive::ArchivePoint::new([
            // Keep the projection's first dimension identical to the final
            // archive point.  In rotation searches this is the selected
            // execution aggregate, not the static result DPS.
            self.archive_dps(out),
            0.0,
            0.0,
            0.0,
            energy,
            f32::from(out.result.metrics.rotation_buttons),
            out.result.metrics.estimated_apm,
            out.farm
                .unwrap_or_else(|| crate::archive::farmability_score(&self.ev, build)),
        ]);
        self.with_frontier_projection(build, point, out)
    }

    /// The full archive point of a build, reusing the outcome's own
    /// default-ensemble and default-scenario scores when the chain computed
    /// them (`Objective::Diverse` chains compute exactly the default configs,
    /// so the outcome's pieces are the archive's dimensions); the
    /// evaluation fills any missing piece.
    fn archive_point_for(
        &self,
        build: &Build,
        out: &EvalOutcome,
    ) -> Result<crate::archive::ArchivePoint, String> {
        if let EvaluationStatus::CandidateRejected(reason) = &out.status {
            return Err(format!("cannot archive rejected candidate: {reason}"));
        }
        let resolved_build = self.resolved_build_for_evaluation(build)?;
        let build = &resolved_build;
        let main_skill = build
            .main_skill
            .as_deref()
            .or(self.cfg.main_skill.as_deref());
        let cfg = self.char_config(build);
        let selected = |metric| {
            self.cfg
                .frontier_schema
                .is_none_or(|schema| schema.axes().iter().any(|axis| axis.metric == metric))
        };
        let clear = if selected(crate::archive::FrontierMetric::Clear) {
            match &out.ensemble {
                Some(e) => e.clear_aggregate,
                None => {
                    self.diverse_ensemble_scores(build, main_skill, &cfg)
                        .clear_aggregate
                }
            }
        } else {
            0.0
        };
        let life = out.result.sheet.life;
        let (survival, burst) = if selected(crate::archive::FrontierMetric::Survival)
            || selected(crate::archive::FrontierMetric::Burst)
        {
            match &out.survival {
                Some(s) => {
                    let burst = s
                        .outcomes
                        .iter()
                        .map(|o| life / o.burst_damage_percentile.max(1.0))
                        .fold(f32::INFINITY, f32::min);
                    (s.aggregate, burst)
                }
                None => {
                    let scfg = gd_survival::SurvivalConfig::default();
                    let surv = gd_survival::evaluate_survival(
                        &self.ev,
                        build,
                        main_skill,
                        &cfg,
                        &scfg,
                        self.cfg.rotation.as_ref(),
                    );
                    let burst = surv
                        .scores
                        .outcomes
                        .iter()
                        .map(|o| life / o.burst_damage_percentile.max(1.0))
                        .fold(f32::INFINITY, f32::min);
                    (surv.scores.aggregate, burst)
                }
            }
        } else {
            (0.0, 0.0)
        };
        let energy = (out.result.sheet.energy_regen - out.result.energy_cost_per_sec)
            / out
                .result
                .sheet
                .energy_regen
                .max(out.result.energy_cost_per_sec)
                .max(1.0);
        let point = crate::archive::ArchivePoint::new([
            self.archive_dps(out),
            clear,
            survival,
            burst,
            energy,
            f32::from(out.result.metrics.rotation_buttons),
            out.result.metrics.estimated_apm,
            out.farm
                .unwrap_or_else(|| crate::archive::farmability_score(&self.ev, build)),
        ]);
        self.with_frontier_projection(build, point, out)
    }

    fn resolved_build_for_evaluation(&self, build: &Build) -> Result<Build, String> {
        if !matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
            return Ok(build.clone());
        }
        let Some(candidate) = self.candidate_for_build(build)? else {
            return Ok(build.clone());
        };
        let mut resolved = candidate.build.clone();
        if candidate.is_owned() {
            resolved.rolls = candidate.roll_seeds();
        }
        Ok(resolved)
    }

    /// The constraint report of an evaluated build: the base feasibility
    /// report plus the ensemble robustness deficits (floor, per-profile
    /// minimums, clear floor) folded in as hard violations. Whole-build
    /// outcomes are memoized in `constraint_cache` (keyed by the canonical
    /// build hash — the eval cache guarantees one exact outcome per hash).
    pub fn constraint_report(&self, out: &EvalOutcome) -> ConstraintReport {
        self.ev.cache.record_constraint_check();
        if let Some(hash) = out.hash
            && let Some(report) = self.constraint_cache.lock().unwrap().get(&hash)
        {
            self.ev.cache.record_constraint_cache_hit();
            return report.clone();
        }
        let report = self.constraint_report_uncached(out);
        if let Some(hash) = out.hash {
            self.constraint_cache
                .lock()
                .unwrap()
                .insert(hash, report.clone());
        }
        report
    }

    /// The uncached body of [`constraint_report`](Self::constraint_report).
    fn constraint_report_uncached(&self, out: &EvalOutcome) -> ConstraintReport {
        let mut report = self.cfg.constraints.evaluate(&out.result);
        if let EvaluationStatus::CandidateRejected(reason) = &out.status {
            report.feasible = false;
            report.violation_count = report.violation_count.saturating_add(1);
            report.total_normalized_deficit = report.total_normalized_deficit.max(1.0);
            report.minimum_normalized_margin = report.minimum_normalized_margin.min(-1.0);
            report
                .lock_violations
                .push(format!("candidate rejected: {reason}"));
            return report;
        }
        report = self.execution_floor_constraint_report(out, report);
        // Gear locks fold in as hard violations (one per violated
        // fragment, deficit 1 each — the build simply lacks the piece).
        if !out.lock_violations.is_empty() {
            let target = report.total_normalized_deficit.max(1.0);
            for _ in &out.lock_violations {
                report.violation_count += 1;
                report.total_normalized_deficit += 1.0 / target;
                report.minimum_normalized_margin =
                    report.minimum_normalized_margin.min(-1.0 / target);
            }
            report.feasible = report.violation_count == 0;
            report.lock_violations = out.lock_violations.clone();
        }
        let Some(es) = &out.ensemble else {
            let report = self.survival_constraint_report(out, report);
            return self.diverse_constraint_report(out, report);
        };
        let mut deficits: Vec<(f32, &str)> = Vec::new();
        if es.floor_deficit > 0.0 {
            deficits.push((es.floor_deficit, "floor"));
        }
        if es.min_dps_deficit > 0.0 {
            deficits.push((es.min_dps_deficit, "profile-min"));
        }
        if es.clear_deficit > 0.0 {
            deficits.push((es.clear_deficit, "clear"));
        }
        if deficits.is_empty() {
            let report = self.survival_constraint_report(out, report);
            return self.diverse_constraint_report(out, report);
        }
        let target = report.total_normalized_deficit.max(1.0);
        for (deficit, _) in &deficits {
            report.violation_count += 1;
            report.total_normalized_deficit += deficit / target;
            report.minimum_normalized_margin =
                report.minimum_normalized_margin.min(-deficit / target);
        }
        report.ensemble_floor_deficit = es.floor_deficit;
        report.ensemble_min_dps_deficit = es.min_dps_deficit;
        report.clear_deficit = es.clear_deficit;
        report.feasible = report.violation_count == 0;
        let report = self.survival_constraint_report(out, report);
        self.diverse_constraint_report(out, report)
    }

    fn execution_floor_constraint_report(
        &self,
        out: &EvalOutcome,
        mut report: ConstraintReport,
    ) -> ConstraintReport {
        let Some(deficit) = out.execution_floor_deficit.filter(|value| *value > 0.0) else {
            return report;
        };
        let target = report.total_normalized_deficit.max(1.0);
        report.violation_count += 1;
        report.total_normalized_deficit += deficit / target;
        report.minimum_normalized_margin = report.minimum_normalized_margin.min(-deficit / target);
        report.feasible = false;
        report
    }

    /// The diverse chains' hard scalar floors — worst-scenario
    /// survival, aggregated clear, rotation buttons, APM, and farm cost.
    /// Each folds in like the ensemble floors: the deficit adds a violation
    /// and a normalized deficit term, so a chain never trades a floor away
    /// for its weighted score.
    fn diverse_constraint_report(
        &self,
        out: &EvalOutcome,
        mut report: ConstraintReport,
    ) -> ConstraintReport {
        let Objective::Diverse(sc) = &self.cfg.objective else {
            return report;
        };
        let mut deficits: Vec<(f32, &str)> = Vec::new();
        if let Some(floor) = sc.survival_floor {
            let agg = out.survival.as_ref().map(|s| s.aggregate).unwrap_or(0.0);
            if agg < floor {
                deficits.push((
                    sc.deficit(agg, floor, crate::archive::Dimension::Survival),
                    "survival-floor",
                ));
            }
        }
        if let Some(floor) = sc.clear_floor {
            let clear = out
                .ensemble
                .as_ref()
                .map(|e| e.clear_aggregate)
                .unwrap_or(0.0);
            if clear < floor {
                deficits.push((
                    sc.deficit(clear, floor, crate::archive::Dimension::Clear),
                    "clear-floor",
                ));
            }
        }
        if let Some(cap) = sc.max_buttons {
            let v = f32::from(out.result.metrics.rotation_buttons);
            if v > cap {
                deficits.push((
                    sc.deficit(v, cap, crate::archive::Dimension::Buttons),
                    "buttons",
                ));
            }
        }
        if let Some(cap) = sc.max_apm {
            let v = out.result.metrics.estimated_apm;
            if v > cap {
                deficits.push((sc.deficit(v, cap, crate::archive::Dimension::Apm), "apm"));
            }
        }
        if let Some(cap) = sc.max_farm {
            let v = out.farm.unwrap_or(0.0);
            if v > cap {
                deficits.push((sc.deficit(v, cap, crate::archive::Dimension::Farm), "farm"));
            }
        }
        if deficits.is_empty() {
            return report;
        }
        let target = report.total_normalized_deficit.max(1.0);
        for (deficit, _) in &deficits {
            report.violation_count += 1;
            report.total_normalized_deficit += deficit / target;
            report.minimum_normalized_margin =
                report.minimum_normalized_margin.min(-deficit / target);
        }
        report.feasible = report.violation_count == 0;
        report
    }

    /// The survival side of the constraint report: the per-scenario
    /// TTW-with-sustain floors fold in as hard violations, mirroring the
    /// ensemble floor pattern.
    fn survival_constraint_report(
        &self,
        out: &EvalOutcome,
        mut report: ConstraintReport,
    ) -> ConstraintReport {
        let Some(s) = &out.survival else {
            return report;
        };
        report.survival_floor_deficit = s.floor_deficit;
        if s.floor_deficit > 0.0 {
            let target = report.total_normalized_deficit.max(1.0);
            report.violation_count += 1;
            report.total_normalized_deficit += s.floor_deficit / target;
            report.minimum_normalized_margin = report
                .minimum_normalized_margin
                .min(-s.floor_deficit / target);
            report.feasible = false;
        }
        report
    }

    pub(crate) fn rank(&self, out: &EvalOutcome) -> RankKey {
        if !out.is_valid() {
            return (0, -1_000_000.0, -1.0, f32::NEG_INFINITY);
        }
        let report = self.constraint_report(out);
        let policy_ok = if self.effective_policy().is_none() {
            true
        } else {
            out.hash
                .and_then(|hash| self.cached_policy_result(hash))
                .unwrap_or(true)
        };
        let rank = if policy_ok && report.feasible {
            (
                1,
                self.objective_with_waste(out, &report),
                report.minimum_normalized_margin,
                out.result.dps_total(),
            )
        } else if !policy_ok {
            (0, -1_000_000.0, -1.0, out.result.dps_total())
        } else {
            (
                0,
                -(report.violation_count as f32),
                -report.total_normalized_deficit,
                out.result.dps_total(),
            )
        };
        rank
    }

    fn optimize_rank(&self, out: &EvalOutcome) -> OptimizeRank {
        let tie = self.rank(out);
        if !matches!(self.cfg.objective, Objective::Survival(_)) {
            return OptimizeRank {
                feasible: tie.0 == 1,
                no_heal_ttw: [0.0; 6],
                sustain_per_sec: [0.0; 6],
                tie,
            };
        }
        let mut outcomes = out
            .survival
            .as_ref()
            .map(|scores| scores.outcomes.iter().collect::<Vec<_>>())
            .unwrap_or_default();
        outcomes.sort_by(|a, b| {
            a.time_to_death_seconds
                .total_cmp(&b.time_to_death_seconds)
                .then_with(|| a.scenario.cmp(&b.scenario))
        });
        let mut no_heal_ttw = [f32::NEG_INFINITY; 6];
        let mut sustain_per_sec = [f32::NEG_INFINITY; 6];
        for (i, outcome) in outcomes.iter().take(6).enumerate() {
            no_heal_ttw[i] = outcome.time_to_death_seconds;
        }
        outcomes.sort_by(|a, b| {
            a.sustain_per_sec
                .total_cmp(&b.sustain_per_sec)
                .then_with(|| a.scenario.cmp(&b.scenario))
        });
        for (i, outcome) in outcomes.iter().take(6).enumerate() {
            sustain_per_sec[i] = outcome.sustain_per_sec;
        }
        OptimizeRank {
            feasible: tie.0 == 1,
            no_heal_ttw,
            sustain_per_sec,
            tie,
        }
    }

    fn optimize_observation(&self, out: &EvalOutcome) -> OptimizeObservation {
        let mut scenarios = out
            .survival
            .as_ref()
            .map(|scores| {
                scores
                    .outcomes
                    .iter()
                    .map(|o| OptimizeScenario {
                        scenario: o.scenario.clone(),
                        no_heal_ttw: o.time_to_death_seconds,
                        sustain_ttw: o.time_to_death_sustain_seconds,
                        sustain_per_sec: o.sustain_per_sec,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        scenarios.sort_by(|a, b| {
            a.no_heal_ttw
                .total_cmp(&b.no_heal_ttw)
                .then_with(|| a.scenario.cmp(&b.scenario))
        });
        OptimizeObservation {
            dps: out.result.dps_total(),
            life: out.result.sheet.life,
            da: out.result.sheet.da,
            armor: out.result.sheet.armor,
            absorption: out.result.sheet.absorption,
            scenarios,
        }
    }

    /// Scalar landscape used only by simulated annealing. Feasible states are
    /// always positive; infeasible states are always negative and improve by
    /// closing constraint deficits, never by trading them for more DPS.
    fn fitness(&self, out: &EvalOutcome) -> f32 {
        let report = self.constraint_report(out);
        let policy_ok = if self.effective_policy().is_none() {
            true
        } else {
            out.hash
                .and_then(|hash| self.cached_policy_result(hash))
                .unwrap_or(true)
        };
        if self.initializer_active && policy_ok && report.feasible {
            self.record_initializer_first_feasible(out.hash);
        }
        if policy_ok && report.feasible {
            self.objective_with_waste(out, &report)
        } else if !policy_ok {
            -1_000_000.0
        } else {
            -(report.violation_count as f32) - report.total_normalized_deficit
        }
    }

    /// The top-level search entry. Dispatches to the coordinate phase
    /// pipeline (the default), the ALNS loop, or the optimize mode according
    /// to `cfg.search_mode`.
    /// Enable per-candidate result timing. Off by default; improve turns
    /// this on to report time-to-first-improvement and time-to-best.
    pub fn enable_result_timing(&mut self) {
        self.timing_start = Some(Instant::now());
    }

    /// Evaluations performed by this engine since construction.
    pub fn evals_used(&self) -> u64 {
        self.evals_used.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Why this run's restart-final builds failed the archive-eligibility
    /// gate: constraints, structural validity, or user policy. All zeros
    /// are meaningful (every final passed); empty-cell
    /// summaries read this after `run`.
    pub fn restart_gate_rejections(&self) -> RestartGateRejections {
        self.restart_gate_rejections
    }

    /// True when `budget_evals` is set and reached. Wall-clock deadlines
    /// stay independent; both limits apply.
    fn out_of_budget(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Acquire))
            || self
                .cfg
                .budget_evals
                .is_some_and(|b| self.evals_used() >= b)
            || self.joint_work_cap.is_some_and(|cap| {
                let work = self.work_snapshot();
                work.full_evaluator_requests >= cap.full_evaluator_limit
                    || work.allocator_probes >= cap.allocator_probe_limit
            })
    }

    /// Attach a caller-owned cancellation signal. Existing callers keep the
    /// uncancellable default, preserving their trajectory and result shape.
    pub fn with_stop(mut self, stop: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// Remaining per-candidate allowance for a legacy specialist invoked as
    /// one opt-in joint action. The allocators issue one full-evaluator and
    /// one allocator-probe event per candidate, so the lower remaining cap
    /// protects both shared limits.
    fn joint_remaining_evaluator_requests(&self) -> Option<u64> {
        self.joint_work_cap.map(|cap| {
            let work = self.work_snapshot();
            cap.full_evaluator_limit
                .saturating_sub(work.full_evaluator_requests)
                .min(
                    cap.allocator_probe_limit
                        .saturating_sub(work.allocator_probes),
                )
        })
    }

    pub fn run(&mut self, items: &ItemDb) -> SearchOutcome {
        let _work_run = self
            .ev
            .cache
            .begin_work_run()
            .expect("a search run cannot overlap another run");
        if self.telemetry_enabled {
            self.telemetry_start = Some(Instant::now());
        }
        let mut outcome = match self.cfg.search_mode {
            SearchMode::Coordinate => self.run_coordinate(items),
            SearchMode::Alns => self.run_alns(items),
            SearchMode::Optimize => self.run_optimize(items),
            SearchMode::Subsystem => self.run_subsystem(items),
        };
        self.attach_candidate_provenance(&mut outcome);
        outcome
    }

    fn attach_candidate_provenance(&self, outcome: &mut SearchOutcome) {
        let mut attach = |build: &Build, key: u64| {
            let Ok(Some(candidate)) = self.candidate_for_build(build) else {
                return None;
            };
            let aligned = candidate.clone();
            if candidate.is_owned() {
                outcome
                    .candidate_provenance
                    .insert(key, candidate.provenance());
                outcome.candidate_builds.insert(key, candidate);
            }
            Some(aligned)
        };
        outcome.candidate_builds_aligned = outcome
            .builds
            .iter()
            .map(|(_, build, _)| {
                let hash = self.ev.build_hash(build);
                attach(build, hash)
            })
            .collect();
        for (_, build, _) in &outcome.builds {
            let hash = self.ev.build_hash(build);
            let key = self
                .candidate_for_build(build)
                .ok()
                .flatten()
                .filter(|candidate| candidate.is_owned())
                .map_or(hash, |candidate| {
                    gd_evaluator::hashes::combine(hash, candidate.provenance_hash())
                });
            attach(build, key);
        }
        for entry in &outcome.archive {
            attach(&entry.build, entry.hash);
        }
    }

    /// Narrow dispatcher. It calls only the selected existing coordinate
    /// phase. The phase counters are incremented inside the phase methods.
    fn run_subsystem(&mut self, items: &ItemDb) -> SearchOutcome {
        use gd_model::build_policy::Subsystem;

        let start = Instant::now();
        let deadline = start + self.cfg.timeout;
        let mut evals = 0u64;
        let mut build = self
            .cfg
            .initial_build
            .clone()
            .expect("subsystem mode requires SearchConfig::initial_build");
        let selected = self
            .cfg
            .improve_subsystems
            .as_deref()
            .expect("subsystem mode requires selected phases")
            .to_vec();
        for subsystem in selected {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            match subsystem {
                Subsystem::Skills => self.skills_exact(&mut build, &mut evals, deadline),
                Subsystem::Devotions => self.devotions_beam(&mut build, &mut evals, deadline),
                Subsystem::Attributes => self.attributes_exact(&mut build, &mut evals, deadline),
                Subsystem::Ascended => self.ascended_exact(&mut build, items, &mut evals, deadline),
                Subsystem::Components | Subsystem::Augments | Subsystem::Gear => {
                    unreachable!("addon and gear selections do not use subsystem mode")
                }
            }
        }
        self.seed_policy(&mut build);
        let out = self.eval(&build);
        evals += 1;
        let report = self.constraint_report(&out);
        let valid = report.feasible && self.policy_is_valid(&build);
        let build_result = out.result.clone();
        let policy_report = self.policy_report(&build);
        let final_hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&build));
        SearchOutcome {
            builds: if valid {
                vec![(self.objective(&out), build, build_result)]
            } else {
                Vec::new()
            },
            ensemble_scores: Vec::new(),
            survival_scores: Vec::new(),
            evals,
            elapsed: start.elapsed(),
            first_feasible: valid.then(|| start.elapsed()),
            feasible_restarts: u32::from(valid),
            cache_hits: self.ev.cache.stats().total_hits(),
            cache_stats: self.ev.cache.stats(),
            work: self.ev.cache.work_snapshot(),
            slot_runner_ups: Vec::new(),
            alns_stats: None,
            archive: Vec::new(),
            optimize: None,
            rejection: None,
            policy_report,
            found_at: if valid {
                std::iter::once((final_hash, start.elapsed())).collect()
            } else {
                Default::default()
            },
            candidate_provenance: Default::default(),
            candidate_builds: Default::default(),
            candidate_builds_aligned: Default::default(),
        }
    }

    /// Search the dedicated Ascended layer while preserving every other
    /// field of the current build. The model's table/family/classification
    /// helpers define the legal candidate set; all three Ascended tiers are
    /// retained and the level requirement is applied before evaluation.
    fn ascended_exact(
        &mut self,
        build: &mut Build,
        items: &ItemDb,
        evals: &mut u64,
        deadline: Instant,
    ) {
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        for slot in SLOTS {
            let ascended_fixed = self
                .effective_policy()
                .is_some_and(|policy| policy.gear.ascended.contains_key(slot));
            if Instant::now() >= deadline || self.out_of_budget() || ascended_fixed {
                continue;
            }
            let Some(base_path) = build.gear.items.get(slot) else {
                continue;
            };
            let Some(base_id) = items.by_path.get(base_path).copied() else {
                continue;
            };
            let Some(base) = items.items.get(base_id as usize) else {
                continue;
            };
            let mut candidates: Vec<(String, Option<gd_model::inventory::OwnedItemInstance>)> =
                Vec::new();
            match &self.cfg.search_source {
                SearchSource::Hypothetical => {
                    for affix in items.prefixes.iter().chain(items.suffixes.iter()) {
                        if affix.reqs[0] <= self.cfg.level
                            && items::affix_ascended_tier(items, &affix.path).is_some()
                            && items::ascended_affix_allowed_on(items, &affix.path, base)
                        {
                            candidates.push((affix.path.clone(), None));
                        }
                    }
                }
                SearchSource::Owned { items: owned, .. } => {
                    for row in owned {
                        if row.base_record != base.path
                            || !row.ascended_affix_2h_record.is_empty()
                            || row.ascended_affix_record.is_empty()
                            || row.prefix_record
                                != build.gear.prefix.get(slot).cloned().unwrap_or_default()
                            || row.suffix_record
                                != build.gear.suffix.get(slot).cloned().unwrap_or_default()
                            || row.component_record
                                != build.gear.component.get(slot).cloned().unwrap_or_default()
                            || row.augment_record
                                != build.gear.augment.get(slot).cloned().unwrap_or_default()
                            || row.relic_completion_bonus_record
                                != if *slot == Slot::Relic {
                                    build.gear.relic_bonus.clone().unwrap_or_default()
                                } else {
                                    String::new()
                                }
                        {
                            continue;
                        }
                        if items::affix_ascended_tier(items, &row.ascended_affix_record).is_some()
                            && items::ascended_affix_allowed_on(
                                items,
                                &row.ascended_affix_record,
                                base,
                            )
                        {
                            candidates.push((row.ascended_affix_record.clone(), Some(row.clone())));
                        }
                    }
                }
            }
            if matches!(self.cfg.search_source, SearchSource::Hypothetical) {
                candidates.push((String::new(), None));
            }
            let original = build.clone();
            let baseline = self.eval(&original);
            *evals += 1;
            let mut best = original;
            let mut best_rank = self.rank(&baseline);
            for (ascended, owned_row) in candidates {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break;
                }
                let owned_row_present = owned_row.is_some();
                let mut candidate = best.clone();
                if let Some(row) = owned_row {
                    Self::apply_owned_row(&mut candidate, *slot, &row);
                }
                if ascended.is_empty() {
                    candidate.gear.ascended.remove(slot);
                    if !owned_row_present {
                        candidate.rolls.remove(slot.name());
                    }
                } else if candidate.gear.ascended.get(slot) != Some(&ascended) {
                    candidate.gear.ascended.insert(*slot, ascended);
                } else if !owned_row_present {
                    continue;
                }
                if !self.validator_is_valid(&validator, &candidate)
                    || !self.gear_requirements_met(&candidate)
                    || !gd_model::items::loadout_legal(self.ev.items, &candidate.gear.items)
                    || !self.policy_is_valid(&candidate)
                {
                    self.record_pre_evaluation_rejection("ascended_illegal");
                    continue;
                }
                *evals += 1;
                self.ev.cache.record_allocator_probe();
                let out = self.eval(&candidate);
                let rank = self.rank(&out);
                if rank > best_rank {
                    best_rank = rank;
                    best = candidate;
                }
            }
            *build = best;
            if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
                self.candidate_state = self.candidate_for_build(build).ok().flatten();
            }
        }
    }

    /// Optimize mode: fix the spec's build (gear, skills, devotions,
    /// attributes — the user's build) and search ONLY the addon layer:
    /// per-slot components and augments plus the relic completion-bonus
    /// leaf. The search is a coordinate descent: each round scans every
    /// slot in parallel, then applies the picks sequentially in slot order
    /// and only on a strict rank improvement, so the build stays at least
    /// as feasible as the spec at every step (feasibility outranks dps in
    /// the rank). `spend_remaining` never runs: leftover skill points are
    /// the user's.
    fn run_optimize(&mut self, items: &ItemDb) -> SearchOutcome {
        self.legacy_telemetry_update(|telemetry| telemetry.addon_phase_calls += 1);
        let pools = self.build_pools(items);
        let start = Instant::now();
        let deadline = start + self.cfg.timeout;
        let mut evals = 0u64;
        let debug = gd_evaluator::build::dbg_enabled();
        let spec = self
            .cfg
            .initial_build
            .clone()
            .expect("optimize mode requires SearchConfig::initial_build (the spec build)");
        let mut build = Build {
            level: self.cfg.level,
            classes: self.cfg.classes,
            mastery: spec.mastery,
            attributes: spec.attributes,
            skills: spec.skills.clone(),
            devotions: spec.devotions.clone(),
            rolls: spec.rolls.clone(),
            main_skill: spec
                .main_skill
                .clone()
                .or_else(|| self.cfg.main_skill.clone()),
            ..Default::default()
        };
        let unresolved = self.exact_equip_init(&mut build, items);
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        let violations = self.validator_validate(&validator, &build);
        let errors: Vec<_> = violations
            .iter()
            .filter(|v| v.severity == Severity::Error)
            .collect();
        let policy_report = self.policy_report(&build);
        if !errors.is_empty()
            || policy_report
                .as_ref()
                .is_some_and(|report| !report.feasible())
        {
            let mut reasons = errors
                .iter()
                .map(|v| format!("{:?}: {}", v.code, v.message))
                .collect::<Vec<_>>();
            if let Some(report) = &policy_report {
                reasons.extend(report.violations.iter().map(ToString::to_string));
            }
            return SearchOutcome {
                builds: Vec::new(),
                ensemble_scores: Vec::new(),
                survival_scores: Vec::new(),
                evals: 0,
                elapsed: start.elapsed(),
                first_feasible: None,
                feasible_restarts: 0,
                cache_hits: self.ev.cache.stats().total_hits(),
                cache_stats: self.ev.cache.stats(),
                work: self.ev.cache.work_snapshot(),
                slot_runner_ups: Vec::new(),
                alns_stats: None,
                archive: Vec::new(),
                optimize: None,
                rejection: Some(reasons.join("; ")),
                policy_report,
                found_at: Default::default(),
                candidate_provenance: Default::default(),
                candidate_builds: Default::default(),
                candidate_builds_aligned: Default::default(),
            };
        }
        if debug {
            for (slot, path) in &unresolved {
                eprintln!(
                    "[search] optimize: spec gear {path:?} in slot {slot:?} does not resolve in the item db — left unequipped"
                );
            }
        }
        // The spec build as imported: the delta report's before-column.
        evals += 1;
        let baseline = self.eval(&build);
        let baseline_dps = baseline.result.dps_total();
        let baseline_violations = u32::from(self.constraint_report(&baseline).violation_count);
        let baseline_observation = self.optimize_observation(&baseline);
        // Coordinate descent over the addon layer. Each round scans every
        // slot in parallel against the current build, then applies the
        // picks sequentially in slot order — but only on a strict rank
        // improvement (feasibility outranks dps, so a pick that would break
        // the build's legality in the drifted context is rejected). The
        // rank therefore rises monotonically and the loop terminates; a
        // round with no accepted pick is a true fixpoint (its scans were
        // against the final build). The scans themselves evaluate the exact
        // candidate builds, so the acceptance checks hit the evaluation cache.
        let addon_evals = std::sync::atomic::AtomicU64::new(0);
        let mut current_rank = self.optimize_rank(&baseline);
        let mut current_out = baseline.clone();
        let mut trace_steps = Vec::new();
        let descent_deadline = deadline
            .checked_sub(std::time::Duration::from_secs(5))
            .unwrap_or(deadline);
        let mut rounds = 0u32;
        // Scoped optimize phases are strict coordinate moves: each existing
        // exact/local solver may propose a candidate, but only the shared
        // OptimizeRank can admit it. This keeps the survival ordering identical
        // across all four experiment scopes.
        let selected = self.cfg.improve_subsystems.clone().unwrap_or_default();
        if !selected.is_empty() {
            for _ in 0..8 {
                let mut phase_changed = false;
                for (domain, phase) in [
                    ("attributes", 0u8),
                    ("gear", 1u8),
                    ("devotions", 2u8),
                    ("ascended", 3u8),
                ] {
                    let wanted = match domain {
                        "attributes" => gd_model::build_policy::Subsystem::Attributes,
                        "gear" => gd_model::build_policy::Subsystem::Gear,
                        "devotions" => gd_model::build_policy::Subsystem::Devotions,
                        "ascended" => gd_model::build_policy::Subsystem::Ascended,
                        _ => unreachable!(),
                    };
                    if !selected.contains(&wanted) {
                        continue;
                    }
                    if Instant::now() >= descent_deadline || self.out_of_budget() {
                        break;
                    }
                    let before_build = build.clone();
                    let before_out = current_out.clone();
                    let before_rank = current_rank;
                    match phase {
                        0 => {
                            self.attributes_optimize_exact(&mut build, &mut evals, descent_deadline)
                        }
                        1 => {
                            let components = build.gear.component.clone();
                            let augments = build.gear.augment.clone();
                            self.optimize_gear_local(
                                &mut build,
                                &pools,
                                &mut evals,
                                descent_deadline,
                            );
                            // Gear moves must not discard the always-free addon
                            // domains; the subsequent addon phase owns them.
                            build.gear.component = components;
                            build.gear.augment = augments;
                        }
                        2 => self.devotions_beam(&mut build, &mut evals, descent_deadline),
                        3 => self.ascended_exact(&mut build, items, &mut evals, descent_deadline),
                        _ => unreachable!(),
                    }
                    let candidate_out = self.eval(&build);
                    let candidate_rank = self.optimize_rank(&candidate_out);
                    if self.policy_is_valid(&build) && candidate_rank > before_rank {
                        trace_steps.push(OptimizeStep {
                            domain: domain.to_string(),
                            round: rounds,
                            slot: domain.to_string(),
                            before_component: None,
                            after_component: None,
                            before_augment: None,
                            after_augment: None,
                            candidates_possible: 0,
                            before: self.optimize_observation(&before_out),
                            after: self.optimize_observation(&candidate_out),
                            rank_reason: "strict OptimizeRank improvement".to_string(),
                        });
                        current_rank = candidate_rank;
                        current_out = candidate_out;
                        phase_changed = true;
                    } else {
                        build = before_build;
                    }
                }
                rounds += 1;
                if !phase_changed {
                    break;
                }
            }
        }
        loop {
            if Instant::now() >= descent_deadline || self.out_of_budget() {
                break;
            }
            let picks: Vec<(Slot, Option<String>, Option<String>)> = {
                use rayon::prelude::*;
                SLOTS
                    .par_iter()
                    .enumerate()
                    .filter_map(|(slot_idx, slot)| {
                        if self.cfg.optimize_replacements_only && *slot == Slot::Relic {
                            return None;
                        }
                        if Instant::now() >= descent_deadline {
                            return None;
                        }
                        let best = self.pick_addon_best(
                            *slot,
                            &pools.augments[slot_idx],
                            &pools.components[slot_idx],
                            &build,
                            &addon_evals,
                            descent_deadline,
                        );
                        Some((*slot, best.0, best.1))
                    })
                    .collect()
            };
            let mut changed = false;
            for (slot, aug, comp) in picks {
                if Instant::now() >= descent_deadline {
                    break;
                }
                let mut cand = build.clone();
                match aug {
                    Some(path) => cand.gear.augment.insert(slot, path),
                    None => cand.gear.augment.remove(&slot),
                };
                match comp {
                    Some(path) => cand.gear.component.insert(slot, path),
                    None => cand.gear.component.remove(&slot),
                };
                if cand.gear.augment.get(&slot) == build.gear.augment.get(&slot)
                    && cand.gear.component.get(&slot) == build.gear.component.get(&slot)
                {
                    continue;
                }
                evals += 1;
                let cand_out = self.eval(&cand);
                let cand_rank = self.optimize_rank(&cand_out);
                if self.policy_is_valid(&cand) && cand_rank > current_rank {
                    let before = self.optimize_observation(&current_out);
                    let after = self.optimize_observation(&cand_out);
                    trace_steps.push(OptimizeStep {
                        domain: "addons".to_string(),
                        round: rounds,
                        slot: slot.name().to_string(),
                        before_component: build.gear.component.get(&slot).cloned(),
                        after_component: cand.gear.component.get(&slot).cloned(),
                        before_augment: build.gear.augment.get(&slot).cloned(),
                        after_augment: cand.gear.augment.get(&slot).cloned(),
                        candidates_possible: (pools.augments[items::slot_index(slot)].len() as u64
                            + 1)
                            * (pools.components[items::slot_index(slot)].len() as u64 + 1),
                        before,
                        after,
                        rank_reason: if matches!(self.cfg.objective, Objective::Survival(_)) {
                            "strict maximin no-heal TTW, then sustain-per-second, then RankKey tie"
                                .to_string()
                        } else {
                            "strict DPS RankKey improvement".to_string()
                        },
                    });
                    build = cand;
                    current_rank = cand_rank;
                    current_out = cand_out;
                    changed = true;
                }
            }
            // The relic completion-bonus leaf joins the descent: pick the
            // best reachable leaf and accept it only on a strict rank gain
            // (the current bonus, if any, is a leaf the scan may keep).
            if !self.cfg.optimize_replacements_only && Instant::now() < descent_deadline {
                let old_bonus = build.gear.relic_bonus.clone();
                let best = self.pick_relic_bonus(&build, &addon_evals, descent_deadline);
                if best != old_bonus {
                    let mut cand = build.clone();
                    cand.gear.relic_bonus = best;
                    evals += 1;
                    let cand_out = self.eval(&cand);
                    let cand_rank = self.optimize_rank(&cand_out);
                    if self.policy_is_valid(&cand) && cand_rank > current_rank {
                        trace_steps.push(OptimizeStep {
                            domain: "addons".to_string(),
                            round: rounds,
                            slot: Slot::Relic.name().to_string(),
                            before_component: build.gear.component.get(&Slot::Relic).cloned(),
                            after_component: cand.gear.component.get(&Slot::Relic).cloned(),
                            before_augment: build.gear.augment.get(&Slot::Relic).cloned(),
                            after_augment: cand.gear.augment.get(&Slot::Relic).cloned(),
                            candidates_possible: 0,
                            before: self.optimize_observation(&current_out),
                            after: self.optimize_observation(&cand_out),
                            rank_reason: if matches!(self.cfg.objective, Objective::Survival(_)) {
                                "strict maximin no-heal TTW, then sustain-per-second, then RankKey tie"
                                    .to_string()
                            } else {
                                "strict DPS RankKey improvement".to_string()
                            },
                        });
                        build = cand;
                        current_rank = cand_rank;
                        current_out = cand_out;
                        changed = true;
                    }
                }
            }
            rounds += 1;
            if !changed {
                break;
            }
        }
        evals += addon_evals.load(std::sync::atomic::Ordering::Relaxed);
        // Net changes vs the spec (across all descent rounds).
        let mut changes: Vec<AddonChange> = Vec::new();
        for slot in SLOTS.iter().copied() {
            if spec.gear.augment.get(&slot).cloned() != build.gear.augment.get(&slot).cloned() {
                changes.push(AddonChange {
                    slot,
                    kind: AddonKind::Augment,
                    before: spec.gear.augment.get(&slot).cloned(),
                    after: build.gear.augment.get(&slot).cloned(),
                    restored_dps: f32::NAN,
                    final_dps: f32::NAN,
                });
            }
            if spec.gear.component.get(&slot).cloned() != build.gear.component.get(&slot).cloned() {
                changes.push(AddonChange {
                    slot,
                    kind: AddonKind::Component,
                    before: spec.gear.component.get(&slot).cloned(),
                    after: build.gear.component.get(&slot).cloned(),
                    restored_dps: f32::NAN,
                    final_dps: f32::NAN,
                });
            }
        }
        if !self.cfg.optimize_replacements_only && spec.gear.relic_bonus != build.gear.relic_bonus {
            changes.push(AddonChange {
                slot: Slot::Relic,
                kind: AddonKind::RelicBonus,
                before: spec.gear.relic_bonus.clone(),
                after: build.gear.relic_bonus.clone(),
                restored_dps: f32::NAN,
                final_dps: f32::NAN,
            });
        }
        // The returned build is also an application artifact. Remove stale
        // imported seeds before the final evaluation so callers cannot save a
        // candidate whose gear and roll records disagree.
        build = self.normalize_imported_rolls(&build);
        evals += 1;
        let final_out = self.eval(&build);
        let final_dps = final_out.result.dps_total();
        let final_observation = self.optimize_observation(&final_out);
        if self.cfg.optimize_replacements_only && !has_addon_replacement(&spec, &build) {
            return SearchOutcome {
                builds: Vec::new(),
                ensemble_scores: Vec::new(),
                survival_scores: Vec::new(),
                evals,
                elapsed: start.elapsed(),
                first_feasible: None,
                feasible_restarts: 0,
                cache_hits: self.ev.cache.stats().total_hits(),
                cache_stats: self.ev.cache.stats(),
                work: self.ev.cache.work_snapshot(),
                slot_runner_ups: Vec::new(),
                alns_stats: None,
                archive: Vec::new(),
                optimize: None,
                rejection: Some(
                    "optimize found no replacement of an existing component or augment".to_string(),
                ),
                policy_report: self.policy_report(&build),
                found_at: Default::default(),
                candidate_provenance: Default::default(),
                candidate_builds: Default::default(),
                candidate_builds_aligned: Default::default(),
            };
        }
        let policy_report = self.policy_report(&build);
        if policy_report
            .as_ref()
            .is_some_and(|report| !report.feasible())
        {
            let reasons = policy_report
                .as_ref()
                .map(|report| {
                    report
                        .violations
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_else(|| "build policy rejected the optimize result".to_string());
            return SearchOutcome {
                builds: Vec::new(),
                ensemble_scores: Vec::new(),
                survival_scores: Vec::new(),
                evals,
                elapsed: start.elapsed(),
                first_feasible: None,
                feasible_restarts: 0,
                cache_hits: self.ev.cache.stats().total_hits(),
                cache_stats: self.ev.cache.stats(),
                work: self.ev.cache.work_snapshot(),
                slot_runner_ups: Vec::new(),
                alns_stats: None,
                archive: Vec::new(),
                optimize: None,
                rejection: Some(reasons),
                policy_report,
                found_at: Default::default(),
                candidate_provenance: Default::default(),
                candidate_builds: Default::default(),
                candidate_builds_aligned: Default::default(),
            };
        }
        if debug {
            eprintln!(
                "[search] optimize: {} descent rounds, {} changes, dps {:.0} -> {:.0}",
                rounds,
                changes.len(),
                baseline_dps,
                final_dps
            );
        }
        // Marginal score of every change: the final build with that one
        // change reverted (one eval per change, skipped past the deadline).
        let mut marginal = build.clone();
        for change in &mut changes {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            match change.kind {
                AddonKind::Augment => {
                    marginal.gear.augment.remove(&change.slot);
                    if let Some(before) = &change.before {
                        marginal.gear.augment.insert(change.slot, before.clone());
                    }
                }
                AddonKind::Component => {
                    marginal.gear.component.remove(&change.slot);
                    if let Some(before) = &change.before {
                        marginal.gear.component.insert(change.slot, before.clone());
                    }
                }
                AddonKind::RelicBonus => marginal.gear.relic_bonus = change.before.clone(),
            }
            evals += 1;
            change.restored_dps = self.eval(&marginal).result.dps_total();
            change.final_dps = final_dps;
            match change.kind {
                AddonKind::Augment => {
                    marginal.gear.augment.remove(&change.slot);
                    if let Some(after) = &change.after {
                        marginal.gear.augment.insert(change.slot, after.clone());
                    }
                }
                AddonKind::Component => {
                    marginal.gear.component.remove(&change.slot);
                    if let Some(after) = &change.after {
                        marginal.gear.component.insert(change.slot, after.clone());
                    }
                }
                AddonKind::RelicBonus => marginal.gear.relic_bonus = change.after.clone(),
            }
        }
        let hash = final_out.hash;
        let out = EvalOutcome {
            status: EvaluationStatus::Valid,
            result: final_out.result.clone(),
            static_dps: final_out.static_dps,
            ensemble: final_out.ensemble,
            execution_aggregate: final_out.execution_aggregate,
            execution_floor_deficit: final_out.execution_floor_deficit,
            survival: final_out.survival.clone(),
            farm: final_out.farm,
            hash,
            lock_violations: Vec::new(),
        };
        let score = self.objective(&out);
        let report = self.constraint_report(&out);
        let feasible = report.feasible;
        let policy_report = self.policy_report(&build);
        let survival_scores = if matches!(self.cfg.objective, Objective::Survival(_)) {
            vec![final_out.survival.clone()]
        } else {
            Vec::new()
        };
        let cache_stats = self.ev.cache.stats();
        SearchOutcome {
            builds: vec![(score, build, out.result)],
            ensemble_scores: Vec::new(),
            survival_scores,
            evals,
            elapsed: start.elapsed(),
            first_feasible: feasible.then(|| start.elapsed()),
            feasible_restarts: u32::from(feasible),
            cache_hits: cache_stats.total_hits(),
            cache_stats,
            work: self.ev.cache.work_snapshot(),
            slot_runner_ups: Vec::new(),
            alns_stats: None,
            archive: Vec::new(),
            optimize: Some(OptimizeReport {
                baseline_dps,
                baseline_violations,
                final_dps,
                changes,
                unresolved_gear: unresolved,
                trace: OptimizeTrace {
                    baseline: baseline_observation,
                    final_state: final_observation,
                    steps: trace_steps,
                },
            }),
            rejection: None,
            policy_report,
            found_at: Default::default(),
            candidate_provenance: Default::default(),
            candidate_builds: Default::default(),
            candidate_builds_aligned: Default::default(),
        }
    }

    /// Optimize-mode exact-equip init: plant the spec's exact gear (base
    /// items, affixes, addons, relic bonus) into the working build and
    /// verify every equipped base path resolves in the item db. A slot whose
    /// path does not resolve is reported and left unequipped (fail-closed at
    /// the report, never a silent guess). Skills, devotions, attributes, and
    /// mastery are planted by the caller from the spec.
    fn exact_equip_init(&mut self, build: &mut Build, items: &ItemDb) -> Vec<(Slot, String)> {
        let spec = self
            .cfg
            .initial_build
            .clone()
            .expect("optimize mode requires SearchConfig::initial_build (the spec build)");
        build.gear = spec.gear.clone();
        let mut unresolved = Vec::new();
        for (slot, path) in build.gear.items.clone() {
            if self.ev.items.by_path.contains_key(&path) || items.by_path.contains_key(&path) {
                continue;
            }
            unresolved.push((slot, path));
            build.gear.items.remove(&slot);
            build.gear.augment.remove(&slot);
            build.gear.component.remove(&slot);
            build.gear.prefix.remove(&slot);
            build.gear.suffix.remove(&slot);
            build.gear.ascended.remove(&slot);
        }
        unresolved
    }

    /// Whether a slot's base item may not be mutated by the search: the
    /// optimize mode's exact-gear fix (every equipped slot of the spec
    /// build). Lock-bound slots are NOT fixed here — the tier-selection fix
    /// re-decides them from their fragment-filtered pools so a pinned tier
    /// can climb. The optimize mode still re-decides the addon layer, so
    /// the addon scans keep their own narrower guard.
    fn slot_gear_fixed(&self, build: &Build, slot: Slot) -> bool {
        if self.cfg.search_mode == SearchMode::Optimize
            && self.effective_policy().is_none()
            && build.gear.items.contains_key(&slot)
        {
            return true;
        }
        self.effective_policy().is_some_and(|policy| {
            policy.gear.base.get(&slot).is_some_and(|state| {
                !matches!(state, gd_model::build_policy::CompiledSlotBase::Free)
            })
        })
    }

    /// A frozen base item does not freeze its component or augment layer.
    /// Keep this check separate from the add-on checks so a policy can pin a
    /// base item and still search the two add-on layers independently.
    fn base_item_fixed(&self, build: &Build, slot: Slot) -> bool {
        self.slot_gear_fixed(build, slot)
    }

    fn clear_free_addons(&self, build: &mut Build, slot: Slot) {
        let policy = self.effective_policy();
        if !policy.is_some_and(|p| p.augments.frozen.contains_key(&slot)) {
            build.gear.augment.remove(&slot);
        }
        if !policy.is_some_and(|p| p.components.frozen.contains_key(&slot)) {
            build.gear.component.remove(&slot);
        }
    }

    fn owned_row_matches_locked_layers(
        &self,
        slot: Slot,
        row: &gd_model::inventory::OwnedItemInstance,
        build: &Build,
    ) -> bool {
        let Some(policy) = self.effective_policy() else {
            return true;
        };
        let matches =
            |actual: &str, expected: &Option<String>| expected.as_deref().unwrap_or("") == actual;
        if let Some(state) = policy.gear.base.get(&slot) {
            let expected = match state {
                gd_model::build_policy::CompiledSlotBase::Frozen(path) => path.as_deref(),
                gd_model::build_policy::CompiledSlotBase::Required(path) => Some(path.as_str()),
                gd_model::build_policy::CompiledSlotBase::Free => None,
            };
            if expected.is_some_and(|expected| expected != row.base_record) {
                return false;
            }
        }
        if policy
            .gear
            .prefix
            .get(&slot)
            .is_some_and(|expected| !matches(row.prefix_record.as_str(), expected))
            || policy
                .gear
                .suffix
                .get(&slot)
                .is_some_and(|expected| !matches(row.suffix_record.as_str(), expected))
            || policy
                .gear
                .ascended
                .get(&slot)
                .is_some_and(|expected| !matches(row.ascended_affix_record.as_str(), expected))
            || policy
                .components
                .frozen
                .get(&slot)
                .is_some_and(|expected| !matches(row.component_record.as_str(), expected))
            || policy
                .augments
                .frozen
                .get(&slot)
                .is_some_and(|expected| !matches(row.augment_record.as_str(), expected))
        {
            return false;
        }
        if slot == Slot::Relic
            && policy.gear.relic_bonus.as_ref().is_some_and(|expected| {
                expected.as_deref().unwrap_or("") != row.relic_completion_bonus_record
            })
        {
            return false;
        }
        // `build` is intentionally consulted for the currently equipped base
        // so an owned affix/addon pass cannot synthesize a row for another
        // base when that base is fixed by policy.
        build
            .gear
            .items
            .get(&slot)
            .is_none_or(|base| *base == row.base_record)
    }

    fn apply_owned_row(
        build: &mut Build,
        slot: Slot,
        row: &gd_model::inventory::OwnedItemInstance,
    ) {
        build.gear.items.insert(slot, row.base_record.clone());
        let set_layer = |target: &mut HashMap<Slot, String>, value: &str| {
            if value.is_empty() {
                target.remove(&slot);
            } else {
                target.insert(slot, value.to_string());
            }
        };
        set_layer(&mut build.gear.prefix, &row.prefix_record);
        set_layer(&mut build.gear.suffix, &row.suffix_record);
        set_layer(&mut build.gear.component, &row.component_record);
        set_layer(&mut build.gear.augment, &row.augment_record);
        set_layer(&mut build.gear.ascended, &row.ascended_affix_record);
        if slot == Slot::Relic {
            build.gear.relic_bonus = (!row.relic_completion_bonus_record.is_empty())
                .then(|| row.relic_completion_bonus_record.clone());
        }
        build.rolls.insert(
            slot.name().to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: row.item_seed,
                component_seed: row.component_seed,
                augment_seed: row.augment_seed,
                seed_rerolls: row.seed_rerolls,
                affix_rerolls: row.affix_rerolls,
            },
        );
    }

    fn pick_owned_rows(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        let SearchSource::Owned { items, .. } = &self.cfg.search_source else {
            return;
        };
        for slot in SLOTS {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let Some(base) = build.gear.items.get(&slot) else {
                continue;
            };
            let rows: Vec<_> = items
                .iter()
                .filter(|row| row.base_record == *base)
                .filter(|row| self.owned_row_matches_locked_layers(*slot, row, build))
                .cloned()
                .collect();
            if rows.is_empty() {
                self.record_pre_evaluation_rejection("owned_source_no_compatible_layer_row");
                continue;
            }
            let original = build.clone();
            let mut best = original.clone();
            let mut best_rank = self.rank(&self.eval(&best));
            for row in rows {
                let mut candidate = original.clone();
                Self::apply_owned_row(&mut candidate, *slot, &row);
                if !self.policy_is_valid(&candidate) {
                    continue;
                }
                *evals += 1;
                let rank = self.rank(&self.eval(&candidate));
                if rank > best_rank {
                    best_rank = rank;
                    best = candidate;
                }
            }
            *build = best;
        }
    }

    /// Resolve one complete owned physical row per equipped slot. Reuse the
    /// sidecar when it still agrees with the build so the addon and affix
    /// boundaries do not scan the same source twice. A gear mutation drops
    /// only its stale row, which makes the next boundary resolve that slot.
    fn ensure_owned_rows(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        if !matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
            return;
        }
        let complete = self.candidate_state.as_ref().is_some_and(|candidate| {
            candidate
                .with_mutated_build(build.clone())
                .ok()
                .is_some_and(|candidate| {
                    build
                        .gear
                        .items
                        .keys()
                        .all(|slot| candidate.owned_items.contains_key(slot))
                })
        });
        if complete {
            return;
        }
        self.pick_owned_rows(build, evals, deadline);
        self.candidate_state = self.candidate_for_build(build).ok().flatten();
    }

    /// The coordinate pipeline: restarts of three passes of
    /// skills -> devotions -> attributes -> gear beam -> set repair ->
    /// affixes -> spend. Kept verbatim (behind `--search-mode coordinate`)
    /// as a comparison baseline.
    fn run_coordinate(&mut self, items: &ItemDb) -> SearchOutcome {
        let pools = self.build_pools(items);
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        let start = Instant::now();
        let deadline = start + self.cfg.timeout;
        let mut evals = 0u64;
        let mut first_feasible: Option<Duration> = None;
        let mut feasible_restarts = 0u32;
        let top_n = self.cfg.top_n.max(1);
        // Distinct top builds across restarts, kept sorted by the full rank
        // tuple (capped flag first, then fitness) and trimmed to top_n.
        let mut top: Vec<TopEntry> = Vec::new();
        // The epsilon-dominance archive over the restart-final feasible
        // builds (insertion after every completed restart, i.e. the search
        // result pipeline's per-iteration hook).
        let mut found_at: std::collections::BTreeMap<u64, Duration> = Default::default();
        let mut archive: Option<crate::archive::Archive> =
            self.cfg.archive.as_ref().map(|config| {
                crate::archive::Archive::new_with_schema(config.clone(), self.cfg.frontier_schema)
            });

        let mut restart = 0u32;
        let debug = gd_evaluator::build::dbg_enabled();
        let policy_baseline = self.policy_baseline_seed();
        while Instant::now() < deadline && !self.out_of_budget() {
            let mut build = if restart == 0 {
                policy_baseline
                    .clone()
                    .unwrap_or_else(|| self.random_init(restart))
            } else {
                self.random_init(restart)
            };
            // Equip the gear locks into the fresh init (the beam's
            // locked-slot guards preserve them through every pass).
            self.force_equip_locks(&mut build, items);
            let pass_start = Instant::now();
            let init_evals0 = evals;
            // Iterated coordinate descent with restarts. Global phases
            // (skills, devotions, attributes) are cheap while the build has
            // no gear, and the expensive gear beam refolds everything anyway,
            // so they run first: each gear pass then works on an already
            // well-specified build instead of a stat-poor skeleton.
            self.initializer_active = self.telemetry_enabled;
            let gear_done = self.coordinate_passes(
                &mut build, &pools, items, &mut evals, deadline, debug, restart, pass_start, start,
            );
            self.initializer_active = false;
            if !gear_done {
                self.record_initializer_stop(
                    self.initializer_stop_reason(&pools, deadline),
                    evals - init_evals0,
                    pass_start.elapsed(),
                );
            }
            // Final full evaluation. A restart killed by the deadline before
            // its first gear pass is a stat-poor skeleton (no items at all),
            // not a build worth reporting.
            self.spend_remaining(&mut build);
            self.seed_policy(&mut build);
            if gear_done {
                let out = self.eval(&build);
                let r = self.rank(&out);
                let report = self.constraint_report(&out);
                let valid = self.validator_is_valid(&validator, &build);
                if report.feasible && valid && self.policy_is_valid(&build) {
                    self.record_initializer_first_feasible(out.hash);
                } else if !report.feasible {
                    self.record_initializer_failure(
                        "warm_constraint",
                        evals - init_evals0 + 1,
                        pass_start.elapsed(),
                    );
                } else if !valid {
                    self.record_initializer_failure(
                        "validator",
                        evals - init_evals0 + 1,
                        pass_start.elapsed(),
                    );
                } else if !self.policy_is_valid(&build) {
                    self.record_initializer_failure(
                        "policy",
                        evals - init_evals0 + 1,
                        pass_start.elapsed(),
                    );
                }
                if report.feasible && valid && self.policy_is_valid(&build) {
                    feasible_restarts += 1;
                    if first_feasible.is_none() {
                        first_feasible = Some(start.elapsed());
                    }
                } else {
                    // Record why the final failed the eligibility gate; this
                    // does not affect search decisions.
                    let gate = &mut self.restart_gate_rejections;
                    if !report.feasible {
                        gate.constraint_infeasible += 1;
                    } else if !valid {
                        gate.validator_invalid += 1;
                    } else {
                        gate.policy_invalid += 1;
                    }
                }
                if debug {
                    eprintln!(
                        "[search] restart {restart} final: dps {:.0}, pts {} sk / {} dev, took {:.1}s",
                        out.result.dps_total(),
                        out.result.skill_points,
                        out.result.devotion_points,
                        pass_start.elapsed().as_secs_f64()
                    );
                }
                if !valid || !self.policy_is_valid(&build) {
                    #[cfg(test)]
                    if archive.is_some() && report.feasible {
                        self.archive_gate_rejections += 1;
                    }
                    if debug {
                        let reasons: Vec<String> = self
                            .validator_validate(&validator, &build)
                            .iter()
                            .map(|v| format!("{:?}", v.code))
                            .collect();
                        let excl: Vec<String> = self
                            .ev
                            .trees
                            .iter()
                            .flat_map(|t| &t.skills)
                            .filter(|s| s.exclusive)
                            .map(|s| {
                                format!(
                                    "{}={}",
                                    s.path,
                                    build.skills.points.get(&s.path).copied().unwrap_or(0)
                                )
                            })
                            .collect();
                        eprintln!("[search] restart {restart} REJECTED: {reasons:?} excl {excl:?}");
                    }
                    restart += 1;
                    continue;
                }
                // Archive insertion is downstream of the shared build
                // validator. An infeasible candidate must never enter the
                // result archive, even when its constraint report is stale or
                // incomplete for a newly added legality rule.
                if let Some(a) = archive.as_mut()
                    && self.policy_is_valid(&build)
                {
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&build));
                    if let Ok(point) = self.archive_point(&build, &out) {
                        if self.insert_valid_archive_candidate(
                            &validator,
                            a,
                            hash,
                            build.clone(),
                            point,
                        ) && let Some(t0) = self.timing_start
                        {
                            found_at.insert(hash, t0.elapsed());
                        }
                    } else if self.cfg.frontier_schema.is_some() {
                        eprintln!("candidate rejected: frontier projection is unavailable");
                    }
                }
                if self.policy_is_valid(&build)
                    && !top
                        .iter()
                        .any(|(_, b, _, _, _, _, _, _)| builds_equal(b, &build))
                {
                    if let Some(t0) = self.timing_start {
                        let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&build));
                        found_at.entry(hash).or_insert_with(|| t0.elapsed());
                    }
                    // The build's gear is the last executed gear pass's
                    // output; its per-slot runner-up table is that same
                    // pass's retention.
                    let runner_ups = self.runner_ups.clone();
                    top.push((
                        r,
                        build,
                        out.result,
                        out.ensemble,
                        out.execution_aggregate,
                        out.execution_floor_deficit,
                        out.survival,
                        runner_ups,
                    ));
                    top.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap());
                    top.truncate(top_n);
                }
            }
            restart += 1;
        }

        let mut ensemble_scores = Vec::new();
        let mut survival_scores = Vec::new();
        let mut slot_runner_ups: Vec<Vec<SlotRunnerUps>> = Vec::new();
        let mut archive_entries: Vec<crate::archive::ArchiveEntry> =
            archive.map(|a| a.entries().to_vec()).unwrap_or_default();
        // Deterministic file order: dps descending, then canonical hash.
        archive_entries.sort_by(|a, b| {
            b.point
                .dps()
                .partial_cmp(&a.point.dps())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hash.cmp(&b.hash))
        });
        let builds: Vec<(f32, Build, BuildResult)> = top
            .into_iter()
            .map(
                |(
                    _,
                    b,
                    res,
                    ensemble,
                    execution_aggregate,
                    execution_floor_deficit,
                    survival,
                    runner_ups,
                )| {
                    let out = EvalOutcome {
                        status: EvaluationStatus::Valid,
                        result: res,
                        static_dps: None,
                        ensemble: ensemble.clone(),
                        execution_aggregate,
                        execution_floor_deficit,
                        survival: survival.clone(),
                        farm: None,
                        hash: Some(self.ev.build_hash(&b)),
                        lock_violations: self.lock_violations_for(&b.gear.items),
                    };
                    ensemble_scores.push(ensemble);
                    survival_scores.push(survival);
                    slot_runner_ups.push(runner_ups);
                    (self.objective(&out), b, out.result)
                },
            )
            .collect();
        let policy_report = builds
            .first()
            .and_then(|(_, build, _)| self.policy_report(build));
        SearchOutcome {
            builds,
            ensemble_scores,
            survival_scores,
            evals,
            elapsed: start.elapsed(),
            first_feasible,
            feasible_restarts,
            cache_hits: self.ev.cache.stats().total_hits(),
            cache_stats: self.ev.cache.stats(),
            work: self.ev.cache.work_snapshot(),
            slot_runner_ups,
            alns_stats: None,
            archive: archive_entries,
            optimize: None,
            rejection: None,
            policy_report,
            found_at,
            candidate_provenance: Default::default(),
            candidate_builds: Default::default(),
            candidate_builds_aligned: Default::default(),
        }
    }

    // ---------------------------------------------------------------------
    // ALNS — the whole-build destroy/repair loop with adaptive operator
    // selection. The six destroys use the exact skill and devotion components
    // plus constraint-driven and DPS-biased reconstructions.
    // ---------------------------------------------------------------------

    /// The initial destroy operator set.
    pub const DESTROY_OPERATORS: [&'static str; 6] = [
        "random_slots",
        "resist_deficit",
        "set_package",
        "skill_branch",
        "devotion_region",
        "components_augments",
    ];

    /// The repair pool: exact skill allocator, devotion layout search, the
    /// gear beam, set completion, the attribute allocator,
    /// constraint-first resistance completion, DPS-biased reconstruction,
    /// energy and button-burden repairs, joint attrs+gear oracle repair, and
    /// farmability-biased affix repair and target-cell bias for poor
    /// attainability.
    pub const REPAIR_OPERATORS: [&'static str; 11] = [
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

    pub const KERNEL_REPAIR_OPERATORS: [&'static str; 12] = [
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
        "kernel_gear",
    ];
    const KERNEL_ONLY_DESTROY_OPERATORS: [&'static str; 1] = ["random_slots"];
    const KERNEL_ONLY_REPAIR_OPERATORS: [&'static str; 1] = ["kernel_gear"];

    fn repair_operator_enabled(
        name: &str,
        gear: bool,
        skills: bool,
        devotions: bool,
        attributes: bool,
        farm_axis: bool,
    ) -> bool {
        match name {
            "constraint_first" | "set_completion" | "gear_beam" | "kernel_gear" => gear,
            "skills_exact" | "skills_greedy" | "energy" | "button_burden" => skills,
            "devotions" => devotions,
            "attributes" => attributes,
            "attrs_gear_joint" => gear && attributes,
            "farmability_repair" => gear && farm_axis,
            _ => false,
        }
    }

    /// Safety cap on ALNS iterations per restart (the wall-clock deadline
    /// normally ends the chain first; the cap keeps a cheap-instance chain
    /// from monopolizing the whole budget and starving restarts).
    const MAX_ALNS_ITERATIONS_PER_RESTART: u64 = 20_000;
    /// Eval budget of one `skills_greedy` call (a full-scale reconstruction
    /// is bounded so the operator stays a repair, not a restart).
    const GREEDY_EVAL_BUDGET: u64 = 3_000;
    /// Randomized top-K of the greedy's placement ranking.
    const GREEDY_TOP_K: usize = 3;

    /// The top-level loop. Per restart: one coordinate warm-up pass
    /// (skills -> devotions -> attributes -> gear -> set repair -> affixes)
    /// seeds a strong incumbent; the ALNS chain then destroys and repairs
    /// it until the deadline. The chain's best is reported like a coordinate
    /// restart's build; the per-operator measurement and weight evolution
    /// are returned in `SearchOutcome::alns_stats`.
    fn run_alns(&mut self, items: &ItemDb) -> SearchOutcome {
        let pools = self.build_pools(items);
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        let start = Instant::now();
        let deadline = start + self.cfg.timeout;
        let mut evals = 0u64;
        let mut first_feasible: Option<Duration> = None;
        let mut feasible_restarts = 0u32;
        let top_n = self.cfg.top_n.max(1);
        let mut top: Vec<TopEntry> = Vec::new();
        let debug = gd_evaluator::build::dbg_enabled();
        let joint_actions_enabled = self
            .cfg
            .kernel_repair
            .is_some_and(|config| config.joint_actions);
        // The composed/joint path has a stricter complete-build admission
        // boundary. Keep ordinary ALNS's established final gate unchanged.
        let strict_final_gates = self
            .cfg
            .kernel_repair
            .is_some_and(|config| !config.joint_actions);
        let destroy_operators: &[&'static str] = if self
            .cfg
            .kernel_repair
            .is_some_and(|config| config.study_kernel_only)
        {
            &Self::KERNEL_ONLY_DESTROY_OPERATORS
        } else {
            &Self::DESTROY_OPERATORS
        };
        let repair_operators: &[&'static str] = if self
            .cfg
            .kernel_repair
            .is_some_and(|config| config.study_kernel_only)
        {
            &Self::KERNEL_ONLY_REPAIR_OPERATORS
        } else if self.cfg.kernel_repair.is_some() {
            &Self::KERNEL_REPAIR_OPERATORS
        } else {
            &Self::REPAIR_OPERATORS
        };
        let mut global: AlnsStats = AlnsStats::new(destroy_operators, repair_operators);
        if self.cfg.kernel_repair.is_some() {
            global.kernel_repairs = Some(Default::default());
        }
        let mut kernel_hashes = BTreeSet::new();
        let mut joint_hashes = BTreeSet::new();
        let kernel_study_work_start = self.work_snapshot();
        // The oracle-usefulness block, accumulated across restarts and
        // installed into `global` before the outcome is returned.
        let mut oracle_block = crate::oracle::OracleTelemetry::default();
        // The epsilon-dominance archive over the restart-final feasible
        // builds (the same insertion hook the coordinate pipeline uses, so
        // the ALNS chain's finals are archived identically).
        let mut found_at: std::collections::BTreeMap<u64, Duration> = Default::default();
        let study_archive = self.cfg.kernel_repair.is_some()
            && self.cfg.diverse.is_none()
            && self.cfg.archive.is_none();
        let mut archive: Option<crate::archive::Archive> = self
            .cfg
            .archive
            .as_ref()
            .map(|config| {
                crate::archive::Archive::new_with_schema(config.clone(), self.cfg.frontier_schema)
            })
            .or_else(|| {
                study_archive.then(|| {
                    crate::archive::Archive::new_with_schema(
                        crate::archive::ArchiveConfig::default(),
                        self.cfg.frontier_schema,
                    )
                })
            });
        // The shared diverse archive (the chains' insertion hook; the
        // per-chain sink carries the repair parameters).
        let diverse: Option<std::sync::Arc<std::sync::Mutex<crate::diverse::SharedArchive>>> =
            self.cfg.diverse.as_ref().map(|d| d.shared.clone());
        let chain = self.cfg.diverse.as_ref().map(|d| d.chain).unwrap_or(0);
        let diverse_stop = self.cfg.diverse.as_ref().map(|d| d.stop.clone());
        let repair_interval = self
            .cfg
            .diverse
            .as_ref()
            .map(|d| d.repair_interval)
            .unwrap_or(0);

        let mut restart = 0u32;
        'restarts: while Instant::now() < deadline
            && !self.out_of_budget()
            && !self.out_of_budget()
            && self.cfg.kernel_repair.is_none_or(|config| {
                restart < config.max_restarts
                    && config.max_evaluator_requests.saturating_sub(
                        self.work_snapshot()
                            .full_evaluator_requests
                            .saturating_sub(kernel_study_work_start.full_evaluator_requests),
                    ) >= 2
            })
            && !diverse_stop
                .as_ref()
                .is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Acquire))
        {
            let pass_start = Instant::now();
            // Warm-start: restart 0 may seed from an injected build (the
            // injected incumbent) instead of a coordinate warm-up.
            // The injected build still passes spend/legalize and the full
            // constraint report on entry, so injection cannot bypass the
            // chain's constraints.
            let policy_baseline = self.policy_baseline_seed();
            let injected =
                restart == 0 && (self.cfg.initial_build.is_some() || policy_baseline.is_some());
            if injected {
                global.seeded_restarts += 1;
            }
            let mut initializer_evaluations: Option<u64> = None;
            let mut build = if let Some(seed) = self.cfg.initial_build.as_ref().filter(|_| injected)
            {
                if self.cfg.preserve_initial_build {
                    // Starts from the exact pristine baseline. The central
                    // validator preflights this build, so no spend or legalize
                    // step is allowed to change the warm-start identity.
                    seed.clone()
                } else {
                    let mut b = seed.clone();
                    // The spec JSON carries no level; the engine's own level
                    // is the source of truth for ordinary warm starts.
                    b.level = self.cfg.level;
                    self.seed_policy(&mut b);
                    self.spend_remaining(&mut b);
                    self.legalize_skills(&mut b);
                    self.legalize_devotions(&mut b);
                    self.seed_policy(&mut b);
                    b
                }
            } else if let Some(seed) = policy_baseline.filter(|_| injected) {
                let mut b = seed;
                b.level = self.cfg.level;
                self.seed_policy(&mut b);
                b
            } else {
                global.initializations_started += 1;
                self.random_init(restart)
            };
            if injected && let Some(seed) = self.cfg.initial_build.as_ref() {
                self.telemetry.lock().unwrap().warm_start_identity = Some(build == *seed);
            }
            // Equip the gear locks into the starting build (the
            // injected warm-start build too — the locks are the chain's own
            // constraint, not an inherited setting).
            if !injected || !self.cfg.preserve_initial_build {
                self.force_equip_locks(&mut build, items);
            }
            // Warm-up: the full coordinate restart (three passes). ALNS
            // refines from here; the incumbent tracking guarantees the chain
            // never reports worse than this pass. The init budget cap bounds
            // the warm-up: when it expires mid-pass, the partial build (its
            // leftover points spent) becomes the chain's starting incumbent
            // and the destroy/repair loop gets the remaining budget.
            if !injected {
                let init_evals0 = evals;
                let init_deadline = self
                    .cfg
                    .init_budget_seconds
                    .map(|cap| start + Duration::from_secs_f64(cap))
                    .unwrap_or(deadline);
                self.initializer_active = self.telemetry_enabled;
                let gear_done = self.coordinate_passes(
                    &mut build,
                    &pools,
                    items,
                    &mut evals,
                    init_deadline,
                    debug,
                    restart,
                    pass_start,
                    start,
                );
                self.initializer_active = false;
                if !gear_done {
                    self.record_initializer_stop(
                        self.initializer_stop_reason(&pools, init_deadline),
                        evals - init_evals0,
                        pass_start.elapsed(),
                    );
                }
                initializer_evaluations = Some(evals - init_evals0);
                global.initialization_runtime += pass_start.elapsed();
                if !gear_done && self.cfg.init_budget_seconds.is_none() {
                    break;
                }
                if gear_done {
                    global.initializations_completed += 1;
                } else {
                    self.spend_remaining(&mut build);
                }
            }
            if !injected || self.cfg.initial_build.is_none() || !self.cfg.preserve_initial_build {
                self.seed_policy(&mut build);
            }
            if self.cfg.preserve_initial_build {
                build = self.normalize_build_for_evaluation(&build);
            }
            let warm = self.eval(&build);
            let warm_feasible = self.constraint_report(&warm).feasible;
            if !warm_feasible {
                global.infeasible_initializations += 1;
            }
            let mut incumbent = build;
            let mut incumbent_f = self.fitness(&warm);
            let mut incumbent_objective = (self.action_observations_enabled
                && joint_actions_enabled)
                .then(|| self.objective(&warm));
            let mut best = incumbent.clone();
            let mut best_f = incumbent_f;
            if let Some(stats) = global.kernel_repairs.as_mut()
                && stats.initial_hash.is_none()
            {
                stats.initial_hash =
                    Some(warm.hash.unwrap_or_else(|| self.ev.build_hash(&incumbent)));
                stats.initial_score = Some(incumbent_f);
            }
            // The warm-up final is the chain's first incumbent —
            // archive it like every accepted state.
            let warm_complete = SLOTS
                .iter()
                .all(|slot| *slot == Slot::OffHand || incumbent.gear.items.contains_key(slot));
            let warm_valid = self.validator_is_valid(&validator, &incumbent);
            let warm_requirements = self.gear_requirements_met(&incumbent);
            let warm_loadout = gd_model::items::loadout_legal(self.ev.items, &incumbent.gear.items);
            let warm_policy_valid = self.policy_is_valid(&incumbent);
            if let Some(initializer_evals) = initializer_evaluations {
                let initializer_time = pass_start.elapsed();
                if !warm_feasible {
                    self.record_initializer_failure(
                        "constraint_infeasible",
                        initializer_evals + 1,
                        initializer_time,
                    );
                } else if !warm_policy_valid {
                    self.record_initializer_failure(
                        "policy",
                        initializer_evals + 1,
                        initializer_time,
                    );
                } else if !warm_valid {
                    self.record_initializer_failure(
                        "validator",
                        initializer_evals + 1,
                        initializer_time,
                    );
                } else {
                    self.record_initializer_first_feasible(warm.hash);
                }
            }
            if !warm_policy_valid {
                global.infeasible_initializations += 1;
                restart += 1;
                continue;
            }
            #[cfg(test)]
            if diverse.is_some() && warm_feasible && !warm_valid {
                self.archive_gate_rejections += 1;
            }
            if let Some(shared) = &diverse
                && warm_complete
                && warm_feasible
                && warm_valid
                && warm_requirements
                && warm_loadout
                && warm_policy_valid
            {
                let hash = warm.hash.unwrap_or_else(|| self.ev.build_hash(&incumbent));
                let Ok(point) = self.archive_point_for(&incumbent, &warm) else {
                    diverse_stop
                        .as_ref()
                        .expect("diverse archive has stop signal")
                        .store(true, std::sync::atomic::Ordering::Release);
                    break 'restarts;
                };
                if self
                    .submit_shared_candidate(
                        shared,
                        chain,
                        hash,
                        incumbent.clone(),
                        point,
                        self.confidence_supported_for_product(&incumbent, &warm.result),
                    )
                    .is_err()
                {
                    diverse_stop
                        .as_ref()
                        .expect("diverse archive has stop signal")
                        .store(true, std::sync::atomic::Ordering::Release);
                    break 'restarts;
                }
            }
            let mut ctl = AlnsController::new(
                self.cfg.seed ^ (restart as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
                incumbent_f,
                destroy_operators,
                repair_operators,
                debug,
            );
            if self.action_observations_enabled && joint_actions_enabled {
                ctl.enable_action_observations();
            }
            if let Some(selected) = &self.cfg.improve_subsystems {
                let has = |domain: gd_model::build_policy::Subsystem| selected.contains(&domain);
                let gear = has(gd_model::build_policy::Subsystem::Gear);
                let skills = has(gd_model::build_policy::Subsystem::Skills);
                let devotions = has(gd_model::build_policy::Subsystem::Devotions);
                let attributes = has(gd_model::build_policy::Subsystem::Attributes);
                let addons = has(gd_model::build_policy::Subsystem::Components)
                    || has(gd_model::build_policy::Subsystem::Augments);
                for &name in destroy_operators {
                    let enabled = match name {
                        "random_slots" | "resist_deficit" | "set_package" => gear,
                        "skill_branch" => skills,
                        "devotion_region" => devotions,
                        "components_augments" => addons,
                        _ => false,
                    };
                    ctl.set_operator_availability(name, enabled);
                }
                let farm_axis = self.cfg.frontier_schema.is_some_and(|schema| {
                    schema
                        .axes()
                        .iter()
                        .any(|axis| axis.metric == crate::archive::FrontierMetric::Farm)
                });
                for &name in repair_operators {
                    let enabled = Self::repair_operator_enabled(
                        name, gear, skills, devotions, attributes, farm_axis,
                    );
                    ctl.set_operator_availability(name, enabled);
                }
            }
            if debug {
                eprintln!(
                    "[alns] restart {restart} {} fitness {incumbent_f:.2}, evals {evals}",
                    if injected {
                        "warm-start seeded incumbent"
                    } else {
                        "warm-up"
                    }
                );
            }
            let search_start = Instant::now();
            while Instant::now() < deadline
                && !self.out_of_budget()
                && self.cfg.kernel_repair.is_none_or(|config| {
                    ctl.stats().iterations < config.max_iterations
                        && config.max_evaluator_requests.saturating_sub(
                            self.work_snapshot()
                                .full_evaluator_requests
                                .saturating_sub(kernel_study_work_start.full_evaluator_requests),
                        ) >= 2
                        && (!joint_actions_enabled
                            || config.max_allocator_probes.saturating_sub(
                                self.work_snapshot()
                                    .allocator_probes
                                    .saturating_sub(kernel_study_work_start.allocator_probes),
                            ) > 0)
                })
                && ctl.stats().iterations < Self::MAX_ALNS_ITERATIONS_PER_RESTART
                && !diverse_stop
                    .as_ref()
                    .is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Acquire))
            {
                let controller_start = Instant::now();
                let (di, ri, selected_action, joint_scopes) = if joint_actions_enabled {
                    let config = self
                        .cfg
                        .kernel_repair
                        .expect("joint actions require config");
                    let (mut report, scopes) = self.joint_action_report(&incumbent, &pools, config);
                    // The existing deterministic kernel-only study switch is
                    // also useful when proving the joint dispatch boundary:
                    // retain only its canonical random-slots/kernel action.
                    // Ordinary joint runs leave the complete applicable
                    // matrix intact.
                    if config.study_kernel_only {
                        report.applicable.retain(|action| {
                            action.destroy == crate::alns::DestroyKind::RandomSlots
                                && action.repair == crate::alns::RepairKind::KernelGear
                        });
                    }
                    for row in report.all_rows() {
                        ctl.joint_action_telemetry_mut()
                            .record_applicability(row.action, row.reason);
                    }
                    let selector = config.joint_selector.unwrap_or(match config.selector {
                        crate::alns::KernelSelector::Uniform => {
                            crate::alns::JointActionSelector::Uniform
                        }
                        crate::alns::KernelSelector::Adaptive
                        | crate::alns::KernelSelector::RoundRobin => {
                            crate::alns::JointActionSelector::Adaptive
                        }
                    });
                    let action = match ctl.choose_joint_action(selector, &report.applicable) {
                        Ok(action) => action,
                        Err(crate::alns::JointActionSelectionError::EmptyApplicableSet) => break,
                    };
                    let di = crate::alns::DestroyKind::ALL
                        .iter()
                        .position(|candidate| *candidate == action.destroy)
                        .expect("joint action destroy is in the stable matrix");
                    let ri = crate::alns::RepairKind::EXISTING
                        .iter()
                        .position(|candidate| *candidate == action.repair)
                        .unwrap_or_else(|| {
                            (action.repair == crate::alns::RepairKind::KernelGear)
                                .then_some(repair_operators.len() - 1)
                                .expect("joint action repair is in the repair pool")
                        });
                    (di, ri, Some(action), scopes)
                } else {
                    let selector = self
                        .cfg
                        .kernel_repair
                        .map(|config| config.selector)
                        .unwrap_or(crate::alns::KernelSelector::Adaptive);
                    let (di, ri) = ctl.choose_pair(selector);
                    (di, ri, None, BTreeMap::new())
                };
                if joint_actions_enabled {
                    let config = self
                        .cfg
                        .kernel_repair
                        .expect("joint actions require config");
                    let repair_name = repair_operators[ri];
                    let kernel_selected = repair_name == "kernel_gear";
                    let before = self.work_snapshot();
                    let full_used = before
                        .full_evaluator_requests
                        .saturating_sub(kernel_study_work_start.full_evaluator_requests);
                    let probes_used = before
                        .allocator_probes
                        .saturating_sub(kernel_study_work_start.allocator_probes);
                    self.joint_work_cap = Some(JointWorkCap {
                        full_evaluator_limit: before.full_evaluator_requests.saturating_add(
                            config
                                .max_evaluator_requests
                                .saturating_sub(full_used)
                                .saturating_sub(u64::from(!kernel_selected)),
                        ),
                        allocator_probe_limit: before.allocator_probes.saturating_add(
                            config.max_allocator_probes.saturating_sub(probes_used),
                        ),
                    });
                    let budget = std::sync::Arc::new(JointWorkBudget::new(
                        self.joint_work_cap
                            .expect("joint cap installed")
                            .full_evaluator_limit
                            .saturating_sub(before.full_evaluator_requests),
                        self.joint_work_cap
                            .expect("joint cap installed")
                            .allocator_probe_limit
                            .saturating_sub(before.allocator_probes),
                    ));
                    // Reserve the mandatory final evaluator for non-kernel
                    // actions before any parallel/iterative specialist work.
                    // Kernel composition returns and reuses its own final
                    // evaluation when the candidate is unchanged.
                    if !kernel_selected {
                        let _ = budget.reserve_full();
                    }
                    self.joint_work_budget = Some(budget);
                }
                let repair_name = repair_operators[ri];
                let kernel_selected = repair_name == "kernel_gear";
                let attempt_before_hash = self
                    .action_observations_enabled
                    .then_some(selected_action)
                    .flatten()
                    .map(|_| self.ev.build_hash(&incumbent));
                let attempt_before_fitness = selected_action.map(|_| incumbent_f);
                let observe_action = self.action_observations_enabled && selected_action.is_some();
                let attempt_before_objective =
                    observe_action.then_some(incumbent_objective).flatten();
                let mut attempt_censor_reason = None;
                if kernel_selected && let Some(stats) = global.kernel_repairs.as_mut() {
                    stats.controller_wall_time += controller_start.elapsed();
                }
                // The action execution boundary starts after applicability,
                // selection, action-cap bookkeeping, and observation setup.
                // Controller work is intentionally excluded from action cost
                // attribution.
                let action_work_start = self.work_snapshot();
                let action_start = Instant::now();
                let kernel_mutation_start = kernel_selected.then(Instant::now);
                // The requirements-trap measurement (the per-class
                // failure table): whether the incumbent holds a joint
                // attrs+gear deadlock when the pair starts, and whether the
                // pair's candidate is still trapped afterwards.
                let trapped = self.requirements_trap(&incumbent, &pools);
                let mut cand = incumbent.clone();
                let d_start = Instant::now();
                let mutation_start = self.telemetry_enabled.then(Instant::now);
                let d_evals0 = evals;
                let kernel_scope = if kernel_selected {
                    let config = self.cfg.kernel_repair.expect("operator requires config");
                    selected_action
                        .and_then(|action| joint_scopes.get(&action.destroy).cloned())
                        .map(Ok)
                        .unwrap_or_else(|| self.kernel_gear_scope(&incumbent, di, config, None))
                } else {
                    self.apply_destroy(&mut cand, di);
                    Err(crate::alns::KernelRepairStatus::NonGearDestroyScope)
                };
                if let Some(start) = mutation_start {
                    self.record_stage_time("mutation", start.elapsed());
                }
                let legality_start = self.telemetry_enabled.then(Instant::now);
                // Destroy operators can remove mastery bars / supporting
                // constellations; legalize before any repair runs so the
                // candidate never carries gated points (the evaluator folds
                // them, inflating the score) or an illegal devotion layout.
                if !kernel_selected {
                    self.legalize_skills(&mut cand);
                    self.legalize_devotions(&mut cand);
                }
                let d_evals = evals - d_evals0;
                let d_runtime = d_start.elapsed();
                // Classify the trap the oracle is about to see with
                // the exact check (sets/skills/devotions folded), so a cheap
                // trigger caused only by skill-/devotion-granted attributes
                // counts as a false positive. Telemetry-only; the oracle
                // never sees the classification.
                let oracle_repair = repair_name == "attrs_gear_joint";
                let exact_trap = self.oracle_telemetry && oracle_repair && {
                    let budget = self
                        .cfg
                        .attribute_budget
                        .unwrap_or_else(|| charsheet::attribute_points_total(self.cfg.level));
                    !crate::oracle::exact_requirement_trap_items(
                        &self.ev,
                        self.cfg.level,
                        budget,
                        &cand,
                        &pools,
                    )
                    .is_empty()
                };
                let r_start = Instant::now();
                let r_evals0 = evals;
                let work_before = self.work_snapshot();
                let mut kernel_changed = Vec::new();
                let mut requested_free_signature = String::new();
                let mut kernel_repaired = false;
                let mut kernel_backend_wall_time = Duration::ZERO;
                let mut kernel_work = gd_evaluator::cache::WorkSnapshot::default();
                let mut specialized_repair_work = gd_evaluator::cache::WorkSnapshot::default();
                let mut specialized_repair_wall_time = Duration::ZERO;
                let mut kernel_solve_stage = crate::alns::ActionStageTelemetry::default();
                let mut attribute_repair_stage = crate::alns::ActionStageTelemetry::default();
                let mut skill_repair_stage = crate::alns::ActionStageTelemetry::default();
                let mut addon_repair_stage = crate::alns::ActionStageTelemetry::default();
                let mut specialized_repair_unattributed =
                    crate::alns::ActionStageTelemetry::default();
                let mut evaluator_stage = crate::alns::ActionStageTelemetry::default();
                let mut evaluator_timing = gd_evaluator::cache::TimingSnapshot::default();
                let mut composed_evaluation: Option<EvalOutcome> = None;
                let mut composed_stages = Vec::new();
                let oracle_result = if kernel_selected {
                    let stats = global
                        .kernel_repairs
                        .as_mut()
                        .expect("kernel stats enabled with operator");
                    stats.attempts += 1;
                    let pair = format!("{}x{repair_name}", destroy_operators[di]);
                    *stats.destroy_repair_attempts.entry(pair).or_default() += 1;
                    match kernel_scope {
                        Ok(scope) => {
                            let scope_signature = scope
                                .iter()
                                .map(|slot| slot.name())
                                .collect::<Vec<_>>()
                                .join("+");
                            requested_free_signature = scope_signature.clone();
                            let requested_signature = scope
                                .iter()
                                .map(|slot| slot.name())
                                .collect::<Vec<_>>()
                                .join("+");
                            *stats
                                .requested_free_slot_signatures
                                .entry(requested_signature)
                                .or_default() += 1;
                            match self.kernel_gear_repair(
                                &incumbent,
                                &scope,
                                &pools,
                                &validator,
                                {
                                    let mut bounded_config =
                                        self.cfg.kernel_repair.expect("operator requires config");
                                    let work = self.work_snapshot();
                                    let used = work.full_evaluator_requests.saturating_sub(
                                        kernel_study_work_start.full_evaluator_requests,
                                    );
                                    let probes = work
                                        .allocator_probes
                                        .saturating_sub(kernel_study_work_start.allocator_probes);
                                    bounded_config.max_evaluator_requests =
                                        bounded_config.max_evaluator_requests.saturating_sub(used);
                                    if joint_actions_enabled {
                                        bounded_config.max_evaluator_requests =
                                            bounded_config.max_evaluator_requests.min(
                                                bounded_config
                                                    .max_allocator_probes
                                                    .saturating_sub(probes),
                                            );
                                    }
                                    bounded_config
                                },
                                selected_action.map_or_else(
                                    || {
                                        crate::alns::NeighborhoodAction::new(
                                            crate::alns::DestroyKind::ALL[di],
                                            crate::alns::RepairKind::KernelGear,
                                        )
                                        .downstream_stages()
                                    },
                                    |action| action.downstream_stages(),
                                ),
                                &mut evals,
                                deadline,
                            ) {
                                Ok((
                                    build,
                                    changed,
                                    backend_wall_time,
                                    specialized_duration,
                                    kernel_stage_work,
                                    specialized_work,
                                    evaluation,
                                    stages,
                                )) => {
                                    cand = build;
                                    kernel_changed = changed;
                                    kernel_repaired = true;
                                    kernel_backend_wall_time = backend_wall_time;
                                    specialized_repair_wall_time = specialized_duration;
                                    stats.specialized_wall_time += specialized_duration;
                                    kernel_work = kernel_stage_work;
                                    specialized_repair_work = specialized_work;
                                    composed_evaluation = Some(evaluation);
                                    composed_stages = stages;
                                    let stage_trace = composed_stages
                                        .iter()
                                        .map(|stage| stage.name())
                                        .collect::<Vec<_>>()
                                        .join("+");
                                    *stats.stage_traces.entry(stage_trace).or_default() += 1;
                                    stats.repaired += 1;
                                    *stats
                                        .statuses
                                        .entry(crate::alns::KernelRepairStatus::Repaired)
                                        .or_default() += 1;
                                }
                                Err((status, work)) => {
                                    attempt_censor_reason = Some(status);
                                    kernel_backend_wall_time = work.backend_wall_time;
                                    specialized_repair_wall_time = work.specialized_wall_time;
                                    stats.specialized_wall_time += work.specialized_wall_time;
                                    kernel_work = work.kernel;
                                    specialized_repair_work = work.specialized;
                                    *stats.statuses.entry(status).or_default() += 1;
                                }
                            }
                        }
                        Err(status) => {
                            attempt_censor_reason = Some(status);
                            *stats.statuses.entry(status).or_default() += 1;
                        }
                    }
                    None
                } else {
                    self.apply_repair(
                        &mut cand,
                        ri,
                        &pools,
                        items,
                        &mut evals,
                        deadline,
                        observe_action.then_some(&mut addon_repair_stage),
                    )
                };
                let repair_work = self.work_snapshot().saturating_delta(work_before);
                // Kernel repair paths use the authoritative WorkMeter. The
                // legacy local counter remains the accounting source for
                // ordinary operators until those paths are migrated.
                let r_evals = if kernel_selected {
                    evals += repair_work.full_evaluator_requests;
                    repair_work.full_evaluator_requests
                } else {
                    evals - r_evals0
                };
                let r_runtime = r_start.elapsed();
                if observe_action {
                    if kernel_selected {
                        kernel_solve_stage = Self::action_stage_from_work(
                            kernel_work,
                            kernel_work.kernel_solve_requests,
                            kernel_backend_wall_time,
                        );
                        specialized_repair_unattributed = Self::action_stage_from_work(
                            specialized_repair_work,
                            u64::from(
                                specialized_repair_wall_time > Duration::ZERO
                                    || specialized_repair_work.allocator_probes > 0
                                    || specialized_repair_work.full_evaluator_requests > 0,
                            ),
                            specialized_repair_wall_time,
                        );
                    } else if repair_name == "attributes" {
                        attribute_repair_stage =
                            Self::action_stage_from_work(repair_work, 1, r_runtime);
                    } else if matches!(repair_name, "skills_exact" | "skills_greedy") {
                        skill_repair_stage =
                            Self::action_stage_from_work(repair_work, 1, r_runtime);
                    }
                }
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    if let Some(start) = kernel_mutation_start {
                        stats.mutation_wall_time += start.elapsed();
                    }
                    stats.kernel_wall_time += r_runtime;
                    stats.backend_wall_time += kernel_backend_wall_time;
                    stats.kernel_work.add_assign(kernel_work);
                    stats
                        .specialized_repair_work
                        .add_assign(specialized_repair_work);
                    if !kernel_changed.is_empty() {
                        *stats
                            .changed_slot_counts
                            .entry(kernel_changed.len())
                            .or_default() += 1;
                        let signature = kernel_changed
                            .iter()
                            .map(|slot| slot.name())
                            .collect::<Vec<_>>()
                            .join("+");
                        *stats
                            .changed_slot_signatures
                            .entry(signature.clone())
                            .or_default() += 1;
                    }
                }
                if kernel_selected && !kernel_repaired {
                    if let Some(stats) = global.kernel_repairs.as_mut() {
                        let total_work = repair_work;
                        stats.work.add_assign(total_work);
                        debug_assert_eq!(
                            total_work,
                            sum_kernel_work(
                                kernel_work,
                                specialized_repair_work,
                                gd_evaluator::cache::WorkSnapshot::default(),
                                gd_evaluator::cache::WorkSnapshot::default(),
                            ),
                            "failed kernel ALNS work stages must reconcile"
                        );
                    }
                    ctl.record(
                        di,
                        ri,
                        crate::alns::Outcome::Rejected,
                        d_evals,
                        r_evals,
                        d_runtime,
                        r_runtime,
                        trapped,
                        trapped,
                    );
                    if let Some(action) = selected_action {
                        let action_work = self.work_snapshot().saturating_delta(action_work_start);
                        let distinct =
                            cand != incumbent && joint_hashes.insert(self.ev.build_hash(&cand));
                        let row = ctl.joint_action_telemetry_mut().action_mut(action);
                        if cand == incumbent {
                            row.no_ops += 1;
                        } else {
                            row.failed_repairs += 1;
                        }
                        row.successful_repairs += u64::from(kernel_repaired);
                        row.distinct_candidates += u64::from(distinct);
                        // A duplicate is a successfully produced canonical
                        // candidate that was already observed.  Kernel
                        // failures and unchanged proposals have their own
                        // outcome counters and must not inflate duplicates.
                        row.duplicate_proposals += u64::from(cand != incumbent && !distinct);
                        row.kernel_solves += action_work.kernel_solve_requests;
                        row.specialized_repairs += action_work.kernel_repair_requests;
                        row.evaluator_requests += action_work.full_evaluator_requests;
                        row.allocator_probes += action_work.allocator_probes;
                        row.work_units += Self::joint_action_work_units(action_work);
                        row.wall_time += action_start.elapsed();
                        ctl.record_joint_action(action, crate::alns::Outcome::Rejected);
                        if let (Some(before_hash), Some(before_fitness), Some(before_objective)) = (
                            attempt_before_hash,
                            attempt_before_fitness,
                            attempt_before_objective,
                        ) {
                            ctl.joint_action_telemetry_mut().record_attempt_observation(
                                crate::alns::ActionAttemptObservation {
                                    action_id: action.stable_id(),
                                    outcome: crate::alns::ActionAttemptOutcome::Rejected,
                                    censor_reason: attempt_censor_reason,
                                    before_hash,
                                    after_hash: None,
                                    before_fitness,
                                    after_fitness: None,
                                    fitness_delta: None,
                                    before_objective,
                                    after_objective: None,
                                    objective_delta: None,
                                    work: action_work,
                                    wall_time: action_start.elapsed(),
                                    distinct_candidate: distinct,
                                    improving: false,
                                    accepted: false,
                                    stages: Self::action_stage_breakdown(
                                        kernel_solve_stage,
                                        attribute_repair_stage,
                                        skill_repair_stage,
                                        addon_repair_stage,
                                        specialized_repair_unattributed,
                                        evaluator_stage,
                                        evaluator_timing,
                                        crate::alns::ActionArchiveTelemetry::default(),
                                        u64::from(cand != incumbent && !distinct),
                                        action_start.elapsed(),
                                    ),
                                },
                            );
                        }
                    }
                    self.joint_work_cap = None;
                    self.joint_work_budget = None;
                    ctl.iteration();
                    continue;
                }
                if kernel_selected {
                    debug_assert_eq!(
                        repair_work,
                        sum_kernel_work(
                            kernel_work,
                            specialized_repair_work,
                            gd_evaluator::cache::WorkSnapshot::default(),
                            gd_evaluator::cache::WorkSnapshot::default(),
                        ),
                        "kernel repair work must reconcile before finalization"
                    );
                }
                if let Some(start) = legality_start {
                    self.record_stage_time("legality_repair", start.elapsed());
                }
                let still = self.requirements_trap(&cand, &pools);
                // The leftover-placement agree-rate measurement — the
                // exact attribute allocator's refinement on the oracle's own
                // state vs the frontier's 3-variant sample. Runs on the
                // pre-spend candidate (the state the coordinate pipeline's
                // refinement would see); its evaluations are tallied
                // separately so the run's `evals` stays trajectory-faithful.
                let mut oracle_agree = None;
                let finalization_work_before = self.work_snapshot();
                let finalization_start = kernel_selected.then(Instant::now);
                let pre_finalization_candidate = cand.clone();
                if self.oracle_telemetry
                    && let Some(result) = oracle_result
                    && result.used_leftover_sample
                {
                    let m_start = Instant::now();
                    let mut m_evals = 0u64;
                    let refined = self.attribute_allocator().allocate(&cand, &mut m_evals);
                    oracle_block.measurement_runtime += m_start.elapsed();
                    oracle_agree = Some(refined.attributes == cand.attributes);
                }
                // The composed kernel already returns the authoritative
                // candidate evaluation. Keeping that exact candidate avoids
                // a second full evaluation after the joint cap is consumed;
                // specialist legacy actions retain the ordinary final
                // spend/fill step.
                if !(joint_actions_enabled && kernel_selected) {
                    self.spend_remaining(&mut cand);
                }
                if self.cfg.preserve_initial_build {
                    cand = self.normalize_build_for_evaluation(&cand);
                }
                let finalization_work = self
                    .work_snapshot()
                    .saturating_delta(finalization_work_before);
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected)
                    && let Some(start) = finalization_start
                {
                    stats.finalization_wall_time += start.elapsed();
                }
                let final_work_before = self.work_snapshot();
                let cheap_gate_start = Instant::now();
                let complete = SLOTS
                    .iter()
                    .all(|slot| *slot == Slot::OffHand || cand.gear.items.contains_key(slot));
                let cheap_validator = self.validator_is_valid(&validator, &cand);
                let cheap_policy = self.policy_is_valid(&cand);
                let cheap_requirements = self.gear_requirements_met(&cand);
                let cheap_loadout = gd_model::items::loadout_legal(self.ev.items, &cand.gear.items);
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    stats.cheap_gate_wall_time += cheap_gate_start.elapsed();
                }
                let reused_composed_evaluation =
                    kernel_selected && cand == pre_finalization_candidate;
                let evaluator_work_start = observe_action.then(|| self.work_snapshot());
                let evaluator_timing_start =
                    observe_action.then(|| self.ev.cache.timing_snapshot());
                let eval_start = (self.telemetry_enabled || observe_action).then(Instant::now);
                let out = if reused_composed_evaluation {
                    composed_evaluation
                        .take()
                        .expect("composed repair must carry its final evaluation")
                } else {
                    self.eval(&cand)
                };
                if observe_action {
                    let evaluator_work = evaluator_work_start
                        .expect("action evaluator boundary snapshot")
                        .saturating_delta(self.work_snapshot());
                    evaluator_timing = self.ev.cache.timing_snapshot().saturating_delta(
                        evaluator_timing_start.expect("action evaluator timing boundary snapshot"),
                    );
                    let wall_time = eval_start.map_or(Duration::ZERO, |start| start.elapsed());
                    evaluator_stage = Self::action_stage_from_work(
                        evaluator_work,
                        u64::from(
                            evaluator_work.full_evaluator_requests > 0
                                || evaluator_work.fast_evaluator_requests > 0,
                        ),
                        wall_time,
                    );
                }
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    if reused_composed_evaluation {
                        stats.evaluation_reuses += 1;
                    } else {
                        stats.evaluated += 1;
                        stats.evaluator_wall_time +=
                            eval_start.map_or(Duration::ZERO, |start| start.elapsed());
                    }
                }
                global.candidates_generated += 1;
                let candidate_feasible = self.constraint_report(&out).feasible;
                if !candidate_feasible {
                    global.infeasible_candidates += 1;
                }
                let f = self.fitness(&out);
                let candidate_objective = observe_action.then(|| self.objective(&out));
                let delta = f - incumbent_f;
                // A repaired candidate is eligible for ALNS acceptance only
                // after the complete authoritative gate set passes.  The
                // evaluator-derived constraint report is the final gate;
                // infeasible candidates must never become incumbents even if
                // their unconstrained score is higher.
                let candidate_valid = if kernel_selected {
                    complete && cheap_validator && cheap_requirements && cheap_loadout
                } else if joint_actions_enabled {
                    // Existing non-kernel repairs keep their ordinary
                    // validator boundary when dispatched as a typed action.
                    cheap_validator
                } else {
                    false
                };
                let candidate_policy_valid = cheap_policy;
                let accepted = if kernel_selected || joint_actions_enabled {
                    candidate_feasible
                        && candidate_valid
                        && candidate_policy_valid
                        && ctl.accept(delta)
                } else {
                    candidate_policy_valid && ctl.accept(delta)
                };
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected)
                    && candidate_feasible
                    && candidate_valid
                    && candidate_policy_valid
                {
                    let hash_start = Instant::now();
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&cand));
                    stats.hash_wall_time += hash_start.elapsed();
                    if kernel_hashes.insert(hash) {
                        stats.unique_repaired += 1;
                    } else {
                        stats.duplicate_repaired += 1;
                    }
                }
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    let final_work = self.work_snapshot().saturating_delta(final_work_before);
                    stats.finalization_work.add_assign(finalization_work);
                    stats.final_evaluation_work.add_assign(final_work);
                    let total_work = self.work_snapshot().saturating_delta(work_before);
                    stats.work.add_assign(total_work);
                    debug_assert_eq!(
                        total_work,
                        sum_kernel_work(
                            kernel_work,
                            specialized_repair_work,
                            finalization_work,
                            final_work,
                        ),
                        "kernel ALNS work stages must reconcile"
                    );
                }
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    if accepted {
                        stats.accepted += 1;
                    }
                    if delta > 0.0 {
                        stats.improving += 1;
                    }
                    if accepted && f > best_f {
                        stats.new_best += 1;
                        stats.chain_best_events.push((
                            ctl.stats().iterations + 1,
                            start.elapsed(),
                            f,
                        ));
                    }
                    // A crossing is an accepted multi-slot transition.
                    // A study witness additionally requires exact slot/item
                    // assignments and all named downstream stages; quality
                    // movement is reported separately.
                    let witness_matches = self
                        .cfg
                        .kernel_repair
                        .and_then(|config| config.witness)
                        .is_none_or(|predicate| {
                            predicate.expected_slots.iter().all(|(slot, item)| {
                                cand.gear.items.get(slot).is_some_and(|path| path == item)
                            }) && predicate
                                .required_stages
                                .iter()
                                .all(|stage| composed_stages.contains(stage))
                        });
                    let minimum_crossing_changes = self
                        .cfg
                        .kernel_repair
                        .and_then(|config| config.witness)
                        .map_or(2, |predicate| predicate.expected_slots.len().max(1));
                    if accepted
                        && kernel_changed.len() >= minimum_crossing_changes
                        && witness_matches
                    {
                        let signature = kernel_changed
                            .iter()
                            .map(|slot| slot.name())
                            .collect::<Vec<_>>()
                            .join("+");
                        let event = (
                            ctl.stats().iterations + 1,
                            requested_free_signature.clone(),
                            signature,
                        );
                        if stats
                            .first_cross_event
                            .as_ref()
                            .is_none_or(|old| event.0 < old.0)
                        {
                            stats.first_cross_event = Some(event);
                        }
                    }
                }
                if self.oracle_telemetry
                    && let Some(result) = oracle_result
                {
                    oracle_block.record(crate::oracle::OracleObservation {
                        triggered: result.triggered,
                        true_trap: exact_trap,
                        trap_closed: result.triggered && !still,
                        accepted,
                        gain: delta,
                        runtime: r_runtime,
                        used_leftover_sample: result.used_leftover_sample,
                        leftover_agreed: oracle_agree,
                    });
                }
                // Archive more states — every accepted incumbent and
                // every operator-produced candidate whose cheap signature
                // lands in an epsilon-cell no archive entry occupies (the
                // gate is exact for "new full cell": a full-cell match
                // implies a matching cheap projection). The archive itself
                // enforces the bounds and the epsilon-dominance filter, so
                // dominated inserts are rejected here.
                let mut action_archive = crate::alns::ActionArchiveTelemetry::default();
                let measure_archive = self.telemetry_enabled && kernel_selected || observe_action;
                if let Some(shared) = &diverse
                    && candidate_feasible
                {
                    // Joint actions use their complete authoritative gate.
                    // Ordinary diverse ALNS keeps its established validator
                    // gate and rejection telemetry.
                    let archive_candidate_valid = if joint_actions_enabled {
                        candidate_valid && candidate_policy_valid
                    } else {
                        let valid = self.validator_is_valid(&validator, &cand);
                        #[cfg(test)]
                        if !valid {
                            self.archive_gate_rejections += 1;
                        }
                        valid && self.policy_is_valid(&cand)
                    };
                    if archive_candidate_valid {
                        let cheap = match self.archive_point_cheap(&cand, &out) {
                            Ok(point) => Some(point),
                            Err(error) => {
                                eprintln!("candidate rejected by frontier projection: {error}");
                                None
                            }
                        };
                        let projection_occupied = {
                            let s = shared.lock().unwrap();
                            !accepted
                                && cheap
                                    .as_ref()
                                    .is_some_and(|point| s.contains_projection(point))
                        };
                        if projection_occupied {
                            global.projection_skips += 1;
                        } else {
                            let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&cand));
                            let Ok(point) = self.archive_point_for(&cand, &out) else {
                                diverse_stop
                                    .as_ref()
                                    .expect("diverse archive has stop signal")
                                    .store(true, std::sync::atomic::Ordering::Release);
                                break 'restarts;
                            };
                            let frontier_cell = format!("{:?}", point.values);
                            let insertion = if measure_archive {
                                self.submit_shared_candidate_timed(
                                    shared,
                                    chain,
                                    hash,
                                    cand.clone(),
                                    point,
                                    self.confidence_supported_for_product(&cand, &out.result),
                                )
                                .map(|(result, wall_time)| {
                                    action_archive.wall_time = wall_time;
                                    result
                                })
                            } else {
                                self.submit_shared_candidate(
                                    shared,
                                    chain,
                                    hash,
                                    cand.clone(),
                                    point,
                                    self.confidence_supported_for_product(&cand, &out.result),
                                )
                            };
                            action_archive.attempts += 1;
                            match insertion {
                                Ok(crate::diverse::InsertResult::Accepted)
                                | Ok(crate::diverse::InsertResult::AcceptedEvicted) => {
                                    action_archive.accepted += 1;
                                }
                                Ok(crate::diverse::InsertResult::Rejected) | Err(_) => {
                                    action_archive.rejected += 1;
                                }
                            }
                            if kernel_selected
                                && matches!(
                                    insertion,
                                    Ok(crate::diverse::InsertResult::Accepted)
                                        | Ok(crate::diverse::InsertResult::AcceptedEvicted)
                                )
                            {
                                let stats = global
                                    .kernel_repairs
                                    .as_mut()
                                    .expect("kernel stats enabled");
                                stats.archive_insertions += 1;
                                stats.frontier_hashes.insert(hash);
                                stats.frontier_cells.insert(frontier_cell);
                            }
                            if insertion.is_err() {
                                diverse_stop
                                    .as_ref()
                                    .expect("diverse archive has stop signal")
                                    .store(true, std::sync::atomic::Ordering::Release);
                                break 'restarts;
                            }
                        }
                    }
                } else if let Some(local_archive) = archive.as_mut()
                    && candidate_feasible
                    && candidate_valid
                    && candidate_policy_valid
                {
                    // A study without a shared sink still owns a real
                    // epsilon-Pareto archive. This keeps front telemetry
                    // comparable across seeds without changing acceptance.
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&cand));
                    if let Ok(point) = self.archive_point(&cand, &out) {
                        let frontier_cell = format!("{:?}", point.values);
                        action_archive.attempts += 1;
                        let (inserted, wall_time) = self.insert_valid_archive_candidate_timed(
                            &validator,
                            local_archive,
                            hash,
                            cand.clone(),
                            point,
                            measure_archive,
                        );
                        action_archive.wall_time = wall_time;
                        if inserted {
                            action_archive.accepted += 1;
                            if let Some(stats) = global.kernel_repairs.as_mut() {
                                stats.archive_insertions += 1;
                                stats.frontier_hashes.insert(hash);
                                stats.frontier_cells.insert(frontier_cell);
                            }
                        } else {
                            action_archive.rejected += 1;
                        }
                    }
                }
                if let Some(stats) = global.kernel_repairs.as_mut().filter(|_| kernel_selected) {
                    stats.archive_wall_time += action_archive.wall_time;
                }
                let unchanged = builds_equal(&cand, &incumbent);
                let outcome = if unchanged || !accepted {
                    crate::alns::Outcome::Rejected
                } else if f > best_f {
                    crate::alns::Outcome::NewBest
                } else if f > incumbent_f {
                    crate::alns::Outcome::Improved
                } else {
                    crate::alns::Outcome::Accepted
                };
                if let Some(action) = selected_action {
                    let action_work = self.work_snapshot().saturating_delta(action_work_start);
                    let action_elapsed = action_start.elapsed();
                    let produced = !unchanged
                        && candidate_feasible
                        && candidate_valid
                        && candidate_policy_valid;
                    let distinct = produced && joint_hashes.insert(self.ev.build_hash(&cand));
                    let row = ctl.joint_action_telemetry_mut().action_mut(action);
                    if unchanged {
                        row.no_ops += 1;
                    } else if !candidate_feasible || !candidate_valid || !candidate_policy_valid {
                        row.failed_repairs += 1;
                    }
                    row.successful_repairs += u64::from(produced);
                    row.distinct_candidates += u64::from(distinct);
                    row.duplicate_proposals += u64::from(produced && !distinct);
                    row.kernel_solves += action_work.kernel_solve_requests;
                    row.specialized_repairs += action_work.kernel_repair_requests;
                    row.evaluator_requests += action_work.full_evaluator_requests;
                    row.allocator_probes += action_work.allocator_probes;
                    row.work_units += Self::joint_action_work_units(action_work);
                    row.wall_time += action_elapsed;
                    ctl.record_joint_action(action, outcome);
                    if let (Some(before_hash), Some(before_fitness), Some(before_objective)) = (
                        attempt_before_hash,
                        attempt_before_fitness,
                        attempt_before_objective,
                    ) {
                        let attempt_outcome = match outcome {
                            crate::alns::Outcome::Rejected => {
                                crate::alns::ActionAttemptOutcome::Rejected
                            }
                            crate::alns::Outcome::Accepted => {
                                crate::alns::ActionAttemptOutcome::Accepted
                            }
                            crate::alns::Outcome::Improved => {
                                crate::alns::ActionAttemptOutcome::Improved
                            }
                            crate::alns::Outcome::NewBest => {
                                crate::alns::ActionAttemptOutcome::NewBest
                            }
                        };
                        ctl.joint_action_telemetry_mut().record_attempt_observation(
                            crate::alns::ActionAttemptObservation {
                                action_id: action.stable_id(),
                                outcome: attempt_outcome,
                                censor_reason: attempt_censor_reason,
                                before_hash,
                                after_hash: Some(self.ev.build_hash(&cand)),
                                before_fitness,
                                after_fitness: Some(f),
                                fitness_delta: Some(delta),
                                before_objective,
                                after_objective: candidate_objective,
                                objective_delta: candidate_objective
                                    .map(|objective| objective - before_objective),
                                work: action_work,
                                wall_time: action_elapsed,
                                distinct_candidate: distinct,
                                improving: delta > 0.0,
                                accepted,
                                stages: Self::action_stage_breakdown(
                                    kernel_solve_stage,
                                    attribute_repair_stage,
                                    skill_repair_stage,
                                    addon_repair_stage,
                                    specialized_repair_unattributed,
                                    evaluator_stage,
                                    evaluator_timing,
                                    action_archive,
                                    u64::from(produced && !distinct),
                                    action_elapsed,
                                ),
                            },
                        );
                    }
                }
                self.joint_work_cap = None;
                self.joint_work_budget = None;
                ctl.record(
                    di, ri, outcome, d_evals, r_evals, d_runtime, r_runtime, trapped, still,
                );
                ctl.iteration();
                // Install the accepted candidate (including the chain best)
                // before a scheduled target repair. The repair is the final
                // incumbent transition of this iteration, so a successful
                // re-seed cannot be overwritten by the candidate it follows.
                let repair_due =
                    repair_interval > 0 && ctl.stats().iterations.is_multiple_of(repair_interval);
                if accepted && !unchanged {
                    incumbent_objective = candidate_objective;
                }
                Self::complete_alns_iteration(
                    accepted,
                    cand,
                    f,
                    &mut incumbent,
                    &mut incumbent_f,
                    &mut best,
                    &mut best_f,
                    |incumbent, incumbent_f| {
                        if repair_due {
                            if let Some(objective) = self.diverse_repair(
                                &mut ctl,
                                incumbent,
                                incumbent_f,
                                diverse.as_ref().expect("repair requires a sink"),
                                &mut evals,
                                deadline,
                                observe_action,
                            ) {
                                incumbent_objective = Some(objective);
                            }
                        }
                    },
                );
            }
            global.search_runtime += search_start.elapsed();
            ctl.finish_chain();
            if debug {
                eprintln!(
                    "[alns] restart {restart} best {best_f:.2} ({} iters, {:.1}s), evals {evals}",
                    ctl.stats().iterations,
                    pass_start.elapsed().as_secs_f64()
                );
            }
            // Report the chain's best: spend the remaining points (the skill
            // repairs already spend, but the reported build must satisfy the
            // coordinate report contract) and validate it. The defensive
            // legalize re-establishes the validator invariant no matter
            // which repair ran last.
            let skills_selected = self.cfg.improve_subsystems.as_ref().is_none_or(|selected| {
                selected.contains(&gd_model::build_policy::Subsystem::Skills)
            });
            if skills_selected {
                self.spend_remaining(&mut best);
            }
            self.legalize_skills(&mut best);
            self.legalize_devotions(&mut best);
            self.seed_policy(&mut best);
            if self.cfg.preserve_initial_build {
                best = self.normalize_build_for_evaluation(&best);
            }
            if let (Some(seed), Some(selected)) = (
                self.cfg.initial_build.as_ref(),
                self.cfg.improve_subsystems.as_ref(),
            ) {
                // Mastery classes and bar allocations are always frozen by
                // the subsystem policy, including when skills are selected.
                best.mastery = seed.mastery;
                if !selected.contains(&gd_model::build_policy::Subsystem::Skills) {
                    best.skills = seed.skills.clone();
                }
                if !selected.contains(&gd_model::build_policy::Subsystem::Attributes) {
                    best.attributes = seed.attributes;
                }
                if !selected.contains(&gd_model::build_policy::Subsystem::Devotions) {
                    best.devotions = seed.devotions.clone();
                }
            }
            if self
                .cfg
                .improve_subsystems
                .as_ref()
                .is_some_and(|selected| {
                    selected.contains(&gd_model::build_policy::Subsystem::Ascended)
                })
            {
                self.ascended_exact(&mut best, items, &mut evals, deadline);
            }
            let out = self.eval(&best);
            if let Some(stats) = global.kernel_repairs.as_mut() {
                let best_hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&best));
                stats.final_hash = Some(best_hash);
                stats.final_score = Some(best_f);
                stats.frontier_hashes.insert(best_hash);
                if stats.best_score.is_none_or(|previous| best_f > previous) {
                    stats.best_hash = Some(best_hash);
                    stats.best_score = Some(best_f);
                }
            }
            let r = self.rank(&out);
            let complete = SLOTS
                .iter()
                .all(|slot| *slot == Slot::OffHand || best.gear.items.contains_key(slot));
            let valid = self.validator_is_valid(&validator, &best);
            let requirements = self.gear_requirements_met(&best);
            let loadout = gd_model::items::loadout_legal(self.ev.items, &best.gear.items);
            let feasible = self.constraint_report(&out).feasible;
            let policy_valid = self.policy_is_valid(&best);
            // Restart finals cross the same authoritative admission boundary
            // as local joint candidates. The composed kernel's set-parity
            // gate is preserved before a candidate reaches this boundary;
            // evaluator constraint feasibility is the final report here.
            let final_gate = if strict_final_gates {
                complete && valid && requirements && loadout && feasible && policy_valid
            } else {
                feasible && valid && policy_valid
            };
            if final_gate {
                feasible_restarts += 1;
                if first_feasible.is_none() {
                    first_feasible = Some(start.elapsed());
                }
                // Archive insertion hook — every restart-final feasible
                // build is a candidate for the front (same hook as the
                // coordinate pipeline's). The diverse chains archive
                // their finals into the shared sink (the hash dedup makes
                // the already-inserted accepted states a no-op).
                if let Some(shared) = &diverse {
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&best));
                    let Ok(point) = self.archive_point_for(&best, &out) else {
                        diverse_stop
                            .as_ref()
                            .expect("diverse archive has stop signal")
                            .store(true, std::sync::atomic::Ordering::Release);
                        break 'restarts;
                    };
                    if self
                        .submit_shared_candidate(
                            shared,
                            chain,
                            hash,
                            best.clone(),
                            point,
                            self.confidence_supported_for_product(&best, &out.result),
                        )
                        .is_err()
                    {
                        diverse_stop
                            .as_ref()
                            .expect("diverse archive has stop signal")
                            .store(true, std::sync::atomic::Ordering::Release);
                        break 'restarts;
                    }
                } else if let Some(a) = archive.as_mut() {
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&best));
                    if let Ok(point) = self.archive_point(&best, &out) {
                        let frontier_cell = format!("{:?}", point.values);
                        let inserted = self.insert_valid_archive_candidate(
                            &validator,
                            a,
                            hash,
                            best.clone(),
                            point,
                        );
                        if inserted {
                            if let Some(stats) = global.kernel_repairs.as_mut() {
                                stats.archive_insertions += 1;
                                stats.frontier_hashes.insert(hash);
                                stats.frontier_cells.insert(frontier_cell);
                            }
                            if let Some(t0) = self.timing_start {
                                found_at.insert(hash, t0.elapsed());
                            }
                        }
                    } else if self.cfg.frontier_schema.is_some() {
                        eprintln!("candidate rejected: frontier projection is unavailable");
                    }
                }
            }
            if final_gate
                && !top
                    .iter()
                    .any(|(_, b, _, _, _, _, _, _)| builds_equal(b, &best))
            {
                if let Some(t0) = self.timing_start {
                    let hash = out.hash.unwrap_or_else(|| self.ev.build_hash(&best));
                    found_at.entry(hash).or_insert_with(|| t0.elapsed());
                }
                let runner_ups = self.runner_ups.clone();
                top.push((
                    r,
                    best,
                    out.result,
                    out.ensemble,
                    out.execution_aggregate,
                    out.execution_floor_deficit,
                    out.survival,
                    runner_ups,
                ));
                top.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap());
                top.truncate(top_n);
            } else {
                // Record why the final failed the eligibility gate; this does
                // not affect search decisions.
                let gate = &mut self.restart_gate_rejections;
                if (strict_final_gates && (!complete || !requirements || !loadout)) || !feasible {
                    gate.constraint_infeasible += 1;
                } else if !valid {
                    gate.validator_invalid += 1;
                } else {
                    gate.policy_invalid += 1;
                }
                if debug && !valid {
                    let reasons: Vec<String> = self
                        .validator_validate(&validator, &best)
                        .iter()
                        .map(|v| format!("{:?}", v.code))
                        .collect();
                    eprintln!(
                        "[alns] restart {restart} REJECTED by validator: {reasons:?} fitness {best_f:.2}"
                    );
                }
            }
            if joint_actions_enabled {
                let chain_telemetry = ctl.joint_action_telemetry().clone();
                if let Some(existing) = global.joint_actions.as_mut() {
                    existing
                        .merge(&chain_telemetry)
                        .expect("joint action telemetry rows must align");
                } else {
                    global.joint_actions = Some(chain_telemetry);
                }
            }
            global.merge(ctl.stats());
            restart += 1;
        }

        if self.oracle_telemetry {
            oracle_block.total_runtime = start.elapsed();
            global.oracle = Some(oracle_block);
        }

        // Study front telemetry is a view of the archive that remains after
        // epsilon-dominance and eviction, not a log of every historical
        // insertion.
        if let Some(a) = archive.as_ref()
            && let Some(stats) = global.kernel_repairs.as_mut()
        {
            stats.frontier_hashes = a.entries().iter().map(|entry| entry.hash).collect();
            stats.frontier_cells = a
                .entries()
                .iter()
                .map(|entry| format!("{:?}", entry.point.values))
                .collect();
        }

        let mut ensemble_scores = Vec::new();
        let mut survival_scores = Vec::new();
        let mut slot_runner_ups: Vec<Vec<SlotRunnerUps>> = Vec::new();
        let mut archive_entries: Vec<crate::archive::ArchiveEntry> =
            archive.map(|a| a.entries().to_vec()).unwrap_or_default();
        // Deterministic file order: dps descending, then canonical hash.
        archive_entries.sort_by(|a, b| {
            b.point
                .dps()
                .partial_cmp(&a.point.dps())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hash.cmp(&b.hash))
        });
        let builds: Vec<(f32, Build, BuildResult)> = top
            .into_iter()
            .map(
                |(
                    _,
                    b,
                    res,
                    ensemble,
                    execution_aggregate,
                    execution_floor_deficit,
                    survival,
                    runner_ups,
                )| {
                    let out = EvalOutcome {
                        status: EvaluationStatus::Valid,
                        result: res,
                        static_dps: None,
                        ensemble: ensemble.clone(),
                        execution_aggregate,
                        execution_floor_deficit,
                        survival: survival.clone(),
                        farm: None,
                        hash: Some(self.ev.build_hash(&b)),
                        lock_violations: self.lock_violations_for(&b.gear.items),
                    };
                    ensemble_scores.push(ensemble);
                    survival_scores.push(survival);
                    slot_runner_ups.push(runner_ups);
                    (self.objective(&out), b, out.result)
                },
            )
            .collect();
        let policy_report = builds
            .first()
            .and_then(|(_, build, _)| self.policy_report(build));
        SearchOutcome {
            builds,
            ensemble_scores,
            survival_scores,
            evals,
            elapsed: start.elapsed(),
            first_feasible,
            feasible_restarts,
            cache_hits: self.ev.cache.stats().total_hits(),
            cache_stats: self.ev.cache.stats(),
            work: self.ev.cache.work_snapshot(),
            slot_runner_ups,
            alns_stats: Some(global),
            archive: archive_entries,
            optimize: None,
            rejection: None,
            policy_report,
            found_at,
            candidate_provenance: Default::default(),
            candidate_builds: Default::default(),
            candidate_builds_aligned: Default::default(),
        }
    }

    /// Complete one ALNS iteration in semantic state-transition order:
    /// accepted candidate first, scheduled repair second, then account for a
    /// re-seed that itself establishes a new chain best.
    #[allow(clippy::too_many_arguments)]
    fn complete_alns_iteration<F>(
        accepted: bool,
        candidate: Build,
        candidate_f: f32,
        incumbent: &mut Build,
        incumbent_f: &mut f32,
        best: &mut Build,
        best_f: &mut f32,
        scheduled_repair: F,
    ) where
        F: FnOnce(&mut Build, &mut f32),
    {
        if accepted {
            *incumbent = candidate;
            *incumbent_f = candidate_f;
            if candidate_f > *best_f {
                *best = incumbent.clone();
                *best_f = candidate_f;
            }
        }
        scheduled_repair(incumbent, incumbent_f);
        if *incumbent_f > *best_f {
            *best = incumbent.clone();
            *best_f = *incumbent_f;
        }
    }

    /// Replace an incumbent only when the searchable build semantics differ.
    /// The bool is the sole source of truth for the re-seed counter.
    fn replace_incumbent_if_changed(
        incumbent: &mut Build,
        incumbent_f: &mut f32,
        reseed: Build,
        reseed_f: f32,
    ) -> bool {
        if builds_equal(incumbent, &reseed) {
            return false;
        }
        *incumbent = reseed;
        *incumbent_f = reseed_f;
        true
    }

    /// One target-cell repair step. Selects an absent one-step frontier
    /// target plus its nearest archive-visible-floor-compatible seed, then
    /// re-seeds only after the chain's full constraint report passes. The
    /// selected oriented axis shifts operator selection; hard floors remain
    /// unchanged.
    #[allow(clippy::too_many_arguments)]
    fn diverse_repair(
        &mut self,
        ctl: &mut AlnsController,
        incumbent: &mut Build,
        incumbent_f: &mut f32,
        shared: &std::sync::Mutex<crate::diverse::SharedArchive>,
        evals: &mut u64,
        deadline: Instant,
        observe_objective: bool,
    ) -> Option<f32> {
        if Instant::now() >= deadline || self.out_of_budget() {
            return None;
        }
        let sink = self
            .cfg
            .diverse
            .as_ref()
            .expect("diverse repair requires a sink");
        let (recent_window, bias_dims, bias_strength) =
            (sink.recent_window, sink.bias_dims, sink.bias_strength);
        let compatibility = match &self.cfg.objective {
            Objective::Diverse(sc) => crate::diverse::RepairCompatibility {
                min_survival: sc.survival_floor,
                min_clear: sc.clear_floor,
                max_buttons: sc.max_buttons,
                max_apm: sc.max_apm,
                max_farm: sc.max_farm,
            },
            _ => unreachable!("diverse repair requires a diverse objective"),
        };
        let selected = {
            let s = shared.lock().unwrap();
            let target = s.repair_target(crate::diverse::RepairTargetRequest {
                recent_window,
                bias_dims,
                compatibility,
            });
            let entry = target.as_ref().and_then(|target| {
                s.archive
                    .entries()
                    .iter()
                    .find(|entry| entry.hash == target.seed_hash)
                    .cloned()
            });
            target.zip(entry)
        };
        let Some((target, entry)) = selected else {
            return None;
        };
        // The archived build may predate the chain's own legalization;
        // restore the search invariants before the re-seed evaluation.
        let mut b = entry.build;
        self.seed_policy(&mut b);
        self.spend_remaining(&mut b);
        self.legalize_skills(&mut b);
        self.legalize_devotions(&mut b);
        self.seed_policy(&mut b);
        let out = self.eval(&b);
        *evals += 1;
        if self.constraint_report(&out).feasible
            && self.policy_is_valid(&b)
            && Self::replace_incumbent_if_changed(incumbent, incumbent_f, b, self.fitness(&out))
        {
            ctl.record_reseed();
            return observe_objective.then(|| self.objective(&out));
        }
        if target.direction.iter().any(|weight| *weight > 0.0) {
            ctl.set_bias(target.direction, bias_strength);
        } else if let Some(metric) = target.frontier_metric {
            ctl.set_frontier_bias(metric, bias_strength);
        }
        None
    }

    /// The class index (into `Build::mastery`) of a skill's tree.
    fn tree_index_of(&self, skill_path: &str) -> Option<usize> {
        let id = self
            .ev
            .trees
            .iter()
            .find(|t| t.skills.iter().any(|s| s.path == skill_path))
            .map(|t| t.id)?;
        self.cfg.classes.iter().position(|c| *c == id)
    }

    /// Zero every invested skill whose tree mastery no longer meets its
    /// `mastery_req`. Destroy operators can remove mastery bars, and the
    /// evaluator folds a gated skill's stats regardless of its requirement —
    /// an unrepaired state would score "free" points and be accepted by the
    /// SA criterion while failing the validator. The greedy/allocator
    /// repairs then re-invest the freed points legally.
    fn legalize_skills(&self, build: &mut Build) -> u32 {
        let mut removed = 0u32;
        for skill in self.ev.trees.iter().flat_map(|t| &t.skills) {
            if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0 {
                continue;
            }
            let gated = self
                .tree_index_of(&skill.path)
                .is_some_and(|ci| build.mastery[ci] < u16::from(skill.mastery_req));
            if gated {
                if let Some(&pts) = build.skills.points.get(&skill.path) {
                    removed += u32::from(pts);
                }
                build.skills.points.remove(&skill.path);
            }
        }
        removed
    }

    /// Restore final-layout devotion legality after a destroy removed
    /// supporting constellations: repeatedly drop constellations whose
    /// affinity requirement is unmet by the remaining pool (the
    /// self-support rule included, matching `DevotionRules::violations`).
    /// The layout repair can re-add better feeders afterwards.
    fn legalize_devotions(&self, build: &mut Build) -> u32 {
        let mut removed = 0u32;
        loop {
            let mut pool = [0.0f32; 5];
            for path in &build.devotions.constellations {
                if let Some(aff) = self.ev.affinity.get(path) {
                    for k in 0..5 {
                        pool[k] += aff[k].0;
                    }
                }
            }
            let mut drop: Option<usize> = None;
            for (i, path) in build.devotions.constellations.iter().enumerate() {
                if let Some(aff) = self.ev.affinity.get(path)
                    && (0..5).any(|k| aff[k].1 > pool[k])
                {
                    drop = Some(i);
                    break;
                }
            }
            match drop {
                Some(i) => {
                    build.devotions.constellations.remove(i);
                    removed += 1;
                }
                None => break,
            }
        }
        removed
    }

    /// Dispatch to the named destroy operator. Returns the number of
    /// elements the operator removed (0 = no-op, e.g. set destruction on a
    /// set-less build).
    fn apply_destroy(&mut self, build: &mut Build, idx: usize) -> u32 {
        // The bounded gear repair visits one slot per iteration. Do not first
        // clear another gear slot: a partially destroyed build cannot be
        // submitted as an improve candidate until a later repair restores it.
        // Other selected domains still use their normal destroys.
        if idx <= 2
            && self
                .cfg
                .improve_subsystems
                .as_ref()
                .is_some_and(|selected| selected.contains(&gd_model::build_policy::Subsystem::Gear))
        {
            return 0;
        }
        match idx {
            0 => self.destroy_random_slots(build),
            1 => self.destroy_resist_deficit_slots(build),
            2 => self.destroy_set_package(build),
            3 => self.destroy_skill_branch(build),
            4 => self.destroy_devotion_region(build),
            _ => self.destroy_components_augments(build),
        }
    }

    /// Dispatch to the named repair operator. Returns the structured oracle
    /// result when the joint attrs+gear oracle ran (`None` otherwise).
    fn apply_repair(
        &mut self,
        build: &mut Build,
        idx: usize,
        pools: &Pools,
        items: &ItemDb,
        evals: &mut u64,
        deadline: Instant,
        addon_stage: Option<&mut crate::alns::ActionStageTelemetry>,
    ) -> Option<crate::oracle::OracleProposalResult> {
        match idx {
            0 => {
                self.repair_constraint_first(build, pools, evals, deadline, addon_stage);
                None
            }
            1 => {
                self.set_repair(build, pools, items, evals, deadline);
                None
            }
            2 => {
                self.repair_skills_exact(build, evals, deadline);
                None
            }
            3 => {
                self.repair_skills_greedy(build, evals, deadline);
                None
            }
            4 => {
                self.devotions_beam(build, evals, deadline);
                None
            }
            5 => {
                if self.cfg.improve_subsystems.is_some() {
                    self.gear_swap_repair(build, pools, evals, deadline);
                } else {
                    self.gear_beam_with_addon_stage(build, pools, evals, deadline, addon_stage);
                }
                None
            }
            6 => {
                self.attributes_exact(build, evals, deadline);
                None
            }
            7 => {
                self.repair_energy(build, evals, deadline);
                None
            }
            8 => {
                self.repair_button_burden(build, evals, deadline);
                None
            }
            9 => Some(self.repair_attrs_gear_joint(build, pools, evals, deadline)),
            _ => {
                self.repair_farmability(build, evals, deadline);
                None
            }
        }
    }

    fn kernel_gear_scope(
        &mut self,
        incumbent: &Build,
        destroy_idx: usize,
        config: crate::alns::KernelRepairConfig,
        pools: Option<&Pools>,
    ) -> Result<BTreeSet<Slot>, crate::alns::KernelRepairStatus> {
        if destroy_idx >= 3 {
            return Err(crate::alns::KernelRepairStatus::NonGearDestroyScope);
        }
        let mut slots: Vec<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|slot| {
                let policy_free = self.compiled_policy.as_ref().is_none_or(|policy| {
                    matches!(
                        policy.gear.base.get(slot),
                        None | Some(gd_model::build_policy::CompiledSlotBase::Free)
                    )
                });
                let legacy_locked = incumbent
                    .gear
                    .items
                    .get(slot)
                    .is_some_and(|path| self.item_matches_lock(path));
                let alternate_locked = pools.is_some_and(|pools| {
                    let Some(current) = incumbent.gear.items.get(slot) else {
                        return false;
                    };
                    let fragments = self.lock_fragments_for(current);
                    let current_id = self.ev.items.by_path.get(current).copied();
                    !fragments.is_empty()
                        && pools.items[*slot as usize].iter().any(|id| {
                            let name = self.ev.items.items[*id as usize].name.to_ascii_lowercase();
                            Some(*id) != current_id
                                && fragments.iter().all(|fragment| name.contains(fragment))
                        })
                });
                policy_free && (!legacy_locked || alternate_locked)
            })
            .collect();
        if destroy_idx == 2 {
            let set_slots: Vec<Slot> = slots
                .iter()
                .copied()
                .filter(|slot| {
                    incumbent
                        .gear
                        .items
                        .get(slot)
                        .and_then(|path| self.ev.items.by_path.get(path))
                        .and_then(|id| self.ev.items.items.get(*id as usize))
                        .is_some_and(|item| item.set.is_some())
                })
                .collect();
            if set_slots.len() >= config.min_free_slots {
                slots = set_slots;
            }
        }
        if let Some(study_slots) = config.study_free_slots {
            slots.retain(|slot| study_slots.contains(slot));
        }
        if slots.len() < config.min_free_slots {
            return Err(crate::alns::KernelRepairStatus::InsufficientMutableSlots);
        }
        let upper = config.max_free_slots.min(slots.len());
        let count = if config.min_free_slots == upper {
            upper
        } else {
            self.rng.gen_range(config.min_free_slots..=upper)
        };
        let mut selected = BTreeSet::new();
        while selected.len() < count {
            let index = self.rng.gen_range(0..slots.len());
            selected.insert(slots.swap_remove(index));
        }
        Ok(selected)
    }

    /// Construct the typed applicability report for one joint-action
    /// iteration. Kernel actions have a per-destroy scope, so their rows are
    /// replaced with the report produced using the cached scope while all
    /// other rows use the common context. Scope generation is intentionally
    /// performed once per destroy kind; selecting an action never generates
    /// a second, unrelated scope.
    fn joint_action_report(
        &mut self,
        incumbent: &Build,
        pools: &Pools,
        config: crate::alns::KernelRepairConfig,
    ) -> (
        crate::alns::NeighborhoodApplicabilityReport,
        BTreeMap<crate::alns::DestroyKind, BTreeSet<Slot>>,
    ) {
        use crate::alns::{
            DestroyKind, KernelActionScope, NeighborhoodApplicabilityContext, RepairKind,
            applicable_neighborhood_actions,
        };
        let selected_subsystems: BTreeSet<_> = self
            .cfg
            .improve_subsystems
            .as_ref()
            .map(|selected| selected.iter().copied().collect())
            .unwrap_or_else(|| gd_model::build_policy::Subsystem::ALL.into_iter().collect());
        let mutable_gear: BTreeSet<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|slot| !self.slot_gear_fixed(incumbent, *slot))
            .collect();
        let locked_gear: BTreeSet<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|slot| self.slot_is_locked(incumbent, *slot))
            .collect();
        let legal_gear: BTreeSet<Slot> = mutable_gear
            .iter()
            .copied()
            .filter(|slot| {
                let Some(pool) = pools.items.get(*slot as usize) else {
                    return false;
                };
                let fragments = incumbent
                    .gear
                    .items
                    .get(slot)
                    .map(|path| self.lock_fragments_for(path))
                    .unwrap_or_default();
                let current_id = incumbent
                    .gear
                    .items
                    .get(slot)
                    .and_then(|path| self.ev.items.by_path.get(path).copied());
                !pool.is_empty()
                    && pool.iter().any(|id| {
                        let Some(item) = self.ev.items.items.get(*id as usize) else {
                            return false;
                        };
                        (fragments.is_empty() || Some(*id) != current_id)
                            && fragments
                                .iter()
                                .all(|fragment| item.name.to_ascii_lowercase().contains(fragment))
                    })
            })
            .collect();
        let set_members: BTreeSet<String> = self.set_members.iter().cloned().collect();
        let mut report = applicable_neighborhood_actions(&NeighborhoodApplicabilityContext {
            selected_subsystems: &selected_subsystems,
            policy: self.effective_policy(),
            build: incumbent,
            pools,
            mutable_gear: mutable_gear.clone(),
            legal_gear: legal_gear.clone(),
            locked_gear: locked_gear.clone(),
            set_members: &set_members,
            kernel_scope: None,
        });
        let mut scopes = BTreeMap::new();
        for destroy in [
            DestroyKind::RandomSlots,
            DestroyKind::ResistDeficit,
            DestroyKind::SetPackage,
        ] {
            let Some(destroy_idx) = DestroyKind::ALL
                .iter()
                .position(|candidate| *candidate == destroy)
            else {
                continue;
            };
            let action = crate::alns::NeighborhoodAction::new(destroy, RepairKind::KernelGear);
            // Replace the provisional no-scope row from the broad report for
            // every kernel destroy. Scope construction failures are typed
            // applicability outcomes, never silent row drops.
            report.applicable.retain(|candidate| *candidate != action);
            report.inapplicable.retain(|row| row.action != action);
            let free_slots =
                match self.kernel_gear_scope(incumbent, destroy_idx, config, Some(pools)) {
                    Ok(slots) => slots,
                    Err(status) => {
                        let reason = match status {
                            crate::alns::KernelRepairStatus::NonGearDestroyScope => {
                                crate::alns::InapplicabilityReason::UnsupportedPair
                            }
                            crate::alns::KernelRepairStatus::InsufficientMutableSlots => {
                                crate::alns::InapplicabilityReason::KernelScopeTooSmall
                            }
                            _ => crate::alns::InapplicabilityReason::NoCandidatePool,
                        };
                        report.inapplicable.push(crate::alns::ActionApplicability {
                            action,
                            reason: Some(reason),
                        });
                        continue;
                    }
                };
            let scope = KernelActionScope {
                free_slots: free_slots.clone(),
                min_free_slots: config.min_free_slots,
                max_free_slots: config.max_free_slots,
                permitted_stages: crate::alns::NeighborhoodAction::new(
                    destroy,
                    RepairKind::KernelGear,
                )
                .downstream_stages(),
            };
            let scoped_context = NeighborhoodApplicabilityContext {
                selected_subsystems: &selected_subsystems,
                policy: self.effective_policy(),
                build: incumbent,
                pools,
                mutable_gear: mutable_gear.clone(),
                legal_gear: legal_gear.clone(),
                locked_gear: locked_gear.clone(),
                set_members: &set_members,
                kernel_scope: Some(&scope),
            };
            let scoped = applicable_neighborhood_actions(&scoped_context);
            report.applicable.retain(|candidate| *candidate != action);
            report.inapplicable.retain(|row| row.action != action);
            if scoped.applicable.contains(&action) {
                report.applicable.push(action);
                scopes.insert(destroy, free_slots);
            } else if let Some(row) = scoped.inapplicable.iter().find(|row| row.action == action) {
                report.inapplicable.push(*row);
            }
        }
        report.applicable.sort_by_key(|action| action.stable_id());
        report
            .inapplicable
            .sort_by_key(|row| row.action.stable_id());
        (report, scopes)
    }

    fn joint_action_work_units(work: gd_evaluator::cache::WorkSnapshot) -> u64 {
        work.allocator_probes
            .saturating_add(work.full_evaluator_requests)
            .saturating_add(work.fast_evaluator_requests)
            .saturating_add(work.rotation_evaluations)
            .saturating_add(work.kernel_solve_requests)
            .saturating_add(work.validation_checks)
            .saturating_add(work.constraint_checks)
    }

    fn action_stage_from_work(
        work: gd_evaluator::cache::WorkSnapshot,
        calls: u64,
        wall_time: Duration,
    ) -> crate::alns::ActionStageTelemetry {
        crate::alns::ActionStageTelemetry {
            calls,
            allocator_probes: work.allocator_probes,
            full_evaluator_requests: work.full_evaluator_requests,
            fast_evaluator_requests: work.fast_evaluator_requests,
            kernel_solve_requests: work.kernel_solve_requests,
            wall_time,
        }
    }

    fn add_action_stage(
        target: &mut crate::alns::ActionStageTelemetry,
        delta: crate::alns::ActionStageTelemetry,
    ) {
        target.calls += delta.calls;
        target.allocator_probes += delta.allocator_probes;
        target.full_evaluator_requests += delta.full_evaluator_requests;
        target.fast_evaluator_requests += delta.fast_evaluator_requests;
        target.kernel_solve_requests += delta.kernel_solve_requests;
        target.wall_time += delta.wall_time;
    }

    /// Assemble named action stages from explicit before/after boundary
    /// deltas. The WorkMeter snapshot remains the source of truth for raw
    /// evaluator and cache requests; composed specialized stages remain one
    /// aggregate when the existing API cannot split them.
    fn action_stage_breakdown(
        kernel_solve: crate::alns::ActionStageTelemetry,
        attribute_repair: crate::alns::ActionStageTelemetry,
        skill_repair: crate::alns::ActionStageTelemetry,
        addon_repair: crate::alns::ActionStageTelemetry,
        specialized_repair_unattributed: crate::alns::ActionStageTelemetry,
        evaluator: crate::alns::ActionStageTelemetry,
        evaluator_timing: gd_evaluator::cache::TimingSnapshot,
        archive: crate::alns::ActionArchiveTelemetry,
        duplicate_proposals: u64,
        total_wall_time: Duration,
    ) -> crate::alns::ActionStageBreakdown {
        crate::alns::ActionStageBreakdown {
            kernel_solve,
            attribute_repair,
            skill_repair,
            addon_repair,
            specialized_repair_unattributed,
            evaluator,
            evaluator_timing,
            duplicate_proposals,
            archive,
            total_wall_time,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn kernel_gear_repair(
        &mut self,
        incumbent: &Build,
        free_slots: &BTreeSet<Slot>,
        pools: &Pools,
        _validator: &BuildValidator<'_>,
        config: crate::alns::KernelRepairConfig,
        stages: crate::constraint_kernel::CompositionStages,
        _evals: &mut u64,
        deadline: Instant,
    ) -> KernelRepairResult {
        if Instant::now() >= deadline || self.out_of_budget() {
            return Err((
                crate::alns::KernelRepairStatus::Limit,
                Box::new(KernelRepairWork::default()),
            ));
        }
        let candidates = free_slots
            .iter()
            .map(|slot| {
                // A legacy lock is a name constraint, not a frozen slot. If
                // the incumbent satisfies one or more lock fragments, keep
                // only alternate pool items satisfying the same fragments.
                // The incumbent remains in the domain so the solver can
                // legally choose no change when that is optimal.
                let lock_fragments = incumbent
                    .gear
                    .items
                    .get(slot)
                    .map(|path| self.lock_fragments_for(path))
                    .unwrap_or_default();
                let paths = pools.items[*slot as usize]
                    .iter()
                    .filter_map(|id| {
                        let item = self.ev.items.items.get(*id as usize)?;
                        (lock_fragments.is_empty()
                            || lock_fragments
                                .iter()
                                .all(|fragment| item.name.to_ascii_lowercase().contains(fragment)))
                        .then(|| item.path.clone())
                    })
                    .collect();
                (*slot, crate::constraint_kernel::Layer1Candidates(paths))
            })
            .collect::<BTreeMap<_, _>>();
        let request = ComposedGearRepairRequest {
            baseline: incumbent,
            free_slots: free_slots.clone(),
            candidates,
            stages,
            limits: {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let mut limits = config.limits;
                limits.max_wall_time = Some(
                    limits
                        .max_wall_time
                        .map_or(remaining, |limit| limit.min(remaining)),
                );
                limits
            },
            min_base_changes: Some(config.min_base_changes),
            max_base_changes: Some(config.max_base_changes),
            deadline: Some(deadline),
            evaluator_limit: Some(config.max_evaluator_requests),
            allocator_probe_limit: self.joint_work_cap.map(|cap| {
                cap.allocator_probe_limit
                    .saturating_sub(self.work_snapshot().allocator_probes)
            }),
        };
        let work_before = self.work_snapshot();
        let outcome = self.repair_gear_slots_composed(&request);
        let work = self.work_snapshot().saturating_delta(work_before);
        match outcome {
            ComposedGearRepairOutcome::Repaired(repaired) => {
                let changed = repaired.changed_slots.clone();
                if changed.len() < config.min_base_changes as usize {
                    let (kernel_work, specialized_work) = split_kernel_work(work);
                    return Err((
                        crate::alns::KernelRepairStatus::InsufficientChangedSlots,
                        Box::new(KernelRepairWork {
                            kernel: kernel_work,
                            specialized: specialized_work,
                            backend_wall_time: Duration::from_millis(
                                repaired.kernel_telemetry.backend_telemetry.wall_time_ms,
                            ),
                            specialized_wall_time: repaired.specialized_wall_time,
                        }),
                    ));
                }
                let (kernel_work, specialized_work) = split_kernel_work(work);
                Ok((
                    repaired.build,
                    changed,
                    Duration::from_millis(repaired.kernel_telemetry.backend_telemetry.wall_time_ms),
                    repaired.specialized_wall_time,
                    kernel_work,
                    specialized_work,
                    repaired.evaluation,
                    repaired.stages_run,
                ))
            }
            ComposedGearRepairOutcome::Failed(failure) => {
                let (kernel_work, specialized_work) = split_kernel_work(work);
                let (status, backend_wall_time, specialized_wall_time) = match failure {
                    ComposedGearRepairFailure::StageNotPermitted {
                        specialized_wall_time,
                        kernel_telemetry,
                        ..
                    } => (
                        crate::alns::KernelRepairStatus::SpecializedRepairFailure,
                        kernel_telemetry
                            .as_ref()
                            .map_or(Duration::ZERO, |telemetry| {
                                Duration::from_millis(telemetry.backend_telemetry.wall_time_ms)
                            }),
                        specialized_wall_time,
                    ),
                    ComposedGearRepairFailure::StageFailure {
                        specialized_wall_time,
                        kernel_telemetry,
                        ..
                    } => (
                        crate::alns::KernelRepairStatus::SpecializedRepairFailure,
                        kernel_telemetry
                            .as_ref()
                            .map_or(Duration::ZERO, |telemetry| {
                                Duration::from_millis(telemetry.backend_telemetry.wall_time_ms)
                            }),
                        specialized_wall_time,
                    ),
                    ComposedGearRepairFailure::Limit {
                        specialized_wall_time,
                        kernel_telemetry,
                        ..
                    } => (
                        crate::alns::KernelRepairStatus::Limit,
                        kernel_telemetry
                            .as_ref()
                            .map_or(Duration::ZERO, |telemetry| {
                                Duration::from_millis(telemetry.backend_telemetry.wall_time_ms)
                            }),
                        specialized_wall_time,
                    ),
                    ComposedGearRepairFailure::FinalAuthoritativeRejection {
                        specialized_wall_time,
                        kernel_telemetry,
                        ..
                    } => (
                        crate::alns::KernelRepairStatus::PostRepairGateFailure,
                        kernel_telemetry
                            .as_ref()
                            .map_or(Duration::ZERO, |telemetry| {
                                Duration::from_millis(telemetry.backend_telemetry.wall_time_ms)
                            }),
                        specialized_wall_time,
                    ),
                    ComposedGearRepairFailure::Kernel {
                        code,
                        kernel_telemetry,
                        ..
                    } => {
                        let backend_wall_time =
                            kernel_telemetry
                                .as_ref()
                                .map_or(Duration::ZERO, |telemetry| {
                                    Duration::from_millis(telemetry.backend_telemetry.wall_time_ms)
                                });
                        let status = match kernel_telemetry.map(|telemetry| telemetry.status) {
                            Some(gd_constraints::SolveStatus::Infeasible) => {
                                crate::alns::KernelRepairStatus::Infeasible
                            }
                            Some(gd_constraints::SolveStatus::Limit) => {
                                crate::alns::KernelRepairStatus::Limit
                            }
                            Some(gd_constraints::SolveStatus::BackendFailure) => {
                                crate::alns::KernelRepairStatus::BackendFailure
                            }
                            _ if code == "GATE_FAILED" => {
                                crate::alns::KernelRepairStatus::AuthoritativeRejection
                            }
                            _ if code == "INVALID_BASELINE" => {
                                crate::alns::KernelRepairStatus::InvalidBaseline
                            }
                            _ => crate::alns::KernelRepairStatus::InvalidRequest,
                        };
                        (status, backend_wall_time, Duration::ZERO)
                    }
                };
                Err((
                    status,
                    Box::new(KernelRepairWork {
                        kernel: kernel_work,
                        specialized: specialized_work,
                        backend_wall_time,
                        specialized_wall_time,
                    }),
                ))
            }
        }
    }

    /// Replace one gear slot for an ALNS repair iteration.
    ///
    /// A full gear beam must visit slots in fixed order, and its expensive
    /// early scans can consume the chain budget before later slots run. ALNS
    /// therefore visits one mutable slot per `gear_beam` repair, in a
    /// deterministic round-robin. The selected slot's complete eligible pool
    /// is evaluated against the intact loadout; advancing the cursor gives
    /// every eligible item in every mutable slot a bounded reachability path
    /// without rebuilding the other slots.
    fn gear_swap_repair(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        evals: &mut u64,
        deadline: Instant,
    ) {
        self.legacy_telemetry_update(|telemetry| telemetry.gear_phase_calls += 1);
        let slot_idx = self.gear_swap_cursor % SLOTS.len();
        let slot = SLOTS[slot_idx];
        self.gear_swap_cursor = (self.gear_swap_cursor + 1) % SLOTS.len();
        if self.slot_gear_fixed(build, slot) {
            return;
        }
        let raw_pool = &pools.items[slot_idx];
        if raw_pool.is_empty() {
            return;
        }
        let lock_fragments = build
            .gear
            .items
            .get(&slot)
            .map(|path| self.lock_fragments_for(path))
            .unwrap_or_default();
        let pool: Vec<u32> = if lock_fragments.is_empty() {
            raw_pool.clone()
        } else {
            raw_pool
                .iter()
                .copied()
                .filter(|&item_id| {
                    let name = self.ev.items.items[item_id as usize]
                        .name
                        .to_ascii_lowercase();
                    lock_fragments
                        .iter()
                        .all(|fragment| name.contains(fragment))
                })
                .collect()
        };

        let original = build.clone();
        let baseline_out = self.eval(&original);
        *evals += 1;
        self.ev.cache.record_allocator_probe();
        let mut best_rank = self.rank(&baseline_out);
        let mut best = original.clone();
        let cfg = self.char_config(&original);
        let mut base = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
        self.ev.fold_skills(&mut base, &mut [], &original);
        self.ev.fold_devotions(&mut base, &mut [], &original);
        let mut requirements_build = original.clone();
        requirements_build.gear.items.remove(&slot);
        self.ev.fold_gear(&mut base, &mut [], &requirements_build);

        // Owned search choices are complete physical rows.  A base-only
        // replacement would retain layers from the old copy and therefore
        // either synthesize a combination or fail source matching.  Expand
        // each eligible row and apply all of its layers and seeds together.
        let choices: Vec<(u32, Option<gd_model::inventory::OwnedItemInstance>)> = match &self
            .cfg
            .search_source
        {
            SearchSource::Hypothetical => pool.into_iter().map(|item_id| (item_id, None)).collect(),
            SearchSource::Owned { items, .. } => {
                let mut filter_build = original.clone();
                filter_build.gear.items.remove(&slot);
                items
                    .iter()
                    .filter_map(|row| {
                        let item_id = self.ev.items.by_path.get(&row.base_record).copied()?;
                        pool.contains(&item_id)
                            .then_some((item_id, Some(row.clone())))
                    })
                    .filter(|(_, row)| {
                        row.as_ref().is_some_and(|row| {
                            self.owned_row_matches_locked_layers(slot, row, &filter_build)
                        })
                    })
                    .collect()
            }
        };

        for (item_id, owned_row) in choices {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let Some(item) = self.ev.items.items.get(item_id as usize) else {
                continue;
            };
            let mut candidate = original.clone();
            if let Some(row) = &owned_row {
                Self::apply_owned_row(&mut candidate, slot, row);
            } else {
                candidate.gear.items.insert(slot, item.path.clone());
                if original.gear.items.get(&slot) != Some(&item.path) {
                    candidate.gear.ascended.remove(&slot);
                }
                // Hypothetical replacement changes only the base item. Keep
                // the complete slot state intact; a later addon/affix
                // operator owns those layers, and frozen layers must never be
                // dropped as a side effect of a base replacement.
            }
            if !self.policy_is_valid_partial(&candidate) {
                self.record_pre_evaluation_rejection("policy_partial");
                continue;
            }
            if !item_requirements_met(item, &base, self.ev.vocab, self.cfg.level) {
                self.record_pre_evaluation_rejection("item_requirements");
                continue;
            }
            if !loadout_legal(self.ev.items, &candidate.gear.items) {
                self.record_pre_evaluation_rejection("loadout_illegal");
                continue;
            }
            let out = self.eval(&candidate);
            *evals += 1;
            self.ev.cache.record_allocator_probe();
            let rank = self.rank(&out);
            if rank > best_rank {
                best_rank = rank;
                best = candidate;
            }
        }
        *build = best;
    }

    /// Remove one equipped slot's item, affixes, and addons. A slot whose
    /// item matches a lock fragment is protected: a destroy has no
    /// replacement item to check against the lock, so the clear is skipped
    /// and `false` returned (the destroy counts only actual clears). The
    /// lock's own mutation channel is the gear beam's fragment-filtered
    /// pool, which replaces a locked item only with another item matching
    /// the same fragments.
    fn clear_slot(&self, build: &mut Build, slot: Slot) -> bool {
        if self.slot_gear_fixed(build, slot) || self.slot_is_locked(build, slot) {
            return false;
        }
        build.gear.items.remove(&slot);
        build.gear.prefix.remove(&slot);
        build.gear.suffix.remove(&slot);
        build.gear.ascended.remove(&slot);
        build.gear.augment.remove(&slot);
        build.gear.component.remove(&slot);
        true
    }

    /// Random 2-4 gear slots (with their affixes and addons). Locked slots
    /// are excluded from the draw.
    fn destroy_random_slots(&mut self, build: &mut Build) -> u32 {
        let mut slots: Vec<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|s| build.gear.items.contains_key(s) && !self.slot_is_locked(build, *s))
            .collect();
        if slots.is_empty() {
            return 0;
        }
        let n = (2 + self.rng.gen_range(0..3)).min(slots.len());
        for i in 0..n {
            let j = self.rng.gen_range(i..slots.len());
            slots.swap(i, j);
        }
        let mut cleared = 0u32;
        for s in &slots[..n] {
            if self.clear_slot(build, *s) {
                cleared += 1;
            }
        }
        cleared
    }

    /// The equipped slots contributing least to the current resistance
    /// deficits. Falls back to
    /// `destroy_random_slots` when no deficit exists.
    fn destroy_resist_deficit_slots(&mut self, build: &mut Build) -> u32 {
        let out = self.eval(build);
        let report = self.constraint_report(&out);
        let deficits = report.resistance_deficits;
        if deficits.iter().all(|d| *d <= 1e-3) {
            return self.destroy_random_slots(build);
        }
        let mut scored: Vec<(f32, Slot)> = build
            .gear
            .items
            .keys()
            .filter(|s| !self.slot_is_locked(build, **s))
            .map(|s| {
                let item = self
                    .ev
                    .items
                    .by_path
                    .get(&build.gear.items[s])
                    .and_then(|&id| self.ev.items.items.get(id as usize));
                let mut contrib = 0.0f32;
                if let Some(item) = item {
                    for (t, d) in deficits.iter().enumerate() {
                        if *d <= 1e-3 {
                            continue;
                        }
                        let flat = self.ev.sheet_refs.resists[t];
                        let pct = self.ev.sheet_refs.resists_mod[t];
                        for &(i, v) in &item.stats {
                            if (flat != u16::MAX && i == flat) || (pct != u16::MAX && i == pct) {
                                contrib += v.max(0.0) * d;
                            }
                        }
                    }
                }
                (contrib, *s)
            })
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = (2 + self.rng.gen_range(0..2)).min(scored.len());
        let mut cleared = 0u32;
        for (_, s) in &scored[..n] {
            if self.clear_slot(build, *s) {
                cleared += 1;
            }
        }
        cleared
    }

    /// A complete set package: every equipped piece of one randomly chosen
    /// set. Falls back to `destroy_random_slots` when nothing is equipped.
    /// Locked slots inside the package stay put (the lock wins over the
    /// package).
    fn destroy_set_package(&mut self, build: &mut Build) -> u32 {
        let equipped_sets: Vec<&String> = self
            .ev
            .sets
            .iter()
            .filter(|(_, set)| build.gear.items.values().any(|p| set.members.contains(p)))
            .map(|(path, _)| path)
            .collect();
        if equipped_sets.is_empty() {
            return self.destroy_random_slots(build);
        }
        let set_path = equipped_sets[self.rng.gen_range(0..equipped_sets.len())];
        let members = &self.ev.sets[set_path].members;
        let mut changed = 0u32;
        for s in SLOTS.iter().copied() {
            if let Some(path) = build.gear.items.get(&s)
                && members.contains(path)
                && self.clear_slot(build, s)
            {
                changed += 1;
            }
        }
        changed
    }

    /// A skill branch: one invested skill plus its modifiers, and (with
    /// probability 1/2) the tree's mastery bar.
    fn destroy_skill_branch(&mut self, build: &mut Build) -> u32 {
        let candidates: Vec<&gd_model::skills::Skill> = self
            .ev
            .trees
            .iter()
            .flat_map(|t| &t.skills)
            .filter(|s| build.skills.points.get(&s.path).copied().unwrap_or(0) > 0)
            .collect();
        if candidates.is_empty() {
            return 0;
        }
        let skill = candidates[self.rng.gen_range(0..candidates.len())];
        let mut changed = 0u32;
        for path in std::iter::once(&skill.path).chain(skill.modifiers.iter()) {
            if let Some(&pts) = build.skills.points.get(path) {
                build.skills.points.remove(path);
                changed += u32::from(pts);
            }
        }
        if self.rng.gen_bool(0.5) {
            let tree_id = self
                .ev
                .trees
                .iter()
                .find(|t| t.skills.iter().any(|s| s.path == skill.path))
                .map(|t| t.id);
            if let Some(class) =
                tree_id.and_then(|id| self.cfg.classes.iter().position(|c| *c == id))
            {
                changed += u32::from(build.mastery[class]);
                build.mastery[class] = 0;
            }
        }
        changed
    }

    /// A devotion region: 1-3 randomly selected constellations. The devotion
    /// repair re-solves the layout from the reduced
    /// star set.
    fn destroy_devotion_region(&mut self, build: &mut Build) -> u32 {
        let n = build.devotions.constellations.len();
        if n == 0 {
            return 0;
        }
        let k = (1 + self.rng.gen_range(0..3)).min(n);
        let mut idxs: Vec<usize> = (0..n).collect();
        for i in 0..k {
            let j = self.rng.gen_range(i..n);
            idxs.swap(i, j);
        }
        let removed: Vec<String> = idxs[..k]
            .iter()
            .map(|&i| build.devotions.constellations[i].clone())
            .collect();
        build
            .devotions
            .constellations
            .retain(|c| !removed.contains(c));
        k as u32
    }

    /// Components and augments: either every addon-bearing slot or a random
    /// 2-4 slot subset. Addons are not part of the gear lock (the lock
    /// constrains base-item names only), so locked slots are included.
    fn destroy_components_augments(&mut self, build: &mut Build) -> u32 {
        let policy = self.effective_policy();
        let addon_free: HashMap<Slot, (bool, bool)> = SLOTS
            .iter()
            .copied()
            .map(|slot| {
                (
                    slot,
                    (
                        !policy.is_some_and(|p| p.components.frozen.contains_key(&slot)),
                        !policy.is_some_and(|p| p.augments.frozen.contains_key(&slot)),
                    ),
                )
            })
            .collect();
        let mut slots: Vec<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|s| {
                let (component_free, augment_free) = addon_free[s];
                (component_free && build.gear.component.contains_key(s))
                    || (augment_free && build.gear.augment.contains_key(s))
            })
            .collect();
        if slots.is_empty() {
            return 0;
        }
        let k = if self.rng.gen_bool(0.5) {
            slots.len()
        } else {
            (2 + self.rng.gen_range(0..3)).min(slots.len())
        };
        for i in 0..k {
            let j = self.rng.gen_range(i..slots.len());
            slots.swap(i, j);
        }
        let mut changed = 0u32;
        for s in &slots[..k] {
            let (component_free, augment_free) = addon_free[s];
            if component_free && build.gear.component.remove(s).is_some() {
                changed += 1;
            }
            if augment_free && build.gear.augment.remove(s).is_some() {
                changed += 1;
            }
        }
        changed
    }

    /// Constraint-first repair: on the slots contributing least to the
    /// current resistance deficits, re-pick affixes and components/augments
    /// with the per-slot best-rank scans (the same machinery the coordinate
    /// pipeline's `pick_affixes`/addon scans use; ranking is
    /// constraint-first, so a slot's repair closes deficits before chasing
    /// DPS).
    fn repair_constraint_first(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        evals: &mut u64,
        deadline: Instant,
        mut addon_stage: Option<&mut crate::alns::ActionStageTelemetry>,
    ) {
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let out = self.eval(build);
        let report = self.constraint_report(&out);
        let deficits = report.resistance_deficits;
        let slots: Vec<Slot> = SLOTS
            .iter()
            .copied()
            .filter(|s| {
                let policy = self.effective_policy();
                let component_free = !policy.is_some_and(|p| p.components.frozen.contains_key(s));
                let augment_free = !policy.is_some_and(|p| p.augments.frozen.contains_key(s));
                build.gear.items.contains_key(s)
                    && !self.slot_gear_fixed(build, *s)
                    && (component_free || augment_free)
            })
            .collect();
        if slots.is_empty() || deficits.iter().all(|d| *d <= 1e-3) {
            return;
        }
        let mut scored: Vec<(f32, Slot)> = slots
            .iter()
            .map(|s| {
                let item = self
                    .ev
                    .items
                    .by_path
                    .get(&build.gear.items[s])
                    .and_then(|&id| self.ev.items.items.get(id as usize));
                let mut contrib = 0.0f32;
                if let Some(item) = item {
                    for (t, d) in deficits.iter().enumerate() {
                        if *d <= 1e-3 {
                            continue;
                        }
                        let flat = self.ev.sheet_refs.resists[t];
                        let pct = self.ev.sheet_refs.resists_mod[t];
                        for &(i, v) in &item.stats {
                            if (flat != u16::MAX && i == flat) || (pct != u16::MAX && i == pct) {
                                contrib += v.max(0.0) * d;
                            }
                        }
                    }
                }
                (contrib, *s)
            })
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = 4.min(scored.len());
        let eval_count = std::sync::atomic::AtomicU64::new(0);
        for (_, s) in &scored[..n] {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let original = self.effective_policy().map(|_| build.clone());
            let (prefix, suffix) = self.pick_affix_best(*s, build, &eval_count, deadline);
            if let Some(path) = prefix {
                build.gear.prefix.insert(*s, path);
            } else {
                build.gear.prefix.remove(s);
            }
            if let Some(path) = suffix {
                build.gear.suffix.insert(*s, path);
            } else {
                build.gear.suffix.remove(s);
            }
            let slot_idx = *s as usize;
            // Constraint-first mixes affix and addon work. Attribute only
            // the explicit addon picker boundary; the surrounding repair
            // remains intentionally unattributed rather than being called
            // an addon repair.
            let addon_before = addon_stage.as_ref().map(|_| self.work_snapshot());
            let addon_start = addon_stage.as_ref().map(|_| Instant::now());
            let (aug, comp) = self.pick_addon_best(
                *s,
                &pools.augments[slot_idx],
                &pools.components[slot_idx],
                build,
                &eval_count,
                deadline,
            );
            if let Some(stage) = addon_stage.as_deref_mut() {
                let work = addon_before
                    .expect("addon boundary snapshot")
                    .saturating_delta(self.work_snapshot());
                let wall_time = addon_start.expect("addon boundary timer").elapsed();
                Self::add_action_stage(stage, Self::action_stage_from_work(work, 1, wall_time));
            }
            let augment_frozen = self
                .effective_policy()
                .is_some_and(|policy| policy.augments.frozen.contains_key(s));
            if !augment_frozen {
                if let Some(path) = aug {
                    build.gear.augment.insert(*s, path);
                } else {
                    build.gear.augment.remove(s);
                }
            }
            let component_frozen = self
                .effective_policy()
                .is_some_and(|policy| policy.components.frozen.contains_key(s));
            if !component_frozen {
                if let Some(path) = comp {
                    build.gear.component.insert(*s, path);
                } else {
                    build.gear.component.remove(s);
                }
            }
            if let Some(original) = original {
                self.rollback_if_policy_invalid(build, original);
            }
        }
        *evals += eval_count.load(std::sync::atomic::Ordering::Relaxed);
    }

    /// Exact skill allocator as a repair: full beam (not refine mode).
    fn repair_skills_exact(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        self.pass_index = 0;
        self.skills_exact(build, evals, deadline);
    }

    /// Exact skill allocator in refine mode: the cheap re-optimization
    /// used after a local perturbation (energy/button repairs).
    fn repair_skills_refine(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        self.pass_index = 1;
        self.skills_exact(build, evals, deadline);
    }

    /// DPS-biased reconstruction: from
    /// the current — possibly destroyed — allocation, spend the remaining
    /// budget one placement at a time, every placement evaluated exactly
    /// (multi-point: +1 and to-cap, so the level-1 clamp cannot hide a
    /// real marginal), picking among the randomized top-K by rank. The
    /// randomization keeps the reconstruction from deterministically
    /// re-converging to the exact allocator's basin (the plateau
    /// escapes).
    fn repair_skills_greedy(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        let budget = self.skill_budget();
        let mut used = 0u64;
        loop {
            if Instant::now() >= deadline
                || self.out_of_budget()
                || used >= Self::GREEDY_EVAL_BUDGET
            {
                break;
            }
            let spent: u32 = u32::from(build.mastery[0])
                + u32::from(build.mastery[1])
                + build
                    .skills
                    .points
                    .values()
                    .map(|&p| u32::from(p))
                    .sum::<u32>();
            if spent >= budget {
                break;
            }
            let mut cands: Vec<(RankKey, Build)> = Vec::new();
            'candidate_scan: for (ci, &class) in self.cfg.classes.iter().enumerate() {
                if self.joint_work_cap.is_some() && self.out_of_budget() {
                    break 'candidate_scan;
                }
                let tree = self.ev.tree(class);
                if build.mastery[ci] < u16::from(tree.mastery.max_level) {
                    let mut c = build.clone();
                    c.mastery[ci] += 1;
                    if !self.policy_is_valid(&c) {
                        self.record_pre_evaluation_rejection("skill_policy");
                        continue;
                    }
                    if self.joint_work_cap.is_some() && self.out_of_budget() {
                        break 'candidate_scan;
                    }
                    let out = self.eval(&c);
                    cands.push((self.rank(&out), c));
                }
                for skill in &tree.skills {
                    let cur = build.skills.points.get(&skill.path).copied().unwrap_or(0);
                    if cur >= skill.max_level {
                        self.record_pre_evaluation_rejection("skill_rank_cap");
                        continue;
                    }
                    if build.mastery[ci] < u16::from(skill.mastery_req) {
                        self.record_pre_evaluation_rejection("skill_mastery_requirement");
                        continue;
                    }
                    // One-exclusive rule: never place points in a second
                    // exclusive skill (the exact allocator's legality guard,
                    // mirrored here so the reconstruction cannot produce a
                    // validator-invalid allocation).
                    if skill.exclusive
                        && self.ev.trees.iter().flat_map(|t| &t.skills).any(|s| {
                            s.exclusive
                                && s.path != skill.path
                                && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                        })
                    {
                        self.record_pre_evaluation_rejection("skill_exclusive_conflict");
                        continue;
                    }
                    let room = u32::from(skill.max_level - cur).min(budget - spent);
                    for k in [1u32, room] {
                        if self.joint_work_cap.is_some() && self.out_of_budget() {
                            break 'candidate_scan;
                        }
                        let mut c = build.clone();
                        c.skills.points.insert(skill.path.clone(), cur + k as u8);
                        if !self.policy_is_valid(&c) {
                            self.record_pre_evaluation_rejection("skill_policy");
                            continue;
                        }
                        let out = self.eval(&c);
                        cands.push((self.rank(&out), c));
                    }
                }
            }
            if cands.is_empty() {
                break;
            }
            used += cands.len() as u64;
            *evals += cands.len() as u64;
            cands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            let k = Self::GREEDY_TOP_K.min(cands.len());
            let idx = if k <= 1 { 0 } else { self.rng.gen_range(0..k) };
            *build = cands[idx].1.clone();
        }
    }

    /// Energy-aware repair: when the energy verdicts carry a deficit,
    /// drop the most expensive allocated skill (per-use mana cost) and
    /// re-allocate with the exact allocator, whose constraint-first ranking
    /// enforces the energy verdicts (sustained/burst/recovery/reserve).
    fn repair_energy(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let original = self.effective_policy().map(|_| build.clone());
        let out = self.eval(build);
        let report = self.constraint_report(&out);
        if report.energy_deficit <= 0.0
            && report.burst_deficit <= 0.0
            && report.recovery_deficit <= 0.0
            && report.reserved_deficit <= 0.0
        {
            return;
        }
        let mut most_expensive: Option<(&str, f32)> = None;
        for tree in self.ev.trees.iter() {
            for skill in &tree.skills {
                let pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
                if pts == 0 {
                    continue;
                }
                if most_expensive.is_none_or(|(_, cost)| skill.mana_cost > cost) {
                    most_expensive = Some((skill.path.as_str(), skill.mana_cost));
                }
            }
        }
        if let Some((path, _)) = most_expensive {
            build.skills.points.remove(path);
        }
        self.repair_skills_refine(build, evals, deadline);
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
    }

    /// Button-burden-aware repair: close the rotation/ground-targeted/
    /// APM/movement deficits by zeroing excess button skills (never the main
    /// skill) and planting the required movement skill, then re-allocate
    /// with the exact allocator.
    fn repair_button_burden(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let original = self.effective_policy().map(|_| build.clone());
        let out = self.eval(build);
        let report = self.constraint_report(&out);
        let has_deficit = report.rotation_buttons_deficit > 0.0
            || report.ground_targeted_deficit > 0.0
            || report.apm_deficit > 0.0
            || report.movement_deficit > 0.0;
        if !has_deficit {
            return;
        }
        let max_rotation = self.cfg.constraints.max_rotation_buttons;
        let max_ground = self.cfg.constraints.max_ground_targeted;
        let mut rotation_count = 0u16;
        let mut ground_count = 0u16;
        for tree in self.ev.trees.iter() {
            for skill in &tree.skills {
                let pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
                if pts == 0 {
                    continue;
                }
                let is_main = self.cfg.main_skill.as_deref() == Some(skill.path.as_str());
                if is_main {
                    continue;
                }
                let button = gd_model::skills::button_class(skill);
                if button == gd_model::skills::ButtonClass::Rotation {
                    if max_rotation.is_some_and(|m| rotation_count >= m) {
                        build.skills.points.remove(&skill.path);
                        continue;
                    }
                    rotation_count += 1;
                }
                if skill.clear_meta.ground_targeted || skill.targeting_mode_point {
                    if max_ground.is_some_and(|m| ground_count >= m) {
                        build.skills.points.remove(&skill.path);
                        continue;
                    }
                    ground_count += 1;
                }
            }
        }
        if report.movement_deficit > 0.0
            && let Some(movement) = self.ev.trees.iter().flat_map(|t| &t.skills).find(|s| {
                gd_model::skills::button_class(s) == gd_model::skills::ButtonClass::Movement
            })
        {
            build
                .skills
                .points
                .entry(movement.path.clone())
                .or_insert(1);
        }
        self.repair_skills_refine(build, evals, deadline);
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
    }

    /// Joint attrs+gear oracle repair. It handles the
    /// requirements-class bottleneck). Consults
    /// [`crate::oracle::JointAttrGearOracle`]: when a candidate-pool item's
    /// requirements are unmet at the build's attributes, the oracle jointly
    /// enumerates attribute distributions x the affected slots' candidates
    /// (the gear beam's prefiltered pool plus every requirement-bearing item
    /// the prefilter dropped) and applies the exact-rank winner. The oracle
    /// result is a candidate — the loop's exact evaluation and SA acceptance
    /// decide; the oracle itself never ranks against the incumbent. Returns
    /// the structured proposal result used by optional telemetry.
    fn repair_attrs_gear_joint(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        evals: &mut u64,
        deadline: Instant,
    ) -> crate::oracle::OracleProposalResult {
        if Instant::now() >= deadline || self.out_of_budget() {
            return crate::oracle::OracleProposalResult::not_triggered();
        }
        let original = self.effective_policy().map(|_| build.clone());
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|pool| slot_candidates(self, self.ev.items, pool))
            .collect();
        let oracle = crate::oracle::JointAttrGearOracle::new(
            &self.ev,
            &self.cfg.constraints,
            self.cfg.objective.clone(),
            self.cfg.baseline,
            self.target(),
            self.cfg.level,
            self.cfg.attribute_budget,
        );
        let mut oracle = oracle;
        oracle.eval_limit = self
            .joint_remaining_evaluator_requests()
            .map(|remaining| evals.saturating_add(remaining));
        oracle.work_budget = self.joint_work_budget.clone();
        // The oracle proposes slot replacements without knowing the
        // locks; snapshot the locked slots and restore any it touches (the
        // attribute proposal stands — attributes cannot violate a gear lock).
        let locked_snapshot: Vec<(Slot, String, Option<String>)> = SLOTS
            .iter()
            .filter(|s| self.slot_is_locked(build, **s))
            .map(|s| {
                (
                    *s,
                    build.gear.items[s].clone(),
                    build.gear.ascended.get(s).cloned(),
                )
            })
            .collect();
        let result = oracle.propose(build, pools, &prefiltered, evals, deadline);
        for (slot, path, ascended) in locked_snapshot {
            if build.gear.items.get(&slot) != Some(&path) {
                build.gear.items.insert(slot, path);
                match ascended {
                    Some(path) => build.gear.ascended.insert(slot, path),
                    None => build.gear.ascended.remove(&slot),
                };
                if gd_evaluator::build::dbg_enabled() {
                    eprintln!("[search] oracle replaced locked slot {slot:?}; lock restored");
                }
            }
        }
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
        result
    }

    /// Farmability-biased affix repair. On the two equipped slots with the
    /// highest farm burden, re-pick the ordinary prefix/suffix
    /// pair minimizing the farm cost among the pairs that do not regress the
    /// slot's rank (the empty pair included — a slot can shed its affixes
    /// entirely). The chain's own evaluation and acceptance decide whether
    /// the candidate sticks.
    fn repair_farmability(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let original = self.effective_policy().map(|_| build.clone());
        let farm = |affix_path: &str, pool: &[gd_model::items::Item]| -> f32 {
            let Some(affix) = pool.iter().find(|a| a.path == affix_path) else {
                return 0.0;
            };
            if gd_model::items::affix_ascended_tier(self.ev.items, affix_path).is_some() {
                1.0
            } else {
                0.25 + affix.jitter.abs() / 100.0
            }
        };
        let mut scored: Vec<(f32, Slot)> = build
            .gear
            .items
            .keys()
            .filter_map(|s| {
                let mut cost = 0.0f32;
                if let Some(path) = build.gear.prefix.get(s) {
                    cost += farm(path, &self.ev.items.prefixes);
                }
                if let Some(path) = build.gear.suffix.get(s) {
                    cost += farm(path, &self.ev.items.suffixes);
                }
                if let Some(path) = build.gear.ascended.get(s) {
                    cost += farm(path, &self.ev.items.prefixes);
                }
                (cost > 0.0).then_some((cost, *s))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let n = 2.min(scored.len());
        let eval_count = std::sync::atomic::AtomicU64::new(0);
        for (_, s) in &scored[..n] {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let (prefix, suffix) = self.pick_affix_farm_best(*s, build, &eval_count, deadline);
            match prefix {
                Some(path) => build.gear.prefix.insert(*s, path),
                None => build.gear.prefix.remove(s),
            };
            match suffix {
                Some(path) => build.gear.suffix.insert(*s, path),
                None => build.gear.suffix.remove(s),
            };
        }
        *evals += eval_count.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
    }

    /// The farm-cost-minimizing prefix/suffix pair of one equipped slot:
    /// among the pairs whose rank is at least the slot's current pair's rank
    /// (feasibility-lexicographic, so a pair that closes deficits always
    /// qualifies), the one with the lowest farm cost; ties go to the better
    /// rank. Falls back to the current affixes when nothing qualifies.
    fn pick_affix_farm_best(
        &self,
        slot: Slot,
        build: &Build,
        evals: &std::sync::atomic::AtomicU64,
        deadline: Instant,
    ) -> (Option<String>, Option<String>) {
        let Some(equipped) = build
            .gear
            .items
            .get(&slot)
            .and_then(|path| self.ev.items.by_path.get(path))
            .and_then(|&id| self.ev.items.items.get(id as usize))
        else {
            return (None, None);
        };
        let families = items::affix_families_for_item(equipped);
        if families.is_empty() {
            return (None, None);
        }
        if !matches!(
            equipped.classification,
            items::Classification::Common
                | items::Classification::Magical
                | items::Classification::Rare
        ) {
            self.record_pre_evaluation_rejection("affix_ineligible_item_class");
            return (None, None);
        }
        let mut prefix_pool: Vec<u32> = Vec::new();
        let mut suffix_pool: Vec<u32> = Vec::new();
        for family in &families {
            prefix_pool.extend(self.affix_prefix_pools[family.index()].iter().copied());
            suffix_pool.extend(self.affix_suffix_pools[family.index()].iter().copied());
        }
        prefix_pool.sort_unstable();
        prefix_pool.dedup();
        suffix_pool.sort_unstable();
        suffix_pool.dedup();
        prefix_pool.retain(|&id| self.ev.items.prefixes[id as usize].reqs[0] <= self.cfg.level);
        suffix_pool.retain(|&id| self.ev.items.suffixes[id as usize].reqs[0] <= self.cfg.level);
        let k = (self.cfg.beam_width * 4).max(64);
        let prefix_pool = top_affixes(self, &self.ev.items.prefixes, prefix_pool, k);
        let suffix_pool = top_affixes(self, &self.ev.items.suffixes, suffix_pool, k);
        let mut cand = build.clone();
        let current_prefix = build.gear.prefix.get(&slot).cloned();
        let current_suffix = build.gear.suffix.get(&slot).cloned();
        cand.gear.prefix.remove(&slot);
        cand.gear.suffix.remove(&slot);
        // The slot's current pair's rank (the bar the farm re-pick must not
        // regress).
        let current_rank = {
            if let Some(p) = &current_prefix {
                cand.gear.prefix.insert(slot, p.clone());
            }
            if let Some(s) = &current_suffix {
                cand.gear.suffix.insert(slot, s.clone());
            }
            evals.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.ev.cache.record_allocator_probe();
            let r = self.rank(&self.eval(&cand));
            cand.gear.prefix.remove(&slot);
            cand.gear.suffix.remove(&slot);
            r
        };
        let farm_cost = |is_prefix: bool, id: u32| -> f32 {
            let path = if is_prefix {
                &self.ev.items.prefixes[id as usize].path
            } else {
                &self.ev.items.suffixes[id as usize].path
            };
            if items::affix_ascended_tier(self.ev.items, path).is_some() {
                1.0
            } else {
                let affix = if is_prefix {
                    &self.ev.items.prefixes[id as usize]
                } else {
                    &self.ev.items.suffixes[id as usize]
                };
                0.25 + affix.jitter.abs() / 100.0
            }
        };
        let mut best: Option<(f32, RankKey, Option<u32>, Option<u32>)> = None;
        for (prefix, suffix) in affix_pairs(&prefix_pool, &suffix_pool) {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            if let Some(id) = prefix {
                cand.gear
                    .prefix
                    .insert(slot, self.ev.items.prefixes[id as usize].path.clone());
            }
            if let Some(id) = suffix {
                cand.gear
                    .suffix
                    .insert(slot, self.ev.items.suffixes[id as usize].path.clone());
            }
            evals.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.ev.cache.record_allocator_probe();
            if !self.policy_is_valid(&cand) {
                self.record_pre_evaluation_rejection("affix_policy");
                cand.gear.prefix.remove(&slot);
                cand.gear.suffix.remove(&slot);
                continue;
            }
            let rank = self.rank(&self.eval(&cand));
            let cost = prefix.map_or(0.0, |id| farm_cost(true, id))
                + suffix.map_or(0.0, |id| farm_cost(false, id));
            if rank >= current_rank
                && best.is_none_or(|(bc, br, _, _)| cost < bc || (cost == bc && rank > br))
            {
                best = Some((cost, rank, prefix, suffix));
            }
            cand.gear.prefix.remove(&slot);
            cand.gear.suffix.remove(&slot);
        }
        match best {
            Some((_, _, prefix, suffix)) => (
                prefix.and_then(|id| {
                    self.ev
                        .items
                        .prefixes
                        .get(id as usize)
                        .map(|a| a.path.clone())
                }),
                suffix.and_then(|id| {
                    self.ev
                        .items
                        .suffixes
                        .get(id as usize)
                        .map(|a| a.path.clone())
                }),
            ),
            None => (current_prefix, current_suffix),
        }
    }

    /// Whether a requirements trap holds: some candidate-pool item
    /// cannot be equipped at the build's current attributes while some
    /// distribution could. Feeds the per-repair-class
    /// failure measurement and the oracle's trigger.
    fn requirements_trap(&self, build: &Build, pools: &Pools) -> bool {
        let budget = self
            .cfg
            .attribute_budget
            .unwrap_or_else(|| charsheet::attribute_points_total(self.cfg.level));
        !crate::oracle::requirement_trap_items(&self.ev, self.cfg.level, budget, build, pools)
            .is_empty()
    }

    /// One restart's coordinate passes: three iterations of skills ->
    /// devotions -> attributes -> gear beam -> set repair -> affixes ->
    /// spend (the phase sequence, shared by `run_coordinate` and the
    /// ALNS warm-up). Returns whether at least one gear pass completed — a
    /// restart killed before its first gear pass is a stat-poor skeleton,
    /// not a build worth reporting. A gear pass that overshoots the deadline
    /// still yields a reportable build: the phases after the beam run
    /// without a hard break, mirroring the coordinate semantics.
    #[allow(clippy::too_many_arguments)]
    fn coordinate_passes(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        items: &ItemDb,
        evals: &mut u64,
        deadline: Instant,
        debug: bool,
        restart: u32,
        pass_start: Instant,
        start: Instant,
    ) -> bool {
        let mut gear_done = false;
        for pass in 0..3 {
            self.pass_index = pass as u8;
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.skills_exact(build, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("skills", start.elapsed());
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.devotions_beam(build, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("devotions", start.elapsed());
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.attributes_exact(build, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("attributes", start.elapsed());
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.gear_beam(build, pools, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("gear", start.elapsed());
            }
            gear_done = true;
            if debug {
                eprintln!(
                    "[search] restart {restart} pass {pass} gear done, evals {evals}, elapsed {:.1}s",
                    start.elapsed().as_secs_f64()
                );
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.set_repair(build, pools, items, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("set_repair", start.elapsed());
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            // Affixes depend on the final items, so they are picked after
            // the beam and set_repair, never during the item scan.
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.pick_affixes(build, evals, deadline);
            if let Some(start) = phase_start {
                self.record_initializer_phase("affixes", start.elapsed());
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let phase_start = self.telemetry_enabled.then(Instant::now);
            self.spend_remaining(build);
            if let Some(start) = phase_start {
                self.record_initializer_phase("spend", start.elapsed());
            }
            if debug {
                eprintln!(
                    "[search] restart {restart} pass {pass} done, pass took {:.1}s",
                    pass_start.elapsed().as_secs_f64()
                );
            }
        }
        gear_done
    }

    /// The skill/mastery point budget of the current run: the configured
    /// instance budget when set, else the level-derived
    /// budget.
    fn skill_budget(&self) -> u32 {
        self.cfg
            .skill_budget
            .unwrap_or_else(|| charsheet::skill_points_total(self.cfg.level))
    }

    fn char_config(&self, build: &Build) -> CharConfig {
        CharConfig::from_allocations(self.cfg.level, build.attributes, build.mastery)
    }

    fn random_init(&mut self, seed_shift: u32) -> Build {
        self.rng = StdRng::seed_from_u64(self.cfg.seed + seed_shift as u64);
        let mut build = Build {
            level: self.cfg.level,
            classes: self.cfg.classes,
            mastery: [0, 0],
            attributes: [0, 0, 0],
            main_skill: self.cfg.main_skill.clone(),
            ..Default::default()
        };
        // Split mastery ~50/50 (budget 100 total for both at level 100; the
        // configured instances scope the budget instead).
        let total = self.skill_budget();
        let mut budget = total as i32;
        for i in 0..2 {
            let m = self.rng.gen_range(35..=50);
            build.mastery[i] = m;
            budget -= m as i32;
        }
        // Max out the main skill and its tree modifiers first, then sprinkle
        // the rest.
        let mut exclusive_planted = false;
        if let Some(ms) = &self.cfg.main_skill
            && let Some(skill) = self.ev.find_skill(ms)
        {
            let mut targets: Vec<&str> = vec![ms.as_str()];
            targets.extend(skill.modifiers.iter().map(|s| s.as_str()));
            for t in targets {
                let cap = self
                    .ev
                    .find_skill(t)
                    .map(|s| s.max_level.min(budget as u8))
                    .unwrap_or(0);
                if cap > 0 {
                    let pts = if t == ms.as_str() {
                        cap
                    } else {
                        self.rng.gen_range(cap / 2..=cap)
                    };
                    if self.ev.find_skill(t).is_some_and(|s| s.exclusive) {
                        exclusive_planted = true;
                    }
                    build.skills.points.insert(t.to_string(), pts);
                    budget -= pts as i32;
                }
            }
        }
        // Allocate a few points to random skills of both classes. When an
        // actives range or a button-burden ceiling is configured, do not
        // plant points in more skills than the ceiling allows, so the search
        // starts inside the range. Never plant points in more than one
        // exclusive skill.
        let max_active = self.cfg.constraints.actives_range.map(|(_, m)| m);
        let max_rotation = self.cfg.constraints.max_rotation_buttons;
        let max_ground = self.cfg.constraints.max_ground_targeted;
        let mut active_count = 0u16;
        let mut rotation_count = 0u16;
        let mut ground_count = 0u16;
        for (i, class) in self.cfg.classes.iter().enumerate() {
            let tree = self.ev.tree(*class);
            for skill in &tree.skills {
                if budget <= 0 {
                    break;
                }
                let req = skill.mastery_req as u16;
                if build.mastery[i] < req {
                    continue;
                }
                if gd_model::skills::is_active_skill(&skill.type_name)
                    && max_active.is_some_and(|max| active_count >= max)
                {
                    continue;
                }
                let button = gd_model::skills::button_class(skill);
                if button == gd_model::skills::ButtonClass::Rotation
                    && max_rotation.is_some_and(|max| rotation_count >= max)
                {
                    continue;
                }
                if (skill.clear_meta.ground_targeted || skill.targeting_mode_point)
                    && max_ground.is_some_and(|max| ground_count >= max)
                {
                    continue;
                }
                if skill.exclusive && exclusive_planted {
                    continue;
                }
                let max = skill.max_level.min(budget as u8);
                if max == 0 {
                    continue;
                }
                let pts = self.rng.gen_range(0..=max.min(8));
                if pts > 0 {
                    if gd_model::skills::is_active_skill(&skill.type_name) {
                        active_count += 1;
                    }
                    if button == gd_model::skills::ButtonClass::Rotation {
                        rotation_count += 1;
                    }
                    if skill.clear_meta.ground_targeted || skill.targeting_mode_point {
                        ground_count += 1;
                    }
                    if skill.exclusive {
                        exclusive_planted = true;
                    }
                    build.skills.points.insert(skill.path.clone(), pts);
                    budget -= pts as i32;
                }
            }
        }
        // Attributes: spread mostly physique.
        let attr_pts = charsheet::attribute_points_total(self.cfg.level) as i32;
        let p = self.rng.gen_range(0..=attr_pts);
        let rest = attr_pts - p;
        build.attributes[0] = p as u16;
        build.attributes[1] = (rest / 2) as u16;
        build.attributes[2] = (rest - rest / 2) as u16;
        self.seed_policy(&mut build);
        if self.effective_policy().is_some()
            && !self.policy_is_valid(&build)
            && let Some(baseline) = self.policy_baseline_seed()
        {
            return baseline;
        }
        build
    }

    /// Beam search over gear slots. Sets couple slots, so we keep a beam of
    /// partial builds and evaluate each slot's candidates against the beam.
    ///
    /// Set handling is exact: every beam state tracks the equipped piece count
    /// per set, and each candidate's score folds the *current* tier
    /// (`SetRecord::stats[count - 1]`) for every equipped set. A piece that
    /// raises a count to a higher tier replaces the lower tier rather than
    /// accumulating it, so a narrow beam can keep individually weak pieces
    /// whose completed set wins.
    ///
    /// The fast path folds the set stat tier into its score base and calls the
    /// set-aware evaluator entry point, so the matching conversion tier is
    /// included as well.
    fn gear_beam(&mut self, build: &mut Build, pools: &Pools, evals: &mut u64, deadline: Instant) {
        self.gear_beam_with_addon_stage(build, pools, evals, deadline, None);
    }

    /// Scope-3 gear search.  Evaluate each permitted base against the complete
    /// incumbent build, then let the affix pass choose the best legal pair.
    /// The ordinary beam intentionally scores partial prefixes and is useful
    /// for unconstrained search, but that is the wrong proposal boundary for
    /// a replacement-only scoped run: requirements and survival rank must see
    /// every frozen slot and addon.
    fn optimize_gear_local(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        evals: &mut u64,
        deadline: Instant,
    ) {
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        for slot in [Slot::Ring1, Slot::Ring2, Slot::Medal] {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let original = build.clone();
            let mut best = original.clone();
            let mut best_rank = self.optimize_rank(&self.eval(&best));
            let pool = pools.items[items::slot_index(slot)].clone();
            for item_id in pool {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break;
                }
                let Some(item) = self.ev.items.items.get(item_id as usize) else {
                    continue;
                };
                let mut candidate = original.clone();
                candidate.gear.items.insert(slot, item.path.clone());
                candidate.gear.prefix.remove(&slot);
                candidate.gear.suffix.remove(&slot);
                candidate.gear.ascended.remove(&slot);
                if !loadout_legal(self.ev.items, &candidate.gear.items)
                    || !self.gear_requirements_met(&candidate)
                    || !validator.is_valid(&candidate)
                    || !self.policy_is_valid(&candidate)
                {
                    self.record_pre_evaluation_rejection("optimize_gear_local_illegal");
                    continue;
                }
                *evals += 1;
                let rank = self.optimize_rank(&self.eval(&candidate));
                if rank > best_rank {
                    best_rank = rank;
                    best = candidate;
                }
            }
            *build = best;
        }
        // Affixes are evaluated after the base choice and against the same
        // complete build.  `pick_affix_best` uses OptimizeRank for every
        // proposal, including the empty pair incumbent.
        self.pick_affixes(build, evals, deadline);
    }

    /// Exhaustive attribute proposals for scoped optimize.  The allocator is
    /// also used by the ordinary search, but its aggregate score is not the
    /// strict survival ordering required at this boundary.
    fn attributes_optimize_exact(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        let total = self
            .cfg
            .attribute_budget
            .unwrap_or_else(|| charsheet::attribute_points_total(self.cfg.level));
        let original = build.clone();
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        let mut best = original.clone();
        let mut best_rank = self.optimize_rank(&self.eval(&best));
        for physique in 0..=total {
            for cunning in 0..=total - physique {
                if Instant::now() >= deadline || self.out_of_budget() {
                    *build = best;
                    return;
                }
                let mut candidate = original.clone();
                candidate.attributes = [
                    physique as u16,
                    cunning as u16,
                    (total - physique - cunning) as u16,
                ];
                if !validator.is_valid(&candidate)
                    || !self.gear_requirements_met(&candidate)
                    || !self.policy_is_valid(&candidate)
                {
                    continue;
                }
                *evals += 1;
                let rank = self.optimize_rank(&self.eval(&candidate));
                if rank > best_rank {
                    best_rank = rank;
                    best = candidate;
                }
            }
        }
        *build = best;
    }

    fn gear_beam_with_addon_stage(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        evals: &mut u64,
        deadline: Instant,
        addon_stage: Option<&mut crate::alns::ActionStageTelemetry>,
    ) {
        self.legacy_telemetry_update(|telemetry| telemetry.gear_phase_calls += 1);
        use rayon::prelude::*;
        let original = self.effective_policy().map(|_| build.clone());
        let phase_start = Instant::now();
        let debug = gd_evaluator::build::dbg_enabled();
        let eval_count = std::sync::atomic::AtomicU64::new(0);
        // Set by the first worker that observes the deadline mid-scan, so the
        // whole per-slot scan stops together instead of only the prefix that
        // tripped it. Leaving it unset keeps the scan fully deterministic.
        let stop = std::sync::atomic::AtomicBool::new(false);
        // This pass's per-slot runner-up retention. Cleared per
        // pass so a deadline-interrupted pass never leaves stale entries.
        self.runner_ups.clear();
        // Per-slot best ranks, keyed by candidate item id, gathered during
        // the slot scans; `chosen` is resolved against the pass-final build
        // after the beam completes.
        let mut retained: Vec<(Slot, HashMap<u32, RankKey>)> = Vec::new();
        let cfg = self.char_config(build);
        // Lock-bound slots are re-decided each pass instead of frozen.
        // Their pools are restricted to items matching the same lock
        // fragments, so a pinned tier can climb to a better tier without
        // ever dropping the lock, including when a higher-level tier exists.
        // Snapshot the fragments before the slots are cleared.
        let lock_fragments: HashMap<Slot, Vec<String>> = SLOTS
            .iter()
            .copied()
            .filter_map(|s| {
                let frags = self.lock_fragments_for(build.gear.items.get(&s)?);
                (!frags.is_empty()).then_some((s, frags))
            })
            .collect();
        for slot in SLOTS {
            // Optimize mode: an exact-gear slot is never re-decided (its
            // item survives; the addon layer stays re-decidable below).
            if self.base_item_fixed(build, *slot) {
                self.clear_free_addons(build, *slot);
                continue;
            }
            build.gear.items.remove(slot);
            self.clear_free_addons(build, *slot);
            let policy = self.effective_policy();
            if !policy.is_some_and(|p| p.gear.prefix.contains_key(slot)) {
                build.gear.prefix.remove(slot);
            }
            if !policy.is_some_and(|p| p.gear.suffix.contains_key(slot)) {
                build.gear.suffix.remove(slot);
            }
            if !policy.is_some_and(|p| p.gear.ascended.contains_key(slot)) {
                build.gear.ascended.remove(slot);
            }
        }
        if !self.slot_gear_fixed(build, Slot::Relic) {
            build.gear.relic_bonus = None;
        }
        // Base dense stats without any re-decidable gear: every slot is
        // re-decided by the beam below (lock-bound slots from their
        // fragment-filtered pools; optimize-mode exact-gear slots are
        // skipped above and fold in below like kept candidates).
        let mut base0 = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base0, self.ev.vocab, &cfg);
        let skill_fold = self.ev.fold_skills_scoped(&mut base0, &mut [], build);
        self.ev.fold_devotions(&mut base0, &mut [], build);
        // Carry the exact rows already present in the fixed prefix. Each
        // later owned choice extends this sidecar, so duplicate physical
        // copies remain separate beam candidates instead of being rebuilt
        // from the first matching row at the scoring boundary.
        let initial_candidate = if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
            self.cfg
                .initial_candidate
                .as_ref()
                .and_then(|candidate| candidate.with_mutated_build(build.clone()).ok())
                .or_else(|| self.candidate_for_build(build).ok().flatten())
        } else {
            None
        };

        // item path -> the set(s) it belongs to, in deterministic order, so a
        // beam state can update its set piece counts when a slot is filled.
        let mut item_sets: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut set_paths: Vec<&String> = self.ev.sets.keys().collect();
        set_paths.sort();
        for sp in set_paths {
            for member in &self.ev.sets[sp].members {
                item_sets
                    .entry(member.as_str())
                    .or_default()
                    .push(sp.as_str());
            }
        }

        // Beam of (build, base WITHOUT set bonuses, set piece counts, folded
        // skill bonuses, external skill damage-%). Set tiers are folded per
        // candidate from the exact counts (see fold_set_tiers), so the stored
        // base never accumulates set bonuses across slots. All slots start
        // empty: lock-bound slots are refilled from their fragment-filtered
        // pools below.
        let mut beam: Vec<BeamState> = vec![(
            build.clone(),
            base0,
            Arc::new(HashMap::new()),
            Arc::new(HashMap::new()),
            Arc::new(skill_fold.combat_stats),
            initial_candidate,
        )];

        for (slot_idx, slot) in SLOTS.iter().enumerate() {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let raw_pool = &pools.items[slot_idx];
            // Optimize mode: an exact-gear slot is never re-scanned (its
            // item survives in every beam state).
            if self.base_item_fixed(build, *slot) {
                continue;
            }
            if raw_pool.is_empty() {
                continue;
            }
            // A lock-bound slot scans only the items matching the same
            // lock fragments (every tier of the match), so the beam can climb
            // a pinned tier. The fragment pool is small; skip the pre-filter.
            let pool: Vec<u32> = match lock_fragments.get(slot) {
                Some(frags) => raw_pool
                    .iter()
                    .copied()
                    .filter(|&id| {
                        let name = self.ev.items.items[id as usize].name.to_ascii_lowercase();
                        frags.iter().all(|f| name.contains(f))
                    })
                    .collect(),
                // Eager pre-filter: keep the top-K cheap-scored items plus
                // set/conversion/+skill exempts. Cuts pool size before the
                // expensive exact evaluations. Owned sources skip this
                // base-only projection: the physical row's affixes,
                // addons, and imported rolls can dominate its base score.
                None if matches!(self.cfg.search_source, SearchSource::Owned { .. }) => {
                    raw_pool.clone()
                }
                None => slot_candidates(self, self.ev.items, raw_pool),
            };
            if self.initializer_active {
                let slot_name = format!("{slot:?}");
                self.record_initializer_pool(format!("gear.raw.{slot_name}"), raw_pool.len());
                self.record_initializer_pool(format!("gear.retained.{slot_name}"), pool.len());
                let reason = if lock_fragments.contains_key(slot) {
                    "gear_lock_fragment_filter"
                } else {
                    "gear_cheap_projection_filter"
                };
                self.record_pre_evaluation_rejections(
                    reason,
                    raw_pool.len().saturating_sub(pool.len()),
                );
            }
            let choices: Vec<(u32, Option<gd_model::inventory::OwnedItemInstance>)> = match &self
                .cfg
                .search_source
            {
                SearchSource::Hypothetical => pool.iter().copied().map(|id| (id, None)).collect(),
                SearchSource::Owned { items: owned, .. } => pool
                    .iter()
                    .copied()
                    .flat_map(|id| {
                        let path = self.ev.items.items[id as usize].path.as_str();
                        owned
                            .iter()
                            .filter(move |row| row.base_record == path)
                            .filter(|row| self.owned_row_matches_locked_layers(*slot, row, build))
                            .cloned()
                            .map(move |row| (id, Some(row)))
                    })
                    .collect(),
            };
            if matches!(self.cfg.search_source, SearchSource::Owned { .. }) && choices.is_empty() {
                self.record_pre_evaluation_rejection("owned_source_no_physical_choice");
                continue;
            }
            if gd_evaluator::build::dbg_enabled() {
                let exempts = pool
                    .iter()
                    .filter(|&&id| {
                        let item = &self.ev.items.items[id as usize];
                        self.set_members.contains(&item.path)
                            || !item.conversions.is_empty()
                            || item
                                .skill_bonuses
                                .iter()
                                .any(|(p, _)| self.is_main_skill_or_mod(p))
                    })
                    .count();
                eprintln!(
                    "[search] slot {slot:?}: raw {} prefiltered {} ({} exempt){}",
                    raw_pool.len(),
                    pool.len(),
                    exempts,
                    if lock_fragments.contains_key(slot) {
                        " lock-fragment pool"
                    } else {
                        ""
                    }
                );
            }
            let mut next: Vec<BeamState> = Vec::new();
            let targets = self.ensemble_targets();
            let ev = &self.ev;
            let beam_cfg = self.cfg.beam_width;
            let slot_start = Instant::now();
            let scan_prefix = |(task_idx, (b, base, counts, folded, ext, prefix_candidate)): (
                usize,
                &BeamState,
            )| {
                let task_start = Instant::now();
                // Per-slot exhaustive scan with the beam prefix fixed.
                let mut scored: Vec<ScoredBeamState> =
                    Vec::with_capacity(choices.len() + usize::from(*slot == Slot::OffHand));
                // One scratch buffer per prefix for the per-candidate
                // set-tier fold: the candidate's base is copied into it
                // (memcpy, no allocation) instead of cloned per item.
                let mut base_work: Vec<f32> = vec![0.0; base.len()];
                let mut scratch: Vec<f32> = vec![0.0; base.len()];
                // Caller-owned buffer for the eval's 60KB skill-base
                // overlay (see main_skill_dps_inner): per-prefix, reused
                // by every candidate of this scan.
                let mut eval_scratch: Vec<f32> = Vec::new();
                // The candidate build is the prefix build with this item
                // equipped. It is cloned ONCE per prefix and the gear map
                // is swapped in place per item (scoring only reads it);
                // kept candidates are cloned when materialized after the
                // sort — never per evaluated item.
                let mut cand = b.clone();
                // A legal two-handed loadout has no offhand. Keep that
                // state as an explicit candidate instead of dropping the
                // entire beam prefix when every offhand item is illegal.
                // A lock-bound offhand offers no empty state: leaving it
                // empty violates the lock, and its fragment pool always
                // contains the incumbent.
                if *slot == Slot::OffHand
                    && !lock_fragments.contains_key(slot)
                    && !self.out_of_budget()
                {
                    if !self.policy_is_valid(b) {
                        return (Vec::new(), Vec::new());
                    }
                    if let Some(budget) = &self.joint_work_budget
                        && !budget.reserve()
                    {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        return (Vec::new(), Vec::new());
                    }
                    eval_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.ev.cache.record_allocator_probe();
                    base_work.copy_from_slice(base);
                    scratch.copy_from_slice(&base_work);
                    fold_set_tiers(&mut scratch, counts, ev.sets);
                    self.observe_proposal_hash(b);
                    let results = ev.score_targets_with_sets(
                        &scratch,
                        &[],
                        b,
                        &targets,
                        ext,
                        &mut eval_scratch,
                    );
                    let out = self.bundle_results(results, None, &b.gear.items, Some(b));
                    scored.push((
                        self.rank(&out),
                        u32::MAX,
                        None,
                        counts.clone(),
                        folded.clone(),
                    ));
                }
                for (item_idx, (item_id, owned_row)) in choices.iter().enumerate() {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    // Periodically check the wall clock so the scan stops at
                    // a fine granularity; per-item checks would otherwise be
                    // pure overhead relative to the (cheap) atomic read.
                    if item_idx & 255 == 0 && Instant::now() >= deadline || self.out_of_budget() {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                    let item = &ev.items.items[*item_id as usize];
                    cand.gear.items.insert(*slot, item.path.clone());
                    if let Some(row) = owned_row {
                        if row.prefix_record.is_empty() {
                            cand.gear.prefix.remove(slot);
                        } else {
                            cand.gear.prefix.insert(*slot, row.prefix_record.clone());
                        }
                        if row.suffix_record.is_empty() {
                            cand.gear.suffix.remove(slot);
                        } else {
                            cand.gear.suffix.insert(*slot, row.suffix_record.clone());
                        }
                        if row.component_record.is_empty() {
                            cand.gear.component.remove(slot);
                        } else {
                            cand.gear
                                .component
                                .insert(*slot, row.component_record.clone());
                        }
                        if row.augment_record.is_empty() {
                            cand.gear.augment.remove(slot);
                        } else {
                            cand.gear.augment.insert(*slot, row.augment_record.clone());
                        }
                        if row.ascended_affix_record.is_empty() {
                            cand.gear.ascended.remove(slot);
                        } else {
                            cand.gear
                                .ascended
                                .insert(*slot, row.ascended_affix_record.clone());
                        }
                        if *slot == Slot::Relic {
                            cand.gear.relic_bonus = (!row.relic_completion_bonus_record.is_empty())
                                .then(|| row.relic_completion_bonus_record.clone());
                        }
                        cand.rolls.insert(
                            slot.name().to_string(),
                            gd_model::build_spec::SlotRollSeeds {
                                item_seed: row.item_seed,
                                component_seed: row.component_seed,
                                augment_seed: row.augment_seed,
                                seed_rerolls: row.seed_rerolls,
                                affix_rerolls: row.affix_rerolls,
                            },
                        );
                    }
                    if !self.policy_is_valid_partial(&cand) {
                        self.record_pre_evaluation_rejection("policy_partial");
                        cand.gear.items.remove(slot);
                        continue;
                    }
                    if !item_requirements_met(item, base, ev.vocab, self.cfg.level) {
                        self.record_pre_evaluation_rejection("item_requirements");
                        cand.gear.items.remove(slot);
                        continue;
                    }
                    // Basic loadout legality: a two-handed main-hand weapon
                    // cannot share the loadout with an offhand item.
                    if !loadout_legal(ev.items, &cand.gear.items) {
                        self.record_pre_evaluation_rejection("loadout_illegal");
                        cand.gear.items.remove(slot);
                        continue;
                    }
                    // The candidate base (set-free) is built in the
                    // per-prefix scratch with plain memcpys, so the hot
                    // loop performs no per-item allocations; kept
                    // candidates clone the scratch when pushed.
                    base_work.copy_from_slice(base);
                    ev.fold_slot_stats(
                        &mut base_work,
                        &mut [],
                        &item.stats,
                        *slot,
                        item.jitter,
                        None,
                    );
                    // Update the equipped piece counts for the set(s) this
                    // item belongs to (`item_sets` is built from the db's
                    // set records, so every listed set path is valid).
                    // Only a candidate that actually equips a set piece
                    // pays for a map clone; everything else bumps the Arc.
                    let mut counts_c = counts.clone();
                    if let Some(sets) = item_sets.get(item.path.as_str()) {
                        let owned = Arc::make_mut(&mut counts_c);
                        for &sp in sets {
                            let n = owned.get(sp).copied().unwrap_or(0) + 1;
                            owned.insert(sp.to_string(), n);
                        }
                    }
                    // Fold the +skill deltas of the candidate item for the
                    // main skill and its modifiers (their flat/% stats are
                    // level-dependent and drive the DPS ranking).
                    let mut folded_c = folded.clone();
                    for (sp, lvl) in &item.skill_bonuses {
                        if !self.is_main_skill_or_mod(sp) {
                            continue;
                        }
                        let Some(sk) = ev.find_skill(sp) else {
                            continue;
                        };
                        let pts = cand.skills.points.get(sp).copied().unwrap_or(0);
                        if pts == 0 {
                            continue;
                        }
                        let old_bonus = folded_c.get(sp).copied().unwrap_or(0);
                        let new_bonus = old_bonus + lvl;
                        let old_lvl = (pts + old_bonus).min(sk.ultimate);
                        let new_lvl = (pts + new_bonus).min(sk.ultimate);
                        for &(i, v) in ev.skill_at(sk, old_lvl) {
                            base_work[i as usize] -= v;
                        }
                        for &(i, v) in ev.skill_at(sk, new_lvl) {
                            base_work[i as usize] += v;
                        }
                        Arc::make_mut(&mut folded_c).insert(sp.clone(), new_bonus);
                    }
                    // The score folds each set's *current* tier exactly once
                    // (see fold_set_tiers): a piece that raises the count to
                    // a higher tier replaces the lower tier. The stored
                    // `base_work` stays free of set bonuses so the next
                    // slot's candidates never double-count them.
                    scratch.copy_from_slice(&base_work);
                    fold_set_tiers(&mut scratch, &counts_c, ev.sets);
                    let candidate = prefix_candidate.as_ref().and_then(|candidate| {
                        candidate
                            .with_mutated_build(cand.clone())
                            .ok()
                            .and_then(|candidate| match owned_row.clone() {
                                Some(row) => candidate.with_owned_item(*slot, row).ok(),
                                None => Some(candidate),
                            })
                    });
                    if matches!(self.cfg.search_source, SearchSource::Owned { .. })
                        && candidate.is_none()
                    {
                        self.record_pre_evaluation_rejection("owned_source_incomplete_candidate");
                        cand.gear.items.remove(slot);
                        cand.gear.prefix.remove(slot);
                        cand.gear.suffix.remove(slot);
                        cand.gear.ascended.remove(slot);
                        cand.gear.component.remove(slot);
                        cand.gear.augment.remove(slot);
                        cand.gear.relic_bonus = None;
                        cand.rolls.remove(slot.name());
                        continue;
                    }
                    let score_build = candidate
                        .as_ref()
                        .map(|candidate| &candidate.build)
                        .unwrap_or(&cand);
                    self.observe_proposal_hash(score_build);
                    if let Some(budget) = &self.joint_work_budget
                        && !budget.reserve()
                    {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                    eval_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.ev.cache.record_allocator_probe();
                    let out = if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
                        // The static projection has no imported-roll input.
                        // Owned rows therefore use the centralized evaluator
                        // so each physical copy's candidate-local seeds drive
                        // the beam rank as well as the final score.
                        self.eval(score_build)
                    } else {
                        let results = ev.score_targets_with_sets(
                            &scratch,
                            &[],
                            score_build,
                            &targets,
                            ext,
                            &mut eval_scratch,
                        );
                        self.bundle_results(
                            results,
                            None,
                            &score_build.gear.items,
                            Some(score_build),
                        )
                    };
                    scored.push((
                        self.rank(&out),
                        *item_id,
                        owned_row.clone(),
                        counts_c,
                        folded_c,
                    ));
                    cand.gear.items.remove(slot);
                    cand.gear.prefix.remove(slot);
                    cand.gear.suffix.remove(slot);
                    cand.gear.ascended.remove(slot);
                    cand.gear.component.remove(slot);
                    cand.gear.augment.remove(slot);
                    cand.gear.relic_bonus = None;
                    cand.rolls.remove(slot.name());
                }
                scored.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap());
                if debug {
                    eprintln!(
                        "[search] slot {slot:?} task {task_idx} gear {} done in {:.2}s",
                        b.gear.items.len(),
                        task_start.elapsed().as_secs_f64()
                    );
                }
                // Materialize the survivors only: the kept candidates each
                // get their own Build/state copies (the prefix build plus
                // this item's gear slot and slot stats). The two-handed
                // offhand-empty case is the `u32::MAX` sentinel.
                let retained: Vec<(RankKey, u32)> = scored
                    .iter()
                    .take(RUNNER_UP_CAP)
                    .filter(|(_, item_id, _, _, _)| *item_id != u32::MAX)
                    .map(|(rank, item_id, _, _, _)| (*rank, *item_id))
                    .collect();
                let states: Vec<BeamState> = scored
                    .into_iter()
                    .take(beam_cfg)
                    .map(|(_, item_id, owned_row, counts_c, folded_c)| {
                        if item_id == u32::MAX {
                            return (
                                b.clone(),
                                base.clone(),
                                counts_c,
                                folded_c,
                                ext.clone(),
                                prefix_candidate.clone(),
                            );
                        }
                        let item = &ev.items.items[item_id as usize];
                        let mut cand = b.clone();
                        cand.gear.items.insert(*slot, item.path.clone());
                        if let Some(row) = &owned_row {
                            if row.prefix_record.is_empty() {
                                cand.gear.prefix.remove(slot);
                            } else {
                                cand.gear.prefix.insert(*slot, row.prefix_record.clone());
                            }
                            if row.suffix_record.is_empty() {
                                cand.gear.suffix.remove(slot);
                            } else {
                                cand.gear.suffix.insert(*slot, row.suffix_record.clone());
                            }
                            if row.component_record.is_empty() {
                                cand.gear.component.remove(slot);
                            } else {
                                cand.gear
                                    .component
                                    .insert(*slot, row.component_record.clone());
                            }
                            if row.augment_record.is_empty() {
                                cand.gear.augment.remove(slot);
                            } else {
                                cand.gear.augment.insert(*slot, row.augment_record.clone());
                            }
                            if row.ascended_affix_record.is_empty() {
                                cand.gear.ascended.remove(slot);
                            } else {
                                cand.gear
                                    .ascended
                                    .insert(*slot, row.ascended_affix_record.clone());
                            }
                            if *slot == Slot::Relic {
                                cand.gear.relic_bonus =
                                    (!row.relic_completion_bonus_record.is_empty())
                                        .then(|| row.relic_completion_bonus_record.clone());
                            }
                            cand.rolls.insert(
                                slot.name().to_string(),
                                gd_model::build_spec::SlotRollSeeds {
                                    item_seed: row.item_seed,
                                    component_seed: row.component_seed,
                                    augment_seed: row.augment_seed,
                                    seed_rerolls: row.seed_rerolls,
                                    affix_rerolls: row.affix_rerolls,
                                },
                            );
                        }
                        let mut base_c = base.clone();
                        ev.fold_slot_stats(
                            &mut base_c,
                            &mut [],
                            &item.stats,
                            *slot,
                            item.jitter,
                            None,
                        );
                        let candidate = prefix_candidate.as_ref().and_then(|candidate| {
                            candidate
                                .with_mutated_build(cand.clone())
                                .ok()
                                .and_then(|candidate| match owned_row.clone() {
                                    Some(row) => candidate.with_owned_item(*slot, row).ok(),
                                    None => Some(candidate),
                                })
                        });
                        (cand, base_c, counts_c, folded_c, ext.clone(), candidate)
                    })
                    .collect();
                (states, retained)
            };
            let scored_prefixes: Vec<PrefixScanResult> = if self.joint_work_cap.is_some() {
                beam.iter().enumerate().map(scan_prefix).collect()
            } else {
                beam.par_iter().enumerate().map(scan_prefix).collect()
            };
            // Merge the per-prefix top candidates
            // into a per-slot best-rank map (best rank per item id across
            // every prefix). Pure bookkeeping over the scan's own scores —
            // the beam's decisions above do not read it. A scan the deadline
            // stopped mid-way is skipped entirely.
            if !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let mut best: HashMap<u32, RankKey> = HashMap::new();
                for (_, retained) in &scored_prefixes {
                    for &(rank, item_id) in retained {
                        match best.get(&item_id) {
                            None => {
                                best.insert(item_id, rank);
                            }
                            Some(cur) if rank.0 > cur.0 => {
                                best.insert(item_id, rank);
                            }
                            Some(_) => {}
                        }
                    }
                }
                retained.push((*slot, best));
            }
            for (states, _) in scored_prefixes {
                next.extend(states);
            }
            // Trim the beam to width. Each surviving prefix is re-scored with
            // its exact set tiers folded, so set bonuses drive retention (a
            // completed set must be able to outrank the piece-by-piece sums).
            let targets = self.ensemble_targets();
            let mut trim_scratch: Vec<f32> = Vec::new();
            let mut scored_next: Vec<(RankKey, BeamState)> = next
                .into_iter()
                .filter(|st| {
                    let valid = self.policy_is_valid(&st.0);
                    if !valid {
                        self.record_pre_evaluation_rejection("policy_full");
                    }
                    valid
                })
                .map(|st| {
                    let mut score_base = st.1.clone();
                    fold_set_tiers(&mut score_base, &st.2, self.ev.sets);
                    let rank = if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
                        self.rank(&self.eval(&st.0))
                    } else {
                        let results = self.ev.score_targets_with_sets(
                            &score_base,
                            &[],
                            &st.0,
                            &targets,
                            &st.4,
                            &mut trim_scratch,
                        );
                        self.rank(&self.bundle_results(
                            results,
                            None,
                            &st.0.gear.items,
                            Some(&st.0),
                        ))
                    };
                    (rank, st)
                })
                .collect();
            scored_next.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
            scored_next.truncate(self.cfg.beam_width);
            beam = scored_next.into_iter().map(|(_, st)| st).collect();
            if debug {
                eprintln!(
                    "[search] slot {slot:?} scan took {:.1}s",
                    slot_start.elapsed().as_secs_f64()
                );
            }
        }
        // Best beam build back into `build`.
        if let Some((b, _, _, _, _, _)) = beam.first() {
            *build = b.clone();
        }
        // A deadline-cut scan can end with a lock-bound slot still
        // empty (its scan never ran). Re-equip the locks so a cut pass
        // cannot leak them; the next pass's fragment snapshot then keeps
        // the slot lock-bound.
        let items = self.ev.items;
        self.force_equip_locks(build, items);
        self.candidate_state = beam.first().and_then(|state| {
            state.5.as_ref().and_then(|candidate| {
                candidate
                    .with_mutated_build(build.clone())
                    .ok()
                    .filter(|candidate| {
                        build
                            .gear
                            .items
                            .keys()
                            .all(|slot| candidate.owned_items.contains_key(slot))
                    })
            })
        });
        // Commit the retained runner-ups with each slot's
        // chosen item resolved against the pass-final build (the item the
        // beam ended with; `None` when the slot is empty or a later repair
        // swapped in an item this scan never evaluated).
        let mut slot_ups: Vec<SlotRunnerUps> = Vec::with_capacity(retained.len());
        for (slot, best) in retained {
            let mut runner_ups: Vec<RunnerUp> = best
                .into_iter()
                .map(|(item_id, rank)| RunnerUp { item_id, rank })
                .collect();
            runner_ups.sort_by(|a, b| {
                b.rank
                    .partial_cmp(&a.rank)
                    .unwrap()
                    .then(a.item_id.cmp(&b.item_id))
            });
            runner_ups.truncate(RUNNER_UP_CAP);
            let chosen = build
                .gear
                .items
                .get(&slot)
                .and_then(|p| self.ev.items.by_path.get(p))
                .and_then(|&id| runner_ups.iter().find(|r| r.item_id == id))
                .copied();
            slot_ups.push(SlotRunnerUps {
                slot,
                chosen,
                runner_ups,
            });
        }
        slot_ups.sort_by_key(|s| s.slot as u8);
        self.runner_ups = slot_ups;
        *evals += eval_count.load(std::sync::atomic::Ordering::Relaxed);
        // Per-slot augment/component optimization is independent given gear,
        // so the 13 slots scan in parallel.
        let addon_work_before = addon_stage.as_ref().map(|_| self.work_snapshot());
        let addon_start = addon_stage.as_ref().map(|_| Instant::now());
        let addon_evals = std::sync::atomic::AtomicU64::new(0);
        let picks: Vec<(Slot, Option<String>, Option<String>)> =
            if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
                self.ensure_owned_rows(build, evals, deadline);
                Vec::new()
            } else {
                SLOTS
                    .par_iter()
                    .enumerate()
                    .filter_map(|(slot_idx, slot)| {
                        if Instant::now() >= deadline || self.out_of_budget() {
                            return None;
                        }
                        let best = self.pick_addon_best(
                            *slot,
                            &pools.augments[slot_idx],
                            &pools.components[slot_idx],
                            build,
                            &addon_evals,
                            deadline,
                        );
                        Some((*slot, best.0, best.1))
                    })
                    .collect()
            };
        if let Some(stage) = addon_stage {
            let work = addon_work_before
                .expect("addon boundary snapshot")
                .saturating_delta(self.work_snapshot());
            let wall_time = addon_start.expect("addon boundary timer").elapsed();
            *stage = Self::action_stage_from_work(work, picks.len() as u64, wall_time);
        }
        *evals += addon_evals.load(std::sync::atomic::Ordering::Relaxed);
        for (slot, aug, comp) in picks {
            match aug {
                Some(path) => build.gear.augment.insert(slot, path),
                None => build.gear.augment.remove(&slot),
            };
            match comp {
                Some(path) => build.gear.component.insert(slot, path),
                None => build.gear.component.remove(&slot),
            };
        }
        if debug {
            eprintln!(
                "[search] gear_beam took {:.1}s ({:.0} evals/s)",
                phase_start.elapsed().as_secs_f64(),
                eval_count.load(std::sync::atomic::Ordering::Relaxed) as f64
                    / phase_start.elapsed().as_secs_f64()
            );
        }
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
    }

    /// Is this skill the configured main skill or one of its tree modifiers?
    fn is_main_skill_or_mod(&self, path: &str) -> bool {
        let Some(ms) = &self.cfg.main_skill else {
            return false;
        };
        if path == ms {
            return true;
        }
        self.ev
            .find_skill(ms)
            .map(|sk| sk.modifiers.iter().any(|m| m == path))
            .unwrap_or(false)
    }

    /// Pick augment + component per slot (independent given items). The
    /// pools hold indices into the item db's own `augments`/`components`
    /// collections respectively; `None` means "leave the slot empty".
    ///
    /// Read-only on the build (the caller applies the picks afterwards), so
    /// all slots scan in parallel. The candidate build is cloned once per
    /// slot and its addon maps swapped in place (evaluation only reads).
    /// Addons can carry more than raw sheet stats: they can grant skill
    /// levels and conversions, so the full evaluator is used — a candidate's
    /// +skill bonus must change every affected passive/buff and the main
    /// skill itself before it is ranked. This is the serial hot spot from
    /// the profile (evaluate_target -> fold_skills_scoped ->
    /// gear_skill_bonus -> set_piece_counts), so it runs on all cores now.
    fn pick_addon_best(
        &self,
        slot: Slot,
        aug_pool: &[u32],
        comp_pool: &[u32],
        build: &Build,
        evals: &std::sync::atomic::AtomicU64,
        deadline: Instant,
    ) -> (Option<String>, Option<String>) {
        self.pick_addon_best_with_deadline(
            slot,
            aug_pool,
            comp_pool,
            build,
            evals,
            Some(deadline),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_addon_best_with_deadline(
        &self,
        slot: Slot,
        aug_pool: &[u32],
        comp_pool: &[u32],
        build: &Build,
        evals: &std::sync::atomic::AtomicU64,
        deadline: Option<Instant>,
        limit: Option<u64>,
    ) -> (Option<String>, Option<String>) {
        let (augment_frozen, fixed_augment, component_frozen, fixed_component) = self
            .effective_policy()
            .map(|policy| {
                (
                    policy.augments.frozen.contains_key(&slot),
                    policy.augments.frozen.get(&slot).cloned().flatten(),
                    policy.components.frozen.contains_key(&slot),
                    policy.components.frozen.get(&slot).cloned().flatten(),
                )
            })
            .unwrap_or((false, None, false, None));
        let Some(equipped_item) = build
            .gear
            .items
            .get(&slot)
            .and_then(|path| self.ev.items.by_path.get(path))
            .and_then(|&id| self.ev.items.items.get(id as usize))
        else {
            return (None, None);
        };
        // Slot pools are a coarse index. Weapon addons must additionally
        // match the equipped weapon subtype, and all addons must meet their
        // own level requirement.
        let raw_augments = aug_pool.len();
        let raw_components = comp_pool.len();
        let aug_pool = applicable_addon_ids(
            aug_pool,
            &self.ev.items.augments,
            equipped_item,
            self.cfg.level,
        );
        let comp_pool = applicable_addon_ids(
            comp_pool,
            &self.ev.items.components,
            equipped_item,
            self.cfg.level,
        );
        if self.initializer_active {
            let slot_name = format!("{slot:?}");
            self.record_initializer_pool(format!("addons.augments.raw.{slot_name}"), raw_augments);
            self.record_initializer_pool(
                format!("addons.augments.retained.{slot_name}"),
                aug_pool.len(),
            );
            self.record_initializer_pool(
                format!("addons.components.raw.{slot_name}"),
                raw_components,
            );
            self.record_initializer_pool(
                format!("addons.components.retained.{slot_name}"),
                comp_pool.len(),
            );
            self.record_pre_evaluation_rejections(
                "augment_inapplicable_or_level",
                raw_augments.saturating_sub(aug_pool.len()),
            );
            self.record_pre_evaluation_rejections(
                "component_inapplicable_or_level",
                raw_components.saturating_sub(comp_pool.len()),
            );
        }
        // Re-optimization across coordinate-descent passes must not retain the
        // old addon stats and then add each candidate on top a second time:
        // the candidate starts from the build's gear but without this slot's
        // own addons (the build itself is shared read-only across slots).
        let mut cand = build.clone();
        if !augment_frozen {
            cand.gear.augment.remove(&slot);
        }
        if !component_frozen {
            cand.gear.component.remove(&slot);
        }
        let base = cand;
        let aug_choices: Vec<Option<usize>> = if augment_frozen {
            fixed_augment
                .as_ref()
                .and_then(|path| self.ev.items.augments.iter().position(|a| &a.path == path))
                .map_or_else(|| vec![None], |id| vec![Some(id)])
        } else {
            aug_pool
                .iter()
                .map(|&id| Some(id as usize))
                .chain([None])
                .collect()
        };
        let comp_choices: Vec<Option<usize>> = if component_frozen {
            fixed_component
                .as_ref()
                .and_then(|path| {
                    self.ev
                        .items
                        .components
                        .iter()
                        .position(|a| &a.path == path)
                })
                .map_or_else(|| vec![None], |id| vec![Some(id)])
        } else {
            comp_pool
                .iter()
                .map(|&id| Some(id as usize))
                .chain([None])
                .collect()
        };
        // The aug×comp grid scans as index-ordered chunks, with one scratch
        // candidate and one local best per chunk. The merge uses task order
        // (i-major, j-minor) and preserves first-strictly-better acceptance.
        // Chunking exposes parallel work within a heavy single-slot scan
        // without changing the chosen addons.
        const ADDON_SCAN_CHUNK: usize = 64;
        use rayon::prelude::*;
        let mut tasks: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
        for (ai, _) in aug_choices.iter().enumerate() {
            let mut start = 0;
            while start < comp_choices.len() {
                let end = (start + ADDON_SCAN_CHUNK).min(comp_choices.len());
                tasks.push((ai, start..end));
                start = end;
            }
        }
        let scan = |(ai, range): &(usize, std::ops::Range<usize>)| {
            if deadline.is_some_and(|d| Instant::now() >= d) || self.out_of_budget() {
                return None;
            }
            let mut cand = base.clone();
            let mut local: Option<(OptimizeRank, usize, usize)> = None;
            for ci in range.clone() {
                if deadline.is_some_and(|d| Instant::now() >= d) || self.out_of_budget() {
                    break;
                }
                if !augment_frozen {
                    cand.gear.augment.remove(&slot);
                }
                if !component_frozen {
                    cand.gear.component.remove(&slot);
                }
                if let Some(path) = aug_choices[*ai]
                    .and_then(|i| self.ev.items.augments.get(i))
                    .map(|a| a.path.clone())
                {
                    cand.gear.augment.insert(slot, path);
                }
                if let Some(path) = comp_choices[ci]
                    .and_then(|i| self.ev.items.components.get(i))
                    .map(|c| c.path.clone())
                {
                    cand.gear.component.insert(slot, path);
                }
                let claimed = evals.fetch_update(
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                    |count| limit.map_or(Some(count + 1), |max| (count < max).then_some(count + 1)),
                );
                if claimed.is_err() {
                    self.record_pre_evaluation_rejection("addon_eval_budget");
                    break;
                }
                if let Some(budget) = &self.joint_work_budget
                    && !budget.reserve()
                {
                    self.record_pre_evaluation_rejection("joint_work_budget");
                    break;
                }
                self.ev.cache.record_allocator_probe();
                if !self.policy_is_valid(&cand) {
                    self.record_pre_evaluation_rejection("addon_policy");
                    continue;
                }
                let rank = self.optimize_rank(&self.eval(&cand));
                if local.as_ref().is_none_or(|(current, _, _)| rank > *current) {
                    local = Some((rank, *ai, ci));
                }
            }
            local
        };
        // The opt-in joint branch has a hard allocator-probe cap shared by
        // all downstream stages.  Scan addon choices serially there so two
        // rayon workers cannot both pass the last pre-probe check and
        // overshoot the cap.  The legacy path retains its original parallel
        // scan and ordering.
        let locals: Vec<Option<(OptimizeRank, usize, usize)>> = if self.joint_work_cap.is_some() {
            tasks.iter().map(scan).collect()
        } else {
            tasks.par_iter().map(scan).collect()
        };
        let mut best_rank: Option<OptimizeRank> = None;
        let mut best: (Option<usize>, Option<usize>) = (None, None);
        for (rank, ai, ci) in locals.into_iter().flatten() {
            if best_rank.is_none_or(|current| rank > current) {
                best_rank = Some(rank);
                best = (aug_choices[ai], comp_choices[ci]);
            }
        }
        let augment = if augment_frozen {
            fixed_augment
        } else {
            best.0
                .and_then(|i| self.ev.items.augments.get(i))
                .map(|a| a.path.clone())
        };
        let component = if component_frozen {
            fixed_component
        } else {
            best.1
                .and_then(|i| self.ev.items.components.get(i))
                .map(|c| c.path.clone())
        };
        (augment, component)
    }

    /// Per-slot prefix/suffix scan plus the relic completion-bonus leaf.
    /// Affixes are conditional on the equipped base item, so this runs after
    /// the item beam (and again after `set_repair`, which can swap items).
    /// Every candidate is restricted to the `LootRandomizerTable` pools of the
    /// equipped item's slot/type family, so the search never invents an affix
    /// pair the game cannot roll.
    fn pick_affixes(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
            self.ensure_owned_rows(build, evals, deadline);
            return;
        }
        use rayon::prelude::*;
        let original = self.effective_policy().map(|_| build.clone());
        let eval_count = std::sync::atomic::AtomicU64::new(0);
        let picks: Vec<(Slot, Option<String>, Option<String>)> = SLOTS
            .par_iter()
            .enumerate()
            .filter_map(|(_, slot)| {
                if Instant::now() >= deadline || self.out_of_budget() {
                    return None;
                }
                if self.slot_gear_fixed(build, *slot) {
                    self.record_pre_evaluation_rejection("affix_slot_fixed");
                    return None;
                }
                let (prefix, suffix) = self.pick_affix_best(*slot, build, &eval_count, deadline);
                Some((*slot, prefix, suffix))
            })
            .collect();
        for (slot, prefix, suffix) in picks {
            match prefix {
                Some(path) => build.gear.prefix.insert(slot, path),
                None => build.gear.prefix.remove(&slot),
            };
            match suffix {
                Some(path) => build.gear.suffix.insert(slot, path),
                None => build.gear.suffix.remove(&slot),
            };
        }
        if Instant::now() < deadline && !self.out_of_budget() {
            match self.pick_relic_bonus(build, &eval_count, deadline) {
                Some(path) => build.gear.relic_bonus = Some(path),
                None => build.gear.relic_bonus = None,
            }
        }
        if let Some(original) = original {
            self.rollback_if_policy_invalid(build, original);
        }
        *evals += eval_count.load(std::sync::atomic::Ordering::Relaxed);
    }

    /// Best reachable prefix/suffix pair for one equipped slot, or "leave the
    /// slot empty" if nothing improves the rank. Pools come from the affix
    /// family of the equipped item; candidates are full evaluations because
    /// affixes can grant skills/conversions.
    fn pick_affix_best(
        &self,
        slot: Slot,
        build: &Build,
        evals: &std::sync::atomic::AtomicU64,
        deadline: Instant,
    ) -> (Option<String>, Option<String>) {
        let Some(equipped) = build
            .gear
            .items
            .get(&slot)
            .and_then(|path| self.ev.items.by_path.get(path))
            .and_then(|&id| self.ev.items.items.get(id as usize))
        else {
            return (None, None);
        };
        let families = items::affix_families_for_item(equipped);
        if families.is_empty() {
            return (None, None);
        }
        // Only Common, Magical, and Rare (monster-infrequent) items roll
        // affixes in the game (a common base with affixes is displayed as
        // "magic"); Epics and Legendaries are fixed and must never receive
        // invented prefix/suffix stats.
        if !matches!(
            equipped.classification,
            items::Classification::Common
                | items::Classification::Magical
                | items::Classification::Rare
        ) {
            return (None, None);
        }
        let level = self.cfg.level;
        let mut prefix_pool: Vec<u32> = Vec::new();
        let mut suffix_pool: Vec<u32> = Vec::new();
        for family in &families {
            prefix_pool.extend(self.affix_prefix_pools[family.index()].iter().copied());
            suffix_pool.extend(self.affix_suffix_pools[family.index()].iter().copied());
        }
        prefix_pool.sort_unstable();
        prefix_pool.dedup();
        suffix_pool.sort_unstable();
        suffix_pool.dedup();
        let raw_prefixes = prefix_pool.len();
        let raw_suffixes = suffix_pool.len();
        prefix_pool.retain(|&id| self.ev.items.prefixes[id as usize].reqs[0] <= level);
        suffix_pool.retain(|&id| self.ev.items.suffixes[id as usize].reqs[0] <= level);
        self.record_pre_evaluation_rejections(
            "affix_level_requirement",
            raw_prefixes.saturating_sub(prefix_pool.len())
                + raw_suffixes.saturating_sub(suffix_pool.len()),
        );
        let level_prefixes = prefix_pool.len();
        let level_suffixes = suffix_pool.len();
        // Ascended affixes roll only on base items their ascending table tier
        // allows (rare/epic/legendary vs common/magical); the search must not
        // invent an ascended affix on an ineligible item.
        prefix_pool.retain(|&id| {
            items::ascended_affix_allowed_on(
                self.ev.items,
                &self.ev.items.prefixes[id as usize].path,
                equipped,
            )
        });

        suffix_pool.retain(|&id| {
            items::ascended_affix_allowed_on(
                self.ev.items,
                &self.ev.items.suffixes[id as usize].path,
                equipped,
            )
        });

        let eligible_prefixes = prefix_pool.len();
        let eligible_suffixes = suffix_pool.len();
        self.record_pre_evaluation_rejections(
            "affix_ascended_base_ineligible",
            level_prefixes.saturating_sub(eligible_prefixes)
                + level_suffixes.saturating_sub(eligible_suffixes),
        );

        let k = (self.cfg.beam_width * 4).max(64);
        let prefix_pool = top_affixes(self, &self.ev.items.prefixes, prefix_pool, k);
        let suffix_pool = top_affixes(self, &self.ev.items.suffixes, suffix_pool, k);
        if self.initializer_active {
            let slot_name = format!("{slot:?}");
            self.record_initializer_pool(format!("affixes.prefix.raw.{slot_name}"), raw_prefixes);
            self.record_initializer_pool(format!("affixes.suffix.raw.{slot_name}"), raw_suffixes);
            self.record_initializer_pool(
                format!("affixes.prefix.retained.{slot_name}"),
                prefix_pool.len(),
            );
            self.record_initializer_pool(
                format!("affixes.suffix.retained.{slot_name}"),
                suffix_pool.len(),
            );
        }
        self.record_pre_evaluation_rejections(
            "affix_cheap_projection_filter",
            eligible_prefixes.saturating_sub(prefix_pool.len())
                + eligible_suffixes.saturating_sub(suffix_pool.len()),
        );
        // The candidate starts from the build without this slot's own affixes
        // (the build is shared read-only across slots; the caller applies the
        // picks afterwards).
        let mut cand = build.clone();
        cand.gear.prefix.remove(&slot);
        cand.gear.suffix.remove(&slot);
        let optimize_ranking = self.cfg.search_mode == SearchMode::Optimize;
        let mut best_rank: Option<RankKey> = None;
        let mut best_optimize_rank: Option<OptimizeRank> = None;
        let mut best: (Option<u32>, Option<u32>) = (None, None);
        for (prefix, suffix) in affix_pairs(&prefix_pool, &suffix_pool) {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            if let Some(id) = prefix {
                cand.gear
                    .prefix
                    .insert(slot, self.ev.items.prefixes[id as usize].path.clone());
            }
            if let Some(id) = suffix {
                cand.gear
                    .suffix
                    .insert(slot, self.ev.items.suffixes[id as usize].path.clone());
            }
            evals.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.ev.cache.record_allocator_probe();
            let result = self.eval(&cand);
            if optimize_ranking {
                let rank = self.optimize_rank(&result);
                if best_optimize_rank.is_none_or(|current| rank > current) {
                    best_optimize_rank = Some(rank);
                    best = (prefix, suffix);
                }
            } else {
                let rank = self.rank(&result);
                if best_rank.is_none_or(|current| rank > current) {
                    best_rank = Some(rank);
                    best = (prefix, suffix);
                }
            }
            cand.gear.prefix.remove(&slot);
            cand.gear.suffix.remove(&slot);
        }
        (
            best.0
                .and_then(|id| self.ev.items.prefixes.get(id as usize))
                .map(|a| a.path.clone()),
            best.1
                .and_then(|id| self.ev.items.suffixes.get(id as usize))
                .map(|a| a.path.clone()),
        )
    }

    /// Best legal relic completion-bonus leaf for the equipped relic (or
    /// `None` if no leaf improves the rank). Only leaves reachable from the
    /// relic's `bonusTableName` chain are scanned.
    fn pick_relic_bonus(
        &self,
        build: &Build,
        evals: &std::sync::atomic::AtomicU64,
        deadline: Instant,
    ) -> Option<String> {
        if let Some(expected) = self
            .effective_policy()
            .and_then(|policy| policy.gear.relic_bonus.as_ref())
        {
            return expected.clone();
        }
        let relic = build
            .gear
            .items
            .get(&Slot::Relic)
            .and_then(|path| self.ev.items.by_path.get(path))
            .and_then(|&id| self.ev.items.items.get(id as usize))?;
        let mut candidates: Vec<String> = Vec::new();
        for (field, table) in &relic.links {
            if field != "bonusTableName" {
                continue;
            }
            let Some(leaves) = self.ev.items.relic_bonus_tables.get(table) else {
                continue;
            };
            for leaf in leaves {
                let level_ok = self
                    .ev
                    .items
                    .relic_bonuses
                    .iter()
                    .find(|b| b.path == *leaf)
                    .is_none_or(|b| b.reqs[0] <= self.cfg.level);
                if level_ok && !candidates.iter().any(|c| c == leaf) {
                    candidates.push(leaf.clone());
                } else if !level_ok {
                    self.record_pre_evaluation_rejection("relic_bonus_level_requirement");
                }
            }
        }
        if candidates.is_empty() {
            return None;
        }
        let mut cand = build.clone();
        cand.gear.relic_bonus = None;
        let mut best: Option<String> = None;
        let mut best_rank = self.optimize_rank(&self.eval(&cand));
        for leaf in candidates {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            cand.gear.relic_bonus = Some(leaf.clone());
            evals.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.ev.cache.record_allocator_probe();
            if !self.policy_is_valid(&cand) {
                self.record_pre_evaluation_rejection("relic_bonus_policy");
                cand.gear.relic_bonus = None;
                continue;
            }
            let rank = self.optimize_rank(&self.eval(&cand));
            if rank > best_rank {
                best_rank = rank;
                best = Some(leaf);
            }
        }
        best
    }

    /// Exact skill/mastery allocation: a seeded beam of allocations
    /// refined by greedy local search where every move is decided by the
    /// evaluator's exact rank (see `crate::allocator::SkillAllocator`).
    /// Replaces the retired skill simulated annealer.
    fn skills_exact(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        self.legacy_telemetry_update(|telemetry| telemetry.skills_phase_calls += 1);
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let original = build.clone();
        // Give the allocator a legal policy seed and restore the policy pins
        // after allocation. The allocator can then rank candidates normally,
        // but it cannot silently move an exact or frozen field.
        self.seed_policy(build);
        let mut allocator = SkillAllocator::new(
            &self.ev,
            &self.cfg.constraints,
            self.cfg.objective.clone(),
            self.cfg.baseline,
            self.target(),
            self.cfg.main_skill.as_deref(),
            self.cfg.level,
            self.skill_budget(),
            self.rng.r#gen::<u64>(),
            self.cfg.classes,
        );
        if self.telemetry_enabled {
            allocator.telemetry = Some(self.telemetry.clone());
        }
        if self.pass_index > 0 {
            // Later coordinate passes refine the first pass's allocation
            // with a narrower scan (gear +skill bonuses may have raised
            // effective levels, so the main line is re-validated).
            allocator.refine = true;
            allocator.beam_width = 3;
            allocator.max_rounds = 4;
            allocator.improvements_per_round = 2;
        }
        allocator.eval_limit = self
            .joint_remaining_evaluator_requests()
            .map(|remaining| evals.saturating_add(remaining));
        let mut result = allocator.allocate(build, evals, deadline);
        self.seed_policy(&mut result);
        if self.policy_is_valid(&result) {
            *build = result;
        } else {
            *build = original;
        }
    }

    /// The exact attribute allocator with the run's configured budget (the
    /// refinement measurement compares the
    /// oracle's frontier sample against; identical construction to
    /// `attributes_exact`).
    fn attribute_allocator(&self) -> AttributeAllocator<'_> {
        let mut allocator = AttributeAllocator::new(
            &self.ev,
            &self.cfg.constraints,
            self.cfg.objective.clone(),
            self.cfg.baseline,
            self.target(),
            self.cfg.main_skill.as_deref(),
            self.cfg.level,
        );
        allocator.budget = self.cfg.attribute_budget;
        allocator
    }

    /// Exact attribute allocation: exhaustive enumeration of every
    /// legal distribution of the attribute budget, each evaluated exactly
    /// with gear requirements enforced (see
    /// `crate::allocator::AttributeAllocator`). Replaces the retired
    /// attribute annealer.
    fn attributes_exact(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        self.legacy_telemetry_update(|telemetry| telemetry.attributes_phase_calls += 1);
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let original = build.clone();
        self.seed_policy(build);
        let mut allocator = self.attribute_allocator();
        if self.telemetry_enabled {
            allocator.telemetry = Some(self.telemetry.clone());
        }
        allocator.eval_limit = self
            .joint_remaining_evaluator_requests()
            .map(|remaining| evals.saturating_add(remaining));
        let mut result = allocator.allocate(build, evals);
        self.seed_policy(&mut result);
        if self.policy_is_valid(&result) {
            *build = result;
        } else {
            *build = original;
        }
    }

    /// Devotion layout search: the growing beam (add-only) followed by an
    /// add/remove/swap beam over final layouts, seeded from the growing
    /// beam's result. Both phases score candidates with the evaluator exactly
    /// as today; legality is shared with the validator
    /// ([`gd_model::devotions::DevotionRules`]), so the reported layout is
    /// legal in isolation (no dependence on absent feeders).
    fn devotions_beam(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        self.legacy_telemetry_update(|telemetry| telemetry.devotions_phase_calls += 1);
        self.seed_policy(build);
        if !build.devotions.stars.is_empty() {
            self.devotion_stars_local(build, evals, deadline);
            return;
        }
        if let Some(policy) = self.effective_policy()
            && (policy.devotions.frozen_layout.is_some()
                || (!policy.devotions.required.is_empty()
                    || !policy.devotions.forbidden.is_empty())
                    && !build.devotions.stars.is_empty())
        {
            // A frozen star layout is already complete. A star-only imported
            // layout cannot be extended without creating a mixed canonical
            // representation, so keep the star form.
            return;
        }
        self.growing_devotion_beam(build, evals, deadline);
        self.layout_devotion_search(build, evals, deadline);
        self.seed_policy(build);
    }

    /// Local exact-star moves for imported/manual devotion layouts. Constellation
    /// search cannot consume this representation without creating an invalid
    /// mixed layout, so candidates are built and admitted through the same
    /// validator/policy/evaluator boundary as every other optimize move.
    fn devotion_stars_local(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        let original = build.clone();
        let mut best = build.clone();
        let mut best_rank = self.optimize_rank(&self.eval(build));
        let mut stars = self.ev.star_stats.keys().cloned().collect::<Vec<_>>();
        stars.sort();
        let validator = BuildValidator::new(self.ev.trees, self.ev.items, self.devotion_rules);
        for star in stars {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let mut cand = original.clone();
            if let Some(pos) = cand.devotions.stars.iter().position(|s| s == &star) {
                cand.devotions.stars.remove(pos);
            } else {
                cand.devotions.stars.push(star);
                cand.devotions.stars.sort();
            }
            cand.devotions.points_spent = 0;
            if !validator.is_valid(&cand) || !self.policy_is_valid(&cand) {
                continue;
            }
            *evals += 1;
            let rank = self.optimize_rank(&self.eval(&cand));
            if rank > best_rank {
                best_rank = rank;
                best = cand;
            }
        }
        *build = best;
    }

    /// Beam search over devotion constellations (affinity + point budget).
    /// Add-only: requirements must be met by the affinity pool of the
    /// already-allocated constellations (a constellation's own given affinity
    /// does not count toward its own requirement at allocation time). The
    /// final layout is the search's starting point for the add/remove pass.
    fn growing_devotion_beam(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        // The star-point budget: the standard 55, or the configured
        // instance budget. The layout search below shares the
        // same budget via `self.devotion_rules`.
        let max_pts = self.devotion_rules.budget;
        // Carry over the build's existing constellations with their true
        // point cost and affinity totals.
        let mut aff = [0.0f32; 5];
        let mut pts = 0u32;
        for path in &build.devotions.constellations {
            if let Some(stars) = self.ev.constellations.get(path) {
                pts += stars.len() as u32;
            }
            if let Some(a) = self.ev.affinity.get(path) {
                for k in 0..5 {
                    aff[k] += a[k].0;
                }
            }
        }
        let mut beam: Vec<(Build, [f32; 5], u32)> = vec![(build.clone(), aff, pts)];
        // Each round adds at least one star, so the point budget bounds the
        // number of rounds; we stop as soon as no constellation fits.
        'round: for _round in 0..max_pts {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let mut next: Vec<(Build, [f32; 5], u32)> = Vec::new();
            for (b, aff, pts) in &beam {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break 'round;
                }
                for path in &self.devotion_paths {
                    if Instant::now() >= deadline || self.out_of_budget() {
                        break 'round;
                    }
                    let stars = self.devotion_cost[path];
                    if pts + stars > max_pts {
                        self.record_pre_evaluation_rejection("devotion_point_budget");
                        continue;
                    }
                    if b.devotions.constellations.iter().any(|p| p == path) {
                        self.record_pre_evaluation_rejection("devotion_already_allocated");
                        continue;
                    }
                    let (given, req) = {
                        let a = self.ev.affinity.get(path);
                        match a {
                            Some(a) => (*a, *a),
                            None => ([(0.0, 0.0); 5], [(0.0, 0.0); 5]),
                        }
                    };
                    // Requirements must be met by current affinity.
                    let mut ok = true;
                    for k in 0..5 {
                        if req[k].1 > aff[k] {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        self.record_pre_evaluation_rejection("devotion_affinity_requirement");
                        continue;
                    }
                    // One Crossroads variant per granted color.
                    if self
                        .devotion_rules
                        .crossroads_color(path)
                        .is_some_and(|color| {
                            b.devotions
                                .constellations
                                .iter()
                                .any(|p| self.devotion_rules.crossroads_color(p) == Some(color))
                        })
                    {
                        self.record_pre_evaluation_rejection("devotion_crossroads_duplicate");
                        continue;
                    }
                    let mut cand = b.clone();
                    cand.devotions.constellations.push(path.clone());
                    if !self.policy_is_valid(&cand) {
                        self.record_pre_evaluation_rejection("devotion_policy");
                        continue;
                    }
                    let mut aff2 = *aff;
                    for k in 0..5 {
                        aff2[k] += given[k].0;
                    }
                    *evals += 1;
                    let _result = self.eval(&cand);
                    next.push((cand, aff2, pts + stars));
                }
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            self.record_initializer_pool("devotions.growing.candidates", next.len());
            let mut scored: Vec<(OptimizeRank, (Build, [f32; 5], u32))> = Vec::new();
            for entry in next {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break;
                }
                let rank = self.optimize_rank(&self.eval(&entry.0));
                scored.push((rank, entry));
            }
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
            let mut ranked_next: Vec<(Build, [f32; 5], u32)> =
                scored.into_iter().map(|(_, entry)| entry).collect();
            ranked_next.truncate(self.cfg.beam_width);
            self.record_initializer_pool("devotions.growing.retained", ranked_next.len());
            let next = ranked_next;
            if next.is_empty() {
                break;
            }
            if gd_evaluator::build::dbg_enabled() {
                eprintln!(
                    "[search] devotion round {}: {} candidates, beam {}, top pts {}",
                    _round,
                    next.len(),
                    next.len().min(self.cfg.beam_width),
                    next.first().map_or(0, |s| s.2)
                );
            }
            beam = next;
        }
        if let Some((b, _, _)) = beam.first() {
            *build = b.clone();
        }
        build.devotions.points_spent =
            layout_cost(&build.devotions.constellations, &self.devotion_cost);
    }

    /// Final-layout search with add, remove, and swap moves, seeded with the
    /// growing beam's result.
    ///
    /// A remove is legal only if the remaining layout is legal as a final
    /// layout — a removed feeder's granted affinity may no longer support
    /// dependent stars, and the completed-constellation self-support rule
    /// (a constellation's own given affinity covers its own requirement)
    /// applies. A swap removes a constellation whose removal alone would be
    /// illegal and simultaneously adds a replacement that restores the pool.
    ///
    /// Candidates are deduplicated with a transposition table keyed by the
    /// allocated star set (Zobrist hash, collision-resolved by exact layout
    /// comparison) and pruned by dominance (a layout granting a subset of
    /// stats at higher cost is dominated). Rounds continue until two
    /// consecutive rounds fail to improve the best layout, capped at 8
    /// rounds; every round is deadline-bounded.
    fn carry_non_gear_candidate(
        &self,
        candidate: Option<&CandidateBuild>,
        build: &Build,
    ) -> Option<CandidateBuild> {
        candidate.and_then(|candidate| candidate.with_mutated_build(build.clone()).ok())
    }

    fn eval_with_candidate(
        &self,
        build: &Build,
        candidate: Option<&CandidateBuild>,
    ) -> EvalOutcome {
        if let Some(candidate) = candidate {
            return self
                .evaluate_candidate_outcome(candidate)
                .unwrap_or_else(|error| EvalOutcome::candidate_rejected(error));
        }
        self.eval(build)
    }

    fn layout_devotion_search(&mut self, build: &mut Build, evals: &mut u64, deadline: Instant) {
        const MAX_ROUNDS: u32 = 8;
        const STALL_LIMIT: u32 = 2;
        const PHASE2_BEAM: usize = 16;
        if Instant::now() >= deadline || self.out_of_budget() {
            return;
        }
        let budget = self.devotion_rules.budget;
        let mut seed_layout: Vec<String> = build.devotions.constellations.clone();
        seed_layout.sort();
        let seed_state = DevotionState {
            build: build.clone(),
            candidate: if matches!(self.cfg.search_source, SearchSource::Owned { .. }) {
                self.candidate_for_build(build).ok().flatten()
            } else {
                None
            },
            layout: seed_layout.clone(),
            cost: layout_cost(&seed_layout, &self.devotion_cost),
        };
        let mut seen: HashMap<u64, Vec<Vec<String>>> = HashMap::new();
        // Transposition table: a layout is evaluated once per search; the
        // star set is the key (Zobrist hash, collisions resolved by exact
        // comparison). The rest of the build is fixed during this search, so
        // identical star sets score identically.
        let mut first_seen = |layout: &Vec<String>| -> bool {
            let h = self.devotion_layout_hash(layout);
            let entries = seen.entry(h).or_default();
            if entries.iter().any(|e| e == layout) {
                false
            } else {
                entries.push(layout.clone());
                true
            }
        };
        first_seen(&seed_layout);
        *evals += 1;
        let mut best_rank = self.optimize_rank(
            &self.eval_with_candidate(&seed_state.build, seed_state.candidate.as_ref()),
        );
        let mut best = seed_state.build.clone();
        let mut beam = vec![seed_state];
        let mut stall = 0u32;
        for _round in 0..MAX_ROUNDS {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let mut cands: Vec<DevotionState> = Vec::new();
            for state in &beam {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break;
                }
                // Adds: any constellation that fits and keeps the layout
                // legal (budget, affinity incl. self-support, one Crossroads
                // variant per color).
                for path in &self.devotion_paths {
                    if state.layout.binary_search(path).is_ok() {
                        self.record_pre_evaluation_rejection("devotion_already_allocated");
                        continue;
                    }
                    let cost = state.cost + self.devotion_cost[path];
                    if cost > budget {
                        self.record_pre_evaluation_rejection("devotion_point_budget");
                        continue;
                    }
                    let mut layout = state.layout.clone();
                    let pos = layout.binary_search(path).unwrap_err();
                    layout.insert(pos, path.clone());
                    if !self.devotion_rules.legal(&layout) {
                        self.record_pre_evaluation_rejection("devotion_layout_illegal");
                        continue;
                    }
                    if !first_seen(&layout) {
                        self.record_pre_evaluation_rejection("devotion_duplicate_layout");
                        continue;
                    }
                    let mut cand = state.build.clone();
                    cand.devotions.constellations.push(path.clone());
                    if !self.policy_is_valid(&cand) {
                        self.record_pre_evaluation_rejection("devotion_policy");
                        continue;
                    }
                    let candidate = self.carry_non_gear_candidate(state.candidate.as_ref(), &cand);
                    cands.push(DevotionState {
                        build: cand,
                        candidate,
                        layout,
                        cost,
                    });
                }
                // Removes: legal only when the remaining layout stays legal
                // (no other allocated star depends on the removed
                // constellation's affinity; own-affinity support included).
                for i in 0..state.layout.len() {
                    let mut layout = state.layout.clone();
                    layout.remove(i);
                    if !self.devotion_rules.legal(&layout) {
                        self.record_pre_evaluation_rejection("devotion_layout_illegal");
                        continue;
                    }
                    if !first_seen(&layout) {
                        self.record_pre_evaluation_rejection("devotion_duplicate_layout");
                        continue;
                    }
                    let mut cand = state.build.clone();
                    cand.devotions
                        .constellations
                        .retain(|p| p != &state.layout[i]);
                    let cost = state.cost - self.devotion_cost[&state.layout[i]];
                    if !self.policy_is_valid(&cand) {
                        self.record_pre_evaluation_rejection("devotion_policy");
                        continue;
                    }
                    cands.push(DevotionState {
                        candidate: self.carry_non_gear_candidate(state.candidate.as_ref(), &cand),
                        build: cand,
                        layout,
                        cost,
                    });
                }
                // Swaps: remove a constellation whose removal alone would be
                // illegal and add a replacement in the same move. Two
                // consecutive legal moves can express any swap, so only the
                // dependency-critical removals need the atomic form.
                let criticals: Vec<usize> = (0..state.layout.len())
                    .filter(|&i| {
                        let mut layout = state.layout.clone();
                        layout.remove(i);
                        !self.devotion_rules.legal(&layout)
                    })
                    .collect();
                for &i in &criticals {
                    let out = &state.layout[i];
                    for path in &self.devotion_paths {
                        if state.layout.binary_search(path).is_ok() {
                            self.record_pre_evaluation_rejection("devotion_already_allocated");
                            continue;
                        }
                        let cost = state.cost - self.devotion_cost[out] + self.devotion_cost[path];
                        if cost > budget {
                            self.record_pre_evaluation_rejection("devotion_point_budget");
                            continue;
                        }
                        let mut layout = state.layout.clone();
                        layout.remove(i);
                        let pos = layout.binary_search(path).unwrap_err();
                        layout.insert(pos, path.clone());
                        if !self.devotion_rules.legal(&layout) {
                            self.record_pre_evaluation_rejection("devotion_layout_illegal");
                            continue;
                        }
                        if !first_seen(&layout) {
                            self.record_pre_evaluation_rejection("devotion_duplicate_layout");
                            continue;
                        }
                        let mut cand = state.build.clone();
                        cand.devotions.constellations.retain(|p| p != out);
                        cand.devotions.constellations.push(path.clone());
                        if !self.policy_is_valid(&cand) {
                            self.record_pre_evaluation_rejection("devotion_policy");
                            continue;
                        }
                        cands.push(DevotionState {
                            candidate: self
                                .carry_non_gear_candidate(state.candidate.as_ref(), &cand),
                            build: cand,
                            layout,
                            cost,
                        });
                    }
                }
            }
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let devotion_candidate_count = cands.len();
            self.record_initializer_pool("devotions.layout.candidates", devotion_candidate_count);
            let kept = self.dominate_prune(cands);
            self.record_pre_evaluation_rejections(
                "devotion_dominance_prune",
                devotion_candidate_count.saturating_sub(kept.len()),
            );
            self.record_initializer_pool("devotions.layout.after_dominance", kept.len());
            let mut ranked: Vec<(OptimizeRank, DevotionState)> = Vec::with_capacity(kept.len());
            for state in kept {
                if Instant::now() >= deadline || self.out_of_budget() {
                    break;
                }
                *evals += 1;
                let r = self.optimize_rank(
                    &self.eval_with_candidate(&state.build, state.candidate.as_ref()),
                );
                ranked.push((r, state));
            }
            let mut improved = false;
            for (r, state) in &ranked {
                if *r > best_rank {
                    best_rank = *r;
                    best = state.build.clone();
                    improved = true;
                }
            }
            ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
            ranked.truncate(PHASE2_BEAM.min(self.cfg.beam_width));
            self.record_initializer_pool("devotions.layout.retained", ranked.len());
            if ranked.is_empty() {
                break;
            }
            if gd_evaluator::build::dbg_enabled() {
                eprintln!(
                    "[search] layout round {}: {} candidates after prune, beam {}",
                    _round,
                    ranked.len(),
                    ranked.len().min(PHASE2_BEAM)
                );
            }
            beam = ranked.into_iter().map(|(_, s)| s).collect();
            if improved {
                stall = 0;
            } else {
                stall += 1;
                if stall >= STALL_LIMIT {
                    break;
                }
            }
        }
        *build = best.clone();
        build.devotions.points_spent =
            layout_cost(&best.devotions.constellations, &self.devotion_cost);
    }

    /// Zobrist hash of a layout over its constellations' star sets.
    fn devotion_layout_hash(&self, layout: &[String]) -> u64 {
        let mut h = 0u64;
        for p in layout {
            if let Some(&v) = self.devotion_hash.get(p) {
                h ^= v;
            }
        }
        h
    }

    /// Dominance pruning of one round's candidates: a layout granting a
    /// subset of another layout's stats at equal or higher cost is dominated
    /// and dropped before evaluation. A frontier of non-dominated layouts is
    /// kept; candidates are processed in ascending cost so a dominating
    /// entry always precedes its dominated candidates.
    fn dominate_prune(&self, mut cands: Vec<DevotionState>) -> Vec<DevotionState> {
        cands.sort_by_key(|c| c.cost);
        let mut frontier: Vec<DomEntry> = Vec::new();
        let mut kept: Vec<DevotionState> = Vec::new();
        for cand in cands {
            let stats = self.layout_stats(&cand.layout);
            let dominated = frontier.iter().any(|f| {
                f.cost <= cand.cost
                    && stats_cover(&f.stats, &stats)
                    && (f.cost < cand.cost || !stats_cover(&stats, &f.stats))
            });
            if dominated {
                continue;
            }
            frontier.retain(|f| {
                !(cand.cost <= f.cost
                    && stats_cover(&stats, &f.stats)
                    && (cand.cost < f.cost || !stats_cover(&f.stats, &stats)))
            });
            frontier.push(DomEntry {
                cost: cand.cost,
                stats,
            });
            kept.push(cand);
        }
        kept
    }

    /// Sorted sparse stat vector of a layout: the sum of its constellations'
    /// star stats (`_skill.dbr` payloads excluded, matching `fold_devotions`).
    fn layout_stats(&self, layout: &[String]) -> Vec<(u16, f32)> {
        let mut stats: Vec<(u16, f32)> = Vec::new();
        for p in layout {
            let Some(cstats) = self.devotion_stats.get(p) else {
                continue;
            };
            let mut i = 0usize;
            for &(idx, v) in cstats {
                while i < stats.len() && stats[i].0 < idx {
                    i += 1;
                }
                if i < stats.len() && stats[i].0 == idx {
                    stats[i].1 += v;
                } else {
                    stats.insert(i, (idx, v));
                }
            }
        }
        stats
    }

    /// Try completing sets present in the build (1-piece sets get their other
    /// members swapped in when the target slots are free).
    fn set_repair(
        &mut self,
        build: &mut Build,
        pools: &Pools,
        items: &ItemDb,
        evals: &mut u64,
        deadline: Instant,
    ) {
        let _ = pools;
        // Link through SetRecord.members. Item.itemSetName is a display/tag
        // field in some records and is not guaranteed to equal the set DBR
        // path used as the map key.
        let set_counts: Vec<(&String, Vec<String>)> = self
            .ev
            .sets
            .iter()
            .filter_map(|(set_path, set)| {
                let equipped: Vec<String> = build
                    .gear
                    .items
                    .values()
                    .filter(|path| set.members.contains(path))
                    .cloned()
                    .collect();
                (!equipped.is_empty()).then_some((set_path, equipped))
            })
            .collect();
        let cur_f = self.fitness(&self.eval(build));
        let mut best = build.clone();
        let mut best_f = cur_f;
        // For each set with members, find which slots they occupy and try
        // equipping missing members.
        for (set, members) in set_counts {
            if Instant::now() >= deadline || self.out_of_budget() {
                break;
            }
            let set_rec = self.ev.sets.get(set);
            let Some(set_rec) = set_rec else { continue };
            let mut cand = build.clone();
            let mut changed = false;
            for member in &set_rec.members {
                if members.contains(member) {
                    continue;
                }
                // Never equip a non-player-usable set member (actor
                // equipment with no loot-bearing reference cannot be worn).
                if !items.is_player_usable(member) {
                    self.record_pre_evaluation_rejection("set_member_unusable");
                    continue;
                }
                // Under an item-pool restriction only owned set members
                // may be equipped (owned pieces still count toward the set
                // tiers through the normal fold).
                if self
                    .effective_item_pool()
                    .is_some_and(|pool| !pool.contains(member))
                {
                    self.record_pre_evaluation_rejection("set_member_not_owned");
                    continue;
                }
                // Which slot does this member fit?
                let Some(mut slot) = items
                    .by_path
                    .get(member)
                    .and_then(|&id| items.items.get(id as usize))
                    .map(|i| i.slot)
                else {
                    self.record_pre_evaluation_rejection("set_member_unknown");
                    continue;
                };
                if slot == Slot::Ring1 {
                    let ring1_is_set = cand
                        .gear
                        .items
                        .get(&Slot::Ring1)
                        .is_some_and(|p| set_rec.members.contains(p));
                    slot = if !ring1_is_set {
                        Slot::Ring1
                    } else {
                        Slot::Ring2
                    };
                }
                // Never overwrite a locked slot; rings may fall back to
                // the other ring.
                if self.slot_gear_fixed(&cand, slot) || self.slot_is_locked(&cand, slot) {
                    let alternate = match slot {
                        Slot::Ring1 => Some(Slot::Ring2),
                        Slot::Ring2 => Some(Slot::Ring1),
                        _ => None,
                    };
                    match alternate {
                        Some(alt)
                            if !self.slot_gear_fixed(&cand, alt)
                                && !self.slot_is_locked(&cand, alt) =>
                        {
                            slot = alt
                        }
                        _ => {
                            self.record_pre_evaluation_rejection("set_slot_locked");
                            continue;
                        }
                    }
                }
                if cand.gear.items.get(&slot) != Some(member) {
                    cand.gear.ascended.remove(&slot);
                }
                cand.gear.items.insert(slot, member.clone());
                changed = true;
            }
            if changed && !loadout_legal(items, &cand.gear.items) {
                self.record_pre_evaluation_rejection("set_loadout_illegal");
                continue;
            }
            if changed && !self.gear_requirements_met(&cand) {
                self.record_pre_evaluation_rejection("set_item_requirements");
                continue;
            }
            if changed && self.effective_policy().is_some() && !self.policy_is_valid(&cand) {
                self.record_pre_evaluation_rejection("set_policy");
                continue;
            }
            if changed {
                *evals += 1;
                let f = self.fitness(&self.eval(&cand));
                if f > best_f {
                    best = cand;
                    best_f = f;
                }
            }
        }
        *build = best;
    }

    fn gear_requirements_met(&self, build: &Build) -> bool {
        if build.gear.items.is_empty() {
            return true;
        }
        let cfg = self.char_config(build);
        let mut base = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
        // Active set tiers are part of the equipped character's requirement
        // state. A set bonus can grant the strength/dexterity/intelligence
        // needed by another equipped item, so fold it before checking every
        // item requirement, using the evaluator's canonical set semantics.
        self.ev.fold_sets(&mut base, &mut [], build);
        self.ev.fold_skills(&mut base, &mut [], build);
        self.ev.fold_devotions(&mut base, &mut [], build);
        build.gear.items.values().all(|path| {
            self.ev
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.ev.items.items.get(id as usize))
                .is_some_and(|item| {
                    item_requirements_met(item, &base, self.ev.vocab, self.cfg.level)
                })
        })
    }

    /// The search never reports a build with unspent points: skill/mastery
    /// points are dumped deterministically (main skill tree first, then the
    /// remaining learnable skills, then mastery bars). Attributes are always
    /// fully allocated by construction, so they need no fill. Devotions are
    /// left exactly as `devotions_beam` produced them: the final layout is
    /// the add/remove search's result and may legally spend less than the
    /// 55-point budget (the budget is a ceiling, not a floor).
    pub fn spend_remaining(&mut self, build: &mut Build) {
        self.fill_skills(build);
    }

    fn fill_skills(&mut self, build: &mut Build) {
        let total = self.skill_budget();
        let max_active = self.cfg.constraints.actives_range.map(|(_, m)| m);
        let max_rotation = self.cfg.constraints.max_rotation_buttons;
        let max_ground = self.cfg.constraints.max_ground_targeted;
        fn spent(b: &Build) -> u32 {
            u32::from(b.mastery[0])
                + u32::from(b.mastery[1])
                + b.skills.points.values().map(|&p| u32::from(p)).sum::<u32>()
        }
        fn counts(build: &Build, trees: &[gd_model::skills::ClassTree]) -> (u16, u16, u16) {
            let mut active = 0u16;
            let mut rotation = 0u16;
            let mut ground = 0u16;
            for skill in trees.iter().flat_map(|t| &t.skills) {
                if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0 {
                    continue;
                }
                let button = gd_model::skills::button_class(skill);
                if gd_model::skills::is_active_skill(&skill.type_name) {
                    active += 1;
                }
                if button == gd_model::skills::ButtonClass::Rotation {
                    rotation += 1;
                }
                if skill.clear_meta.ground_targeted || skill.targeting_mode_point {
                    ground += 1;
                }
            }
            (active, rotation, ground)
        }
        // One fill candidate: a skill (or mastery bar) with its metadata.
        // The main skill and its modifiers come first (they drive the
        // damage), then every learnable skill in deterministic order, then
        // the mastery bars. Actives are skipped once the actives-range
        // ceiling is reached; rotation and ground-targeted buttons skip once
        // their ceilings are reached; a second exclusive is never filled.
        struct Candidate {
            priority: u8,
            tree: usize,
            path: String,
            cap: u8,
            mastery_req: u8,
            is_active: bool,
            is_exclusive: bool,
            button: gd_model::skills::ButtonClass,
            ground_targeted: bool,
        }
        impl Candidate {
            fn skill(priority: u8, tree: usize, skill: &gd_model::skills::Skill) -> Self {
                Self {
                    priority,
                    tree,
                    path: skill.path.clone(),
                    cap: skill.max_level,
                    mastery_req: skill.mastery_req,
                    is_active: gd_model::skills::is_active_skill(&skill.type_name),
                    is_exclusive: skill.exclusive,
                    button: gd_model::skills::button_class(skill),
                    ground_targeted: skill.clear_meta.ground_targeted || skill.targeting_mode_point,
                }
            }
            fn mastery(priority: u8, tree: usize, cap: u8) -> Self {
                Self {
                    priority,
                    tree,
                    path: format!("\u{0}mastery{tree}"),
                    cap,
                    mastery_req: 0,
                    is_active: false,
                    is_exclusive: false,
                    button: gd_model::skills::ButtonClass::NotButton,
                    ground_targeted: false,
                }
            }
        }
        let mut candidates: Vec<Candidate> = Vec::new();
        if let Some(ms) = &self.cfg.main_skill
            && let Some(sk) = self.ev.find_skill(ms)
        {
            candidates.push(Candidate::skill(0, 0, sk));
            for m in &sk.modifiers {
                if let Some(s) = self.ev.find_skill(m) {
                    candidates.push(Candidate::skill(1, 0, s));
                }
            }
        }
        for (ci, class) in self.cfg.classes.iter().enumerate() {
            let tree = self.ev.tree(*class);
            for skill in &tree.skills {
                candidates.push(Candidate::skill(2, ci, skill));
            }
            candidates.push(Candidate::mastery(3, ci, tree.mastery.max_level));
        }
        candidates.sort_by(|a, b| {
            (a.priority, a.cap, &a.path)
                .cmp(&(b.priority, b.cap, &b.path))
                .then_with(|| a.tree.cmp(&b.tree))
        });
        loop {
            if spent(build) >= total {
                break;
            }
            let (active, rotation, ground_count) = counts(build, self.ev.trees);
            let mut added = false;
            for c in &candidates {
                if c.path.starts_with('\u{0}') {
                    if build.mastery[c.tree] < u16::from(c.cap) {
                        if self.effective_policy().is_none() {
                            build.mastery[c.tree] += 1;
                            added = true;
                            break;
                        }
                        let mut proposed = build.clone();
                        proposed.mastery[c.tree] += 1;
                        if self.policy_is_valid(&proposed) {
                            *build = proposed;
                            added = true;
                            break;
                        }
                        continue;
                    }
                    continue;
                }
                if build.mastery[c.tree] < u16::from(c.mastery_req) {
                    continue;
                }
                if c.is_active && max_active.is_some_and(|max| active >= max) {
                    continue;
                }
                if c.button == gd_model::skills::ButtonClass::Rotation
                    && max_rotation.is_some_and(|max| rotation >= max)
                {
                    continue;
                }
                if c.ground_targeted && max_ground.is_some_and(|max| ground_count >= max) {
                    continue;
                }
                if c.is_exclusive
                    && self.ev.trees.iter().flat_map(|t| &t.skills).any(|s| {
                        s.exclusive
                            && s.path != c.path
                            && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                    })
                {
                    continue;
                }
                let current = build.skills.points.get(&c.path).copied().unwrap_or(0);
                if current < c.cap {
                    if self.effective_policy().is_none() {
                        build.skills.points.insert(c.path.clone(), current + 1);
                        added = true;
                        break;
                    }
                    let mut proposed = build.clone();
                    proposed.skills.points.insert(c.path.clone(), current + 1);
                    if self.policy_is_valid(&proposed) {
                        *build = proposed;
                        added = true;
                        break;
                    }
                }
            }
            if !added {
                break;
            }
        }
    }
}

/// Eager gear pre-filter. The per-candidate evaluation (sheet + target DPS)
/// is the search's hot loop; per slot we keep only the top-K items by a
/// cheap weighted stat sum (K = 8x beam), plus every item that can matter
/// for reasons the approximation cannot see: set members (weak pieces can
/// complete a set), conversions, and main-skill tree bonuses.
pub(crate) fn slot_candidates(engine: &SearchEngine, items: &ItemDb, pool: &[u32]) -> Vec<u32> {
    let k = (engine.cfg.beam_width * 8).max(64);
    let mut scored: Vec<(f32, u32)> = Vec::with_capacity(pool.len());
    let mut exempt: Vec<u32> = Vec::new();
    for &id in pool {
        let item = &items.items[id as usize];
        if engine.set_members.contains(&item.path)
            || !item.conversions.is_empty()
            || item
                .skill_bonuses
                .iter()
                .any(|(p, _)| engine.is_main_skill_or_mod(p))
        {
            exempt.push(id);
            continue;
        }
        let mut score = 0.0f32;
        for &(i, v) in &item.stats {
            score += v * engine
                .approx_weights
                .get(i as usize)
                .copied()
                .unwrap_or(0.0);
        }
        scored.push((score, id));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(k);
    scored.into_iter().map(|(_, id)| id).chain(exempt).collect()
}

/// Fail-closed lock validation: resolve every lock fragment against
/// the gear pool. A fragment matching zero base items is an error (the
/// search could never satisfy the lock). Under an item-pool restriction
/// the match set is the pool's intersection with the owned base records; a
/// lock whose matches all lie outside the stash fails closed here. The
/// per-lock match lists back the search header's lock lines. Non-player-usable
/// records (actor equipment) never count as lock matches,
/// so a lock that only matches NPC gear fails closed too.
pub fn validate_locks(
    locked: &[LockSpec],
    items: &ItemDb,
    item_pool: Option<&std::collections::HashSet<String>>,
) -> Result<Vec<LockMatch>, String> {
    let mut out = Vec::new();
    for lock in locked {
        let lower = lock.fragment.to_ascii_lowercase();
        let mut matched: Vec<(String, u8, Slot)> = items
            .items
            .iter()
            .filter(|i| items.is_player_usable(&i.path))
            .filter(|i| item_pool.is_none_or(|p| p.contains(&i.path)))
            .filter(|i| i.name.to_ascii_lowercase().contains(&lower))
            .map(|i| (i.name.clone(), i.level, i.slot))
            .collect();
        matched.sort();
        if matched.is_empty() {
            let pool_note = if item_pool.is_some() {
                " (all matching base items lie outside the --item-pool restriction)"
            } else {
                ""
            };
            return Err(format!(
                "lock fragment {:?} matches no base items in the gear pool ({} items){}; \
                 refusing to run a search whose lock can never be satisfied",
                lock.fragment,
                items.items.len(),
                pool_note
            ));
        }
        out.push(LockMatch {
            fragment: lock.fragment.clone(),
            count: lock.count,
            matched,
        });
    }
    Ok(out)
}

/// Build the per-slot candidate pools from the item db.
///
/// `augments`/`components` hold indices into the db's own `augments` and
/// `components` collections (separate from `items`), filtered by each
/// slot's applicability flags. The compatibility loot-pool restriction
/// (`item_pool`) filters only the base-gear pools to owned base records.
/// Exact owned rows supplied through `SearchSource::Owned` constrain the
/// mutable layers themselves.
fn build_pools(items: &ItemDb, item_pool: Option<&std::collections::HashSet<String>>) -> Pools {
    let mut pools = Pools {
        items: std::array::from_fn(|_| Vec::new()),
        augments: std::array::from_fn(|_| Vec::new()),
        components: std::array::from_fn(|_| Vec::new()),
    };
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        pools.items[slot_idx] = items.by_slot[slot_idx]
            .iter()
            .copied()
            .filter(|&id| item_pool.is_none_or(|p| p.contains(&items.items[id as usize].path)))
            .collect();
        for (id, aug) in items.augments.iter().enumerate() {
            if aug
                .augment_slots
                .iter()
                .any(|(flag, enabled)| *enabled && items::flag_matches_slot(flag, *slot))
            {
                pools.augments[slot_idx].push(id as u32);
            }
        }
        for (id, comp) in items.components.iter().enumerate() {
            if comp
                .augment_slots
                .iter()
                .any(|(flag, enabled)| *enabled && items::flag_matches_slot(flag, *slot))
            {
                pools.components[slot_idx].push(id as u32);
            }
        }
    }
    pools
}

/// Per-family prefix/suffix pools derived from the `LootRandomizerTable` leaf
/// maps: every prefix/suffix leaf reachable through a table whose name family
/// matches `AffixFamily` lands in that family's pool. The engine builds these
/// once so the per-slot affix scan never walks the tables again.
fn build_affix_pools(
    items: &ItemDb,
) -> (
    [Vec<u32>; items::AffixFamily::COUNT],
    [Vec<u32>; items::AffixFamily::COUNT],
) {
    let mut prefix_index: HashMap<&str, u32> = HashMap::new();
    for (i, affix) in items.prefixes.iter().enumerate() {
        prefix_index.insert(affix.path.as_str(), i as u32);
    }
    let mut suffix_index: HashMap<&str, u32> = HashMap::new();
    for (i, affix) in items.suffixes.iter().enumerate() {
        suffix_index.insert(affix.path.as_str(), i as u32);
    }
    let mut prefix_pools: [Vec<u32>; items::AffixFamily::COUNT] =
        std::array::from_fn(|_| Vec::new());
    let mut suffix_pools: [Vec<u32>; items::AffixFamily::COUNT] =
        std::array::from_fn(|_| Vec::new());
    let mut tables: Vec<&String> = items.relic_bonus_tables.keys().collect();
    tables.sort();
    for table in tables {
        if table.contains("/completionrelics/") {
            continue;
        }
        let prefix_table = table.contains("/lootaffixes/prefix/");
        let suffix_table = table.contains("/lootaffixes/suffix/");
        if !(prefix_table || suffix_table) {
            continue;
        }
        let families = items::table_affix_families(table.rsplit('/').next().unwrap_or(table));
        for leaf in &items.relic_bonus_tables[table] {
            if prefix_table {
                let Some(&id) = prefix_index.get(leaf.as_str()) else {
                    continue;
                };
                // Ascended leaves are replayed from the imported save, but
                // they are not ordinary loot-randomizer choices. Keeping
                // them out here prevents a normal search from inventing an
                // ascended affix while leaving the database and import
                // diagnostics unchanged.
                if items::affix_ascended_tier(items, leaf).is_some() {
                    continue;
                }
                for family in &families {
                    prefix_pools[family.index()].push(id);
                }
            } else if let Some(&id) = suffix_index.get(leaf.as_str()) {
                if items::affix_ascended_tier(items, leaf).is_some() {
                    continue;
                }
                for family in &families {
                    suffix_pools[family.index()].push(id);
                }
            }
        }
    }
    for pool in prefix_pools.iter_mut().chain(suffix_pools.iter_mut()) {
        pool.sort_unstable();
        pool.dedup();
    }
    (prefix_pools, suffix_pools)
}

/// Cheap pre-score filter for one affix pool: keep the top-K by the same
/// weighted stat sum as the gear pre-filter, plus any affix granting the main
/// skill or one of its modifiers (their stats are level-dependent).
fn top_affixes(
    engine: &SearchEngine,
    db: &[gd_model::items::Item],
    pool: Vec<u32>,
    k: usize,
) -> Vec<u32> {
    let mut exempt: Vec<u32> = Vec::new();
    let mut scored: Vec<(f32, u32)> = Vec::with_capacity(pool.len());
    for id in pool {
        let affix = &db[id as usize];
        if affix
            .skill_bonuses
            .iter()
            .any(|(p, _)| engine.is_main_skill_or_mod(p))
        {
            exempt.push(id);
            continue;
        }
        let mut score = 0.0f32;
        for &(i, v) in &affix.stats {
            score += v * engine
                .approx_weights
                .get(i as usize)
                .copied()
                .unwrap_or(0.0);
        }
        scored.push((score, id));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(k);
    scored.into_iter().map(|(_, id)| id).chain(exempt).collect()
}

/// Every (prefix, suffix) combination for one slot, including "leave empty"
/// for either. Indices into the item db's `prefixes`/`suffixes` collections.
fn affix_pairs<'a>(
    prefix_pool: &'a [u32],
    suffix_pool: &'a [u32],
) -> impl Iterator<Item = (Option<u32>, Option<u32>)> + 'a {
    let prefixes = prefix_pool.iter().copied().map(Some).chain([None]);
    prefixes.flat_map(move |p| {
        let suffixes = suffix_pool.iter().copied().map(Some).chain([None]);
        suffixes.map(move |s| (p, s))
    })
}

fn applicable_addon_ids(
    pool: &[u32],
    addons: &[gd_model::items::Item],
    equipped_item: &gd_model::items::Item,
    level: u32,
) -> Vec<u32> {
    pool.iter()
        .copied()
        .filter(|&id| {
            addons.get(id as usize).is_some_and(|addon| {
                addon.reqs[0] <= level && items::addon_matches_item(addon, equipped_item)
            })
        })
        .collect()
}

/// Every (augment, component) combination for one slot, including "leave
/// empty" for either. The `usize` values are indices into the item db's
/// `augments`/`components` collections.
#[allow(dead_code)]
fn addon_candidates<'a>(
    aug_pool: &'a [u32],
    comp_pool: &'a [u32],
) -> impl Iterator<Item = (Option<usize>, Option<usize>)> + 'a {
    let augs = aug_pool.iter().map(|&id| Some(id as usize)).chain([None]);
    augs.flat_map(move |a| {
        let comps = comp_pool.iter().map(|&id| Some(id as usize)).chain([None]);
        comps.map(move |c| (a, c))
    })
}

/// Data-backed loadout legality, including exact-tier dual-wield grants.
pub(crate) fn loadout_legal(items: &ItemDb, gear: &HashMap<Slot, String>) -> bool {
    items::loadout_legal(items, gear)
}

/// Requirements are checked against the character and already-equipped
/// prefix, before applying the candidate item's own stats. Public so the
/// gear-swap advisor shares the beam's exact eligibility semantics.
pub fn item_requirements_met(
    item: &gd_model::items::Item,
    base: &[f32],
    vocab: &gd_model::vocab::StatVocab,
    level: u32,
) -> bool {
    let stat = |name: &str| {
        vocab
            .get(name)
            .and_then(|i| base.get(i as usize))
            .copied()
            .unwrap_or(0.0)
    };
    level >= item.reqs[0]
        && stat("characterStrength") >= item.reqs[1] as f32
        && stat("characterDexterity") >= item.reqs[2] as f32
        && stat("characterIntelligence") >= item.reqs[3] as f32
}

/// Fold the exact set tier for every equipped set into `base`: each set
/// contributes `SetRecord::stats[count - 1]` exactly once. Folding from the
/// current piece count means a piece that reaches a higher tier *replaces*
/// the lower tier rather than accumulating it, matching the full evaluator's
/// `fold_sets`. Sets are iterated in sorted order for determinism.
pub(crate) fn fold_set_tiers(
    base: &mut [f32],
    counts: &HashMap<String, u32>,
    sets: &HashMap<String, SetRecord>,
) {
    let mut paths: Vec<&String> = counts.keys().collect();
    paths.sort();
    for sp in paths {
        let count = counts[sp];
        if count == 0 {
            continue;
        }
        let Some(rec) = sets.get(sp) else {
            continue;
        };
        if let Some(tier) = rec.stats.get((count as usize).saturating_sub(1)) {
            for &(i, v) in tier {
                base[i as usize] += v;
            }
        }
    }
}

/// Two builds are the same loadout+skills if every searchable field matches.
pub(crate) fn builds_equal(a: &Build, b: &Build) -> bool {
    a.classes == b.classes
        && a.mastery == b.mastery
        && a.attributes == b.attributes
        && a.skills.points == b.skills.points
        && a.devotions.constellations == b.devotions.constellations
        && a.devotions.stars == b.devotions.stars
        && a.devotions.points_spent == b.devotions.points_spent
        && a.gear.items == b.gear.items
        && a.gear.prefix == b.gear.prefix
        && a.gear.suffix == b.gear.suffix
        && a.gear.ascended == b.gear.ascended
        && a.gear.augment == b.gear.augment
        && a.gear.component == b.gear.component
        && a.gear.relic_bonus == b.gear.relic_bonus
        && a.main_skill == b.main_skill
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diverse::DiverseConfig;
    use gd_model::charsheet::Sheet;
    use gd_model::inventory::{InventorySource, OwnedItemInstance};
    use gd_model::items::{
        Classification, GrantLevel, Item, ItemGrant, SetRecord, fill_slots, slot_index,
    };
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::{SparseStat, StatVocab};

    fn empty_db() -> ItemDb {
        ItemDb {
            items: vec![],
            by_path: HashMap::new(),
            augments: vec![],
            components: vec![],
            prefixes: vec![],
            suffixes: vec![],
            relic_bonuses: vec![],
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        }
    }

    #[test]
    fn owned_search_source_requires_fingerprint_and_supports_imported_rolls() {
        let mut cfg = SearchConfig::default();
        cfg.search_source = SearchSource::Owned {
            items: Vec::new(),
            source_fingerprints: BTreeMap::new(),
        };
        assert!(
            cfg.validate_frontier()
                .unwrap_err()
                .contains("fingerprints")
        );
        cfg.search_source = SearchSource::Owned {
            items: Vec::new(),
            source_fingerprints: BTreeMap::from([("stash".to_string(), "sha".to_string())]),
        };
        cfg.roll_mode = gd_model::rolls::RollMode::Imported;
        assert!(cfg.validate_frontier().is_ok());
    }

    #[test]
    fn candidate_evaluation_carries_exact_row_and_seed_identity() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut ring = gear_item("ring", Slot::Ring1, false);
        ring.type_name = "Armor_Jewelry_Ring".into();
        let mut db = db_with(vec![ring], HashMap::new());
        db.items.push(gear_item("unowned-ring", Slot::Ring1, false));
        db.items[1].id = 1;
        db.by_path.insert("unowned-ring".into(), 1);
        db.by_slot[slot_index(Slot::Ring1)].push(1);
        let mut prefix = stat_item("prefix", Slot::Ring1, vec![(life, 400.0)]);
        prefix.jitter = 25.0;
        let ascended = stat_item("ascended", Slot::Ring1, vec![(life, 100.0)]);
        db.prefixes.extend([prefix, ascended]);
        db.affix_by_path.insert("prefix".into(), (0, 0));
        db.affix_by_path.insert("ascended".into(), (0, 1));
        let suffix = stat_item("suffix", Slot::Ring1, vec![(life, 1_000.0)]);
        db.suffixes.push(suffix);
        db.affix_by_path.insert("suffix".into(), (1, 0));
        db.relic_bonus_tables
            .insert("asc-table".into(), vec!["ascended".into()]);
        db.ascended_tables.insert(
            "asc-table".into(),
            items::AscendedTableRule {
                tier: items::AscendedTier::Regular,
                families: vec![items::AscendedFamily::Accessory],
            },
        );
        let trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut build = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        build.gear.items.insert(Slot::Ring1, "ring".into());
        build.gear.prefix.insert(Slot::Ring1, "prefix".into());
        build.gear.ascended.insert(Slot::Ring1, "ascended".into());
        let source = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: 7,
        };
        let row = OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: "ring".into(),
            prefix_record: "prefix".into(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: "ascended".into(),
            ascended_affix_2h_record: String::new(),
            item_seed: 0,
            component_seed: 12,
            augment_seed: 13,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
        };
        let row_for_cfg = row.clone();
        let mut row2_for_cfg = row_for_cfg.clone();
        let source2 = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: 8,
        };
        row2_for_cfg.source = source2.clone();
        row2_for_cfg.instance_id = source2.instance_id();
        row2_for_cfg.item_seed = 1;
        row2_for_cfg.affix_rerolls = 1;
        let source3 = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: 9,
        };
        let mut row3_for_cfg = row_for_cfg.clone();
        row3_for_cfg.source = source3.clone();
        row3_for_cfg.instance_id = source3.instance_id();
        row3_for_cfg.base_record = "unowned-ring".into();
        row3_for_cfg.prefix_record.clear();
        row3_for_cfg.ascended_affix_record.clear();
        row3_for_cfg.suffix_record = "suffix".into();
        row3_for_cfg.item_seed = 2;
        row3_for_cfg.component_seed = 14;
        row3_for_cfg.augment_seed = 15;
        row3_for_cfg.affix_rerolls = 2;
        let candidate = CandidateBuild::from_owned(
            build,
            BTreeMap::from([(Slot::Ring1, row)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let mut cfg = SearchConfig {
            classes: [1, 2],
            // The baseline intentionally has a nominal search setting and
            // no requirement for a BuildSpec roll table. The owned source
            // rows must still supply the exact imported score.
            roll_mode: gd_model::rolls::RollMode::Nominal,
            objective: Objective::Survival(gd_survival::SurvivalConfig::default()),
            constraints: crate::bench::loose_constraints(),
            search_source: SearchSource::Owned {
                items: vec![
                    row_for_cfg.clone(),
                    row2_for_cfg.clone(),
                    row3_for_cfg.clone(),
                ],
                source_fingerprints: BTreeMap::from([("gdia".into(), "db".into())]),
            },
            ..SearchConfig::default()
        };
        cfg.timeout = Duration::from_secs(1);
        let sets = HashMap::new();
        let mut engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), cfg);
        assert_eq!(engine.cfg.roll_mode, gd_model::rolls::RollMode::Nominal);
        assert_eq!(engine.ev.roll_mode, gd_model::rolls::RollMode::Imported);
        assert!(
            engine.ev.imported_slot_rolls.is_empty(),
            "the nominal baseline has no imported roll table"
        );
        assert_eq!(
            engine.build_pools(&db).items[slot_index(Slot::Ring1)],
            vec![0, 1],
            "owned source derives the base pool from exact rows"
        );
        let matched = engine
            .candidate_for_build(&candidate.build)
            .unwrap()
            .unwrap();
        assert_eq!(matched.provenance(), candidate.provenance());
        let evaluated = engine.evaluate_candidate_once(&candidate).unwrap();
        let routed = engine.evaluate_once(&candidate.build);
        assert_eq!(
            routed.result.sheet.life,
            evaluated.outcome.result.sheet.life
        );
        assert_eq!(evaluated.candidate.build.rolls["Ring 1"].item_seed, 0);
        assert_eq!(evaluated.candidate.provenance(), candidate.provenance());
        assert_eq!(
            evaluated.identity_hash,
            gd_evaluator::hashes::combine(
                engine.ev.build_hash(&evaluated.candidate.build),
                candidate.provenance_hash()
            )
        );
        assert!(
            evaluated
                .identity
                .contains(&candidate.provenance_identity())
        );

        let row2 = row2_for_cfg;
        let candidate2 = CandidateBuild::from_owned(
            candidate.build.clone(),
            BTreeMap::from([(Slot::Ring1, row2)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let mut seeded_build = candidate2.build.clone();
        seeded_build.rolls = candidate2.roll_seeds();
        assert_eq!(
            engine
                .candidate_for_build(&seeded_build)
                .unwrap()
                .unwrap()
                .provenance(),
            candidate2.provenance(),
            "candidate-local roll seeds select the matching duplicate physical row"
        );
        let evaluated2 = engine.evaluate_candidate_once(&candidate2).unwrap();
        assert_ne!(
            evaluated.outcome.result.sheet.life, evaluated2.outcome.result.sheet.life,
            "candidate-local seeds must affect the scored result"
        );
        let row3 = row3_for_cfg;
        let candidate3_build = {
            let mut build = candidate.build.clone();
            build.gear.items.insert(Slot::Ring1, "unowned-ring".into());
            build.gear.prefix.remove(&Slot::Ring1);
            build.gear.ascended.remove(&Slot::Ring1);
            build.gear.suffix.insert(Slot::Ring1, "suffix".into());
            build
        };
        let candidate3 = CandidateBuild::from_owned(
            candidate3_build,
            BTreeMap::from([(Slot::Ring1, row3)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let evaluated3 = engine.evaluate_candidate_once(&candidate3).unwrap();
        assert!(
            evaluated3.outcome.result.sheet.life > evaluated2.outcome.result.sheet.life,
            "a lower-base-score owned row must remain reachable through its exact suffix"
        );
        let mut beam_build = candidate.build.clone();
        let pools = engine.build_pools(&db);
        let mut beam_evals = 0;
        engine.gear_beam_with_addon_stage(
            &mut beam_build,
            &pools,
            &mut beam_evals,
            Instant::now() + Duration::from_secs(1),
            None,
        );
        let beam_candidate = engine
            .candidate_state
            .as_ref()
            .expect("owned gear beam retains exact physical provenance");
        let expected_instance = [
            (
                evaluated.outcome.result.sheet.life,
                &candidate.owned_items[&Slot::Ring1].instance_id,
            ),
            (
                evaluated2.outcome.result.sheet.life,
                &candidate2.owned_items[&Slot::Ring1].instance_id,
            ),
            (
                evaluated3.outcome.result.sheet.life,
                &candidate3.owned_items[&Slot::Ring1].instance_id,
            ),
        ]
        .into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap()
        .1;
        assert_eq!(
            &beam_candidate.owned_items[&Slot::Ring1].instance_id,
            expected_instance,
            "gear beam selects the highest-scoring exact physical row"
        );

        // The ALNS repair must apply the complete physical row. Starting
        // from the original ring makes a base-only mutation observably
        // wrong: it would retain the old prefix/Ascended layers.
        engine.candidate_state = Some(candidate.clone());
        engine.gear_swap_cursor = slot_index(Slot::Ring1);
        let mut repaired = candidate.build.clone();
        let mut repair_evals = 0;
        engine.gear_swap_repair(
            &mut repaired,
            &engine.build_pools(&db),
            &mut repair_evals,
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(repaired.gear.items[&Slot::Ring1], "unowned-ring");
        assert_eq!(repaired.gear.suffix[&Slot::Ring1], "suffix");
        assert!(!repaired.gear.prefix.contains_key(&Slot::Ring1));
        assert!(!repaired.gear.ascended.contains_key(&Slot::Ring1));
        assert_eq!(
            repaired.rolls["Ring 1"].item_seed, 2,
            "ALNS carries the selected row's exact roll seed"
        );

        let mut incomplete = candidate.build.clone();
        incomplete.gear.items.insert(Slot::Head, "missing".into());
        let rejected = engine.evaluate_once(&incomplete);
        assert!(rejected.hash.is_none());
        assert!(matches!(
            &rejected.status,
            EvaluationStatus::CandidateRejected(message)
                if message.contains("owned source candidate rejected")
        ));
        assert_eq!(engine.rank(&rejected).0, 0);
        assert!(
            engine
                .archive_point_for_build(&incomplete, &rejected)
                .is_err()
        );
    }

    #[test]
    fn owned_ascended_exact_preserves_duplicate_rows_and_seeded_score() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let ring = gear_item("ring", Slot::Ring1, false);
        let mut db = db_with(vec![ring], HashMap::new());
        let mut prefix = stat_item("records/prefix/owned", Slot::Ring1, vec![(life, 400.0)]);
        prefix.jitter = 25.0;
        let mut ascended = stat_item("records/ascended/owned", Slot::Ring1, vec![(life, 100.0)]);
        ascended.jitter = 50.0;
        db.prefixes.extend([prefix, ascended]);
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_accessory_all.dbr".into(),
            vec!["records/prefix/owned".into()],
        );
        db.relic_bonus_tables
            .insert("asc-table".into(), vec!["records/ascended/owned".into()]);
        db.ascended_tables.insert(
            "asc-table".into(),
            items::AscendedTableRule {
                tier: items::AscendedTier::Regular,
                families: vec![items::AscendedFamily::Accessory],
            },
        );
        let trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut build = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        build.gear.items.insert(Slot::Ring1, "ring".into());
        build
            .gear
            .prefix
            .insert(Slot::Ring1, "records/prefix/owned".into());
        build
            .gear
            .ascended
            .insert(Slot::Ring1, "records/ascended/owned".into());

        let row_for = |gdia_id: i64, seed: u32| OwnedItemInstance {
            instance_id: format!("gdia:db:{gdia_id}"),
            source: InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id,
            },
            position: None,
            base_record: "ring".into(),
            prefix_record: "records/prefix/owned".into(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: "records/ascended/owned".into(),
            ascended_affix_2h_record: String::new(),
            item_seed: seed,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
        };
        let row1 = row_for(21, 0);
        let mut row2 = row_for(22, 1);
        row2.affix_rerolls = 1;
        let candidate1 = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Ring1, row1.clone())]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let candidate2 = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Ring1, row2.clone())]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let cfg = SearchConfig {
            classes: [1, 2],
            objective: Objective::Survival(gd_survival::SurvivalConfig::default()),
            constraints: crate::bench::loose_constraints(),
            roll_mode: gd_model::rolls::RollMode::Imported,
            search_source: SearchSource::Owned {
                items: vec![row2.clone(), row1.clone()],
                source_fingerprints: BTreeMap::from([(String::from("gdia"), String::from("db"))]),
            },
            ..SearchConfig::default()
        };
        let sets = HashMap::new();
        let mut engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), cfg);
        let scored1 = engine.evaluate_candidate_once(&candidate1).unwrap();
        let scored2 = engine.evaluate_candidate_once(&candidate2).unwrap();
        assert_ne!(
            scored1.outcome.result.sheet.life, scored2.outcome.result.sheet.life,
            "duplicate Ascended rows must retain candidate-local seeded scores"
        );
        engine.candidate_state = Some(candidate1.clone());
        let mut ascended_build = build;
        let mut evals = 0;
        engine.ascended_exact(
            &mut ascended_build,
            &db,
            &mut evals,
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(evals, 3, "Ascended scan evaluates baseline and both copies");
        let selected = engine
            .candidate_state
            .as_ref()
            .expect("owned Ascended scan retains exact physical provenance");
        let (expected, expected_score) =
            if scored2.outcome.result.sheet.life > scored1.outcome.result.sheet.life {
                (&row2, scored2.outcome.result.sheet.life)
            } else {
                (&row1, scored1.outcome.result.sheet.life)
            };
        assert_eq!(
            selected.owned_items[&Slot::Ring1].instance_id,
            expected.instance_id
        );
        assert_eq!(
            selected.roll_seeds()["Ring 1"].item_seed,
            expected.item_seed
        );
        let selected_score = engine.evaluate_candidate_once(selected).unwrap();
        assert_eq!(selected_score.outcome.result.sheet.life, expected_score);
    }

    #[test]
    fn hypothetical_ascended_exact_enumerates_tiers_and_respects_locks() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut rare = gear_item("rare-ring", Slot::Ring1, false);
        rare.classification = Classification::Rare;
        let mut common = gear_item("common-ring", Slot::Ring2, false);
        common.classification = Classification::Common;
        let mut regular = gear_item("regular-amulet", Slot::Amulet, false);
        regular.classification = Classification::Magical;
        let mut db = db_with(vec![rare, common, regular], HashMap::new());
        let mut tier1 = stat_item(
            "records/prefix/ascended/tier1",
            Slot::Ring1,
            vec![(life, 1_000.0)],
        );
        tier1.reqs[0] = 100;
        let mut tier2 = stat_item(
            "records/prefix/ascended/tier2",
            Slot::Ring2,
            vec![(life, 900.0)],
        );
        tier2.reqs[0] = 100;
        let mut regular_affix = stat_item(
            "records/prefix/ascended/regular",
            Slot::Amulet,
            vec![(life, 800.0)],
        );
        regular_affix.reqs[0] = 100;
        let mut too_high = stat_item(
            "records/prefix/ascended/too-high",
            Slot::Amulet,
            vec![(life, 2_000.0)],
        );
        too_high.reqs[0] = 101;
        let wrong_family = stat_item(
            "records/prefix/ascended/wrong-family",
            Slot::Amulet,
            vec![(life, 2_000.0)],
        );
        db.prefixes = vec![tier1, tier2, regular_affix, too_high, wrong_family];
        db.relic_bonus_tables.extend([
            (
                "tier1-table".into(),
                vec!["records/prefix/ascended/tier1".into()],
            ),
            (
                "tier2-table".into(),
                vec!["records/prefix/ascended/tier2".into()],
            ),
            (
                "regular-table".into(),
                vec!["records/prefix/ascended/regular".into()],
            ),
            (
                "too-high-table".into(),
                vec!["records/prefix/ascended/too-high".into()],
            ),
            (
                "wrong-family-table".into(),
                vec!["records/prefix/ascended/wrong-family".into()],
            ),
        ]);
        db.ascended_tables.extend([
            (
                "tier1-table".into(),
                items::AscendedTableRule {
                    tier: items::AscendedTier::RareEpicLegendary,
                    families: vec![items::AscendedFamily::Accessory],
                },
            ),
            (
                "tier2-table".into(),
                items::AscendedTableRule {
                    tier: items::AscendedTier::Common,
                    families: vec![items::AscendedFamily::Accessory],
                },
            ),
            (
                "regular-table".into(),
                items::AscendedTableRule {
                    tier: items::AscendedTier::Regular,
                    families: vec![items::AscendedFamily::Accessory],
                },
            ),
            (
                "too-high-table".into(),
                items::AscendedTableRule {
                    tier: items::AscendedTier::Regular,
                    families: vec![items::AscendedFamily::Accessory],
                },
            ),
            (
                "wrong-family-table".into(),
                items::AscendedTableRule {
                    tier: items::AscendedTier::Regular,
                    families: vec![items::AscendedFamily::Armor],
                },
            ),
        ]);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut baseline = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        baseline.gear.items.extend([
            (Slot::Ring1, "rare-ring".into()),
            (Slot::Ring2, "common-ring".into()),
            (Slot::Amulet, "regular-amulet".into()),
        ]);
        let sets = HashMap::new();
        let make_engine = |policy| {
            let cfg = SearchConfig {
                classes: [1, 2],
                level: 100,
                objective: Objective::Survival(gd_survival::SurvivalConfig::default()),
                constraints: crate::bench::loose_constraints(),
                policy,
                ..SearchConfig::default()
            };
            SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), cfg)
        };
        let mut unlocked = make_engine(None);
        let mut unlocked_build = baseline.clone();
        let mut unlocked_evals = 0;
        unlocked.ascended_exact(
            &mut unlocked_build,
            &db,
            &mut unlocked_evals,
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(
            unlocked_evals, 12,
            "three legal tier-local scans plus baselines"
        );
        assert_eq!(
            unlocked_build.gear.ascended.get(&Slot::Ring1),
            Some(&"records/prefix/ascended/tier1".into())
        );
        assert_eq!(
            unlocked_build.gear.ascended.get(&Slot::Ring2),
            Some(&"records/prefix/ascended/tier2".into())
        );
        assert_eq!(
            unlocked_build.gear.ascended.get(&Slot::Amulet),
            Some(&"records/prefix/ascended/tier2".into())
        );
        assert_eq!(
            items::affix_ascended_tier(&db, "records/prefix/ascended/tier1"),
            Some(items::AscendedTier::RareEpicLegendary)
        );
        assert_eq!(
            items::affix_ascended_tier(&db, "records/prefix/ascended/tier2"),
            Some(items::AscendedTier::Common)
        );
        assert_eq!(
            items::affix_ascended_tier(&db, "records/prefix/ascended/regular"),
            Some(items::AscendedTier::Regular)
        );
        assert!(!items::ascended_affix_allowed_on(
            &db,
            "records/prefix/ascended/tier1",
            db.items
                .iter()
                .find(|item| item.path == "common-ring")
                .unwrap()
        ));
        assert!(!items::ascended_affix_allowed_on(
            &db,
            "records/prefix/ascended/tier2",
            &db.items[0]
        ));
        assert!(!items::ascended_affix_allowed_on(
            &db,
            "records/prefix/ascended/wrong-family",
            db.items
                .iter()
                .find(|item| item.path == "regular-amulet")
                .unwrap()
        ));
        let wrong_slot = gear_item("wrong-slot", Slot::Head, false);
        assert!(!items::ascended_affix_allowed_on(
            &db,
            "records/prefix/ascended/regular",
            &wrong_slot
        ));
        assert!(
            db.prefixes
                .iter()
                .find(|affix| affix.path.ends_with("too-high"))
                .unwrap()
                .reqs[0]
                > 100
        );

        let policy = gd_model::build_policy::CompiledBuildPolicy {
            gear: gd_model::build_policy::CompiledGearPolicy {
                ascended: BTreeMap::from([(Slot::Ring1, None)]),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut locked = make_engine(Some(policy));
        let mut locked_build = baseline;
        let mut locked_evals = 0;
        locked.ascended_exact(
            &mut locked_build,
            &db,
            &mut locked_evals,
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(locked_evals, 8, "a locked Ascended slot is never touched");
        assert!(!locked_build.gear.ascended.contains_key(&Slot::Ring1));
        assert_eq!(
            locked_build.gear.ascended.get(&Slot::Ring2),
            Some(&"records/prefix/ascended/tier2".into())
        );
        assert_eq!(
            locked_build.gear.ascended.get(&Slot::Amulet),
            Some(&"records/prefix/ascended/tier2".into())
        );
    }

    fn gear_item(path: &str, slot: Slot, two_hand: bool) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: String::new(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Magical,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            mastery_bonuses: vec![],
            skill_modifiers: vec![],
            pet_bonus: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand,
        }
    }

    fn addon(path: &str, flags: Vec<(&str, bool)>) -> Item {
        let mut it = gear_item(path, Slot::Amulet, false);
        it.augment_slots = flags.into_iter().map(|(f, b)| (f.to_string(), b)).collect();
        it
    }

    fn empty_skill() -> Skill {
        Skill {
            path: String::new(),
            type_name: String::new(),
            name: String::new(),
            tier: 0,
            mastery_req: 0,
            max_level: 0,
            ultimate: 0,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![Vec::new()],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    /// A synthetic main skill dealing 100 flat physical damage at level 1.
    fn main_skill(vocab: &mut StatVocab) -> Skill {
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        Skill {
            path: "main".to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(flat_min, 100.0), (flat_max, 100.0)]],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        sets: &'a HashMap<String, SetRecord>,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new())),
            devotion_names: Box::leak(Box::new(HashMap::<String, String>::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::SheetRefs::default(),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    fn evaluator_with_constellations<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        sets: &'a HashMap<String, SetRecord>,
        items: &'a ItemDb,
        constellations: &'a HashMap<String, Vec<String>>,
    ) -> Evaluator<'a> {
        let mut ev = evaluator(trees, vocab, sets, items);
        ev.constellations = constellations;
        ev
    }

    fn db_with(items: Vec<Item>, sets: HashMap<String, SetRecord>) -> ItemDb {
        let mut db = ItemDb {
            items,
            by_path: HashMap::new(),
            augments: vec![],
            components: vec![],
            prefixes: vec![],
            suffixes: vec![],
            relic_bonuses: vec![],
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets,
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        };
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        for (i, it) in db.items.iter().enumerate() {
            db.by_path.insert(it.path.clone(), i as u32);
            for &s in fill_slots(it.slot) {
                db.by_slot[slot_index(s)].push(i as u32);
            }
        }
        db
    }

    fn stat_item(path: &str, slot: Slot, stats: Vec<SparseStat>) -> Item {
        let mut it = gear_item(path, slot, false);
        it.stats = stats;
        it
    }

    fn result_with(dps: f32, resists: [f32; N_TYPES]) -> BuildResult {
        BuildResult {
            sheet_dps: 0.0,
            sheet: gd_model::charsheet::Sheet {
                resists,
                max_resists: [80.0; N_TYPES],
                ..Default::default()
            },
            dps,
            charges: 0.0,
            sheet_per_hit: 0.0,
            rate: 1.0,
            sheet_rate: 1.0,
            dmg_breakdown: [0.0; N_TYPES],
            dot_breakdown: [0.0; N_TYPES],
            dot_dps: 0.0,
            per_hit: [0.0; N_TYPES],
            ticks_per_sec: 0.0,
            rata_damage: 0.0,
            pets: Vec::new(),
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_use: 0.0,
            energy_cost_per_sec: 0.0,
            energy_reserved: 0.0,
            main_skill_cooldown: 0.0,
            reset_chance: 0.0,
            cast_time: 0.0,
            reset_chain_casts: 0.0,
            resists_ok: false,
            active_skills: 0,
            metrics: gd_model::skills::ButtonMetrics::default(),
            clear: Default::default(),
            grants: Vec::new(),
            proc_buffs: Vec::new(),
            timed_buffs: Vec::new(),
            rotation: None,
            leech: Default::default(),
        }
    }

    #[test]
    fn kernel_alns_repair_uses_an_exact_two_slot_scope_and_authoritative_gates() {
        let mut gear = Vec::new();
        let mut baseline = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        for &slot in SLOTS {
            let base = format!("base/{}", slot.name());
            let alt = format!("alt/{}", slot.name());
            gear.push(gear_item(&base, slot, false));
            let mut alternate = gear_item(&alt, slot, false);
            alternate.skill_bonuses = vec![("main".to_string(), 1)];
            gear.push(alternate);
            baseline.gear.items.insert(slot, base);
        }
        let db = db_with(gear, HashMap::new());
        let mut vocab = StatVocab::new();
        let attack = main_skill(&mut vocab);
        baseline.main_skill = Some(attack.path.clone());
        baseline.skills.points.insert(attack.path.clone(), 1);
        let mut trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: vec![attack],
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut filler = empty_skill();
        filler.path = "filler".into();
        filler.max_level = 1;
        trees[0].skills.push(filler);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let mut cfg = SearchConfig {
            constraints: crate::bench::loose_constraints(),
            seed: 18,
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        cfg.kernel_repair = Some(crate::alns::KernelRepairConfig {
            min_free_slots: 2,
            max_free_slots: 2,
            min_base_changes: 2,
            max_base_changes: 2,
            limits: gd_constraints::SolveLimits::default(),
            selector: crate::alns::KernelSelector::Adaptive,
            max_iterations: 128,
            max_evaluator_requests: 2_000,
            max_allocator_probes: 20_000,
            max_restarts: 1,
            witness: Some(crate::alns::KernelWitnessPredicate {
                expected_slots: &[(Slot::Legs, "alt/Legs"), (Slot::OffHand, "alt/Off Hand")],
                required_stages: &[crate::constraint_kernel::CompositionStage::Skills],
            }),
            study_free_slots: Some(&[Slot::Legs, Slot::OffHand]),
            study_kernel_only: true,
            joint_actions: false,
            joint_selector: None,
        });
        cfg.search_mode = SearchMode::Alns;
        let mut engine = SearchEngine::new(ev, cfg);
        engine.rng = StdRng::seed_from_u64(18);
        let pools = engine.build_pools(&db);
        let validator = BuildValidator::new(&trees, &db, engine.devotion_rules);
        let config = engine.cfg.kernel_repair.unwrap();
        let scope = engine
            .kernel_gear_scope(&baseline, 0, config, None)
            .unwrap();
        assert_eq!(scope.len(), 2);
        let work_before = engine.work_snapshot();
        let mut evals = 0;
        let (repaired, changed, _, _, kernel_work, specialized_work, _, _) = engine
            .kernel_gear_repair(
                &baseline,
                &scope,
                &pools,
                &validator,
                config,
                crate::constraint_kernel::CompositionStages {
                    addons: true,
                    attributes: true,
                    skills: true,
                },
                &mut evals,
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(changed.len(), 2);
        assert_eq!(changed.iter().copied().collect::<BTreeSet<_>>(), scope);
        assert!(changed.iter().all(|slot| {
            repaired
                .gear
                .items
                .get(slot)
                .is_some_and(|path| path == &format!("alt/{}", slot.name()))
        }));
        assert!(validator.validate(&repaired).is_empty());
        assert!(engine.policy_is_valid(&repaired));
        let final_work_before = engine.work_snapshot();
        let out = engine.eval(&repaired);
        assert!(engine.constraint_report(&out).feasible);
        let final_work = engine.work_snapshot().saturating_delta(final_work_before);
        let total_work = engine.work_snapshot().saturating_delta(work_before);
        assert_eq!(
            total_work,
            sum_kernel_work(
                kernel_work,
                specialized_work,
                gd_evaluator::cache::WorkSnapshot::default(),
                final_work,
            ),
            "kernel ALNS repair stages must reconcile"
        );

        // Exercise the complete ALNS path with a compiled policy anchor and
        // an intentionally under-spent seed.  `spend_remaining` fills the
        // spare skill point before the final evaluation, so its validation
        // work must appear in the dedicated finalization bucket.
        let change_budgets = gd_model::build_policy::ChangeBudgets {
            max_gear_base_changes: Some(4),
            ..Default::default()
        };
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets,
            ..Default::default()
        };
        engine.compiled_policy = Some(policy.clone());
        engine.cfg.policy = Some(policy);
        engine.cfg.initial_build = Some(baseline.clone());
        engine.cfg.preserve_initial_build = true;
        engine.cfg.skill_budget = Some(2);
        engine.cfg.timeout = Duration::from_secs(5);
        engine.cfg.budget_evals = Some(1000);
        engine
            .evals_used
            .store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(engine.policy_is_valid(&baseline));
        assert_eq!(engine.cfg.search_mode, SearchMode::Alns);
        assert!(engine.cfg.kernel_repair.is_some());
        assert!(
            baseline
                .skills
                .points
                .values()
                .map(|point| u32::from(*point))
                .sum::<u32>()
                < engine.cfg.skill_budget.unwrap()
        );
        let outcome = engine.run(&db);
        let stats = outcome
            .alns_stats
            .as_ref()
            .and_then(|stats| stats.kernel_repairs.clone())
            .expect("kernel ALNS run should report repair telemetry");
        assert!(
            stats.attempts > 0,
            "no kernel attempts: evals={} feasible={} builds={} seeded={} iterations={} init={}",
            outcome.evals,
            outcome.feasible_restarts,
            outcome.builds.len(),
            outcome.alns_stats.as_ref().map_or(0, |s| s.restarts),
            outcome.alns_stats.as_ref().map_or(0, |s| s.iterations),
            outcome
                .alns_stats
                .as_ref()
                .map_or(0, |s| s.initializations_started)
        );
        assert!(
            stats.repaired > 0,
            "kernel attempts={} repaired={} statuses={:?} evals={}",
            stats.attempts,
            stats.repaired,
            stats.statuses,
            outcome.evals
        );
        assert!(
            stats.finalization_work.validation_checks
                + stats.final_evaluation_work.validation_checks
                > 0
        );
        assert!(
            stats.accepted > 0,
            "the composed ALNS loop accepted no candidate"
        );
        assert!(
            stats.unique_repaired > 0,
            "the composed ALNS loop produced no distinct legal candidate"
        );
        assert!(
            !stats.frontier_hashes.is_empty(),
            "the local study front is empty"
        );
        assert!(
            !outcome.archive.is_empty(),
            "the local study archive is empty"
        );
        assert!(!stats.requested_free_slot_signatures.is_empty());
        assert!(
            stats.first_cross_event.is_some(),
            "the exact witness was not crossed"
        );
        assert!(
            stats
                .stage_traces
                .keys()
                .any(|trace| trace.contains("skills"))
        );
        assert!(stats.evaluation_reuses > 0);
        assert_eq!(
            stats.evaluated, stats.final_evaluation_work.full_evaluator_requests,
            "evaluated counts must exclude reused composed evaluations"
        );
        let kernel_repair_requests = stats.kernel_work.full_evaluator_requests
            + stats.specialized_repair_work.full_evaluator_requests;
        assert_eq!(
            outcome
                .alns_stats
                .as_ref()
                .expect("ALNS stats")
                .operator("kernel_gear")
                .expect("kernel operator row")
                .evals,
            kernel_repair_requests,
            "operator evals must use WorkMeter repair requests"
        );
        assert!(
            outcome.evals >= kernel_repair_requests,
            "ALNS outcome evals must include repair requests: evals={} repair={kernel_repair_requests}",
            outcome.evals
        );
        assert_eq!(
            stats.work,
            sum_kernel_work(
                stats.kernel_work,
                stats.specialized_repair_work,
                stats.finalization_work,
                stats.final_evaluation_work,
            ),
            "complete ALNS run must reconcile categorized work"
        );
    }

    #[test]
    fn kernel_requirement_trap_is_visible_before_existing_attribute_repair() {
        let mut gear = Vec::new();
        let mut baseline = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        for &slot in SLOTS {
            let base = format!("base/{}", slot.name());
            let alt = format!("alt/{}", slot.name());
            gear.push(gear_item(&base, slot, false));
            let mut alternate = gear_item(&alt, slot, false);
            if slot == Slot::Head {
                alternate.reqs[1] = 100;
            }
            gear.push(alternate);
            baseline.gear.items.insert(slot, base);
        }
        let db = db_with(gear, HashMap::new());
        let mut vocab = StatVocab::new();
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let attack = main_skill(&mut vocab);
        baseline.main_skill = Some(attack.path.clone());
        baseline.skills.points.insert(attack.path.clone(), 1);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: vec![attack],
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let constraints = crate::bench::loose_constraints();
        let character = CharConfig::from_allocations(100, baseline.attributes, baseline.mastery);
        let empty_constellations = HashMap::new();
        let empty_affinity = HashMap::new();
        let empty_names = HashMap::new();
        let devotion_rules =
            DevotionRules::new(&empty_constellations, &empty_affinity, &empty_names);
        let validator = BuildValidator::new(&trees, &db, devotion_rules);
        let request = crate::constraint_kernel::RestrictedRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head, Slot::Chest]),
            candidates: BTreeMap::from([
                (
                    Slot::Head,
                    crate::constraint_kernel::Layer1Candidates(vec![
                        "base/Head".into(),
                        "alt/Head".into(),
                    ]),
                ),
                (
                    Slot::Chest,
                    crate::constraint_kernel::Layer1Candidates(vec![
                        "base/Chest".into(),
                        "alt/Chest".into(),
                    ]),
                ),
            ]),
            policy: None,
            constraints: &constraints,
            evaluator: &ev,
            character: &character,
            validator: &validator,
            limits: gd_constraints::SolveLimits::default(),
            min_base_changes: Some(2),
            max_base_changes: Some(2),
        };
        let mut kernel =
            crate::constraint_kernel::ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.repair(&request);
        let crate::constraint_kernel::RepairOutcome::AuthoritativeRejection { error, .. } = outcome
        else {
            panic!("the kernel must expose the requirement trap before specialized repair")
        };
        assert!(error.to_string().contains("requirements"));

        // The existing attribute repair can make the same known witness legal
        // once it receives the candidate. The production kernel path cannot
        // reach this stage because it requires the candidate to pass its
        // authoritative requirement gate first.
        let mut candidate = baseline.clone();
        candidate.gear.items.insert(Slot::Head, "alt/Head".into());
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [1, 2],
                main_skill: Some("main".into()),
                constraints: crate::bench::loose_constraints(),
                attribute_budget: Some(100),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_one_slot(&baseline, &candidate, Slot::Head, 2);
        assert!(
            repaired.rejection.is_none(),
            "attribute repair should close the witness: {repaired:?}"
        );
        assert!(repaired.build.attributes[0] > 0);
        assert!(engine.gear_requirements_met(&repaired.build));

        // Exercise the same transition through SearchEngine::run. The
        // deterministic study scope prevents unrelated neighborhoods from
        // masking the requirement-trap composition.
        let mut run_engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [1, 2],
                main_skill: Some("main".into()),
                constraints: crate::bench::loose_constraints(),
                initial_build: Some(baseline.clone()),
                preserve_initial_build: true,
                search_mode: SearchMode::Alns,
                timeout: Duration::from_secs(3),
                kernel_repair: Some(crate::alns::KernelRepairConfig {
                    min_free_slots: 2,
                    max_free_slots: 2,
                    min_base_changes: 2,
                    max_base_changes: 2,
                    selector: crate::alns::KernelSelector::RoundRobin,
                    max_iterations: 1,
                    max_evaluator_requests: 200,
                    max_allocator_probes: 20_000,
                    max_restarts: 1,
                    witness: Some(crate::alns::KernelWitnessPredicate {
                        expected_slots: &[(Slot::Head, "alt/Head"), (Slot::Chest, "alt/Chest")],
                        required_stages: &[crate::constraint_kernel::CompositionStage::Attributes],
                    }),
                    study_free_slots: Some(&[Slot::Head, Slot::Chest]),
                    study_kernel_only: true,
                    joint_actions: true,
                    joint_selector: Some(crate::alns::JointActionSelector::Ucb),
                    ..Default::default()
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let loop_outcome = run_engine.run(&db);
        let loop_stats = loop_outcome
            .alns_stats
            .as_ref()
            .and_then(|stats| stats.kernel_repairs.as_ref())
            .expect("requirement trap loop telemetry");
        assert!(loop_stats.repaired > 0);
        assert!(loop_stats.accepted > 0);
        assert!(loop_stats.unique_repaired > 0);
        assert!(loop_stats.first_cross_event.is_some());
        assert!(
            loop_stats
                .stage_traces
                .keys()
                .any(|trace| trace.contains("attributes"))
        );
        let joint = loop_outcome
            .alns_stats
            .as_ref()
            .and_then(|stats| stats.joint_actions.as_ref())
            .expect("joint-action telemetry");
        let row = &joint.actions[&crate::alns::NeighborhoodAction::new(
            crate::alns::DestroyKind::RandomSlots,
            crate::alns::RepairKind::KernelGear,
        )
        .stable_id()];
        assert!(row.selected > 0);
        assert!(row.applicable > 0);
        assert!(row.kernel_solves > 0);
    }

    #[test]
    fn kernel_repair_emits_exact_four_slot_set_package_witness() {
        let package_slots = [Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands];
        let mut gear = Vec::new();
        let mut baseline = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        for &slot in SLOTS {
            let base = format!("base/{}", slot.name());
            let alternate = format!("package/{}", slot.name());
            gear.push(gear_item(&base, slot, false));
            let mut package = gear_item(&alternate, slot, false);
            if package_slots.contains(&slot) {
                package.set = Some("package".into());
            }
            gear.push(package);
            baseline.gear.items.insert(slot, base);
        }
        let set_tier = gd_model::items::SetRecord {
            path: "package".into(),
            name: "Package".into(),
            members: package_slots
                .iter()
                .map(|slot| format!("package/{}", slot.name()))
                .collect(),
            stats: vec![Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            conversions: Vec::new(),
            skill_bonuses: vec![Vec::new(); 4],
            mastery_bonuses: vec![Vec::new(); 4],
            skill_modifiers: vec![Vec::new(); 4],
            granted_skills: vec![Vec::new(); 4],
            dual_wield_melee: vec![false; 4],
            dual_wield_ranged: vec![false; 4],
        };
        let db = db_with(gear, HashMap::from([("package".into(), set_tier)]));
        let mut vocab = StatVocab::new();
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let attack = main_skill(&mut vocab);
        baseline.main_skill = Some(attack.path.clone());
        baseline.skills.points.insert(attack.path.clone(), 1);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "one".into(),
                mastery: empty_skill(),
                skills: vec![attack],
            },
            ClassTree {
                id: 2,
                name: "two".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let sets = db.sets.clone();
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let constraints = crate::bench::loose_constraints();
        let character = CharConfig::from_allocations(100, baseline.attributes, baseline.mastery);
        let empty_constellations = HashMap::new();
        let empty_affinity = HashMap::new();
        let empty_names = HashMap::new();
        let devotion_rules =
            DevotionRules::new(&empty_constellations, &empty_affinity, &empty_names);
        let validator = BuildValidator::new(&trees, &db, devotion_rules);
        let candidates = package_slots
            .iter()
            .map(|slot| {
                (
                    *slot,
                    crate::constraint_kernel::Layer1Candidates(vec![
                        format!("base/{}", slot.name()),
                        format!("package/{}", slot.name()),
                    ]),
                )
            })
            .collect();
        let request = crate::constraint_kernel::RestrictedRepairRequest {
            baseline: &baseline,
            free_slots: package_slots.into_iter().collect(),
            candidates,
            policy: None,
            constraints: &constraints,
            evaluator: &ev,
            character: &character,
            validator: &validator,
            limits: gd_constraints::SolveLimits::default(),
            min_base_changes: Some(4),
            max_base_changes: Some(4),
        };
        let mut kernel =
            crate::constraint_kernel::ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let crate::constraint_kernel::RepairOutcome::Repaired(value) = kernel.repair(&request)
        else {
            panic!("four-slot package transition must solve")
        };
        assert_eq!(value.changed_slots.len(), 4);
        assert!(value.changed_slots.iter().all(|change| {
            matches!(&change.repaired, gd_constraints::GearChoice::Item(path) if path.starts_with("package/"))
        }));
        assert!(value.gates.complete);
        assert!(value.gates.validator);
        assert!(value.gates.policy);
        assert!(value.gates.requirements);
        assert!(value.gates.constraint_report);
        assert!(value.gates.set_parity);

        // Exercise the same package transition through the actual ALNS loop.
        // The fixed scope and one iteration keep this test about repair
        // composition, not about stochastic controller quality.
        let mut run_engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [1, 2],
                main_skill: Some("main".into()),
                constraints: crate::bench::loose_constraints(),
                initial_build: Some(baseline.clone()),
                preserve_initial_build: true,
                search_mode: SearchMode::Alns,
                timeout: Duration::from_secs(3),
                kernel_repair: Some(crate::alns::KernelRepairConfig {
                    min_free_slots: 4,
                    max_free_slots: 4,
                    min_base_changes: 4,
                    max_base_changes: 4,
                    selector: crate::alns::KernelSelector::RoundRobin,
                    max_iterations: 1,
                    max_evaluator_requests: 200,
                    max_allocator_probes: 20_000,
                    max_restarts: 1,
                    witness: Some(crate::alns::KernelWitnessPredicate {
                        expected_slots: &[
                            (Slot::Head, "package/Head"),
                            (Slot::Shoulders, "package/Shoulders"),
                            (Slot::Chest, "package/Chest"),
                            (Slot::Hands, "package/Hands"),
                        ],
                        required_stages: &[crate::constraint_kernel::CompositionStage::Addons],
                    }),
                    study_free_slots: Some(&[
                        Slot::Head,
                        Slot::Shoulders,
                        Slot::Chest,
                        Slot::Hands,
                    ]),
                    study_kernel_only: true,
                    ..Default::default()
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let loop_outcome = run_engine.run(&db);
        let loop_stats = loop_outcome
            .alns_stats
            .and_then(|stats| stats.kernel_repairs)
            .expect("package loop telemetry");
        assert!(loop_stats.repaired > 0);
        assert!(loop_stats.accepted > 0);
        assert!(loop_stats.unique_repaired > 0);
        assert!(loop_stats.first_cross_event.is_some());
        assert!(
            loop_stats
                .stage_traces
                .keys()
                .any(|trace| trace.contains("addons"))
        );

        // With one enabled operator and a fixed scope, selector choice must
        // not change repair, acceptance, or the evaluator cap. This is the
        // controller-parity control for the study harness.
        let study_config = |selector| SearchConfig {
            classes: [1, 2],
            main_skill: Some("main".into()),
            constraints: crate::bench::loose_constraints(),
            initial_build: Some(baseline.clone()),
            preserve_initial_build: true,
            search_mode: SearchMode::Alns,
            timeout: Duration::from_secs(3),
            kernel_repair: Some(crate::alns::KernelRepairConfig {
                min_free_slots: 4,
                max_free_slots: 4,
                min_base_changes: 4,
                max_base_changes: 4,
                selector,
                max_iterations: 1,
                max_evaluator_requests: 200,
                max_allocator_probes: 20_000,
                max_restarts: 1,
                study_free_slots: Some(&[Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands]),
                study_kernel_only: true,
                ..Default::default()
            }),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut selector_results = Vec::new();
        for selector in [
            crate::alns::KernelSelector::Adaptive,
            crate::alns::KernelSelector::Uniform,
            crate::alns::KernelSelector::RoundRobin,
        ] {
            let mut selector_engine = SearchEngine::new(
                evaluator(&trees, &vocab, &sets, &db),
                study_config(selector),
            );
            let outcome = selector_engine.run(&db);
            let stats = outcome
                .alns_stats
                .and_then(|stats| stats.kernel_repairs)
                .expect("selector parity telemetry");
            selector_results.push((
                stats.repaired,
                stats.unique_repaired,
                stats.accepted,
                stats.evaluated,
                stats.evaluation_reuses,
                stats.statuses,
                stats.first_cross_event.is_some(),
                outcome.work.full_evaluator_requests,
            ));
        }
        assert!(
            selector_results.windows(2).all(|pair| pair[0] == pair[1]),
            "selector parity mismatch: {selector_results:?}"
        );

        // The opt-in controller also executes a genuinely multi-action
        // applicable set.  Selection is joint (one row is selected), so the
        // run cannot silently fall back to an independently paired destroy
        // and repair.
        let mut multi_config = study_config(crate::alns::KernelSelector::Uniform);
        multi_config.kernel_repair = Some(crate::alns::KernelRepairConfig {
            joint_actions: true,
            // UCB's cold-start rule deterministically selects the first
            // stable action.  This fixture has both kernel and non-kernel
            // actions applicable, so the assertion below proves dispatch is
            // driven by the selected joint key rather than two independent
            // roulette draws.
            joint_selector: Some(crate::alns::JointActionSelector::Ucb),
            study_kernel_only: false,
            ..multi_config.kernel_repair.expect("study kernel config")
        });
        let mut multi_engine =
            SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), multi_config);
        multi_engine.enable_action_observations();
        let multi_outcome = multi_engine.run(&db);
        let multi_telemetry = multi_outcome
            .alns_stats
            .and_then(|stats| stats.joint_actions)
            .expect("multi-action joint telemetry");
        let applicable_rows = multi_telemetry
            .actions
            .values()
            .filter(|row| row.applicable > 0)
            .count();
        let selected_rows: u64 = multi_telemetry
            .actions
            .values()
            .map(|row| row.selected)
            .sum();
        assert!(
            applicable_rows > 1,
            "joint run must expose multiple actions"
        );
        assert_eq!(selected_rows, 1, "one joint action must execute");
        let expected_action = crate::alns::NeighborhoodAction::new(
            crate::alns::DestroyKind::RandomSlots,
            crate::alns::RepairKind::ConstraintFirst,
        );
        let selected = multi_telemetry
            .actions
            .values()
            .find(|row| row.selected == 1)
            .expect("selected action row");
        assert_eq!(selected.action, expected_action);
        assert_eq!(selected.action.stable_id(), 0x0101);
        assert_eq!(selected.attempts, 1);
        assert_eq!(
            selected.successful_repairs + selected.failed_repairs + selected.no_ops,
            selected.attempts,
            "the selected repair must produce a typed outcome"
        );
        assert!(
            multi_telemetry.actions.values().all(|row| {
                row.action == expected_action
                    || (row.selected == 0
                        && row.attempts == 0
                        && row.evaluator_requests == 0
                        && row.allocator_probes == 0)
            }),
            "only the selected action may receive execution telemetry"
        );
        let observations = multi_telemetry
            .attempt_observations
            .as_ref()
            .expect("opt-in action observations");
        assert_eq!(observations.len(), 1);
        let observation = &observations[0];
        assert_eq!(observation.action_id, expected_action.stable_id());
        assert_eq!(
            observation.stages.total_wall_time, observation.wall_time,
            "action stage total must use the post-selection execution boundary"
        );
        assert!(
            observation.stages.archive.accepted + observation.stages.archive.rejected
                <= observation.stages.archive.attempts,
            "archive outcomes are a subset of insertion attempts"
        );
        assert!(
            observation.stages.archive.attempts > 0,
            "ordinary compatible actions must expose archive insertion telemetry"
        );
        assert!(
            observation.stages.evaluator_timing.static_fold_calls
                <= observation.work.full_evaluator_requests,
            "timed evaluator folds are a subset of full requests"
        );
        assert!(
            observation.work.fold_cache_hits <= observation.work.fold_requests
                && observation.work.score_cache_hits <= observation.work.score_requests
                && observation.work.ledger_cache_hits <= observation.work.ledger_requests
                && observation.work.imported_roll_cache_hits
                    <= observation.work.imported_roll_requests,
            "cache hits must be subsets of their request counters"
        );

        // UCB's deterministic cold-start exploration reaches gear_beam after
        // the lower stable action IDs. Exercise the production action loop so
        // the explicit addon-pass boundary cannot be replaced by the full
        // gear repair span after apply_repair returns.
        let mut gear_beam_config = study_config(crate::alns::KernelSelector::Uniform);
        gear_beam_config.kernel_repair = Some(crate::alns::KernelRepairConfig {
            joint_actions: true,
            joint_selector: Some(crate::alns::JointActionSelector::Ucb),
            max_iterations: 8,
            study_kernel_only: false,
            ..gear_beam_config.kernel_repair.expect("study kernel config")
        });
        let mut gear_beam_engine =
            SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), gear_beam_config);
        gear_beam_engine.enable_action_observations();
        let gear_beam_outcome = gear_beam_engine.run(&db);
        let gear_beam_observations = gear_beam_outcome
            .alns_stats
            .and_then(|stats| stats.joint_actions)
            .and_then(|telemetry| telemetry.attempt_observations)
            .expect("gear-beam action observations");
        let gear_beam_action = crate::alns::NeighborhoodAction::new(
            crate::alns::DestroyKind::RandomSlots,
            crate::alns::RepairKind::GearBeam,
        );
        let gear_beam_observation = gear_beam_observations
            .iter()
            .find(|observation| observation.action_id == gear_beam_action.stable_id())
            .expect("UCB exploration must execute random_slots x gear_beam");
        assert!(gear_beam_observation.stages.addon_repair.calls > 0);
        assert!(
            gear_beam_observation.stages.addon_repair.allocator_probes
                < gear_beam_observation.work.allocator_probes,
            "base gear-beam probes must remain outside addon repair"
        );

        // The ordinary path remains an exact no-kernel run. It must expose
        // the original operator portfolio and no study telemetry, even when
        // the same fixture is used by the opt-in study above.
        let mut default_engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [1, 2],
                main_skill: Some("main".into()),
                constraints: crate::bench::loose_constraints(),
                initial_build: Some(baseline),
                preserve_initial_build: true,
                search_mode: SearchMode::Alns,
                timeout: Duration::from_millis(10),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let default_outcome = default_engine.run(&db);
        let default_stats = default_outcome.alns_stats.expect("ordinary ALNS stats");
        assert!(default_stats.kernel_repairs.is_none());
        let operator_names: Vec<_> = default_stats
            .operators
            .iter()
            .map(|operator| operator.name)
            .collect();
        let mut expected_operator_names = SearchEngine::DESTROY_OPERATORS.to_vec();
        expected_operator_names.extend(SearchEngine::REPAIR_OPERATORS);
        assert_eq!(operator_names, expected_operator_names);
    }

    #[test]
    fn action_stage_breakdown_reconciles_named_repair_and_raw_work() {
        let work = gd_evaluator::cache::WorkSnapshot {
            allocator_probes: 12,
            full_evaluator_requests: 3,
            fold_requests: 3,
            fold_cache_hits: 2,
            ..Default::default()
        };
        let attribute = SearchEngine::action_stage_from_work(work, 1, Duration::from_millis(4));
        let evaluator = SearchEngine::action_stage_from_work(
            gd_evaluator::cache::WorkSnapshot {
                full_evaluator_requests: 3,
                fold_requests: 3,
                fold_cache_hits: 2,
                ..Default::default()
            },
            1,
            Duration::from_millis(2),
        );
        let stages = SearchEngine::action_stage_breakdown(
            crate::alns::ActionStageTelemetry::default(),
            attribute,
            crate::alns::ActionStageTelemetry::default(),
            crate::alns::ActionStageTelemetry::default(),
            crate::alns::ActionStageTelemetry {
                calls: 1,
                allocator_probes: 4,
                full_evaluator_requests: 1,
                wall_time: Duration::from_millis(3),
                ..Default::default()
            },
            evaluator,
            gd_evaluator::cache::TimingSnapshot {
                static_fold_calls: 3,
                ..Default::default()
            },
            crate::alns::ActionArchiveTelemetry {
                attempts: 2,
                accepted: 1,
                rejected: 1,
                wall_time: Duration::from_millis(1),
            },
            1,
            Duration::from_millis(7),
        );
        assert_eq!(stages.attribute_repair.calls, 1);
        assert_eq!(stages.attribute_repair.allocator_probes, 12);
        assert_eq!(stages.skill_repair.calls, 0);
        assert_eq!(stages.addon_repair.calls, 0);
        assert_eq!(stages.addon_repair.allocator_probes, 0);
        assert_eq!(stages.specialized_repair_unattributed.calls, 1);
        assert_eq!(stages.specialized_repair_unattributed.allocator_probes, 4);
        assert_eq!(stages.evaluator.full_evaluator_requests, 3);
        assert_eq!(stages.evaluator_timing.static_fold_calls, 3);
        assert_eq!(stages.duplicate_proposals, 1);
        assert_eq!(stages.archive.attempts, 2);
        assert_eq!(stages.archive.accepted + stages.archive.rejected, 2);
        assert_eq!(stages.total_wall_time, Duration::from_millis(7));
        assert!(work.fold_cache_hits <= work.fold_requests);
    }

    #[test]
    fn composed_action_stage_work_is_not_double_counted() {
        let specialized = SearchEngine::action_stage_from_work(
            gd_evaluator::cache::WorkSnapshot {
                allocator_probes: 9,
                full_evaluator_requests: 2,
                ..Default::default()
            },
            1,
            Duration::from_millis(3),
        );
        let stages = SearchEngine::action_stage_breakdown(
            crate::alns::ActionStageTelemetry::default(),
            crate::alns::ActionStageTelemetry::default(),
            crate::alns::ActionStageTelemetry::default(),
            crate::alns::ActionStageTelemetry::default(),
            specialized,
            crate::alns::ActionStageTelemetry::default(),
            Default::default(),
            Default::default(),
            0,
            Duration::from_millis(5),
        );
        assert_eq!(stages.specialized_repair_unattributed.allocator_probes, 9);
        assert_eq!(stages.attribute_repair.allocator_probes, 0);
        assert_eq!(stages.skill_repair.allocator_probes, 0);
        assert_eq!(stages.addon_repair.allocator_probes, 0);
        assert_eq!(
            stages.attribute_repair.allocator_probes
                + stages.skill_repair.allocator_probes
                + stages.addon_repair.allocator_probes
                + stages.specialized_repair_unattributed.allocator_probes,
            9,
            "aggregate specialized work must appear once"
        );
    }

    #[test]
    fn addon_destroy_does_not_imply_addon_repair() {
        let stages = SearchEngine::action_stage_breakdown(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            0,
            Duration::ZERO,
        );
        assert_eq!(stages.addon_repair.calls, 0);
        assert_eq!(stages.addon_repair.allocator_probes, 0);
    }

    #[test]
    fn constraint_first_attributes_only_its_addon_picker() {
        let mut vocab = StatVocab::new();
        vocab.intern("defensiveFire");
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".into(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".into(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut head = gear_item("head", Slot::Head, false);
        head.augment_slots.push(("head".into(), true));
        let mut db = db_with(vec![head], HashMap::new());
        db.augments.push(addon("head-plain", vec![("head", true)]));
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.min_resists[damage::FIRE as usize] = 80.0;
        let mut engine = SearchEngine::new(
            evaluator(&trees, &vocab, &db.sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".into()),
                constraints,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut pools = engine.build_pools(&db);
        pools.augments[gd_model::items::slot_index(Slot::Head)] = vec![0];
        let mut build = Build {
            level: 100,
            classes: [0, 1],
            main_skill: Some("main".into()),
            ..Default::default()
        };
        build.skills.points.insert("main".into(), 1);
        build.gear.items.insert(Slot::Head, "head".into());
        let mut evals = 0;
        let mut addon_stage = crate::alns::ActionStageTelemetry::default();
        engine.repair_constraint_first(
            &mut build,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(1),
            Some(&mut addon_stage),
        );

        assert_eq!(addon_stage.calls, 1);
        assert!(addon_stage.wall_time > Duration::ZERO);
    }

    #[test]
    fn gear_beam_addon_boundary_excludes_base_gear_scan() {
        let mut vocab = StatVocab::new();
        let main = main_skill(&mut vocab);
        let trees = [ClassTree {
            id: 0,
            name: "Test".into(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let (items, sets, cfg) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let mut engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), cfg);
        let pools = engine.build_pools(&db);
        let mut build = Build {
            classes: [0, 0],
            main_skill: Some("main".into()),
            ..Default::default()
        };
        let mut evals = 0;
        let before = engine.work_snapshot();
        let mut addon_stage = crate::alns::ActionStageTelemetry::default();
        engine.gear_beam_with_addon_stage(
            &mut build,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(1),
            Some(&mut addon_stage),
        );
        let total = engine.work_snapshot().saturating_delta(before);

        assert!(evals > 0, "base gear scan must execute");
        assert!(addon_stage.calls > 0, "addon picker pass must execute");
        assert_eq!(addon_stage.allocator_probes, 0);
        assert!(
            total.allocator_probes > addon_stage.allocator_probes,
            "base-gear probes must not be attributed to addon repair"
        );
    }

    /// Wrap a synthetic result into the engine's evaluation bundle (no
    /// ensemble configured).
    fn bundle(result: BuildResult) -> EvalOutcome {
        EvalOutcome {
            status: EvaluationStatus::Valid,
            result,
            static_dps: None,
            ensemble: None,
            execution_aggregate: None,
            execution_floor_deficit: None,
            survival: None,
            farm: None,
            hash: None,
            lock_violations: Vec::new(),
        }
    }

    #[test]
    fn budget_evals_stops_the_search_early() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let mk = |path: &str| Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: path.to_string(),
            max_level: 10,
            ultimate: 12,
            level_stats: vec![vec![(flat_min, 50.0), (flat_max, 50.0)]],
            ..empty_skill()
        };
        let trees = [
            ClassTree {
                id: 1,
                name: "A".to_string(),
                mastery: empty_skill(),
                skills: vec![mk("records/skills/a/s1.dbr"), mk("records/skills/a/s2.dbr")],
            },
            ClassTree {
                id: 2,
                name: "B".to_string(),
                mastery: empty_skill(),
                skills: vec![mk("records/skills/b/s1.dbr")],
            },
        ];
        let sets = HashMap::new();
        let items = empty_db();
        let cfg = SearchConfig {
            classes: [1, 2],
            main_skill: Some("records/skills/a/s1.dbr".to_string()),
            budget_evals: Some(30),
            timeout: std::time::Duration::from_secs(180),
            seed: 5,
            search_mode: SearchMode::Alns,
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut stopped = SearchEngine::try_new(
            evaluator(&trees, &vocab, &sets, &items),
            SearchConfig::default(),
        )
        .unwrap()
        .with_stop(stop);
        let stopped_outcome = stopped.run(&items);
        assert_eq!(stopped.evals_used(), 0);
        assert!(stopped_outcome.builds.is_empty());
        let mut engine =
            SearchEngine::try_new(evaluator(&trees, &vocab, &sets, &items), cfg).unwrap();
        let started = Instant::now();
        let outcome = engine.run(&items);
        let elapsed = started.elapsed();
        // The ALNS initialisation block is atomic between checks, so a fresh
        // run may exceed a tiny budget by one init sweep.
        assert!(
            engine.evals_used() <= 30 + 25_000,
            "overshoot must stay within one init block, got {}",
            engine.evals_used()
        );
        assert!(
            elapsed < std::time::Duration::from_secs(60),
            "a tiny evaluation budget must not consume the wall-clock timeout"
        );
        // ALNS termination granularity is per iteration; coordinate mode
        // is coarser (one full restart between checks).
        assert!(
            outcome.evals <= 30 + 25_000,
            "outcome evals must stay within one init block of the budget, got {}",
            outcome.evals
        );
        assert_eq!(
            outcome.work.full_evaluator_requests,
            engine.evals_used(),
            "static search evaluator requests reconcile with the legacy engine counter"
        );
        assert_eq!(
            outcome.work.fold_requests, outcome.work.full_evaluator_requests,
            "each static full request performs one fold-cache lookup"
        );

        let build = Build {
            level: 100,
            classes: [1, 2],
            main_skill: Some("records/skills/a/s1.dbr".to_string()),
            ..Default::default()
        };
        let mut meter_off = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &items),
            SearchConfig::default(),
        );
        meter_off.disable_work_meter();
        meter_off.disable_action_observations();
        let off = meter_off.eval(&build);
        let mut meter_on = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &items),
            SearchConfig::default(),
        );
        meter_on.enable_action_observations();
        let on = meter_on.eval(&build);
        assert_eq!(off.result.dps, on.result.dps);
        assert_eq!(off.result.sheet.life, on.result.sheet.life);
        assert_eq!(meter_off.evals_used(), meter_on.evals_used());
        assert_eq!(
            meter_off.work_snapshot(),
            gd_evaluator::cache::WorkSnapshot::default()
        );
        assert_eq!(meter_on.work_snapshot().full_evaluator_requests, 1);
    }

    #[test]
    fn rank_and_fitness_account_policy_cache_hits() {
        let (vocab, trees, db, baseline) = optimize_fixture();
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            ..Default::default()
        };
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                policy: Some(policy),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let out = engine.eval(&baseline);
        assert!(engine.policy_is_valid(&baseline));
        let before = engine.work_snapshot().policy_cache_hits;
        assert!(
            before >= 1,
            "the explicit warm-up policy lookup hits the memo"
        );

        let _ = engine.rank(&out);
        let _ = engine.fitness(&out);
        assert_eq!(
            engine.work_snapshot().policy_cache_hits,
            before + 2,
            "rank and fitness each account their policy memo hit"
        );
    }

    #[test]
    fn try_new_rejects_practical_frontier_without_execution_profile() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let db = empty_db();
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::PracticalDps,
                true,
                1.0,
            )
            .unwrap(),
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Survival, true, 1.0)
                .unwrap(),
        ])
        .unwrap();
        let cfg = SearchConfig {
            frontier_schema: Some(schema),
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let error = match SearchEngine::try_new(evaluator(&trees, &vocab, &sets, &db), cfg) {
            Ok(_) => panic!("missing execution profile must fail closed"),
            Err(error) => error,
        };
        assert!(error.contains("practical_dps requires a selected execution profile"));
    }

    #[test]
    fn frontier_projection_keeps_static_and_practical_evaluations_distinct() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let db = empty_db();
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::StaticDps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::PracticalDps,
                true,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let cfg = SearchConfig {
            frontier_schema: Some(schema),
            execution_profiles: vec![
                gd_evaluator::ensemble::ExecutionSpec::preset("practical").unwrap(),
            ],
            execution_aggregation: Some(gd_evaluator::ensemble::Aggregation::WeightedAverage),
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), cfg);
        let mut result = result_with(11.0, [0.0; N_TYPES]);
        result.dps = 11.0;
        let outcome = EvalOutcome {
            result,
            static_dps: Some(7.0),
            execution_aggregate: Some(13.0),
            ..bundle(result_with(11.0, [0.0; N_TYPES]))
        };
        let projection = engine
            .with_frontier_projection(
                &Build::default(),
                crate::archive::ArchivePoint::new([11.0; 8]),
                &outcome,
            )
            .unwrap()
            .frontier
            .unwrap();
        assert_eq!(projection.values[..2], [7.0, 13.0]);
        let mut missing_execution = outcome;
        missing_execution.execution_aggregate = None;
        assert!(
            engine
                .archive_point_cheap(&Build::default(), &missing_execution)
                .is_err()
        );
    }

    #[test]
    fn ordinary_run_selected_frontier_changes_the_retained_result() {
        let (vocab, trees, items, _baseline, sets) = change_budget_fixture();
        let legacy_cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints: noop_constraints(),
            search_mode: SearchMode::Alns,
            initial_build: None,
            init_budget_seconds: Some(0.0),
            archive: Some(crate::archive::ArchiveConfig::default()),
            timeout: Duration::from_secs(2),
            top_n: 8,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut legacy =
            SearchEngine::try_new(evaluator(trees, &vocab, sets, &items), legacy_cfg).unwrap();
        let legacy_outcome = legacy.run(&items);
        assert!(
            !legacy_outcome.archive.is_empty(),
            "legacy run must archive"
        );

        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let mut selected_cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints: noop_constraints(),
            search_mode: SearchMode::Alns,
            initial_build: None,
            init_budget_seconds: Some(0.0),
            archive: Some(crate::archive::ArchiveConfig::default()),
            timeout: Duration::from_secs(2),
            top_n: 8,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        selected_cfg.frontier_baseline = Some(Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Build::default()
        });
        selected_cfg.frontier_cost_weights =
            Some(gd_model::build_policy::ChangeCostWeights::from_pairs(["mastery=1"]).unwrap());
        selected_cfg.frontier_schema = Some(schema);
        let mut selected =
            SearchEngine::try_new(evaluator(trees, &vocab, sets, &items), selected_cfg).unwrap();
        let selected_outcome = selected.run(&items);
        assert!(
            !selected_outcome.archive.is_empty(),
            "selected run must archive"
        );
        assert!(
            selected_outcome
                .archive
                .iter()
                .all(|entry| entry.point.frontier.is_some())
        );

        let legacy_entry = legacy_outcome.archive.first().unwrap();
        let selected_entry = selected_outcome.archive.first().unwrap();
        assert_eq!(legacy_entry.hash, selected_entry.hash);
        assert_ne!(legacy_entry.point.frontier, selected_entry.point.frontier);
        assert_eq!(
            selected_entry.point.frontier.unwrap().schema.axes()[1].metric,
            crate::archive::FrontierMetric::ChangeCost
        );
        assert!(
            selected_entry.point.frontier.unwrap().values[1].is_finite(),
            "the actual ordinary run must retain the selected change-cost value"
        );
    }

    #[test]
    fn ordinary_run_fails_closed_when_frontier_cost_forbids_mastery_changes() {
        let (vocab, trees, items, _baseline, sets) = change_budget_fixture();
        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let mut engine = SearchEngine::try_new(
            evaluator(trees, &vocab, sets, &items),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                archive: Some(crate::archive::ArchiveConfig::default()),
                frontier_schema: Some(schema),
                frontier_baseline: Some(Build {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    ..Build::default()
                }),
                frontier_cost_weights: Some(gd_model::build_policy::ChangeCostWeights::default()),
                timeout: Duration::from_millis(500),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
        .unwrap();
        let outcome = engine.run(&items);
        assert!(outcome.evals > 0);
        assert!(outcome.archive.is_empty());
    }

    #[test]
    fn ordinary_alns_selected_frontier_changes_shared_retained_result() {
        let (vocab, trees, items, _baseline, sets) = change_budget_fixture();
        let make_shared = |schema| {
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::diverse::SharedArchive::new_with_schema(
                    crate::archive::ArchiveConfig::default(),
                    schema,
                    64,
                    0,
                    32,
                    None,
                    1,
                    None,
                ),
            ))
        };
        let run = |schema, shared| {
            let mut cfg = SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                init_budget_seconds: Some(0.0),
                timeout: Duration::from_secs(10),
                diverse: Some(DiverseSink {
                    chain: 0,
                    shared,
                    stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    repair_interval: 0,
                    recent_window: 32,
                    bias_strength: 0.0,
                    bias_dims: None,
                    confidence_gate: false,
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            };
            cfg.frontier_schema = schema;
            if schema.is_some() {
                cfg.frontier_baseline = Some(Build {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    ..Build::default()
                });
                cfg.frontier_cost_weights = Some(
                    gd_model::build_policy::ChangeCostWeights::from_pairs(["mastery=1"]).unwrap(),
                );
            }
            let mut engine =
                SearchEngine::try_new(evaluator(trees, &vocab, sets, &items), cfg).unwrap();
            let _ = engine.run(&items);
        };
        let selected_schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let legacy_shared = make_shared(None);
        let selected_shared = make_shared(Some(selected_schema));
        run(None, legacy_shared.clone());
        run(Some(selected_schema), selected_shared.clone());
        let legacy_hashes: std::collections::HashSet<u64> = legacy_shared
            .lock()
            .unwrap()
            .archive
            .entries()
            .iter()
            .map(|entry| entry.hash)
            .collect();
        let selected_hashes: std::collections::HashSet<u64> = selected_shared
            .lock()
            .unwrap()
            .archive
            .entries()
            .iter()
            .map(|entry| entry.hash)
            .collect();
        assert!(!legacy_hashes.is_empty());
        assert!(!selected_hashes.is_empty());
        assert_ne!(legacy_hashes, selected_hashes);
    }

    #[test]
    fn resolved_item_component_affix_and_set_grants_change_frontier_cost() {
        let mut vocab = StatVocab::new();
        let trees = Box::leak(Box::new([
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ]));
        let grant_paths = ["grant/item", "grant/component", "grant/affix", "grant/set"];
        let mut db = db_with(
            vec![gear_item("grant-head", Slot::Head, false)],
            HashMap::new(),
        );
        db.items[0].set = Some("grant-set".to_string());
        for path in grant_paths {
            let mut grant_skill = main_skill(&mut vocab);
            grant_skill.path = path.to_string();
            grant_skill.type_name = "Skill_AttackProjectile".to_string();
            db.grants.skills.insert(path.to_string(), grant_skill);
        }
        let grant = |path: &str| ItemGrant {
            skill: path.to_string(),
            level: GrantLevel::Fixed(1),
            auto_controller: None,
        };
        db.items[0].granted_skills = vec![grant(grant_paths[0])];
        let mut component = addon("grant-component", vec![("head", true)]);
        component.granted_skills = vec![grant(grant_paths[1])];
        db.components.push(component);
        let mut affix = addon("grant-affix", vec![("head", true)]);
        affix.granted_skills = vec![grant(grant_paths[2])];
        db.prefixes.push(affix);
        let mut sets = HashMap::new();
        sets.insert(
            "grant-set".to_string(),
            SetRecord {
                path: "grant-set".to_string(),
                name: "Grant Set".to_string(),
                members: vec!["grant-head".to_string()],
                stats: vec![vec![]],
                conversions: vec![],
                skill_bonuses: vec![vec![]],
                mastery_bonuses: vec![vec![]],
                skill_modifiers: vec![vec![]],
                granted_skills: vec![vec![grant(grant_paths[3])]],
                dual_wield_melee: vec![false],
                dual_wield_ranged: vec![false],
            },
        );
        db.sets = sets;
        db.by_path.insert("grant-head".to_string(), 0);
        db.components[0].id = 0;
        db.component_by_path
            .insert("grant-component".to_string(), 0);
        let ev = evaluator(trees, &vocab, &db.sets, &db);
        let baseline = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Build::default()
        };
        let candidate = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Head, "grant-head".to_string())]),
                prefix: HashMap::from([(Slot::Head, "grant-affix".to_string())]),
                component: HashMap::from([(Slot::Head, "grant-component".to_string())]),
                ..Default::default()
            },
            ..Build::default()
        };
        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let weights = gd_model::build_policy::ChangeCostWeights::default();
        let engine = SearchEngine::try_new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                frontier_schema: Some(schema),
                frontier_baseline: Some(baseline.clone()),
                frontier_cost_weights: Some(weights),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
        .unwrap();
        let resolved = engine.resolved_button_count(&candidate);
        assert_eq!(resolved, 4, "all evaluator grant sources must resolve");
        let outcome = engine.eval(&candidate);
        let projection = engine
            .archive_point_for_build(&candidate, &outcome)
            .unwrap();
        let cost_index = schema
            .axes()
            .iter()
            .position(|axis| axis.metric == crate::archive::FrontierMetric::ChangeCost)
            .unwrap();
        assert_eq!(projection.frontier.unwrap().values[cost_index], 31.0);
    }

    #[test]
    fn feasible_build_always_outranks_infeasible_dps_spike() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let db = empty_db();
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), Default::default());

        let mut viable_raw = [0.0; N_TYPES];
        for t in [
            damage::PIERCE,
            damage::FIRE,
            damage::COLD,
            damage::LIGHTNING,
            damage::POISON,
        ] {
            viable_raw[t as usize] = 130.0;
        }
        for t in [
            damage::AETHER,
            damage::CHAOS,
            damage::VITALITY,
            damage::BLEEDING,
        ] {
            viable_raw[t as usize] = 105.0;
        }
        let viable = bundle(result_with(1.0, viable_raw));
        let impossible_glass_cannon = bundle(result_with(1_000_000_000.0, [0.0; N_TYPES]));
        assert!(engine.rank(&viable) > engine.rank(&impossible_glass_cannon));
    }

    #[test]
    fn execution_matrix_floor_is_a_search_feasibility_gate() {
        let vocab = StatVocab::new();
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let sets = HashMap::new();
        let db = empty_db();
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut out = bundle(result_with(100.0, [100.0; N_TYPES]));
        out.execution_aggregate = Some(100.0);
        out.execution_floor_deficit = Some(0.25);
        let report = engine.constraint_report(&out);
        assert!(!report.feasible);
        assert_eq!(report.violation_count, 1);
    }

    #[test]
    fn cheap_archive_gate_uses_execution_aggregate_for_new_dps_cell() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let db = empty_db();
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), Default::default());
        let mut config = crate::archive::ArchiveConfig::default();
        config.epsilons[crate::archive::Dimension::Dps as usize] = 100.0;
        let mut shared = crate::diverse::SharedArchive::new(config, 64, 16, 64, None, 1, None);
        let existing =
            crate::archive::ArchivePoint::new([100.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        assert_eq!(
            shared.insert(0, 1, Build::default(), existing),
            crate::diverse::InsertResult::Accepted
        );

        let mut selected = bundle(result_with(100.0, [100.0; N_TYPES]));
        // Static result DPS remains in the old cell, but the selected
        // execution aggregate belongs to a different dps epsilon cell.
        selected.execution_aggregate = Some(250.0);
        selected.farm = Some(0.0);
        let cheap = engine
            .archive_point_cheap(&Build::default(), &selected)
            .unwrap();
        assert_eq!(cheap.dps(), 250.0);
        assert!(
            !shared.contains_projection(&cheap),
            "execution-aware cheap projection must keep this new cell"
        );
    }

    #[test]
    fn ring_items_fill_both_ring_pools() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("ring-a", Slot::Ring1, false),
            gear_item("head-a", Slot::Head, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        db.by_path = HashMap::from([("ring-a".to_string(), 0u32), ("head-a".to_string(), 1u32)]);
        db.by_slot[slot_index(Slot::Ring1)].push(0);
        db.by_slot[slot_index(Slot::Ring2)].push(0);
        db.by_slot[slot_index(Slot::Head)].push(1);

        let pools = build_pools(&db, None);
        assert_eq!(pools.items[slot_index(Slot::Ring1)], vec![0]);
        assert_eq!(pools.items[slot_index(Slot::Ring2)], vec![0]);
        assert_eq!(pools.items[slot_index(Slot::Head)], vec![1]);
        assert!(pools.items[slot_index(Slot::MainHand)].is_empty());
    }

    #[test]
    fn pools_filter_augments_and_components_by_slot_flags() {
        let mut db = empty_db();
        db.augments = vec![
            addon("aug-head", vec![("head", true)]),
            addon("aug-ring", vec![("ring", true)]),
            addon("aug-none", vec![]),
            addon("aug-gun", vec![("ranged1h", true)]),
        ];
        db.components = vec![addon("comp-shield", vec![("shield", true)])];

        let pools = build_pools(&db, None);
        assert_eq!(pools.augments[slot_index(Slot::Head)], vec![0]);
        assert_eq!(pools.augments[slot_index(Slot::Ring1)], vec![1]);
        assert_eq!(pools.augments[slot_index(Slot::Ring2)], vec![1]);
        assert_eq!(pools.augments[slot_index(Slot::MainHand)], vec![3]);
        assert_eq!(pools.components[slot_index(Slot::OffHand)], vec![0]);
        assert!(pools.components[slot_index(Slot::Head)].is_empty());
        // Augments and components live in separate pools/collections.
        assert!(pools.components[slot_index(Slot::Ring1)].is_empty());
    }

    #[test]
    fn item_pool_restricts_slot_candidates_to_owned_base_records() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("owned-head", Slot::Head, false),
            gear_item("unowned-head", Slot::Head, false),
            gear_item("owned-ring", Slot::Ring1, false),
            gear_item("unowned-ring", Slot::Ring1, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        for (i, it) in db.items.iter().enumerate() {
            db.by_path.insert(it.path.clone(), i as u32);
            for &s in fill_slots(it.slot) {
                db.by_slot[slot_index(s)].push(i as u32);
            }
        }
        let pool: std::collections::HashSet<String> =
            ["owned-head".to_string(), "owned-ring".to_string()]
                .into_iter()
                .collect();
        let pools = build_pools(&db, Some(&pool));
        let paths = |ids: &[u32]| -> Vec<&str> {
            ids.iter()
                .map(|&id| db.items[id as usize].path.as_str())
                .collect()
        };
        assert_eq!(
            paths(&pools.items[slot_index(Slot::Head)]),
            vec!["owned-head"]
        );
        assert_eq!(
            paths(&pools.items[slot_index(Slot::Ring1)]),
            vec!["owned-ring"]
        );
        // Rings fill both ring slots from the same filtered pool.
        assert_eq!(
            paths(&pools.items[slot_index(Slot::Ring2)]),
            vec!["owned-ring"]
        );
        assert!(pools.items[slot_index(Slot::MainHand)].is_empty());
        // Without the restriction every item returns.
        let open = build_pools(&db, None);
        assert_eq!(
            open.items[slot_index(Slot::Head)].len(),
            2,
            "unrestricted pools keep both head items"
        );
    }

    #[test]
    fn item_pool_leaves_components_and_augments_unrestricted() {
        let mut db = empty_db();
        db.augments = vec![addon("aug-head", vec![("head", true)])];
        db.components = vec![addon("comp-ring", vec![("ring", true)])];
        let pool: std::collections::HashSet<String> = ["records/items/not-this.dbr".to_string()]
            .into_iter()
            .collect();
        let restricted = build_pools(&db, Some(&pool));
        let open = build_pools(&db, None);
        assert_eq!(
            restricted.augments[slot_index(Slot::Head)],
            open.augments[slot_index(Slot::Head)],
            "craftable augments are not restricted by the loot pool"
        );
        assert_eq!(
            restricted.components[slot_index(Slot::Ring1)],
            open.components[slot_index(Slot::Ring1)],
            "craftable components are not restricted by the loot pool"
        );
    }

    #[test]
    fn item_pool_preserves_prefilter_exemptions_for_owned_items() {
        let mut vocab = StatVocab::new();
        let mut conv = gear_item("conv-head", Slot::Head, false);
        conv.conversions = vec![(1, 2, 1.0)];
        let mut skill = gear_item("skill-head", Slot::Head, false);
        skill.skill_bonuses = vec![("main".to_string(), 1)];
        let mut set_piece = gear_item("set-head", Slot::Head, false);
        set_piece.set = Some("set-a".to_string());
        let mut db = empty_db();
        db.items = vec![conv, skill, set_piece];
        for i in 3..103 {
            db.items
                .push(gear_item(&format!("plain-head-{i}"), Slot::Head, false));
        }
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        for (i, it) in db.items.iter().enumerate() {
            db.by_path.insert(it.path.clone(), i as u32);
            for &s in fill_slots(it.slot) {
                db.by_slot[slot_index(s)].push(i as u32);
            }
        }
        let stat = vocab.intern("offensivePhysicalMin");
        db.sets.insert(
            "set-a".to_string(),
            SetRecord {
                path: "set-a".to_string(),
                name: "Set A".to_string(),
                members: vec!["set-head".to_string()],
                stats: vec![vec![], vec![(stat, 1.0)]],
                conversions: vec![],
                skill_bonuses: vec![],
                mastery_bonuses: vec![],
                skill_modifiers: vec![],
                granted_skills: vec![],
                dual_wield_melee: vec![],
                dual_wield_ranged: vec![],
            },
        );
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![Skill {
                path: "main".to_string(),
                ..empty_skill()
            }],
        }];
        let cfg = SearchConfig {
            main_skill: Some("main".to_string()),
            beam_width: 1,
            item_pool: Some(
                db.items
                    .iter()
                    .map(|it| it.path.clone())
                    .collect::<std::collections::HashSet<_>>(),
            ),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &db.sets, &db), cfg);
        let pool = build_pools(&db, engine.cfg.item_pool.as_ref());
        let kept = slot_candidates(&engine, &db, &pool.items[slot_index(Slot::Head)]);
        // k = max(8, 64): 64 scored plain items survive truncation, and the
        // three exempt classes (conversion, main-skill +skill, set member)
        // all survive among the owned items.
        assert_eq!(kept.len(), 67);
        let kept_paths: std::collections::HashSet<&str> = kept
            .iter()
            .map(|&id| db.items[id as usize].path.as_str())
            .collect();
        assert!(kept_paths.contains("conv-head"));
        assert!(kept_paths.contains("skill-head"));
        assert!(kept_paths.contains("set-head"));
        for p in kept_paths {
            assert!(
                engine.cfg.item_pool.as_ref().unwrap().contains(p),
                "kept candidate {p} is outside the item pool"
            );
        }
    }

    #[test]
    fn item_pool_lock_validation_fails_closed_outside_the_pool() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("wanted-head", Slot::Head, false),
            gear_item("owned-ring", Slot::Ring1, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
            it.name = it.path.clone();
        }
        for (i, it) in db.items.iter().enumerate() {
            db.by_path.insert(it.path.clone(), i as u32);
            for &s in fill_slots(it.slot) {
                db.by_slot[slot_index(s)].push(i as u32);
            }
        }
        let locks = [LockSpec {
            fragment: "wanted".to_string(),
            count: 1,
        }];
        // No pool: the lock resolves against the full database.
        assert_eq!(validate_locks(&locks, &db, None).unwrap().len(), 1);
        // Pool without the matching item: fail closed with a clear error.
        let pool: std::collections::HashSet<String> =
            ["owned-ring".to_string()].into_iter().collect();
        let err = validate_locks(&locks, &db, Some(&pool)).unwrap_err();
        assert!(
            err.contains("outside the --item-pool restriction"),
            "unexpected error: {err}"
        );
        // Pool containing the matching item: the lock resolves to it only.
        let pool: std::collections::HashSet<String> =
            ["wanted-head".to_string()].into_iter().collect();
        let matched = validate_locks(&locks, &db, Some(&pool)).unwrap();
        assert_eq!(matched.len(), 1);
        assert_eq!(
            matched[0].matched,
            vec![("wanted-head".to_string(), 0, Slot::Head)]
        );
    }

    #[test]
    fn addon_filter_uses_actual_weapon_subtype_and_level() {
        let addons = vec![
            addon("sword-only", vec![("sword", true)]),
            addon("gun-only", vec![("ranged1h", true)]),
            addon("sword-too-high", vec![("sword", true)]),
        ];
        let mut addons = addons;
        addons[2].reqs[0] = 101;
        let mut sword = gear_item("sword", Slot::MainHand, false);
        sword.type_name = "WeaponMelee_Sword".to_string();

        assert_eq!(
            applicable_addon_ids(&[0, 1, 2], &addons, &sword, 100),
            vec![0]
        );
    }

    #[test]
    fn addon_candidates_cover_every_pool_pair_and_none() {
        let augs = vec![3u32, 7u32];
        let comps = vec![9u32];
        let cands: Vec<(Option<usize>, Option<usize>)> = addon_candidates(&augs, &comps).collect();
        assert_eq!(cands.len(), (augs.len() + 1) * (comps.len() + 1));
        assert!(cands.contains(&(None, None)));
        assert!(cands.contains(&(Some(3), None)));
        assert!(cands.contains(&(Some(7), None)));
        assert!(cands.contains(&(None, Some(9))));
        assert!(cands.contains(&(Some(3), Some(9))));
        assert!(cands.contains(&(Some(7), Some(9))));
    }

    #[test]
    fn addon_search_scores_granted_skill_levels() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let skill = Skill {
            path: "main".to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 2,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![
                vec![(flat_min, 100.0), (flat_max, 100.0)],
                vec![(flat_min, 1_000.0), (flat_max, 1_000.0)],
            ],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![skill],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let sets = HashMap::new();
        let mut db = db_with(vec![gear_item("head", Slot::Head, false)], sets);
        let plain = addon("plain", vec![("head", true)]);
        let mut skilled = addon("skilled", vec![("head", true)]);
        skilled.skill_bonuses.push(("main".to_string(), 1));
        db.augments = vec![plain, skilled];

        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        let cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &db.sets, &db), cfg);
        let mut build = Build {
            level: 100,
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.skills.points.insert("main".to_string(), 1);
        build.gear.items.insert(Slot::Head, "head".to_string());

        let addon_evals = std::sync::atomic::AtomicU64::new(0);
        let (aug, _) = engine.pick_addon_best(
            Slot::Head,
            &[0, 1],
            &[],
            &build,
            &addon_evals,
            Instant::now() + Duration::from_secs(1),
        );
        build.gear.augment.remove(&Slot::Head);
        if let Some(path) = aug {
            build.gear.augment.insert(Slot::Head, path);
        }

        assert_eq!(
            build.gear.augment.get(&Slot::Head).map(String::as_str),
            Some("skilled")
        );
    }

    #[test]
    fn addon_search_uses_constraint_first_rank_not_damage_alone() {
        let mut vocab = StatVocab::new();
        let fire_resist = vocab.intern("defensiveFire");
        let physical_pct = vocab.intern("offensivePhysicalModifier");
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let sets = HashMap::new();
        let mut db = db_with(vec![gear_item("head", Slot::Head, false)], sets);
        let mut glass_cannon = addon("glass-cannon", vec![("head", true)]);
        glass_cannon.stats.push((physical_pct, 10_000.0));
        let mut viable = addon("viable", vec![("head", true)]);
        viable.stats.push((fire_resist, 80.0));
        db.augments = vec![glass_cannon, viable];

        let mut constraints = BuildConstraints::ultimate();
        constraints.difficulty = gd_evaluator::quality::Difficulty::Normal;
        constraints.min_resists = [0.0; N_TYPES];
        constraints.min_resists[damage::FIRE as usize] = 80.0;
        let cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &db.sets, &db), cfg);
        let mut build = Build {
            level: 100,
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.skills.points.insert("main".to_string(), 1);
        build.gear.items.insert(Slot::Head, "head".to_string());

        let mut glass_build = build.clone();
        glass_build
            .gear
            .augment
            .insert(Slot::Head, "glass-cannon".to_string());
        let mut viable_build = build.clone();
        viable_build
            .gear
            .augment
            .insert(Slot::Head, "viable".to_string());
        let glass_result = engine.eval(&glass_build);
        let viable_result = engine.eval(&viable_build);
        assert!(glass_result.result.dps > viable_result.result.dps);
        assert!(
            !engine
                .cfg
                .constraints
                .evaluate(&glass_result.result)
                .feasible
        );
        assert!(
            engine
                .cfg
                .constraints
                .evaluate(&viable_result.result)
                .feasible
        );

        let (aug, _) = engine.pick_addon_best(
            Slot::Head,
            &[0, 1],
            &[],
            &build,
            &std::sync::atomic::AtomicU64::new(0),
            Instant::now() + Duration::from_secs(1),
        );
        build.gear.augment.remove(&Slot::Head);
        if let Some(path) = aug {
            build.gear.augment.insert(Slot::Head, path);
        }

        assert_eq!(
            build.gear.augment.get(&Slot::Head).map(String::as_str),
            Some("viable")
        );
    }

    #[test]
    fn loadout_legal_rejects_two_hander_with_offhand() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("big", Slot::MainHand, true),
            gear_item("small", Slot::MainHand, false),
            gear_item("board", Slot::OffHand, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        db.by_path = HashMap::from([
            ("big".to_string(), 0u32),
            ("small".to_string(), 1u32),
            ("board".to_string(), 2u32),
        ]);

        let two_and_off = HashMap::from([
            (Slot::MainHand, "big".to_string()),
            (Slot::OffHand, "board".to_string()),
        ]);
        assert!(!loadout_legal(&db, &two_and_off));

        let one_and_off = HashMap::from([
            (Slot::MainHand, "small".to_string()),
            (Slot::OffHand, "board".to_string()),
        ]);
        assert!(loadout_legal(&db, &one_and_off));

        let two_alone = HashMap::from([(Slot::MainHand, "big".to_string())]);
        assert!(loadout_legal(&db, &two_alone));

        let off_alone = HashMap::from([(Slot::OffHand, "board".to_string())]);
        assert!(loadout_legal(&db, &off_alone));
    }

    #[test]
    fn builds_equal_detects_identical_and_distinct() {
        let a = Build {
            classes: [1, 2],
            mastery: [35, 40],
            ..Default::default()
        };
        let b = Build {
            classes: [1, 2],
            mastery: [35, 40],
            ..Default::default()
        };
        let c = Build {
            classes: [1, 3],
            mastery: [35, 40],
            ..Default::default()
        };
        assert!(builds_equal(&a, &b));
        assert!(!builds_equal(&a, &c));
    }

    #[test]
    fn accepted_candidate_precedes_reseed_and_reseed_hash_survives_iteration() {
        let original = Build {
            classes: [1, 2],
            mastery: [10, 10],
            ..Default::default()
        };
        let accepted = Build {
            classes: [1, 2],
            mastery: [20, 20],
            ..Default::default()
        };
        let semantically_same_reseed = accepted.clone();
        let reseed = Build {
            classes: [1, 2],
            mastery: [30, 30],
            ..Default::default()
        };
        let accepted_hash = gd_evaluator::hashes::full_hash(&accepted);
        let reseed_hash = gd_evaluator::hashes::full_hash(&reseed);
        assert_ne!(accepted_hash, reseed_hash);
        assert_eq!(
            accepted_hash,
            gd_evaluator::hashes::full_hash(&semantically_same_reseed)
        );

        let mut incumbent = original.clone();
        let mut incumbent_f = 1.0;
        let mut best = original;
        let mut best_f = 1.0;
        let mut ctl = AlnsController::new(42, 1.0, &["destroy"], &["repair"], false);
        SearchEngine::<'static>::complete_alns_iteration(
            true,
            accepted,
            3.0,
            &mut incumbent,
            &mut incumbent_f,
            &mut best,
            &mut best_f,
            |incumbent, incumbent_f| {
                if SearchEngine::<'static>::replace_incumbent_if_changed(
                    incumbent,
                    incumbent_f,
                    semantically_same_reseed,
                    3.0,
                ) {
                    ctl.record_reseed();
                }
                if SearchEngine::<'static>::replace_incumbent_if_changed(
                    incumbent,
                    incumbent_f,
                    reseed,
                    2.0,
                ) {
                    ctl.record_reseed();
                }
            },
        );

        assert_eq!(ctl.stats().reseeds, 1);
        assert_eq!(gd_evaluator::hashes::full_hash(&incumbent), reseed_hash);
        assert_eq!(gd_evaluator::hashes::full_hash(&best), accepted_hash);
        assert_eq!(incumbent_f, 2.0);
        assert_eq!(best_f, 3.0);
    }

    #[test]
    fn slot_flags_match_expected_slots() {
        assert!(items::flag_matches_slot("head", Slot::Head));
        assert!(!items::flag_matches_slot("head", Slot::Chest));
        assert!(items::flag_matches_slot("ring", Slot::Ring1));
        assert!(items::flag_matches_slot("bracelet", Slot::Ring2));
        assert!(!items::flag_matches_slot("ring", Slot::Amulet));
        assert!(items::flag_matches_slot("sword2h", Slot::MainHand));
        assert!(items::flag_matches_slot("ranged1h", Slot::MainHand));
        assert!(!items::flag_matches_slot("shield", Slot::MainHand));
        assert!(items::flag_matches_slot("shield", Slot::OffHand));
        assert!(items::flag_matches_slot("focus", Slot::OffHand));
        assert!(!items::flag_matches_slot("offhand", Slot::MainHand));
    }

    #[test]
    fn build_affix_pools_excludes_ascended_leaves() {
        let mut db = empty_db();
        db.prefixes = vec![
            gear_item("prefix/ordinary", Slot::Amulet, false),
            gear_item("prefix/ascended", Slot::Amulet, false),
        ];
        db.suffixes = vec![
            gear_item("suffix/ordinary", Slot::Amulet, false),
            gear_item("suffix/ascended", Slot::Amulet, false),
        ];
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefix_accessory.dbr".to_string(),
            vec!["prefix/ordinary".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffix_accessory.dbr".to_string(),
            vec!["suffix/ordinary".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/ascended/ascendedtables/prefix_accessory_ascended.dbr"
                .to_string(),
            vec!["prefix/ascended".to_string(), "suffix/ascended".to_string()],
        );
        db.ascended_tables.insert(
            "records/items/lootaffixes/ascended/ascendedtables/prefix_accessory_ascended.dbr"
                .to_string(),
            gd_model::items::AscendedTableRule {
                tier: gd_model::items::AscendedTier::Common,
                families: vec![gd_model::items::AscendedFamily::Accessory],
            },
        );

        let (prefixes, suffixes) = build_affix_pools(&db);
        assert_eq!(
            prefixes[gd_model::items::AffixFamily::Jewelry.index()],
            vec![0],
            "ordinary prefix remains searchable"
        );
        assert_eq!(
            suffixes[gd_model::items::AffixFamily::Jewelry.index()],
            vec![0],
            "ordinary suffix remains searchable"
        );
        assert_eq!(
            items::affix_ascended_tier(&db, "prefix/ascended"),
            Some(gd_model::items::AscendedTier::Common),
            "the DB diagnostic still identifies the imported ascended leaf"
        );
    }

    #[test]
    fn prefixunique_search_pool_requires_a_prefix_table_edge() {
        let mut db = empty_db();
        db.prefixes = vec![
            gear_item(
                "records/items/lootaffixes/prefixunique/a001.dbr",
                Slot::Ring1,
                false,
            ),
            gear_item(
                "records/items/lootaffixes/prefixunique/suffix_only.dbr",
                Slot::Ring1,
                false,
            ),
            gear_item(
                "records/items/lootaffixes/prefixunique/unknown_table_only.dbr",
                Slot::Ring1,
                false,
            ),
        ];
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixa001.dbr".to_string(),
            vec!["records/items/lootaffixes/prefixunique/a001.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixa01_accessory_all.dbr".to_string(),
            vec!["records/items/lootaffixes/prefixunique/suffix_only.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/misc/prefixa001.dbr".to_string(),
            vec!["records/items/lootaffixes/prefixunique/unknown_table_only.dbr".to_string()],
        );

        let (prefixes, suffixes) = build_affix_pools(&db);
        assert_eq!(
            prefixes[gd_model::items::AffixFamily::Jewelry.index()],
            vec![0],
            "the source-backed prefix table admits its unique leaf"
        );
        assert!(suffixes.iter().all(Vec::is_empty));
    }

    #[test]
    fn fold_set_tiers_replaces_lower_tier_when_count_rises() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec!["i1".to_string(), "i2".to_string(), "i3".to_string()],
                stats: vec![vec![(life, 10.0)], vec![(life, 25.0)], vec![(life, 50.0)]],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );

        let fold = |count: u32| {
            let mut base = vec![0.0; vocab.len()];
            let mut counts = HashMap::new();
            counts.insert("set_a".to_string(), count);
            fold_set_tiers(&mut base, &counts, &sets);
            base[life as usize]
        };
        assert_eq!(fold(1), 10.0, "1 piece -> the 1-piece tier");
        assert_eq!(
            fold(2),
            25.0,
            "2 pieces REPLACE the 1-piece tier, not 10 + 25"
        );
        assert_eq!(
            fold(3),
            50.0,
            "3 pieces REPLACE the 2-piece tier, not 10 + 25 + 50"
        );
    }

    #[test]
    fn fold_set_tiers_leaves_sets_untouched_when_no_pieces_equipped() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec!["i1".to_string()],
                stats: vec![vec![(life, 10.0)]],
                conversions: vec![],
                skill_bonuses: vec![vec![]],
                mastery_bonuses: vec![vec![]],
                skill_modifiers: vec![vec![]],
                granted_skills: vec![vec![]],
                dual_wield_melee: vec![false],
                dual_wield_ranged: vec![false],
            },
        );
        let mut base = vec![0.0; vocab.len()];
        let counts = HashMap::new();
        fold_set_tiers(&mut base, &counts, &sets);
        assert_eq!(base[life as usize], 0.0, "no equipped set, no tier folded");
    }

    #[test]
    fn gear_requirements_include_active_set_tier_stats() {
        let mut vocab = StatVocab::new();
        let strength = vocab.intern("characterStrength");
        let mut member = gear_item("set/member", Slot::Ring1, false);
        member.set = Some("set_a".to_string());
        let mut gated = gear_item("set/gated", Slot::Ring2, false);
        gated.set = Some("set_a".to_string());
        gated.reqs[1] = 100;
        let sets = HashMap::from([(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![member.path.clone(), gated.path.clone()],
                stats: vec![vec![], vec![(strength, 100.0)]],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 2],
                mastery_bonuses: vec![vec![]; 2],
                skill_modifiers: vec![vec![]; 2],
                granted_skills: vec![vec![]; 2],
                dual_wield_melee: vec![false; 2],
                dual_wield_ranged: vec![false; 2],
            },
        )]);
        let member_path = member.path.clone();
        let gated_path = gated.path.clone();
        let db = db_with(vec![member, gated], sets.clone());
        let trees = [
            ClassTree {
                id: 0,
                name: "A".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
            ClassTree {
                id: 1,
                name: "B".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let mut ev = evaluator(&trees, &vocab, &sets, &db);
        ev.item_sets
            .insert(member_path.clone(), vec!["set_a".to_string()]);
        ev.item_sets
            .insert(gated_path.clone(), vec!["set_a".to_string()]);
        let engine = SearchEngine::new(ev, SearchConfig::default());

        let mut build = Build::default();
        build.classes = [0, 1];
        build.gear.items.insert(Slot::Ring1, member_path);
        build.gear.items.insert(Slot::Ring2, gated_path);
        assert!(
            engine.gear_requirements_met(&build),
            "the 2-piece set tier grants the strength needed by Ring2"
        );
        build.gear.items.remove(&Slot::Ring1);
        assert!(
            !engine.gear_requirements_met(&build),
            "without the active set tier the gated item is illegal"
        );
    }

    #[test]
    fn narrow_beam_retains_weak_set_pieces_whose_completed_set_wins() {
        let mut vocab = StatVocab::new();
        let flat = vocab.intern("offensivePhysical");
        let phys_pct = vocab.intern("offensivePhysicalModifier");
        // The completed set's 3-piece tier caps every constrained resist so the
        // finished build flips the hard resists_ok gate (rank tier 1).
        let mut tier3 = vec![(phys_pct, 200.0)];
        for &t in &charsheet::CONSTRAINT_RESISTS {
            tier3.push((
                vocab.intern(&format!("defensive{}", damage::field_name(t))),
                80.0,
            ));
        }
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                // 1 piece: nothing (individually weak); 2 pieces: +100%
                // physical; 3 pieces: +200% physical AND capped resists.
                stats: vec![vec![], vec![(phys_pct, 100.0)], tier3],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );

        let items = vec![
            stat_item("item1", Slot::Head, vec![]),
            stat_item("item2", Slot::Chest, vec![]),
            stat_item("item3", Slot::Legs, vec![]),
            stat_item("strong-head", Slot::Head, vec![(flat, 10.0)]),
            stat_item("strong-chest", Slot::Chest, vec![(flat, 10.0)]),
            stat_item("strong-legs", Slot::Legs, vec![(flat, 10.0)]),
        ];
        let db = db_with(items, sets.clone());

        let main = main_skill(&mut vocab);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        };
        let trees = [tree];
        let ev = evaluator(&trees, &vocab, &sets, &db);

        let cfg = SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            beam_width: 2, // narrow: weak pieces must be retained to win.
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);

        let mut build = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        let pools = engine.build_pools(&db);
        let mut evals = 0u64;
        engine.gear_beam(
            &mut build,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );
        assert!(evals > 0);

        let gear = &build.gear.items;
        assert_eq!(
            gear.get(&Slot::Head).map(String::as_str),
            Some("item1"),
            "beam must retain the weak set head piece"
        );
        assert_eq!(
            gear.get(&Slot::Chest).map(String::as_str),
            Some("item2"),
            "beam must retain the weak set chest piece"
        );
        assert_eq!(
            gear.get(&Slot::Legs).map(String::as_str),
            Some("item3"),
            "beam must retain the weak set legs piece"
        );

        // The completed set beats the all-strong alternative on DPS and is the
        // only loadout that satisfies the 80% resist constraint.
        let complete = build.clone();
        let mut all_strong = build.clone();
        all_strong
            .gear
            .items
            .insert(Slot::Head, "strong-head".to_string());
        all_strong
            .gear
            .items
            .insert(Slot::Chest, "strong-chest".to_string());
        all_strong
            .gear
            .items
            .insert(Slot::Legs, "strong-legs".to_string());
        let r_complete = engine.eval(&complete);
        let r_strong = engine.eval(&all_strong);
        assert!(
            r_complete.result.dps > r_strong.result.dps,
            "completed set DPS {} must beat all-strong {}",
            r_complete.result.dps,
            r_strong.result.dps
        );
        assert!(
            r_complete.result.resists_ok,
            "completed set caps all constrained resists"
        );
        assert!(
            !r_strong.result.resists_ok,
            "all-strong gear leaves resists uncapped"
        );
    }

    /// One item per head/chest/legs slot (all members of `set_a`) so
    /// gear_beam and set_repair have real pools and sets to process.
    fn deadline_fixture_setup() -> (Vec<Item>, HashMap<String, SetRecord>, SearchConfig) {
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "head-a".to_string(),
                    "chest-a".to_string(),
                    "legs-a".to_string(),
                ],
                stats: vec![vec![], vec![], vec![]],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );
        let items = vec![
            stat_item("head-a", Slot::Head, vec![]),
            stat_item("chest-a", Slot::Chest, vec![]),
            stat_item("legs-a", Slot::Legs, vec![]),
        ];
        let cfg = SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        (items, sets, cfg)
    }

    #[test]
    fn crossroads_color_variants_can_be_picked_together() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let star_stats = HashMap::from([(
            "records/skills/devotion/tier1_15a.dbr".to_string(),
            vec![(life, 100.0)],
        )]);
        let constellations = HashMap::from([
            (
                "crossroads-a".to_string(),
                vec!["records/skills/devotion/tier1_15a.dbr".to_string()],
            ),
            (
                "crossroads-b".to_string(),
                vec!["records/skills/devotion/tier1_15b.dbr".to_string()],
            ),
        ]);
        let mut aff_a = [(0.0f32, 0.0f32); 5];
        aff_a[4] = (1.0, 0.0); // Primordial Crossroads
        let mut aff_b = [(0.0f32, 0.0f32); 5];
        aff_b[1] = (1.0, 0.0); // Chaos Crossroads
        let affinity = HashMap::from([
            ("crossroads-a".to_string(), aff_a),
            ("crossroads-b".to_string(), aff_b),
        ]);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: Vec::new(),
        }];
        let items = db_with(Vec::new(), HashMap::new());
        let sets = HashMap::new();
        let ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: Box::leak(Box::new(constellations)),
            star_stats: Box::leak(Box::new(star_stats)),
            affinity: Box::leak(Box::new(affinity)),
            devotion_names: Box::leak(Box::new(HashMap::<String, String>::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: &sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::SheetRefs::default(),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        let mut engine = SearchEngine::new(ev, SearchConfig::default());
        let mut build = Build {
            classes: [0, 0],
            ..Default::default()
        };
        let mut evals = 0u64;
        engine.devotions_beam(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(5),
        );
        assert_eq!(
            build.devotions.constellations.len(),
            2,
            "both Crossroads color variants may be allocated: {:?}",
            build.devotions.constellations
        );
        for p in ["crossroads-a", "crossroads-b"] {
            assert!(
                build.devotions.constellations.iter().any(|c| c == p),
                "missing Crossroads variant {p}"
            );
        }
    }

    #[test]
    fn add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete() {
        let mut vocab = StatVocab::new();
        let phys_pct = vocab.intern("offensivePhysicalModifier");
        let life = vocab.intern("characterLife");
        // A cheap feeder (1 point, Crossroads-shaped) grants Eldritch for a
        // strong constellation that then self-supports (official rule) and
        // makes the feeder obsolete. Five one-point fillers with distinct
        // physical % make the scoped nine-point budget binding: the growing
        // beam is stuck with the feeder plus four fillers, while the
        // add/remove search drops the feeder and spends the freed point on
        // the fifth filler — strictly more % damage.
        let mut constellations = HashMap::new();
        let mut star_stats = HashMap::new();
        constellations.insert("feeder".to_string(), vec!["star/feeder".to_string()]);
        star_stats.insert("star/feeder".to_string(), vec![(life, 10.0)]);
        let strong_stars: Vec<String> = (0..4).map(|i| format!("star/strong{i}")).collect();
        for s in &strong_stars {
            star_stats.insert(s.clone(), vec![(phys_pct, 50.0)]);
        }
        constellations.insert("strong".to_string(), strong_stars);
        for i in 0..5 {
            let star = format!("star/filler{i}");
            star_stats.insert(star.clone(), vec![(phys_pct, i as f32 + 1.0)]);
            constellations.insert(format!("filler{i:02}"), vec![star]);
        }
        let mut aff_feeder = [(0.0f32, 0.0f32); 5];
        aff_feeder[0] = (1.0, 0.0); // grants Eldritch, requires nothing
        let mut aff_strong = [(0.0f32, 0.0f32); 5];
        aff_strong[0] = (2.0, 1.0); // requires Eldritch 1, self-supports 2
        let mut affinity = HashMap::new();
        affinity.insert("feeder".to_string(), aff_feeder);
        affinity.insert("strong".to_string(), aff_strong);
        let mut names = HashMap::new();
        names.insert("feeder".to_string(), "Crossroads".to_string());
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let db = db_with(Vec::new(), HashMap::new());
        let sets = HashMap::new();
        let mut ev = evaluator(&trees, &vocab, &sets, &db);
        ev.constellations = Box::leak(Box::new(constellations));
        ev.star_stats = Box::leak(Box::new(star_stats));
        ev.affinity = Box::leak(Box::new(affinity));
        ev.devotion_names = Box::leak(Box::new(names));
        let cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            devotion_budget: Some(9),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);
        let build = Build {
            level: 100,
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut evals = 0u64;
        let mut growing = build.clone();
        engine.growing_devotion_beam(&mut growing, &mut evals, deadline);
        assert!(
            growing
                .devotions
                .constellations
                .iter()
                .any(|c| c == "feeder"),
            "growing beam must keep the feeder: {:?}",
            growing.devotions.constellations
        );
        assert!(
            growing
                .devotions
                .constellations
                .iter()
                .any(|c| c == "strong"),
            "growing beam must reach the strong constellation"
        );
        let growing_dps = engine.eval(&growing).result.dps;

        let mut full = build.clone();
        engine.devotions_beam(&mut full, &mut evals, deadline);
        let full_dps = engine.eval(&full).result.dps;
        assert!(
            !full.devotions.constellations.iter().any(|c| c == "feeder"),
            "the obsolete feeder must be removed: {:?}",
            full.devotions.constellations
        );
        assert!(full.devotions.constellations.iter().any(|c| c == "strong"));
        assert_eq!(full.devotions.points_spent, 9);
        assert!(
            full_dps > growing_dps,
            "add/remove DPS {full_dps} must beat the growing beam's {growing_dps}"
        );
        // The reported layout must be legal under the shared rules (the same
        // check the search's own validator applies).
        let validator = BuildValidator::new(&trees, &db, engine.devotion_rules);
        assert!(
            validator.is_valid(&full),
            "layout must be valid in isolation: {:?}",
            validator.validate(&full)
        );
    }

    #[test]
    fn expired_deadline_bounds_work_in_every_phase() {
        let mut vocab = StatVocab::new();
        let main = main_skill(&mut vocab);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        };
        let trees = [tree];
        let (items, sets, cfg) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let mut engine = SearchEngine::new(ev, cfg);
        let pools = engine.build_pools(&db);
        // An already-passed deadline must be hit before any candidate
        // evaluation, so every phase is bounded to its (uncounted) warm-up.
        let deadline = Instant::now() - Duration::from_secs(1);

        let mut build = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        let mut evals = 0u64;
        engine.gear_beam(&mut build, &pools, &mut evals, deadline);
        assert_eq!(evals, 0, "gear_beam must stop before scanning any slot");

        let mut evals = 0u64;
        engine.skills_exact(&mut build, &mut evals, deadline);
        assert_eq!(evals, 0, "skills_exact must stop before any allocation");

        let mut evals = 0u64;
        engine.devotions_beam(&mut build, &mut evals, deadline);
        assert_eq!(evals, 0, "devotions_beam must stop before any round");

        let mut evals = 0u64;
        engine.attributes_exact(&mut build, &mut evals, deadline);
        assert_eq!(evals, 0, "attributes_exact must stop before enumeration");

        // gear_beam cleared the loadout; give set_repair a set member equipped
        // so its loop would have real work if the deadline were not honored.
        build.gear.items.insert(Slot::Head, "head-a".to_string());
        let mut evals = 0u64;
        engine.set_repair(&mut build, &pools, &db, &mut evals, deadline);
        assert_eq!(evals, 0, "set_repair must stop before any set attempt");
    }

    #[test]
    fn distant_deadline_leaves_phase_output_deterministic() {
        let mut vocab = StatVocab::new();
        let main = main_skill(&mut vocab);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        };
        let trees = [tree];
        let (items, sets, cfg) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let mut engine = SearchEngine::new(ev, cfg);
        let pools = engine.build_pools(&db);
        let mut build_a = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        let mut build_b = build_a.clone();
        // A far-future deadline must never trip, so two runs with the same
        // seed produce identical evals and identical gear.
        let deadline = Instant::now() + Duration::from_secs(3600);

        let mut evals_a = 0u64;
        engine.gear_beam(&mut build_a, &pools, &mut evals_a, deadline);
        let mut evals_b = 0u64;
        engine.gear_beam(&mut build_b, &pools, &mut evals_b, deadline);

        assert!(evals_a > 0, "distant deadline must still run the scan");
        assert_eq!(evals_a, evals_b);
        assert_eq!(build_a.gear.items, build_b.gear.items);
    }

    fn result_with_sheet(sheet: Sheet, dps: f32) -> BuildResult {
        BuildResult {
            sheet,
            dps,
            sheet_dps: 0.0,
            charges: 0.0,
            sheet_per_hit: 0.0,
            rate: 0.0,
            sheet_rate: 0.0,
            dmg_breakdown: [0.0; N_TYPES],
            dot_breakdown: [0.0; N_TYPES],
            dot_dps: 0.0,
            per_hit: [0.0; N_TYPES],
            ticks_per_sec: 0.0,
            rata_damage: 0.0,
            pets: Vec::new(),
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_use: 0.0,
            energy_cost_per_sec: 0.0,
            energy_reserved: 0.0,
            main_skill_cooldown: 0.0,
            reset_chance: 0.0,
            cast_time: 0.0,
            reset_chain_casts: 0.0,
            resists_ok: true,
            active_skills: 0,
            metrics: gd_model::skills::ButtonMetrics::default(),
            clear: Default::default(),
            rotation: None,
            leech: Default::default(),
            grants: Vec::new(),
            proc_buffs: Vec::new(),
            timed_buffs: Vec::new(),
        }
    }

    /// The survival objective: the scenario ensemble over the
    /// per-scenario TTW-with-sustain scores, with the per-scenario floors as
    /// hard constraints. The tankier build (physique attributes) outranks
    /// the glass cannon (cunning attributes) under `Objective::Survival`
    /// while the plain DPS objective prefers the glass cannon, and an
    /// unreachable floor makes the same build constraint-infeasible.
    #[test]
    fn survival_objective_prefers_the_build_that_lasts_longer() {
        // The survival path folds a real sheet, so the vocabulary must carry
        // the sheet stat names (the shared fixtures intern only the damage
        // fields).
        let mut vocab = StatVocab::new();
        for n in [
            "characterLife",
            "characterLifeModifier",
            "characterMana",
            "characterManaModifier",
            "characterStrength",
            "characterStrengthModifier",
            "characterDexterity",
            "characterDexterityModifier",
            "characterIntelligence",
            "characterIntelligenceModifier",
            "characterOffensiveAbility",
            "characterOffensiveAbilityModifier",
            "characterDefensiveAbility",
            "characterDefensiveAbilityModifier",
            "characterLifeRegen",
            "characterLifeRegenModifier",
            "characterManaRegen",
            "characterManaRegenModifier",
            "defensiveProtection",
            "defensiveProtectionModifier",
            "defensiveAbsorption",
            "defensiveAbsorptionModifier",
            "defensiveAllMaxResist",
            "offensiveCritDamageModifier",
            "characterAttackSpeed",
            "characterAttackSpeedModifier",
            "characterAttackSpeedMaxModifier",
            "characterSpellCastSpeedModifier",
            "characterSpellCastSpeedMaxModifier",
            "characterRunSpeedModifier",
            "characterRunSpeedMaxModifier",
            "defensiveElementalResistance",
            "defensiveAllResistance",
            "skillCooldownReduction",
            "skillManaCostReduction",
            "characterManaLimitReserve",
            "offensiveLifeLeechMin",
            "offensiveLifeLeechMax",
            "offensiveLifeLeechChance",
            "damageAbsorption",
            "damageAbsorptionPercent",
            "characterDodgePercent",
            "defensiveCrowdControl",
            "defensiveCrowdControlMaxResist",
            "defensiveBlock",
            "defensiveBlockChance",
        ] {
            vocab.intern(n);
        }
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            vocab.intern(&format!("defensive{tn}"));
            vocab.intern(&format!("defensive{tn}Modifier"));
            vocab.intern(&format!("defensive{tn}MaxResist"));
            vocab.intern(&format!("offensive{tn}Min"));
            vocab.intern(&format!("offensive{tn}Max"));
        }
        let mut main = main_skill(&mut vocab);
        main.level_stats[0].push((vocab.get("offensiveLifeLeechMin").unwrap(), 25.0));
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        };
        let trees = [tree];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];

        let survival_ev = || {
            let mut ev = evaluator(&trees, &vocab, &sets, &db);
            ev.sheet_refs = charsheet::sheet_refs(&vocab);
            ev
        };
        let mk = |objective, constraints| SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            objective,
            constraints,
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let tanky = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            attributes: [109, 0, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("main".to_string(), 1)]),
            },
            ..Build::default()
        };
        let glass = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            attributes: [0, 109, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("main".to_string(), 1)]),
            },
            ..Build::default()
        };

        // Survival: the 2,430-life/1,779-DA tanky build outlives the
        // 250-life glass cannon in every scenario.
        let engine = SearchEngine::new(
            survival_ev(),
            mk(Objective::Survival(Default::default()), constraints.clone()),
        );
        let tanky_out = engine.eval(&tanky);
        let glass_out = engine.eval(&glass);
        let tanky_report = engine.constraint_report(&tanky_out);
        let glass_report = engine.constraint_report(&glass_out);
        assert!(tanky_report.feasible && glass_report.feasible);
        let tanky_score = tanky_out
            .survival
            .as_ref()
            .map(|s| s.aggregate)
            .unwrap_or(0.0);
        let glass_score = glass_out
            .survival
            .as_ref()
            .map(|s| s.aggregate)
            .unwrap_or(0.0);
        assert!(
            tanky_score > glass_score,
            "survival prefers the tank: {tanky_score:.2} vs {glass_score:.2}"
        );
        assert!(engine.rank(&tanky_out) > engine.rank(&glass_out));

        // The allocator's static fast rank and whole-build survival path
        // consume the same per-target evaluator leech report. This build has
        // 25% skill-local ADCTH, so the equality is non-vacuous.
        let char_cfg = engine.char_config(&tanky);
        let survival_cfg = match &engine.cfg.objective {
            Objective::Survival(cfg) => cfg,
            _ => unreachable!(),
        };
        let targets: Vec<TargetProfile> = survival_cfg
            .scenarios
            .iter()
            .filter_map(|spec| gd_survival::Scenario::preset(spec.name))
            .map(|scenario| scenario.outgoing)
            .collect();
        let results = engine
            .ev
            .evaluate_targets(&tanky, Some("main"), &targets, &char_cfg);
        assert!(
            results
                .iter()
                .any(|result| result.leech.health_per_second > 0.0)
        );
        let (base, _, _) = gd_evaluator::build::fold_build_base(&engine.ev, &tanky, &char_cfg);
        let fast = crate::allocator::survival_scores_from_results(
            survival_cfg,
            results,
            &base,
            &tanky,
            &engine.ev,
        );
        let full = gd_survival::evaluate_survival(
            &engine.ev,
            &tanky,
            Some("main"),
            &char_cfg,
            survival_cfg,
            None,
        );
        assert!((fast.aggregate - full.scores.aggregate).abs() < 1e-6);
        assert_eq!(fast.outcomes.len(), full.scores.outcomes.len());
        for (fast_outcome, full_outcome) in fast.outcomes.iter().zip(&full.scores.outcomes) {
            assert_eq!(fast_outcome.scenario, full_outcome.scenario);
            assert!(
                (fast_outcome.leech_per_sec - full_outcome.leech_per_sec).abs() < 1e-6,
                "{} fast leech {} vs full {}",
                fast_outcome.scenario,
                fast_outcome.leech_per_sec,
                full_outcome.leech_per_sec
            );
            assert!((fast_outcome.score - full_outcome.score).abs() < 1e-6);
        }

        // Plain DPS (the default zero-DA target) prefers the glass cannon.
        let dps_engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            mk(Objective::Dps, constraints.clone()),
        );
        assert!(
            dps_engine.objective(&dps_engine.eval(&glass))
                > dps_engine.objective(&dps_engine.eval(&tanky))
        );

        // A floor beyond the horizon is a hard violation: the same tanky
        // build becomes infeasible with --min-survival celestial=500.
        let strict_cfg = gd_survival::SurvivalConfig {
            floors: vec![("celestial".to_string(), 500.0)],
            ..gd_survival::SurvivalConfig::default()
        };
        let strict = SearchEngine::new(
            survival_ev(),
            mk(Objective::Survival(strict_cfg), constraints),
        );
        let out = strict.eval(&tanky);
        let report = strict.constraint_report(&out);
        assert!(!report.feasible);
        assert!(report.survival_floor_deficit > 0.0);
    }

    #[test]
    fn optimize_survival_rank_uses_sorted_maximin_vectors_before_tie_score() {
        let mut vocab = StatVocab::new();
        let main = main_skill(&mut vocab);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        };
        let trees = [tree];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let cfg = SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            objective: Objective::Survival(Default::default()),
            constraints: noop_constraints(),
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let engine = SearchEngine::new(ev, cfg);
        let build = Build {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("main".to_string(), 1)]),
            },
            ..Build::default()
        };
        let mut first = engine.eval(&build);
        let mut second = first.clone();
        let first_scores = first.survival.as_mut().unwrap();
        let second_scores = second.survival.as_mut().unwrap();
        for (i, (a, b)) in first_scores
            .outcomes
            .iter_mut()
            .zip(&mut second_scores.outcomes)
            .enumerate()
        {
            // Keep sustain and the existing RankKey equal. Only the sorted
            // no-heal vectors differ, so this directly tests maximin order.
            a.time_to_death_seconds = 20.0 + i as f32;
            b.time_to_death_seconds = 10.0 + i as f32;
        }
        assert!(engine.optimize_rank(&first) > engine.optimize_rank(&second));
    }

    #[test]
    fn optimize_survival_rank_uses_dps_after_equal_survival_vectors() {
        let low = OptimizeRank {
            feasible: true,
            no_heal_ttw: [20.0; 6],
            sustain_per_sec: [100.0; 6],
            tie: (1, 0.0, 0.0, 1_000.0),
        };
        let high = OptimizeRank {
            tie: (1, 0.0, 0.0, 2_000.0),
            ..low
        };
        assert!(high > low);
    }

    #[test]
    fn optimize_infeasible_rank_keeps_constraint_ordering_before_survival() {
        let better_constraints = OptimizeRank {
            feasible: false,
            no_heal_ttw: [300.0; 6],
            sustain_per_sec: [300.0; 6],
            tie: (0, -1.0, -1.0, 10.0),
        };
        let worse_constraints = OptimizeRank {
            feasible: false,
            no_heal_ttw: [1.0; 6],
            sustain_per_sec: [1.0; 6],
            tie: (0, -2.0, -2.0, 100.0),
        };
        assert!(better_constraints > worse_constraints);
    }

    #[test]
    fn replacements_only_requires_some_to_some_addon_change() {
        let mut spec = Build::default();
        let mut result = spec.clone();
        spec.gear.component.insert(Slot::Head, "old".to_string());
        result.gear.component.insert(Slot::Head, "new".to_string());
        assert!(has_addon_replacement(&spec, &result));

        result.gear.component.remove(&Slot::Head);
        assert!(!has_addon_replacement(&spec, &result));
        result.gear.augment.insert(Slot::Head, "new".to_string());
        assert!(!has_addon_replacement(&spec, &result));
        spec.gear.component.insert(Slot::Relic, "old".to_string());
        result.gear.component.insert(Slot::Relic, "new".to_string());
        assert!(!has_addon_replacement(&spec, &result));
    }

    #[test]
    fn optimize_replacement_only_emits_trace_and_rejects_fill_only_result() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        vocab.intern("characterLifeModifier");
        let main = main_skill(&mut vocab);
        let mut mastery_a = empty_skill();
        mastery_a.max_level = 50;
        let mut mastery_b = empty_skill();
        mastery_b.max_level = 50;
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: mastery_a,
                skills: vec![main],
            },
            ClassTree {
                id: 1,
                name: "Test 2".to_string(),
                mastery: mastery_b,
                skills: Vec::new(),
            },
        ];
        let sets = HashMap::new();
        let mut db = db_with(vec![gear_item("head", Slot::Head, false)], sets.clone());
        let mut old = addon("old", vec![("head", true)]);
        old.stats = vec![(life, 100.0)];
        let mut new = addon("new", vec![("head", true)]);
        new.stats = vec![(life, 200.0)];
        old.id = 0;
        new.id = 1;
        db.components = vec![old, new];
        db.component_by_path.insert("old".to_string(), 0);
        db.component_by_path.insert("new".to_string(), 1);
        assert_eq!(
            build_pools(&db, None).components[slot_index(Slot::Head)],
            vec![0, 1]
        );
        let mut ev = evaluator(&trees, &vocab, &sets, &db);
        ev.constellations = Box::leak(Box::new(HashMap::from([(
            "devotion".to_string(),
            vec!["star".to_string()],
        )])));
        ev.sheet_refs = charsheet::sheet_refs(&vocab);
        let initial = Build {
            level: 100,
            classes: [0, 1],
            mastery: [10, 20],
            attributes: [50, 40, 19],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("main".to_string(), 1)]),
            },
            devotions: gd_model::build_spec::DevotionSet {
                stars: vec!["star".to_string()],
                points_spent: 1,
                ..Default::default()
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Head, "head".to_string())]),
                component: HashMap::from([(Slot::Head, "old".to_string())]),
                ..Default::default()
            },
            main_skill: Some("main".to_string()),
            rolls: std::collections::BTreeMap::from([(
                "Head".to_string(),
                gd_model::build_spec::SlotRollSeeds {
                    item_seed: 1,
                    component_seed: 2,
                    augment_seed: 3,
                    seed_rerolls: 4,
                    affix_rerolls: 5,
                },
            )]),
        };
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                objective: Objective::Survival(Default::default()),
                constraints: noop_constraints(),
                timeout: Duration::from_secs(10),
                search_mode: SearchMode::Optimize,
                optimize_replacements_only: true,
                initial_build: Some(initial.clone()),
                search_source: SearchSource::Hypothetical,
                ..SearchConfig::default()
            },
        );
        let outcome = engine.run(&db);
        let report = outcome
            .optimize
            .unwrap_or_else(|| panic!("replacement should be found: {:?}", outcome.rejection));
        assert!(!report.trace.steps.is_empty());
        assert_eq!(report.trace.baseline.scenarios.len(), 6);
        assert_eq!(report.trace.final_state.scenarios.len(), 6);
        assert!(report.trace.final_state.life > report.trace.baseline.life);
        assert!(
            report.trace.final_state.scenarios[0].no_heal_ttw
                > report.trace.baseline.scenarios[0].no_heal_ttw
        );
        let trace_json = serde_json::to_string(&report.trace).unwrap();
        assert_eq!(
            serde_json::from_str::<OptimizeTrace>(&trace_json).unwrap(),
            report.trace
        );
        assert!(
            report
                .changes
                .iter()
                .any(|change| change.before.as_deref() == Some("old")
                    && change.after.as_deref() == Some("new"))
        );
        let (_, final_build, _) = &outcome.builds[0];
        assert_eq!(final_build.classes, [0, 1]);
        assert_eq!(final_build.level, initial.level);
        assert_eq!(final_build.classes, initial.classes);
        assert_eq!(final_build.mastery, initial.mastery);
        assert_eq!(final_build.attributes, initial.attributes);
        assert_eq!(final_build.skills, initial.skills);
        assert_eq!(final_build.devotions, initial.devotions);
        assert_eq!(final_build.gear.items, initial.gear.items);
        assert_eq!(final_build.gear.prefix, initial.gear.prefix);
        assert_eq!(final_build.gear.suffix, initial.gear.suffix);
        assert_eq!(final_build.gear.augment, initial.gear.augment);
        assert_eq!(final_build.gear.relic_bonus, initial.gear.relic_bonus);
        assert_eq!(final_build.rolls, initial.rolls);
        assert_eq!(final_build.main_skill, initial.main_skill);
        assert_eq!(outcome.survival_scores.len(), 1);
        assert!(outcome.survival_scores[0].is_some());
        let (_, _, final_result) = &outcome.builds[0];
        let final_eval = EvalOutcome {
            status: EvaluationStatus::Valid,
            result: final_result.clone(),
            static_dps: None,
            ensemble: None,
            execution_aggregate: None,
            execution_floor_deficit: None,
            survival: outcome.survival_scores[0].clone(),
            farm: None,
            hash: None,
            lock_violations: Vec::new(),
        };
        assert_eq!(
            engine.constraint_report(&final_eval).survival_floor_deficit,
            0.0
        );
        let mut floor_eval = final_eval.clone();
        floor_eval.survival.as_mut().unwrap().floor_deficit = 1.0;
        assert!(!engine.constraint_report(&floor_eval).feasible);

        let fill_only = Build {
            level: 100,
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("main".to_string(), 1)]),
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Head, "head".to_string())]),
                ..Default::default()
            },
            ..Default::default()
        };
        engine.cfg.initial_build = Some(fill_only);
        let rejected = engine.run(&db);
        assert!(rejected.builds.is_empty());
        assert!(
            rejected
                .rejection
                .as_deref()
                .is_some_and(|reason| reason.contains("no replacement"))
        );
    }

    #[test]
    fn balanced_objective_trades_dps_for_tankiness() {
        let mut vocab = StatVocab::new();
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main_skill(&mut vocab)],
        };
        let trees = [tree];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        // Baseline: the user's Sorcerer (model values).
        let baseline = Baseline {
            dps: 100_000.0,
            life: 12_000.0,
            da: 2_400.0,
            armor: 1_700.0,
            absorption: 80.0,
        };
        // Squishy glass cannon: +30% DPS, -20% life, -10% DA, -15% armor.
        let glass = result_with_sheet(
            Sheet {
                life: 9_600.0,
                da: 2_160.0,
                armor: 1_445.0,
                absorption: 80.0,
                ..Sheet::default()
            },
            130_000.0,
        );
        // Tanky: -10% DPS, +40% life, +15% DA, +20% armor.
        let tank = result_with_sheet(
            Sheet {
                life: 16_800.0,
                da: 2_760.0,
                armor: 2_040.0,
                absorption: 80.0,
                ..Sheet::default()
            },
            90_000.0,
        );

        let mk = |objective| SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            objective,
            baseline,
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };

        // Pure DPS prefers the glass cannon.
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), mk(Objective::Dps));
        assert!(engine.objective(&bundle(glass.clone())) > engine.objective(&bundle(tank.clone())));

        // Balanced (1:1) prefers the tanky build.
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            mk(Objective::Balanced {
                dps_weight: 1.0,
                survival_weight: 1.0,
            }),
        );
        assert!(
            engine.objective(&bundle(tank.clone())) > engine.objective(&bundle(glass.clone())),
            "balanced must prefer the tankier build: tank {:.3} vs glass {:.3}",
            engine.objective(&bundle(tank.clone())),
            engine.objective(&bundle(glass.clone()))
        );

        // Heavy DPS weight (10:1) flips back to the glass cannon.
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            mk(Objective::Balanced {
                dps_weight: 10.0,
                survival_weight: 1.0,
            }),
        );
        assert!(engine.objective(&bundle(glass)) > engine.objective(&bundle(tank)));
    }

    #[test]
    fn spend_remaining_fills_every_pool() {
        let mut vocab = StatVocab::new();
        let main = main_skill(&mut vocab);
        let mut secondary = empty_skill();
        secondary.path = "secondary".to_string();
        secondary.max_level = 12;
        secondary.mastery_req = 1;
        let mut mastery = empty_skill();
        mastery.max_level = 50;
        // Enough learnable capacity to absorb a full 250-point budget.
        let mut fillers: Vec<Skill> = Vec::new();
        for i in 0..5 {
            let mut s = empty_skill();
            s.path = format!("filler{i}");
            s.max_level = 30;
            s.mastery_req = 1;
            fillers.push(s);
        }
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery,
            skills: std::iter::once(main)
                .chain(std::iter::once(secondary))
                .chain(fillers)
                .collect(),
        };
        let trees = [tree];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let cfg = SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);
        let mut build = Build {
            level: 100,
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        // No skills, mastery 10/10: everything spendable.
        build.mastery = [10, 10];
        engine.spend_remaining(&mut build);
        let total = charsheet::skill_points_total(100);
        let spent: u32 = u32::from(build.mastery[0])
            + u32::from(build.mastery[1])
            + build
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        assert_eq!(spent, total, "all skill points must be spent");
        assert_eq!(
            build.skills.points.get("main"),
            Some(&1),
            "the main skill is maxed before anything else"
        );
        // This synthetic db has no constellations, so devotions stay at 0;
        // with the real db the devotion layout comes from the add/remove
        // layout search (devotions_beam), which `spend_remaining` must not
        // overwrite. What must hold here is that the fill never fabricates
        // constellations.
        assert_eq!(build.devotions.points_spent, 0);
        assert!(build.devotions.constellations.is_empty());
    }

    #[test]
    fn slot_prefilter_keeps_strong_items_and_exempts() {
        let mut vocab = StatVocab::new();
        let flat = vocab.intern("offensiveLightningMin");
        let phys_pct = vocab.intern("offensivePhysicalModifier");
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main_skill(&mut vocab)],
        };
        let trees = [tree];
        let (_, mut sets, _) = deadline_fixture_setup();
        // Give the fixture set a real tier-2 bonus so its members count as
        // "interesting" (set completion can win) and are exempt.
        let life = vocab.intern("characterLife");
        sets.get_mut("set_a")
            .unwrap()
            .stats
            .get_mut(1)
            .unwrap()
            .push((life, 500.0));
        // "mem" joins the existing set so the set-member exemption applies.
        sets.get_mut("set_a")
            .unwrap()
            .members
            .push("mem".to_string());
        // Weak filler (junk stats), a strong lightning item, a set member,
        // a conversion item, and an 80-strong filler crowd that would push
        // everything out of the top-K by score alone.
        let mut items: Vec<Item> = Vec::new();
        let mut junk = gear_item("junk", Slot::Amulet, false);
        junk.stats = vec![(phys_pct, 1.0)];
        items.push(junk);
        let mut lightning = gear_item("lightning", Slot::Amulet, false);
        lightning.stats = vec![(flat, 500.0), (phys_pct, 60.0)];
        items.push(lightning);
        let mut converter = gear_item("converter", Slot::Amulet, false);
        converter.conversions = vec![(0, 2, 50.0)];
        items.push(converter);
        let mem = gear_item("mem", Slot::Amulet, false);
        items.push(mem);
        let mut skilled = gear_item("skilled", Slot::Amulet, false);
        skilled.skill_bonuses.push(("main".to_string(), 1));
        items.push(skilled);
        for i in 0..80 {
            let mut f = gear_item(&format!("filler{i}"), Slot::Amulet, false);
            f.stats = vec![(life, 100.0)];
            items.push(f);
        }
        let db = db_with(items, sets.clone());
        let ev = evaluator(&trees, &vocab, &sets, &db);
        let cfg = SearchConfig {
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            beam_width: 8,
            search_source: SearchSource::Hypothetical,
            ..SearchConfig::default()
        };
        let engine = SearchEngine::new(ev, cfg);
        let pool: Vec<u32> = (0..db.items.len() as u32).collect();
        let kept = slot_candidates(&engine, &db, &pool);
        let paths: Vec<&str> = kept
            .iter()
            .map(|&id| db.items[id as usize].path.as_str())
            .collect();
        assert!(paths.contains(&"lightning"), "strong item survives");
        assert!(paths.contains(&"converter"), "conversion item survives");
        assert!(paths.contains(&"mem"), "set member survives");
        assert!(paths.contains(&"skilled"), "+skill item survives");
        assert!(
            !paths.contains(&"junk"),
            "weak junk is cut by the top-K (scores below 80 fillers)"
        );
    }

    /// A db where affix reachability is fully table-driven: weapon tables feed
    /// the main hand only, armor tables protective slots, and accessory tables
    /// jewelry and Waist slots.
    fn affix_fixture_db(vocab: &mut StatVocab) -> ItemDb {
        let flat = vocab.intern("offensivePhysicalMin");
        let mk = |path: &str, dmg: f32| {
            let mut it = gear_item(path, Slot::Amulet, false);
            it.stats = vec![(flat, dmg)];
            it
        };
        let mut db = db_with(
            vec![
                gear_item("head", Slot::Head, false),
                gear_item("waist", Slot::Waist, false),
                gear_item("amulet", Slot::Amulet, false),
                gear_item("sword", Slot::MainHand, false),
            ],
            HashMap::new(),
        );
        db.prefixes = vec![
            mk("records/items/lootaffixes/prefix/wpn_pref.dbr", 1_000.0),
            mk("records/items/lootaffixes/prefix/arm_pref.dbr", 200.0),
            mk("records/items/lootaffixes/prefix/acc_pref.dbr", 300.0),
        ];
        db.suffixes = vec![
            mk("records/items/lootaffixes/suffix/wpn_suff.dbr", 1_000.0),
            mk("records/items/lootaffixes/suffix/arm_suff.dbr", 200.0),
            mk("records/items/lootaffixes/suffix/acc_suff.dbr", 300.0),
        ];
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_weapon_all1h.dbr".to_string(),
            vec!["records/items/lootaffixes/prefix/wpn_pref.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixa01_armor_all.dbr".to_string(),
            vec!["records/items/lootaffixes/prefix/arm_pref.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_accessory_all.dbr".to_string(),
            vec!["records/items/lootaffixes/prefix/acc_pref.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_weapon_all1h.dbr".to_string(),
            vec!["records/items/lootaffixes/suffix/wpn_suff.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_armor_all.dbr".to_string(),
            vec!["records/items/lootaffixes/suffix/arm_suff.dbr".to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_accessory_all.dbr".to_string(),
            vec!["records/items/lootaffixes/suffix/acc_suff.dbr".to_string()],
        );
        db
    }

    #[test]
    fn affix_scan_picks_only_reachable_affixes_and_never_invents_pairs() {
        let mut vocab = StatVocab::new();
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let db = affix_fixture_db(&mut vocab);
        let ev = evaluator(&trees, &vocab, &db.sets, &db);
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        let cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.items.insert(Slot::Waist, "waist".to_string());
        build.gear.items.insert(Slot::Amulet, "amulet".to_string());
        build.gear.items.insert(Slot::MainHand, "sword".to_string());
        let mut evals = 0u64;
        engine.pick_affixes(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );
        assert!(evals > 0);

        assert_eq!(
            build.gear.prefix.get(&Slot::Head).map(String::as_str),
            Some("records/items/lootaffixes/prefix/arm_pref.dbr"),
            "head rolls the armor prefix"
        );
        assert_eq!(
            build.gear.suffix.get(&Slot::Head).map(String::as_str),
            Some("records/items/lootaffixes/suffix/arm_suff.dbr"),
            "head rolls the armor suffix"
        );
        assert_eq!(
            build.gear.prefix.get(&Slot::Waist).map(String::as_str),
            Some("records/items/lootaffixes/prefix/acc_pref.dbr"),
            "waist includes the Jewelry prefix pool"
        );
        assert_eq!(
            build.gear.suffix.get(&Slot::Waist).map(String::as_str),
            Some("records/items/lootaffixes/suffix/acc_suff.dbr"),
            "waist includes the Jewelry suffix pool"
        );
        assert_eq!(
            build.gear.prefix.get(&Slot::Amulet).map(String::as_str),
            Some("records/items/lootaffixes/prefix/acc_pref.dbr"),
            "amulet rolls the accessory prefix"
        );
        assert_eq!(
            build.gear.prefix.get(&Slot::MainHand).map(String::as_str),
            Some("records/items/lootaffixes/prefix/wpn_pref.dbr"),
            "the main hand rolls the (stronger) weapon prefix"
        );
        assert_eq!(
            build.gear.suffix.get(&Slot::MainHand).map(String::as_str),
            Some("records/items/lootaffixes/suffix/wpn_suff.dbr")
        );
        assert!(
            !build
                .gear
                .prefix
                .get(&Slot::Head)
                .is_some_and(|p| p.contains("wpn_")),
            "a weapon-only prefix must never be invented on the head slot"
        );
        assert!(
            !build
                .gear
                .suffix
                .get(&Slot::Amulet)
                .is_some_and(|s| s.contains("wpn_")),
            "a weapon-only suffix must never be invented on jewelry"
        );
    }

    #[test]
    fn affix_phase_rolls_back_when_an_evaluator_grant_exceeds_the_button_budget() {
        let mut vocab = StatVocab::new();
        let mut trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let mut granted = main_skill(&mut vocab);
        granted.path = "grant".to_string();
        granted.type_name = "Skill_AttackProjectile".to_string();
        trees[0].skills.push(granted);
        let mut db = affix_fixture_db(&mut vocab);
        db.prefixes[1].stats = vec![(vocab.intern("offensivePhysicalMin"), 100_000.0)];
        db.prefixes[1]
            .stats
            .push((vocab.intern("offensivePhysicalMax"), 100_000.0));
        db.prefixes[1].granted_skills = vec![ItemGrant {
            skill: "grant".to_string(),
            level: GrantLevel::Fixed(1),
            auto_controller: None,
        }];
        db.suffixes[1].granted_skills = db.prefixes[1].granted_skills.clone();
        db.grants
            .skills
            .insert("grant".to_string(), trees[0].skills[1].clone());
        db.affix_by_path = db
            .prefixes
            .iter()
            .enumerate()
            .map(|(id, affix)| (affix.path.clone(), (0, id as u32)))
            .chain(
                db.suffixes
                    .iter()
                    .enumerate()
                    .map(|(id, affix)| (affix.path.clone(), (1, id as u32))),
            )
            .collect();
        let mut baseline = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        baseline.gear.items.insert(Slot::Head, "head".to_string());
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_added_buttons: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        let ev = evaluator(&trees, &vocab, &db.sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                policy: Some(policy.clone()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut candidate = baseline.clone();
        candidate.gear.prefix.insert(
            Slot::Head,
            "records/items/lootaffixes/prefix/arm_pref.dbr".into(),
        );
        let (baseline_buttons, candidate_buttons) = engine
            .policy_button_counts(&candidate)
            .expect("evaluator button counts");
        assert!(candidate_buttons > baseline_buttons);
        assert!(!engine.policy_is_valid(&candidate));
        let mut evals = 0;
        engine.pick_affixes(
            &mut baseline,
            &mut evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert!(
            baseline.gear.prefix.is_empty() && baseline.gear.suffix.is_empty(),
            "affix phase must roll back the aggregate result: {:?}",
            baseline.gear
        );
        assert!(policy.is_valid_with_button_counts(
            &baseline,
            &db,
            &trees,
            &HashMap::new(),
            baseline_buttons,
            baseline_buttons
        ));

        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 1.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        engine.cfg.frontier_schema = Some(schema);
        engine.cfg.frontier_baseline = Some(baseline.clone());
        engine.cfg.frontier_cost_weights =
            Some(gd_model::build_policy::ChangeCostWeights::default());
        let candidate_outcome = engine.evaluate_once(&candidate);
        let projected = engine
            .archive_point_for_build(&candidate, &candidate_outcome)
            .unwrap()
            .frontier
            .expect("selected cost projection");
        assert_eq!(
            engine.resolved_button_count(&candidate),
            baseline_buttons + 1
        );
        assert_eq!(projected.values[1], 15.0);
    }

    #[test]
    fn affix_scan_excludes_ascended_affixes() {
        let mut vocab = StatVocab::new();
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let flat = vocab.intern("offensivePhysicalMin");
        let mk = |path: &str, dmg: f32| {
            let mut it = gear_item(path, Slot::Amulet, false);
            it.stats = vec![(flat, dmg)];
            it
        };
        // A Magical head and a Rare (monster infrequent) head; the ascended
        // armor tables feed both tiers plus a regular offense table. The
        // search must leave both Ascended leaves out because ordinary search
        // does not invent the save's separate Ascended bonus field.
        let mut magical_head = gear_item("magic-head", Slot::Head, false);
        magical_head.classification = Classification::Magical;
        let mut rare_head = gear_item("mi-head", Slot::Head, false);
        rare_head.classification = Classification::Rare;
        let mut db = db_with(vec![magical_head, rare_head], HashMap::new());
        let tier1 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05a.dbr";
        let tier2 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05b.dbr";
        let asc_t1 = "records/items/lootaffixes/ascended/mastery/playerclass05/a301a.dbr";
        let asc_t2 = "records/items/lootaffixes/ascended/mastery/playerclass05/b301a.dbr";
        db.prefixes = vec![
            mk("records/items/lootaffixes/prefix/arm_pref.dbr", 200.0),
            mk(asc_t1, 10_000.0),
            mk(asc_t2, 20_000.0),
        ];
        db.suffixes = vec![mk("records/items/lootaffixes/suffix/arm_suff.dbr", 200.0)];
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixa01_armor_all.dbr".to_string(),
            vec!["records/items/lootaffixes/prefix/arm_pref.dbr".to_string()],
        );
        db.relic_bonus_tables
            .insert(tier1.to_string(), vec![asc_t1.to_string()]);
        db.relic_bonus_tables
            .insert(tier2.to_string(), vec![asc_t2.to_string()]);
        db.ascended_tables.insert(
            tier1.to_string(),
            items::AscendedTableRule {
                tier: items::AscendedTier::RareEpicLegendary,
                families: vec![items::AscendedFamily::Armor],
            },
        );
        db.ascended_tables.insert(
            tier2.to_string(),
            items::AscendedTableRule {
                tier: items::AscendedTier::Common,
                families: vec![items::AscendedFamily::Armor],
            },
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_armor_all.dbr".to_string(),
            vec!["records/items/lootaffixes/suffix/arm_suff.dbr".to_string()],
        );

        let ev = evaluator(&trees, &vocab, &db.sets, &db);
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        let cfg = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);

        // The Magical item must use the ordinary prefix even though the
        // tier-2 Ascended prefix is otherwise eligible for this base item.
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build
            .gear
            .items
            .insert(Slot::Head, "magic-head".to_string());
        let mut evals = 0u64;
        engine.pick_affixes(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );
        assert_eq!(
            build.gear.prefix.get(&Slot::Head).map(String::as_str),
            Some("records/items/lootaffixes/prefix/arm_pref.dbr"),
            "ordinary search must not invent a separate ascended bonus"
        );

        // The Rare item must also use the ordinary prefix, despite the
        // tier-1 Ascended prefix being eligible for this base item.
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.gear.items.insert(Slot::Head, "mi-head".to_string());
        let mut evals = 0u64;
        engine.pick_affixes(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );
        assert_eq!(
            build.gear.prefix.get(&Slot::Head).map(String::as_str),
            Some("records/items/lootaffixes/prefix/arm_pref.dbr"),
            "ordinary search must not invent a separate ascended bonus"
        );
    }

    #[test]
    fn affix_scan_leaves_slot_empty_when_no_affix_is_reachable() {
        let mut vocab = StatVocab::new();
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        // Only a focus-family table exists; a shield has no reachable affixes.
        let mut board = gear_item("board", Slot::OffHand, false);
        board.type_name = "WeaponArmor_Shield".to_string();
        let mut db = db_with(vec![board], HashMap::new());
        let mut shield_suffix = gear_item(
            "records/items/lootaffixes/suffix/fo_suff.dbr",
            Slot::Amulet,
            false,
        );
        shield_suffix.stats = vec![(vocab.intern("offensivePhysicalMin"), 100.0)];
        db.suffixes = vec![shield_suffix];
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_weapon_focus.dbr".to_string(),
            vec!["records/items/lootaffixes/suffix/fo_suff.dbr".to_string()],
        );
        let ev = evaluator(&trees, &vocab, &db.sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.gear.items.insert(Slot::OffHand, "board".to_string());
        let mut evals = 0u64;
        engine.pick_affixes(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );
        assert!(
            !build.gear.prefix.contains_key(&Slot::OffHand),
            "no reachable prefix, the slot stays empty"
        );
        assert!(
            !build.gear.suffix.contains_key(&Slot::OffHand),
            "no reachable suffix, the slot stays empty"
        );
    }

    #[test]
    fn relic_completion_bonus_leaf_is_chosen_during_search() {
        let mut vocab = StatVocab::new();
        let flat = vocab.intern("offensivePhysicalMin");
        let trees = [
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let table = "records/items/lootaffixes/completionrelics/completionbonus_a010_tier3demo.dbr";
        let mut relic = gear_item("relic", Slot::Relic, false);
        relic
            .links
            .push(("bonusTableName".to_string(), table.to_string()));
        let good = "records/items/lootaffixes/completionrelics/ademo_18a.dbr";
        let bad = "records/items/lootaffixes/completionrelics/ademo_17a.dbr";
        let mk_bonus = |path: &str, dmg: f32| {
            let mut it = gear_item(path, Slot::Relic, false);
            it.stats = vec![(flat, dmg)];
            it
        };
        let mut db = db_with(vec![relic], HashMap::new());
        db.relic_bonuses = vec![mk_bonus(bad, 10.0), mk_bonus(good, 1_000.0)];
        db.relic_bonus_tables
            .insert(table.to_string(), vec![bad.to_string(), good.to_string()]);
        let ev = evaluator(&trees, &vocab, &db.sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build.gear.items.insert(Slot::Relic, "relic".to_string());
        let mut evals = 0u64;
        engine.pick_affixes(
            &mut build,
            &mut evals,
            Instant::now() + Duration::from_secs(3600),
        );

        assert_eq!(
            build.gear.relic_bonus.as_deref(),
            Some(good),
            "the stronger reachable completion-bonus leaf wins"
        );
        let relic_item = &engine.ev.items.items[engine.ev.items.by_path["relic"] as usize];
        assert!(
            items::relic_bonus_matches_item(engine.ev.items, good, relic_item),
            "the chosen leaf must be reachable from the equipped relic"
        );
        assert!(
            !items::relic_bonus_matches_item(engine.ev.items, bad, relic_item)
                || build.gear.relic_bonus.as_deref() == Some(good),
            "the search never picks an unreachable leaf over a reachable one"
        );
    }

    /// Live-data smoke test: run the devotion layout search on the installed
    /// game data (skipped unless GDMM_REAL_TEST=1 and the game is present).
    /// Verifies the add/remove/swap pass runs on real data, improves on the
    /// growing beam, and that its output passes the shared legality rules.
    #[test]
    fn real_data_layout_search_smoke_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).unwrap();
        let mut vocab = StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let cfg = SearchConfig {
            classes: [2, 5],
            main_skill: Some("records/skills/playerclass02/grenado1.dbr".to_string()),
            beam_width: 64,
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);
        let mut build = Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("records/skills/playerclass02/grenado1.dbr".to_string()),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut evals = 0u64;
        let t = std::time::Instant::now();
        let mut growing = build.clone();
        engine.growing_devotion_beam(&mut growing, &mut evals, deadline);
        let growing_dps = engine.eval(&growing).result.dps;
        eprintln!(
            "real-data growing beam: {} evals in {:.1}s, {} constellations, {} pts, dps {}",
            evals,
            t.elapsed().as_secs_f64(),
            growing.devotions.constellations.len(),
            growing.devotions.points_spent,
            growing_dps
        );
        let t = std::time::Instant::now();
        engine.devotions_beam(&mut build, &mut evals, deadline);
        eprintln!(
            "real-data devotions_beam: {} evals in {:.1}s, {} constellations, {} pts",
            evals,
            t.elapsed().as_secs_f64(),
            build.devotions.constellations.len(),
            build.devotions.points_spent
        );
        let validator = BuildValidator::new(&trees, &items, engine.devotion_rules);
        assert!(
            validator.is_valid(&build),
            "{:?}",
            validator.validate(&build)
        );
        let result = engine.eval(&build).result;
        assert!(result.dps > 0.0);
        eprintln!("real-data layout DPS {}", result.dps);
    }

    /// Real-data check: NPC-only records are absent from the search slot
    /// pools, while loot-referenced enemy drops and the whole player item
    /// namespace stay. Skipped unless GDMM_REAL_TEST=1 and the game is
    /// present. The counts verify the installed-data classification.
    #[test]
    fn player_eligibility_pools_exclude_npc_only_records_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).unwrap();
        let mut vocab = StatVocab::new();
        let items = gd_model::items::build_item_db(&store, &mut vocab);

        // The exemplar npcgear piece resolves (imports diagnose) but never
        // enters a slot pool.
        assert!(
            items
                .by_path
                .contains_key("records/creatures/npcs/npcgear/npc_f203b_head.dbr")
        );
        assert!(!items.is_player_usable("records/creatures/npcs/npcgear/npc_f203b_head.dbr"));
        let in_pool = items.by_slot.iter().any(|pool| {
            pool.iter().any(|&id| {
                items.items[id as usize].path == "records/creatures/npcs/npcgear/npc_f203b_head.dbr"
            })
        });
        assert!(
            !in_pool,
            "Bysmiel Stormshroud Headguard must not be in any slot pool"
        );

        // Every excluded record is actor equipment; every loot-referenced
        // npcgear drop stays eligible and pooled.
        let excluded: Vec<&str> = items
            .items
            .iter()
            .filter(|it| !items.is_player_usable(&it.path))
            .map(|it| it.path.as_str())
            .collect();
        assert!(
            excluded.iter().all(|p| p.starts_with("records/creatures/")),
            "only actor-equipment records may be excluded, e.g. {excluded:?}"
        );
        assert_eq!(excluded.len(), 199, "187 npcgear + 12 pc default gear");
        for kept in [
            "records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr",
            "records/creatures/npcs/npcgear/npc_shoulder_zealot02.dbr",
            "records/creatures/npcs/npcgear/npc_shoulder_necromancer03.dbr",
            "records/creatures/npcs/npcgear/npc_shield_kymon.dbr",
            "records/creatures/npcs/npcgear/npc_focus_blacklegion01.dbr",
            "records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr",
        ] {
            assert!(
                items.is_player_usable(kept),
                "loot-referenced drop {kept} must stay player-usable"
            );
            let pooled = items
                .by_slot
                .iter()
                .any(|pool| pool.iter().any(|&id| items.items[id as usize].path == kept));
            assert!(
                pooled,
                "loot-referenced drop {kept} must stay in the slot pools"
            );
        }

        // Representative legitimate player families still fill the pools.
        for (slot, sample) in [
            (Slot::Head, "records/items/gearhead/"),
            (Slot::Chest, "records/items/geartorso/"),
            (Slot::MainHand, "records/items/gearweapons/"),
            (Slot::Amulet, "records/items/gearaccessories/"),
            (Slot::Relic, "records/items/gearrelic/"),
            (Slot::Shoulders, "records/items/enemygear/"),
        ] {
            let hits = items.by_slot[slot_index(slot)]
                .iter()
                .filter(|&&id| items.items[id as usize].path.starts_with(sample))
                .count();
            assert!(
                hits > 0,
                "player family {sample} must stay in the {slot:?} pool"
            );
        }
        // Components and augments are craftable and unaffected.
        assert!(!items.components.is_empty() && !items.augments.is_empty());
    }

    /// Live-data integration test: run a short loot-pool-restricted search
    /// and verify the best build's gear uses only owned base records.
    /// Skipped unless GDMM_REAL_TEST=1 and the game is present. The pool is
    /// a deterministic ~1/7 sample of the installed item database (a strict
    /// subset, so the restriction has room to bite); the builds `run`
    /// returns are exactly what `search --save` serializes, so the gear
    /// assertion covers the saved-spec gear.
    #[test]
    fn item_pool_search_keeps_saved_gear_owned_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).unwrap();
        let mut vocab = StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let pool: std::collections::HashSet<String> = items
            .items
            .iter()
            .filter(|it| {
                it.path
                    .bytes()
                    .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32))
                    % 7
                    == 0
            })
            .map(|it| it.path.clone())
            .collect();
        assert!(pool.len() > 50, "the sampled pool must not be degenerate");
        assert!(
            pool.len() < items.items.len() / 2,
            "the pool must be a strict subset of the item database"
        );
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let cfg = SearchConfig {
            classes: [2, 5],
            main_skill: Some("records/skills/playerclass02/grenado1.dbr".to_string()),
            beam_width: 32,
            timeout: std::time::Duration::from_secs(45),
            search_mode: SearchMode::Coordinate,
            item_pool: Some(pool.clone()),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut engine = SearchEngine::new(ev, cfg);
        let t = std::time::Instant::now();
        let outcome = engine.run(&items);
        eprintln!(
            "real-data pooled search: {} evals in {:.1}s, first feasible {:?}, pool {} of {} bases",
            outcome.evals,
            t.elapsed().as_secs_f64(),
            outcome.first_feasible,
            pool.len(),
            items.items.len()
        );
        assert!(
            outcome.first_feasible.is_some(),
            "the pooled search must find a feasible build"
        );
        let best = &outcome.builds[0].1;
        let equipped: Vec<&String> = best.gear.items.values().collect();
        assert!(!equipped.is_empty(), "the pooled search must equip gear");
        for path in &equipped {
            assert!(
                pool.contains(*path),
                "saved gear {path} is outside the owned item pool"
            );
        }
    }

    /// A synthetic one-level skill dealing flat per-type damage.
    fn flat_skill(vocab: &mut StatVocab, path: &str, name: &str, flat: &[(u8, f32)]) -> Skill {
        let vocab_flat: Vec<(String, f32)> = flat
            .iter()
            .map(|&(t, v)| {
                let base = gd_model::damage::flat_field(t);
                (format!("{base}Min"), v)
            })
            .collect();
        Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: name.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![
                vocab_flat
                    .into_iter()
                    .map(|(n, v)| (vocab.intern(&n), v))
                    .collect(),
            ],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    /// A two-profile ensemble over custom targets named like the default
    /// (the names are what the primary/floor lookup uses). Zero DA so the
    /// naked fixture builds get the same crit multiplier on both profiles
    /// (only the resists differ).
    fn demo_ensemble(floor: Option<f32>) -> gd_evaluator::ensemble::EnsembleConfig {
        let t = |resists: [f32; N_TYPES]| TargetProfile {
            resists,
            da: 0.0,
            armor: 0.0,
            absorption: 0.0,
            freeze_eligible: false,
            pack_size: 1.0,
            pack_radius: 6.0,
        };
        // Fire-skewed profiles: "celestial" (moderate fire resist),
        // "high-resist" (extreme fire resist). A fire-only build excels on
        // the former and collapses on the latter; a balanced build holds up.
        gd_evaluator::ensemble::EnsembleConfig {
            profiles: vec![
                gd_evaluator::ensemble::ProfileSpec {
                    name: "celestial",
                    target: t([0.0, 0.0, 50.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                    weight: 1.0,
                },
                gd_evaluator::ensemble::ProfileSpec {
                    name: "high-resist",
                    target: t([0.0, 0.0, 80.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                    weight: 1.0,
                },
            ],
            aggregation: gd_evaluator::ensemble::Aggregation::PrimaryWithFloor,
            primary: Some("celestial".to_string()),
            floor,
            min_profile_dps: Vec::new(),
            min_clear: None,
        }
    }

    /// Constraints that demand nothing: the naked fixture builds have zero
    /// resists, so the default 80-resist envelope would make every assertion
    /// about feasibility meaningless.
    fn noop_constraints() -> BuildConstraints {
        let mut c = BuildConstraints::ultimate();
        c.min_resists = [0.0; N_TYPES];
        c.min_overcap = [0.0; N_TYPES];
        c.max_overcap = [0.0; N_TYPES];
        c
    }

    #[test]
    fn product_confidence_gate_rejects_before_shared_dominance() {
        let inst = crate::bench::archive_front_instance();
        let shared = std::sync::Arc::new(std::sync::Mutex::new(
            crate::diverse::SharedArchive::new_with_schema(
                crate::archive::ArchiveConfig::default(),
                None,
                64,
                0,
                32,
                None,
                1,
                None,
            ),
        ));
        let engine = SearchEngine::try_new(
            inst.evaluator(),
            SearchConfig {
                classes: inst.classes,
                main_skill: Some(inst.main_skill.clone()),
                constraints: noop_constraints(),
                diverse: Some(DiverseSink {
                    chain: 0,
                    shared: shared.clone(),
                    stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    repair_interval: 0,
                    recent_window: 32,
                    bias_strength: 0.0,
                    bias_dims: None,
                    confidence_gate: true,
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
        .expect("product search engine");
        let build = Build {
            classes: inst.classes,
            main_skill: Some(inst.main_skill.clone()),
            ..Default::default()
        };
        let result = engine.submit_shared_candidate(
            &shared,
            0,
            7,
            build,
            crate::archive::ArchivePoint::new([100.0; 8]),
            false,
        );
        assert_eq!(result.unwrap(), crate::diverse::InsertResult::Rejected);
        assert_eq!(shared.lock().unwrap().attempts, 0);
    }

    #[test]
    fn ensemble_eval_scores_every_profile_and_aggregates() {
        let mut vocab = StatVocab::new();
        let fire = flat_skill(&mut vocab, "fire", "Fire", &[(damage::FIRE, 1_000.0)]);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![fire],
        };
        let trees = [tree];
        let sets = HashMap::new();
        let db = empty_db();
        let mut cfg = demo_ensemble(None);
        cfg.aggregation = gd_evaluator::ensemble::Aggregation::WeightedAverage;
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 0],
                main_skill: Some("fire".to_string()),
                objective: Objective::Ensemble(cfg),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let build = Build {
            classes: [0, 0],
            main_skill: Some("fire".to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("fire".to_string(), 1)]),
            },
            ..Default::default()
        };
        let out = engine.eval(&build);
        let es = out
            .ensemble
            .as_ref()
            .expect("ensemble objective evaluates the ensemble");
        // 1000 fire flat: 50% resist vs 80% resist — the profile-DPS ratio is
        // exactly 2.5 whatever the common crit multiplier is.
        assert!((es.profile_dps[0] / es.profile_dps[1] - 2.5).abs() < 1e-3);
        assert!((es.aggregate - (es.profile_dps[0] + es.profile_dps[1]) / 2.0).abs() < 1.0);
        assert!((es.primary_dps - es.profile_dps[0]).abs() < 1.0);
        // Primary result backs the constraint report (target-independent
        // sheet): the constraint report runs without ensemble deficits.
        let report = engine.constraint_report(&out);
        assert_eq!(report.ensemble_floor_deficit, 0.0);
    }

    #[test]
    fn robustness_floor_is_a_constraint_not_a_ranking_term() {
        let mut vocab = StatVocab::new();
        let fire = flat_skill(&mut vocab, "fire", "Fire", &[(damage::FIRE, 1_000.0)]);
        let balanced = flat_skill(
            &mut vocab,
            "balanced",
            "Balanced",
            &[(damage::FIRE, 300.0), (damage::COLD, 300.0)],
        );
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![fire, balanced],
        };
        let trees = [tree];
        let sets = HashMap::new();
        let db = empty_db();
        let mk = |floor: Option<f32>, main_skill: &str| SearchConfig {
            classes: [0, 0],
            main_skill: Some(main_skill.to_string()),
            objective: Objective::Ensemble(demo_ensemble(floor)),
            constraints: noop_constraints(),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let engine = SearchEngine::new(evaluator(&trees, &vocab, &sets, &db), mk(None, "fire"));
        let build = Build {
            classes: [0, 0],
            main_skill: Some("fire".to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("fire".to_string(), 1)]),
            },
            ..Default::default()
        };
        // The celestial-only optimum (no floor): fire dominates on celestial
        // (500 vs the balanced build's 450, same crit multiplier) but
        // collapses on high-resist (200 vs 360).
        let fire_out = engine.eval(&build);
        let fire_cel = fire_out.ensemble.as_ref().unwrap().profile_dps[0];
        let fire_hr = fire_out.ensemble.as_ref().unwrap().profile_dps[1];
        let fire_agg = fire_out.ensemble.as_ref().unwrap().aggregate;
        assert!((fire_agg - fire_cel).abs() < 1.0);
        assert!((fire_hr / fire_cel - 0.4).abs() < 1e-3);
        assert!(engine.constraint_report(&fire_out).feasible);
        let balanced_build = Build {
            classes: [0, 0],
            main_skill: Some("balanced".to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("balanced".to_string(), 1)]),
            },
            ..Default::default()
        };
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            mk(Some(0.5), "balanced"),
        );
        let fire_out = engine.eval(&build);
        let balanced_out = engine.eval(&balanced_build);
        // Floor 0.5 x celestial: high-resist must reach half the celestial
        // score. The fire build's ratio is 0.4 (infeasible); the balanced
        // build's ratio is 0.8 (feasible).
        let fire_report = engine.constraint_report(&fire_out);
        assert!(
            !fire_report.feasible,
            "floor violation must be a hard constraint"
        );
        assert!(fire_report.ensemble_floor_deficit > 0.0);
        assert_eq!(fire_report.violation_count, 1);
        let balanced_report = engine.constraint_report(&balanced_out);
        assert!(balanced_report.feasible);
        assert_eq!(balanced_report.ensemble_floor_deficit, 0.0);
        // The floor-constrained optimum is measurably better on the
        // high-resist profile than the celestial-only build.
        let floor_high_resist = balanced_out.ensemble.as_ref().unwrap().profile_dps[1];
        let exploit_high_resist = fire_hr;
        assert!(
            floor_high_resist > exploit_high_resist * 1.5,
            "floor build {floor_high_resist} must beat the exploiter {exploit_high_resist} on high-resist"
        );
        // The objective of the floor-constrained build is the primary score.
        let balanced_agg = balanced_out.ensemble.as_ref().unwrap().aggregate;
        assert!((engine.objective(&balanced_out) - balanced_agg).abs() < 1.0);
    }

    #[test]
    fn min_clear_constraint_rejects_low_clear_builds() {
        let mut vocab = StatVocab::new();
        let mut aoe = flat_skill(&mut vocab, "aoe", "AoE", &[(damage::FIRE, 100.0)]);
        aoe.clear_meta.radius = 4.5;
        let st = flat_skill(&mut vocab, "st", "ST", &[(damage::FIRE, 100.0)]);
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![aoe, st],
        };
        let trees = [tree];
        let sets = HashMap::new();
        let db = empty_db();
        let mut cfg = demo_ensemble(None);
        cfg.profiles = vec![gd_evaluator::ensemble::ProfileSpec {
            name: "trash-pack",
            target: TargetProfile {
                resists: [0.0; N_TYPES],
                da: 0.0,
                armor: 0.0,
                absorption: 0.0,
                freeze_eligible: true,
                pack_size: 8.0,
                pack_radius: 6.0,
            },
            weight: 1.0,
        }];
        cfg.aggregation = gd_evaluator::ensemble::Aggregation::WeightedAverage;
        cfg.min_clear = Some(0.3);
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 0],
                main_skill: Some("aoe".to_string()),
                objective: Objective::Clear(cfg),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mk_build = |main: &str| Build {
            classes: [0, 0],
            main_skill: Some(main.to_string()),
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(main.to_string(), 1)]),
            },
            ..Default::default()
        };
        let aoe_out = engine.eval(&mk_build("aoe"));
        let st_out = engine.eval(&mk_build("st"));
        // AoE build: radius 4.5 over an 8-pack in 6 m -> 4.5 targets,
        // free placement (no ground-targeted flag on the fixture) ->
        // score 1.0 * 3.5/7 = 0.5 >= 0.3: feasible.
        let aoe_clear = aoe_out.ensemble.as_ref().unwrap().clear_aggregate;
        assert!((aoe_clear - 0.5).abs() < 1e-3);
        assert!(engine.constraint_report(&aoe_out).feasible);
        // Single-target build: clear 0 < 0.3: infeasible.
        let st_clear = st_out.ensemble.as_ref().unwrap().clear_aggregate;
        assert_eq!(st_clear, 0.0);
        let st_report = engine.constraint_report(&st_out);
        assert!(!st_report.feasible, "clear floor must be a hard constraint");
        assert!((st_report.clear_deficit - 0.3).abs() < 1e-6);
        // The clear objective ranks the AoE build above the single-target one.
        assert!(engine.objective(&aoe_out) > engine.objective(&st_out));
    }

    #[test]
    fn search_outcome_carries_aligned_ensemble_scores() {
        let mut vocab = StatVocab::new();
        let fire = flat_skill(&mut vocab, "fire", "Fire", &[(damage::FIRE, 1_000.0)]);
        // Two distinct class trees so the build validator accepts [0, 1].
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![fire.clone()],
            },
            ClassTree {
                id: 1,
                name: "Test2".to_string(),
                mastery: empty_skill(),
                skills: vec![fire],
            },
        ];
        let sets = HashMap::new();
        let db = empty_db();
        let mut cfg = demo_ensemble(None);
        cfg.aggregation = gd_evaluator::ensemble::Aggregation::WorstProfile;
        let mut engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("fire".to_string()),
                objective: Objective::Ensemble(cfg),
                constraints: noop_constraints(),
                timeout: Duration::from_secs(2),
                top_n: 1,
                beam_width: 2,
                seed: 7,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        assert!(!outcome.builds.is_empty());
        assert_eq!(outcome.builds.len(), outcome.ensemble_scores.len());
        let es = outcome.ensemble_scores[0]
            .as_ref()
            .expect("ensemble mode reports scores");
        assert_eq!(es.profile_dps.len(), 2);
        assert!((es.aggregate - es.profile_dps[0].min(es.profile_dps[1])).abs() < 1.0);
    }

    #[test]
    fn ordinary_search_creates_no_reports_and_retained_delta_counts_one() {
        let before = crate::delta::test_report_count();
        let mut vocab = StatVocab::new();
        let fire = flat_skill(&mut vocab, "fire", "Fire", &[(damage::FIRE, 1_000.0)]);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![fire.clone()],
            },
            ClassTree {
                id: 1,
                name: "Test2".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let sets = HashMap::new();
        let db = empty_db();
        let mut engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("fire".to_string()),
                constraints: noop_constraints(),
                // Keep this report-accounting test independent of machine
                // startup jitter. Its assertion is about the one explicit
                // report, not a 100 ms search deadline.
                timeout: Duration::from_secs(1),
                top_n: 1,
                beam_width: 2,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        assert_eq!(crate::delta::test_report_count(), before);
        let build = outcome
            .builds
            .first()
            .map(|(_, build, _)| build.clone())
            .expect("ordinary search fixture returns a build");
        let scored = engine.evaluate_once(&build);
        let point = engine.archive_point_for_build(&build, &scored).unwrap();
        let _ = engine.actionable_delta(&build, &scored, point, &build, &scored, point, None, None);
        assert_eq!(crate::delta::test_report_count(), before + 1);
    }

    /// The soft APM term: with --max-apm unset, two equally-damaging
    /// builds rank differently by their estimated presses per minute, and
    /// both stay feasible; with the constraint set, the high-APM build
    /// becomes infeasible.
    /// Per-slot runner-up retention is aligned with each
    /// reported build (the retained chosen item is the build's actual item)
    /// and deterministic across identical runs. Retention is additive
    /// bookkeeping over the scan's own scores; repeated runs verify that
    /// the search results themselves are unchanged.
    #[test]
    fn runner_up_retention_aligns_with_the_reported_builds() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let fire = vocab.intern("offensiveFireModifier");
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main_skill(&mut vocab)],
        };
        let trees = [tree];
        // Two slots x four candidates each: head items with % fire damage,
        // feet items with flat damage. All feasible under noop constraints.
        let mut items: Vec<Item> = Vec::new();
        for i in 0..4 {
            let mut it = gear_item(&format!("head-{i}"), Slot::Head, false);
            it.stats = vec![(fire, 10.0 + i as f32 * 5.0)];
            items.push(it);
            let mut ft = gear_item(&format!("feet-{i}"), Slot::Feet, false);
            ft.stats = vec![
                (flat_min, 100.0 + i as f32 * 25.0),
                (flat_max, 100.0 + i as f32 * 25.0),
            ];
            items.push(ft);
        }
        let db = db_with(items, HashMap::new());
        let run = |seed: u64| {
            let sets: HashMap<String, SetRecord> = HashMap::new();
            let mut engine = SearchEngine::new(
                evaluator(&trees, &vocab, &sets, &db),
                SearchConfig {
                    classes: [0, 0],
                    main_skill: Some("main".to_string()),
                    constraints: noop_constraints(),
                    timeout: std::time::Duration::from_millis(1500),
                    top_n: 1,
                    seed,
                    search_source: SearchSource::Hypothetical,
                    ..Default::default()
                },
            );
            engine.run(&db)
        };
        let a = run(7);
        let b = run(7);
        assert_eq!(a.builds.len(), b.builds.len());
        assert_eq!(
            a.slot_runner_ups.len(),
            a.builds.len(),
            "aligned with builds"
        );
        assert_eq!(
            a.slot_runner_ups, b.slot_runner_ups,
            "retention is deterministic across identical runs"
        );
        for (build, ups) in a.builds.iter().zip(a.slot_runner_ups.iter()) {
            for table in ups {
                // Every non-empty scan's chosen item is the build's item.
                if let Some(chosen) = &table.chosen {
                    let item = &db.items[chosen.item_id as usize];
                    assert_eq!(
                        build.1.gear.items.get(&table.slot),
                        Some(&item.path),
                        "slot {} chosen item is the build's item",
                        table.slot.name()
                    );
                }
                // Sorted best-first, no duplicates, within the cap.
                for w in table.runner_ups.windows(2) {
                    assert!(w[0].rank.0 >= w[1].rank.0);
                }
                let ids: Vec<u32> = table.runner_ups.iter().map(|r| r.item_id).collect();
                let mut uniq = ids.clone();
                uniq.dedup();
                assert_eq!(ids.len(), uniq.len(), "no duplicate runner-ups");
                assert!(table.runner_ups.len() <= RUNNER_UP_CAP);
            }
        }
    }

    #[test]
    fn soft_apm_term_moves_rankings_without_changing_feasibility() {
        let mut vocab = StatVocab::new();
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main_skill(&mut vocab)],
        };
        let trees = [tree];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let low = result_with_sheet(Sheet::default(), 100_000.0);
        let mut high = result_with_sheet(Sheet::default(), 100_000.0);
        let mut low = low;
        let mut low_m = low.metrics.clone();
        low_m.rotation_buttons = 3;
        low_m.estimated_apm = 60.0;
        let mut high_m = high.metrics.clone();
        high_m.rotation_buttons = 5;
        high_m.estimated_apm = 150.0;
        low.metrics = low_m;
        high.metrics = high_m;

        // Unconstrained: both feasible, the soft term discounts the heavy
        // rotation so the light build ranks first.
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 0],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let low_out = bundle(low.clone());
        let high_out = bundle(high.clone());
        assert!(engine.constraint_report(&low_out).feasible);
        assert!(engine.constraint_report(&high_out).feasible);
        let low_rank = engine.rank(&low_out);
        let high_rank = engine.rank(&high_out);
        assert_eq!(low_rank.0, 1);
        assert_eq!(high_rank.0, 1, "soft term never changes feasibility");
        assert!(
            low_rank.1 > high_rank.1,
            "soft APM term must rank the lighter rotation first: {low_rank:?} vs {high_rank:?}"
        );

        // Constrained: the same high-APM build now violates --max-apm.
        let mut constraints = noop_constraints();
        constraints.max_apm = Some(90.0);
        let engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 0],
                main_skill: Some("main".to_string()),
                constraints,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let low_rank = engine.rank(&bundle(low));
        let high_rank = engine.rank(&bundle(high));
        assert_eq!(low_rank.0, 1);
        assert_eq!(high_rank.0, 0, "APM ceiling is a hard constraint when set");
    }

    /// The rotation-button ceiling holds through a real search run: with
    /// --max-rotation-buttons 2, no reported build allocates more than two
    /// rotation-class buttons (the search never fills beyond the ceiling).
    #[test]
    fn search_respects_the_rotation_button_ceiling() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let mut main = empty_skill();
        main.path = "main".to_string();
        main.type_name = "Skill_Targeted".to_string();
        main.max_level = 1;
        main.ultimate = 1;
        main.level_stats = vec![vec![(flat_min, 100.0), (flat_max, 100.0)]];
        let mut extras: Vec<Skill> = Vec::new();
        for i in 0..6 {
            let mut s = empty_skill();
            s.path = format!("extra{i}");
            s.type_name = "Skill_AttackProjectile".to_string();
            s.max_level = 4;
            s.ultimate = 4;
            s.mastery_req = 1;
            s.level_stats = vec![vec![(flat_min, 30.0), (flat_max, 30.0)]; 4];
            extras.push(s);
        }
        let tree = ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: std::iter::once(main).chain(extras).collect(),
        };
        let trees = [
            tree,
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let (items, sets, _) = deadline_fixture_setup();
        let db = db_with(items, sets.clone());
        let mut constraints = noop_constraints();
        constraints.max_rotation_buttons = Some(2);
        let mut engine = SearchEngine::new(
            evaluator(&trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints,
                timeout: Duration::from_secs(10),
                top_n: 1,
                beam_width: 2,
                seed: 7,
                skill_budget: Some(12),
                attribute_budget: Some(0),
                devotion_budget: Some(0),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        assert!(!outcome.builds.is_empty());
        let (_, build, result) = &outcome.builds[0];
        assert!(
            result.metrics.rotation_buttons <= 2,
            "reported build has {} rotation buttons, ceiling is 2: skills {:?}",
            result.metrics.rotation_buttons,
            build.skills.points
        );
        assert!(engine.constraint_report(&bundle(result.clone())).feasible);
    }

    /// The movement-skill requirement is satisfiable only by builds that
    /// allocate a movement-classed skill: with a leap in the tree the search
    /// reports a movement skill and a feasible build; the fixture without
    /// one is infeasible under the same constraint.
    #[test]
    fn movement_skill_requirement_holds_through_the_search() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let mut main = empty_skill();
        main.path = "main".to_string();
        main.type_name = "Skill_Targeted".to_string();
        main.max_level = 2;
        main.ultimate = 2;
        main.mastery_req = 1;
        main.level_stats = vec![
            vec![(flat_min, 100.0), (flat_max, 100.0)],
            vec![(flat_min, 200.0), (flat_max, 200.0)],
        ];
        let mut leap = empty_skill();
        leap.path = "leap".to_string();
        leap.type_name = "Skill_AttackRadiusLeap".to_string();
        leap.max_level = 2;
        leap.ultimate = 2;
        leap.mastery_req = 1;
        leap.level_stats = vec![vec![], vec![]];
        let mut mastery = empty_skill();
        mastery.path = "m".to_string();
        mastery.max_level = 4;
        mastery.ultimate = 4;
        let make_trees = |with_leap: bool| {
            let skills = if with_leap {
                vec![main.clone(), leap.clone()]
            } else {
                vec![main.clone()]
            };
            vec![
                ClassTree {
                    id: 0,
                    name: "Damage".to_string(),
                    mastery: mastery.clone(),
                    skills,
                },
                ClassTree {
                    id: 1,
                    name: "Empty".to_string(),
                    mastery: empty_skill(),
                    skills: vec![],
                },
            ]
        };
        let run = |trees: Vec<ClassTree>, require: bool| {
            let (items, sets, _) = deadline_fixture_setup();
            let db = db_with(items, sets.clone());
            let mut constraints = noop_constraints();
            constraints.require_movement_skill = require;
            let mut engine = SearchEngine::new(
                evaluator(&trees, &vocab, &sets, &db),
                SearchConfig {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    constraints,
                    timeout: Duration::from_secs(10),
                    top_n: 1,
                    beam_width: 2,
                    seed: 7,
                    skill_budget: Some(8),
                    attribute_budget: Some(0),
                    devotion_budget: Some(0),
                    search_source: SearchSource::Hypothetical,
                    ..Default::default()
                },
            );
            let outcome = engine.run(&db);
            assert!(!outcome.builds.is_empty());
            (outcome.builds[0].1.clone(), outcome.builds[0].2.clone())
        };
        // With a leap in the tree, the requirement is met and the build is
        // feasible.
        let (build, result) = run(make_trees(true), true);
        assert_eq!(
            result.metrics.movement_count, 1,
            "the search must allocate the movement skill: {:?}",
            build.skills.points
        );
        let trees_with = make_trees(true);
        let sets = HashMap::new();
        let db = db_with(vec![], sets.clone());
        let mut c = noop_constraints();
        c.require_movement_skill = true;
        let engine = SearchEngine::new(
            evaluator(&trees_with, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: c.clone(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        assert!(
            engine.constraint_report(&bundle(result)).feasible,
            "a build with a movement skill satisfies the requirement"
        );
        // Without any movement skill in the trees, every reported build is
        // infeasible under the requirement (movement deficit).
        let (_, result) = run(make_trees(false), true);
        let trees_without = make_trees(false);
        let engine = SearchEngine::new(
            evaluator(&trees_without, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: c,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let report = engine.constraint_report(&bundle(result));
        assert!(
            !report.feasible && report.movement_deficit == 1.0,
            "without a movement-classed skill the requirement cannot be met"
        );
    }

    // ---------------------------------------------------------------------
    // Gear locks (feasibility, mutation guards, init force-equip).
    // ---------------------------------------------------------------------

    /// A db with a named one-hand pistol (main hand), a helmet, and a chest.
    fn lock_fixture() -> (StatVocab, ItemDb) {
        let vocab = StatVocab::new();
        let mut pistol = gear_item("salvo_pistol", Slot::MainHand, false);
        pistol.name = "Barrelsmith's Salvo".to_string();
        pistol.level = 94;
        let mut helm = gear_item("helm", Slot::Head, false);
        helm.name = "Some Helm".to_string();
        let mut chest = gear_item("chest", Slot::Chest, false);
        chest.name = "Some Chest".to_string();
        let db = db_with(vec![pistol, helm, chest], HashMap::new());
        (vocab, db)
    }

    fn lock_engine<'a>(
        vocab: &'a StatVocab,
        db: &'a ItemDb,
        locks: Vec<LockSpec>,
    ) -> SearchEngine<'a> {
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let trees: &'static [ClassTree] = Box::leak(Box::new(trees));
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let evaluator = evaluator(trees, vocab, sets, db);
        SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 0],
                main_skill: None,
                constraints: noop_constraints(),
                locked_items: locks,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
    }

    fn policy_lock_engine<'a>(
        vocab: &'a StatVocab,
        db: &'a ItemDb,
        locks: Vec<LockSpec>,
    ) -> SearchEngine<'a> {
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![],
        }];
        let trees: &'static [ClassTree] = Box::leak(Box::new(trees));
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let evaluator = evaluator(trees, vocab, sets, db);
        SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 0],
                main_skill: None,
                constraints: noop_constraints(),
                policy: Some(gd_model::build_policy::CompiledBuildPolicy {
                    gear: gd_model::build_policy::CompiledGearPolicy {
                        legacy_locks: locks,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
    }

    #[test]
    fn legacy_and_policy_lock_sources_have_identical_results() {
        let (vocab, db) = lock_fixture();
        let lock = LockSpec {
            fragment: "salvo".to_string(),
            count: 1,
        };
        let legacy = lock_engine(&vocab, &db, vec![lock.clone()]);
        let policy = policy_lock_engine(&vocab, &db, vec![lock]);
        let mut missing = HashMap::new();
        missing.insert(Slot::Head, "helm".to_string());
        let mut equipped = missing.clone();
        equipped.insert(Slot::MainHand, "salvo_pistol".to_string());
        assert_eq!(
            legacy.lock_violations_for(&missing),
            policy.lock_violations_for(&missing)
        );
        assert_eq!(
            legacy.lock_violations_for(&equipped),
            policy.lock_violations_for(&equipped)
        );
        assert!(policy.lock_violations_for(&equipped).is_empty());
    }

    #[test]
    fn lock_report_fails_closed_and_names_matches() {
        let (vocab, db) = lock_fixture();
        let engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "barrelsmith".to_string(),
                count: 1,
            }],
        );
        let matches = engine.lock_report(&db).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].matched.len(), 1);
        assert_eq!(matches[0].matched[0].0, "Barrelsmith's Salvo");
        assert_eq!(matches[0].matched[0].1, 94);
        assert_eq!(matches[0].matched[0].2, Slot::MainHand);

        let missing = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "nosuchitemxyz".to_string(),
                count: 1,
            }],
        );
        let err = missing.lock_report(&db).unwrap_err();
        assert!(
            err.contains("nosuchitemxyz") && err.contains("3 items"),
            "fail-closed error must name the fragment and the pool size: {err}"
        );
    }

    #[test]
    fn locks_ignore_non_player_usable_items_and_fail_closed_when_only_npc_gear_matches() {
        // An NPC-only piece (same fixture db, marked not player-usable) must
        // never satisfy, resolve, or force-equip a lock.
        let (vocab, db) = lock_fixture();
        let mut db = db;
        let mut npc = gear_item("npc_head", Slot::Head, false);
        npc.name = "Bysmiel Stormshroud Headguard".to_string();
        let npc_id = db.items.len() as u32;
        npc.id = npc_id;
        db.by_path.insert(npc.path.clone(), npc_id);
        db.items.push(npc);
        db.not_player_usable.insert("npc_head".to_string());

        // A lock that matches only the NPC piece fails closed.
        let engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "stormshroud".to_string(),
                count: 1,
            }],
        );
        let err = engine.lock_report(&db).unwrap_err();
        assert!(
            err.contains("stormshroud"),
            "a lock whose only matches are non-player items must fail closed: {err}"
        );

        // A lock matching a real player item still resolves and force-equips.
        let mut engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }],
        );
        let matches = engine.lock_report(&db).unwrap();
        assert_eq!(matches[0].matched.len(), 1);
        assert_eq!(matches[0].matched[0].0, "Barrelsmith's Salvo");
        let mut build = engine.random_init(0);
        engine.force_equip_locks(&mut build, &db);
        assert_eq!(
            build.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("salvo_pistol")
        );
        assert!(
            !build.gear.items.values().any(|p| p == "npc_head"),
            "force-equip must never place a non-player item"
        );
    }

    #[test]
    fn set_repair_never_equips_non_player_set_members() {
        let (vocab, db) = lock_fixture();
        let mut db = db;
        // A set whose members are one player piece and one NPC piece.
        let mut npc = gear_item("npc_shoulder", Slot::Shoulders, false);
        npc.name = "Murderer's Spaulders".to_string();
        let npc_id = db.items.len() as u32;
        npc.id = npc_id;
        db.by_path.insert(npc.path.clone(), npc_id);
        db.items.push(npc);
        db.not_player_usable.insert("npc_shoulder".to_string());
        let set_path = "records/items/lootsets/itemset_test.dbr".to_string();
        db.sets.insert(
            set_path.clone(),
            SetRecord {
                path: set_path.clone(),
                name: "Test Set".to_string(),
                members: vec!["salvo_pistol".to_string(), "npc_shoulder".to_string()],
                stats: vec![vec![], vec![]],
                conversions: vec![],
                skill_bonuses: vec![vec![], vec![]],
                mastery_bonuses: vec![vec![], vec![]],
                skill_modifiers: vec![vec![], vec![]],
                granted_skills: vec![vec![], vec![]],
                dual_wield_melee: vec![false, false],
                dual_wield_ranged: vec![false, false],
            },
        );
        let mut engine = lock_engine(&vocab, &db, vec![]);
        let mut build = Build {
            level: 100,
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build
            .gear
            .items
            .insert(Slot::MainHand, "salvo_pistol".to_string());
        let mut evals = 0u64;
        engine.set_repair(
            &mut build,
            &engine.build_pools(&db),
            &db,
            &mut evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert!(
            !build.gear.items.values().any(|p| p == "npc_shoulder"),
            "set repair must never equip a non-player set member"
        );
    }

    #[test]
    fn lock_violations_gate_feasibility_and_name_the_fragment() {
        let (vocab, db) = lock_fixture();
        let engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }],
        );

        // Without the locked item the build violates the lock.
        let mut gear: HashMap<Slot, String> = HashMap::new();
        gear.insert(Slot::Head, "helm".to_string());
        assert_eq!(engine.lock_violations_for(&gear), vec!["salvo".to_string()]);

        let mut out = bundle(result_with(0.0, [0.0; N_TYPES]));
        out.lock_violations = engine.lock_violations_for(&gear);
        let report = engine.constraint_report(&out);
        assert!(!report.feasible);
        assert_eq!(report.lock_violations, vec!["salvo".to_string()]);
        assert!(report.violation_count >= 1);

        // With the locked item equipped the build satisfies the lock.
        let mut gear: HashMap<Slot, String> = HashMap::new();
        gear.insert(Slot::Head, "helm".to_string());
        gear.insert(Slot::MainHand, "salvo_pistol".to_string());
        assert!(engine.lock_violations_for(&gear).is_empty());
        let mut out = bundle(result_with(0.0, [0.0; N_TYPES]));
        out.lock_violations = engine.lock_violations_for(&gear);
        assert!(engine.constraint_report(&out).feasible);
    }

    #[test]
    fn destroy_operators_keep_locked_base_items() {
        let (vocab, db) = lock_fixture();
        let mut engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }],
        );
        let mut build = Build {
            level: 100,
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        build
            .gear
            .items
            .insert(Slot::MainHand, "salvo_pistol".to_string());
        build.gear.items.insert(Slot::Head, "helm".to_string());
        build.gear.items.insert(Slot::Chest, "chest".to_string());

        // The locked main hand survives every draw; the two free slots are
        // cleared (2..4 eligible -> exactly the two eligible).
        let cleared = engine.destroy_random_slots(&mut build);
        assert_eq!(cleared, 2);
        assert!(build.gear.items.contains_key(&Slot::MainHand));
        assert!(!build.gear.items.contains_key(&Slot::Head));
        assert!(!build.gear.items.contains_key(&Slot::Chest));

        // With only the locked slot equipped the destroy is a counted no-op.
        let mut only_locked = Build {
            level: 100,
            classes: [0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        only_locked
            .gear
            .items
            .insert(Slot::MainHand, "salvo_pistol".to_string());
        let cleared = engine.destroy_random_slots(&mut only_locked);
        assert_eq!(cleared, 0);
        assert!(only_locked.gear.items.contains_key(&Slot::MainHand));

        // Addons are not part of the gear lock (it constrains base-item
        // names only), so component/augment destruction includes the locked
        // slot's addons.
        only_locked
            .gear
            .augment
            .insert(Slot::MainHand, "aug".to_string());
        only_locked
            .gear
            .augment
            .insert(Slot::Head, "aug".to_string());
        let cleared = engine.destroy_components_augments(&mut only_locked);
        assert_eq!(cleared, 2);
        assert!(only_locked.gear.augment.is_empty());
    }

    #[test]
    fn init_force_equip_satisfies_the_lock() {
        let (vocab, db) = lock_fixture();
        let mut engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }],
        );
        let mut build = engine.random_init(0);
        engine.force_equip_locks(&mut build, &db);
        assert_eq!(
            build.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("salvo_pistol")
        );
        assert!(engine.lock_violations_for(&build.gear.items).is_empty());
        // The lock survives a gear beam pass: the beam re-decides the locked
        // slot from a fragment-filtered pool, which here contains only the
        // incumbent.
        let pools = engine.build_pools(&db);
        let mut evals = 0u64;
        let deadline = Instant::now() + Duration::from_secs(10);
        engine.gear_beam(&mut build, &pools, &mut evals, deadline);
        assert_eq!(
            build.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("salvo_pistol"),
            "the beam must keep the lock satisfied"
        );
    }

    /// Two tiers of one locked item: the base record path sorts before the
    /// upgraded path (`records/items/gearweapons/...` <
    /// `records/items/upgraded/...`), which pinned the lvl 65 tier before
    /// tier-selection rule. Init must equip the
    /// highest itemLevel.
    #[test]
    fn force_equip_locks_picks_the_highest_tier() {
        let (vocab, _) = lock_fixture();
        let mut base = gear_item(
            "records/items/gearweapons/guns1h/d008_gun1h.dbr",
            Slot::MainHand,
            false,
        );
        base.name = "Barrelsmith's Salvo".to_string();
        base.level = 65;
        let mut upgraded = gear_item(
            "records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr",
            Slot::MainHand,
            false,
        );
        upgraded.name = "Barrelsmith's Salvo".to_string();
        upgraded.level = 94;
        let db = db_with(vec![base, upgraded], HashMap::new());
        let mut engine = lock_engine(
            &vocab,
            &db,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }],
        );
        let mut build = engine.random_init(0);
        engine.force_equip_locks(&mut build, &db);
        assert_eq!(
            build.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr"),
            "the lock init must equip the highest itemLevel, not the first \
             record path"
        );
    }

    /// A locked slot holding a lower tier may be replaced by a higher tier
    /// of the same lock match: the gear beam re-decides lock-bound slots
    /// from a fragment-filtered pool instead of freezing them.
    #[test]
    fn beam_replaces_a_locked_tier_with_a_better_matching_tier() {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let damage_pct = vocab.intern("offensiveTotalDamageModifier");
        let mut low = gear_item(
            "records/items/gearweapons/guns1h/d008_gun1h.dbr",
            Slot::MainHand,
            false,
        );
        low.name = "Barrelsmith's Salvo".to_string();
        low.level = 65;
        low.stats = vec![(damage_pct, 10.0)];
        let mut high = gear_item(
            "records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr",
            Slot::MainHand,
            false,
        );
        high.name = "Barrelsmith's Salvo".to_string();
        high.level = 94;
        high.stats = vec![(damage_pct, 100.0)];
        let db = db_with(vec![low, high], HashMap::new());

        let mut main = empty_skill();
        main.path = "main".to_string();
        main.type_name = "Skill_Targeted".to_string();
        main.max_level = 2;
        main.ultimate = 2;
        main.level_stats = vec![vec![(flat_min, 50.0), (flat_max, 50.0)]; 2];
        let trees: Vec<ClassTree> = vec![
            ClassTree {
                id: 0,
                name: "Damage".to_string(),
                mastery: empty_skill(),
                skills: vec![main],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let trees: &'static [ClassTree] = Box::leak(Box::new(trees));
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let ev = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                locked_items: vec![LockSpec {
                    fragment: "salvo".to_string(),
                    count: 1,
                }],
                beam_width: 4,
                seed: 7,
                skill_budget: Some(8),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );

        // Pin the lvl 65 tier (as the pre-fix init did), then let the beam
        // re-decide the lock-bound slot.
        let mut build = engine.random_init(0);
        build.gear.items.insert(
            Slot::MainHand,
            "records/items/gearweapons/guns1h/d008_gun1h.dbr".to_string(),
        );
        let pools = engine.build_pools(&db);
        // The bounded ALNS repair must retain the lock's replacement channel:
        // a same-fragment higher tier is eligible even when the incumbent is
        // already equipped in the slot.
        engine.gear_swap_cursor = 11;
        let mut repaired = build.clone();
        let mut repair_evals = 0;
        engine.gear_swap_repair(
            &mut repaired,
            &pools,
            &mut repair_evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert_eq!(
            repaired.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr"),
            "ALNS gear repair must climb a matching lock tier"
        );
        assert!(engine.lock_violations_for(&repaired.gear.items).is_empty());
        let scope_config = crate::alns::KernelRepairConfig {
            min_free_slots: 1,
            max_free_slots: 1,
            min_base_changes: 1,
            max_base_changes: 1,
            study_free_slots: Some(&[Slot::MainHand]),
            ..Default::default()
        };
        let scope = engine
            .kernel_gear_scope(&build, 0, scope_config, Some(&pools))
            .expect("same-name lock replacement keeps the owning scope mutable");
        assert_eq!(scope, BTreeSet::from([Slot::MainHand]));
        let mut evals = 0u64;
        let deadline = Instant::now() + Duration::from_secs(10);
        engine.gear_beam(&mut build, &pools, &mut evals, deadline);
        assert_eq!(
            build.gear.items.get(&Slot::MainHand).map(String::as_str),
            Some("records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr"),
            "the beam must climb a pinned lock tier to the higher-level match"
        );
        assert!(engine.lock_violations_for(&build.gear.items).is_empty());
    }

    // ---------------------------------------------------------------------
    // Optimize mode (exact-gear init, frozen build, addon-only scan).
    // ---------------------------------------------------------------------

    /// An optimize-mode engine over a fixture: one main-hand gun, one helm,
    /// and a damage component matching the gun.
    fn optimize_fixture() -> (StatVocab, &'static [ClassTree], ItemDb, Build) {
        let mut vocab = StatVocab::new();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let trees = [
            ClassTree {
                id: 0,
                name: "Test A".to_string(),
                mastery: empty_skill(),
                skills: vec![main_skill(&mut vocab)],
            },
            ClassTree {
                id: 1,
                name: "Test B".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let trees: &'static [ClassTree] = Box::leak(Box::new(trees));
        let mut gun = gear_item("gun", Slot::MainHand, false);
        gun.type_name = "WeaponHunting_Ranged1h".to_string();
        let mut helm = gear_item("helm", Slot::Head, false);
        helm.name = "Some Helm".to_string();
        let mut db = db_with(vec![gun, helm], HashMap::new());
        let mut comp = addon("comp_dmg", vec![("ranged1h", true)]);
        comp.stats = vec![(flat_min, 50.0), (flat_max, 50.0)];
        db.components = vec![comp];
        db.component_by_path.insert("comp_dmg".to_string(), 0u32);
        let mut spec = Build {
            level: 100,
            classes: [0, 1],
            mastery: [0, 0],
            attributes: [0, 0, 0],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        spec.gear.items.insert(Slot::MainHand, "gun".to_string());
        spec.gear.items.insert(Slot::Head, "helm".to_string());
        (vocab, trees, db, spec)
    }

    #[test]
    fn detailed_telemetry_records_fast_gear_boundaries_without_changing_build() {
        let (vocab, trees, db, mut build) = optimize_fixture();
        let sets = HashMap::new();
        let mut engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.enable_telemetry();
        let pools = engine.build_pools(&db);
        let mut evals = 0;
        engine.gear_beam(
            &mut build,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(2),
        );
        let telemetry = engine.telemetry_snapshot();
        assert!(telemetry.unique_proposal_hashes > 0);
        assert!(telemetry.hashing_wall_time > Duration::ZERO);
        assert!(telemetry.evaluator_timing.fast_score_calls > 0);
        assert!(telemetry.evaluator_timing.fast_score_ns > 0);
        assert_eq!(telemetry.gear_phase_calls, 1);
        assert!(evals > 0);
    }

    #[test]
    fn local_repair_tier_one_changes_only_the_affected_slot_addon() {
        let (vocab, trees, db, baseline) = optimize_fixture();
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_one_slot(&baseline, &baseline, Slot::MainHand, 1);
        assert_eq!(repaired.highest_tier, 1);
        assert!(repaired.rejection.is_none(), "repair: {repaired:?}");
        assert_eq!(repaired.build.attributes, baseline.attributes);
        assert_eq!(repaired.build.mastery, baseline.mastery);
        assert_eq!(repaired.build.skills, baseline.skills);
        assert_eq!(
            repaired.build.gear.component.get(&Slot::MainHand),
            Some(&"comp_dmg".to_string())
        );
        assert!(
            repaired
                .secondary_changes
                .iter()
                .any(|change| change.contains("MainHand component"))
        );
    }

    #[test]
    fn local_repair_chains_an_illegal_tier_zero_candidate_into_attribute_repair() {
        let (mut vocab, trees, mut db, mut baseline) = optimize_fixture();
        let damage = vocab.intern("offensivePhysicalModifier");
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let mut gated = gear_item("gated-helm", Slot::Head, false);
        gated.stats = vec![(damage, 100.0)];
        gated.reqs[1] = 100;
        db.items.push(gated);
        db = db_with(db.items, HashMap::new());
        baseline.gear.items.insert(Slot::Head, "helm".to_string());
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(Slot::Head, "gated-helm".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_one_slot(&baseline, &candidate, Slot::Head, 2);
        assert!(repaired.rejection.is_none(), "repair: {repaired:?}");
        assert_eq!(repaired.highest_tier, 2);
        assert!(repaired.build.attributes[0] > 0);
        assert!(
            repaired
                .secondary_changes
                .iter()
                .any(|change| change.starts_with("attributes:"))
        );
    }

    #[test]
    fn composed_kernel_repair_defers_attribute_requirement_to_existing_stage() {
        let (mut vocab, trees, mut db, mut baseline) = optimize_fixture();
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let mut gated = gear_item("gated-helm", Slot::Head, false);
        gated.reqs[1] = 100;
        let gated_id = db.items.len() as u32;
        gated.id = gated_id;
        db.items.push(gated);
        (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        baseline.gear.items.insert(Slot::Head, "helm".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.ev.cache.enable_work_meter();
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "gated-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                attributes: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
            max_base_changes: Some(1),
        });
        let ComposedGearRepairOutcome::Repaired(repaired) = outcome else {
            panic!("attribute stage must repair the solver candidate: {outcome:?}");
        };
        assert_eq!(
            repaired
                .build
                .gear
                .items
                .get(&Slot::Head)
                .map(String::as_str),
            Some("gated-helm")
        );
        assert!(repaired.build.attributes[0] > baseline.attributes[0]);
        assert_eq!(repaired.changed_slots, vec![Slot::Head]);
        assert_eq!(
            repaired.stages_run,
            vec![crate::constraint_kernel::CompositionStage::Attributes]
        );
    }

    #[test]
    fn composed_kernel_repair_reports_frozen_attribute_stage() {
        let (mut vocab, trees, mut db, mut baseline) = optimize_fixture();
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let mut gated = gear_item("gated-helm", Slot::Head, false);
        gated.reqs[1] = 100;
        let gated_id = db.items.len() as u32;
        gated.id = gated_id;
        db.items.push(gated);
        (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        baseline.gear.items.insert(Slot::Head, "helm".to_string());
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                baseline.attributes,
            ),
            ..Default::default()
        };
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                attribute_budget: Some(50),
                policy: Some(policy),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.ev.cache.enable_work_meter();
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "gated-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                attributes: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
        });
        assert!(matches!(
            outcome,
            ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::StageNotPermitted {
                stage: crate::constraint_kernel::CompositionStage::Attributes,
                ..
            })
        ));
    }

    #[test]
    fn composed_kernel_repair_never_defers_level_requirement() {
        let (vocab, trees, mut db, mut baseline) = optimize_fixture();
        let mut gated = gear_item("level-gated-helm", Slot::Head, false);
        gated.reqs[0] = 101;
        let gated_id = db.items.len() as u32;
        gated.id = gated_id;
        db.items.push(gated);
        (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        baseline.gear.items.insert(Slot::Head, "helm".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                level: 100,
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut overlevel = baseline.clone();
        overlevel
            .gear
            .items
            .insert(Slot::Head, "level-gated-helm".into());
        assert!(!engine.gear_requirements_met(&overlevel));
        let validator =
            BuildValidator::new(engine.ev.trees, engine.ev.items, engine.devotion_rules);
        assert!(validator.validate(&overlevel).iter().any(|violation| {
            violation.code == gd_model::validation::ViolationCode::BaseItemLevelRequirement
        }));

        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "level-gated-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                attributes: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
        });
        let ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Kernel {
            message, ..
        }) = outcome
        else {
            panic!("level requirement must fail at the kernel boundary: {outcome:?}");
        };
        assert!(message.contains("LEVEL_REQUIREMENT"));
    }

    #[test]
    fn composed_kernel_repair_keeps_ordinary_candidate_without_extra_stages() {
        let (vocab, trees, mut db, baseline) = optimize_fixture();
        let alternate = gear_item("alternate-helm", Slot::Head, false);
        db.items.push(alternate);
        let (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "alternate-helm".into(),
                ]),
            )]),
            stages: Default::default(),
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
        });
        let ComposedGearRepairOutcome::Repaired(repaired) = outcome else {
            panic!("ordinary kernel repair must remain valid: {outcome:?}");
        };
        assert_eq!(
            repaired
                .build
                .gear
                .items
                .get(&Slot::Head)
                .map(String::as_str),
            Some("alternate-helm")
        );
        assert_eq!(repaired.build.attributes, baseline.attributes);
        assert!(repaired.stages_run.is_empty());
    }

    #[test]
    fn composed_kernel_repair_returns_typed_stage_limit() {
        let (vocab, trees, mut db, baseline) = optimize_fixture();
        db.items
            .push(gear_item("alternate-helm", Slot::Head, false));
        let (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.ev.cache.enable_work_meter();
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "alternate-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                addons: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: Some(2),
            allocator_probe_limit: None,
        });
        assert!(matches!(
            outcome,
            ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::Limit {
                stage: crate::constraint_kernel::CompositionStage::Addons,
                ..
            })
        ));
        assert_eq!(engine.work_snapshot().full_evaluator_requests, 2);
    }

    #[test]
    fn composed_kernel_repair_runs_exact_skill_stage_for_effective_skill_change() {
        let (vocab, trees, mut db, baseline) = optimize_fixture();
        let mut alternate = gear_item("skill-helm", Slot::Head, false);
        alternate.skill_bonuses = vec![("main".to_string(), 1)];
        alternate.stats = vec![
            (vocab.get("offensivePhysicalMin").unwrap(), 25.0),
            (vocab.get("offensivePhysicalMax").unwrap(), 25.0),
        ];
        db.items.push(alternate);
        let (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "skill-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                skills: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
        });
        let ComposedGearRepairOutcome::Repaired(repaired) = outcome else {
            panic!("skill stage must complete the effective-skill transition: {outcome:?}");
        };
        assert_eq!(
            repaired
                .build
                .gear
                .items
                .get(&Slot::Head)
                .map(String::as_str),
            Some("skill-helm")
        );
        assert!(
            repaired
                .stages_run
                .contains(&crate::constraint_kernel::CompositionStage::Skills)
        );
        assert_ne!(
            repaired.build.skills.points, baseline.skills.points,
            "effective +skill gear must trigger an actual exact skill reallocation"
        );
        assert!(
            repaired
                .build
                .skills
                .points
                .get("main")
                .copied()
                .unwrap_or(0)
                > baseline.skills.points.get("main").copied().unwrap_or(0),
            "the reallocation must invest the newly available main-skill rank"
        );

        // The same effective +skill transition must also be visible through
        // the actual ALNS loop. The kernel scope has two slots because that
        // is the study API's minimum, but only the head is allowed to change.
        let mut run_engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                skill_budget: Some(1),
                initial_build: Some(baseline.clone()),
                preserve_initial_build: true,
                search_mode: SearchMode::Alns,
                timeout: Duration::from_secs(3),
                kernel_repair: Some(crate::alns::KernelRepairConfig {
                    min_free_slots: 2,
                    max_free_slots: 2,
                    min_base_changes: 1,
                    max_base_changes: 1,
                    selector: crate::alns::KernelSelector::RoundRobin,
                    max_iterations: 1,
                    max_evaluator_requests: 200,
                    max_allocator_probes: 20_000,
                    max_restarts: 1,
                    witness: Some(crate::alns::KernelWitnessPredicate {
                        expected_slots: &[(Slot::Head, "skill-helm")],
                        required_stages: &[crate::constraint_kernel::CompositionStage::Skills],
                    }),
                    study_free_slots: Some(&[Slot::Head, Slot::Chest]),
                    study_kernel_only: true,
                    ..Default::default()
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let loop_outcome = run_engine.run(&db);
        let loop_stats = loop_outcome
            .alns_stats
            .and_then(|stats| stats.kernel_repairs)
            .expect("skill transition loop telemetry");
        assert!(loop_stats.repaired > 0);
        assert!(loop_stats.accepted > 0);
        assert!(loop_stats.unique_repaired > 0);
        assert!(loop_stats.first_cross_event.is_some());
        assert!(
            loop_stats
                .stage_traces
                .keys()
                .any(|trace| trace.contains("skills"))
        );
        assert_eq!(loop_stats.changed_slot_counts.get(&1).copied(), Some(1));
        assert!(loop_stats.changed_slot_signatures.contains_key("Head"));
        assert!(
            loop_stats
                .changed_slot_signatures
                .keys()
                .all(|signature| !signature.contains('+'))
        );
        assert!(
            loop_outcome.archive.iter().any(|entry| {
                entry
                    .build
                    .gear
                    .items
                    .get(&Slot::Head)
                    .is_some_and(|path| path == "skill-helm")
                    && entry.build.skills.points.get("main").copied().unwrap_or(0) > 0
            }),
            "ALNS archive did not retain skill witness: {:?}; stats={:?}",
            loop_outcome
                .archive
                .iter()
                .map(|entry| (
                    entry.build.gear.items.get(&Slot::Head).cloned(),
                    entry.build.skills.points.clone(),
                ))
                .collect::<Vec<_>>(),
            loop_stats
        );
    }

    #[test]
    fn composed_repair_rejects_policy_invalid_stage_output_before_final_evaluation() {
        let (vocab, trees, mut db, baseline) = optimize_fixture();
        let mut alternate = gear_item("skill-helm", Slot::Head, false);
        alternate.skill_bonuses = vec![("main".to_string(), 1)];
        db.items.push(alternate);
        let (db, baseline) = complete_kernel_fixture(db_with(db.items, HashMap::new()), baseline);
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(1),
                max_skill_points_moved: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        let sets = HashMap::new();
        let evaluator = evaluator(trees, &vocab, &sets, &db);
        evaluator.cache.enable_work_meter();
        evaluator.cache.reset_work_meter().unwrap();
        let engine = SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                policy: Some(policy),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                crate::constraint_kernel::Layer1Candidates(vec![
                    "helm".into(),
                    "skill-helm".into(),
                ]),
            )]),
            stages: crate::constraint_kernel::CompositionStages {
                skills: true,
                ..Default::default()
            },
            limits: Default::default(),
            min_base_changes: Some(1),
            max_base_changes: Some(1),
            deadline: None,
            evaluator_limit: None,
            allocator_probe_limit: None,
        });
        assert!(matches!(
            outcome,
            ComposedGearRepairOutcome::Failed(ComposedGearRepairFailure::StageFailure {
                stage: crate::constraint_kernel::CompositionStage::Skills,
                ..
            })
        ));
        // The stage output violates the frozen zero-movement policy. The
        // final evaluator must not see it; only the allocator's bounded
        // probes and the initial repair machinery may have run.
        let work = engine.work_snapshot();
        assert_eq!(
            work.full_evaluator_requests, 4,
            "the composed final evaluation must not run after policy rejection"
        );
    }

    #[test]
    fn local_repair_chains_beneficial_addon_into_attribute_repair() {
        let (vocab, trees, mut db, mut baseline) = optimize_fixture();
        baseline.skills.points.insert("main".to_string(), 1);
        let mut vocab = vocab;
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let flat_min = vocab.get("offensivePhysicalMin").unwrap();
        let flat_max = vocab.get("offensivePhysicalMax").unwrap();
        let mut gated = gear_item("gated-helm", Slot::Head, false);
        gated.stats = vec![(flat_min, 1_000.0), (flat_max, 1_000.0)];
        gated.reqs[1] = 100;
        let gated_id = db.items.len() as u32;
        gated.id = gated_id;
        db.by_path.insert(gated.path.clone(), gated_id);
        db.by_slot[gd_model::items::slot_index(Slot::Head)].push(gated_id);
        db.items.push(gated);
        let mut head_comp = addon("head_comp", vec![("head", true)]);
        head_comp.stats = vec![(flat_min, 50.0), (flat_max, 50.0)];
        db.component_by_path
            .insert("head_comp".to_string(), db.components.len() as u32);
        db.components.push(head_comp);
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(Slot::Head, "gated-helm".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_one_slot(&baseline, &candidate, Slot::Head, 2);
        assert!(repaired.rejection.is_none(), "repair: {repaired:?}");
        assert_eq!(repaired.highest_tier, 2);
        assert!(repaired.build.attributes[0] > 0);
        assert_eq!(
            repaired.build.gear.component.get(&Slot::Head),
            Some(&"head_comp".to_string()),
            "tier 2 must retain the beneficial tier 1 addon"
        );
    }

    #[test]
    fn tier0_objective_order_promotes_attribute_gated_candidate_for_repair() {
        let (mut vocab, trees, mut db, mut baseline) = optimize_fixture();
        baseline.skills.points.insert("main".to_string(), 1);
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let damage = vocab.get("offensivePhysicalMin").unwrap();
        let damage_max = vocab.get("offensivePhysicalMax").unwrap();
        let mut gated = gear_item("gated-helm", Slot::Head, false);
        gated.stats = vec![(damage, 1_000.0), (damage_max, 1_000.0)];
        gated.reqs[1] = 100;
        let gated_id = db.items.len() as u32;
        gated.id = gated_id;
        db.by_path.insert(gated.path.clone(), gated_id);
        db.by_slot[gd_model::items::slot_index(Slot::Head)].push(gated_id);
        db.items.push(gated);
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(Slot::Head, "gated-helm".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let baseline_outcome = engine.evaluate_once(&baseline);
        let candidate_outcome = engine.evaluate_once(&candidate);
        let baseline_rank = engine.tier0_rank_for_outcome(&baseline_outcome);
        let candidate_rank = engine.tier0_rank_for_outcome(&candidate_outcome);
        assert_eq!(candidate_rank.0, 0);
        assert!(
            candidate_rank.1 > baseline_rank.1,
            "exact Tier-0 objective must retain the higher-DPS gated candidate"
        );
        let repaired = engine.repair_one_slot(&baseline, &candidate, Slot::Head, 2);
        assert!(repaired.rejection.is_none(), "repair: {repaired:?}");
        assert_eq!(repaired.highest_tier, 2);
        assert!(repaired.build.attributes[0] > 0);
    }

    #[test]
    fn local_repair_tier_three_uses_effective_gear_skill_and_preserves_other_state() {
        let (vocab, trees, mut db, mut baseline) = optimize_fixture();
        baseline.skills.points.insert("main".to_string(), 1);
        let mut skill_aug = addon("skill-aug", vec![("ranged1h", true)]);
        skill_aug.skill_bonuses.push(("main".to_string(), 1));
        skill_aug.stats = vec![
            (vocab.get("offensivePhysicalMin").unwrap(), 1_000.0),
            (vocab.get("offensivePhysicalMax").unwrap(), 1_000.0),
        ];
        db.augments.push(skill_aug);
        let mut candidate = baseline.clone();
        candidate
            .gear
            .augment
            .insert(Slot::MainHand, "skill-aug".to_string());
        candidate
            .devotions
            .constellations
            .push("keep-this-devotion".to_string());
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                skill_budget: Some(1),
                attribute_budget: Some(0),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_one_slot(&baseline, &candidate, Slot::MainHand, 3);
        assert!(repaired.rejection.is_none(), "repair: {repaired:?}");
        assert!(repaired.evaluations > 1, "tier three allocator did not run");
        assert_eq!(
            repaired.build.gear.items.get(&Slot::Head),
            baseline.gear.items.get(&Slot::Head),
            "repair must not rewrite another slot"
        );
        assert_eq!(
            repaired.build.devotions.constellations, candidate.devotions.constellations,
            "repair must not rewrite devotion layout"
        );
    }

    #[test]
    fn multi_slot_repair_honors_a_hard_evaluation_budget() {
        let (vocab, trees, db, baseline) = optimize_fixture();
        let sets = HashMap::new();
        let engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let repaired = engine.repair_gear_slots_bounded(
            &baseline,
            &baseline,
            &[Slot::MainHand, Slot::Head],
            3,
            1,
        );
        assert!(repaired.evaluations <= 1);
    }

    #[test]
    fn narrow_subsystem_masks_do_not_enable_partial_joint_repairs() {
        assert!(!SearchEngine::repair_operator_enabled(
            "attrs_gear_joint",
            true,
            false,
            false,
            false,
            false,
        ));
        assert!(!SearchEngine::repair_operator_enabled(
            "attrs_gear_joint",
            false,
            false,
            false,
            true,
            false,
        ));
        assert!(SearchEngine::repair_operator_enabled(
            "attrs_gear_joint",
            true,
            false,
            false,
            true,
            false,
        ));
    }

    #[test]
    fn alns_gear_repair_reaches_later_pool_members_without_changing_frozen_domains() {
        let (mut vocab, trees, mut db, mut baseline) = optimize_fixture();
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let mut better = gear_item("better-helm", Slot::Head, false);
        better.stats = vec![(flat_min, 500.0), (flat_max, 500.0)];
        let mut herald = gear_item(
            "records/items/gearaccessories/necklaces/d011_necklace.dbr",
            Slot::Amulet,
            false,
        );
        herald.stats = vec![(flat_min, 500.0), (flat_max, 500.0)];
        let old_amulet = gear_item("old-amulet", Slot::Amulet, false);
        baseline
            .gear
            .items
            .insert(Slot::Amulet, "old-amulet".to_string());
        db.items.push(better);
        db.items.push(old_amulet);
        // Keep the diagnosed record beyond the normal 64-item prefilter cap.
        // The ALNS repair scans the selected slot's raw pool, so this record
        // remains reachable even when cheap prefilter ordering would omit it.
        for index in 0..64 {
            db.items.push(gear_item(
                &format!("amulet-filler-{index}"),
                Slot::Amulet,
                false,
            ));
        }
        db.items.push(herald);
        db = db_with(db.items, HashMap::new());
        let sets = HashMap::new();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            masteries: gd_model::build_policy::MasteryPolicy::Fixed([0, 1]),
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                baseline.attributes,
            ),
            rotation: gd_model::build_policy::CompiledRotationPolicy::FrozenToBaseline {
                main_skill: Some("main".to_string()),
                buttons: Vec::new(),
            },
            ..Default::default()
        };
        let make_cfg = || SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints: noop_constraints(),
            search_mode: SearchMode::Alns,
            policy: Some(policy.clone()),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let mut first = SearchEngine::new(evaluator(trees, &vocab, &sets, &db), make_cfg());
        let mut second = SearchEngine::new(evaluator(trees, &vocab, &sets, &db), make_cfg());
        let pools = first.build_pools(&db);
        let mut candidate = baseline.clone();
        let mut evals = 0;
        first.gear_swap_repair(
            &mut candidate,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(5),
        );
        assert!(
            evals >= 2,
            "repair must evaluate the incumbent and pool members"
        );
        assert_eq!(
            candidate.gear.items.get(&Slot::Head).map(String::as_str),
            Some("better-helm")
        );
        assert_eq!(candidate.classes, baseline.classes);
        assert_eq!(candidate.mastery, baseline.mastery);
        assert_eq!(candidate.skills, baseline.skills);
        assert_eq!(candidate.attributes, baseline.attributes);
        assert!(policy.is_valid(&candidate, &db, trees, &HashMap::new()));

        // Empty intervening slots still consume cursor positions. The eighth
        // repair reaches Amulet and must expose the Herald candidate.
        for _ in 0..7 {
            first.gear_swap_repair(
                &mut candidate,
                &pools,
                &mut evals,
                Instant::now() + Duration::from_secs(5),
            );
        }
        assert_eq!(
            candidate.gear.items.get(&Slot::Amulet).map(String::as_str),
            Some("records/items/gearaccessories/necklaces/d011_necklace.dbr")
        );
        assert!(evals >= 60, "Amulet repair must scan the complete raw pool");
        assert!(policy.is_valid(&candidate, &db, trees, &HashMap::new()));

        let pools = second.build_pools(&db);
        let mut repeat = baseline;
        let mut repeat_evals = 0;
        for _ in 0..8 {
            second.gear_swap_repair(
                &mut repeat,
                &pools,
                &mut repeat_evals,
                Instant::now() + Duration::from_secs(5),
            );
        }
        assert_eq!(
            candidate, repeat,
            "gear repair is deterministic and does not use RNG"
        );
    }

    #[test]
    fn imported_improve_candidates_are_normalized_before_scoring() {
        let (vocab, trees, db, mut baseline) = optimize_fixture();
        baseline.rolls.insert(
            "Head".to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 11,
                ..Default::default()
            },
        );
        baseline
            .gear
            .prefix
            .insert(Slot::Head, "prefix/a".to_string());
        baseline
            .gear
            .suffix
            .insert(Slot::Head, "suffix/a".to_string());
        let sets = HashMap::new();
        let mut engine = SearchEngine::new(
            evaluator(trees, &vocab, &sets, &db),
            SearchConfig {
                classes: baseline.classes,
                main_skill: baseline.main_skill.clone(),
                roll_mode: gd_model::rolls::RollMode::Imported,
                initial_build: Some(baseline.clone()),
                preserve_initial_build: true,
                constraints: noop_constraints(),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.ev.roll_mode = gd_model::rolls::RollMode::Imported;
        for mutation in [
            |candidate: &mut Build| {
                candidate
                    .gear
                    .items
                    .insert(Slot::Head, "changed-head".to_string());
            },
            |candidate: &mut Build| {
                candidate
                    .gear
                    .prefix
                    .insert(Slot::Head, "prefix/b".to_string());
            },
            |candidate: &mut Build| {
                candidate
                    .gear
                    .suffix
                    .insert(Slot::Head, "suffix/b".to_string());
            },
        ] {
            let mut raw = baseline.clone();
            mutation(&mut raw);
            let normalized = engine.normalize_build_for_evaluation(&raw);
            assert!(normalized.rolls.is_empty());
            let raw_out = engine.evaluate_once(&raw);
            let normalized_out = engine.evaluate_once(&normalized);
            assert_eq!(raw_out.hash, normalized_out.hash);
            assert_eq!(
                raw_out.result.dps_total(),
                normalized_out.result.dps_total()
            );
        }
    }

    /// A real two-slot budget fixture. It has two alternate base items, a
    /// two-piece set, and one strength-gated head for the joint repair path.
    fn change_budget_fixture() -> (
        StatVocab,
        &'static [ClassTree],
        ItemDb,
        Build,
        &'static HashMap<String, SetRecord>,
    ) {
        let (mut vocab, trees, db, mut baseline) = optimize_fixture();
        let damage = vocab.intern("offensivePhysicalModifier");
        let mut set_gun = gear_item("set-gun", Slot::MainHand, false);
        set_gun.stats = vec![(damage, 5.0)];
        let mut set_helm = gear_item("set-helm", Slot::Head, false);
        set_helm.stats = vec![(damage, 5.0)];
        let mut req_helm = gear_item("req-helm", Slot::Head, false);
        req_helm.stats = vec![(damage, 100.0)];
        req_helm.reqs[1] = 50;
        let sets = HashMap::from([(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec!["set-gun".to_string(), "set-helm".to_string()],
                stats: vec![vec![], vec![(damage, 100.0)]],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 2],
                mastery_bonuses: vec![vec![]; 2],
                skill_modifiers: vec![vec![]; 2],
                granted_skills: vec![vec![]; 2],
                dual_wield_melee: vec![false; 2],
                dual_wield_ranged: vec![false; 2],
            },
        )]);
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(sets));
        let mut items = db.items;
        items.extend([set_gun, set_helm, req_helm]);
        let db = db_with(items, sets.clone());
        baseline
            .gear
            .items
            .insert(Slot::MainHand, "set-gun".to_string());
        baseline.gear.items.insert(Slot::Head, "helm".to_string());
        (vocab, trees, db, baseline, sets)
    }

    fn optimize_engine<'a>(
        vocab: &'a StatVocab,
        trees: &'a [ClassTree],
        db: &'a ItemDb,
        spec: Build,
    ) -> SearchEngine<'a> {
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let evaluator = evaluator(trees, vocab, sets, db);
        SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Optimize,
                initial_build: Some(spec),
                timeout: Duration::from_secs(30),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        )
    }

    fn complete_kernel_fixture(mut db: ItemDb, mut baseline: Build) -> (ItemDb, Build) {
        let mut items = db.items;
        for &slot in SLOTS {
            if slot == Slot::OffHand || baseline.gear.items.contains_key(&slot) {
                continue;
            }
            let item_slot = if slot == Slot::Ring2 {
                Slot::Ring1
            } else {
                slot
            };
            let path = format!("kernel-base-{slot:?}");
            baseline.gear.items.insert(slot, path.clone());
            items.push(gear_item(&path, item_slot, false));
        }
        db = db_with(items, HashMap::new());
        (db, baseline)
    }

    #[test]
    fn optimize_exact_equip_init_fixes_every_spec_slot_and_mutations_skip() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let mut engine = optimize_engine(&vocab, trees, &db, spec.clone());
        let mut build = Build {
            level: 100,
            classes: [0, 0],
            ..Default::default()
        };
        let unresolved = engine.exact_equip_init(&mut build, &db);
        assert!(
            unresolved.is_empty(),
            "every spec path resolves: {unresolved:?}"
        );
        assert_eq!(build.gear.items, spec.gear.items, "the spec's exact gear");
        for slot in SLOTS {
            assert_eq!(
                engine.slot_gear_fixed(&build, *slot),
                spec.gear.items.contains_key(slot),
                "slot {slot:?}: fixed iff the spec equips it"
            );
        }
        // The gear beam must not move a single fixed slot (and the addon scan
        // on the empty pools changes nothing either).
        let pools = engine.build_pools(&db);
        let mut evals = 0u64;
        engine.gear_beam(
            &mut build,
            &pools,
            &mut evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert_eq!(
            build.gear.items, spec.gear.items,
            "gear mutations skip every exact-equip slot"
        );
        assert!(
            !build.gear.prefix.contains_key(&Slot::MainHand)
                && !build.gear.suffix.contains_key(&Slot::MainHand),
            "affixes are never invented for the fixed slots"
        );
    }

    #[test]
    fn alns_reports_only_candidates_that_pass_a_compiled_policy() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let mut base = std::collections::BTreeMap::new();
        base.insert(
            Slot::MainHand,
            gd_model::build_policy::CompiledSlotBase::Frozen(Some("gun".to_string())),
        );
        base.insert(
            Slot::Head,
            gd_model::build_policy::CompiledSlotBase::Frozen(Some("helm".to_string())),
        );
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            masteries: gd_model::build_policy::MasteryPolicy::Fixed([0, 1]),
            skills: gd_model::build_policy::CompiledSkillPolicy {
                pins: std::collections::BTreeMap::from([(
                    "main".to_string(),
                    vec![gd_model::build_policy::SkillPinKind::Exact(0)],
                )]),
            },
            devotions: gd_model::build_policy::CompiledDevotionPolicy {
                frozen_layout: Some(Vec::new()),
                ..Default::default()
            },
            gear: gd_model::build_policy::CompiledGearPolicy {
                base,
                ..Default::default()
            },
            components: gd_model::build_policy::CompiledAddonPolicy {
                frozen: std::collections::BTreeMap::from([
                    (Slot::MainHand, None),
                    (Slot::Head, None),
                ]),
            },
            augments: gd_model::build_policy::CompiledAddonPolicy {
                frozen: std::collections::BTreeMap::from([
                    (Slot::MainHand, None),
                    (Slot::Head, None),
                ]),
            },
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                spec.attributes,
            ),
            rotation: gd_model::build_policy::CompiledRotationPolicy::FrozenToBaseline {
                main_skill: Some("main".to_string()),
                buttons: Vec::new(),
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let ev = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                initial_build: Some(spec),
                policy: Some(policy),
                timeout: Duration::from_millis(150),
                beam_width: 4,
                top_n: 1,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        assert!(
            outcome
                .alns_stats
                .as_ref()
                .is_some_and(|stats| stats.candidates_generated > 0)
        );
        assert!(outcome.builds.iter().all(|(_, build, _)| {
            build.gear.items.get(&Slot::MainHand).map(String::as_str) == Some("gun")
                && build.gear.items.get(&Slot::Head).map(String::as_str) == Some("helm")
        }));
        assert!(
            outcome
                .policy_report
                .as_ref()
                .is_none_or(|report| report.feasible())
        );
    }

    #[test]
    fn alns_change_budget_rejects_out_of_budget_proposals_without_state_leak() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(spec.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(0),
                max_ascended_changes: Some(0),
                max_component_changes: Some(0),
                max_augment_changes: Some(0),
                max_skill_points_moved: Some(0),
                max_attribute_points_moved: Some(0),
                max_devotion_stars_different: Some(0),
                max_constellations_different: Some(0),
                max_added_buttons: Some(0),
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let ev = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                // The immutable policy baseline is the seed. This exercises
                // bounded ALNS without an incumbent warm start.
                initial_build: None,
                policy: Some(policy.clone()),
                archive: Some(crate::archive::ArchiveConfig::default()),
                timeout: Duration::from_secs(2),
                beam_width: 4,
                top_n: 1,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        let stats = outcome.alns_stats.as_ref().expect("ALNS statistics");
        assert!(stats.iterations > 0, "ALNS must execute iterations");
        assert!(
            stats.candidates_generated > 0,
            "ALNS must generate candidates"
        );
        assert!(
            stats.rejected > 0,
            "ALNS must reject an over-budget proposal"
        );
        assert_eq!(stats.accepted, 0, "zero budgets cannot accept a mutation");
        assert!(
            !outcome.archive.is_empty(),
            "ALNS archive must be populated"
        );
        assert!(!outcome.builds.is_empty(), "ALNS results must be populated");
        for (_, build, _) in &outcome.builds {
            assert!(policy.is_valid(build, &db, trees, &HashMap::new()));
            assert_eq!(build.gear.items, spec.gear.items);
            assert_eq!(build.attributes, spec.attributes);
            assert_eq!(build.skills.points, spec.skills.points);
        }
        for entry in &outcome.archive {
            assert!(policy.is_valid(&entry.build, &db, trees, &HashMap::new()));
        }
        assert!(
            engine
                .policy_cache
                .lock()
                .unwrap()
                .values()
                .any(|valid| !valid),
            "an out-of-budget proposal must reach and fail the central gate"
        );
    }

    #[test]
    fn controlled_alns_rejects_two_slot_then_accepts_one_slot_proposal() {
        let (vocab, trees, db, baseline, sets) = change_budget_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let ev = evaluator(trees, &vocab, sets, &db);
        let engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                policy: Some(policy.clone()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let baseline_out = engine.eval(&baseline);
        let mut incumbent = baseline.clone();
        let mut incumbent_f = engine.fitness(&baseline_out);
        let mut best = incumbent.clone();
        let mut best_f = incumbent_f;
        let mut ctl = AlnsController::new(
            17,
            incumbent_f,
            &SearchEngine::DESTROY_OPERATORS,
            &SearchEngine::REPAIR_OPERATORS,
            false,
        );

        // This is a narrow test-only operator sequence. It builds real gear
        // proposals, then runs the same policy gate, SA acceptance, outcome
        // accounting, and incumbent transition used by run_alns.
        let mut two_slot = baseline.clone();
        two_slot
            .gear
            .items
            .insert(Slot::Head, "set-helm".to_string());
        two_slot
            .gear
            .items
            .insert(Slot::MainHand, "gun".to_string());
        let mut one_slot = baseline.clone();
        one_slot
            .gear
            .items
            .insert(Slot::Head, "set-helm".to_string());
        for (index, candidate) in [two_slot, one_slot].into_iter().enumerate() {
            let candidate_out = engine.eval(&candidate);
            let candidate_f = engine.fitness(&candidate_out);
            let policy_valid = engine.policy_is_valid(&candidate);
            let accepted = policy_valid && ctl.accept(candidate_f - incumbent_f);
            let unchanged = builds_equal(&candidate, &incumbent);
            let outcome = if unchanged || !accepted {
                crate::alns::Outcome::Rejected
            } else if candidate_f > best_f {
                crate::alns::Outcome::NewBest
            } else if candidate_f > incumbent_f {
                crate::alns::Outcome::Improved
            } else {
                crate::alns::Outcome::Accepted
            };
            ctl.record(
                0,
                0,
                outcome,
                0,
                0,
                Duration::ZERO,
                Duration::ZERO,
                false,
                false,
            );
            ctl.iteration();
            SearchEngine::complete_alns_iteration(
                accepted,
                candidate,
                candidate_f,
                &mut incumbent,
                &mut incumbent_f,
                &mut best,
                &mut best_f,
                |_, _| {},
            );
            if index == 0 {
                assert!(
                    !policy_valid,
                    "the two-slot proposal must exceed the budget"
                );
                assert!(!accepted, "the over-budget proposal must be rejected");
                assert_eq!(incumbent, baseline, "rejection must preserve the incumbent");
            } else {
                assert!(policy_valid, "the one-slot proposal must be legal");
                assert!(accepted, "the later legal proposal must be accepted");
                assert_ne!(incumbent, baseline);
                assert_eq!(
                    policy
                        .change_counts(&incumbent, trees, &HashMap::new())
                        .unwrap()
                        .gear_base_changes,
                    1
                );
            }
        }
        assert_eq!(ctl.stats().rejected, 1);
        assert_eq!(ctl.stats().accepted, 1);
    }

    #[test]
    fn coordinate_repairs_keep_results_and_archive_within_one_gear_change() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(spec.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let evaluator = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Coordinate,
                initial_build: None,
                policy: Some(policy.clone()),
                archive: Some(crate::archive::ArchiveConfig::default()),
                timeout: Duration::from_secs(3),
                beam_width: 4,
                top_n: 2,
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        assert!(
            !outcome.builds.is_empty(),
            "bounded coordinate results are empty"
        );
        assert!(
            !outcome.archive.is_empty(),
            "bounded coordinate archive is empty"
        );
        for (_, build, _) in &outcome.builds {
            assert!(policy.is_valid(build, &db, trees, &HashMap::new()));
            assert!(
                policy
                    .change_counts(build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
            );
        }
        for entry in &outcome.archive {
            assert!(policy.is_valid(&entry.build, &db, trees, &HashMap::new()));
            assert!(
                policy
                    .change_counts(&entry.build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
            );
        }
    }

    #[test]
    fn over_budget_warm_start_falls_back_to_the_structural_baseline() {
        let (vocab, trees, db, baseline, sets) = change_budget_fixture();
        let mut over_budget = baseline.clone();
        over_budget
            .gear
            .items
            .insert(Slot::Head, "set-helm".to_string());
        over_budget
            .gear
            .items
            .insert(Slot::MainHand, "gun".to_string());
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!policy.is_valid(&over_budget, &db, trees, &HashMap::new()));
        assert_eq!(
            policy
                .change_counts(&over_budget, trees, &HashMap::new())
                .unwrap()
                .gear_base_changes,
            2
        );
        let evaluator = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                initial_build: Some(over_budget),
                policy: Some(policy.clone()),
                archive: Some(crate::archive::ArchiveConfig::default()),
                timeout: Duration::from_secs(5),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        let stats = outcome.alns_stats.as_ref().expect("ALNS statistics");
        assert!(stats.seeded_restarts > 0);
        assert!(stats.infeasible_initializations > 0);
        assert!(
            stats.accepted > 0,
            "a later legal proposal must be accepted"
        );
        assert!(!outcome.builds.is_empty());
        assert!(!outcome.archive.is_empty());
        assert!(outcome.builds.iter().all(|(_, build, _)| policy.is_valid(
            build,
            &db,
            trees,
            &HashMap::new()
        )));
        assert!(outcome.builds.iter().all(|(_, build, _)| {
            policy
                .change_counts(build, trees, &HashMap::new())
                .unwrap()
                .gear_base_changes
                <= 1
        }));
        assert!(outcome.archive.iter().all(|entry| policy.is_valid(
            &entry.build,
            &db,
            trees,
            &HashMap::new()
        )));
        assert!(outcome.archive.iter().all(|entry| {
            policy
                .change_counts(&entry.build, trees, &HashMap::new())
                .unwrap()
                .gear_base_changes
                <= 1
        }));
    }

    #[test]
    fn real_two_slot_budget_fixture_covers_set_joint_coordinate_alns_and_reseed() {
        let (vocab, trees, db, baseline, sets) = change_budget_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut two_slot = baseline.clone();
        two_slot
            .gear
            .items
            .insert(Slot::Head, "set-helm".to_string());
        two_slot
            .gear
            .items
            .insert(Slot::MainHand, "gun".to_string());
        assert!(!policy.is_valid(&two_slot, &db, trees, &HashMap::new()));
        assert!(
            policy
                .change_counts(&two_slot, trees, &HashMap::new())
                .unwrap()
                .gear_base_changes
                > 1
        );

        let ev = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            ev,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                policy: Some(policy.clone()),
                attribute_budget: Some(50),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let pools = engine.build_pools(&db);
        let mut set_build = baseline.clone();
        let mut evals = 0;
        engine.set_repair(
            &mut set_build,
            &pools,
            &db,
            &mut evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert_eq!(
            set_build.gear.items.get(&Slot::Head).map(String::as_str),
            Some("set-helm")
        );
        assert!(policy.is_valid(&set_build, &db, trees, &HashMap::new()));

        let mut joint_build = baseline.clone();
        let mut joint_evals = 0;
        let joint = engine.repair_attrs_gear_joint(
            &mut joint_build,
            &pools,
            &mut joint_evals,
            Instant::now() + Duration::from_secs(10),
        );
        assert!(
            joint.triggered,
            "joint repair must see the strength-gated item"
        );
        assert!(policy.is_valid(&joint_build, &db, trees, &HashMap::new()));

        for mode in [SearchMode::Coordinate, SearchMode::Alns] {
            let ev = evaluator(trees, &vocab, sets, &db);
            let mut run_engine = SearchEngine::new(
                ev,
                SearchConfig {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    constraints: noop_constraints(),
                    search_mode: mode,
                    initial_build: None,
                    policy: Some(policy.clone()),
                    archive: Some(crate::archive::ArchiveConfig::default()),
                    attribute_budget: Some(50),
                    timeout: Duration::from_secs(2),
                    search_source: SearchSource::Hypothetical,
                    ..Default::default()
                },
            );
            let outcome = run_engine.run(&db);
            assert!(!outcome.builds.is_empty());
            assert!(!outcome.archive.is_empty());
            assert!(outcome.builds.iter().all(|(_, build, _)| policy.is_valid(
                build,
                &db,
                trees,
                &HashMap::new()
            )));
            assert!(outcome.archive.iter().all(|entry| policy.is_valid(
                &entry.build,
                &db,
                trees,
                &HashMap::new()
            )));
            assert!(outcome.builds.iter().all(|(_, build, _)| {
                policy
                    .change_counts(build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
            }));
            assert!(outcome.archive.iter().all(|entry| {
                policy
                    .change_counts(&entry.build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
            }));
            if mode == SearchMode::Alns {
                let stats = outcome.alns_stats.as_ref().expect("ALNS statistics");
                assert!(
                    stats
                        .operators
                        .iter()
                        .any(|op| op.name == "set_completion" && op.uses > 0)
                );
                assert!(
                    stats
                        .operators
                        .iter()
                        .any(|op| op.name == "attrs_gear_joint" && op.uses > 0)
                );
            }
        }

        let ev = evaluator(trees, &vocab, sets, &db);
        let base = SearchConfig {
            classes: [0, 1],
            main_skill: Some("main".to_string()),
            constraints: noop_constraints(),
            search_mode: SearchMode::Alns,
            initial_build: None,
            policy: Some(policy.clone()),
            timeout: Duration::from_secs(2),
            attribute_budget: Some(50),
            search_source: SearchSource::Hypothetical,
            ..Default::default()
        };
        let diverse = DiverseConfig {
            chain_count: 1,
            workers: 1,
            repair_interval: 1,
            ..DiverseConfig::default()
        };
        let outcome = crate::diverse::run_diverse_search(&base, &ev, &db, &diverse)
            .expect("real-gear diverse search");
        let chain = outcome.chains.first().expect("one diverse chain");
        assert!(chain.reseeds > 0, "target repair must reseed a real build");
        assert!(!outcome.discovered.is_empty());
        assert!(!outcome.compacted.is_empty());
        assert!(outcome.discovered.entries().iter().all(|entry| {
            policy.is_valid(&entry.build, &db, trees, &HashMap::new())
                && policy
                    .change_counts(&entry.build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
        }));
        assert!(outcome.compacted.entries().iter().all(|entry| {
            policy.is_valid(&entry.build, &db, trees, &HashMap::new())
                && policy
                    .change_counts(&entry.build, trees, &HashMap::new())
                    .unwrap()
                    .gear_base_changes
                    <= 1
        }));
    }

    #[test]
    fn freeze_all_policy_runs_coordinate_and_alns_without_bypass() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            masteries: gd_model::build_policy::MasteryPolicy::Fixed([0, 1]),
            skills: gd_model::build_policy::CompiledSkillPolicy {
                pins: std::collections::BTreeMap::from([(
                    "main".to_string(),
                    vec![gd_model::build_policy::SkillPinKind::Exact(0)],
                )]),
            },
            devotions: gd_model::build_policy::CompiledDevotionPolicy {
                frozen_layout: Some(Vec::new()),
                ..Default::default()
            },
            gear: gd_model::build_policy::CompiledGearPolicy {
                base: std::collections::BTreeMap::from([
                    (
                        Slot::MainHand,
                        gd_model::build_policy::CompiledSlotBase::Frozen(Some("gun".to_string())),
                    ),
                    (
                        Slot::Head,
                        gd_model::build_policy::CompiledSlotBase::Frozen(Some("helm".to_string())),
                    ),
                ]),
                ..Default::default()
            },
            components: gd_model::build_policy::CompiledAddonPolicy {
                frozen: std::collections::BTreeMap::from([
                    (Slot::MainHand, None),
                    (Slot::Head, None),
                ]),
            },
            augments: gd_model::build_policy::CompiledAddonPolicy {
                frozen: std::collections::BTreeMap::from([
                    (Slot::MainHand, None),
                    (Slot::Head, None),
                ]),
            },
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                spec.attributes,
            ),
            rotation: gd_model::build_policy::CompiledRotationPolicy::FrozenToBaseline {
                main_skill: Some("main".to_string()),
                buttons: Vec::new(),
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let ev = evaluator(trees, &vocab, sets, &db);
        assert!(policy.is_valid(&spec, ev.items, ev.trees, ev.constellations));
        let fingerprint = |build: &Build| {
            (
                build.classes,
                build.attributes,
                build.main_skill.clone(),
                build.gear.items.get(&Slot::MainHand).cloned(),
                build.gear.items.get(&Slot::Head).cloned(),
                build.gear.component.get(&Slot::MainHand).cloned(),
                build.gear.component.get(&Slot::Head).cloned(),
                build.gear.augment.get(&Slot::MainHand).cloned(),
                build.gear.augment.get(&Slot::Head).cloned(),
                format!("{:?}", build.devotions),
            )
        };
        let expected_fingerprint = fingerprint(&spec);
        for mode in [SearchMode::Coordinate, SearchMode::Alns] {
            let mut engine = SearchEngine::new(
                evaluator(trees, &vocab, sets, &db),
                SearchConfig {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    constraints: noop_constraints(),
                    search_mode: mode,
                    initial_build: Some(spec.clone()),
                    policy: Some(policy.clone()),
                    archive: Some(crate::archive::ArchiveConfig::default()),
                    timeout: Duration::from_secs(1),
                    beam_width: 4,
                    top_n: 1,
                    search_source: SearchSource::Hypothetical,
                    ..Default::default()
                },
            );
            let outcome = engine.run(&db);
            assert!(outcome.evals > 0, "{mode:?} did not execute");
            assert!(!outcome.builds.is_empty(), "{mode:?} returned no builds");
            assert!(
                !outcome.archive.is_empty(),
                "{mode:?} returned no archive entries"
            );
            for (_, build, _) in &outcome.builds {
                assert!(engine.policy_is_valid(build));
                assert_eq!(
                    fingerprint(build),
                    expected_fingerprint,
                    "{mode:?} frozen state changed"
                );
            }
            assert!(outcome.archive.iter().all(|entry| {
                engine.policy_is_valid(&entry.build)
                    && fingerprint(&entry.build) == expected_fingerprint
            }));
        }
    }

    #[test]
    fn mixed_policy_alns_rejects_real_mutations_and_keeps_outputs_legal() {
        let (vocab, trees, mut db, mut spec) = optimize_fixture();
        let boots = gear_item("boots", Slot::Feet, false);
        db.items.push(boots);
        db.by_path.insert("boots".to_string(), 2);
        db.by_slot[gd_model::items::slot_index(Slot::Feet)].push(2);
        spec.skills.points.insert("main".to_string(), 1);
        spec.gear.items.insert(Slot::Feet, "boots".to_string());
        spec.devotions.constellations = vec!["required".to_string()];
        spec.devotions.points_spent = 1;
        let constellations: &'static HashMap<String, Vec<String>> =
            Box::leak(Box::new(HashMap::from([
                ("required".to_string(), vec!["required_star".to_string()]),
                ("forbidden".to_string(), vec!["forbidden_star".to_string()]),
            ])));
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            masteries: gd_model::build_policy::MasteryPolicy::Fixed([0, 1]),
            skills: gd_model::build_policy::CompiledSkillPolicy {
                pins: [(
                    "main".to_string(),
                    vec![gd_model::build_policy::SkillPinKind::Minimum(1)],
                )]
                .into_iter()
                .collect(),
            },
            devotions: gd_model::build_policy::CompiledDevotionPolicy {
                required: ["required".to_string()].into_iter().collect(),
                forbidden: ["forbidden".to_string()].into_iter().collect(),
                ..Default::default()
            },
            gear: gd_model::build_policy::CompiledGearPolicy {
                base: [
                    (
                        Slot::Head,
                        gd_model::build_policy::CompiledSlotBase::Frozen(Some("helm".to_string())),
                    ),
                    (
                        Slot::Feet,
                        gd_model::build_policy::CompiledSlotBase::Frozen(Some("boots".to_string())),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            },
            components: gd_model::build_policy::CompiledAddonPolicy {
                frozen: [(Slot::Head, None), (Slot::Feet, None)]
                    .into_iter()
                    .collect(),
            },
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                spec.attributes,
            ),
            ..Default::default()
        };
        assert!(policy.is_valid(&spec, &db, trees, constellations));
        for seed in [17_u64, 29, 41] {
            let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
            let mut engine = SearchEngine::new(
                evaluator_with_constellations(trees, &vocab, sets, &db, constellations),
                SearchConfig {
                    classes: [0, 1],
                    main_skill: Some("main".to_string()),
                    constraints: noop_constraints(),
                    search_mode: SearchMode::Alns,
                    initial_build: Some(spec.clone()),
                    policy: Some(policy.clone()),
                    archive: Some(crate::archive::ArchiveConfig::default()),
                    timeout: Duration::from_secs(1),
                    seed,
                    search_source: SearchSource::Hypothetical,
                    ..Default::default()
                },
            );
            let outcome = engine.run(&db);
            let stats = outcome.alns_stats.as_ref().expect("ALNS stats");
            assert!(stats.candidates_generated > 0, "seed {seed} did not mutate");
            assert!(!outcome.builds.is_empty(), "seed {seed} returned no builds");
            assert!(!outcome.archive.is_empty(), "seed {seed} archive is empty");
            assert!(
                engine.policy_cache.lock().unwrap().values().any(|ok| !ok),
                "seed {seed} recorded no policy rejection"
            );
            for (_, build, _) in &outcome.builds {
                assert!(policy.is_valid(build, &db, trees, constellations));
            }
            for entry in &outcome.archive {
                assert!(policy.is_valid(&entry.build, &db, trees, constellations));
            }
        }
    }

    #[test]
    fn component_and_augment_freezes_are_independent_in_destroy_and_scan() {
        let (vocab, trees, mut db, spec) = optimize_fixture();
        let mut aug = addon("aug_dmg", vec![("ranged1h", true)]);
        aug.stats = vec![(vocab.get("offensivePhysicalMin").unwrap(), 25.0)];
        db.augments.push(aug);
        db.augment_by_path.insert("aug_dmg".to_string(), 0);
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            gear: gd_model::build_policy::CompiledGearPolicy {
                base: std::collections::BTreeMap::from([(
                    Slot::MainHand,
                    gd_model::build_policy::CompiledSlotBase::Frozen(Some("gun".to_string())),
                )]),
                ..Default::default()
            },
            components: gd_model::build_policy::CompiledAddonPolicy {
                frozen: std::collections::BTreeMap::from([(
                    Slot::MainHand,
                    Some("comp_fixed".to_string()),
                )]),
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let mut engine = SearchEngine::new(
            evaluator(trees, &vocab, sets, &db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Optimize,
                policy: Some(policy),
                timeout: Duration::from_secs(1),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let mut build = spec;
        build
            .gear
            .component
            .insert(Slot::MainHand, "comp_fixed".to_string());
        build
            .gear
            .augment
            .insert(Slot::MainHand, "aug_old".to_string());
        let removed = engine.destroy_components_augments(&mut build);
        assert_eq!(removed, 1, "only the free augment layer is destroyed");
        assert_eq!(
            build
                .gear
                .component
                .get(&Slot::MainHand)
                .map(String::as_str),
            Some("comp_fixed")
        );
        assert!(!build.gear.augment.contains_key(&Slot::MainHand));

        let (augment, component) = engine.pick_addon_best(
            Slot::MainHand,
            &[0],
            &[],
            &build,
            &std::sync::atomic::AtomicU64::new(0),
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(component.as_deref(), Some("comp_fixed"));
        assert!(augment.is_some(), "the free augment layer was scanned");
    }

    #[test]
    fn optimize_run_upgrades_addons_and_freezes_the_build() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let mut engine = optimize_engine(&vocab, trees, &db, spec.clone());
        let outcome = engine.run(&db);
        let report = outcome.optimize.as_ref().expect("optimize report");
        assert!(report.unresolved_gear.is_empty());
        // The damage component is equipped where the spec had none.
        let comp_change = report
            .changes
            .iter()
            .find(|c| c.kind == AddonKind::Component && c.slot == Slot::MainHand)
            .expect("main-hand component change");
        assert_eq!(comp_change.before, None);
        assert_eq!(comp_change.after.as_deref(), Some("comp_dmg"));
        assert!(
            report.final_dps > report.baseline_dps,
            "the component raises dps"
        );
        assert!(comp_change.final_dps > comp_change.restored_dps);
        let (_, build, _) = &outcome.builds[0];
        assert_eq!(build.gear.items, spec.gear.items, "gear is frozen");
        assert!(build.skills.points.is_empty(), "skills are frozen");
        assert_eq!(build.attributes, [0, 0, 0], "attributes are frozen");
        assert_eq!(build.devotions.stars, Vec::<String>::new());
    }

    #[test]
    fn optimize_run_reports_unresolved_spec_gear() {
        let (vocab, trees, db, mut spec) = optimize_fixture();
        spec.gear
            .items
            .insert(Slot::Chest, "no_such_item".to_string());
        let mut engine = optimize_engine(&vocab, trees, &db, spec);
        let outcome = engine.run(&db);
        let report = outcome.optimize.as_ref().expect("optimize report");
        assert_eq!(report.unresolved_gear.len(), 1);
        assert_eq!(report.unresolved_gear[0].0, Slot::Chest);
        let (_, build, _) = &outcome.builds[0];
        assert!(
            !build.gear.items.contains_key(&Slot::Chest),
            "an unresolvable slot is left unequipped"
        );
    }

    #[test]
    fn optimize_rejects_imported_non_player_gear() {
        let (vocab, trees, mut db, spec) = optimize_fixture();
        db.not_player_usable.insert("gun".to_string());
        let mut engine = optimize_engine(&vocab, trees, &db, spec);
        let outcome = engine.run(&db);
        assert!(
            outcome.builds.is_empty(),
            "invalid imported gear must not be feasible"
        );
        assert!(
            outcome.optimize.is_none(),
            "a rejected optimize run must not expose a report for the CLI to index"
        );
        let rejection = outcome
            .rejection
            .expect("invalid optimize input is rejected");
        assert!(
            rejection.contains("NonPlayerItem"),
            "rejection names the legality rule: {rejection}"
        );
    }

    #[test]
    fn optimize_rejects_policy_invalid_import_with_domain_reason() {
        let (vocab, trees, db, spec) = optimize_fixture();
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            gear: gd_model::build_policy::CompiledGearPolicy {
                base: std::collections::BTreeMap::from([(
                    Slot::Head,
                    gd_model::build_policy::CompiledSlotBase::Frozen(Some(
                        "a-different-helm".to_string(),
                    )),
                )]),
                ..Default::default()
            },
            ..Default::default()
        };
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let evaluator = evaluator(trees, &vocab, sets, &db);
        let mut engine = SearchEngine::new(
            evaluator,
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Optimize,
                initial_build: Some(spec),
                policy: Some(policy),
                timeout: Duration::from_secs(1),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&db);
        let rejection = outcome.rejection.expect("policy-invalid optimize input");
        assert!(
            rejection.contains("gear:"),
            "specific policy domain: {rejection}"
        );
        assert!(
            rejection.contains("Head"),
            "specific policy slot: {rejection}"
        );
        assert!(outcome.builds.is_empty());
    }

    #[test]
    fn optimize_allows_warning_only_imports() {
        let (vocab, trees, db, mut spec) = optimize_fixture();
        spec.main_skill = Some("missing-main-skill".to_string());
        let mut engine = optimize_engine(&vocab, trees, &db, spec);
        let outcome = engine.run(&db);
        assert!(
            outcome.rejection.is_none(),
            "a warning-only import is still evaluated"
        );
        assert!(outcome.optimize.is_some());
        assert_eq!(outcome.builds.len(), 1);
    }

    #[test]
    fn archive_gate_rejects_non_player_candidate_before_insertion() {
        let (vocab, trees, mut validator_db, _) = optimize_fixture();
        let (_, _, search_db, _) = optimize_fixture();
        validator_db.not_player_usable.insert("gun".to_string());
        validator_db.not_player_usable.insert("helm".to_string());
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let mut engine = SearchEngine::new(
            evaluator(trees, &vocab, sets, &validator_db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                timeout: Duration::from_millis(500),
                archive: Some(crate::archive::ArchiveConfig::default()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&search_db);
        let validator =
            BuildValidator::new(engine.ev.trees, engine.ev.items, engine.devotion_rules);
        assert!(
            engine.archive_gate_rejections > 0,
            "coordinate search generated an archive-eligible invalid candidate"
        );
        assert!(
            outcome
                .archive
                .iter()
                .all(|entry| validator.is_valid(&entry.build)),
            "coordinate archive contains only BuildValidator-valid builds"
        );
        assert!(
            outcome.archive.iter().all(|entry| !entry
                .build
                .gear
                .items
                .values()
                .any(|path| path == "gun")),
            "coordinate archive must not contain the non-player gun"
        );
    }

    /// The restart-gate counters attribute why finals missed the
    /// archive. Same fixture as the test above, which proves feasible
    /// validator-invalid finals occur here.
    #[test]
    fn restart_gate_rejections_attribute_failed_finals() {
        let (vocab, trees, mut validator_db, _) = optimize_fixture();
        let (_, _, search_db, _) = optimize_fixture();
        validator_db.not_player_usable.insert("gun".to_string());
        validator_db.not_player_usable.insert("helm".to_string());
        let sets: &'static HashMap<String, SetRecord> = Box::leak(Box::new(HashMap::new()));
        let mut engine = SearchEngine::new(
            evaluator(trees, &vocab, sets, &validator_db),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                timeout: Duration::from_millis(500),
                archive: Some(crate::archive::ArchiveConfig::default()),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        engine.run(&search_db);
        let gates = engine.restart_gate_rejections();
        assert!(
            gates.validator_invalid > 0,
            "validator-invalid finals are attributed: {gates:?}"
        );
        // Every final hits exactly one bucket; nothing else is counted here.
        let total = gates.constraint_infeasible + gates.validator_invalid + gates.policy_invalid;
        assert!(total >= gates.validator_invalid);
    }

    #[test]
    fn alns_diverse_warm_start_rejects_non_player_build_before_insertion() {
        let (vocab, trees, mut validator_db, spec) = optimize_fixture();
        let (_, _, search_db, _) = optimize_fixture();
        validator_db.not_player_usable.insert("gun".to_string());
        let shared =
            std::sync::Arc::new(std::sync::Mutex::new(crate::diverse::SharedArchive::new(
                crate::archive::ArchiveConfig::default(),
                32,
                0,
                32,
                None,
                1,
                None,
            )));
        let mut engine = SearchEngine::new(
            evaluator(
                trees,
                &vocab,
                Box::leak(Box::new(HashMap::new())),
                &validator_db,
            ),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                initial_build: Some(spec),
                timeout: Duration::from_millis(100),
                diverse: Some(DiverseSink {
                    chain: 0,
                    shared: shared.clone(),
                    stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    repair_interval: 0,
                    recent_window: 32,
                    bias_strength: 0.0,
                    bias_dims: None,
                    confidence_gate: false,
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&search_db);
        let validator =
            BuildValidator::new(engine.ev.trees, engine.ev.items, engine.devotion_rules);
        let archive = shared.lock().unwrap();
        assert!(outcome.alns_stats.is_some(), "the ALNS path ran");
        assert!(
            engine.archive_gate_rejections > 0,
            "ALNS warm-start generated an archive-eligible invalid candidate"
        );
        assert!(
            archive
                .archive
                .entries()
                .iter()
                .all(|entry| validator.is_valid(&entry.build)),
            "diverse warm-start archive contains only valid builds"
        );
        assert!(
            archive.archive.entries().iter().all(|entry| !entry
                .build
                .gear
                .items
                .values()
                .any(|path| path == "gun")),
            "diverse warm-start archive must not contain the non-player gun"
        );
    }

    #[test]
    fn alns_diverse_candidate_rejects_non_player_build_before_insertion() {
        let (vocab, trees, mut validator_db, mut spec) = optimize_fixture();
        let (_, _, search_db, _) = optimize_fixture();
        validator_db.not_player_usable.insert("gun".to_string());
        spec.gear.items.remove(&Slot::MainHand);
        let shared =
            std::sync::Arc::new(std::sync::Mutex::new(crate::diverse::SharedArchive::new(
                crate::archive::ArchiveConfig::default(),
                32,
                0,
                32,
                None,
                1,
                None,
            )));
        let mut engine = SearchEngine::new(
            evaluator(
                trees,
                &vocab,
                Box::leak(Box::new(HashMap::new())),
                &validator_db,
            ),
            SearchConfig {
                classes: [0, 1],
                main_skill: Some("main".to_string()),
                constraints: noop_constraints(),
                search_mode: SearchMode::Alns,
                initial_build: Some(spec),
                timeout: Duration::from_millis(100),
                diverse: Some(DiverseSink {
                    chain: 0,
                    shared: shared.clone(),
                    stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    repair_interval: 0,
                    recent_window: 32,
                    bias_strength: 0.0,
                    bias_dims: None,
                    confidence_gate: false,
                }),
                search_source: SearchSource::Hypothetical,
                ..Default::default()
            },
        );
        let outcome = engine.run(&search_db);
        let validator =
            BuildValidator::new(engine.ev.trees, engine.ev.items, engine.devotion_rules);
        let archive = shared.lock().unwrap();
        assert!(outcome.alns_stats.is_some(), "the ALNS path ran");
        assert!(
            engine.archive_gate_rejections > 0,
            "ALNS candidate path generated an archive-eligible invalid candidate"
        );
        assert!(
            archive
                .archive
                .entries()
                .iter()
                .all(|entry| validator.is_valid(&entry.build)),
            "diverse candidate archive contains only valid builds"
        );
        assert!(
            archive.archive.entries().iter().all(|entry| !entry
                .build
                .gear
                .items
                .values()
                .any(|path| path == "gun")),
            "diverse candidate archive must not contain the non-player gun"
        );
    }

    /// Live-data acceptance: import the configured spec (gear,
    /// skills, attributes, and roll seeds) and verify
    /// that every granted skill is either evaluated through the shared
    /// machinery or explicitly reported unsupported — no headline-relevant
    /// item skill is silently zero. WPS grants follow the actual filler plan
    /// and stream, including a known-zero result when no swing executes.
    #[test]
    fn owner_build_granted_skills_are_reported_not_silently_zero_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).unwrap();
        let mut vocab = gd_model::vocab::StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let spec_path = {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|p| p.parent())
                .expect("workspace root");
            root.join("fixtures/optimizer/optimize-mode-owner-spec.json")
        };
        let spec: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&spec_path).expect("owner spec exists"))
                .expect("owner spec parses");
        // Use the same complete build-spec inverse as the archive warm-start
        // path.  The owner fixture predates the optional `devotions` field,
        // so supply its empty default before parsing it; all actual selected
        // devotion stars remain in `devotion_stars`.
        let mut spec = spec;
        spec.as_object_mut()
            .expect("owner spec object")
            .entry("devotions")
            .or_insert_with(|| serde_json::json!([]));
        let mut build = crate::archive::build_from_spec_json(&spec)
            .expect("owner spec contains a complete build");
        if let Some(rolls) = spec.get("rolls").and_then(serde_json::Value::as_object) {
            for (slot, value) in rolls {
                let Some(value) = value.as_object() else {
                    continue;
                };
                let seed = |name: &str| {
                    value
                        .get(name)
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or_default() as u32
                };
                build.rolls.insert(
                    slot.clone(),
                    gd_model::build_spec::SlotRollSeeds {
                        item_seed: seed("item_seed"),
                        component_seed: seed("component_seed"),
                        augment_seed: seed("augment_seed"),
                        seed_rerolls: seed("seed_rerolls"),
                        affix_rerolls: seed("affix_rerolls"),
                    },
                );
            }
        }
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Imported,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let grants = ev.resolved_grants(&build);
        eprintln!("owner build granted skills: {}", grants.len());
        let headline = [
            "records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr",
            "records/skills/itemskills/legendary/item_lightningchain_01.dbr",
            "records/skills/itemskills/item_lightningsphere.dbr",
        ];
        for h in headline {
            assert!(
                grants.iter().any(|g| g.skill == h),
                "headline grant {h} resolved from the owner's gear"
            );
        }
        let static_reports = ev.grant_reports(
            &build,
            false,
            &gd_evaluator::procstream::ProcStreamOutcomes::none(),
        );
        assert_eq!(static_reports.len(), grants.len());
        // Every report names the record, mechanic, and expected
        // relevance, and carries an explicit state (evaluated / approximate
        // / unsupported).
        for report in &static_reports {
            assert!(!report.record.is_empty());
            assert!(!report.mechanic.is_empty());
            assert!(!report.relevance.is_empty());
            match &report.status {
                gd_model::procs::GrantStatus::Evaluated => {
                    // Evaluated classes: toggles, passives, pressables,
                    // duration buffs, low-health buffs (native-equivalent),
                    // and modeled trigger streams.
                    assert!(
                        report.proc_dps.is_some()
                            || report.mechanic.contains("toggled buff")
                            || report.mechanic.contains("permanent passive")
                            || report.mechanic.contains("pressable")
                            || report.mechanic.contains("duration buff")
                            || report.mechanic.contains("low-health"),
                        "{} evaluated without a stream: {report:?}",
                        report.record
                    );
                }
                gd_model::procs::GrantStatus::Approximate(note)
                | gd_model::procs::GrantStatus::Unsupported(note) => {
                    assert!(!note.is_empty(), "{}: note text present", report.record);
                }
            }
        }
        // Run the production rotation binder so grant reports consume the
        // same stream-derived outcomes as a session evaluation. This is
        // especially important for defensive grants: their documented
        // encounter-rate assumption is attached by the binder itself.
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let target = TargetProfile::default();
        let rotation = gd_rotation::RotationConfig::for_profile(
            gd_model::execution::ExecutionProfile::preset("practical")
                .expect("practical execution preset"),
        );
        let result = gd_rotation::evaluate_rotation_targets(
            &ev,
            &build,
            build.main_skill.as_deref(),
            &[target],
            &cfg,
            &rotation,
        )
        .into_iter()
        .next()
        .expect("rotation result");
        let filler = result
            .rotation
            .as_ref()
            .expect("rotation report")
            .filler
            .as_ref();
        let reports = &result.grants;
        let crossfire = reports
            .iter()
            .find(|g| g.record.contains("item_barrelsmithcrossfire"))
            .expect("crossfire is reported");
        match (filler, &crossfire.status) {
            (Some(stream), gd_model::procs::GrantStatus::Evaluated) => {
                assert_eq!(stream.attacks, 0, "only an empty stream is exact zero");
                assert_eq!(crossfire.proc_dps, Some(0.0));
            }
            (Some(stream), gd_model::procs::GrantStatus::Approximate(reason)) => {
                assert!(stream.attacks > 0, "approximation requires executed swings");
                assert!(reason.contains("cadence assumption"), "{reason}");
                assert!(crossfire.proc_dps.is_some_and(|dps| dps > 0.0));
            }
            (Some(stream), gd_model::procs::GrantStatus::Unsupported(reason)) => {
                assert!(
                    stream.attacks > 0,
                    "missing row is distinct from zero swings"
                );
                assert!(
                    reason.contains("no authored weapon-pool chance"),
                    "{reason}"
                );
            }
            (None, gd_model::procs::GrantStatus::Unsupported(reason)) => {
                assert!(
                    reason.contains("no default-attack filler stream"),
                    "{reason}"
                );
            }
            other => panic!("unexpected WPS confidence state: {other:?}"),
        }
        let chain = reports
            .iter()
            .find(|g| g.record.contains("item_lightningchain_01"))
            .expect("stormcage chain lightning is reported");
        assert!(
            matches!(
                &chain.status,
                gd_model::procs::GrantStatus::Approximate(reason)
                    if reason.contains("rate assumption")
            ) || matches!(&chain.status, gd_model::procs::GrantStatus::Evaluated),
            "the when-hit proc is scheduled by the binder with an explicit status: {:?}",
            chain.status
        );
        let sphere = reports
            .iter()
            .find(|g| g.record.contains("item_lightningsphere"))
            .expect("the lightning sphere proc is reported");
        assert!(
            sphere.status == gd_model::procs::GrantStatus::Evaluated && sphere.proc_dps.is_some(),
            "an on-attack proc bound by the rotation reports its DPS"
        );
        eprintln!(
            "owner build grant acceptance PASSED ({} grants)",
            reports.len()
        );
    }

    /// Evidence study for the composed-repair ALNS controller.
    #[test]
    #[ignore = "M26 evidence experiment"]
    fn m26_alns_controller_adequacy_matrix() {
        use serde_json::json;
        use std::collections::HashSet;

        use crate::alns::{KernelRepairConfig, KernelSelector};
        use crate::bench::run_kernel_alns_case;

        let (mut vocab, trees, base_db, mut baseline) = optimize_fixture();
        let damage = vocab.intern("offensivePhysicalModifier");
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let (mut db, baseline_filled) = complete_kernel_fixture(base_db, baseline);
        baseline = baseline_filled;

        let mut items = db.items;
        for &(slot, name) in &[
            (Slot::Shoulders, "study-base-Shoulders"),
            (Slot::Chest, "study-base-Chest"),
            (Slot::Hands, "study-base-Hands"),
        ] {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                baseline.gear.items.entry(slot)
            {
                entry.insert(name.to_string());
                items.push(gear_item(name, slot, false));
            }
        }
        let mut add = |path: &str, slot: Slot| {
            let mut item = gear_item(path, slot, false);
            item.stats = vec![(damage, 5.0)];
            items.push(item);
        };
        add("study-pair-head", Slot::Head);
        add("study-pair-main", Slot::MainHand);
        let mut requirement = gear_item("study-requirement-head", Slot::Head, false);
        requirement.reqs[1] = 100;
        requirement.stats = vec![(damage, 8.0)];
        items.push(requirement);
        let mut add = |path: &str, slot: Slot| {
            let mut item = gear_item(path, slot, false);
            item.stats = vec![(damage, 5.0)];
            items.push(item);
        };
        add("study-requirement-chest", Slot::Chest);
        let mut skill = gear_item("study-skill-head", Slot::Head, false);
        skill.skill_bonuses = vec![("main".to_string(), 1)];
        skill.stats = vec![(damage, 8.0)];
        items.push(skill);
        let mut add = |path: &str, slot: Slot| {
            let mut item = gear_item(path, slot, false);
            item.stats = vec![(damage, 5.0)];
            items.push(item);
        };
        add("study-skill-chest", Slot::Chest);
        for &(slot, name) in &[
            (Slot::Shoulders, "study-independent-shoulders"),
            (Slot::Ring1, "study-independent-ring"),
            (Slot::Waist, "study-independent-waist"),
        ] {
            let mut item = gear_item(name, slot, false);
            item.stats = vec![(damage, 1.0)];
            items.push(item);
        }
        let package_slots = [Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands];
        for &slot in &package_slots {
            let path = format!("study-package-{}", slot.name());
            let mut item = gear_item(&path, slot, false);
            item.set = Some("study-package".to_string());
            item.stats = vec![(damage, 3.0)];
            items.push(item);
        }
        let package_members = package_slots
            .iter()
            .map(|slot| format!("study-package-{}", slot.name()))
            .collect();
        let package_set = SetRecord {
            path: "study-package".to_string(),
            name: "Study package".to_string(),
            members: package_members,
            stats: vec![vec![], vec![], vec![], vec![(damage, 100.0)]],
            conversions: Vec::new(),
            skill_bonuses: vec![Vec::new(); 4],
            mastery_bonuses: vec![Vec::new(); 4],
            skill_modifiers: vec![Vec::new(); 4],
            granted_skills: vec![Vec::new(); 4],
            dual_wield_melee: vec![false; 4],
            dual_wield_ranged: vec![false; 4],
        };
        db = db_with(
            items,
            HashMap::from([("study-package".to_string(), package_set)]),
        );

        #[derive(Clone, Copy)]
        enum Topology {
            Pair,
        }
        impl Topology {
            fn name(self) -> &'static str {
                match self {
                    Self::Pair => "broad-portfolio",
                }
            }
        }

        let baseline_paths: HashSet<String> = baseline.gear.items.values().cloned().collect();
        let make_start = |topology: Topology, variant: usize| {
            let mut start = baseline.clone();
            if variant == 0 {
                return start;
            }
            let _ = topology;
            match variant {
                1 => {
                    start
                        .gear
                        .items
                        .insert(Slot::Shoulders, "study-independent-shoulders".to_string());
                    start
                        .gear
                        .items
                        .insert(Slot::Ring1, "study-independent-ring".to_string());
                }
                2 => {
                    start
                        .gear
                        .items
                        .insert(Slot::Waist, "study-independent-waist".to_string());
                    start
                        .gear
                        .items
                        .insert(Slot::Shoulders, "study-independent-shoulders".to_string());
                }
                _ => unreachable!("broad study has three start variants"),
            }
            start
        };
        let pool_for = |topology: Topology| {
            let mut pool = baseline_paths.clone();
            let _ = topology;
            pool.extend([
                "study-pair-head".to_string(),
                "study-pair-main".to_string(),
                "study-requirement-head".to_string(),
                "study-requirement-chest".to_string(),
                "study-skill-head".to_string(),
                "study-skill-chest".to_string(),
                "study-independent-shoulders".to_string(),
                "study-independent-ring".to_string(),
                "study-independent-waist".to_string(),
            ]);
            for &slot in &package_slots {
                pool.insert(format!("study-package-{}", slot.name()));
            }
            pool
        };

        let seeds = [17_u64, 29, 41, 73];
        let selectors = [
            (KernelSelector::Adaptive, "adaptive"),
            (KernelSelector::Uniform, "uniform"),
        ];
        let mut records = Vec::new();
        for topology in [Topology::Pair] {
            for start_variant in 0..3 {
                for &seed in &seeds {
                    for &(selector, selector_name) in &selectors {
                        let kernel = KernelRepairConfig {
                            min_free_slots: 2,
                            max_free_slots: 4,
                            min_base_changes: 2,
                            max_base_changes: 4,
                            limits: gd_constraints::SolveLimits::default(),
                            selector,
                            max_iterations: 24,
                            max_evaluator_requests: 600,
                            max_allocator_probes: 20_000,
                            max_restarts: 1,
                            witness: None,
                            study_free_slots: None,
                            study_kernel_only: false,
                            joint_actions: false,
                            joint_selector: None,
                        };
                        let mut cfg = SearchConfig {
                            classes: [0, 1],
                            main_skill: Some("main".to_string()),
                            constraints: noop_constraints(),
                            level: 100,
                            timeout: Duration::from_secs(30),
                            skill_budget: Some(1),
                            attribute_budget: Some(100),
                            item_pool: Some(pool_for(topology)),
                            search_source: SearchSource::Hypothetical,
                            ..SearchConfig::default()
                        };
                        cfg.policy = None;
                        let start = make_start(topology, start_variant);
                        let initial_family = if start_variant == 0 {
                            "baseline"
                        } else {
                            "independent"
                        };
                        let ev = evaluator(trees, &vocab, &db.sets, &db);
                        let (outcome, telemetry) = run_kernel_alns_case(
                            ev, &db, cfg, start, kernel,
                        )
                        .unwrap_or_else(|error| panic!("{} seed {seed}: {error}", topology.name()));
                        let stats = outcome
                            .alns_stats
                            .as_ref()
                            .and_then(|stats| stats.kernel_repairs.as_ref())
                            .expect("kernel study stats");
                        let status: BTreeMap<String, u64> = stats
                            .statuses
                            .iter()
                            .map(|(name, count)| (format!("{name:?}"), *count))
                            .collect();
                        let operators: Vec<_> = outcome
                            .alns_stats
                            .as_ref()
                            .unwrap()
                            .operators
                            .iter()
                            .map(|op| {
                                json!({
                                    "name": op.name,
                                    "kind": op.kind.name(),
                                    "uses": op.uses,
                                    "improved": op.improved,
                                    "new_best": op.new_best,
                                    "accepted": op.accepted,
                                    "evaluated": op.evals,
                                    "runtime_ms": op.runtime.as_secs_f64() * 1000.0,
                                    "trap_uses": op.trap_uses,
                                    "trap_closes": op.trap_closes,
                                })
                            })
                            .collect();
                        let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
                        let record = json!({
                            "case": topology.name(),
                            "seed": seed,
                            "selector": selector_name,
                            "start_variant": start_variant,
                            "initial_family": initial_family,
                            "final_family": outcome.builds.first().map_or("none", |(_, build, _)| {
                                if build
                                    .gear
                                    .items
                                    .values()
                                    .any(|path| path.starts_with("study-package-"))
                                {
                                    "package"
                                } else if build
                                    .gear
                                    .items
                                    .values()
                                    .any(|path| path == "study-requirement-head")
                                {
                                    "requirement"
                                } else if build
                                    .gear
                                    .items
                                    .values()
                                    .any(|path| path == "study-skill-head")
                                {
                                    "skill"
                                } else if build
                                    .gear
                                    .items
                                    .values()
                                    .any(|path| path == "study-pair-head")
                                {
                                    "pair"
                                } else {
                                    "independent"
                                }
                            }),
                            "initial": { "hash": stats.initial_hash, "score": stats.initial_score },
                            "final": { "hash": stats.final_hash, "score": stats.final_score },
                            "best": { "hash": stats.best_hash, "score": stats.best_score },
                            "frontier_cells": stats.frontier_cells,
                            "frontier_hashes": stats.frontier_hashes,
                            "first_cross": stats.first_cross_event,
                            "chain_best_events": stats.chain_best_events.iter().map(|(iteration, elapsed, score)| json!({
                                "iteration": iteration, "elapsed_ms": ms(*elapsed), "score": score
                            })).collect::<Vec<_>>(),
                            "iterations": outcome.alns_stats.as_ref().unwrap().iterations,
                            "accepted": outcome.alns_stats.as_ref().unwrap().accepted,
                            "rejected": outcome.alns_stats.as_ref().unwrap().rejected,
                            "distinct_legal_repaired": stats.unique_repaired,
                            "duplicate_repaired": stats.duplicate_repaired,
                            "repaired": stats.repaired,
                            "evaluated": stats.evaluated,
                            "improving": stats.improving,
                            "new_best": stats.new_best,
                            "archive_insertions": stats.archive_insertions,
                            "statuses": status,
                            "requested_free_slot_signatures": stats.requested_free_slot_signatures,
                            "changed_slot_signatures": stats.changed_slot_signatures,
                            "stage_traces": stats.stage_traces,
                            "destroy_repair_attempts": stats.destroy_repair_attempts,
                            "operators": operators,
                            "timing_ms": {
                                "total": ms(outcome.elapsed),
                                "exclusive_top_level": {
                                    "mutation": ms(stats.mutation_wall_time),
                                    "composed_repair": ms(stats.kernel_wall_time),
                                    "finalization": ms(stats.finalization_wall_time),
                                    "cheap_gates": ms(stats.cheap_gate_wall_time),
                                    "final_evaluation": ms(stats.evaluator_wall_time),
                                    "archive": ms(stats.archive_wall_time),
                                    "controller": ms(stats.controller_wall_time),
                                },
                                "composed_repair_nested": {
                                    "backend": ms(stats.backend_wall_time),
                                    "specialized_stages": ms(stats.specialized_wall_time),
                                    "hash": ms(stats.hash_wall_time),
                                },
                            },
                            "work_by_stage": {
                                "kernel": stats.kernel_work,
                                "specialized_nested": stats.specialized_repair_work,
                                "finalization": stats.finalization_work,
                                "final_evaluation": stats.final_evaluation_work,
                            },
                            "work": stats.work,
                            "outcome_work": outcome.work,
                            "telemetry": telemetry,
                        });
                        println!(
                            "M26_ALNS_RESULT {}",
                            serde_json::to_string(&record).unwrap()
                        );
                        records.push(record);
                    }
                }
            }
        }
        assert_eq!(records.len(), 24);
        let evidence_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/gdmm/tests/m26-alns-broad-matrix");
        std::fs::create_dir_all(&evidence_dir).expect("create broad matrix evidence directory");
        std::fs::write(
            evidence_dir.join("results.json"),
            serde_json::to_vec_pretty(&records).expect("serialize broad matrix results"),
        )
        .expect("write broad matrix results");
        let all_front: HashSet<u64> = records
            .iter()
            .flat_map(|record| {
                record["frontier_hashes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|value| value.as_u64())
            })
            .collect();
        let pooled_best = records
            .iter()
            .filter_map(|record| record["best"]["score"].as_f64())
            .fold(f64::NEG_INFINITY, f64::max);
        let mut by_start = serde_json::Map::new();
        for variant in 0..3 {
            let rows: Vec<_> = records
                .iter()
                .filter(|record| record["start_variant"].as_u64() == Some(variant))
                .collect();
            let variant_front: HashSet<u64> = rows
                .iter()
                .flat_map(|record| {
                    record["frontier_hashes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|value| value.as_u64())
                })
                .collect();
            let intersection = variant_front.intersection(&all_front).count() as f64;
            let union = variant_front.union(&all_front).count() as f64;
            let best = rows
                .iter()
                .filter_map(|record| record["best"]["score"].as_f64())
                .fold(f64::NEG_INFINITY, f64::max);
            let escapes = rows
                .iter()
                .filter(|record| record["initial_family"] != record["final_family"])
                .count();
            by_start.insert(
                format!("{variant}"),
                json!({
                    "runs": rows.len(),
                    "frontier_jaccard_to_pooled": if union == 0.0 { 1.0 } else { intersection / union },
                    "best_score": best,
                    "pooled_best_gap": if pooled_best.is_finite() && pooled_best != 0.0 { (pooled_best - best) / pooled_best } else { 0.0 },
                    "structural_family_escapes": escapes,
                }),
            );
        }
        std::fs::write(
            evidence_dir.join("summary.json"),
            serde_json::to_vec_pretty(&json!({
                "runs": records.len(),
                "portfolio": "existing destroy/repair operators plus kernel_gear",
                "scope": {"min_free_slots": 2, "max_free_slots": 4, "min_base_changes": 2, "max_base_changes": 4},
                "selectors": ["adaptive", "uniform"],
                "seeds": seeds,
                "seed_sensitivity": by_start,
            }))
            .expect("serialize broad matrix summary"),
        )
        .expect("write broad matrix summary");
    }
}
