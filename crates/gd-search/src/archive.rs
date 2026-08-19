//! M18: the Pareto archive over the objective dimensions (epsilon-dominance
//! grid) plus the user-facing selection rules (presets).
//!
//! # Dimensions
//!
//! Every final (constraint-feasible) build the search produces is inserted
//! into the archive; the archive keeps the epsilon-nondominated set. The
//! eight dimensions span the objective surface the prior milestones
//! introduced:
//!
//! | dim | direction | source | default epsilon |
//! |---|---|---|---|
//! | `dps` | max | the objective's primary DPS (M15 aggregates / the configured target) | 500 |
//! | `clear` | max | M15 aggregated clear score (default ensemble, clear profiles) | 0.05 |
//! | `survival` | max | M17 worst-scenario TTW-with-sustain (capped at the 300 s horizon) | 3.0 s |
//! | `burst` | max | M17 worst-scenario burst-window survival margin: life / 99th-percentile burst damage | 0.25 |
//! | `energy` | max | sustained surplus ratio `(regen − cost) / max(regen, cost, 1)` | 0.1 |
//! | `buttons` | min | A button-burden: allocated rotation buttons | 1.0 |
//! | `apm` | min | A estimated presses per minute | 10.0 |
//! | `farm` | min | M11 attainability proxy: affix + jitter burden (see `farmability_score`) | 0.25 |
//!
//! Minimized dimensions enter the grid normalized (`-floor(v/eps)`), so the
//! epsilon-dominance relation is uniformly "componentwise ≥ with at least
//! one strict" on the normalized cells.
//!
//! # Insertion (epsilon-dominance archive, Laumanns-style)
//!
//! Each point is mapped to a grid cell (`floor(v/eps)` per dimension,
//! eps <= 0 dimensions are ignored as degenerate). A point is rejected when
//! an archive member's cell dominates its cell; it removes members whose
//! cell it dominates; within a cell at most one representative survives,
//! chosen by the primary dimension (max `dps`, tie: lower canonical hash).
//! Semantic duplicates are rejected by the M12 canonical build hash (exact
//! structural equality on hash match). The relation is a partial order over
//! cells, so the archive is insertion-order independent (pinned by tests).
//!
//! # Selection rules (presets)
//!
//! The archive replaces the old scalar objectives: every user-facing
//! selection is a documented rule over the archive's raw values.
//!
//! - `dps`: the archive extremum on `dps` (tie: max `survival`, then min
//!   `farm`, then lower hash).
//! - `balanced`: the weighted selection maximizing
//!   `Σ w_d · norm_d` over the archive, where `norm_d` is the min-max
//!   normalization of dimension `d` across the archive. Maximized dimensions
//!   use `(v - lo) / (hi - lo)`, minimized dimensions use
//!   `(hi - v) / (hi - lo)`, and degenerate dimensions normalize to 1.0;
//!   default weights are 1.0 per dimension. This is the documented
//!   knee/weighted point the M17-deprecated scalar `--objective balanced` now
//!   maps to.
//! - `celestial-killer`: max `dps` among entries with `survival >= 30.0`
//!   (the worst-scenario TTW floor; 30 s of celestial-class survivability).
//! - `campaign-clear`: max `clear` among entries with `survival >= 60.0`.
//! - `survivalist`: max `survival` (tie: max `burst`, then min
//!   `buttons + apm`, then max `dps`).
//!
//! # Output
//!
//! `--archive <path>` writes the full front as JSON (`ArchiveFile`); the
//! `gdmm archive` command re-reads it and renders a table or CSV over a
//! dimension subset.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use gd_evaluator::build::{Build, Evaluator};
use gd_model::damage::TargetProfile;
use gd_model::items;

/// The eight archive dimensions, in the canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    /// Primary-objective DPS (maximize).
    Dps,
    /// M15 aggregated clear score (maximize).
    Clear,
    /// M17 worst-scenario TTW-with-sustain, capped at the horizon
    /// (maximize).
    Survival,
    /// M17 worst-scenario burst-window survival margin (maximize).
    Burst,
    /// Sustained energy surplus ratio (maximize).
    Energy,
    /// Allocated rotation buttons (minimize).
    Buttons,
    /// Estimated presses per minute (minimize).
    Apm,
    /// M11 attainability proxy: affix + roll-jitter burden (minimize).
    Farm,
}

pub const DIMENSIONS: [Dimension; 8] = [
    Dimension::Dps,
    Dimension::Clear,
    Dimension::Survival,
    Dimension::Burst,
    Dimension::Energy,
    Dimension::Buttons,
    Dimension::Apm,
    Dimension::Farm,
];

impl Dimension {
    pub fn name(self) -> &'static str {
        match self {
            Self::Dps => "dps",
            Self::Clear => "clear",
            Self::Survival => "survival",
            Self::Burst => "burst",
            Self::Energy => "energy",
            Self::Buttons => "buttons",
            Self::Apm => "apm",
            Self::Farm => "farm",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        DIMENSIONS.iter().copied().find(|d| d.name() == name)
    }

    /// Whether more is better for this dimension.
    pub fn is_maximized(self) -> bool {
        !matches!(self, Self::Buttons | Self::Apm | Self::Farm)
    }

    /// The default epsilon (absolute units; see the module docs for the
    /// calibration notes).
    pub fn default_epsilon(self) -> f32 {
        match self {
            Self::Dps => 500.0,
            Self::Clear => 0.05,
            Self::Survival => 3.0,
            Self::Burst => 0.25,
            Self::Energy => 0.1,
            Self::Buttons => 1.0,
            Self::Apm => 10.0,
            Self::Farm => 0.25,
        }
    }
}

/// Normalize a raw dimension value to selection desirability in `[0, 1]`.
/// A larger result is always better, irrespective of the raw dimension's
/// direction. An archive-wide constant dimension contributes its full weight.
fn normalized_selection_value(dim: Dimension, value: f32, lo: f32, hi: f32) -> f32 {
    if hi <= lo {
        1.0
    } else if dim.is_maximized() {
        (value - lo) / (hi - lo)
    } else {
        (hi - value) / (hi - lo)
    }
}

/// The balanced selection's smoothing floor (M22): the effective weight of a
/// dimension is `w / (normalized value + KNEE_SMOOTHING)`, bounding how much
/// any single dimension's weight can outvote the others. A dimension at the
/// top of its range contributes at most `w / (1 + KNEE_SMOOTHING)`; a
/// collapsed dimension's effective weight rises to `w / KNEE_SMOOTHING`, so
/// the knee cannot ride one dimension while a baseline dimension collapses
/// below its influence floor. 0.1 is one tenth of the normalized value
/// range, calibrated on the Grenado showcase front (survival weight 3
/// collapsed the knee's dps to the bottom decile of 1,752-102,380).
pub const KNEE_SMOOTHING: f32 = 0.1;

/// The values of one build along the eight dimensions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArchivePoint {
    pub values: [f32; 8],
}

impl ArchivePoint {
    pub fn new(values: [f32; 8]) -> Self {
        Self { values }
    }

    pub fn value(&self, dim: Dimension) -> f32 {
        self.values[dim as usize]
    }

    pub fn dps(&self) -> f32 {
        self.value(Dimension::Dps)
    }

    /// All values finite (a NaN/inf build never enters the archive).
    pub fn is_finite(&self) -> bool {
        self.values.iter().all(|v| v.is_finite())
    }
}

/// Epsilon configuration: one epsilon per dimension. An epsilon <= 0 marks
/// the dimension degenerate (skipped by the grid; such dimensions neither
/// separate cells nor dominate).
#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    pub epsilons: [f32; 8],
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            epsilons: DIMENSIONS.map(Dimension::default_epsilon),
        }
    }
}

impl ArchiveConfig {
    pub fn epsilon(&self, dim: Dimension) -> f32 {
        self.epsilons[dim as usize]
    }

    /// The grid cell of a point: `floor(v/eps)` for maximized dimensions,
    /// `-floor(v/eps)` for minimized ones, so "componentwise >= with at
    /// least one strict" is uniformly the epsilon-dominance order.
    pub fn cell(&self, point: &ArchivePoint) -> Vec<i64> {
        let mut out = Vec::with_capacity(8);
        for dim in DIMENSIONS {
            let eps = self.epsilon(dim);
            if eps <= 0.0 {
                continue;
            }
            let v = point.value(dim);
            let q = (v / eps).floor() as i64;
            out.push(if dim.is_maximized() { q } else { -q });
        }
        out
    }

    /// True iff `a`'s cell is componentwise >= `b`'s with at least one
    /// strict inequality (epsilon-dominance on the grid).
    pub fn cell_dominates(&self, a: &ArchivePoint, b: &ArchivePoint) -> bool {
        let ca = self.cell(a);
        let cb = self.cell(b);
        let mut strict = false;
        for (x, y) in ca.iter().zip(cb.iter()) {
            if x < y {
                return false;
            }
            strict |= x > y;
        }
        strict
    }

