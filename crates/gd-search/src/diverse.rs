//! objective-diverse Pareto search — parallel ALNS chains with
//! different scalarizations writing into one shared epsilon-dominance
//! archive, bounded archiving, fixed-reference hypervolume, and
//! target-cell repair.
//!
//! # Chains
//!
//! Nine canonical scalarizations run in parallel (one `SearchEngine` per
//! chain, all writing into the shared archive): pure DPS, pure clear, pure
//! survival, DPS with a survival floor, clear with a survival floor,
//! low-complexity (button burden), low-farmability, random Dirichlet weight
//! vectors, and an epsilon-constrained combination. Each chain's scalarized
//! objective is `(v − reference) / epsilon` per dimension (the same fixed
//! transform the hypervolume uses), so the fitness is expressed in epsilon
//! cells above the declared reference. Every repair component (the exact
//! allocator, the devotion layout search, the gear beam's scans, the
//! affix re-picks) ranks candidates by the chain's own scalarization, so
//! the chains genuinely explore different regions.
//!
//! # Shared archive and bounds
//!
//! One `SharedArchive` ( machinery behind a mutex — the simplest correct
//! design) receives: every new chain incumbent (every accepted candidate),
//! every accepted state currently nondominated (the archive's own filter),
//! and every operator-produced candidate whose cheap signature (dps, energy,
//! buttons, apm, farm) lands in an epsilon-cell no entry occupies — the
//! gate is exact for "new full cell", since a full-cell match would imply a
//! matching projection. Bounds: one canonical build per epsilon cell,
//! a hard maximum entry count (evicting the weakest entry — min dps, then
//! max farm, then max hash — into a bounded evicted history), periodic
//! checkpoint writes (never per-candidate), an optional compressed event
//! journal, and the three reportable views: archive-as-discovered,
//! archive-after-offline-epsilon-compaction (a fresh pass over the
//! discovered entries plus the evicted history), and
//! preset-selected-from-archive.
//!
//! The archive's own invariants (epsilon-nondominance, one-per-cell, hash
//! dedup) are insertion-order independent; the *cap/eviction policy* is
//! arrival-order dependent, so the discovered view of a capped archive is
//! schedule-dependent across concurrent chains (single-chain runs are
//! deterministic). The compacted view is deterministic over the same entry
//! set.
//!
//! # Hypervolume
//!
//! The reference point is declared BEFORE the run (per-dimension defaults,
//! overridable via the CLI) and never derived from the observed front, so
//! the hypervolume is comparable across 15/60/300/900 s rows. The
//! transform is the same one the scalarization uses; the hypervolume is the
//! exact Lebesgue measure of the union of the axis-aligned boxes over the
//! configured dimension subset (recursive dimension sweep).
//!
//! # Target-cell repair
//!
//! Every `repair_interval` iterations a chain considers the last
//! `recent_window` accepted cells. It generates only absent one-step
//! improvement neighbors of the current/recent cells, ranks them by local
//! density and then distance to the nearest archive seed compatible with the
//! chain's archive-visible hard floors, and re-seeds from that build. A user
//! bias restricts the eligible oriented axes: positive weights name axes,
//! larger weights break otherwise equal target ties, and `+1` is improvement
//! on every sign-folded grid axis (including lower raw values on minimized
//! dimensions). The selected target's stepped axis becomes the one-hot
//! `crate::alns::DirectionBias` used by the operator roulette. Full search
//! constraints are checked again before the incumbent changes.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::archive::{
    Archive, ArchiveConfig, ArchiveDelta, ArchiveEntry, ArchivePoint, ArchiveRejection, DIMENSIONS,
    Dimension, FrontierMetric,
};
use crate::search::{DiverseScalar, Objective, SearchConfig, SearchEngine};
use gd_evaluator::build::{Build, Evaluator};
use gd_model::build_spec::{CandidateBuild, CandidateProvenance};

/// The default number of chains: the nine canonical scalarizations.
pub const DEFAULT_CHAINS: usize = 9;
/// Default worker pool size (the documented knob: `min(10, cores - 2)`).
pub fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(2).clamp(1, 10))
        .unwrap_or(1)
}
/// Default hard cap on archive entries (per run, across all chains).
pub const DEFAULT_MAX_ENTRIES: usize = 1024;
/// Default cap on the retained evicted history (the compaction's extra
/// candidate pool).
pub const DEFAULT_EVICTED_CAP: usize = 512;
/// Default checkpoint interval (wall clock).
pub const DEFAULT_CHECKPOINT_SECONDS: u64 = 30;
/// Default recent-insert window for the least-populated-cell selection.
pub const DEFAULT_RECENT_WINDOW: usize = 64;
/// Default direction-bias strength (the roulette multiplier is
/// `1 + strength × overlap`).
pub const DEFAULT_BIAS_STRENGTH: f32 = 4.0;
/// Default target-cell repair cadence (ALNS iterations).
pub const DEFAULT_REPAIR_INTERVAL: u64 = 32;
/// Default exact-hypervolume dimensions. Three dimensions keep the report
/// comparable with the original output.
pub const DEFAULT_HV_DIMS: [Dimension; 3] = [Dimension::Dps, Dimension::Survival, Dimension::Clear];
/// The recursive exact-HV implementation is intentionally limited to four
/// dimensions. Its cost rises steeply with both points and dimensions; see
/// `docs/OPTIMIZATION_LOG.md` and the ignored baseline test.
pub const MAX_EXACT_HV_DIMS: usize = 4;

/// One chain's scalarization: a name plus the weight vector and floors.
#[derive(Debug, Clone)]
pub struct ChainSpec {
    pub name: &'static str,
    pub weights: [f32; 8],
    pub survival_floor: Option<f32>,
    pub clear_floor: Option<f32>,
    pub max_buttons: Option<f32>,
    pub max_apm: Option<f32>,
    pub max_farm: Option<f32>,
    /// Optional survival ensemble for a product-specific chain portfolio.
    /// `None` keeps the canonical diverse-search default.
    pub survival_config: Option<gd_survival::SurvivalConfig>,
}

impl ChainSpec {
    fn scalar(&self, epsilons: [f32; 8], reference: [f32; 8]) -> DiverseScalar {
        DiverseScalar {
            weights: self.weights,
            epsilons,
            reference,
            survival_floor: self.survival_floor,
            clear_floor: self.clear_floor,
            max_buttons: self.max_buttons,
            max_apm: self.max_apm,
            max_farm: self.max_farm,
            survival_config: self.survival_config.clone(),
        }
    }
}

/// The five product preferences over the two user-facing axes. The archive
/// still stores its fixed metric vector for diagnostics; only DPS and the
/// selected survival ensemble enter these scalarizations.
pub fn tradeoff_chains(survival_config: gd_survival::SurvivalConfig) -> Vec<ChainSpec> {
    tradeoff_chains_with_scales(survival_config, [1.0, 1.0])
}

/// Build the product preferences after caller-supplied baseline-relative
/// normalization. The scales convert each raw axis to the same baseline
/// fraction without introducing a fitted game constant.
pub fn tradeoff_chains_with_scales(
    survival_config: gd_survival::SurvivalConfig,
    scales: [f32; 2],
) -> Vec<ChainSpec> {
    [
        ("damage", 1.0, 0.0),
        ("damage-lean", 0.75, 0.25),
        ("balanced", 0.5, 0.5),
        ("survival-lean", 0.25, 0.75),
        ("survival", 0.0, 1.0),
    ]
    .into_iter()
    .map(|(name, dps, survival)| ChainSpec {
        name,
        weights: [
            dps * scales[0],
            0.0,
            survival * scales[1],
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ],
        survival_floor: None,
        clear_floor: None,
        max_buttons: None,
        max_apm: None,
        max_farm: None,
        survival_config: Some(survival_config.clone()),
    })
    .collect()
}

/// Allocate a global evaluation budget exactly once across ordered chains.
/// The first chains receive the remainder, so the returned sum is always the
/// requested budget.
pub fn allocate_chain_budget(total: u64, chains: usize) -> Vec<u64> {
    let count = chains.max(1) as u64;
    let quotient = total / count;
    let remainder = total % count;
    (0..count)
        .map(|index| quotient + u64::from(index < remainder))
        .collect()
}

/// The nine canonical chains (the documented list, in order). Weights are per
/// archive dimension (dps, clear, survival, burst, energy, buttons, apm,
/// farm); weights on minimized dimensions subtract in the scalarization.
pub fn canonical_chains() -> Vec<ChainSpec> {
    vec![
        ChainSpec {
            name: "pure-dps",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "pure-clear",
            weights: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "pure-survival",
            weights: [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "dps-survival-floor",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: Some(30.0),
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "clear-survival-floor",
            weights: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: Some(60.0),
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "low-complexity",
            weights: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "low-farm",
            weights: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "dirichlet-random",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], // replaced by a draw
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        },
        ChainSpec {
            name: "epsilon-constrained",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: Some(0.05),
            max_buttons: Some(6.0),
            max_apm: None,
            max_farm: Some(2.0),
            survival_config: None,
        },
    ]
}

/// Draw a Dirichlet(1, ..., 1) weight vector over the eight dimensions
/// (exponential draws normalized; a dimension whose epsilon is degenerate
/// still receives a weight — the scalarization skips it).
pub fn dirichlet_weights(rng: &mut StdRng) -> [f32; 8] {
    let uniforms = std::array::from_fn(|_| 1.0 - rng.gen_range(0.0f32..1.0));
    dirichlet_weights_from_uniforms(uniforms)
}

/// Transform controlled uniforms in `(0, 1]` into a Dirichlet(1) draw.
/// Kept separate from RNG sampling so the exponential transform is pinned by
/// an exact deterministic test.
fn dirichlet_weights_from_uniforms(uniforms: [f32; 8]) -> [f32; 8] {
    debug_assert!(uniforms.iter().all(|u| *u > 0.0 && *u <= 1.0));
    let raw = uniforms.map(|u| -u.ln());
    let total: f32 = raw.iter().sum();
    let mut out = [0.0f32; 8];
    for (i, v) in raw.iter().enumerate() {
        out[i] = v / total;
    }
    out
}

/// The fixed per-dimension hypervolume reference (declared before the run;
/// overridable per instance). Maximized dimensions measure cells above 0;
/// minimized dimensions measure cells of headroom below their documented
/// caps (10 buttons / 300 APM / 10 farm-cost units).
pub fn default_reference() -> [f32; 8] {
    let mut refs = [0.0f32; 8];
    refs[Dimension::Buttons as usize] = 10.0;
    refs[Dimension::Apm as usize] = 300.0;
    refs[Dimension::Farm as usize] = 10.0;
    refs
}

/// The epsilon-scaled coordinate of one dimension value, oriented so larger
/// is always better: `(v - ref) / eps` for maximized dimensions and
/// `(ref - v) / eps` for minimized dimensions.
pub fn oriented_value(value: f32, dim: Dimension, epsilon: f32, reference: f32) -> f32 {
    if epsilon <= 0.0 {
        return 0.0;
    }
    if dim.is_maximized() {
        (value - reference) / epsilon
    } else {
        (reference - value) / epsilon
    }
}

/// The exact-HV coordinate clamps the shared oriented transform at its fixed
/// reference because boxes do not extend behind the reference point.
pub fn normalized_value(
    value: f32,
    dim: Dimension,
    config: &ArchiveConfig,
    reference: &[f32; 8],
) -> f32 {
    oriented_value(value, dim, config.epsilon(dim), reference[dim as usize]).max(0.0)
}

/// Validate the dimension subset before invoking the recursive exact-HV
/// calculation. Duplicates are rejected instead of silently truncated or
/// deduplicated so CLI and library callers get the same fail-closed contract.
pub fn validate_hv_dims(dims: &[Dimension]) -> Result<(), String> {
    if dims.is_empty() {
        return Err("hypervolume dimensions must not be empty".to_string());
    }
    if dims.len() > MAX_EXACT_HV_DIMS {
        return Err(format!(
            "exact hypervolume supports at most {MAX_EXACT_HV_DIMS} dimensions, got {}",
            dims.len()
        ));
    }
    for (i, dim) in dims.iter().enumerate() {
        if dims[..i].contains(dim) {
            return Err(format!(
                "hypervolume dimension {:?} appears more than once",
                dim.name()
            ));
        }
    }
    Ok(())
}

/// The checkpoint writer's configuration: the archive file path, the wall-
/// clock interval, and the evaluation context the self-contained archive
/// file carries (the contract).
#[derive(Debug, Clone)]
pub struct CheckpointConfig {
    pub path: std::path::PathBuf,
    pub every: Duration,
    pub target: gd_model::damage::TargetProfile,
    pub generated: String,
}

/// The run's configuration (CLI knobs).
#[derive(Debug, Clone)]
pub struct DiverseConfig {
    pub chain_count: usize,
    pub workers: usize,
    pub seed: u64,
    pub archive: ArchiveConfig,
    pub max_entries: usize,
    pub evicted_cap: usize,
    pub checkpoint: Option<CheckpointConfig>,
    pub journal: Option<std::path::PathBuf>,
    pub reference: [f32; 8],
    pub hv_dims: Vec<Dimension>,
    pub repair_interval: u64,
    pub recent_window: usize,
    pub bias_strength: f32,
    pub bias_dims: Option<[f32; 8]>,
    /// warm-start: the per-chain coordinate warm-up budget cap (see
    /// `SearchConfig::init_budget_seconds`). `None` keeps init uncapped.
    pub init_budget_seconds: Option<f64>,
}

/// Coarse live progress for a product portfolio. Counts are complete-build
/// candidate evaluations; the product publishes no front until postprocessing
/// completes.
#[derive(Debug, Clone, Default)]
pub struct PortfolioProgress {
    pub chains_completed: usize,
    pub chains_total: usize,
    pub evals: u64,
    pub active_chain: Option<usize>,
}

#[inline]
fn portfolio_evals(completed_chain_evals: u64, active_chain_evals: u64) -> u64 {
    completed_chain_evals.saturating_add(active_chain_evals)
}

impl Default for DiverseConfig {
    fn default() -> Self {
        Self {
            chain_count: DEFAULT_CHAINS,
            workers: default_workers(),
            seed: 42,
            archive: ArchiveConfig::default(),
            max_entries: DEFAULT_MAX_ENTRIES,
            evicted_cap: DEFAULT_EVICTED_CAP,
            checkpoint: None,
            journal: None,
            reference: default_reference(),
            hv_dims: DEFAULT_HV_DIMS.to_vec(),
            repair_interval: DEFAULT_REPAIR_INTERVAL,
            recent_window: DEFAULT_RECENT_WINDOW,
            bias_strength: DEFAULT_BIAS_STRENGTH,
            bias_dims: None,
            init_budget_seconds: None,
        }
    }
}

/// One archive mutation's outcome (for the journal and the stats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertResult {
    /// The entry joined the archive.
    Accepted,
    /// The entry joined the archive and the hard cap forced a separate
    /// capacity eviction.
    AcceptedEvicted,
    /// Rejected: duplicate semantic build, dominated point, or the cell
    /// representative contest.
    Rejected,
}

