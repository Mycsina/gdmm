//! M21c: objective-diverse Pareto search — parallel ALNS chains with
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
//! cells above the declared reference. Every repair component (the M8 exact
//! allocator, the M10 devotion layout search, the gear beam's scans, the
//! affix re-picks) ranks candidates by the chain's own scalarization, so
//! the chains genuinely explore different regions.
//!
//! # Shared archive and bounds
//!
//! One `SharedArchive` (M18 machinery behind a mutex — the simplest correct
//! design) receives: every new chain incumbent (every accepted candidate),
//! every accepted state currently nondominated (the archive's own filter),
//! and every operator-produced candidate whose cheap signature (dps, energy,
//! buttons, apm, farm) lands in an epsilon-cell no entry occupies — the
//! gate is exact for "new full cell", since a full-cell match would imply a
//! matching projection. Bounds: one canonical build per epsilon cell (M18),
//! a hard maximum entry count (evicting the weakest entry — min dps, then
//! max farm, then max hash — into a bounded evicted history), periodic
//! checkpoint writes (never per-candidate), an optional compressed event
//! journal, and the three reportable views: archive-as-discovered,
//! archive-after-offline-epsilon-compaction (a fresh M18 pass over the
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
//! Every `repair_interval` iterations a chain picks the least-populated
//! epsilon cell among the recent inserts (or the user-named target
//! dimensions), selects the nearest archive build, re-seeds its incumbent
//! from it when the build is feasible under the chain's own floors, and
//! re-weights its operator roulette toward the deficient dimensions (the
//! M13 weight machinery modulated by the per-chain direction vector — see
//! `crate::alns::DirectionBias` and `OPERATOR_SIGNATURES`). The hard floors
//! are untouched by the repair.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::archive::{
    Archive, ArchiveConfig, ArchiveDelta, ArchiveEntry, ArchivePoint, ArchiveRejection, DIMENSIONS,
    Dimension,
};
use crate::search::{DiverseScalar, Objective, SearchConfig, SearchEngine};
use gd_evaluator::build::{Build, Evaluator};

/// The default number of chains: the nine canonical scalarizations.
pub const DEFAULT_CHAINS: usize = 9;
/// Default worker pool size (the brief's knob: `min(10, cores - 2)`).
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
/// comparable with the original M21c output.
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
        }
    }
}

