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
/// config supplies the timeout and constraints, and its evaluation budget
/// is split across the chains. Each chain uses its own scalarization.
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
    let custom_portfolio = custom_chains.is_some();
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
    let workers = diverse.workers.max(crate::parallel::available_workers());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(|e| format!("worker pool: {e}"))?;
    let start = Instant::now();
    // Run all chains concurrently so each chain gets the full wall-clock window.
    let chain_timeout = base.timeout;
    let chain_budgets = base
        .budget_evals
        .map(|budget| allocate_chain_budget(budget, chains.len()));
    let chains_done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let per_chain_evals: Arc<Vec<std::sync::atomic::AtomicU64>> = Arc::new(
        (0..chains.len())
            .map(|_| std::sync::atomic::AtomicU64::new(0))
            .collect(),
    );
    let results: Vec<Result<ChainOutcome, String>> = pool.install(|| {
        chains
            .par_iter()
            .enumerate()
            .map(|(index, chain)| {
                let result = run_chain(
                    index,
                    chain,
                    base,
                    ev,
                    items,
                    diverse,
                    shared.clone(),
                    stop.clone(),
                    policy_override,
                    custom_portfolio,
                    chain_timeout,
                    chain_budgets.as_ref().map(|budgets| budgets[index]),
                    Arc::clone(&per_chain_evals),
                    Arc::clone(&chains_done),
                    progress.clone(),
                    chains.len(),
                );
                if let Ok(report) = &result {
                    per_chain_evals[index]
                        .store(report.candidate_evals, std::sync::atomic::Ordering::Relaxed);
                    let done = chains_done.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                    let evals = sum_chain_evals(&per_chain_evals);
                    if let Some(progress) = &progress
                        && let Ok(mut snapshot) = progress.lock()
                    {
                        *snapshot = Some(PortfolioProgress {
                            chains_completed: done,
                            chains_total: chains.len(),
                            active_chain: None,
                            evals,
                        });
                    }
                }
                result
            })
            .collect()
    });
    let elapsed = start.elapsed();
    let _ = elapsed;
    crate::flush_evaluation_cache();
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

fn sum_chain_evals(counters: &[std::sync::atomic::AtomicU64]) -> u64 {
    counters.iter().fold(0u64, |acc, c| {
        acc.saturating_add(c.load(std::sync::atomic::Ordering::Relaxed))
    })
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
    per_chain_evals: Arc<Vec<std::sync::atomic::AtomicU64>>,
    chains_done: Arc<std::sync::atomic::AtomicUsize>,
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
        point_budgets: base.point_budgets,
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
        use_disk_eval_cache: true,
        diverse: Some(crate::search::DiverseSink {
            chain: index,
            shared: shared.clone(),
            stop: stop.clone(),
            repair_interval: diverse.repair_interval,
            recent_window: diverse.recent_window,
            bias_strength: diverse.bias_strength,
            bias_dims: diverse.bias_dims,
            confidence_gate,
        }),
        search_source: base.search_source.clone(),
    };
    let mut engine = SearchEngine::try_new(ev2, cfg)?.with_stop(stop);
    let monitor_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let monitor = progress.map(|progress| {
        let engine_evals = engine.evals_used_counter();
        let per_chain_evals = Arc::clone(&per_chain_evals);
        let chains_done = Arc::clone(&chains_done);
        let done = Arc::clone(&monitor_done);
        std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                let current = engine_evals.load(std::sync::atomic::Ordering::Relaxed);
                per_chain_evals[index].store(current, std::sync::atomic::Ordering::Relaxed);
                let total_evals = sum_chain_evals(&per_chain_evals);
                let completed = chains_done.load(std::sync::atomic::Ordering::Acquire);
                if let Ok(mut snapshot) = progress.lock() {
                    *snapshot = Some(PortfolioProgress {
                        chains_completed: completed,
                        chains_total,
                        evals: total_evals,
                        active_chain: Some(index),
                    });
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    });
    let outcome = if confidence_gate {
        // Product chains run in order inside the portfolio pool. Their
        // independent candidate evaluations use that same worker budget.
        engine.run(items)
    } else {
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("chain pool")
            .install(|| engine.run(items))
    };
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
    use crate::archive::ArchivePoint;
    use gd_model::build_spec::Build;

    fn point(v: [f32; 8]) -> ArchivePoint {
        ArchivePoint::new(v)
    }

    fn test_config() -> ArchiveConfig {
        ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        }
    }

    #[test]
    fn ordinary_diverse_search_splits_the_evaluation_budget() {
        let fixture = crate::bench::archive_front_instance();
        let ev = fixture.evaluator();
        let mut base = fixture.search_config(Duration::from_secs(5), 42, false);
        base.budget_evals = Some(1);
        let diverse = DiverseConfig {
            chain_count: 2,
            workers: 1,
            ..DiverseConfig::default()
        };

        let outcome = run_diverse_search(&base, &ev, ev.items, &diverse).unwrap();
        assert_eq!(outcome.chains.len(), 2);
        assert!(outcome.chains[0].candidate_evals > 0);
        assert_eq!(outcome.chains[1].initializations_started, 0);
        assert_eq!(outcome.chains[1].candidate_evals, 0);
    }

    #[test]
    fn product_preferences_project_only_damage_and_selected_survival() {
        use gd_evaluator::ensemble::Aggregation;
        use gd_evaluator::quality::Difficulty;
        use gd_survival::{ScenarioSpec, SurvivalConfig};

        let survival = SurvivalConfig {
            scenarios: vec![ScenarioSpec {
                name: "selected",
                weight: 2.0,
            }],
            aggregation: Aggregation::PrimaryWithFloor,
            primary: Some("selected".into()),
            floors: vec![("selected".into(), 3.5)],
            difficulty: Difficulty::Ultimate,
        };
        let chains = tradeoff_chains_with_scales(survival.clone(), [2.0, 4.0]);

        assert_eq!(chains.len(), 5);
        let expected_weights = [
            [2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [1.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [0.5, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        ];
        for (chain, weights) in chains.iter().zip(expected_weights) {
            assert_eq!(chain.weights, weights);
            assert_eq!(chain.survival_floor, None);
            assert_eq!(chain.clear_floor, None);

            let scalar = chain.scalar([1.0; 8], [0.0; 8]);
            assert_eq!(scalar.weights, weights);
            let selected = scalar.survival_config.expect("selected ensemble");
            assert_eq!(selected.scenarios.len(), 1);
            assert_eq!(selected.scenarios[0].name, "selected");
            assert_eq!(selected.scenarios[0].weight, 2.0);
            assert_eq!(selected.aggregation, Aggregation::PrimaryWithFloor);
            assert_eq!(selected.primary.as_deref(), Some("selected"));
            assert_eq!(selected.floors, vec![("selected".into(), 3.5)]);
            assert_eq!(selected.difficulty, Difficulty::Ultimate);
            assert_eq!(scalar.survival_floor, None);
        }
    }

    /// A synthetic farm instance: one amulet with affix pools trading dps
    /// against the farm burden (a cheap low-jitter pair, a high-jitter
    /// pair, an ascended prefix; the ascended grants the most dps and the
    /// most farm cost).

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
}