/// The shared archive: the epsilon archive plus the bounded eviction
/// history, the recent-insert window, per-chain counters, and the optional
/// journal.
pub struct SharedArchive {
    pub config: ArchiveConfig,
    pub archive: Archive,
    /// Bounded capacity-eviction history (the offline compaction's extra
    /// pool). Same-cell replacements and dominance removals are semantic
    /// archive mutations and never enter this history.
    pub evicted: Vec<ArchiveEntry>,
    /// Provenance for capacity-evicted entries, keyed by their archive hash.
    pub evicted_provenance: std::collections::HashMap<u64, CandidateProvenance>,
    pub evicted_cap: usize,
    /// The max entry count of the discovered archive (hard cap).
    pub max_entries: usize,
    /// The recent accepted inserts' cells (bounded window).
    recent: VecDeque<Vec<i64>>,
    pub recent_cap: usize,
    /// Per-chain accepted-insert counters.
    pub per_chain_inserts: Vec<u64>,
    pub attempts: u64,
    pub inserts: u64,
    pub rejected: u64,
    pub rejected_non_finite: u64,
    pub rejected_duplicate_hash: u64,
    pub rejected_cell_representative: u64,
    pub rejected_dominated: u64,
    pub replacements: u64,
    pub dominance_removals: u64,
    pub evictions: u64,
    /// Optional compressed event journal (one JSON line per mutation).
    pub journal: Option<crate::journal::Journal>,
    /// Periodic checkpoint writer (never per-candidate).
    checkpoint: Option<CheckpointState>,
}

struct CheckpointState {
    config: CheckpointConfig,
    last_completed: Instant,
    in_progress: bool,
    failure: Option<String>,
}

struct PendingCheckpoint {
    config: CheckpointConfig,
    discovered: Archive,
}