    /// Apply per-dimension overrides (`"dim=value"`). Unknown dimensions or
    /// non-positive epsilon values are rejected.
    pub fn with_overrides(&self, overrides: &[(String, f32)]) -> Result<Self, String> {
        let mut epsilons = self.epsilons;
        for (name, value) in overrides {
            let dim = Dimension::parse(name)
                .ok_or_else(|| format!("unknown archive dimension {name:?}"))?;
            if !value.is_finite() || *value <= 0.0 {
                return Err(format!(
                    "archive epsilon for {name:?} must be a positive number"
                ));
            }
            epsilons[dim as usize] = *value;
        }
        Ok(Self { epsilons })
    }

    /// Parse a `"dim=value"` override list (the CLI's `--archive-eps`).
    pub fn parse_overrides(list: &[String]) -> Result<Vec<(String, f32)>, String> {
        let mut out = Vec::new();
        for item in list {
            let (name, value) = item.split_once('=').ok_or_else(|| {
                format!("--archive-eps entries must be \"dim=value\", got {item:?}")
            })?;
            let value: f32 = value.trim().parse().map_err(|_| {
                format!("--archive-eps value for {name:?} must be a number, got {value:?}")
            })?;
            out.push((name.trim().to_string(), value));
        }
        Ok(out)
    }
}

/// One archived build: the M12 canonical hash, the build, and its point.
#[derive(Debug, Clone)]
pub struct ArchiveEntry {
    pub hash: u64,
    pub build: Build,
    pub point: ArchivePoint,
}

/// The exact mutation made by one accepted archive insertion.
///
/// Replacements and dominance removals are archive-semantic removals, not
/// capacity evictions. Callers that maintain an eviction history can use the
/// distinction without reconstructing the pre-insert archive.
#[derive(Debug, Clone)]
pub struct ArchiveDelta {
    /// The epsilon cell occupied by the inserted entry.
    pub inserted_cell: Vec<i64>,
    /// The previous representative of `inserted_cell`, when replaced.
    pub replaced: Option<ArchiveEntry>,
    /// Entries in other cells removed because the inserted cell dominates
    /// them.
    pub removed_by_dominance: Vec<ArchiveEntry>,
    /// `len_after - len_before`, before any external capacity policy.
    pub net_len_change: isize,
}

/// The Pareto archive: the epsilon-nondominated set over the inserted
/// points, at most one representative per grid cell, never two entries with
/// the same canonical build hash. Insertion is order-independent (pinned by
/// tests).
#[derive(Debug, Clone)]
pub struct Archive {
    pub config: ArchiveConfig,
    entries: Vec<ArchiveEntry>,
    by_cell: HashMap<Vec<i64>, usize>,
    by_hash: HashMap<u64, usize>,
}

/// Why a point did not join an archive. The categories follow the insertion
/// checks in evaluation order so callers can distinguish search starvation
/// from archive filtering without changing archive semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveRejection {
    NonFinite,
    DuplicateHash,
    CellRepresentative,
    Dominated,
}

/// The result of adding one candidate to an improvement front.
///
/// The baseline stays outside the archive. This keeps it visible even when
/// the archive rejects every candidate in its cell or below its frontier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImprovementRejection {
    /// The candidate has the same canonical structure as the baseline.
    BaselineDuplicate,
    /// The candidate occupies the baseline epsilon cell.
    BaselineCell,
    /// The baseline epsilon cell dominates the candidate cell.
    BaselineDominated,
    /// The archive rejected the candidate after baseline filtering.
    Archive(ArchiveRejection),
}

/// A baseline-relative Pareto front.
///
/// The baseline is evaluated and reported once by the caller. It does not
/// enter the archive, so a same-cell candidate cannot replace it.
#[derive(Debug, Clone)]
pub struct ImprovementFront {
    pub baseline: ArchiveEntry,
    archive: Archive,
}

impl ImprovementFront {
    pub fn new(config: ArchiveConfig, baseline: ArchiveEntry) -> Self {
        Self {
            baseline,
            archive: Archive::new(config),
        }
    }

    pub fn config(&self) -> &ArchiveConfig {
        &self.archive.config
    }

    pub fn candidates(&self) -> &[ArchiveEntry] {
        self.archive.entries()
    }

    /// Return candidates in the one stable order used by improve output and
    /// save selection: DPS descending, then canonical hash ascending.
    pub fn ordered_candidates(&self) -> Vec<ArchiveEntry> {
        let mut candidates = self.archive.entries().to_vec();
        candidates.sort_by(|a, b| {
            b.point
                .dps()
                .partial_cmp(&a.point.dps())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hash.cmp(&b.hash))
        });
        candidates
    }

    pub fn len(&self) -> usize {
        self.archive.len()
    }

    pub fn is_empty(&self) -> bool {
        self.archive.is_empty()
    }

    /// Add a candidate after the baseline-relative gates.
    pub fn insert(&mut self, candidate: ArchiveEntry) -> Result<(), ImprovementRejection> {
        if candidate.hash == self.baseline.hash {
            return Err(ImprovementRejection::BaselineDuplicate);
        }
        if self.archive.config.cell(&candidate.point)
            == self.archive.config.cell(&self.baseline.point)
        {
            return Err(ImprovementRejection::BaselineCell);
        }
        if self
            .archive
            .config
            .cell_dominates(&self.baseline.point, &candidate.point)
        {
            return Err(ImprovementRejection::BaselineDominated);
        }
        self.archive
            .insert_diagnosed(candidate.hash, candidate.build, candidate.point)
            .map(|_| ())
            .map_err(ImprovementRejection::Archive)
    }

    /// Return the baseline followed by the nondominated improvement entries.
    pub fn entries(&self) -> Vec<ArchiveEntry> {
        let mut entries = Vec::with_capacity(self.archive.len() + 1);
        entries.push(self.baseline.clone());
        entries.extend(self.archive.entries().iter().cloned());
        entries
    }
}

impl ArchiveRejection {
    pub fn name(self) -> &'static str {
        match self {
            Self::NonFinite => "non-finite",
            Self::DuplicateHash => "duplicate-hash",
            Self::CellRepresentative => "cell-representative",
            Self::Dominated => "dominated",
        }
    }
}

impl Archive {
    pub fn new(config: ArchiveConfig) -> Self {
        Self {
            config,
            entries: Vec::new(),
            by_cell: HashMap::new(),
            by_hash: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }

    /// Rebuild an archive from an entry list (e.g. a search outcome or the
    /// discovered-plus-capacity-history compaction pool), recomputing the
    /// indexes and applying the archive semantics in insertion order.
    pub fn from_entries(config: ArchiveConfig, entries: Vec<ArchiveEntry>) -> Self {
        let mut a = Self::new(config);
        for e in entries {
            a.insert(e.hash, e.build, e.point);
        }
        a
    }

    fn rebuild_index(&mut self) {
        self.by_cell.clear();
        self.by_hash.clear();
        for (i, e) in self.entries.iter().enumerate() {
            self.by_cell.insert(self.config.cell(&e.point), i);
            self.by_hash.insert(e.hash, i);
        }
    }

    /// Remove the entry at `idx` and return it (the shared archive's
    /// eviction path: the caller retains the entry in the evicted history).
    pub fn remove_entry(&mut self, idx: usize) -> ArchiveEntry {
        let entry = self.entries.remove(idx);
        self.rebuild_index();
        entry
    }

    /// True iff `new` beats the current cell representative on the primary
    /// dimension (deterministic: max dps, tie: lower canonical hash).
    fn better_representative(
        new: &ArchivePoint,
        cur: &ArchivePoint,
        new_hash: u64,
        cur_hash: u64,
    ) -> bool {
        new.dps() > cur.dps() || (new.dps() == cur.dps() && new_hash < cur_hash)
    }

    /// Insert a build into the archive. Returns false when the point was
    /// rejected: an identical semantic build (same canonical hash), a
    /// dominated point, or a point that loses the cell-representative
    /// contest.
    pub(crate) fn insert(&mut self, hash: u64, build: Build, point: ArchivePoint) -> bool {
        self.insert_diagnosed(hash, build, point).is_ok()
    }

    /// Insert a build transactionally and report its exact archive delta.
    /// Every rejection leaves the entries and indexes unchanged, including
    /// when a challenger wins its same-cell representative contest but is
    /// subsequently found dominated by another cell.
    pub(crate) fn insert_diagnosed(
        &mut self,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> Result<ArchiveDelta, ArchiveRejection> {
        if !point.is_finite() {
            return Err(ArchiveRejection::NonFinite);
        }
        if self.by_hash.contains_key(&hash) {
            return Err(ArchiveRejection::DuplicateHash);
        }
        let cell = self.config.cell(&point);
        let replaced_idx = self.by_cell.get(&cell).copied();
        if let Some(idx) = replaced_idx {
            let cur = &self.entries[idx];
            if !Self::better_representative(&point, &cur.point, hash, cur.hash) {
                return Err(ArchiveRejection::CellRepresentative);
            }
        }
        if self
            .entries
            .iter()
            .any(|e| self.config.cell_dominates(&e.point, &point))
        {
            return Err(ArchiveRejection::Dominated);
        }

        let dominated_indices: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                (Some(idx) != replaced_idx && self.config.cell_dominates(&point, &entry.point))
                    .then_some(idx)
            })
            .collect();
        let before_len = self.entries.len();
        let mut replaced = None;
        let mut removed_by_dominance = Vec::with_capacity(dominated_indices.len());
        let mut dominated = dominated_indices.into_iter().peekable();
        let mut retained = Vec::with_capacity(before_len + 1);
        for (idx, entry) in std::mem::take(&mut self.entries).into_iter().enumerate() {
            if Some(idx) == replaced_idx {
                replaced = Some(entry);
            } else if dominated.peek().is_some_and(|removed| *removed == idx) {
                dominated.next();
                removed_by_dominance.push(entry);
            } else {
                retained.push(entry);
            }
        }
        retained.push(ArchiveEntry { hash, build, point });
        self.entries = retained;
        self.rebuild_index();
        let net_len_change = self.entries.len() as isize - before_len as isize;
        debug_assert_eq!(
            net_len_change,
            1 - isize::from(replaced.is_some()) - removed_by_dominance.len() as isize
        );
        Ok(ArchiveDelta {
            inserted_cell: cell,
            replaced,
            removed_by_dominance,
            net_len_change,
        })
    }