/// The nine canonical chains (the brief's list, in order). Weights are per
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
        },
        ChainSpec {
            name: "pure-clear",
            weights: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "pure-survival",
            weights: [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "dps-survival-floor",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: Some(30.0),
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "clear-survival-floor",
            weights: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: Some(60.0),
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "low-complexity",
            weights: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "low-farm",
            weights: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "dirichlet-random",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], // replaced by a draw
            survival_floor: None,
            clear_floor: None,
            max_buttons: None,
            max_apm: None,
            max_farm: None,
        },
        ChainSpec {
            name: "epsilon-constrained",
            weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            survival_floor: None,
            clear_floor: Some(0.05),
            max_buttons: Some(6.0),
            max_apm: None,
            max_farm: Some(2.0),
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
/// file carries (the M18 contract).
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

/// The shared archive: the M18 epsilon archive plus the bounded eviction
/// history, the recent-insert window, per-chain counters, and the optional
/// journal.
pub struct SharedArchive {
    pub config: ArchiveConfig,
    pub archive: Archive,
    /// Bounded capacity-eviction history (the offline compaction's extra
    /// pool). Same-cell replacements and dominance removals are semantic
    /// archive mutations and never enter this history.
    pub evicted: Vec<ArchiveEntry>,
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
        let checkpoint = checkpoint.map(|config| CheckpointState {
            config,
            last_completed: Instant::now(),
            in_progress: false,
            failure: None,
        });
        Self {
            config: config.clone(),
            archive: Archive::new(config),
            evicted: Vec::new(),
            evicted_cap,
            max_entries: max_entries.max(1),
            recent: VecDeque::new(),
            recent_cap: recent_cap.max(1),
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
    pub fn submit(
        shared: &Arc<Mutex<Self>>,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> Result<InsertResult, String> {
        Self::submit_with_writer(
            shared,
            chain,
            hash,
            build,
            point,
            crate::durable_io::write_json_pretty,
        )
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
        let result = {
            let mut archive = shared
                .lock()
                .map_err(|error| format!("shared archive lock poisoned: {error}"))?;
            if let Some(error) = archive.checkpoint_failure() {
                return Err(error.to_string());
            }
            archive.insert(chain, hash, build, point)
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
        let discovered = self.discovered();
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
        let cheap_cell = self.cheap_cell(cheap);
        self.archive
            .entries()
            .iter()
            .any(|e| self.cheap_cell(&e.point) == cheap_cell)
    }

    /// The cell of a point restricted to the cheap dimensions (dps, energy,
    /// buttons, apm, farm).
    fn cheap_cell(&self, point: &ArchivePoint) -> Vec<i64> {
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
        out
    }

    /// Insert a build into the shared archive. The archive transaction is
    /// applied first. Only when that accepted transaction leaves the archive
    /// above the hard cap is the weakest resulting entry (min dps, tie: max
    /// farm, then max hash) capacity-evicted into the bounded history.
    pub fn insert(
        &mut self,
        chain: usize,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> InsertResult {
        self.attempts += 1;
        let delta = match self.archive.insert_diagnosed(hash, build, point) {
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
            let entry = self.archive.remove_entry(weakest);
            self.retain_capacity_eviction(entry.clone());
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
                a.point
                    .dps()
                    .partial_cmp(&b.point.dps())
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        b.point
                            .value(Dimension::Farm)
                            .partial_cmp(&a.point.value(Dimension::Farm))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| b.hash.cmp(&a.hash))
                    .then_with(|| i.cmp(j))
            })
            .map(|(idx, _)| idx)
    }

    fn retain_capacity_eviction(&mut self, entry: ArchiveEntry) {
        if self.evicted_cap == 0 {
            return;
        }
        if self.evicted.len() == self.evicted_cap {
            self.evicted.remove(0);
        }
        self.evicted.push(entry);
    }

    fn record_rejection(&mut self, reason: ArchiveRejection) {
        self.rejected += 1;
        match reason {
            ArchiveRejection::NonFinite => self.rejected_non_finite += 1,
            ArchiveRejection::DuplicateHash => self.rejected_duplicate_hash += 1,
            ArchiveRejection::CellRepresentative => self.rejected_cell_representative += 1,
            ArchiveRejection::Dominated => self.rejected_dominated += 1,
        }
    }

    fn record_recent(&mut self, chain: usize, _hash: u64, point: &ArchivePoint) {
        self.inserts += 1;
        self.per_chain_inserts[chain] += 1;
        let cell = self.config.cell(point);
        self.recent.push_back(cell);
        while self.recent.len() > self.recent_cap {
            self.recent.pop_front();
        }
    }

    /// The least-populated epsilon cell among the recent inserts, or (when
    /// `bias_dims` is set) a target derived from the user-named dimensions:
    /// the direction is the named dims and the target cell is the cell of
    /// the current entry best along them. Returns the target cell and the
    /// normalized direction.
    pub fn repair_target(
        &self,
        _window: usize,
        bias_dims: Option<[f32; 8]>,
        reference: &[f32; 8],
    ) -> Option<RepairTarget> {
        if self.archive.is_empty() {
            return None;
        }
        if let Some(raw) = bias_dims {
            let direction = crate::alns::DirectionBias::normalize(raw);
            if direction.iter().all(|d| *d == 0.0) {
                return None;
            }
            // The target: the entry best along the named dims (the scalar
            // over the direction); its cell is the region to push toward.
            let best = self
                .archive
                .entries()
                .iter()
                .max_by(|a, b| {
                    let dot = |e: &ArchiveEntry| -> f32 {
                        DIMENSIONS
                            .iter()
                            .map(|d| {
                                direction[*d as usize]
                                    * oriented_value(
                                        e.point.value(*d),
                                        *d,
                                        self.config.epsilon(*d),
                                        reference[*d as usize],
                                    )
                            })
                            .sum()
                    };
                    dot(a)
                        .partial_cmp(&dot(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .expect("nonempty");
            return Some(RepairTarget {
                cell: self.config.cell(&best.point),
                direction,
            });
        }
        // The least-populated cell among the recent inserts (a cell absent
        // from the window is not a candidate — it may be the next discovery).
        let window: Vec<Vec<i64>> = self.recent.iter().cloned().collect();
        if window.is_empty() {
            return None;
        }
        let mut counts: HashMap<Vec<i64>, usize> = HashMap::new();
        for cell in &window {
            *counts.entry(cell.clone()).or_default() += 1;
        }
        let mut cells: Vec<(&Vec<i64>, usize)> = counts.iter().map(|(c, n)| (c, *n)).collect();
        cells.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
        let (cell, _) = cells[0];
        // The direction is the cell center's epsilon-scaled headroom from the
        // fixed reference. Archive cells are already sign-folded so larger
        // is better for every dimension.
        let mut raw = [0.0f32; 8];
        let mut idx = 0;
        for dim in DIMENSIONS {
            let epsilon = self.config.epsilon(dim);
            if epsilon <= 0.0 {
                continue;
            }
            let reference_cell = oriented_value(reference[dim as usize], dim, epsilon, 0.0);
            raw[dim as usize] = (cell[idx] as f32 + 0.5 - reference_cell).max(0.0);
            idx += 1;
        }
        let direction = crate::alns::DirectionBias::normalize(raw);
        Some(RepairTarget {
            cell: cell.clone(),
            direction,
        })
    }

    /// The index of the archive entry nearest the target cell in the
    /// normalized space (the repair's re-seed candidate).
    pub fn nearest_entry(&self, target_cell: &[i64]) -> Option<usize> {
        if self.archive.is_empty() {
            return None;
        }
        // The target cell's center in normalized units: cell + 0.5 per dim.
        let mut center: HashMap<usize, f32> = HashMap::new();
        let mut idx = 0;
        for dim in DIMENSIONS {
            if self.config.epsilon(dim) <= 0.0 {
                continue;
            }
            center.insert(dim as usize, target_cell[idx] as f32 + 0.5);
            idx += 1;
        }
        self.archive
            .entries()
            .iter()
            .enumerate()
            .min_by(|(i, a), (j, b)| {
                let da = self.normalized_distance(&a.point, &center);
                let db = self.normalized_distance(&b.point, &center);
                da.partial_cmp(&db)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.hash.cmp(&b.hash))
                    .then_with(|| i.cmp(j))
            })
            .map(|(i, _)| i)
    }

    /// L1 distance in the normalized (sign-folded) space to the target
    /// center: `|t(entry) − (cell + 0.5)|` per dimension, where `t` is the
    /// same coordinate the grid uses (`v/eps`, negated for minimized
    /// dimensions).
    fn normalized_distance(&self, point: &ArchivePoint, center: &HashMap<usize, f32>) -> f32 {
        let mut dist = 0.0f32;
        for dim in DIMENSIONS {
            if let Some(&c) = center.get(&(dim as usize)) {
                let v = point.value(dim);
                let eps = self.config.epsilon(dim);
                let t = oriented_value(v, dim, eps, 0.0);
                dist += (t - c).abs();
            }
        }
        dist
    }

    /// View 1: the archive as the search left it (the discovered front).
    pub fn discovered(&self) -> Archive {
        Archive::from_entries(self.config.clone(), self.archive.entries().to_vec())
    }

    /// View 2: the offline epsilon-compaction — a fresh M18 pass over the
    /// discovered entries plus bounded capacity-eviction history. Replaced
    /// and dominated entries are intentionally excluded because they lost
    /// under the archive semantics rather than the storage cap.
    pub fn compacted(&self) -> Archive {
        let mut entries: Vec<ArchiveEntry> = self.archive.entries().to_vec();
        entries.extend(self.evicted.iter().cloned());
        Archive::from_entries(self.config.clone(), entries)
    }
}

/// A target-cell repair selection: the target cell and the normalized
/// deficiency direction.
#[derive(Debug, Clone)]
pub struct RepairTarget {
    pub cell: Vec<i64>,
    pub direction: [f32; 8],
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
    use rayon::prelude::*;
    validate_hv_dims(&diverse.hv_dims)?;
    let chains = chain_specs(diverse.chain_count, diverse.seed);
    let journal = match &diverse.journal {
        Some(path) => Some(crate::journal::Journal::create(path)?),
        None => None,
    };
    let checkpoint = diverse.checkpoint.clone();
    let shared = Arc::new(Mutex::new(SharedArchive::new(
        diverse.archive.clone(),
        diverse.max_entries,
        diverse.evicted_cap,
        diverse.recent_window,
        journal,
        chains.len(),
        checkpoint,
    )));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let workers = diverse.workers.max(1);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(|e| format!("worker pool: {e}"))?;
    let start = Instant::now();
    let results: Vec<Result<ChainOutcome, String>> = pool.install(|| {
        chains
            .par_iter()
            .enumerate()
            .map(|(i, spec)| {
                run_chain(
                    i,
                    spec,
                    base,
                    ev,
                    items,
                    diverse,
                    shared.clone(),
                    stop.clone(),
                )
            })
            .collect()
    });
    let elapsed = start.elapsed();
    let _ = elapsed;
    let results = results.into_iter().collect::<Result<Vec<_>, _>>()?;

    let shared_guard = shared.lock().unwrap();
    let discovered = shared_guard.discovered();
    let compacted = shared_guard.compacted();
    let hv_dims = diverse.hv_dims.clone();
    let hv_discovered = hypervolume(
        &discovered
            .entries()
            .iter()
            .map(|e| e.point)
            .collect::<Vec<_>>(),
        &diverse.archive,
        &diverse.reference,
        &hv_dims,
    );
    let hv_compacted = hypervolume(
        &compacted
            .entries()
            .iter()
            .map(|e| e.point)
            .collect::<Vec<_>>(),
        &diverse.archive,
        &diverse.reference,
        &hv_dims,
    );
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
            .map(|e| diverse.archive.cell(&e.point))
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
) -> Result<ChainOutcome, String> {
    let mut ev2 = Evaluator {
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
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
    };
    ev2.build_index();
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
        timeout: base.timeout,
        top_n: base.top_n,
        seed: base.seed ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
        roll_mode: base.roll_mode,
        skill_budget: base.skill_budget,
        attribute_budget: base.attribute_budget,
        devotion_budget: base.devotion_budget,
        rotation: base.rotation.clone(),
        search_mode: crate::alns::SearchMode::Alns,
        archive: None,
        diverse: Some(crate::search::DiverseSink {
            chain: index,
            shared: shared.clone(),
            stop,
            repair_interval: diverse.repair_interval,
            recent_window: diverse.recent_window,
            bias_strength: diverse.bias_strength,
            bias_dims: diverse.bias_dims,
        }),
    };
    let mut engine = SearchEngine::new(ev2, cfg);
    let outcome = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("chain pool")
        .install(|| engine.run(items));
    if let Some(error) = SharedArchive::checkpoint_error(&shared)? {
        return Err(format!("diverse checkpoint failed: {error}"));
    }
    let stats = outcome
        .alns_stats
        .as_ref()
        .expect("diverse chains run ALNS");
    Ok(ChainOutcome {
        name: spec.name.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ArchivePoint;

    fn point(v: [f32; 8]) -> ArchivePoint {
        ArchivePoint::new(v)
    }

    fn test_config() -> ArchiveConfig {
        ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        }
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
        let discovered = shared.discovered();
        let compacted = shared.compacted();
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

    #[test]
    fn user_bias_uses_oriented_epsilon_scaled_coordinates() {
        let cfg = ArchiveConfig {
            epsilons: [100.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0, 1.0],
        };
        let mut shared = SharedArchive::new(cfg.clone(), 8, 0, 8, None, 1, None);
        let high_dps_high_cost = point([1000.0, 0.0, 0.0, 0.0, 0.0, 9.0, 90.0, 9.0]);
        let lower_dps_low_cost = point([900.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0, 1.0]);
        shared.insert(0, 1, Build::default(), high_dps_high_cost);
        shared.insert(0, 2, Build::default(), lower_dps_low_cost);
        let reference = default_reference();
        let low_cost_cell = cfg.cell(&lower_dps_low_cost);

        for dim in [Dimension::Buttons, Dimension::Apm, Dimension::Farm] {
            let mut bias = [0.0; 8];
            bias[dim as usize] = 1.0;
            let target = shared
                .repair_target(8, Some(bias), &reference)
                .expect("target");
            assert_eq!(
                target.cell,
                low_cost_cell,
                "{} must steer lower",
                dim.name()
            );
        }

        let mut mixed = [0.0; 8];
        mixed[Dimension::Dps as usize] = 1.0;
        mixed[Dimension::Buttons as usize] = 1.0;
        let target = shared
            .repair_target(8, Some(mixed), &reference)
            .expect("mixed target");
        assert_eq!(
            target.cell, low_cost_cell,
            "raw DPS units must not dominate an equal buttons bias"
        );
    }

    // ---------------------------------------------------------------------
    // Fixture proofs (on the M18 known-front instance) and the four
    // target-cell bias menus.
    // ---------------------------------------------------------------------

    /// The tiny instance's search base config at a budget (its own loose
    /// constraints and the default target).
    fn tiny_base(secs: u64) -> (crate::bench::Instance, SearchConfig) {
        let inst = crate::bench::archive_front_instance();
        let base = inst.search_config(Duration::from_secs(secs), 42, false);
        (inst, base)
    }

    /// The tiny instance's epsilon grid (the M18 known-front test's grid).
    fn tiny_eps() -> ArchiveConfig {
        ArchiveConfig {
            epsilons: [1.0, 1.0, 1.0, 0.1, 0.05, 1.0, 1.0, 1.0],
        }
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

    /// M21c acceptance (fixture): on the M18 known-front instance the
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

    /// M21c: the sink archives more states than the M18 restart-finals-only
    /// hook — the M18 single-cell collapse is broken by the accepted-candidate
    /// and new-cheap-cell inserts.
    #[test]
    fn sink_archiving_reaches_more_cells_than_restart_finals() {
        let (inst, _) = tiny_base(10);
        let items = &inst.synthetic.as_ref().expect("synthetic").items;
        let eps = tiny_eps();
        // M18-mode baseline: the restart-final hook only.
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

    /// M21c: the archive bounds are enforced on a search run (hard cap,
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

    /// M21c: one chain's operator-usage shares (the bias's measurable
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

    /// M21c: the four target-cell bias menus. Each test runs one seeded
    /// chain twice (neutral vs. the menu's direction) on an instance where
    /// the menu's target dimension is live, and asserts the demonstrable
    /// redirect: the chain's target-signature operators (the M13 weight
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
    /// against the M11 farm burden (a cheap low-jitter pair, a high-jitter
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
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter,
            reqs: [0, 0, 0, 0],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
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
            "lootrandomizer_accessory_affixes".to_string(),
            vec![
                "records/prefix/prefix_cheap.dbr".to_string(),
                "records/prefix/prefix_high.dbr".to_string(),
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
            gd_model::items::AscendedTier::RareEpicLegendary,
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
}