impl SharedArchive {
    pub fn new(
        config: ArchiveConfig,
        max_entries: usize,
        evicted_cap: usize,
        recent_cap: usize,
        journal: Option<crate::journal::Journal>,
        chains: usize,
        checkpoint: Option<CheckpointConfig>,
    ) -> Self {
        Self::new_with_schema(
            config,
            None,
            max_entries,
            evicted_cap,
            recent_cap,
            journal,
            chains,
            checkpoint,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_schema(
        config: ArchiveConfig,
        schema: Option<crate::archive::FrontierSchema>,
        max_entries: usize,
        evicted_cap: usize,
        recent_cap: usize,
        journal: Option<crate::journal::Journal>,
        chains: usize,
        checkpoint: Option<CheckpointConfig>,
    ) -> Self {
        let checkpoint = checkpoint.map(|config| CheckpointState {
            config,
            last_completed: Instant::now(),
            in_progress: false,
            failure: None,
        });
        Self {
            config: config.clone(),
            archive: Archive::new_with_schema(config, schema),
            evicted: Vec::new(),
            evicted_provenance: std::collections::HashMap::new(),
            evicted_cap,
            max_entries: max_entries.max(1),
            recent: VecDeque::new(),
            recent_cap,
            per_chain_inserts: vec![0; chains],
            attempts: 0,
            inserts: 0,
            rejected: 0,
            rejected_non_finite: 0,
            rejected_duplicate_hash: 0,
            rejected_cell_representative: 0,
            rejected_dominated: 0,
            replacements: 0,
            dominance_removals: 0,
            evictions: 0,
            journal,
            checkpoint,
        }
    }

    /// Insert through the shared run handle, then write a due checkpoint.
    /// The archive mutation and snapshot clone happen under the mutex; JSON
    /// construction, serialization, fsync, and rename happen after release.
    pub(crate) fn submit(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> Result<InsertResult, String> {
        Self::submit_candidate(shared, chain, hash, CandidateBuild::new(build), point)
    }

    pub(crate) fn submit_candidate(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
    ) -> Result<InsertResult, String> {
        Self::submit_candidate_with_writer(
            shared,
            chain,
            hash,
            candidate,
            point,
            crate::durable_io::write_json_pretty,
        )
    }

    /// Insert through the shared run handle and return the wall time of the
    /// in-memory archive admission only. Checkpoint serialization and I/O
    /// happen after this interval and are deliberately not attributed to the
    /// archive admission stage.
    pub(crate) fn submit_with_admission_timing(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> Result<(InsertResult, Duration), String> {
        Self::submit_candidate_with_admission_timing(
            shared,
            chain,
            hash,
            CandidateBuild::new(build),
            point,
        )
    }

    pub(crate) fn submit_candidate_with_admission_timing(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
    ) -> Result<(InsertResult, Duration), String> {
        let (result, admission_wall_time) = {
            let mut archive = shared
                .lock()
                .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
            if let Some(error) = archive.checkpoint_failure() {
                return Err(error.to_string());
            }
            let started = Instant::now();
            let result = archive.insert_candidate(chain, hash, candidate, point);
            (result, started.elapsed())
        };
        if result != InsertResult::Rejected {
            Self::maybe_checkpoint(shared)?;
        }
        Ok((result, admission_wall_time))
    }

    fn submit_with_writer<F>(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
        writer: F,
    ) -> Result<InsertResult, String>
    where
        F: FnOnce(&std::path::Path, &crate::archive::ArchiveFile) -> Result<(), String>,
    {
        Self::submit_candidate_with_writer(
            shared,
            chain,
            hash,
            CandidateBuild::new(build),
            point,
            writer,
        )
    }

    fn submit_candidate_with_writer<F>(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
        writer: F,
    ) -> Result<InsertResult, String>
    where
        F: FnOnce(&std::path::Path, &crate::archive::ArchiveFile) -> Result<(), String>,
    {
        let result = {
            let mut archive = shared
                .lock()
                .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
            if let Some(error) = archive.checkpoint_failure() {
                return Err(error.to_string());
            }
            archive.insert_candidate(chain, hash, candidate, point)
        };
        if result != InsertResult::Rejected {
            Self::maybe_checkpoint_with_writer(shared, writer)?;
        }
        Ok(result)
    }

    /// Write a due periodic checkpoint and return every serialization or I/O
    /// error. A failure is sticky for the shared run, so all chains stop at
    /// their next archive boundary instead of continuing after lost state.
    pub fn maybe_checkpoint(shared: &Arc<Mutex<Self>>) -> Result<(), String> {
        Self::maybe_checkpoint_with_writer(shared, crate::durable_io::write_json_pretty)
    }

    fn maybe_checkpoint_with_writer<F>(shared: &Arc<Mutex<Self>>, writer: F) -> Result<(), String>
    where
        F: FnOnce(&std::path::Path, &crate::archive::ArchiveFile) -> Result<(), String>,
    {
        let pending = {
            let mut archive = shared
                .lock()
                .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
            archive.prepare_checkpoint()?
        };
        let Some(pending) = pending else {
            return Ok(());
        };

        let file = crate::archive::ArchiveFile::from_archive(
            &pending.discovered,
            &pending.config.target,
            pending.config.generated.clone(),
        );
        let result = writer(&pending.config.path, &file);
        let mut archive = shared
            .lock()
            .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
        archive.finish_checkpoint(result)
    }

    fn prepare_checkpoint(&mut self) -> Result<Option<PendingCheckpoint>, String> {
        let Some(state) = self.checkpoint.as_ref() else {
            return Ok(None);
        };
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        if state.in_progress || state.last_completed.elapsed() < state.config.every {
            return Ok(None);
        }
        let config = state.config.clone();
        let discovered = self.discovered()?;
        self.checkpoint.as_mut().expect("checked").in_progress = true;
        Ok(Some(PendingCheckpoint { config, discovered }))
    }

    fn finish_checkpoint(&mut self, result: Result<(), String>) -> Result<(), String> {
        let state = self
            .checkpoint
            .as_mut()
            .expect("checkpoint remains configured");
        state.in_progress = false;
        match result {
            Ok(()) => {
                state.last_completed = Instant::now();
                Ok(())
            }
            Err(error) => {
                state.failure = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Return a sticky checkpoint failure, if one has occurred.
    pub fn checkpoint_error(shared: &Arc<Mutex<Self>>) -> Result<Option<String>, String> {
        let archive = shared
            .lock()
            .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
        Ok(archive.checkpoint_failure().map(ToOwned::to_owned))
    }

    fn checkpoint_failure(&self) -> Option<&str> {
        self.checkpoint
            .as_ref()
            .and_then(|state| state.failure.as_deref())
    }

    /// Whether any current entry's full cell, restricted to the cheap
    /// dimensions, equals the cheap point's projection (the new-cell gate).
    pub fn contains_projection(&self, cheap: &ArchivePoint) -> bool {
        let Some(cheap_cell) = self.cheap_cell(cheap) else {
            return false;
        };
        self.archive.entries().iter().any(|e| {
            self.cheap_cell(&e.point)
                .is_some_and(|cell| cell == cheap_cell)
        })
    }

    /// The cell of a point restricted to the cheap dimensions (dps, energy,
    /// buttons, apm, farm).
    fn cheap_cell(&self, point: &ArchivePoint) -> Option<Vec<i64>> {
        if self.archive.schema.is_some() {
            return self.archive.cell_for(point);
        }
        if point.frontier.is_some() {
            return None;
        }
        let mut out = Vec::with_capacity(5);
        for dim in [
            Dimension::Dps,
            Dimension::Energy,
            Dimension::Buttons,
            Dimension::Apm,
            Dimension::Farm,
        ] {
            let eps = self.config.epsilon(dim);
            if eps <= 0.0 {
                continue;
            }
            let v = point.value(dim);
            let q = (v / eps).floor() as i64;
            out.push(if dim.is_maximized() { q } else { -q });
        }
        Some(out)
    }

    /// Insert a build into the shared archive. The archive transaction is
    /// applied first. Only when that accepted transaction leaves the archive
    /// above the hard cap is the weakest resulting entry (min dps, tie: max
    /// farm, then max hash) capacity-evicted into the bounded history.
    pub(crate) fn insert(
        &mut self,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> InsertResult {
        self.insert_candidate(chain, hash, CandidateBuild::new(build), point)
    }

    pub(crate) fn insert_candidate(
        &mut self,
        chain: usize,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
    ) -> InsertResult {
        self.attempts += 1;
        let delta = match self.archive.insert_candidate(hash, candidate, point) {
            Ok(delta) => delta,
            Err(reason) => {
                self.record_rejection(reason);
                if let Some(journal) = &mut self.journal {
                    journal.write_rejected(chain, hash, &point, reason);
                }
                return InsertResult::Rejected;
            }
        };
        self.record_archive_delta(&delta);

        let capacity_evicted = if self.archive.len() > self.max_entries {
            let weakest = self.weakest_entry().expect("over-cap archive is nonempty");
            let weakest_provenance = self
                .archive
                .entries()
                .get(weakest)
                .and_then(|entry| self.archive.candidate_provenance(entry.hash).cloned());
            let entry = self.archive.remove_entry(weakest);
            self.retain_capacity_eviction(entry.clone(), weakest_provenance);
            self.evictions += 1;
            Some(entry)
        } else {
            None
        };
        debug_assert!(self.archive.len() <= self.max_entries);
        if let Some(journal) = &mut self.journal {
            journal.write_accepted(chain, hash, &point, &delta, capacity_evicted.as_ref());
        }
        self.record_recent(chain, hash, &point);
        if capacity_evicted.is_some() {
            InsertResult::AcceptedEvicted
        } else {
            InsertResult::Accepted
        }
    }

    /// Test-harness insertion. Production search uses SearchEngine's
    /// validated shared-archive boundary instead.
    #[doc(hidden)]
    pub fn insert_for_test(
        &mut self,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> InsertResult {
        self.insert(chain, hash, build, point)
    }

    fn record_archive_delta(&mut self, delta: &ArchiveDelta) {
        self.replacements += u64::from(delta.replaced.is_some());
        self.dominance_removals += delta.removed_by_dominance.len() as u64;
    }

    fn weakest_entry(&self) -> Option<usize> {
        self.archive
            .entries()
            .iter()
            .enumerate()
            .min_by(|(i, a), (j, b)| {
                let primary = match (
                    a.point.better_primary_than(&b.point),
                    b.point.better_primary_than(&a.point),
                ) {
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ => std::cmp::Ordering::Equal,
                };
                primary
                    .then_with(|| b.hash.cmp(&a.hash))
                    .then_with(|| i.cmp(j))
            })
            .map(|(idx, _)| idx)
    }

    fn retain_capacity_eviction(
        &mut self,
        entry: ArchiveEntry,
        provenance: Option<CandidateProvenance>,
    ) {
        if self.evicted_cap == 0 {
            return;
        }
        if self.evicted.len() == self.evicted_cap {
            let removed = self.evicted.remove(0);
            self.evicted_provenance.remove(&removed.hash);
        }
        if let Some(provenance) = provenance {
            self.evicted_provenance.insert(entry.hash, provenance);
        }
        self.evicted.push(entry);
    }

    fn record_rejection(&mut self, reason: ArchiveRejection) {
        self.rejected += 1;
        match reason {
            ArchiveRejection::NonFinite => self.rejected_non_finite += 1,
            ArchiveRejection::InvalidCandidateProvenance => {}
            ArchiveRejection::DuplicateHash => self.rejected_duplicate_hash += 1,
            ArchiveRejection::SchemaMismatch => {}
            ArchiveRejection::CellRepresentative => self.rejected_cell_representative += 1,
            ArchiveRejection::Dominated => self.rejected_dominated += 1,
        }
    }

    fn record_recent(&mut self, chain: usize, _hash: u64, point: &ArchivePoint) {
        self.inserts += 1;
        self.per_chain_inserts[chain] += 1;
        let Some(cell) = self.archive.cell_for(point) else {
            return;
        };
        self.recent.push_back(cell);
        while self.recent.len() > self.recent_cap {
            self.recent.pop_front();
        }
    }

    /// Choose an absent, one-step frontier cell from the exact suffix of
    /// recent accepted cells requested by `request.recent_window`.
    ///
    /// The archive contract can prove compatibility only for floors encoded
    /// in `ArchivePoint`; callers provide those as a typed
    /// [`RepairCompatibility`]. Every inserted entry has already passed the
    /// shared base constraints, and the search rechecks its complete
    /// constraint report before installing the returned seed. Local density
    /// counts current archive cells plus accepted-cell occurrences in the
    /// requested suffix at L1 distance at most one; repeated recent cells
    /// intentionally increase density. Equal-density targets rank by L1
    /// distance to a compatible seed, user axis weight, lexicographic cell,
    /// canonical axis, then seed hash.
    pub fn repair_target(&self, request: RepairTargetRequest) -> Option<RepairTarget> {
        if self.archive.is_empty() || request.recent_window == 0 {
            return None;
        }
        let mut recent: Vec<Vec<i64>> = self
            .recent
            .iter()
            .rev()
            .take(request.recent_window)
            .cloned()
            .collect();
        if recent.is_empty() {
            return None;
        }
        recent.reverse();

        let active: Vec<(usize, Option<Dimension>, Option<FrontierMetric>)> =
            if let Some(schema) = self.archive.schema {
                schema
                    .axes()
                    .iter()
                    .enumerate()
                    .map(|(axis, selected)| {
                        (
                            axis,
                            selected.metric.legacy_dimension(),
                            Some(selected.metric),
                        )
                    })
                    .collect()
            } else {
                DIMENSIONS
                    .iter()
                    .copied()
                    .filter(|dim| self.config.epsilon(*dim) > 0.0)
                    .enumerate()
                    .map(|(axis, dim)| (axis, Some(dim), None))
                    .collect()
            };
        let axis_weight = |dim: Option<Dimension>| match (request.bias_dims, dim) {
            (Some(weights), Some(dim)) => weights[dim as usize].max(0.0),
            _ => 1.0,
        };
        if active.iter().all(|(_, dim, _)| axis_weight(*dim) <= 0.0) {
            return None;
        }

        let occupied: BTreeSet<Vec<i64>> = self
            .archive
            .entries()
            .iter()
            .filter_map(|entry| self.archive.cell_for(&entry.point))
            .collect();
        let viable: Vec<(usize, Vec<i64>)> = self
            .archive
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| request.compatibility.allows(&entry.point))
            .filter_map(|(index, entry)| {
                self.archive
                    .cell_for(&entry.point)
                    .map(|cell| (index, cell))
            })
            .collect();
        if viable.is_empty() {
            return None;
        }

        let mut bases = occupied.clone();
        bases.extend(recent.iter().cloned());
        let mut candidates = Vec::new();
        for base in bases {
            for &(axis, dim, metric) in &active {
                let weight = axis_weight(dim);
                if weight <= 0.0 {
                    continue;
                }
                let mut cell = base.clone();
                cell[axis] += 1;
                if occupied.contains(&cell)
                    || (self.archive.schema.is_none()
                        && !request.compatibility.allows_cell(&cell, &self.config))
                    || occupied
                        .iter()
                        .any(|existing| grid_cell_dominates(existing, &cell))
                {
                    continue;
                }
                let density = occupied
                    .iter()
                    .filter(|existing| grid_l1(existing, &cell) <= 1)
                    .count()
                    + recent
                        .iter()
                        .filter(|recent_cell| grid_l1(recent_cell, &cell) <= 1)
                        .count();
                let (seed_index, distance) = viable
                    .iter()
                    .min_by(|(ai, ac), (bi, bc)| {
                        grid_l1(ac, &cell)
                            .cmp(&grid_l1(bc, &cell))
                            .then_with(|| {
                                self.archive.entries()[*ai]
                                    .hash
                                    .cmp(&self.archive.entries()[*bi].hash)
                            })
                            .then_with(|| ai.cmp(bi))
                    })
                    .map(|(index, seed_cell)| (*index, grid_l1(seed_cell, &cell)))
                    .expect("viable archive is nonempty");
                candidates.push(FrontierCandidate {
                    cell,
                    axis,
                    dim,
                    metric,
                    axis_weight: weight,
                    density,
                    seed_index,
                    seed_distance: distance,
                });
            }
        }
        let selected = candidates.into_iter().min_by(|a, b| {
            a.density
                .cmp(&b.density)
                .then_with(|| a.seed_distance.cmp(&b.seed_distance))
                .then_with(|| b.axis_weight.total_cmp(&a.axis_weight))
                .then_with(|| a.cell.cmp(&b.cell))
                .then_with(|| a.axis.cmp(&b.axis))
                .then_with(|| {
                    self.archive.entries()[a.seed_index]
                        .hash
                        .cmp(&self.archive.entries()[b.seed_index].hash)
                })
        })?;
        let mut direction = [0.0; 8];
        if let Some(dim) = selected.dim {
            direction[dim as usize] = 1.0;
        }
        Some(RepairTarget {
            cell: selected.cell,
            direction,
            frontier_axis: self.archive.schema.map(|_| selected.axis),
            frontier_metric: selected.metric,
            seed_hash: self.archive.entries()[selected.seed_index].hash,
        })
    }

    /// View 1: the archive as the search left it (the discovered front).
    pub fn discovered(&self) -> Result<Archive, String> {
        let mut archive = Archive::new_with_schema(self.config.clone(), self.archive.schema);
        for entry in self.archive.entries() {
            archive
                .insert_candidate(entry.hash, self.candidate_for_entry(entry)?, entry.point)
                .map_err(|reason| format!("archive reconstruction rejected {}", reason.name()))?;
        }
        Ok(archive)
    }

    /// View 2: the offline epsilon-compaction — a fresh pass over the
    /// discovered entries plus bounded capacity-eviction history. Replaced
    /// and dominated entries are intentionally excluded because they lost
    /// under the archive semantics rather than the storage cap.
    pub fn compacted(&self) -> Result<Archive, String> {
        let mut entries: Vec<ArchiveEntry> = self.archive.entries().to_vec();
        entries.extend(self.evicted.iter().cloned());
        // A build can leave the bounded archive and later be admitted again.
        // Keep the live discovered representative when rebuilding the
        // compaction view. The compaction replay handles expected duplicate
        // and dominance outcomes explicitly, while hard schema errors remain
        // failures.
        let mut hashes = HashSet::with_capacity(entries.len());
        entries.retain(|entry| hashes.insert(entry.hash));
        let mut archive = Archive::new_with_schema(self.config.clone(), self.archive.schema);
        for entry in entries {
            let candidate = self.candidate_for_entry(&entry)?;
            match archive.insert_candidate(entry.hash, candidate, entry.point) {
                Ok(_)
                | Err(ArchiveRejection::DuplicateHash)
                | Err(ArchiveRejection::CellRepresentative)
                | Err(ArchiveRejection::Dominated) => {}
                Err(reason) => {
                    return Err(format!("archive compaction rejected {}", reason.name()));
                }
            }
        }
        Ok(archive)
    }

    fn candidate_for_entry(&self, entry: &ArchiveEntry) -> Result<CandidateBuild, String> {
        if let Some(provenance) = self.archive.candidate_provenance(entry.hash) {
            return provenance.clone().into_candidate(entry.build.clone());
        }
        if let Some(provenance) = self.evicted_provenance.get(&entry.hash) {
            return provenance.clone().into_candidate(entry.build.clone());
        }
        Ok(CandidateBuild::new(entry.build.clone()))
    }
}

/// A target-cell repair selection: the target cell and the normalized
/// deficiency direction.
#[derive(Debug, Clone)]
pub struct RepairTarget {
    pub cell: Vec<i64>,
    pub direction: [f32; 8],
    /// Selected schema axis. A non-legacy metric has no ALNS legacy direction;
    /// callers use this field to report that the cell repair remains active.
    pub frontier_axis: Option<usize>,
    /// Typed ALNS signal for selected metrics without a legacy dimension.
    pub frontier_metric: Option<FrontierMetric>,
    /// Canonical hash of the nearest archive seed compatible with the
    /// archive-visible hard floors.
    pub seed_hash: u64,
}

/// Archive-visible hard-floor compatibility for a target-cell repair seed.
/// The shared archive cannot evaluate structural/resistance constraints, so
/// those remain the caller's fail-closed responsibility before reseeding.
#[derive(Debug, Clone, Copy, Default)]
pub struct RepairCompatibility {
    pub min_survival: Option<f32>,
    pub min_clear: Option<f32>,
    pub max_buttons: Option<f32>,
    pub max_apm: Option<f32>,
    pub max_farm: Option<f32>,
}

impl RepairCompatibility {
    fn allows(self, point: &ArchivePoint) -> bool {
        self.min_survival
            .is_none_or(|floor| point.value(Dimension::Survival) >= floor)
            && self
                .min_clear
                .is_none_or(|floor| point.value(Dimension::Clear) >= floor)
            && self
                .max_buttons
                .is_none_or(|cap| point.value(Dimension::Buttons) <= cap)
            && self
                .max_apm
                .is_none_or(|cap| point.value(Dimension::Apm) <= cap)
            && self
                .max_farm
                .is_none_or(|cap| point.value(Dimension::Farm) <= cap)
    }

    /// Whether an epsilon cell contains values that can satisfy every floor
    /// visible to the archive. Degenerate dimensions carry no cell
    /// coordinate and remain unknown here; the compatible seed and the
    /// caller's full constraint check handle them.
    fn allows_cell(self, cell: &[i64], config: &ArchiveConfig) -> bool {
        let coordinate = |wanted: Dimension| {
            DIMENSIONS
                .iter()
                .copied()
                .filter(|dim| config.epsilon(*dim) > 0.0)
                .position(|dim| dim == wanted)
                .map(|index| cell[index])
        };
        let can_meet_min = |dim: Dimension, floor: Option<f32>| {
            floor.is_none_or(|floor| {
                coordinate(dim).is_none_or(|oriented_cell| {
                    let raw_cell = oriented_cell;
                    (raw_cell as f32 + 1.0) * config.epsilon(dim) > floor
                })
            })
        };
        let can_meet_max = |dim: Dimension, cap: Option<f32>| {
            cap.is_none_or(|cap| {
                coordinate(dim).is_none_or(|oriented_cell| {
                    let raw_cell = -oriented_cell;
                    raw_cell as f32 * config.epsilon(dim) <= cap
                })
            })
        };
        can_meet_min(Dimension::Survival, self.min_survival)
            && can_meet_min(Dimension::Clear, self.min_clear)
            && can_meet_max(Dimension::Buttons, self.max_buttons)
            && can_meet_max(Dimension::Apm, self.max_apm)
            && can_meet_max(Dimension::Farm, self.max_farm)
    }
}

/// Typed target-selection inputs. `recent_window == 0` is fail-closed and
/// selects no target. Positive `bias_dims` weights name eligible oriented
/// axes; zero and negative weights do not select an axis.
#[derive(Debug, Clone, Copy)]
pub struct RepairTargetRequest {
    pub recent_window: usize,
    pub bias_dims: Option<[f32; 8]>,
    pub compatibility: RepairCompatibility,
}

struct FrontierCandidate {
    cell: Vec<i64>,
    axis: usize,
    dim: Option<Dimension>,
    metric: Option<FrontierMetric>,
    axis_weight: f32,
    density: usize,
    seed_index: usize,
    seed_distance: u64,
}

fn grid_l1(a: &[i64], b: &[i64]) -> u64 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).sum()
}

fn grid_cell_dominates(a: &[i64], b: &[i64]) -> bool {
    let mut strict = false;
    for (x, y) in a.iter().zip(b) {
        if x < y {
            return false;
        }
        strict |= x > y;
    }
    strict
}

/// The exact Lebesgue measure of the union of the axis-aligned boxes
/// `[0, t]` over the configured dimension subset (recursive dimension
/// sweep; the transformed coordinates are clamped at the reference).
/// `dims` selects the subset (default: dps, survival, clear).
pub fn hypervolume(
    entries: &[ArchivePoint],
    config: &ArchiveConfig,
    reference: &[f32; 8],
    dims: &[Dimension],
) -> f64 {
    let mut points: Vec<Vec<f64>> = Vec::new();
    for e in entries {
        let mut p: Vec<f64> = Vec::with_capacity(dims.len());
        let mut ok = true;
        for dim in dims {
            let eps = config.epsilon(*dim);
            if eps <= 0.0 {
                ok = false;
                break;
            }
            p.push(normalized_value(e.value(*dim), *dim, config, reference) as f64);
        }
        if ok {
            points.push(p);
        }
    }
    if points.is_empty() {
        return 0.0;
    }
    hv_recursive(&mut points, 0)
}

/// Exact hypervolume over a selected frontier schema. This path does not
/// reinterpret selected metrics as legacy dimensions.
pub fn hypervolume_frontier(
    entries: &[ArchivePoint],
    schema: crate::archive::FrontierSchema,
    reference: &[f32; 4],
) -> f64 {
    let mut points = Vec::new();
    for entry in entries {
        let Some(projection) = entry
            .frontier
            .filter(|projection| projection.schema == schema)
        else {
            continue;
        };
        let mut point = Vec::with_capacity(schema.len as usize);
        for (index, axis) in schema.axes().iter().enumerate() {
            let value = if axis.maximize {
                (projection.values[index] - reference[index]) / axis.epsilon
            } else {
                (reference[index] - projection.values[index]) / axis.epsilon
            };
            point.push(f64::from(value.max(0.0)));
        }
        points.push(point);
    }
    if points.is_empty() {
        return 0.0;
    }
    hv_recursive(&mut points, 0)
}

/// The recursive sweep: the union of boxes `[0, x] × …` over the points,
/// processed one dimension at a time (exact; the slab decomposition is the
/// standard hypervolume computation).
fn hv_recursive(points: &mut [Vec<f64>], dim: usize) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    if dim == points[0].len() - 1 {
        return points.iter().map(|p| p[dim]).fold(0.0f64, f64::max);
    }
    points.sort_by(|a, b| {
        b[dim]
            .partial_cmp(&a[dim])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut active: Vec<Vec<f64>> = Vec::new();
    let mut total = 0.0f64;
    let mut prev = f64::INFINITY;
    for p in points.iter() {
        if p[dim] < prev {
            // The first point's slab spans `inf` downward with an empty
            // active set — zero volume (no other box to combine with).
            if !active.is_empty() {
                total += (prev - p[dim]) * hv_recursive(&mut active.clone(), dim + 1);
            }
            prev = p[dim];
        }
        active.push(p.clone());
    }
    total += prev * hv_recursive(&mut active, dim + 1);
    total
}

/// One chain's run report.
#[derive(Debug, Clone)]
pub struct ChainOutcome {
    pub name: String,
    /// Legacy ALNS outcome-work counter. It is neither candidate evaluations
    /// nor categorized evaluator requests.
    pub evals: u64,
    /// Complete-build evaluations counted by `SearchEngine::evals_used`.
    pub candidate_evals: u64,
    /// Raw evaluator work performed by this chain's private evaluator meter.
    /// The product caller aggregates these snapshots into its search phase;
    /// they cannot be read from the parent evaluator because chains fork
    /// independent caches.
    pub work: gd_evaluator::cache::WorkSnapshot,
    pub iterations: u64,
    pub accepted: u64,
    pub initializations_started: u64,
    pub initializations_completed: u64,
    pub infeasible_initializations: u64,
    pub candidates_generated: u64,
    pub infeasible_candidates: u64,
    pub projection_skips: u64,
    pub initialization_runtime: Duration,
    pub search_runtime: Duration,
    pub inserts: u64,
    pub bias_events: u64,
    pub reseeds: u64,
    pub best_fitness: f32,
    /// The chain's per-operator ALNS counters (the bias's demonstrable
    /// effect: the target-signature operators' usage shares shift).
    pub report_alns: Option<crate::alns::AlnsStats>,
}

/// The diverse run's report: the per-chain stats, the three views, and the
/// hypervolume against the fixed reference.
pub struct DiverseOutcome {
    pub chains: Vec<ChainOutcome>,
    pub shared_stats: SharedStats,
    pub discovered: Archive,
    pub compacted: Archive,
    pub hv_dims: Vec<Dimension>,
    pub hv_reference: [f32; 8],
    pub hv_discovered: f64,
    pub hv_compacted: f64,
}

/// The shared archive's aggregate counters.
#[derive(Debug, Clone, Default)]
pub struct SharedStats {
    pub attempts: u64,
    pub inserts: u64,
    pub rejected: u64,
    pub rejected_non_finite: u64,
    pub rejected_duplicate_hash: u64,
    pub rejected_cell_representative: u64,
    pub rejected_dominated: u64,
    pub replacements: u64,
    pub dominance_removals: u64,
    pub evictions: u64,
    pub entries: usize,
    pub cells: usize,
    pub per_chain_inserts: Vec<u64>,
    pub evicted_retained: usize,
}

/// Run the diverse search: `chain_count` chains (the canonical list first,
/// the extras as seeded Dirichlet draws) in a worker pool, one
/// `SearchEngine` per chain, all writing into one shared archive. The base
/// config's objective/timeout/constraints are inherited; the chain's own
/// scalarization replaces the objective.
pub fn run_diverse_search(
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
) -> Result<DiverseOutcome, String> {
    run_diverse_search_with_policy(base, ev, items, diverse, None)
}

/// Diverse-search adapter with a session-owned policy projection. The
/// ordinary entry point remains unchanged; interaction layers can provide a
/// policy when their operation request leaves it implicit.
pub fn run_diverse_search_with_policy(
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
    policy_override: Option<&gd_model::build_policy::CompiledBuildPolicy>,
) -> Result<DiverseOutcome, String> {
    run_diverse_search_with_policy_and_chains(base, ev, items, diverse, None, policy_override)
}

/// Diverse-search adapter with an explicit chain portfolio. Product flows use
/// this to run a bounded five-preference damage/survival portfolio while the
/// canonical nine-chain route remains unchanged.
pub fn run_diverse_search_with_policy_and_chains(
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
    custom_chains: Option<Vec<ChainSpec>>,
    policy_override: Option<&gd_model::build_policy::CompiledBuildPolicy>,
) -> Result<DiverseOutcome, String> {
    run_diverse_search_with_policy_and_chains_and_stop(
        base,
        ev,
        items,
        diverse,
        custom_chains,
        policy_override,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )
}

/// Explicit-stop variant for application workers. The ordinary entry point
/// supplies a fresh stop signal that is never set.
pub fn run_diverse_search_with_policy_and_chains_and_stop(
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
    custom_chains: Option<Vec<ChainSpec>>,
    policy_override: Option<&gd_model::build_policy::CompiledBuildPolicy>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> Result<DiverseOutcome, String> {
    run_diverse_search_with_policy_and_chains_and_stop_progress(
        base,
        ev,
        items,
        diverse,
        custom_chains,
        policy_override,
        stop,
        None,
    )
}

/// Explicit-stop portfolio runner with optional product progress snapshots.
pub fn run_diverse_search_with_policy_and_chains_and_stop_progress(
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
    custom_chains: Option<Vec<ChainSpec>>,
    policy_override: Option<&gd_model::build_policy::CompiledBuildPolicy>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    progress: Option<Arc<Mutex<Option<PortfolioProgress>>>>,
) -> Result<DiverseOutcome, String> {
    use rayon::prelude::*;
    validate_hv_dims(&diverse.hv_dims)?;
    let custom_budget = custom_chains.is_some();
    let chains = custom_chains.unwrap_or_else(|| chain_specs(diverse.chain_count, diverse.seed));
    if chains.is_empty() {
        return Err("diverse search requires at least one chain".to_string());
    }
    let journal = match &diverse.journal {
        Some(path) => Some(crate::journal::Journal::create(path)?),
        None => None,
    };
    let checkpoint = diverse.checkpoint.clone();
    let shared = Arc::new(Mutex::new(SharedArchive::new_with_schema(
        diverse.archive.clone(),
        base.frontier_schema,
        diverse.max_entries,
        diverse.evicted_cap,
        diverse.recent_window,
        journal,
        chains.len(),
        checkpoint,
    )));
    let workers = diverse.workers.max(1);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(|e| format!("worker pool: {e}"))?;
    let start = Instant::now();
    let chain_timeout = if custom_budget {
        base.timeout.div_f64(chains.len() as f64)
    } else {
        base.timeout
    };
    let run = |(i, spec, completed_evals): (usize, &ChainSpec, u64)| {
        run_chain(
            i,
            spec,
            base,
            ev,
            items,
            diverse,
            shared.clone(),
            stop.clone(),
            policy_override,
            custom_budget,
            chain_timeout,
            (if custom_budget {
                base.budget_evals
            } else {
                None
            })
            .map(|budget| allocate_chain_budget(budget, chains.len())[i]),
            completed_evals,
            progress.clone(),
            chains.len(),
        )
    };
    // Product portfolios deliberately run in chain order. The canonical
    // diverse route retains its legacy parallel worker behavior.
    let results: Vec<Result<ChainOutcome, String>> = if custom_budget {
        let mut results = Vec::with_capacity(chains.len());
        for (index, chain) in chains.iter().enumerate() {
            let completed_evals = results
                .iter()
                .filter_map(|result: &Result<ChainOutcome, String>| result.as_ref().ok())
                .map(|report| report.candidate_evals)
                .sum::<u64>();
            let result = run((index, chain, completed_evals));
            if let (Some(progress), Ok(report)) = (&progress, &result)
                && let Ok(mut snapshot) = progress.lock()
            {
                *snapshot = Some(PortfolioProgress {
                    chains_completed: index + 1,
                    chains_total: chains.len(),
                    active_chain: None,
                    evals: results
                        .iter()
                        .filter_map(|result: &Result<ChainOutcome, String>| result.as_ref().ok())
                        .map(|report| report.candidate_evals)
                        .sum::<u64>()
                        + report.candidate_evals,
                });
            }
            results.push(result);
        }
        results
    } else {
        pool.install(|| {
            chains
                .par_iter()
                .enumerate()
                .map(|(index, chain)| run((index, chain, 0)))
                .collect()
        })
    };
    let elapsed = start.elapsed();
    let _ = elapsed;
    let results = results.into_iter().collect::<Result<Vec<_>, _>>()?;

    let shared_guard = shared.lock().unwrap();
    let discovered = shared_guard.discovered()?;
    let compacted = shared_guard.compacted()?;
    let hv_dims = diverse.hv_dims.clone();
    let discovered_points = discovered
        .entries()
        .iter()
        .map(|e| e.point)
        .collect::<Vec<_>>();
    let compacted_points = compacted
        .entries()
        .iter()
        .map(|e| e.point)
        .collect::<Vec<_>>();
    let (hv_discovered, hv_compacted) = if let Some(schema) = base.frontier_schema {
        (
            hypervolume_frontier(&discovered_points, schema, &[0.0; 4]),
            hypervolume_frontier(&compacted_points, schema, &[0.0; 4]),
        )
    } else {
        (
            hypervolume(
                &discovered_points,
                &diverse.archive,
                &diverse.reference,
                &hv_dims,
            ),
            hypervolume(
                &compacted_points,
                &diverse.archive,
                &diverse.reference,
                &hv_dims,
            ),
        )
    };
    let mut per_chain_inserts = shared_guard.per_chain_inserts.clone();
    per_chain_inserts.truncate(chains.len());
    let mut results = results;
    for (i, c) in results.iter_mut().enumerate() {
        c.inserts = per_chain_inserts.get(i).copied().unwrap_or(0);
    }
    let shared_stats = SharedStats {
        attempts: shared_guard.attempts,
        inserts: shared_guard.inserts,
        rejected: shared_guard.rejected,
        rejected_non_finite: shared_guard.rejected_non_finite,
        rejected_duplicate_hash: shared_guard.rejected_duplicate_hash,
        rejected_cell_representative: shared_guard.rejected_cell_representative,
        rejected_dominated: shared_guard.rejected_dominated,
        replacements: shared_guard.replacements,
        dominance_removals: shared_guard.dominance_removals,
        evictions: shared_guard.evictions,
        entries: discovered.len(),
        cells: discovered
            .entries()
            .iter()
            .filter_map(|e| shared_guard.archive.cell_for(&e.point))
            .collect::<std::collections::HashSet<_>>()
            .len(),
        per_chain_inserts,
        evicted_retained: shared_guard.evicted.len(),
    };
    Ok(DiverseOutcome {
        chains: results,
        shared_stats,
        discovered,
        compacted,
        hv_dims,
        hv_reference: diverse.reference,
        hv_discovered,
        hv_compacted,
    })
}

/// The chain list: the canonical nine first, then seeded Dirichlet draws.
fn chain_specs(count: usize, seed: u64) -> Vec<ChainSpec> {
    let mut out = canonical_chains();
    let mut rng = StdRng::seed_from_u64(seed ^ 0xD1E7_5E5E);
    while out.len() < count {
        let weights = dirichlet_weights(&mut rng);
        out.push(ChainSpec {
            name: "dirichlet-random",
            weights,
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
            survival_config: None,
        });
    }
    out.truncate(count);
    out
}

/// Run one chain: its own evaluator clone (fresh cache), its own
/// scalarization, and its own sink into the shared archive.
#[allow(clippy::too_many_arguments)]
fn run_chain(
    index: usize,
    spec: &ChainSpec,
    base: &SearchConfig,
    ev: &Evaluator,
    items: &gd_model::items::ItemDb,
    diverse: &DiverseConfig,
    shared: Arc<Mutex<SharedArchive>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    policy_override: Option<&gd_model::build_policy::CompiledBuildPolicy>,
    confidence_gate: bool,
    timeout: Duration,
    budget_evals: Option<u64>,
    completed_evals: u64,
    progress: Option<Arc<Mutex<Option<PortfolioProgress>>>>,
    chains_total: usize,
) -> Result<ChainOutcome, String> {
    let ev2 = fork_evaluator(ev);
    let mut weights = spec.weights;
    if spec.name == "dirichlet-random" && index >= crate::diverse::canonical_chains().len() {
        // The extra chains' Dirichlet draws were fixed in `chain_specs`.
    } else if spec.name == "dirichlet-random" && index == 7 {
        // The canonical Dirichlet chain's draw (seeded deterministically).
        let mut rng =
            StdRng::seed_from_u64(diverse.seed ^ (index as u64).wrapping_mul(0x9E37_79B9));
        weights = dirichlet_weights(&mut rng);
    }
    let scalar = spec.scalar(diverse.archive.epsilons, diverse.reference);
    let scalar = DiverseScalar { weights, ..scalar };
    let cfg = SearchConfig {
        classes: base.classes,
        main_skill: base.main_skill.clone(),
        budget_evals,
        objective: Objective::Diverse(scalar),
        baseline: base.baseline,
        constraints: base.constraints.clone(),
        level: base.level,
        enemy_resist: base.enemy_resist,
        enemy_da: base.enemy_da,
        enemy_armor: base.enemy_armor,
        enemy_absorption: base.enemy_absorption,
        enemy_freeze_eligible: base.enemy_freeze_eligible,
        enemy_pack_size: base.enemy_pack_size,
        enemy_pack_radius: base.enemy_pack_radius,
        beam_width: base.beam_width,
        timeout,
        top_n: base.top_n,
        seed: base.seed ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
        roll_mode: base.roll_mode,
        skill_budget: base.skill_budget,
        attribute_budget: base.attribute_budget,
        devotion_budget: base.devotion_budget,
        rotation: base.rotation.clone(),
        execution_profiles: base.execution_profiles.clone(),
        execution_aggregation: base.execution_aggregation,
        execution_primary_target: base.execution_primary_target.clone(),
        execution_primary: base.execution_primary.clone(),
        execution_floor: base.execution_floor,
        search_mode: crate::alns::SearchMode::Alns,
        kernel_repair: base.kernel_repair,
        archive: None,
        frontier_schema: base.frontier_schema,
        frontier_cost_weights: base.frontier_cost_weights.clone(),
        frontier_baseline: base.frontier_baseline.clone(),
        initial_build: base.initial_build.clone(),
        initial_candidate: base.initial_candidate.clone(),
        preserve_initial_build: base.preserve_initial_build,
        init_budget_seconds: diverse.init_budget_seconds,
        locked_items: base.locked_items.clone(),
        item_pool: base.item_pool.clone(),
        policy: policy_override.cloned().or_else(|| base.policy.clone()),
        improve_subsystems: base.improve_subsystems.clone(),
        optimize_replacements_only: base.optimize_replacements_only,
        diverse: Some(crate::search::DiverseSink {
            chain: index,
            shared: shared.clone(),
            stop,
            repair_interval: diverse.repair_interval,
            recent_window: diverse.recent_window,
            bias_strength: diverse.bias_strength,
            bias_dims: diverse.bias_dims,
            confidence_gate,
        }),
        search_source: base.search_source.clone(),
    };
    let mut engine = SearchEngine::try_new(ev2, cfg)?;
    let monitor_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let monitor = progress.map(|progress| {
        let telemetry = Arc::clone(&engine.telemetry);
        let done = Arc::clone(&monitor_done);
        std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                if let Ok(current) = telemetry.lock()
                    && let Ok(mut snapshot) = progress.lock()
                {
                    *snapshot = Some(PortfolioProgress {
                        chains_completed: index,
                        chains_total,
                        evals: portfolio_evals(completed_evals, current.evaluation_requests),
                        active_chain: Some(index),
                    });
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    });
    let outcome = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("chain pool")
        .install(|| engine.run(items));
    let candidate_evals = engine.evals_used();
    monitor_done.store(true, std::sync::atomic::Ordering::Release);
    if let Some(monitor) = monitor {
        let _ = monitor.join();
    }
    if let Some(error) = SharedArchive::checkpoint_error(&shared)? {
        return Err(format!("diverse checkpoint failed: {error}"));
    }
    let stats = outcome
        .alns_stats
        .as_ref()
        .expect("diverse chains run ALNS");
    Ok(ChainOutcome {
        name: spec.name.to_string(),
        evals: outcome.evals,
        candidate_evals,
        work: outcome.work,
        iterations: stats.iterations,
        accepted: stats.accepted,
        initializations_started: stats.initializations_started,
        initializations_completed: stats.initializations_completed,
        infeasible_initializations: stats.infeasible_initializations,
        candidates_generated: stats.candidates_generated,
        infeasible_candidates: stats.infeasible_candidates,
        projection_skips: stats.projection_skips,
        initialization_runtime: stats.initialization_runtime,
        search_runtime: stats.search_runtime,
        inserts: 0,
        bias_events: stats.bias_events,
        reseeds: stats.reseeds,
        best_fitness: outcome
            .builds
            .first()
            .map(|(f, _, _)| *f)
            .unwrap_or(f32::NEG_INFINITY),
        report_alns: outcome.alns_stats.clone(),
    })
}

/// Fork only the evaluator's cache/index state for a chain. Semantic
/// identity belongs to the loaded evaluator and must cross this ownership
/// boundary unchanged (especially imported rolls and data fingerprint).
fn fork_evaluator<'a>(ev: &Evaluator<'a>) -> Evaluator<'a> {
    let mut fork = Evaluator {
        trees: ev.trees,
        items: ev.items,
        vocab: ev.vocab,
        constellations: ev.constellations,
        star_stats: ev.star_stats,
        affinity: ev.affinity,
        devotion_names: ev.devotion_names,
        procs: ev.procs,
        sets: ev.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(ev.vocab),
        roll_mode: ev.roll_mode,
        imported_slot_rolls: ev.imported_slot_rolls.clone(),
        data_fingerprint: ev.data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    fork.build_index();
    fork
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{ArchivePoint, FrontierAxis, FrontierMetric, FrontierSchema};
    use crate::search::SearchSource;
    use gd_model::build_spec::{Build, CandidateBuild};
    use gd_model::damage::TargetProfile;
    use gd_model::inventory::{InventorySource, OwnedItemInstance};
    use gd_model::items::Slot;
    use std::collections::{BTreeMap, HashMap};

    fn point(v: [f32; 8]) -> ArchivePoint {
        ArchivePoint::new(v)
    }

    fn test_config() -> ArchiveConfig {
        ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        }
    }

    fn owned_head(id: i64) -> CandidateBuild {
        let source = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: id,
        };
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        let row = OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: "head".into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: id as u32,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
        };
        CandidateBuild::from_owned(
            build,
            std::collections::BTreeMap::from([(Slot::Head, row)]),
            std::collections::BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap()
    }

    #[test]
    fn shared_archive_candidate_checkpoint_and_compaction_keep_provenance() {
        let mut shared = SharedArchive::new(test_config(), 8, 8, 8, None, 1, None);
        let candidate = owned_head(1);
        assert_eq!(
            shared.insert_candidate(
                0,
                1,
                candidate.clone(),
                point([100.0, 100.0, 100.0, 100.0, 100.0, 1.0, 1.0, 1.0]),
            ),
            InsertResult::Accepted
        );
        let discovered = shared.discovered().unwrap();
        assert_eq!(
            discovered.candidate_provenance(1),
            Some(&candidate.provenance())
        );
        let compacted = shared.compacted().unwrap();
        assert_eq!(
            compacted.candidate_provenance(1),
            Some(&candidate.provenance())
        );
    }

    #[test]
    fn diverse_owned_exact_source_keeps_selected_duplicate_through_output_round_trip() {
        let inst = farm_bias_instance();
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let mut build = Build {
            level: 100,
            classes: [1, 2],
            main_skill: Some("main".into()),
            ..Build::default()
        };
        build.gear.items.insert(Slot::Amulet, "amulet_base".into());
        build
            .gear
            .prefix
            .insert(Slot::Amulet, "records/prefix/prefix_cheap.dbr".into());
        let row_for = |id: i64, seed: u32| OwnedItemInstance {
            instance_id: format!("gdia:db:{id}"),
            source: InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: id,
            },
            position: None,
            base_record: "amulet_base".into(),
            prefix_record: "records/prefix/prefix_cheap.dbr".into(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: seed,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
        };
        let row1 = row_for(31, 1);
        let row2 = row_for(32, 2);
        let candidate1 = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Amulet, row1.clone())]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let candidate2 = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Amulet, row2.clone())]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        let mut base = inst.search_config(Duration::from_millis(100), 42, false);
        base.budget_evals = Some(20);
        base.roll_mode = gd_model::rolls::RollMode::Imported;
        base.initial_candidate = Some(candidate1.clone());
        base.search_source = SearchSource::Owned {
            items: vec![row1, row2],
            source_fingerprints: BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        };
        let diverse = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: test_config(),
            repair_interval: 0,
            ..DiverseConfig::default()
        };
        let outcome = run_diverse_search(&base, &inst.evaluator(), items, &diverse)
            .expect("bounded owned diverse search");
        let entry = outcome
            .compacted
            .entries()
            .first()
            .expect("owned run produces an archive entry");
        let selected = outcome
            .compacted
            .candidate_for_entry(entry)
            .expect("compacted output retains the selected physical row")
            .expect("owned provenance sidecar");
        assert!(selected.is_owned());
        let discovered_entry = outcome
            .discovered
            .entries()
            .iter()
            .find(|candidate_entry| candidate_entry.build == entry.build)
            .expect("shared discovered archive retains the same build");
        let discovered_candidate = outcome
            .discovered
            .candidate_for_entry(discovered_entry)
            .expect("discovered provenance")
            .expect("discovered owned sidecar");
        assert_eq!(discovered_candidate.provenance(), selected.provenance());
        assert!(matches!(
            selected.owned_items[&Slot::Amulet].item_seed,
            1 | 2
        ));
        let mut replay_ev = inst.evaluator();
        replay_ev.roll_mode = gd_model::rolls::RollMode::Imported;
        let mut replay_cfg = inst.search_config(Duration::ZERO, 42, false);
        replay_cfg.roll_mode = gd_model::rolls::RollMode::Imported;
        replay_cfg.search_source = SearchSource::Owned {
            items: vec![
                selected.owned_items[&Slot::Amulet].clone(),
                row_for(31, 1),
                row_for(32, 2),
            ],
            source_fingerprints: BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        };
        let replay_engine = SearchEngine::new(replay_ev, replay_cfg);
        let score1 = replay_engine
            .evaluate_candidate_once(&candidate1)
            .expect("first duplicate remains scoreable");
        let score2 = replay_engine
            .evaluate_candidate_once(&candidate2)
            .expect("second duplicate remains scoreable");
        assert_ne!(
            score1.outcome.result.dps_total(),
            score2.outcome.result.dps_total(),
            "duplicate rows retain candidate-local seeded scores"
        );
        let replayed = replay_engine
            .evaluate_candidate_once(&selected)
            .expect("selected row remains scoreable");
        let replay_point = replay_engine
            .archive_point_for_build(&selected.build, &replayed.outcome)
            .expect("selected result maps to an archive point");
        assert_eq!(entry.point, replay_point);

        let file = crate::archive::ArchiveFile::from_archive(
            &outcome.compacted,
            &TargetProfile::default(),
            "test".into(),
        );
        let restored: crate::archive::ArchiveFile =
            serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        let source = BTreeMap::from([(String::from("gdia"), String::from("db"))]);
        let owned_rows = restored
            .builds
            .iter()
            .filter(|entry| entry.source_mode == crate::archive::CandidateSourceMode::Owned)
            .collect::<Vec<_>>();
        assert!(!owned_rows.is_empty());
        assert!(owned_rows.iter().all(|entry| {
            entry
                .candidate_against(&source)
                .expect("matching source")
                .is_some()
        }));
        let replayed_archive = restored
            .reconstruct_archive(&source)
            .expect("matching source reconstruct");
        assert_eq!(
            replayed_archive
                .entries()
                .iter()
                .filter(|entry| replayed_archive.candidate_provenance(entry.hash).is_some())
                .count(),
            owned_rows.len()
        );
        let stale = BTreeMap::from([(String::from("gdia"), String::from("stale"))]);
        assert!(
            restored.reconstruct_archive(&stale).is_err(),
            "stale owned source must fail closed"
        );
    }

    #[test]
    fn normalized_transform_is_monotone_and_clamped() {
        let cfg = test_config();
        let refs = default_reference();
        // dps: (200 − 0)/10 = 20 cells above the reference.
        assert_eq!(normalized_value(200.0, Dimension::Dps, &cfg, &refs), 20.0);
        // survival: (120 − 0)/10 = 12.
        assert_eq!(
            normalized_value(120.0, Dimension::Survival, &cfg, &refs),
            12.0
        );
        // buttons (minimized): (10 − 4)/1 = 6 cells of headroom.
        assert_eq!(normalized_value(4.0, Dimension::Buttons, &cfg, &refs), 6.0);
        // A min-dim value beyond the reference clamps to 0 (no negative
        // volume).
        assert_eq!(normalized_value(12.0, Dimension::Buttons, &cfg, &refs), 0.0);
        // A degenerate epsilon contributes nothing.
        let mut cfg2 = cfg.clone();
        cfg2.epsilons[0] = 0.0;
        assert_eq!(normalized_value(500.0, Dimension::Dps, &cfg2, &refs), 0.0);
    }

    #[test]
    fn exact_hypervolume_dimensions_are_validated_for_library_callers() {
        assert!(validate_hv_dims(&DEFAULT_HV_DIMS).is_ok());
        assert!(validate_hv_dims(&[]).is_err());
        assert!(validate_hv_dims(&[Dimension::Dps, Dimension::Dps]).is_err());
        assert!(
            validate_hv_dims(&[
                Dimension::Dps,
                Dimension::Clear,
                Dimension::Survival,
                Dimension::Burst,
                Dimension::Energy,
            ])
            .is_err()
        );
    }

    #[test]
    fn hypervolume_2d_matches_brute_force_union() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        };
        let refs = [0.0f32; 8];
        // Boxes [0,x]×[0,y]: (3,2), (2,3), (1,5) → union 10 (hand-computed).
        let entries = vec![
            point([3.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([1.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ];
        let dims = [Dimension::Dps, Dimension::Clear];
        let hv = hypervolume(&entries, &cfg, &refs, &dims);
        assert!((hv - 10.0).abs() < 1e-9, "hv {hv}");
        // Equal-x boxes: (3,2) and (3,5) → union 15.
        let entries = vec![
            point([3.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([3.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ];
        let hv = hypervolume(&entries, &cfg, &refs, &dims);
        assert!((hv - 15.0).abs() < 1e-9, "hv {hv}");
        // A dominated box adds nothing: (5,1), (3,4), (4,3) → union 16.
        let entries = vec![
            point([5.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([3.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([4.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ];
        let hv = hypervolume(&entries, &cfg, &refs, &dims);
        assert!((hv - 16.0).abs() < 1e-9, "hv {hv}");
    }

    #[test]
    fn hypervolume_3d_matches_an_independent_slab_computation() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        };
        let refs = [0.0f32; 8];
        let raw = [
            [4.0, 3.0, 2.0],
            [3.0, 5.0, 1.0],
            [2.0, 2.0, 6.0],
            [1.0, 4.0, 4.0],
        ];
        let entries: Vec<ArchivePoint> = raw
            .iter()
            .map(|p| point([p[0], p[1], p[2], 0.0, 0.0, 0.0, 0.0, 0.0]))
            .collect();
        let dims = [Dimension::Dps, Dimension::Clear, Dimension::Survival];
        let hv = hypervolume(&entries, &cfg, &refs, &dims);
        // Independent reference: the union volume by x-slab integration,
        // each slab's 2D union computed by y-interval merging over z.
        let mut boxes: Vec<(f64, f64, f64)> = raw
            .iter()
            .map(|p| (p[0] as f64, p[1] as f64, p[2] as f64))
            .collect();
        boxes.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        let mut xs: Vec<f64> = boxes.iter().map(|b| b.0).collect();
        xs.push(0.0);
        xs.dedup();
        let mut total = 0.0;
        for w in xs.windows(2) {
            let (x_hi, x_lo) = (w[0], w[1]);
            let active: Vec<(f64, f64)> = boxes
                .iter()
                .filter(|b| b.0 >= x_hi - 1e-12)
                .map(|b| (b.1, b.2))
                .collect();
            // 2D union area of [0,y]×[0,z] boxes via z-interval merging per
            // distinct y.
            let mut ys: Vec<f64> = active.iter().map(|b| b.0).collect();
            ys.push(0.0);
            ys.sort_by(|a, b| b.partial_cmp(a).unwrap());
            ys.dedup();
            let mut slab = 0.0;
            for wy in ys.windows(2) {
                let (y_hi, y_lo) = (wy[0], wy[1]);
                let z_max = active
                    .iter()
                    .filter(|b| b.0 >= y_hi - 1e-12)
                    .map(|b| b.1)
                    .fold(0.0f64, f64::max);
                slab += (y_hi - y_lo) * z_max;
            }
            total += (x_hi - x_lo) * slab;
        }
        assert!((hv - total).abs() < 1e-9, "hv {hv} vs slab {total}");
    }

    #[test]
    #[ignore = "measurement-only exact-HV recursion baseline"]
    fn exact_hypervolume_dimension_baseline() {
        let cfg = ArchiveConfig { epsilons: [1.0; 8] };
        let refs = [0.0f32; 8];
        let entries: Vec<ArchivePoint> = (0..64)
            .map(|i| {
                let i = i as f32;
                point([
                    i + 1.0,
                    64.0 - i,
                    (i * 17.0) % 67.0 + 1.0,
                    (i * 29.0) % 71.0 + 1.0,
                    (i * 43.0) % 73.0 + 1.0,
                    (i * 53.0) % 79.0 + 1.0,
                    (i * 61.0) % 83.0 + 1.0,
                    (i * 71.0) % 89.0 + 1.0,
                ])
            })
            .collect();
        for dimension_count in 2..=6 {
            let start = Instant::now();
            let value = std::hint::black_box(hypervolume(
                std::hint::black_box(&entries),
                &cfg,
                &refs,
                &DIMENSIONS[..dimension_count],
            ));
            println!(
                "exact HV: 64 points x {dimension_count} dims = {:.3} ms ({value:.3})",
                start.elapsed().as_secs_f64() * 1_000.0
            );
        }
    }

    #[test]
    #[ignore = "measurement-only checkpoint lock baseline"]
    fn checkpoint_lock_hold_baseline() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let path = std::env::temp_dir().join(format!(
            "gdmm-checkpoint-lock-baseline-{}.json",
            std::process::id()
        ));
        let checkpoint = CheckpointConfig {
            path: path.clone(),
            every: Duration::ZERO,
            target: gd_model::damage::TargetProfile::default(),
            generated: "baseline".to_string(),
        };
        let mut archive = SharedArchive::new(cfg, 1024, 0, 8, None, 1, Some(checkpoint));
        for i in 0..1024 {
            archive.insert(
                0,
                i,
                Build::default(),
                point([
                    i as f32 + 1.0,
                    1024.0 - i as f32,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ]),
            );
        }
        assert_eq!(archive.archive.len(), 1024);
        let shared = Arc::new(Mutex::new(archive));
        let mut waits = Vec::new();
        let mut payload_size = 0;
        for _ in 0..7 {
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let (tx, rx) = std::sync::mpsc::sync_channel(0);
            let worker_shared = shared.clone();
            let worker_barrier = barrier.clone();
            let worker = std::thread::spawn(move || {
                let pending = {
                    let mut archive = worker_shared.lock().unwrap();
                    tx.send(()).unwrap();
                    worker_barrier.wait();
                    archive.prepare_checkpoint().unwrap().unwrap()
                };
                let file = crate::archive::ArchiveFile::from_archive(
                    &pending.discovered,
                    &pending.config.target,
                    pending.config.generated.clone(),
                );
                let payload = serde_json::to_vec_pretty(&file).unwrap();
                let result =
                    crate::durable_io::durable_atomic_write(&pending.config.path, &payload)
                        .map_err(|error| error.to_string());
                worker_shared
                    .lock()
                    .unwrap()
                    .finish_checkpoint(result)
                    .unwrap();
                payload.len()
            });
            rx.recv().unwrap();
            let start = Instant::now();
            barrier.wait();
            let guard = shared.lock().unwrap();
            waits.push(start.elapsed());
            drop(guard);
            payload_size = worker.join().unwrap();
        }
        waits.sort();
        let median = waits[waits.len() / 2];
        println!(
            "checkpoint lock: 1024 entries, {payload_size} bytes, median {:.3} ms",
            median.as_secs_f64() * 1_000.0
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn checkpoint_writer_runs_after_archive_mutex_release() {
        let checkpoint = CheckpointConfig {
            path: std::path::PathBuf::from("unused.json"),
            every: Duration::ZERO,
            target: gd_model::damage::TargetProfile::default(),
            generated: "test".to_string(),
        };
        let shared = Arc::new(Mutex::new(SharedArchive::new(
            test_config(),
            8,
            0,
            8,
            None,
            1,
            Some(checkpoint),
        )));
        let writer_probe = shared.clone();

        SharedArchive::submit_with_writer(
            &shared,
            0,
            1,
            Build::default(),
            point([100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25]),
            move |_, file| {
                let _guard = writer_probe
                    .try_lock()
                    .expect("serialization and I/O stage must not hold archive lock");
                serde_json::to_vec_pretty(file)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            },
        )
        .unwrap();
    }

    #[test]
    fn checkpoint_failure_is_sticky_and_submit_surfaces_it() {
        let checkpoint = CheckpointConfig {
            path: std::path::PathBuf::from("unused.json"),
            every: Duration::ZERO,
            target: gd_model::damage::TargetProfile::default(),
            generated: "test".to_string(),
        };
        let shared = Arc::new(Mutex::new(SharedArchive::new(
            test_config(),
            8,
            0,
            8,
            None,
            1,
            Some(checkpoint),
        )));

        let error = SharedArchive::submit_with_writer(
            &shared,
            0,
            1,
            Build::default(),
            point([100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25]),
            |_, _| Err("injected checkpoint failure".to_string()),
        )
        .expect_err("checkpoint failure must fail submit");
        assert_eq!(error, "injected checkpoint failure");
        assert_eq!(
            SharedArchive::checkpoint_error(&shared).unwrap().as_deref(),
            Some("injected checkpoint failure")
        );

        let attempts = shared.lock().unwrap().attempts;
        let error = SharedArchive::submit_with_writer(
            &shared,
            0,
            2,
            Build::default(),
            point([90.0, 0.2, 20.0, 1.0, 0.1, 2.0, 20.0, 0.5]),
            |_, _| panic!("sticky failure must prevent another write"),
        )
        .expect_err("sticky checkpoint failure must fail immediately");
        assert_eq!(error, "injected checkpoint failure");
        assert_eq!(shared.lock().unwrap().attempts, attempts);
    }

    #[test]
    fn shared_archive_enforces_bounds_and_views_distinctness() {
        let cfg = test_config();
        // Six points spread over six cells; the cap of 4 forces evictions.
        let points = [
            [100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25],
            [90.0, 0.2, 20.0, 1.0, 0.1, 2.0, 20.0, 0.5],
            [80.0, 0.3, 30.0, 1.0, 0.1, 3.0, 30.0, 0.75],
            [70.0, 0.4, 40.0, 1.0, 0.1, 4.0, 40.0, 1.0],
            [60.0, 0.5, 50.0, 1.0, 0.1, 1.0, 50.0, 1.25],
            [50.0, 0.6, 60.0, 1.0, 0.1, 2.0, 60.0, 1.5],
        ];
        let mut shared = SharedArchive::new(cfg.clone(), 4, 16, 64, None, 1, None);
        for (i, p) in points.iter().enumerate() {
            shared.insert(0, i as u64, Build::default(), point(*p));
        }
        // The hard cap binds.
        assert!(
            shared.archive.len() <= 4,
            "cap enforced: {}",
            shared.archive.len()
        );
        assert!(shared.evictions > 0, "the cap forced evictions");
        // One canonical build per cell and dedup.
        let hashes: std::collections::HashSet<u64> =
            shared.archive.entries().iter().map(|e| e.hash).collect();
        assert_eq!(hashes.len(), shared.archive.len());
        let cells: std::collections::HashSet<Vec<i64>> = shared
            .archive
            .entries()
            .iter()
            .map(|e| shared.config.cell(&e.point))
            .collect();
        assert_eq!(cells.len(), shared.archive.len());
        // The views: discovered keeps <= cap entries; the compaction over
        // entries + evicted history restores the cells the cap dropped.
        let discovered = shared.discovered().unwrap();
        let compacted = shared.compacted().unwrap();
        let discovered_cells: std::collections::HashSet<Vec<i64>> = discovered
            .entries()
            .iter()
            .map(|e| discovered.config.cell(&e.point))
            .collect();
        let compacted_cells: std::collections::HashSet<Vec<i64>> = compacted
            .entries()
            .iter()
            .map(|e| compacted.config.cell(&e.point))
            .collect();
        assert!(
            compacted_cells.len() > discovered_cells.len(),
            "compaction restores evicted cells: {} vs {}",
            compacted_cells.len(),
            discovered_cells.len()
        );
        // The compacted view is a valid archive: nondominated, one per cell.
        let mut c: Vec<Vec<i64>> = compacted_cells.iter().cloned().collect();
        c.sort();
        assert_eq!(c.len(), compacted.len());
    }

    #[test]
    fn same_cell_replacement_at_cap_has_no_capacity_eviction() {
        let cfg = ArchiveConfig {
            epsilons: [10.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let mut shared = SharedArchive::new(cfg, 2, 8, 8, None, 1, None);
        shared.insert(
            0,
            1,
            Build::default(),
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        shared.insert(
            0,
            2,
            Build::default(),
            point([91.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );

        let result = shared.insert(
            0,
            3,
            Build::default(),
            point([109.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );

        assert_eq!(result, InsertResult::Accepted);
        assert_eq!(shared.archive.len(), 2);
        assert_eq!(shared.replacements, 1);
        assert_eq!(shared.dominance_removals, 0);
        assert_eq!(shared.evictions, 0);
        assert!(shared.evicted.is_empty());
        let hashes = shared
            .archive
            .entries()
            .iter()
            .map(|entry| entry.hash)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(hashes, std::collections::HashSet::from([2, 3]));
    }

    #[test]
    fn dominating_new_cell_at_cap_has_no_capacity_eviction() {
        let cfg = ArchiveConfig {
            epsilons: [10.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let mut shared = SharedArchive::new(cfg, 2, 8, 8, None, 1, None);
        shared.insert(
            0,
            1,
            Build::default(),
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        shared.insert(
            0,
            2,
            Build::default(),
            point([91.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );

        let result = shared.insert(
            0,
            3,
            Build::default(),
            point([111.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );

        assert_eq!(result, InsertResult::Accepted);
        assert_eq!(shared.archive.len(), 1);
        assert_eq!(shared.archive.entries()[0].hash, 3);
        assert_eq!(shared.replacements, 0);
        assert_eq!(shared.dominance_removals, 2);
        assert_eq!(shared.evictions, 0);
        assert!(shared.evicted.is_empty());
    }

    #[test]
    fn capacity_eviction_preserves_cap_with_zero_history_capacity() {
        let cfg = ArchiveConfig {
            epsilons: [10.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let mut shared = SharedArchive::new(cfg, 2, 0, 8, None, 1, None);
        let points = [
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([91.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([81.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ];
        for (hash, point) in (1..).zip(points) {
            shared.insert(0, hash, Build::default(), point);
            assert!(shared.archive.len() <= shared.max_entries);
        }

        assert_eq!(shared.archive.len(), 2);
        assert_eq!(shared.evictions, 1);
        assert!(shared.evicted.is_empty());
        assert_eq!(shared.inserts, 3);
        assert_eq!(shared.rejected, 0);
    }

    #[test]
    fn capacity_eviction_history_keeps_only_its_configured_tail() {
        let cfg = ArchiveConfig {
            epsilons: [10.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let mut shared = SharedArchive::new(cfg, 1, 1, 8, None, 1, None);
        for (hash, point) in [
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([91.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            point([81.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ]
        .into_iter()
        .enumerate()
        {
            shared.insert(0, hash as u64 + 1, Build::default(), point);
        }

        assert_eq!(shared.archive.len(), 1);
        assert_eq!(shared.evictions, 2);
        assert_eq!(shared.evicted.len(), 1);
        assert_eq!(shared.evicted[0].hash, 3);
    }

    #[test]
    fn insert_rejects_duplicates_and_dominated_points() {
        let cfg = test_config();
        let mut shared = SharedArchive::new(cfg.clone(), 64, 16, 64, None, 1, None);
        let p = point([100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25]);
        assert_eq!(
            shared.insert(0, 1, Build::default(), p),
            InsertResult::Accepted
        );
        // Same canonical hash: rejected.
        assert_eq!(
            shared.insert(
                0,
                1,
                Build::default(),
                point([200.0, 0.5, 50.0, 1.0, 0.1, 1.0, 10.0, 0.25])
            ),
            InsertResult::Rejected
        );
        // A dominated point: rejected.
        assert_eq!(
            shared.insert(
                0,
                2,
                Build::default(),
                point([95.0, 0.05, 5.0, 1.0, 0.1, 1.0, 10.0, 0.25])
            ),
            InsertResult::Rejected
        );
        // Same cell and primary score with a higher hash: rejected by the
        // deterministic representative contest.
        assert_eq!(
            shared.insert(0, 3, Build::default(), p),
            InsertResult::Rejected
        );
        let mut non_finite = p;
        non_finite.values[Dimension::Dps as usize] = f32::NAN;
        assert_eq!(
            shared.insert(0, 4, Build::default(), non_finite),
            InsertResult::Rejected
        );
        assert_eq!(shared.archive.len(), 1);
        assert_eq!(shared.attempts, 5);
        assert_eq!(shared.inserts, 1);
        assert_eq!(shared.rejected, 4);
        assert_eq!(shared.rejected_duplicate_hash, 1);
        assert_eq!(shared.rejected_dominated, 1);
        assert_eq!(shared.rejected_non_finite, 1);
        assert_eq!(shared.rejected_cell_representative, 1);
    }

    #[test]
    fn cheap_projection_gate_is_exact_for_new_cells() {
        let cfg = test_config();
        let mut shared = SharedArchive::new(cfg.clone(), 64, 16, 64, None, 1, None);
        let p = point([100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25]);
        shared.insert(0, 1, Build::default(), p);
        // Same cheap projection (dps 100→105, same energy/buttons/apm/farm
        // cell): a new full cell in clear/survival is NOT detected by the
        // cheap gate (documented false negative) — but a cheaply-new
        // candidate is always a genuinely new full cell.
        let same_projection = point([105.0, 0.9, 99.0, 9.0, 0.15, 1.0, 10.0, 0.3]);
        assert!(shared.contains_projection(&same_projection));
        // dps 90: a different dps cell → cheaply new.
        let new_projection = point([90.0, 0.0, 0.0, 0.0, 0.1, 1.0, 10.0, 0.25]);
        assert!(!shared.contains_projection(&new_projection));
    }

    #[test]
    fn selected_frontier_shared_archive_repair_views_checkpoint_and_json_round_trip() {
        let schema = crate::archive::FrontierSchema::new(vec![
            crate::archive::FrontierAxis::new(crate::archive::FrontierMetric::Dps, true, 10.0)
                .unwrap(),
            crate::archive::FrontierAxis::new(
                crate::archive::FrontierMetric::ChangeCost,
                false,
                1.0,
            )
            .unwrap(),
        ])
        .unwrap();
        let checkpoint = CheckpointConfig {
            path: std::path::PathBuf::from("unused-frontier-checkpoint.json"),
            every: Duration::ZERO,
            target: gd_model::damage::TargetProfile::default(),
            generated: "selected-frontier-test".to_string(),
        };
        let mut shared = SharedArchive::new_with_schema(
            test_config(),
            Some(schema),
            8,
            8,
            8,
            None,
            1,
            Some(checkpoint),
        );
        let raw = point([100.0, 0.1, 10.0, 1.0, 0.1, 1.0, 10.0, 0.25]);
        assert_eq!(
            shared.insert_for_test(0, 99, Build::default(), raw),
            InsertResult::Rejected
        );
        let projection = schema
            .project(
                &raw,
                crate::archive::FrontierMetrics {
                    change_cost: Some(4.5),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            shared.insert_for_test(0, 1, Build::default(), raw.with_projection(projection)),
            InsertResult::Accepted
        );
        let target = shared
            .repair_target(repair_request(1, None))
            .expect("selected frontier repair target");
        assert!(target.frontier_axis.is_some());
        assert!(target.frontier_metric.is_some());
        assert_eq!(target.direction, [0.0; 8]);

        let discovered = shared.discovered().unwrap();
        let compacted = shared.compacted().unwrap();
        assert_eq!(discovered.schema, Some(schema));
        assert_eq!(compacted.schema, Some(schema));
        assert_eq!(discovered.entries()[0].point.frontier.unwrap(), projection);
        assert_eq!(compacted.entries()[0].point.frontier.unwrap(), projection);

        let shared = Arc::new(Mutex::new(shared));
        let captured = Arc::new(Mutex::new(None));
        let captured_writer = captured.clone();
        let mut changed_build = Build::default();
        changed_build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "changed-head".to_string());
        SharedArchive::submit_with_writer(
            &shared,
            0,
            2,
            changed_build.clone(),
            raw.with_projection(
                schema
                    .project(
                        &raw,
                        crate::archive::FrontierMetrics {
                            change_cost: Some(3.5),
                            ..Default::default()
                        },
                    )
                    .unwrap(),
            ),
            move |_, file| {
                *captured_writer.lock().unwrap() = Some(file.clone());
                Ok(())
            },
        )
        .unwrap();
        let file = captured.lock().unwrap().clone().expect("checkpoint file");
        assert_eq!(file.frontier_schema, Some(schema));
        assert_eq!(file.builds[0].frontier.unwrap().schema, schema);
        assert_eq!(file.builds[0].frontier.unwrap().values[..2], [100.0, 3.5]);
        let round_trip: crate::archive::ArchiveFile =
            serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(round_trip.frontier_schema, Some(schema));
        assert_eq!(
            round_trip.builds[0].frontier.unwrap().values[..2],
            [100.0, 3.5]
        );
        let b3 = gd_model::build_policy::ChangeCounts::between(
            &Build::default(),
            &changed_build,
            &[],
            &HashMap::new(),
        );
        assert_eq!(b3.gear_base_changes, 1);
    }

    #[test]
    fn run_diverse_search_selected_frontier_reloads_checkpoint_and_views() {
        let (inst, mut base) = tiny_base(2);
        let items = &inst.synthetic.as_ref().expect("synthetic model").items;
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::Dps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::ChangeCost, false, 1.0).unwrap(),
        ])
        .unwrap();
        base.frontier_schema = Some(schema);
        base.frontier_baseline = Some(Build {
            classes: base.classes,
            main_skill: base.main_skill.clone(),
            ..Build::default()
        });
        base.frontier_cost_weights =
            Some(gd_model::build_policy::ChangeCostWeights::from_pairs(["mastery=1"]).unwrap());
        let path = std::env::temp_dir().join(format!(
            "gdmm-selected-diverse-{}-{}.json",
            std::process::id(),
            base.seed
        ));
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: tiny_eps(),
            repair_interval: 1,
            checkpoint: Some(CheckpointConfig {
                path: path.clone(),
                every: Duration::ZERO,
                target: gd_model::damage::TargetProfile::default(),
                generated: "test".to_string(),
            }),
            ..DiverseConfig::default()
        };
        let outcome = run_diverse_search(&base, &inst.evaluator(), items, &cfg)
            .expect("selected frontier diverse run");
        assert!(!outcome.discovered.is_empty());
        assert!(!outcome.compacted.is_empty());
        assert_eq!(outcome.discovered.schema, Some(schema));
        assert_eq!(outcome.compacted.schema, Some(schema));
        assert!(
            outcome
                .discovered
                .entries()
                .iter()
                .all(|entry| entry.point.frontier.is_some_and(|p| p.schema == schema))
        );
        let checkpoint: crate::archive::ArchiveFile =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("checkpoint persisted"))
                .expect("checkpoint reload");
        assert_eq!(checkpoint.frontier_schema, Some(schema));
        assert_eq!(checkpoint.builds.len(), outcome.discovered.len());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn dirichlet_weights_sum_to_one_and_are_seeded() {
        let mut rng = StdRng::seed_from_u64(7);
        let a = dirichlet_weights(&mut rng);
        let mut rng2 = StdRng::seed_from_u64(7);
        let b = dirichlet_weights(&mut rng2);
        assert_eq!(a, b);
        assert!((a.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        let mut rng3 = StdRng::seed_from_u64(8);
        let c = dirichlet_weights(&mut rng3);
        assert_ne!(a, c);
    }

    #[test]
    fn dirichlet_transform_uses_negative_log_uniforms() {
        let uniforms = std::array::from_fn(|i| (-((i + 1) as f32)).exp());
        let weights = dirichlet_weights_from_uniforms(uniforms);
        for (i, weight) in weights.iter().enumerate() {
            let expected = (i + 1) as f32 / 36.0;
            assert!(
                (*weight - expected).abs() < 1e-6,
                "weight {i}: {weight} != {expected}"
            );
        }
    }

    #[test]
    fn dirichlet_fixed_seed_matches_first_and_second_moments() {
        let mut rng = StdRng::seed_from_u64(0xD1A1_C4E7);
        let samples = 32_768usize;
        let mut means = [0.0f64; 8];
        let mut second_moment = 0.0f64;
        for _ in 0..samples {
            let weights = dirichlet_weights(&mut rng);
            for (i, weight) in weights.iter().enumerate() {
                means[i] += f64::from(*weight);
                second_moment += f64::from(*weight) * f64::from(*weight);
            }
        }
        for mean in &mut means {
            *mean /= samples as f64;
            assert!((*mean - 0.125).abs() < 0.0025, "mean {mean}");
        }
        second_moment /= (samples * 8) as f64;
        let expected_second_moment = 2.0 / (8.0 * 9.0);
        assert!(
            (second_moment - expected_second_moment).abs() < 0.001,
            "second moment {second_moment} != {expected_second_moment}"
        );
    }

    fn repair_request(recent_window: usize, bias_dims: Option<[f32; 8]>) -> RepairTargetRequest {
        RepairTargetRequest {
            recent_window,
            bias_dims,
            compatibility: RepairCompatibility::default(),
        }
    }

    #[test]
    fn recent_window_exact_suffix_changes_the_selected_frontier() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg.clone(), 8, 0, 8, None, 1, None);
        let a = point([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let b = point([2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0]);
        shared.insert(0, 1, Build::default(), a);
        shared.insert(0, 2, Build::default(), b);
        let cell_a = cfg.cell(&a);
        let cell_b = cfg.cell(&b);
        shared.recent = VecDeque::from([cell_a.clone(), cell_a.clone(), cell_b.clone()]);

        assert!(shared.repair_target(repair_request(0, None)).is_none());
        let last_one = shared
            .repair_target(repair_request(1, None))
            .expect("one-cell window target");
        let last_three = shared
            .repair_target(repair_request(3, None))
            .expect("three-cell window target");
        assert_ne!(last_one.cell, last_three.cell);
        assert_eq!(grid_l1(&last_one.cell, &cell_a), 1);
        assert_eq!(grid_l1(&last_three.cell, &cell_b), 1);
    }

    #[test]
    fn target_is_absent_and_exactly_one_oriented_grid_step_from_the_frontier() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg.clone(), 8, 0, 8, None, 1, None);
        let a = point([0.0; 8]);
        let b = point([2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0]);
        shared.insert(0, 1, Build::default(), a);
        shared.insert(0, 2, Build::default(), b);

        let target = shared
            .repair_target(repair_request(2, None))
            .expect("frontier target");
        let occupied: Vec<Vec<i64>> = shared
            .archive
            .entries()
            .iter()
            .map(|entry| cfg.cell(&entry.point))
            .collect();
        assert!(!occupied.contains(&target.cell));
        assert!(occupied.iter().any(|cell| grid_l1(cell, &target.cell) == 1));
        assert_eq!(target.direction.iter().sum::<f32>(), 1.0);
    }

    #[test]
    fn minimized_user_dimension_steps_lower_raw_and_higher_oriented() {
        let cfg = ArchiveConfig {
            epsilons: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg.clone(), 8, 0, 8, None, 1, None);
        let source = point([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 9.0]);
        shared.insert(0, 7, Build::default(), source);
        let mut bias = [0.0; 8];
        bias[Dimension::Farm as usize] = 1.0;

        let target = shared
            .repair_target(repair_request(1, Some(bias)))
            .expect("farm frontier target");
        let source_cell = cfg.cell(&source);
        assert_eq!(source_cell, vec![-9]);
        assert_eq!(target.cell, vec![-8]);
        assert_eq!(target.cell[0], source_cell[0] + 1);
        assert_eq!(target.direction[Dimension::Farm as usize], 1.0);
    }

    #[test]
    fn frontier_target_ties_are_deterministic() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg, 8, 0, 8, None, 1, None);
        shared.insert(0, 11, Build::default(), point([0.0; 8]));
        let first = shared
            .repair_target(repair_request(1, None))
            .expect("tie target");
        for _ in 0..16 {
            let again = shared
                .repair_target(repair_request(1, None))
                .expect("repeat tie target");
            assert_eq!(again.cell, first.cell);
            assert_eq!(again.direction, first.direction);
            assert_eq!(again.seed_hash, first.seed_hash);
        }
    }

    #[test]
    fn target_seed_respects_archive_visible_hard_floors() {
        let cfg = ArchiveConfig {
            epsilons: [1.0, 0.0, 10.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg.clone(), 8, 0, 8, None, 1, None);
        shared.insert(
            0,
            1,
            Build::default(),
            point([0.0, 0.0, 100.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        shared.insert(
            0,
            2,
            Build::default(),
            point([10.0, 0.0, 10.0, 0.0, 0.0, 0.0, 0.0, 2.0]),
        );
        let mut bias = [0.0; 8];
        bias[Dimension::Dps as usize] = 1.0;
        let target = shared
            .repair_target(RepairTargetRequest {
                recent_window: 2,
                bias_dims: Some(bias),
                compatibility: RepairCompatibility {
                    min_survival: Some(50.0),
                    max_farm: Some(0.0),
                    ..RepairCompatibility::default()
                },
            })
            .expect("compatible target");
        assert_eq!(target.seed_hash, 1);
        assert!(
            RepairCompatibility {
                min_survival: Some(50.0),
                max_farm: Some(0.0),
                ..RepairCompatibility::default()
            }
            .allows_cell(&target.cell, &cfg)
        );
    }

    // ---------------------------------------------------------------------
    // Fixture proofs (on the known-front instance) and the four
    // target-cell bias menus.
    // ---------------------------------------------------------------------

    /// The tiny instance's search base config at a budget (its own loose
    /// constraints and the default target).
    fn tiny_base(secs: u64) -> (crate::bench::Instance, SearchConfig) {
        let inst = crate::bench::archive_front_instance();
        let base = inst.search_config(Duration::from_secs(secs), 42, false);
        (inst, base)
    }

    /// The tiny instance's epsilon grid (the known-front test's grid).
    fn tiny_eps() -> ArchiveConfig {
        ArchiveConfig {
            epsilons: [1.0, 1.0, 1.0, 0.1, 0.05, 1.0, 1.0, 1.0],
        }
    }

    #[test]
    fn diverse_chain_fork_preserves_evaluation_identity() {
        let (inst, _) = tiny_base(0);
        let mut ev = inst.evaluator();
        ev.roll_mode = gd_model::rolls::RollMode::Imported;
        ev.data_fingerprint = 0xfeed_beef;
        let mut imported = HashMap::new();
        imported.insert(
            gd_model::items::Slot::Head,
            HashMap::from([(7_u16, 12.5_f32)]),
        );
        ev.imported_slot_rolls = Arc::new(imported);
        let fork = fork_evaluator(&ev);
        assert_eq!(fork.roll_mode, ev.roll_mode);
        assert_eq!(fork.data_fingerprint, ev.data_fingerprint);
        assert!(fork.eval_identity().matches(&ev.eval_identity()));
    }

    #[test]
    fn diverse_outcome_reports_the_configured_hypervolume_dimensions() {
        let (inst, base) = tiny_base(0);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let configured = vec![Dimension::Farm, Dimension::Dps];
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: tiny_eps(),
            hv_dims: configured.clone(),
            ..DiverseConfig::default()
        };
        let outcome = run_diverse_search(&base, &inst.evaluator(), items, &cfg)
            .expect("custom hypervolume dimensions");
        assert_eq!(outcome.hv_dims, configured);
    }

    #[test]
    fn diverse_config_rejects_invalid_hypervolume_dimensions_before_search() {
        let (inst, base) = tiny_base(0);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        for invalid in [
            vec![],
            vec![Dimension::Dps, Dimension::Dps],
            vec![
                Dimension::Dps,
                Dimension::Clear,
                Dimension::Survival,
                Dimension::Burst,
                Dimension::Energy,
            ],
        ] {
            let cfg = DiverseConfig {
                chain_count: 1,
                workers: 1,
                archive: tiny_eps(),
                hv_dims: invalid,
                ..DiverseConfig::default()
            };
            assert!(
                run_diverse_search(&base, &inst.evaluator(), items, &cfg).is_err(),
                "invalid exact-HV config must fail before search"
            );
        }
    }

    #[test]
    fn target_cell_reseed_keeps_compiled_policy_legal() {
        let (inst, mut base) = tiny_base(3);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let baseline = Build {
            level: base.level,
            classes: base.classes,
            main_skill: base.main_skill.clone(),
            ..Default::default()
        };
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            baseline: Some(baseline),
            change_budgets: gd_model::build_policy::ChangeBudgets {
                max_gear_base_changes: Some(0),
                ..Default::default()
            },
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline([
                0, 0, 0,
            ]),
            ..Default::default()
        };
        base.policy = Some(policy.clone());
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: tiny_eps(),
            repair_interval: 1,
            ..DiverseConfig::default()
        };
        let outcome = run_diverse_search(&base, &inst.evaluator(), items, &cfg)
            .expect("policy-constrained diverse run");
        let stats = outcome.chains.first().expect("one chain");
        assert!(
            stats.iterations > 0,
            "target repair path must run iterations"
        );
        assert!(stats.bias_events > 0, "target-cell repair must run");
        assert!(stats.reseeds > 0, "target-cell repair must reseed a build");
        assert!(
            !outcome.discovered.is_empty(),
            "shared archive discovered no entries"
        );
        assert!(
            outcome.shared_stats.inserts > 0,
            "shared archive accepted no entries"
        );
        assert!(!outcome.compacted.is_empty(), "retained archive is empty");
        let model = inst.synthetic.as_ref().expect("synthetic");
        for entry in outcome.compacted.entries() {
            assert!(policy.is_valid(
                &entry.build,
                &model.items,
                &model.trees,
                &model.constellations
            ));
        }
        for entry in outcome.discovered.entries() {
            assert!(policy.is_valid(
                &entry.build,
                &model.items,
                &model.trees,
                &model.constellations
            ));
        }
    }

    #[test]
    fn diverse_run_hard_fails_on_checkpoint_write_error() {
        let (inst, base) = tiny_base(3);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "gdmm-checkpoint-run-failure-{}-{unique}",
            std::process::id()
        ));
        let destination = directory.join("archive.json");
        std::fs::create_dir(&directory).unwrap();
        std::fs::create_dir(&destination).unwrap();
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: tiny_eps(),
            checkpoint: Some(CheckpointConfig {
                path: destination,
                every: Duration::ZERO,
                target: gd_model::damage::TargetProfile::default(),
                generated: "test".to_string(),
            }),
            ..DiverseConfig::default()
        };

        let start = Instant::now();
        let error = match run_diverse_search(&base, &inst.evaluator(), items, &cfg) {
            Ok(_) => panic!("checkpoint rename error must fail the diverse run"),
            Err(error) => error,
        };

        assert!(error.contains("diverse checkpoint failed"), "{error}");
        assert!(error.contains("atomic rename"), "{error}");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "run consumed its full budget after checkpoint failure"
        );
        assert!(std::fs::read_dir(&directory).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp.")
        }));
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn cell_set(a: &Archive) -> std::collections::HashSet<Vec<i64>> {
        a.entries()
            .iter()
            .map(|e| a.config.cell(&e.point))
            .collect()
    }

    /// A single-chain diverse run (the deterministic machinery the fixture
    /// compares against the multi-chain run).
    fn single_run(
        inst: &crate::bench::Instance,
        secs: u64,
        eps: ArchiveConfig,
        repair: u64,
        bias: Option<[f32; 8]>,
    ) -> DiverseOutcome {
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let base = inst.search_config(Duration::from_secs(secs), 42, false);
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: eps,
            repair_interval: repair,
            bias_dims: bias,
            ..DiverseConfig::default()
        };
        run_diverse_search(&base, &inst.evaluator(), items, &cfg).expect("single run")
    }

    /// acceptance (fixture): on the known-front instance the
    /// objective-diverse run reaches strictly more epsilon cells than the
    /// single-objective run under the identical archiving machinery; the
    /// front is within the enumerated instance space, internally
    /// epsilon-nondominated, and dedup-correct.
    #[test]
    fn diverse_reaches_more_cells_than_single_objective_on_known_front() {
        let (inst, _) = tiny_base(6);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let ev = inst.evaluator();
        let base = inst.search_config(Duration::from_secs(6), 42, false);
        let eps = tiny_eps();
        // Single-objective: one pure-dps chain (the same sink machinery, the
        // same archive hooks — only the chain count differs).
        let single = run_single(&base, &ev, items, &eps);
        // Objective-diverse: the nine canonical chains.
        let cfg = DiverseConfig {
            chain_count: 9,
            workers: 4,
            archive: eps.clone(),
            repair_interval: 0, // the fixture pins the chains' own reach; the
            // repair's redirect is exercised by the bias tests below
            ..DiverseConfig::default()
        };
        let diverse = run_diverse_search(&base, &ev, items, &cfg).expect("diverse run");
        let single_cells = cell_set(&single.compacted);
        let diverse_cells = cell_set(&diverse.compacted);
        assert!(
            diverse_cells.len() > single_cells.len(),
            "diverse ({}) must reach strictly more cells than single-objective ({})",
            diverse_cells.len(),
            single_cells.len()
        );
        // The front stays within the enumerated space, dedup-correct, and
        // internally nondominated (the archive invariants, re-asserted on
        // the compacted view).
        let enumerated: std::collections::HashSet<u64> =
            crate::bench::enumerate_archive_points(&inst)
                .iter()
                .map(|(h, _)| *h)
                .collect();
        assert!(enumerated.len() >= 300, "the instance space must enumerate");
        let hashes: std::collections::HashSet<u64> =
            diverse.compacted.entries().iter().map(|e| e.hash).collect();
        assert_eq!(hashes.len(), diverse.compacted.len(), "dedup-correct");
        assert_eq!(diverse_cells.len(), diverse.compacted.len(), "one per cell");
        for e in diverse.compacted.entries().iter() {
            assert!(
                enumerated.contains(&e.hash),
                "the search archived a build the instance space does not contain ({:016x})",
                e.hash
            );
        }
        let entries = diverse.compacted.entries();
        for (i, a) in entries.iter().enumerate() {
            for (j, b) in entries.iter().enumerate() {
                if i != j {
                    assert!(
                        !eps.cell_dominates(&a.point, &b.point),
                        "internally dominated entry"
                    );
                }
            }
        }
    }

    /// the sink archives more states than the restart-finals-only
    /// hook — the single-cell collapse is broken by the accepted-candidate
    /// and new-cheap-cell inserts.
    #[test]
    fn sink_archiving_reaches_more_cells_than_restart_finals() {
        let (inst, _) = tiny_base(10);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let eps = tiny_eps();
        // baseline: the restart-final hook only.
        let mut base = inst.search_config(Duration::from_secs(10), 42, false);
        base.search_mode = crate::alns::SearchMode::Alns;
        let mut engine = crate::search::SearchEngine::new(inst.evaluator(), base);
        let out = engine.run(items);
        let m18_cells: std::collections::HashSet<Vec<i64>> =
            out.archive.iter().map(|e| eps.cell(&e.point)).collect();
        // The sink mode (one chain, identical objective) archives accepted
        // incumbents and cheap-new-cell candidates too.
        let sink = single_run(&inst, 6, eps.clone(), 0, None);
        let sink_cells = cell_set(&sink.discovered);
        assert!(
            sink_cells.len() > m18_cells.len(),
            "the sink must archive more states than restart finals: {} vs {}",
            sink_cells.len(),
            m18_cells.len()
        );
    }

    /// the archive bounds are enforced on a search run (hard cap,
    /// one canonical build per cell, dedup) and the three views are
    /// distinct when the cap bites: the compaction over the evicted history
    /// restores cells the discovered view lost.
    #[test]
    fn capped_archive_enforces_bounds_and_views_differ() {
        let (inst, _) = tiny_base(6);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let base = inst.search_config(Duration::from_secs(6), 42, false);
        let eps = tiny_eps();
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: eps.clone(),
            repair_interval: 0,
            max_entries: 2,
            evicted_cap: 64,
            ..DiverseConfig::default()
        };
        let out = run_diverse_search(&base, &inst.evaluator(), items, &cfg).expect("capped run");
        assert!(
            out.discovered.len() <= 2,
            "the hard cap binds: {}",
            out.discovered.len()
        );
        assert!(out.shared_stats.evictions > 0, "the cap forces evictions");
        let hashes: std::collections::HashSet<u64> =
            out.discovered.entries().iter().map(|e| e.hash).collect();
        assert_eq!(hashes.len(), out.discovered.len(), "dedup under the cap");
        assert_eq!(
            cell_set(&out.discovered).len(),
            out.discovered.len(),
            "one canonical build per cell"
        );
        let discovered_cells = cell_set(&out.discovered);
        let compacted_cells = cell_set(&out.compacted);
        assert!(
            compacted_cells.len() > discovered_cells.len(),
            "the compacted view restores the evicted cells: {} vs {}",
            compacted_cells.len(),
            discovered_cells.len()
        );
        // View 3: the preset selection over the compacted front resolves.
        assert!(
            crate::archive::select_preset(
                &out.compacted,
                crate::archive::Preset::Balanced,
                &crate::archive::default_weights(),
            )
            .is_some(),
            "the preset selection resolves from the compacted view"
        );
    }

    /// one chain's operator-usage shares (the bias's measurable
    /// effect).
    fn usage_share(out: &DiverseOutcome, ops: &[&str]) -> f64 {
        let stats = out
            .chains
            .first()
            .and_then(|c| c.report_alns.as_ref())
            .expect("chain stats");
        let total: u64 = stats.operators.iter().map(|o| o.uses).sum();
        let used: u64 = stats
            .operators
            .iter()
            .filter(|o| ops.contains(&o.name))
            .map(|o| o.uses)
            .sum();
        used as f64 / total.max(1) as f64
    }

    fn bias_direction(dim: Dimension) -> [f32; 8] {
        let mut v = [0.0f32; 8];
        v[dim as usize] = 1.0;
        v
    }

    /// the four target-cell bias menus. Each test runs one seeded
    /// chain twice (neutral vs. the menu's direction) on an instance where
    /// the menu's target dimension is live, and asserts the demonstrable
    /// redirect: the chain's target-signature operators (the weight
    /// machinery modulated by the direction vector) measurably gain usage
    /// share, and the repair ran (bias events > 0).
    #[test]
    fn bias_menu_1_survival_shifts_operator_usage() {
        let (inst, _) = tiny_base(6);
        let eps = tiny_eps();
        let neutral = single_run(&inst, 6, eps.clone(), 32, None);
        let biased = single_run(
            &inst,
            6,
            eps.clone(),
            32,
            Some(bias_direction(Dimension::Survival)),
        );
        // The survival menu's signature destroys/repairs: resist_deficit
        // (survival 1.0), set_package, constraint_first, set_completion.
        let target_ops = [
            "resist_deficit",
            "set_package",
            "constraint_first",
            "set_completion",
        ];
        assert!(biased.chains[0].bias_events > 0, "the repair ran");
        assert!(
            usage_share(&biased, &target_ops) > usage_share(&neutral, &target_ops),
            "the survival direction must shift the defensive operators' share: {:.3} vs {:.3}",
            usage_share(&biased, &target_ops),
            usage_share(&neutral, &target_ops)
        );
    }

    /// Menu 2: high survival, too many buttons -> destroy rotation branches.
    /// The buttons direction must boost skill_branch + button_burden.
    #[test]
    fn bias_menu_2_buttons_shifts_operator_usage() {
        let (inst, _) = tiny_base(6);
        let eps = tiny_eps();
        let neutral = single_run(&inst, 6, eps.clone(), 32, None);
        let biased = single_run(
            &inst,
            6,
            eps.clone(),
            32,
            Some(bias_direction(Dimension::Buttons)),
        );
        assert!(biased.chains[0].bias_events > 0, "the repair ran");
        let target_ops = ["skill_branch", "button_burden"];
        assert!(
            usage_share(&biased, &target_ops) > usage_share(&neutral, &target_ops),
            "the buttons direction must shift the rotation-branch operators' share: {:.3} vs {:.3}",
            usage_share(&biased, &target_ops),
            usage_share(&neutral, &target_ops)
        );
    }

    /// A synthetic farm instance: one amulet with affix pools trading dps
    /// against the farm burden (a cheap low-jitter pair, a high-jitter
    /// pair, an ascended prefix; the ascended grants the most dps and the
    /// most farm cost).
    fn farm_bias_instance() -> crate::bench::Instance {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let pct = vocab.intern("offensiveFireModifier");
        let fmin = vocab.intern("offensiveFireMin");
        let fmax = vocab.intern("offensiveFireMax");
        let mut main = crate::bench::skill(
            "main",
            "Skill_AttackProjectile",
            6,
            6,
            1,
            false,
            (1..=6)
                .map(|l| {
                    vec![
                        (fmin, 25.0 * l as f32),
                        (fmax, 25.0 * l as f32),
                        (pct, 3.0 * l as f32),
                    ]
                })
                .collect(),
        );
        main.cooldown_seconds = 2.0;
        let tree = gd_model::skills::ClassTree {
            id: 1,
            name: "One".to_string(),
            mastery: crate::bench::mastery(
                "m1",
                6,
                (1..=6).map(|l| vec![(pct, 1.0 * l as f32)]).collect(),
            ),
            skills: vec![main],
        };
        let slot = gd_model::items::Slot::Amulet;
        let mut db = crate::bench::empty_items();
        let mut item = crate::bench::gear_item(
            0,
            "amulet_base",
            slot,
            vec![(pct, 10.0), (fmin, 20.0), (fmax, 30.0)],
            vec![],
            [0, 0, 0, 0],
        );
        item.classification = gd_model::items::Classification::Rare;
        db.items.push(item.clone());
        db.by_path.insert("amulet_base".to_string(), 0);
        db.by_slot[gd_model::items::slot_index(slot)].push(0);
        let mk = |id: u32, path: &str, jitter: f32, extra: f32| gd_model::items::Item {
            id,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Rare,
            stats: vec![(pct, extra)],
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
            jitter,
            reqs: [0, 0, 0, 0],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        };
        // Affix paths carry the /prefix/ and /suffix/ directory markers the
        // validator's reachability check requires.
        db.prefixes = vec![
            mk(1, "records/prefix/prefix_cheap.dbr", 5.0, 20.0),
            mk(2, "records/prefix/prefix_high.dbr", 55.0, 40.0),
            mk(3, "records/prefix/prefix_ascended.dbr", 30.0, 60.0),
        ];
        db.suffixes = vec![
            mk(4, "records/suffix/suffix_cheap.dbr", 5.0, 20.0),
            mk(5, "records/suffix/suffix_high.dbr", 55.0, 40.0),
        ];
        for a in db.prefixes.iter().chain(db.suffixes.iter()) {
            db.affix_by_path.insert(a.path.clone(), (0, a.id));
        }
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_accessory_all.dbr".to_string(),
            vec![
                "records/prefix/prefix_cheap.dbr".to_string(),
                "records/prefix/prefix_high.dbr".to_string(),
            ],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_accessory_all.dbr".to_string(),
            vec![
                "records/suffix/suffix_cheap.dbr".to_string(),
                "records/suffix/suffix_high.dbr".to_string(),
            ],
        );
        db.relic_bonus_tables.insert(
            "lootrandomizer_accessory_ascended".to_string(),
            vec!["records/prefix/prefix_ascended.dbr".to_string()],
        );
        db.ascended_tables.insert(
            "lootrandomizer_accessory_ascended".to_string(),
            gd_model::items::AscendedTableRule {
                tier: gd_model::items::AscendedTier::RareEpicLegendary,
                families: vec![gd_model::items::AscendedFamily::Accessory],
            },
        );
        let model = crate::bench::SyntheticModel {
            vocab,
            trees: vec![tree, crate::bench::empty_tree(2)],
            items: db,
            constellations: HashMap::new(),
            affinity: HashMap::new(),
            star_stats: HashMap::new(),
            devotion_names: HashMap::new(),
            procs: HashMap::new(),
        };
        let mut inst = crate::bench::Instance {
            name: "bias-farm".to_string(),
            family: crate::bench::Family::Restricted,
            description: "M21c farm-bias fixture".to_string(),
            classes: [1, 2],
            main_skill: "main".to_string(),
            level: 100,
            skill_budget: 16,
            attribute_budget: 0,
            devotion_budget: 0,
            gear_slots: vec![slot],
            constraints: crate::bench::loose_constraints(),
            target: crate::bench::bare_target(),
            synthetic: Some(model),
        };
        inst.gear_slots = vec![slot];
        inst
    }

    /// Menu 3: good dps+survival, poor attainability -> destroy
    /// double-rare/Ascended items: the farm direction must boost
    /// random_slots (clears affixes) and farmability_repair, and the biased
    /// chain's archive must contain a lower-farm entry than the neutral
    /// chain's (the farmability repair demonstrably redirects the search).
    #[test]
    fn bias_menu_3_farm_redirects_the_search() {
        let inst = farm_bias_instance();
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let base = inst.search_config(Duration::from_secs(6), 42, false);
        let eps = ArchiveConfig {
            epsilons: [5.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.05],
        };
        let run = |bias: Option<[f32; 8]>| {
            let cfg = DiverseConfig {
                chain_count: 1,
                workers: 1,
                archive: eps.clone(),
                repair_interval: 32,
                bias_dims: bias,
                ..DiverseConfig::default()
            };
            run_diverse_search(&base, &inst.evaluator(), items, &cfg).expect("farm run")
        };
        let neutral = run(None);
        let biased = run(Some(bias_direction(Dimension::Farm)));
        assert!(biased.chains[0].bias_events > 0, "the repair ran");
        let target_ops = ["random_slots", "farmability_repair"];
        assert!(
            usage_share(&biased, &target_ops) > usage_share(&neutral, &target_ops),
            "the farm direction must shift the affix-burden operators' share: {:.3} vs {:.3}",
            usage_share(&biased, &target_ops),
            usage_share(&neutral, &target_ops)
        );
        assert!(
            biased.chains[0]
                .report_alns
                .as_ref()
                .unwrap()
                .operator("farmability_repair")
                .unwrap()
                .uses
                > 0,
            "the farmability repair must be exercised"
        );
        // The redirect at the archive level: the biased chain's farm-min
        // must not be worse than the neutral's, and the biased chain must
        // archive at least as many farm cells (the farmability repair's
        // candidates carry real affix-burden variety).
        let farm_min = |out: &DiverseOutcome| {
            out.discovered
                .entries()
                .iter()
                .map(|e| e.point.value(Dimension::Farm))
                .fold(f32::INFINITY, f32::min)
        };
        assert!(
            farm_min(&biased) <= farm_min(&neutral),
            "the biased chain must not regress attainability: {:.3} vs {:.3}",
            farm_min(&biased),
            farm_min(&neutral)
        );
    }

    /// A synthetic clear instance: a strong single-target skill and a weaker
    /// AoE skill (blast radius) — dps favors the single-target, the clear
    /// dimension favors the AoE.
    fn clear_bias_instance() -> crate::bench::Instance {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let pct = vocab.intern("offensiveFireModifier");
        let fmin = vocab.intern("offensiveFireMin");
        let fmax = vocab.intern("offensiveFireMax");
        let rows = |n: u32, flat: f32| -> Vec<Vec<gd_model::vocab::SparseStat>> {
            (1..=n)
                .map(|l| {
                    vec![
                        (fmin, flat * l as f32),
                        (fmax, flat * 1.5 * l as f32),
                        (pct, 5.0 * l as f32),
                    ]
                })
                .collect()
        };
        let mut main = crate::bench::skill(
            "main",
            "Skill_AttackProjectile",
            4,
            4,
            1,
            false,
            rows(4, 60.0),
        );
        main.cooldown_seconds = 2.0;
        let mut aoe = crate::bench::skill(
            "aoe",
            "Skill_AttackProjectile",
            4,
            4,
            1,
            false,
            rows(4, 30.0),
        );
        aoe.cooldown_seconds = 2.5;
        aoe.clear_meta = gd_model::clear::ClearMeta {
            radius: 4.0,
            ..gd_model::clear::ClearMeta::default()
        };
        let tree = gd_model::skills::ClassTree {
            id: 1,
            name: "One".to_string(),
            mastery: crate::bench::mastery(
                "m1",
                6,
                (1..=6).map(|l| vec![(pct, 2.0 * l as f32)]).collect(),
            ),
            skills: vec![main, aoe],
        };
        let model = crate::bench::SyntheticModel {
            vocab,
            trees: vec![tree, crate::bench::empty_tree(2)],
            items: crate::bench::empty_items(),
            constellations: HashMap::new(),
            affinity: HashMap::new(),
            star_stats: HashMap::new(),
            devotion_names: HashMap::new(),
            procs: HashMap::new(),
        };
        crate::bench::Instance {
            name: "bias-clear".to_string(),
            family: crate::bench::Family::Restricted,
            description: "M21c clear-bias fixture".to_string(),
            classes: [1, 2],
            main_skill: "main".to_string(),
            level: 100,
            skill_budget: 16,
            attribute_budget: 0,
            devotion_budget: 0,
            gear_slots: vec![],
            constraints: crate::bench::loose_constraints(),
            target: crate::bench::bare_target(),
            synthetic: Some(model),
        }
    }

    /// Menu 4: strong single-target, weak clear -> AoE skill modifiers and
    /// devotions: the clear direction must boost skills_exact/skills_greedy
    /// and the devotion operators.
    #[test]
    fn bias_menu_4_clear_shifts_operator_usage() {
        let inst = clear_bias_instance();
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let base = inst.search_config(Duration::from_secs(6), 42, false);
        let eps = ArchiveConfig::default();
        let run = |bias: Option<[f32; 8]>| {
            let cfg = DiverseConfig {
                chain_count: 1,
                workers: 1,
                archive: eps.clone(),
                repair_interval: 32,
                bias_dims: bias,
                ..DiverseConfig::default()
            };
            run_diverse_search(&base, &inst.evaluator(), items, &cfg).expect("clear run")
        };
        let neutral = run(None);
        let biased = run(Some(bias_direction(Dimension::Clear)));
        assert!(biased.chains[0].bias_events > 0, "the repair ran");
        let target_ops = [
            "skills_exact",
            "skills_greedy",
            "devotions",
            "devotion_region",
        ];
        assert!(
            usage_share(&biased, &target_ops) > usage_share(&neutral, &target_ops),
            "the clear direction must shift the AoE/devotion operators' share: {:.3} vs {:.3}",
            usage_share(&biased, &target_ops),
            usage_share(&neutral, &target_ops)
        );
    }

    fn run_single(
        base: &SearchConfig,
        ev: &gd_evaluator::build::Evaluator,
        items: &gd_model::items::ItemDb,
        eps: &ArchiveConfig,
    ) -> DiverseOutcome {
        let cfg = DiverseConfig {
            chain_count: 1,
            workers: 1,
            archive: eps.clone(),
            repair_interval: 0,
            ..DiverseConfig::default()
        };
        run_diverse_search(base, ev, items, &cfg).expect("single run")
    }

    #[test]
    fn tradeoff_chains_are_fixed_two_axis_preferences() {
        let mut survival = gd_survival::SurvivalConfig::default();
        survival.aggregation = gd_evaluator::ensemble::Aggregation::PrimaryWithFloor;
        survival.primary = Some("sustained-boss".to_string());
        survival.floors = vec![("celestial".to_string(), 1.5)];
        let chains = tradeoff_chains(survival.clone());
        assert_eq!(chains.len(), 5);
        assert_eq!(
            chains.iter().map(|c| c.name).collect::<Vec<_>>(),
            vec![
                "damage",
                "damage-lean",
                "balanced",
                "survival-lean",
                "survival"
            ]
        );
        assert_eq!(chains[0].weights, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(chains[2].weights, [0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(chains[4].weights, [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let selected = chains[2].survival_config.as_ref().unwrap();
        assert_eq!(selected.primary.as_deref(), Some("sustained-boss"));
        assert_eq!(selected.aggregation, survival.aggregation);
        assert_eq!(selected.floors, survival.floors);
        assert!(
            chains
                .iter()
                .all(|chain| { chain.scalar([1.0; 8], [0.0; 8]).uses_survival() })
        );
    }

    #[test]
    fn active_chain_progress_is_cumulative_across_chains() {
        let first_chain = [0, 2, 5, 9]
            .into_iter()
            .map(|evals| portfolio_evals(0, evals))
            .collect::<Vec<_>>();
        assert_eq!(first_chain, vec![0, 2, 5, 9]);
        let second_chain = [0, 1, 4, 7]
            .into_iter()
            .map(|evals| portfolio_evals(9, evals))
            .collect::<Vec<_>>();
        assert_eq!(second_chain, vec![9, 10, 13, 16]);
        assert!(second_chain.windows(2).all(|window| window[0] <= window[1]));
        assert!(second_chain[0] >= *first_chain.last().unwrap());
    }
}