    /// Test-harness insertion. Production search uses SearchEngine's
    /// validated archive boundary instead.
    #[doc(hidden)]
    pub fn insert_diagnosed_for_test(
        &mut self,
        hash: u64,
        build: Build,
        point: ArchivePoint,
    ) -> Result<ArchiveDelta, ArchiveRejection> {
        self.insert_diagnosed(hash, build, point)
    }

    /// The extremum on a dimension: best raw value, tie: higher `dps`, then
    /// lower canonical hash (deterministic).
    pub fn extremum(&self, dim: Dimension) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .max_by(|(i, a), (j, b)| {
                let va = a.point.value(dim);
                let vb = b.point.value(dim);
                let ord = if dim.is_maximized() {
                    va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal)
                } else {
                    vb.partial_cmp(&va).unwrap_or(std::cmp::Ordering::Equal)
                };
                ord.then_with(|| {
                    a.point
                        .dps()
                        .partial_cmp(&b.point.dps())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.hash.cmp(&a.hash))
                .then_with(|| i.cmp(j))
            })
            .map(|(i, _)| i)
    }

    /// The weighted selection (the M18 `balanced` rule): the entry
    /// maximizing `Σ w_d · norm_d` over the archive, where `norm_d` is the
    /// direction-aware min-max normalization of dimension `d` (degenerate
    /// dimensions — identical across the archive — normalize to 1.0 for every
    /// entry).
    /// Default weights are 1.0 per dimension; `weights` must have 8 entries
    /// aligned with `DIMENSIONS`.
    ///
    /// M22: each dimension's contribution is bounded to
    /// `w_d · norm_d / (norm_d + KNEE_SMOOTHING)` — the effective weight
    /// `w_d / (norm_d + KNEE_SMOOTHING)` caps the relative weight
    /// contribution. The unbounded sum lets one dimension's weight
    /// overwhelm the others: with survival weight 3 on the Grenado showcase
    /// front the knee collapsed dps to 4,424, the bottom decile of its
    /// 1,752-102,380 range. The bound caps a dimension near its top at
    /// `w_d / (1 + KNEE_SMOOTHING)` of its weight and raises a collapsed
    /// dimension's effective weight to `w_d / KNEE_SMOOTHING`, so no single
    /// dimension's effective weight can collapse another dimension's
    /// influence below the smoothing floor.
    pub fn weighted_best(&self, weights: &[f32; 8]) -> Option<usize> {
        let bounds = DIMENSIONS.map(|dim| {
            if weights[dim as usize] == 0.0 {
                return (0.0, 0.0);
            }
            self.entries
                .iter()
                .map(|entry| entry.point.value(dim))
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), value| {
                    (lo.min(value), hi.max(value))
                })
        });
        let mut best: Option<(usize, f32)> = None;
        for (i, e) in self.entries.iter().enumerate() {
            let mut score = 0.0f32;
            for dim in DIMENSIONS {
                let w = weights[dim as usize];
                if w == 0.0 {
                    continue;
                }
                let (lo, hi) = bounds[dim as usize];
                let norm = normalized_selection_value(dim, e.point.value(dim), lo, hi);
                score += w * norm / (norm + KNEE_SMOOTHING);
            }
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((i, score));
            }
        }
        best.map(|(i, _)| i)
    }

    /// The `celestial-killer` rule: max `dps` among entries whose
    /// worst-scenario TTW-with-sustain reaches the 30 s floor.
    pub fn celestial_killer(&self, floor_seconds: f32) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.point.value(Dimension::Survival) >= floor_seconds)
            .max_by(|(i, a), (j, b)| {
                a.point
                    .dps()
                    .partial_cmp(&b.point.dps())
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.hash.cmp(&a.hash))
                    .then_with(|| i.cmp(j))
            })
            .map(|(i, _)| i)
    }

    /// The `campaign-clear` rule: max `clear` among entries whose
    /// worst-scenario TTW-with-sustain reaches the 60 s floor (tie: min
    /// `farm`, then lower hash).
    pub fn campaign_clear(&self, floor_seconds: f32) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.point.value(Dimension::Survival) >= floor_seconds)
            .max_by(|(i, a), (j, b)| {
                a.point
                    .value(Dimension::Clear)
                    .partial_cmp(&b.point.value(Dimension::Clear))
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
            .map(|(i, _)| i)
    }

    /// The `survivalist` rule: max `survival` (tie: max `burst`, then min
    /// `buttons + apm`, then max `dps`, then lower hash).
    pub fn survivalist(&self) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .max_by(|(i, a), (j, b)| {
                a.point
                    .value(Dimension::Survival)
                    .partial_cmp(&b.point.value(Dimension::Survival))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        a.point
                            .value(Dimension::Burst)
                            .partial_cmp(&b.point.value(Dimension::Burst))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| {
                        let ca = a.point.value(Dimension::Buttons) + a.point.value(Dimension::Apm);
                        let cb = b.point.value(Dimension::Buttons) + b.point.value(Dimension::Apm);
                        cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| {
                        a.point
                            .dps()
                            .partial_cmp(&b.point.dps())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| b.hash.cmp(&a.hash))
                    .then_with(|| i.cmp(j))
            })
            .map(|(i, _)| i)
    }
}

/// A user-facing selection rule over the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// The `dps` extremum (the `--objective dps` default).
    Dps,
    /// The weighted/knee selection (`--objective balanced`).
    Balanced,
    /// Max dps subject to the 30 s worst-scenario survival floor.
    CelestialKiller,
    /// Max clear subject to the 60 s worst-scenario survival floor.
    CampaignClear,
    /// Max survival.
    Survivalist,
}

impl Preset {
    pub const ALL: [&'static str; 5] = [
        "dps",
        "balanced",
        "celestial-killer",
        "campaign-clear",
        "survivalist",
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "dps" => Some(Self::Dps),
            "balanced" => Some(Self::Balanced),
            "celestial-killer" => Some(Self::CelestialKiller),
            "campaign-clear" => Some(Self::CampaignClear),
            "survivalist" => Some(Self::Survivalist),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Dps => "dps",
            Self::Balanced => "balanced",
            Self::CelestialKiller => "celestial-killer",
            Self::CampaignClear => "campaign-clear",
            Self::Survivalist => "survivalist",
        }
    }
}

/// The celestial-killer floor: worst-scenario TTW-with-sustain must reach
/// 30 s (documented calibration).
pub const CELESTIAL_KILLER_FLOOR_SECONDS: f32 = 30.0;
/// The campaign-clear floor: worst-scenario TTW-with-sustain must reach
/// 60 s (documented calibration).
pub const CAMPAIGN_CLEAR_FLOOR_SECONDS: f32 = 60.0;

/// Select the archive entry a preset maps to (the selection rules are
/// documented in the module header and pinned by tests). `weights` only
/// matters for `Preset::Balanced`.
pub fn select_preset(archive: &Archive, preset: Preset, weights: &[f32; 8]) -> Option<usize> {
    match preset {
        Preset::Dps => archive.extremum(Dimension::Dps),
        Preset::Balanced => archive.weighted_best(weights),
        Preset::CelestialKiller => archive.celestial_killer(CELESTIAL_KILLER_FLOOR_SECONDS),
        Preset::CampaignClear => archive.campaign_clear(CAMPAIGN_CLEAR_FLOOR_SECONDS),
        Preset::Survivalist => archive.survivalist(),
    }
}

/// The equal-weight vector (`balanced`'s default).
pub fn default_weights() -> [f32; 8] {
    [1.0; 8]
}

/// Parse `"dim=weight"` override pairs (the CLI's `--balanced-weight`).
/// Unknown dimensions or non-finite weights are rejected; weights may be
/// negative (a dimension to avoid) and may be zero (excluded).
pub fn parse_weights(list: &[String]) -> Result<Vec<(String, f32)>, String> {
    let mut out = Vec::new();
    for item in list {
        let (name, value) = item.split_once('=').ok_or_else(|| {
            format!("--balanced-weight entries must be \"dim=weight\", got {item:?}")
        })?;
        let value: f32 = value.trim().parse().map_err(|_| {
            format!("--balanced-weight value for {name:?} must be a number, got {value:?}")
        })?;
        if !value.is_finite() {
            return Err(format!("--balanced-weight for {name:?} must be finite"));
        }
        out.push((name.trim().to_string(), value));
    }
    Ok(out)
}

/// Apply weight overrides onto the default vector.
pub fn weights_with_overrides(overrides: &[(String, f32)]) -> Result<[f32; 8], String> {
    let mut weights = default_weights();
    for (name, value) in overrides {
        let dim =
            Dimension::parse(name).ok_or_else(|| format!("unknown archive dimension {name:?}"))?;
        weights[dim as usize] = *value;
    }
    Ok(weights)
}

/// The M11 attainability (farmability) proxy of a build, documented as a
/// deterministic burden score over the model's roll data (minimize):
///
/// - 1.0 per equipped ascended affix (`affix_ascended_tier`: the GDX3
///   ascendant-mode affixes, the rarest obtainable layer the model knows);
/// - 0.25 + jitter/100 per other equipped affix (an affix must be farmed;
///   its `lootRandomizerJitter` is the width of the roll the game applies —
///   the M20 jitter census spans 5-55%);
/// - 0 for base gear, components, augments, sets, and relic bonuses (their
///   records carry no jitter in the installed data, per `rolls`).
pub fn farmability_score(ev: &Evaluator, build: &Build) -> f32 {
    let mut farm = 0.0f32;
    for slot in build.gear.items.keys() {
        for (kind, pool) in [
            (&build.gear.prefix, ev.items.prefixes.as_slice()),
            (&build.gear.suffix, ev.items.suffixes.as_slice()),
        ] {
            let Some(affix_path) = kind.get(slot) else {
                continue;
            };
            let Some(affix) = pool.iter().find(|a| a.path == *affix_path) else {
                continue;
            };
            farm += if items::affix_ascended_tier(ev.items, affix_path).is_some() {
                1.0
            } else {
                0.25 + affix.jitter.abs() / 100.0
            };
        }
    }
    farm
}

/// The complete archive point of a build: `dps` is the objective's primary
/// DPS (caller-supplied; every other dimension is derived here from the
/// loaded model and the build's own result). The M15 clear score comes from
/// the default ensemble (the two clear-relevant presets); the M17 survival
/// and burst dimensions come from the default scenario ensemble (all six
/// presets, worst-profile aggregation — the worst scenario is the binding
/// survival constraint by construction).
#[allow(clippy::too_many_arguments)]
pub fn archive_point(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    char_cfg: &gd_model::charsheet::CharConfig,
    rotation: Option<&gd_rotation::RotationConfig>,
    dps: f32,
    metrics: &gd_model::skills::ButtonMetrics,
    regen: f32,
    cost: f32,
    life: f32,
) -> ArchivePoint {
    let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
    let targets: Vec<TargetProfile> = ecfg.profiles.iter().map(|p| p.target).collect();
    let results = match rotation {
        Some(rot) => {
            gd_rotation::evaluate_rotation_targets(ev, build, main_skill, &targets, char_cfg, rot)
        }
        None => ev.evaluate_targets(build, main_skill, &targets, char_cfg),
    };
    let profile_clear: Vec<f32> = results.iter().map(|r| r.clear.score).collect();
    let clear = gd_evaluator::ensemble::aggregate_clear(&ecfg, &profile_clear);

    let scfg = gd_survival::SurvivalConfig::default();
    let surv = gd_survival::evaluate_survival(ev, build, main_skill, char_cfg, &scfg, rotation);
    let survival = surv.scores.aggregate;
    let burst = surv
        .scores
        .outcomes
        .iter()
        .map(|o| life / o.burst_damage_percentile.max(1.0))
        .fold(f32::INFINITY, f32::min);

    let energy = (regen - cost) / regen.max(cost).max(1.0);
    ArchivePoint::new([
        dps,
        clear,
        survival,
        burst,
        energy,
        f32::from(metrics.rotation_buttons),
        metrics.estimated_apm,
        farmability_score(ev, build),
    ])
}

// ---------------------------------------------------------------------------
// JSON output (the `--archive <path>` contract)
// ---------------------------------------------------------------------------

/// The archive file format: the full front plus the evaluation context (the
/// epsilon grid and the target the builds were scored against), so the file
/// is self-contained for `gdmm archive` rendering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveFile {
    pub format: String,
    pub version: u32,
    /// The canonical dimension order (the archive's `scores` maps use these
    /// names).
    pub dimensions: Vec<String>,
    pub epsilons: std::collections::BTreeMap<String, f32>,
    pub target: TargetJson,
    pub generated: String,
    pub builds: Vec<ArchiveBuildJson>,
}

/// The target the archived builds were scored against (self-containment).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetJson {
    pub resists: [f32; gd_model::damage::N_TYPES],
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
    pub freeze_eligible: bool,
}

impl From<TargetProfile> for TargetJson {
    fn from(t: TargetProfile) -> Self {
        Self {
            resists: t.resists,
            da: t.da,
            armor: t.armor,
            absorption: t.absorption,
            freeze_eligible: t.freeze_eligible,
        }
    }
}

impl From<TargetJson> for TargetProfile {
    fn from(t: TargetJson) -> Self {
        Self {
            resists: t.resists,
            da: t.da,
            armor: t.armor,
            absorption: t.absorption,
            freeze_eligible: t.freeze_eligible,
            ..TargetProfile::default()
        }
    }
}

/// One archived build: the canonical hash (hex), a re-evaluable build spec,
/// and the per-dimension scores.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveBuildJson {
    pub hash: String,
    pub build: serde_json::Value,
    pub scores: std::collections::BTreeMap<String, f32>,
    /// C3 baseline delta, present only in improvement-front files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<crate::delta::ActionableDelta>,
}

/// JSON output for a baseline-relative improve run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImprovementFile {
    pub format: String,
    pub version: u32,
    pub dimensions: Vec<String>,
    pub epsilons: std::collections::BTreeMap<String, f32>,
    pub target: TargetJson,
    pub generated: String,
    /// C2 selector. `None` means that the ordinary C1 improve search ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<Vec<String>>,
    /// Source metadata copied from the input spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<serde_json::Value>,
    /// User policy copied from the input spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<serde_json::Value>,
    pub baseline: ArchiveBuildJson,
    pub improvements: Vec<ArchiveBuildJson>,
}

impl ImprovementFile {
    pub fn from_front(
        front: &ImprovementFront,
        target: &TargetProfile,
        generated: String,
        preset: Option<Vec<String>>,
        source: Option<serde_json::Value>,
        policy: Option<serde_json::Value>,
    ) -> Self {
        Self::from_front_with_deltas(
            front,
            target,
            generated,
            preset,
            source,
            policy,
            &std::collections::HashMap::new(),
        )
    }

    pub fn from_front_with_deltas(
        front: &ImprovementFront,
        target: &TargetProfile,
        generated: String,
        preset: Option<Vec<String>>,
        source: Option<serde_json::Value>,
        policy: Option<serde_json::Value>,
        deltas: &std::collections::HashMap<u64, crate::delta::ActionableDelta>,
    ) -> Self {
        let mut epsilons = std::collections::BTreeMap::new();
        for dim in DIMENSIONS {
            epsilons.insert(dim.name().to_string(), front.config().epsilon(dim));
        }
        let json = |entry: &ArchiveEntry| {
            let mut build = build_spec_json(&entry.build, target);
            if !entry.build.rolls.is_empty()
                && let Some(object) = build.as_object_mut()
            {
                object.insert(
                    "rolls".to_string(),
                    serde_json::to_value(&entry.build.rolls).expect("roll seeds serialize"),
                );
            }
            ArchiveBuildJson {
                hash: format!("{:016x}", entry.hash),
                build,
                scores: entry
                    .point
                    .values
                    .iter()
                    .zip(DIMENSIONS)
                    .map(|(v, dim)| (dim.name().to_string(), *v))
                    .collect(),
                delta: deltas.get(&entry.hash).cloned(),
            }
        };
        let improvements: Vec<_> = front.ordered_candidates().iter().map(json).collect();
        Self {
            format: "gdmm-improvement-front".to_string(),
            version: 1,
            dimensions: DIMENSIONS.map(|d| d.name().to_string()).to_vec(),
            epsilons,
            target: (*target).into(),
            generated,
            preset,
            source,
            policy,
            baseline: json(&front.baseline),
            improvements,
        }
    }
}

impl ArchiveFile {
    /// Build the archive file from an archive plus the scored target.
    pub fn from_archive(archive: &Archive, target: &TargetProfile, generated: String) -> Self {
        let mut epsilons = std::collections::BTreeMap::new();
        for dim in DIMENSIONS {
            epsilons.insert(dim.name().to_string(), archive.config.epsilon(dim));
        }
        let mut builds: Vec<ArchiveBuildJson> = archive
            .entries()
            .iter()
            .map(|e| ArchiveBuildJson {
                hash: format!("{:016x}", e.hash),
                build: build_spec_json(&e.build, target),
                scores: e
                    .point
                    .values
                    .iter()
                    .zip(DIMENSIONS)
                    .map(|(v, dim)| (dim.name().to_string(), *v))
                    .collect(),
                delta: None,
            })
            .collect();
        // Deterministic file order: dps descending, then hash ascending.
        builds.sort_by(|a, b| {
            let da = a.scores.get("dps").copied().unwrap_or(0.0);
            let db = b.scores.get("dps").copied().unwrap_or(0.0);
            db.partial_cmp(&da)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hash.cmp(&b.hash))
        });
        Self {
            format: "gdmm-pareto-archive".to_string(),
            version: 1,
            dimensions: DIMENSIONS.map(|d| d.name().to_string()).to_vec(),
            epsilons,
            target: (*target).into(),
            generated,
            builds,
        }
    }

    /// Validate the file structure (format/version/dimension names) and
    /// return the requested dimension subset in the request order (default:
    /// the file's full order).
    pub fn dimensions(&self, requested: Option<&str>) -> Result<Vec<Dimension>, String> {
        if self.format != "gdmm-pareto-archive" {
            return Err(format!("not a gdmm archive file: format {:?}", self.format));
        }
        if self.version != 1 {
            return Err(format!("unsupported archive version {}", self.version));
        }
        for d in &self.dimensions {
            if Dimension::parse(d).is_none() {
                return Err(format!("archive carries unknown dimension {d:?}"));
            }
        }
        match requested {
            None | Some("") => Ok(self
                .dimensions
                .iter()
                .filter_map(|d| Dimension::parse(d))
                .collect()),
            Some(list) => {
                let mut out = Vec::new();
                for token in list.split(',') {
                    let token = token.trim();
                    if token.is_empty() {
                        continue;
                    }
                    let dim = Dimension::parse(token).ok_or_else(|| {
                        format!(
                            "unknown dimension {token:?} (dimensions: {})",
                            DIMENSIONS.map(|d| d.name()).join(", ")
                        )
                    })?;
                    if !out.contains(&dim) {
                        out.push(dim);
                    }
                }
                if out.is_empty() {
                    return Err("no dimensions selected".to_string());
                }
                Ok(out)
            }
        }
    }

    /// Render the archive as an aligned table over the given dimensions.
    pub fn render_table(&self, dims: &[Dimension]) -> String {
        let mut out = String::new();
        let header: Vec<String> = std::iter::once("build".to_string())
            .chain(std::iter::once("hash".to_string()))
            .chain(dims.iter().map(|d| d.name().to_string()))
            .collect();
        let rows: Vec<Vec<String>> = self
            .builds
            .iter()
            .enumerate()
            .map(|(i, b)| {
                std::iter::once((i + 1).to_string())
                    .chain(std::iter::once(b.hash.clone()))
                    .chain(dims.iter().map(|d| {
                        b.scores
                            .get(d.name())
                            .map(|v| format!("{v:.3}"))
                            .unwrap_or_else(|| "?".to_string())
                    }))
                    .collect()
            })
            .collect();
        let widths: Vec<usize> = (0..header.len())
            .map(|c| {
                header[c]
                    .len()
                    .max(rows.iter().map(|r| r[c].len()).max().unwrap_or(0))
            })
            .collect();
        let line = |cells: &[String]| -> String {
            cells
                .iter()
                .zip(&widths)
                .map(|(c, w)| format!("{:>w$}", c, w = w))
                .collect::<Vec<_>>()
                .join("  ")
        };
        out.push_str(&line(&header));
        out.push('\n');
        for r in &rows {
            out.push_str(&line(r));
            out.push('\n');
        }
        out
    }

    /// Render the archive as CSV over the given dimensions (header first).
    pub fn render_csv(&self, dims: &[Dimension]) -> String {
        let mut out = String::new();
        out.push_str("build,hash");
        for d in dims {
            out.push(',');
            out.push_str(d.name());
        }
        out.push('\n');
        for (i, b) in self.builds.iter().enumerate() {
            out.push_str(&(i + 1).to_string());
            out.push(',');
            out.push_str(&b.hash);
            for d in dims {
                out.push(',');
                out.push_str(
                    &b.scores
                        .get(d.name())
                        .map(|v| format!("{v:.3}"))
                        .unwrap_or_else(|| "?".to_string()),
                );
            }
            out.push('\n');
        }
        out
    }
}

/// The spec-shaped JSON of a build (the same shape `search --save` writes,
/// so an archived build is directly re-evaluable by `gdmm build`).
pub fn build_spec_json(build: &Build, target: &TargetProfile) -> serde_json::Value {
    let mut skills = serde_json::Map::new();
    for (p, pts) in &build.skills.points {
        skills.insert(p.clone(), serde_json::Value::from(*pts));
    }
    let devos: Vec<serde_json::Value> = build
        .devotions
        .constellations
        .iter()
        .map(|p| serde_json::Value::from(p.clone()))
        .collect();
    let devotion_stars: Vec<serde_json::Value> = build
        .devotions
        .stars
        .iter()
        .map(|p| serde_json::Value::from(p.clone()))
        .collect();
    let mut gear = serde_json::Map::new();
    for (slot, p) in &build.gear.items {
        let mut choice = serde_json::Map::new();
        choice.insert("item".to_string(), serde_json::Value::from(p.clone()));
        for (kind, selections) in [
            ("prefix", &build.gear.prefix),
            ("suffix", &build.gear.suffix),
            ("component", &build.gear.component),
            ("augment", &build.gear.augment),
        ] {
            if let Some(path) = selections.get(slot).filter(|path| !path.is_empty()) {
                choice.insert(kind.to_string(), serde_json::Value::from(path.clone()));
            }
        }
        if *slot == items::Slot::Relic
            && let Some(path) = build.gear.relic_bonus.as_deref()
        {
            choice.insert("relic_bonus".to_string(), serde_json::Value::from(path));
        }
        gear.insert(slot.name().to_string(), serde_json::Value::Object(choice));
    }
    serde_json::json!({
        "classes": build.classes,
        "mastery": build.mastery,
        "attributes": build.attributes,
        "skills": skills,
        "devotions": devos,
        "devotion_stars": devotion_stars,
        "devotion_points_spent": build.devotions.points_spent,
        "gear": gear,
        "main_skill": build.main_skill,
        "weapon_swap": "single",
        "enemy_resists": target.resists,
        "enemy_da": target.da,
        "enemy_armor": target.armor,
        "enemy_absorption": target.absorption,
    })
}

/// The inverse of [`build_spec_json`]: parse the opaque build-spec JSON back
/// into a `Build` (the warm-start chain's seed). The spec's target fields
/// (`enemy_*`) are evaluation-context metadata and ignored; `None` when the
/// value is not a spec `build_spec_json` would produce.
pub fn build_from_spec_json(value: &serde_json::Value) -> Option<Build> {
    let obj = value.as_object()?;
    let arr =
        |key: &str| -> Option<Vec<serde_json::Value>> { Some(obj.get(key)?.as_array()?.clone()) };
    let classes = arr("classes")?;
    let mastery = arr("mastery")?;
    let attributes = arr("attributes")?;
    let mut skills = HashMap::new();
    for (path, pts) in obj.get("skills")?.as_object()? {
        skills.insert(path.clone(), pts.as_u64()? as u8);
    }
    let constellations = obj
        .get("devotions")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(String::from))
        .collect::<Option<Vec<_>>>()?;
    let stars = obj
        .get("devotion_stars")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(String::from))
        .collect::<Option<Vec<_>>>()?;
    let mut gear = gd_model::build_spec::GearChoice::default();
    if let Some(gear_obj) = obj.get("gear").and_then(|v| v.as_object()) {
        for (name, choice) in gear_obj {
            let Some(slot) = items::SLOTS.iter().find(|s| s.name() == name) else {
                continue;
            };
            let choice = choice.as_object()?;
            if let Some(item) = choice.get("item").and_then(|v| v.as_str()) {
                gear.items.insert(*slot, item.to_string());
            }
            for (key, map) in [
                ("prefix", &mut gear.prefix),
                ("suffix", &mut gear.suffix),
                ("component", &mut gear.component),
                ("augment", &mut gear.augment),
            ] {
                if let Some(path) = choice.get(key).and_then(|v| v.as_str()) {
                    map.insert(*slot, path.to_string());
                }
            }
            if *slot == items::Slot::Relic
                && let Some(path) = choice.get("relic_bonus").and_then(|v| v.as_str())
            {
                gear.relic_bonus = Some(path.to_string());
            }
        }
    }
    Some(Build {
        rolls: Default::default(),
        level: obj.get("level").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        classes: [
            classes.first()?.as_u64()? as u8,
            classes.get(1)?.as_u64()? as u8,
        ],
        mastery: [
            mastery.first()?.as_u64()? as u16,
            mastery.get(1)?.as_u64()? as u16,
        ],
        attributes: [
            attributes.first()?.as_u64()? as u16,
            attributes.get(1)?.as_u64()? as u16,
            attributes.get(2)?.as_u64()? as u16,
        ],
        skills: gd_model::build_spec::SkillPoints { points: skills },
        devotions: gd_model::build_spec::DevotionSet {
            constellations,
            stars,
            points_spent: obj
                .get("devotion_points_spent")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
        },
        gear,
        main_skill: obj
            .get("main_skill")
            .and_then(|v| v.as_str())
            .map(String::from),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::items::ItemDb;
    use gd_model::vocab::SparseStat;

    fn point(v: [f32; 8]) -> ArchivePoint {
        ArchivePoint::new(v)
    }

    /// A small fixture front with an explicit dps/survival/clear tradeoff.
    /// Order: [dps, clear, survival, burst, energy, buttons, apm, farm].
    fn fixture_points() -> Vec<ArchivePoint> {
        vec![
            point([100.0, 0.1, 60.0, 1.2, 0.2, 2.0, 40.0, 0.5]), // A: high dps
            point([90.0, 0.2, 90.0, 1.5, 0.1, 1.0, 20.0, 0.5]),  // B: balanced
            point([80.0, 0.3, 120.0, 2.0, 0.0, 4.0, 80.0, 0.5]), // C: survival
            point([110.0, 0.0, 10.0, 0.8, 0.3, 1.0, 20.0, 0.5]), // D: glass
            point([60.0, 0.5, 30.0, 1.0, 0.4, 1.0, 20.0, 0.5]),  // E: clear
        ]
    }

    fn fixture_archive() -> Archive {
        let config = ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        };
        let mut a = Archive::new(config);
        for (i, p) in fixture_points().iter().enumerate() {
            a.insert(i as u64, Build::default(), *p);
        }
        a
    }

    #[test]
    fn epsilon_grid_orders_max_and_min_dimensions_uniformly() {
        let config = ArchiveConfig {
            epsilons: [10.0, 0.1, 1.0, 0.1, 0.1, 1.0, 10.0, 1.0],
        };
        // dps 105 vs 95 (eps 10): cells 10 vs 9 -> the former dominates.
        let high = point([105.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let low = point([95.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(config.cell_dominates(&high, &low));
        assert!(!config.cell_dominates(&low, &high));
        // Equal cells never dominate.
        let same = point([101.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(!config.cell_dominates(&high, &same));
        assert!(!config.cell_dominates(&same, &high));
        // Minimized dims: fewer buttons dominates more.
        let light = point([0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        let heavy = point([0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0]);
        assert!(config.cell_dominates(&light, &heavy));
        assert!(!config.cell_dominates(&heavy, &light));
        // Values within the same epsilon interval share a cell (2.4 and 2.9
        // both floor to 2).
        let a = point([0.0, 0.0, 0.0, 0.0, 0.0, 2.4, 0.0, 0.0]);
        let b = point([0.0, 0.0, 0.0, 0.0, 0.0, 2.9, 0.0, 0.0]);
        assert!(!config.cell_dominates(&a, &b));
        assert!(!config.cell_dominates(&b, &a));
        // Across a boundary the relation resolves.
        let c = point([0.0, 0.0, 0.0, 0.0, 0.0, 3.1, 0.0, 0.0]);
        assert!(config.cell_dominates(&a, &c));
        assert!(!config.cell_dominates(&c, &a));
        // Mixed dims dominate only when every dim agrees.
        let both = point([105.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        assert!(config.cell_dominates(&both, &point([95.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0])));
        assert!(!config.cell_dominates(&both, &point([95.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0])));
    }

    #[test]
    fn insertion_drops_dominated_and_keeps_one_representative_per_cell() {
        let mut a = Archive::new(ArchiveConfig {
            epsilons: [10.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        });
        // dps cells: 100 -> 10; 105 -> 10; 95 -> 9; 130 -> 13.
        let dominated = point([100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let better = point([105.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let worse = point([95.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let best = point([130.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(a.insert(1, Build::default(), dominated));
        // Same cell: the better representative replaces the old one (the
        // cell's representative maximizes the primary dimension).
        assert!(a.insert(2, Build::default(), better));
        assert_eq!(a.len(), 1);
        assert_eq!(a.entries()[0].point.dps(), 105.0);
        // A dominated cell is rejected.
        assert!(!a.insert(3, Build::default(), worse));
        assert_eq!(a.len(), 1);
        // A dominating cell evicts the old member.
        assert!(a.insert(4, Build::default(), best));
        assert_eq!(a.len(), 1);
        assert_eq!(a.entries()[0].point.dps(), 130.0);
        // The same semantic build (hash) is never inserted twice.
        assert!(!a.insert(
            4,
            Build::default(),
            point([140.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
        ));
        assert_eq!(a.len(), 1);
    }

    #[test]
    fn insertion_delta_reports_replacement_and_dominance_removals_exactly() {
        let config = ArchiveConfig {
            epsilons: [10.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        };
        let mut replaced = Archive::new(config.clone());
        replaced.insert(
            1,
            Build::default(),
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        let replacement = point([109.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let delta = replaced
            .insert_diagnosed(2, Build::default(), replacement)
            .expect("replacement");
        assert_eq!(delta.inserted_cell, config.cell(&replacement));
        assert_eq!(delta.replaced.as_ref().map(|entry| entry.hash), Some(1));
        assert!(delta.removed_by_dominance.is_empty());
        assert_eq!(delta.net_len_change, 0);
        assert_eq!(replaced.entries()[0].hash, 2);

        let mut dominated = Archive::new(config.clone());
        dominated.insert(
            3,
            Build::default(),
            point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        dominated.insert(
            4,
            Build::default(),
            point([91.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        let winner = point([111.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let delta = dominated
            .insert_diagnosed(5, Build::default(), winner)
            .expect("dominating insertion");
        assert_eq!(delta.inserted_cell, config.cell(&winner));
        assert!(delta.replaced.is_none());
        assert_eq!(
            delta
                .removed_by_dominance
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(delta.net_len_change, -1);
        assert_eq!(dominated.entries()[0].hash, 5);
    }

    #[test]
    fn dominated_same_cell_challenger_is_rejected_atomically() {
        let config = ArchiveConfig {
            epsilons: [10.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        };
        let old = ArchiveEntry {
            hash: 1,
            build: Build::default(),
            point: point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        let dominating = ArchiveEntry {
            hash: 2,
            build: Build::default(),
            point: point([111.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        // Construct the adversarial pre-state directly: insertion must still
        // be atomic even if an imported/corrupt archive violates dominance.
        let mut archive = Archive::new(config);
        archive.entries = vec![old, dominating];
        archive.rebuild_index();
        let before = archive
            .entries()
            .iter()
            .map(|entry| entry.hash)
            .collect::<Vec<_>>();

        let result = archive.insert_diagnosed(
            3,
            Build::default(),
            point([109.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );

        assert_eq!(result.unwrap_err(), ArchiveRejection::Dominated);
        assert_eq!(
            archive
                .entries()
                .iter()
                .map(|entry| entry.hash)
                .collect::<Vec<_>>(),
            before
        );
        assert!(archive.by_hash.contains_key(&1));
        assert!(
            archive.by_cell.contains_key(
                &archive
                    .config
                    .cell(&point([101.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]))
            )
        );
    }

    #[test]
    fn insertion_is_order_independent() {
        let mut fwd = Archive::new(ArchiveConfig {
            epsilons: [5.0, 0.1, 10.0, 0.5, 0.1, 1.0, 10.0, 0.25],
        });
        let mut rev = Archive::new(fwd.config.clone());
        let mut shuffled = Archive::new(fwd.config.clone());
        let points = fixture_points();
        for (i, p) in points.iter().enumerate() {
            fwd.insert(i as u64, Build::default(), *p);
        }
        for (i, p) in points.iter().enumerate().rev() {
            rev.insert(i as u64, Build::default(), *p);
        }
        let mut order: Vec<usize> = (0..points.len()).collect();
        order.sort_by_key(|i| (points[*i].dps() as i64) * 7 % 11);
        for i in order {
            shuffled.insert(i as u64, Build::default(), points[i]);
        }
        let cells = |a: &Archive| -> Vec<Vec<i64>> {
            let mut c: Vec<Vec<i64>> = a
                .entries()
                .iter()
                .map(|e| a.config.cell(&e.point))
                .collect();
            c.sort();
            c
        };
        assert_eq!(cells(&fwd), cells(&rev));
        assert_eq!(cells(&fwd), cells(&shuffled));
    }

    #[test]
    fn extremum_picks_the_dimension_best_with_deterministic_ties() {
        let a = fixture_archive();
        let i = a.extremum(Dimension::Dps).expect("front");
        assert_eq!(a.entries()[i].point.dps(), 110.0);
        let j = a.extremum(Dimension::Survival).expect("front");
        assert_eq!(a.entries()[j].point.value(Dimension::Survival), 120.0);
        let k = a.extremum(Dimension::Buttons).expect("front");
        assert_eq!(a.entries()[k].point.value(Dimension::Buttons), 1.0);
        // D and E tie on buttons/apm/farm; the dps tie-break picks D.
        let l = a.extremum(Dimension::Apm).expect("front");
        assert_eq!(a.entries()[l].point.dps(), 110.0);
    }

    #[test]
    fn balanced_weighted_selection_is_the_documented_knee_point() {
        let a = fixture_archive();
        let weights = default_weights();
        let idx = a.weighted_best(&weights).expect("front");
        assert_eq!(a.entries()[idx].hash, 1, "B is the balanced tradeoff");
        // Zeroing a dimension's weight moves the selection: with only dps
        // weighted, the extremum wins.
        let mut dps_only = [0.0f32; 8];
        dps_only[0] = 1.0;
        let idx = a.weighted_best(&dps_only).expect("front");
        assert_eq!(a.entries()[idx].point.dps(), 110.0);
        // With only survival weighted, the survival extremum wins.
        let mut surv_only = [0.0f32; 8];
        surv_only[2] = 1.0;
        let idx = a.weighted_best(&surv_only).expect("front");
        assert_eq!(a.entries()[idx].point.value(Dimension::Survival), 120.0);
        // The equal-weight knee is a genuine tradeoff point: the glass
        // cannon (D) is NOT the knee (its survival/clear/energy deficits
        // outweigh its dps lead).
        let eq = a.weighted_best(&weights).expect("front");
        assert_ne!(a.entries()[eq].point.dps(), 110.0);
    }

    /// M22: the Grenado showcase overshoot — `--balanced-weight survival=3`
    /// selected a knee with dps 4,424 against the archive's dps range
    /// 1,752-102,380 (survival 8.1-31.9): the survival dimension's weight
    /// collapsed dps to the bottom decile. The bounded contribution (see
    /// `weighted_best` and `KNEE_SMOOTHING`) moves the knee to the
    /// mid-front tradeoff: its dps stays above the bottom decile while the
    /// survival weight is still honored.
    #[test]
    fn balanced_knee_bound_prevents_the_grenado_showcase_overshoot() {
        let dps_lo = 1_752.2;
        let dps_hi = 102_379.7;
        let surv_lo = 8.1;
        let surv_hi = 31.9;
        // The showcase front's dps/survival tradeoff (the other dimensions
        // constant across the front, as clear was in the showcase archive).
        let front: [(f32, f32); 5] = [
            (1_752.2, 31.93),
            (4_424.2, 28.19),
            (6_834.8, 23.0),
            (68_046.3, 14.66),
            (102_379.7, 8.14),
        ];
        let mut archive = Archive::new(ArchiveConfig {
            epsilons: [500.0, 0.05, 3.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        });
        for (i, (dps, survival)) in front.iter().enumerate() {
            archive.insert(
                i as u64,
                Build::default(),
                point([*dps, 0.321, *survival, 1.0, 0.5, 2.0, 90.0, 0.0]),
            );
        }
        assert_eq!(archive.len(), front.len(), "one cell per front entry");
        let mut weights = default_weights();
        weights[Dimension::Survival as usize] = 3.0;
        let winner = &archive.entries()[archive.weighted_best(&weights).expect("front")];
        let dps_norm = (winner.point.dps() - dps_lo) / (dps_hi - dps_lo);
        assert!(
            dps_norm > 0.1,
            "the knee's dps is not collapsed to the bottom decile (dps {:.0}, norm {:.3})",
            winner.point.dps(),
            dps_norm
        );
        let surv_norm = (winner.point.value(Dimension::Survival) - surv_lo) / (surv_hi - surv_lo);
        assert!(
            surv_norm > 0.25,
            "the knee still honors the survival weight (survival {:.1}s, norm {:.3})",
            winner.point.value(Dimension::Survival),
            surv_norm
        );
    }

    #[test]
    fn balanced_normalization_respects_dimension_direction_and_degeneracy() {
        assert_eq!(
            normalized_selection_value(Dimension::Dps, 5.0, 1.0, 5.0),
            1.0
        );
        assert_eq!(
            normalized_selection_value(Dimension::Dps, 1.0, 1.0, 5.0),
            0.0
        );
        assert_eq!(
            normalized_selection_value(Dimension::Buttons, 1.0, 1.0, 5.0),
            1.0
        );
        assert_eq!(
            normalized_selection_value(Dimension::Buttons, 5.0, 1.0, 5.0),
            0.0
        );
        assert_eq!(
            normalized_selection_value(Dimension::Farm, 3.0, 3.0, 3.0),
            1.0
        );
    }

    #[test]
    fn balanced_selection_penalizes_a_higher_button_build() {
        let mut archive = Archive::new(ArchiveConfig { epsilons: [1.0; 8] });
        archive.insert(
            1,
            Build::default(),
            point([100.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        );
        archive.insert(
            2,
            Build::default(),
            point([101.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0]),
        );
        let mut weights = [0.0; 8];
        weights[Dimension::Dps as usize] = 1.0;
        weights[Dimension::Buttons as usize] = 2.0;

        let idx = archive.weighted_best(&weights).expect("front");
        assert_eq!(archive.entries()[idx].hash, 1);
    }

    #[test]
    #[ignore = "manual release-mode performance benchmark"]
    fn weighted_best_large_archive_benchmark() {
        const ENTRIES: usize = 4_096;
        const SAMPLES: usize = 7;

        let mut archive = Archive::new(ArchiveConfig { epsilons: [1.0; 8] });
        for i in 0..ENTRIES {
            let x = i as f32;
            archive.insert(
                i as u64,
                Build::default(),
                point([
                    x,
                    (ENTRIES - i) as f32,
                    (i * 37 % ENTRIES) as f32,
                    (i * 73 % ENTRIES) as f32,
                    (i * 109 % ENTRIES) as f32,
                    (i * 19 % 12) as f32,
                    (i * 29 % 240) as f32,
                    (i * 43 % 16) as f32,
                ]),
            );
        }
        assert_eq!(archive.len(), ENTRIES);

        let weights = std::hint::black_box(default_weights());
        let mut elapsed = Vec::with_capacity(SAMPLES);
        let mut selected = None;
        for _ in 0..SAMPLES {
            let start = std::time::Instant::now();
            selected = std::hint::black_box(archive.weighted_best(&weights));
            elapsed.push(start.elapsed());
        }
        elapsed.sort_unstable();

        assert!(selected.is_some());
        eprintln!(
            "weighted_best entries={ENTRIES} samples={SAMPLES} median_ns={}",
            elapsed[SAMPLES / 2].as_nanos()
        );
    }

    #[test]
    fn presets_map_to_their_documented_selection_rules() {
        let a = fixture_archive();
        let weights = default_weights();
        // dps: the dps extremum.
        let i = select_preset(&a, Preset::Dps, &weights).expect("front");
        assert_eq!(a.entries()[i].point.dps(), 110.0);
        // celestial-killer: max dps among survival >= 30: A (100) beats E
        // (60) and D (survival 10 < 30 is excluded).
        let i = select_preset(&a, Preset::CelestialKiller, &weights).expect("front");
        assert_eq!(a.entries()[i].point.dps(), 100.0);
        // campaign-clear: max clear among survival >= 60: B (0.2) and C
        // (0.3); C wins on clear.
        let i = select_preset(&a, Preset::CampaignClear, &weights).expect("front");
        assert_eq!(a.entries()[i].point.value(Dimension::Clear), 0.3);
        // survivalist: max survival: C.
        let i = select_preset(&a, Preset::Survivalist, &weights).expect("front");
        assert_eq!(a.entries()[i].point.value(Dimension::Survival), 120.0);
        // A front with nothing above a floor returns None (documented).
        let mut small = Archive::new(ArchiveConfig {
            epsilons: [10.0, 1.0, 10.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        });
        small.insert(
            1,
            Build::default(),
            point([100.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        );
        assert!(select_preset(&small, Preset::CelestialKiller, &weights).is_none());
        assert!(select_preset(&small, Preset::CampaignClear, &weights).is_none());
    }

    #[test]
    fn preset_names_round_trip() {
        for p in [
            Preset::Dps,
            Preset::Balanced,
            Preset::CelestialKiller,
            Preset::CampaignClear,
            Preset::Survivalist,
        ] {
            assert_eq!(Preset::parse(p.name()), Some(p));
        }
        assert_eq!(Preset::parse("bogus"), None);
        assert_eq!(Dimension::parse("bogus"), None);
        assert_eq!(DIMENSIONS.len(), 8);
        for d in DIMENSIONS {
            assert_eq!(Dimension::parse(d.name()), Some(d));
        }
    }

    #[test]
    fn config_overrides_validate_names_and_positivity() {
        let cfg = ArchiveConfig::default();
        let ok = cfg
            .with_overrides(&[("dps".to_string(), 100.0)])
            .expect("valid");
        assert_eq!(ok.epsilon(Dimension::Dps), 100.0);
        assert_eq!(
            ok.epsilon(Dimension::Survival),
            cfg.epsilon(Dimension::Survival)
        );
        assert!(cfg.with_overrides(&[("bogus".to_string(), 1.0)]).is_err());
        assert!(cfg.with_overrides(&[("dps".to_string(), 0.0)]).is_err());
        assert!(ArchiveConfig::parse_overrides(&["dps=5".to_string()]).is_ok());
        assert!(ArchiveConfig::parse_overrides(&["dps".to_string()]).is_err());
        assert_eq!(
            weights_with_overrides(&[("dps".to_string(), 2.0)]).expect("valid weights")[0],
            2.0
        );
        assert!(weights_with_overrides(&[("nope".to_string(), 1.0)]).is_err());
    }

    #[test]
    fn archive_file_round_trips_through_json_and_renders() {
        let a = fixture_archive();
        let target = TargetProfile::from_resists(&[0.0; gd_model::damage::N_TYPES]);
        let file = ArchiveFile::from_archive(&a, &target, "test".to_string());
        let json = serde_json::to_string_pretty(&file).expect("serialize");
        let back: ArchiveFile = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.format, "gdmm-pareto-archive");
        assert_eq!(back.version, 1);
        assert_eq!(back.builds.len(), a.len());
        for b in &back.builds {
            assert_eq!(b.scores.len(), 8);
            assert!(b.build.get("skills").is_some());
            assert!(b.build.get("gear").is_some());
        }
        // The subset render over dps, survival, clear contains the columns.
        let dims = back.dimensions(Some("dps,survival,clear")).expect("dims");
        assert_eq!(
            dims,
            vec![Dimension::Dps, Dimension::Survival, Dimension::Clear]
        );
        let table = back.render_table(&dims);
        assert!(table.contains("build") && table.contains("dps") && table.contains("survival"));
        assert!(table.contains("110.000"));
        let csv = back.render_csv(&dims);
        assert!(csv.starts_with("build,hash,dps,survival,clear"));
        assert!(csv.contains("110.000"));
        // Rendering the full default order round-trips too.
        assert_eq!(back.dimensions(None).expect("dims").len(), 8);
        // Unknown dimension names are rejected.
        assert!(back.dimensions(Some("dps,bogus")).is_err());
    }

    #[test]
    fn farmability_score_counts_affixes_and_ascended_affixes() {
        use gd_model::build_spec::GearChoice;
        use gd_model::items::Item;
        use gd_model::items::Slot;
        use std::collections::HashMap;

        fn affix(id: u32, path: &str, jitter: f32) -> Item {
            Item {
                id,
                path: path.to_string(),
                jitter,
                ..Item {
                    id,
                    path: String::new(),
                    type_name: String::new(),
                    name: String::new(),
                    slot: Slot::Amulet,
                    level: 0,
                    attribute_scale: 0.0,
                    classification: gd_model::items::Classification::Rare,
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
                    two_hand: false,
                }
            }
        }

        let vocab = gd_model::vocab::StatVocab::new();
        let mut items = ItemDb {
            items: vec![],
            by_path: HashMap::new(),
            augments: vec![],
            components: vec![],
            prefixes: vec![
                affix(0, "affixes/p1.dbr", 15.0),
                affix(1, "lootaffixes/ascended/a.dbr", 0.0),
            ],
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
        };
        // The ascended affix's table tier: a fake ascending table whose leaf
        // list reaches the affix, registered in both the leaf table and the
        // tier map (the `affix_ascended_tier` lookup shape).
        items.relic_bonus_tables.insert(
            "tables/ascended_x.dbr".to_string(),
            vec!["lootaffixes/ascended/a.dbr".to_string()],
        );
        items.ascended_tables.insert(
            "tables/ascended_x.dbr".to_string(),
            items::AscendedTier::Regular,
        );
        let trees: Vec<gd_model::skills::ClassTree> = vec![];
        let sets = HashMap::new();
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: &sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
        };
        ev.build_index();

        let mut build = Build::default();
        // No gear: zero burden.
        assert_eq!(farmability_score(&ev, &build), 0.0);
        // One regular affix with 15% jitter: 0.25 + 0.15.
        build.gear = GearChoice {
            items: HashMap::from([(Slot::Amulet, "items/amulet.dbr".to_string())]),
            prefix: HashMap::from([(Slot::Amulet, "affixes/p1.dbr".to_string())]),
            ..GearChoice::default()
        };
        assert!((farmability_score(&ev, &build) - 0.40).abs() < 1e-6);
        // An ascended affix is a flat 1.0 (jitter 0 in the installed data).
        build.gear.prefix =
            HashMap::from([(Slot::Amulet, "lootaffixes/ascended/a.dbr".to_string())]);
        assert!((farmability_score(&ev, &build) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn archive_point_is_deterministic_and_dimension_separated() {
        // No real data here: the point function must at least be callable on
        // a minimal model and produce a finite point (the dims' variation is
        // pinned by the bench known-front test on real evaluator paths).
        let vocab = gd_model::vocab::StatVocab::new();
        let items = ItemDb::default();
        let empty = gd_model::skills::Skill {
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
            clear_meta: Default::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        };
        let mastery = gd_model::skills::Skill {
            path: "m0".to_string(),
            type_name: "Skill_Mastery".to_string(),
            ..empty.clone()
        };
        let trees: Vec<gd_model::skills::ClassTree> = vec![gd_model::skills::ClassTree {
            id: 0,
            name: "Zero".to_string(),
            mastery,
            skills: vec![],
        }];
        let sets = HashMap::new();
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: &sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
        };
        ev.build_index();
        let build = Build::default();
        let cfg = gd_model::charsheet::CharConfig::from_allocations(100, [0, 0, 0], [0, 0]);
        let p1 = archive_point(
            &ev,
            &build,
            None,
            &cfg,
            None,
            42.0,
            &gd_model::skills::ButtonMetrics::default(),
            1.0,
            2.0,
            100.0,
        );
        let p2 = archive_point(
            &ev,
            &build,
            None,
            &cfg,
            None,
            42.0,
            &gd_model::skills::ButtonMetrics::default(),
            1.0,
            2.0,
            100.0,
        );
        assert_eq!(p1, p2, "deterministic");
        assert!(p1.is_finite());
        assert_eq!(p1.dps(), 42.0);
        assert_eq!(p1.value(Dimension::Buttons), 0.0);
        // The energy dimension is the documented surplus ratio.
        let hungry = archive_point(
            &ev,
            &build,
            None,
            &cfg,
            None,
            42.0,
            &gd_model::skills::ButtonMetrics::default(),
            1.0,
            4.0,
            100.0,
        );
        assert!((hungry.value(Dimension::Energy) - (-3.0 / 4.0)).abs() < 1e-6);
    }

    /// M21 warm-start: `build_from_spec_json` is the exact inverse of
    /// `build_spec_json` — the opaque spec the run report carries round-trips
    /// back into the build the next stage seeds from.
    #[test]
    fn build_spec_json_round_trips_through_the_inverse() {
        let mut build = Build {
            rolls: Default::default(),
            level: 100,
            classes: [1, 2],
            mastery: [40, 25],
            attributes: [50, 30, 20],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([("skill/a".to_string(), 12), ("skill/b".to_string(), 4)]),
            },
            devotions: gd_model::build_spec::DevotionSet {
                constellations: vec!["const/a".to_string()],
                stars: Vec::new(),
                points_spent: 10,
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([
                    (gd_model::items::Slot::Head, "items/head".to_string()),
                    (gd_model::items::Slot::Relic, "items/relic".to_string()),
                ]),
                prefix: HashMap::from([(gd_model::items::Slot::Head, "affix/p".to_string())]),
                suffix: HashMap::from([(gd_model::items::Slot::Head, "affix/s".to_string())]),
                component: HashMap::from([(gd_model::items::Slot::Head, "comp/c".to_string())]),
                augment: HashMap::new(),
                relic_bonus: Some("loot/bonus".to_string()),
            },
            main_skill: Some("skill/a".to_string()),
        };
        let target = TargetProfile::default();
        let json = build_spec_json(&build, &target);
        let parsed = build_from_spec_json(&json).expect("round trip");
        build.level = 0;
        assert!(
            crate::search::builds_equal(&parsed, &build),
            "spec round trip must reproduce the build"
        );
        assert!(build_from_spec_json(&serde_json::json!({"nope": true})).is_none());
    }

    #[test]
    fn improvement_front_keeps_baseline_out_of_band() {
        let baseline = ArchiveEntry {
            hash: 1,
            build: Build::default(),
            point: point([100.0, 10.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        let mut front = ImprovementFront::new(ArchiveConfig::default(), baseline.clone());
        let same_cell = ArchiveEntry {
            hash: 2,
            build: Build::default(),
            point: point([100.1, 10.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        assert_eq!(
            front.insert(same_cell),
            Err(ImprovementRejection::BaselineCell)
        );
        let dominated = ArchiveEntry {
            hash: 3,
            build: Build::default(),
            point: point([99.0, 9.0, 9.0, 0.0, 0.0, 3.0, 30.0, 2.0]),
        };
        assert_eq!(
            front.insert(dominated),
            Err(ImprovementRejection::BaselineDominated)
        );
        assert_eq!(front.entries().len(), 1);
        assert_eq!(front.entries()[0].hash, baseline.hash);
    }

    #[test]
    fn improvement_front_accepts_a_real_tradeoff_and_deduplicates_hashes() {
        let baseline = ArchiveEntry {
            hash: 7,
            build: Build::default(),
            point: point([100.0, 10.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        let mut front = ImprovementFront::new(ArchiveConfig::default(), baseline);
        let candidate = ArchiveEntry {
            hash: 8,
            build: Build::default(),
            point: point([1300.0, 10.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        front
            .insert(candidate.clone())
            .expect("new cell improves dps");
        assert_eq!(front.len(), 1);
        assert_eq!(
            front.insert(candidate),
            Err(ImprovementRejection::Archive(
                ArchiveRejection::DuplicateHash
            ))
        );
        assert_eq!(front.entries().len(), 2);
    }
}
