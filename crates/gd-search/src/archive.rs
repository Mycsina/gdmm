//! The Pareto archive over the objective dimensions (epsilon-dominance
//! grid) plus the user-facing selection rules (presets).
//!
//! # Dimensions
//!
//! Every final (constraint-feasible) build the search produces is inserted
//! into the archive; the archive keeps the epsilon-nondominated set. The
//! eight dimensions are:
//!
//! | dim | direction | source | default epsilon |
//! |---|---|---|---|
//! | `dps` | max | the objective's primary DPS ( aggregates / the configured target) | 500 |
//! | `clear` | max | aggregated clear score (default ensemble, clear profiles) | 0.05 |
//! | `survival` | max | worst-scenario TTW-with-sustain (capped at the 300 s horizon) | 3.0 s |
//! | `burst` | max | worst-scenario burst-window survival margin: life / 99th-percentile burst damage | 0.25 |
//! | `energy` | max | sustained surplus ratio `(regen − cost) / max(regen, cost, 1)` | 0.1 |
//! | `buttons` | min | A button-burden: allocated rotation buttons | 1.0 |
//! | `apm` | min | A estimated presses per minute | 10.0 |
//! | `farm` | min | attainability proxy: affix + jitter burden (see `farmability_score`) | 0.25 |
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
//! Semantic duplicates are rejected by the canonical build hash (exact
//! structural equality on hash match). The relation is a partial order over
//! cells, so the archive is insertion-order independent (pinned by tests).
//!
//! # Selection rules (presets)
//!
//! Each selection preset defines a rule over the archive's raw values.
//!
//! - `dps`: the archive extremum on `dps` (tie: max `survival`, then min
//!   `farm`, then lower hash).
//! - `balanced`: the weighted selection maximizing
//!   `Σ w_d · norm_d` over the archive, where `norm_d` is the min-max
//!   normalization of dimension `d` across the archive. Maximized dimensions
//!   use `(v - lo) / (hi - lo)`, minimized dimensions use
//!   `(hi - v) / (hi - lo)`, and degenerate dimensions normalize to 1.0;
//!   default weights are 1.0 per dimension. This is the documented
//!   knee/weighted point the scalar `--objective balanced` now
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
use gd_model::build_spec::{CandidateBuild, CandidateProvenance};
use gd_model::damage::TargetProfile;
use gd_model::items;

/// A metric that can be selected for a query frontier. The eight legacy
/// archive metrics remain stored in `ArchivePoint`; these names add typed
/// aliases and optional build-relative metrics without adding dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontierMetric {
    PracticalDps,
    StaticDps,
    Dps,
    Clear,
    Survival,
    Burst,
    Energy,
    Buttons,
    Apm,
    Farm,
    Life,
    Da,
    Armor,
    ChangeCost,
    ResistanceDeficit,
}

impl FrontierMetric {
    pub(crate) fn legacy_dimension(self) -> Option<Dimension> {
        match self {
            Self::Dps | Self::PracticalDps | Self::StaticDps => Some(Dimension::Dps),
            Self::Clear => Some(Dimension::Clear),
            Self::Survival => Some(Dimension::Survival),
            Self::Burst => Some(Dimension::Burst),
            Self::Energy => Some(Dimension::Energy),
            Self::Buttons => Some(Dimension::Buttons),
            Self::Apm => Some(Dimension::Apm),
            Self::Farm => Some(Dimension::Farm),
            Self::Life | Self::Da | Self::Armor | Self::ChangeCost | Self::ResistanceDeficit => {
                None
            }
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::PracticalDps => "practical_dps",
            Self::StaticDps => "static_dps",
            Self::Dps => "dps",
            Self::Clear => "clear",
            Self::Survival => "survival",
            Self::Burst => "burst",
            Self::Energy => "energy",
            Self::Buttons => "buttons",
            Self::Apm => "apm",
            Self::Farm => "farm",
            Self::Life => "life",
            Self::Da => "da",
            Self::Armor => "armor",
            Self::ChangeCost => "change_cost",
            Self::ResistanceDeficit => "resistance_deficit",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::PracticalDps,
            Self::StaticDps,
            Self::Dps,
            Self::Clear,
            Self::Survival,
            Self::Burst,
            Self::Energy,
            Self::Buttons,
            Self::Apm,
            Self::Farm,
            Self::Life,
            Self::Da,
            Self::Armor,
            Self::ChangeCost,
            Self::ResistanceDeficit,
        ]
        .into_iter()
        .find(|metric| metric.name() == name.trim().to_ascii_lowercase())
    }

    pub fn maximize(self) -> bool {
        !matches!(
            self,
            Self::Buttons | Self::Apm | Self::Farm | Self::ChangeCost | Self::ResistanceDeficit
        )
    }
}

/// A display/query metric. Legacy archive dimensions and selected typed
/// frontier metrics share one query type so projected archive filters cannot
/// silently fall back to the old eight dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveMetric {
    Legacy(Dimension),
    Frontier(FrontierMetric),
}

/// One typed frontier axis. The direction must match the metric's canonical
/// direction, and epsilon must be finite and positive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrontierAxis {
    pub metric: FrontierMetric,
    pub maximize: bool,
    pub epsilon: f32,
}

impl FrontierAxis {
    pub fn new(metric: FrontierMetric, maximize: bool, epsilon: f32) -> Result<Self, String> {
        if maximize != metric.maximize() {
            return Err(format!(
                "frontier metric {} has canonical orientation {}",
                metric.name(),
                if metric.maximize() {
                    "maximize"
                } else {
                    "minimize"
                }
            ));
        }
        if !epsilon.is_finite() || epsilon <= 0.0 {
            return Err(format!(
                "frontier epsilon for {} must be positive and finite",
                metric.name()
            ));
        }
        Ok(Self {
            metric,
            maximize,
            epsilon,
        })
    }
}

/// A validated 2..=4 dimensional query schema. The fixed backing array keeps
/// projection values cheap and preserves `ArchivePoint: Copy` compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrontierSchema {
    pub axes: [FrontierAxis; 4],
    pub len: u8,
}

impl FrontierSchema {
    pub fn new(axes: Vec<FrontierAxis>) -> Result<Self, String> {
        if !(2..=4).contains(&axes.len()) {
            return Err("frontier schema must contain 2 to 4 axes".to_string());
        }
        let mut out = [FrontierAxis {
            metric: FrontierMetric::Dps,
            maximize: true,
            epsilon: 1.0,
        }; 4];
        for (index, axis) in axes.iter().copied().enumerate() {
            if axes[..index]
                .iter()
                .any(|prior| prior.metric == axis.metric)
            {
                return Err(format!(
                    "frontier metric {} appears more than once",
                    axis.metric.name()
                ));
            }
            FrontierAxis::new(axis.metric, axis.maximize, axis.epsilon)?;
            out[index] = axis;
        }
        Ok(Self {
            axes: out,
            len: axes.len() as u8,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(2..=4).contains(&self.len) {
            return Err("frontier schema must contain 2 to 4 axes".to_string());
        }
        for (index, axis) in self.axes[..self.len as usize].iter().enumerate() {
            FrontierAxis::new(axis.metric, axis.maximize, axis.epsilon)?;
            if self.axes[..index]
                .iter()
                .any(|prior| prior.metric == axis.metric)
            {
                return Err(format!(
                    "frontier metric {} appears more than once",
                    axis.metric.name()
                ));
            }
        }
        Ok(())
    }

    pub fn axes(&self) -> &[FrontierAxis] {
        &self.axes[..self.len as usize]
    }

    pub fn project(
        &self,
        point: &ArchivePoint,
        metrics: FrontierMetrics,
    ) -> Result<FrontierProjection, String> {
        let mut values = [0.0; 4];
        for (index, axis) in self.axes().iter().enumerate() {
            values[index] = metrics.value(axis.metric, point).ok_or_else(|| {
                format!(
                    "frontier metric {} is unavailable for this evaluation",
                    axis.metric.name()
                )
            })?;
            if !values[index].is_finite() {
                return Err(format!(
                    "frontier metric {} is not finite",
                    axis.metric.name()
                ));
            }
        }
        Ok(FrontierProjection {
            schema: *self,
            values,
        })
    }

    pub fn cell(&self, projection: &FrontierProjection) -> [i64; 4] {
        let mut cell = [0; 4];
        for (index, axis) in self.axes().iter().enumerate() {
            let q = (projection.values[index] / axis.epsilon).floor() as i64;
            cell[index] = if axis.maximize { q } else { -q };
        }
        cell
    }

    pub fn dominates(&self, a: &FrontierProjection, b: &FrontierProjection) -> bool {
        if a.schema != *self || b.schema != *self {
            return false;
        }
        let ca = self.cell(a);
        let cb = self.cell(b);
        let mut strict = false;
        for index in 0..self.len as usize {
            if ca[index] < cb[index] {
                return false;
            }
            strict |= ca[index] > cb[index];
        }
        strict
    }
}

/// Optional values used to project a fixed archive point into a selected
/// query schema. `PracticalDps` must be supplied by the execution evaluator.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrontierMetrics {
    pub practical_dps: Option<f32>,
    pub static_dps: Option<f32>,
    pub life: Option<f32>,
    pub da: Option<f32>,
    pub armor: Option<f32>,
    pub change_cost: Option<f32>,
    pub resistance_deficit: Option<f32>,
}

impl FrontierMetrics {
    pub fn value(self, metric: FrontierMetric, point: &ArchivePoint) -> Option<f32> {
        match metric {
            FrontierMetric::PracticalDps => self.practical_dps,
            FrontierMetric::StaticDps => self.static_dps,
            FrontierMetric::Dps => Some(point.value(Dimension::Dps)),
            FrontierMetric::Clear => Some(point.value(Dimension::Clear)),
            FrontierMetric::Survival => Some(point.value(Dimension::Survival)),
            FrontierMetric::Burst => Some(point.value(Dimension::Burst)),
            FrontierMetric::Energy => Some(point.value(Dimension::Energy)),
            FrontierMetric::Buttons => Some(point.value(Dimension::Buttons)),
            FrontierMetric::Apm => Some(point.value(Dimension::Apm)),
            FrontierMetric::Farm => Some(point.value(Dimension::Farm)),
            FrontierMetric::Life => self.life,
            FrontierMetric::Da => self.da,
            FrontierMetric::Armor => self.armor,
            FrontierMetric::ChangeCost => self.change_cost,
            FrontierMetric::ResistanceDeficit => self.resistance_deficit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrontierProjection {
    pub schema: FrontierSchema,
    pub values: [f32; 4],
}

/// The eight archive dimensions, in the canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    /// Primary-objective DPS (maximize).
    Dps,
    /// aggregated clear score (maximize).
    Clear,
    /// worst-scenario TTW-with-sustain, capped at the horizon
    /// (maximize).
    Survival,
    /// worst-scenario burst-window survival margin (maximize).
    Burst,
    /// Sustained energy surplus ratio (maximize).
    Energy,
    /// Allocated rotation buttons (minimize).
    Buttons,
    /// Estimated presses per minute (minimize).
    Apm,
    /// attainability proxy: affix + roll-jitter burden (minimize).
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

/// The balanced selection's smoothing floor: the effective weight of a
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
    /// Query-selected projection. `None` preserves the legacy eight-axis
    /// archive byte-for-byte.
    pub frontier: Option<FrontierProjection>,
}

impl ArchivePoint {
    pub fn new(values: [f32; 8]) -> Self {
        Self {
            values,
            frontier: None,
        }
    }

    pub fn with_projection(mut self, projection: FrontierProjection) -> Self {
        self.frontier = Some(projection);
        self
    }

    pub fn value(&self, dim: Dimension) -> f32 {
        self.values[dim as usize]
    }

    pub fn dps(&self) -> f32 {
        self.value(Dimension::Dps)
    }

    pub fn primary_value(&self) -> f32 {
        self.frontier
            .map(|projection| projection.values[0])
            .unwrap_or_else(|| self.dps())
    }

    pub(crate) fn better_primary_than(&self, other: &Self) -> bool {
        match (self.frontier, other.frontier) {
            (Some(a), Some(b)) if a.schema == b.schema => {
                if a.schema.axes[0].maximize {
                    a.values[0] > b.values[0]
                } else {
                    a.values[0] < b.values[0]
                }
            }
            _ => self.primary_value() > other.primary_value(),
        }
    }

    /// Raw Pareto dominance on the selected, compatible projection. Epsilon
    /// cells compress candidates; they do not make a strict gain a tie.
    fn raw_projection_dominates(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (self.frontier, other.frontier) else {
            return false;
        };
        if a.schema != b.schema {
            return false;
        }
        let mut better = false;
        for (index, axis) in a.schema.axes().iter().enumerate() {
            let (new, old) = (a.values[index], b.values[index]);
            if !new.is_finite() || !old.is_finite() {
                return false;
            }
            if axis.maximize {
                if new < old {
                    return false;
                }
                better |= new > old;
            } else {
                if new > old {
                    return false;
                }
                better |= new < old;
            }
        }
        better
    }

    /// All values finite (a NaN/inf build never enters the archive).
    pub fn is_finite(&self) -> bool {
        self.values.iter().all(|v| v.is_finite())
            && self.frontier.is_none_or(|projection| {
                projection.values[..projection.schema.len as usize]
                    .iter()
                    .all(|v| v.is_finite())
            })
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
        if let Some(projection) = point.frontier {
            return projection
                .schema
                .cell(&projection)
                .into_iter()
                .take(projection.schema.len as usize)
                .collect();
        }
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
        match (a.frontier, b.frontier) {
            (Some(a), Some(b)) if a.schema == b.schema => {}
            (None, None) => {}
            _ => return false,
        }
        let ca = self.cell(a);
        let cb = self.cell(b);
        if ca.len() != cb.len() {
            return false;
        }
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
                format!("--front-step entries must be \"dim=value\", got {item:?}")
            })?;
            let value: f32 = value.trim().parse().map_err(|_| {
                format!("--front-step value for {name:?} must be a number, got {value:?}")
            })?;
            out.push((name.trim().to_string(), value));
        }
        Ok(out)
    }
}

/// One archived build: the canonical hash, the build, and its point.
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
    pub schema: Option<FrontierSchema>,
    entries: Vec<ArchiveEntry>,
    by_cell: HashMap<Vec<i64>, usize>,
    by_hash: HashMap<u64, usize>,
    /// Candidate provenance keyed by the complete canonical candidate
    /// identity. The hash-to-identity index exists only because the compact
    /// `ArchiveEntry` API still exposes its historical u64 key.
    candidate_provenance: HashMap<String, CandidateProvenance>,
    candidate_identity_by_hash: HashMap<u64, String>,
}

/// Why a point did not join an archive. The categories follow the insertion
/// checks in evaluation order so callers can distinguish search starvation
/// from archive filtering without changing archive semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveRejection {
    NonFinite,
    InvalidCandidateProvenance,
    DuplicateHash,
    SchemaMismatch,
    CellRepresentative,
    Dominated,
}

/// Deterministic insertion accounting for an externally pooled study.
///
/// This is deliberately a thin wrapper around the production insertion
/// predicate. It does not alter epsilon cells, tie-breaking, or Pareto
/// semantics; callers control order and can therefore replay a recorded pool
/// exactly while retaining the reason each candidate was not kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveReplayStats {
    pub inserted: usize,
    pub duplicate_hash: usize,
    pub dominated: usize,
    pub same_cell: usize,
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
    /// The candidate's primary metric (DPS) sits more than one epsilon
    /// step below the baseline. Such a tradeoff is a search result, not an
    /// improvement of the user's build.
    PrimaryRegression,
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
    baseline_candidate: Option<CandidateBuild>,
    /// Legacy improve retains one primary epsilon step around the baseline.
    /// Product tradeoff fronts opt out so a real survival gain may spend a
    /// material amount of DPS; explicit policy floors remain the caller's
    /// responsibility.
    retain_primary_epsilon: bool,
    practical_dps_floor: Option<f32>,
}

impl ImprovementFront {
    pub fn new(config: ArchiveConfig, baseline: ArchiveEntry) -> Self {
        Self::with_primary_retention(config, baseline, true, None)
    }

    /// Construct a product tradeoff front. Its two-axis Pareto archive may
    /// retain a candidate below the baseline DPS when survival improves.
    pub fn new_product(config: ArchiveConfig, baseline: ArchiveEntry) -> Self {
        Self::with_primary_retention(config, baseline, false, None)
    }

    /// Construct a product tradeoff front with an absolute practical-DPS
    /// minimum. Candidates below the floor never enter the archive.
    pub fn new_with_practical_dps_floor(
        config: ArchiveConfig,
        baseline: ArchiveEntry,
        practical_dps_floor: Option<f32>,
    ) -> Self {
        Self::with_primary_retention(config, baseline, false, practical_dps_floor)
    }

    /// Attach the exact candidate identity for the visible baseline row.
    /// Owned product results use this to keep the baseline's physical roll
    /// provenance alongside every retained alternative.
    pub fn set_baseline_candidate(
        &mut self,
        candidate: CandidateBuild,
    ) -> Result<(), ImprovementRejection> {
        if candidate.build != self.baseline.build || candidate.validate().is_err() {
            return Err(ImprovementRejection::Archive(
                ArchiveRejection::InvalidCandidateProvenance,
            ));
        }
        self.baseline_candidate = Some(candidate);
        Ok(())
    }

    fn with_primary_retention(
        config: ArchiveConfig,
        baseline: ArchiveEntry,
        retain_primary_epsilon: bool,
        practical_dps_floor: Option<f32>,
    ) -> Self {
        let schema = baseline.point.frontier.map(|p| p.schema);
        Self {
            baseline,
            archive: Archive::new_with_schema(config, schema),
            baseline_candidate: None,
            retain_primary_epsilon,
            practical_dps_floor,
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
            if a.point.better_primary_than(&b.point) {
                std::cmp::Ordering::Less
            } else if b.point.better_primary_than(&a.point) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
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

    fn primary_improvement_value(&self, point: &ArchivePoint) -> f32 {
        point
            .frontier
            .and_then(|projection| {
                projection
                    .schema
                    .axes()
                    .iter()
                    .position(|axis| axis.metric == FrontierMetric::PracticalDps)
                    .map(|index| projection.values[index])
            })
            .unwrap_or_else(|| point.dps())
    }

    /// Add a candidate after the baseline-relative gates.
    pub fn insert(&mut self, candidate: ArchiveEntry) -> Result<(), ImprovementRejection> {
        self.check_baseline_gates(candidate.hash, &candidate.point)?;
        self.archive
            .insert_diagnosed(candidate.hash, candidate.build, candidate.point)
            .map(|_| ())
            .map_err(ImprovementRejection::Archive)
    }

    fn check_baseline_gates(
        &self,
        hash: u64,
        point: &ArchivePoint,
    ) -> Result<(), ImprovementRejection> {
        if hash == self.baseline.hash {
            return Err(ImprovementRejection::BaselineDuplicate);
        }
        if self.archive.cell_for(point).is_none()
            || self.archive.cell_for(&self.baseline.point).is_none()
        {
            return Err(ImprovementRejection::Archive(
                ArchiveRejection::SchemaMismatch,
            ));
        }
        if self.archive.cell_for(point) == self.archive.cell_for(&self.baseline.point)
            && (self.retain_primary_epsilon
                || !point.raw_projection_dominates(&self.baseline.point))
        {
            return Err(ImprovementRejection::BaselineCell);
        }
        if self
            .archive
            .config
            .cell_dominates(&self.baseline.point, point)
        {
            return Err(ImprovementRejection::BaselineDominated);
        }
        if let Some(floor) = self.practical_dps_floor {
            if self.primary_improvement_value(point) < floor {
                return Err(ImprovementRejection::PrimaryRegression);
            }
        } else if self.retain_primary_epsilon {
            let dps_epsilon = point
                .frontier
                .and_then(|projection| {
                    projection
                        .schema
                        .axes()
                        .iter()
                        .find(|axis| axis.metric == FrontierMetric::PracticalDps)
                        .map(|axis| axis.epsilon)
                })
                .unwrap_or_else(|| self.archive.config.epsilon(crate::archive::Dimension::Dps));
            if self.primary_improvement_value(point)
                < self.primary_improvement_value(&self.baseline.point) - dps_epsilon
            {
                return Err(ImprovementRejection::PrimaryRegression);
            }
        }
        Ok(())
    }

    /// Candidate-aware improvement insertion. Objective and baseline gates
    /// use the canonical build, while archive identity retains the physical
    /// provenance sidecar.
    pub fn insert_candidate(
        &mut self,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
    ) -> Result<(), ImprovementRejection> {
        if candidate.validate().is_err() {
            return Err(ImprovementRejection::Archive(
                ArchiveRejection::InvalidCandidateProvenance,
            ));
        }
        self.check_baseline_gates(hash, &point)?;
        self.archive
            .insert_candidate(hash, candidate, point)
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
            Self::InvalidCandidateProvenance => "invalid-candidate-provenance",
            Self::DuplicateHash => "duplicate-hash",
            Self::SchemaMismatch => "schema-mismatch",
            Self::CellRepresentative => "cell-representative",
            Self::Dominated => "dominated",
        }
    }
}

impl Archive {
    pub fn new(config: ArchiveConfig) -> Self {
        Self::new_with_schema(config, None)
    }

    pub fn new_with_schema(config: ArchiveConfig, schema: Option<FrontierSchema>) -> Self {
        Self {
            config,
            schema,
            entries: Vec::new(),
            by_cell: HashMap::new(),
            by_hash: HashMap::new(),
            candidate_provenance: HashMap::new(),
            candidate_identity_by_hash: HashMap::new(),
        }
    }

    pub(crate) fn cell_for(&self, point: &ArchivePoint) -> Option<Vec<i64>> {
        match (self.schema, point.frontier) {
            (None, None) => Some(self.config.cell(point)),
            (Some(schema), Some(projection)) if projection.schema == schema => Some(
                schema
                    .cell(&projection)
                    .into_iter()
                    .take(schema.len as usize)
                    .collect(),
            ),
            _ => None,
        }
    }

    fn cell_dominates_for(&self, a: &ArchivePoint, b: &ArchivePoint) -> bool {
        let (Some(ca), Some(cb)) = (self.cell_for(a), self.cell_for(b)) else {
            return false;
        };
        if ca.len() != cb.len() {
            return false;
        }
        let mut strict = false;
        for (x, y) in ca.iter().zip(cb.iter()) {
            if x < y {
                return false;
            }
            strict |= x > y;
        }
        strict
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
    pub fn from_entries(config: ArchiveConfig, entries: Vec<ArchiveEntry>) -> Result<Self, String> {
        let schema = entries
            .iter()
            .find_map(|entry| entry.point.frontier.map(|p| p.schema));
        Self::from_entries_with_schema(config, schema, entries)
    }

    pub fn from_entries_with_schema(
        config: ArchiveConfig,
        schema: Option<FrontierSchema>,
        entries: Vec<ArchiveEntry>,
    ) -> Result<Self, String> {
        if let Some(schema) = schema {
            schema.validate()?;
        }
        let mut archive = Self::new_with_schema(config, schema);
        for entry in entries {
            archive
                .insert_diagnosed(entry.hash, entry.build, entry.point)
                .map_err(|reason| format!("archive reconstruction rejected {}", reason.name()))?;
        }
        Ok(archive)
    }

    /// Rebuild a compacted archive from a superset of candidates.
    ///
    /// Duplicate, cell-losing, and dominated entries are the expected result
    /// of replaying bounded eviction history. Other insertion failures are
    /// hard errors, including non-finite points and schema mismatches.
    pub(crate) fn compact_from_entries(
        config: ArchiveConfig,
        schema: Option<FrontierSchema>,
        entries: Vec<ArchiveEntry>,
    ) -> Result<Self, String> {
        if let Some(schema) = schema {
            schema.validate()?;
        }
        let mut archive = Self::new_with_schema(config, schema);
        for entry in entries {
            match archive.insert_diagnosed(entry.hash, entry.build, entry.point) {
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

    fn rebuild_index(&mut self) {
        self.by_cell.clear();
        self.by_hash.clear();
        for (i, e) in self.entries.iter().enumerate() {
            if let Some(cell) = self.cell_for(&e.point) {
                self.by_cell.insert(cell, i);
            }
            self.by_hash.insert(e.hash, i);
        }
    }

    /// Remove the entry at `idx` and return it (the shared archive's
    /// eviction path: the caller retains the entry in the evicted history).
    pub fn remove_entry(&mut self, idx: usize) -> ArchiveEntry {
        let entry = self.entries.remove(idx);
        if let Some(identity) = self.candidate_identity_by_hash.remove(&entry.hash) {
            self.candidate_provenance.remove(&identity);
        }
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
        if new.raw_projection_dominates(cur) {
            return true;
        }
        if cur.raw_projection_dominates(new) {
            return false;
        }
        new.better_primary_than(cur)
            || (new.primary_value() == cur.primary_value() && new_hash < cur_hash)
    }

    /// Insert a build into the archive. Returns false when the point was
    /// rejected: an identical semantic build (same canonical hash), a
    /// dominated point, or a point that loses the cell-representative
    /// contest.
    #[allow(dead_code)]
    pub(crate) fn insert(&mut self, hash: u64, build: Build, point: ArchivePoint) -> bool {
        self.insert_diagnosed(hash, build, point).is_ok()
    }

    /// Insert a candidate while retaining its exact physical provenance.
    /// `hash` is an index key supplied by the evaluator; the sidecar remains
    /// available for exact identity checks and persistence.
    pub fn insert_candidate(
        &mut self,
        hash: u64,
        candidate: CandidateBuild,
        point: ArchivePoint,
    ) -> Result<ArchiveDelta, ArchiveRejection> {
        candidate
            .validate()
            .map_err(|_| ArchiveRejection::InvalidCandidateProvenance)?;
        let provenance = candidate.is_owned().then(|| candidate.provenance());
        let identity = format!("{hash:016x}:{}", candidate.provenance_identity());
        let delta = self.insert_diagnosed(hash, candidate.build, point)?;
        for entry in delta
            .replaced
            .iter()
            .chain(delta.removed_by_dominance.iter())
        {
            if let Some(identity) = self.candidate_identity_by_hash.remove(&entry.hash) {
                self.candidate_provenance.remove(&identity);
            }
        }
        if let Some(provenance) = provenance {
            self.candidate_identity_by_hash
                .insert(hash, identity.clone());
            self.candidate_provenance.insert(identity, provenance);
        }
        Ok(delta)
    }

    /// Return the exact candidate provenance retained for an archive entry.
    pub fn candidate_provenance(&self, hash: u64) -> Option<&CandidateProvenance> {
        let identity = self.candidate_identity_by_hash.get(&hash)?;
        self.candidate_provenance.get(identity)
    }

    /// Return the full candidate identity associated with a legacy archive
    /// hash. Consumers that compare exact physical copies should use this
    /// value rather than the compact hash alone.
    pub fn candidate_identity(&self, hash: u64) -> Option<&str> {
        self.candidate_identity_by_hash
            .get(&hash)
            .map(String::as_str)
    }

    /// Return the exact candidate attached to this archive row. The row is
    /// the authority for the structural build; a missing sidecar means this
    /// is a legacy/hypothetical entry and is reported as `None`.
    ///
    /// This entry-oriented API keeps projection and persistence callers from
    /// reconstructing provenance by hash and accidentally attaching it to a
    /// different structural duplicate.
    pub fn candidate_for_entry(
        &self,
        entry: &ArchiveEntry,
    ) -> Result<Option<CandidateBuild>, String> {
        let Some(provenance) = self.candidate_provenance(entry.hash) else {
            return Ok(None);
        };
        provenance
            .clone()
            .into_candidate(entry.build.clone())
            .map(Some)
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
        let Some(cell) = self.cell_for(&point) else {
            return Err(ArchiveRejection::SchemaMismatch);
        };
        if self.by_hash.contains_key(&hash) {
            return Err(ArchiveRejection::DuplicateHash);
        }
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
            .any(|e| self.cell_dominates_for(&e.point, &point))
        {
            return Err(ArchiveRejection::Dominated);
        }

        let dominated_indices: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                (Some(idx) != replaced_idx && self.cell_dominates_for(&point, &entry.point))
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

    /// Replay a deterministic candidate pool through the authoritative
    /// archive insertion path and count non-fatal losses by reason.
    pub fn replay_diagnosed(
        &mut self,
        entries: impl IntoIterator<Item = ArchiveEntry>,
    ) -> Result<ArchiveReplayStats, ArchiveRejection> {
        let mut stats = ArchiveReplayStats::default();
        for entry in entries {
            match self.insert_diagnosed(entry.hash, entry.build, entry.point) {
                Ok(_) => stats.inserted += 1,
                Err(ArchiveRejection::DuplicateHash) => stats.duplicate_hash += 1,
                Err(ArchiveRejection::Dominated) => stats.dominated += 1,
                Err(ArchiveRejection::CellRepresentative) => stats.same_cell += 1,
                Err(error) => return Err(error),
            }
        }
        Ok(stats)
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

    /// The weighted selection (the `balanced` rule): the entry
    /// maximizing `Σ w_d · norm_d` over the archive, where `norm_d` is the
    /// direction-aware min-max normalization of dimension `d` (degenerate
    /// dimensions — identical across the archive — normalize to 1.0 for every
    /// entry).
    /// Default weights are 1.0 per dimension; `weights` must have 8 entries
    /// aligned with `DIMENSIONS`.
    ///
    /// each dimension's contribution is bounded to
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

/// The attainability (farmability) proxy of a build, documented as a
/// deterministic burden score over the model's roll data (minimize):
///
/// - 1.0 per equipped ascended affix (`affix_ascended_tier`: the GDX3
///   ascendant-mode affixes, the rarest obtainable layer the model knows);
/// - 0.25 + jitter/100 per other equipped affix (an affix must be farmed;
///   its `lootRandomizerJitter` is the width of the roll the game applies —
///   the jitter census spans 5-55%);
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
            farm += 0.25 + affix.jitter.abs() / 100.0;
        }
        if build.gear.ascended.contains_key(slot) {
            farm += 1.0;
        }
    }
    farm
}

/// The complete archive point of a build: `dps` is the objective's primary
/// DPS (caller-supplied; every other dimension is derived here from the
/// loaded model and the build's own result). The clear score comes from
/// the default ensemble (the two clear-relevant presets); the survival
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
    archive_point_with_survival(
        ev,
        build,
        main_skill,
        char_cfg,
        rotation,
        dps,
        metrics,
        regen,
        cost,
        life,
        &gd_survival::SurvivalConfig::default(),
    )
}

/// Complete archive point with an explicit survival ensemble. This preserves
/// the legacy helper while allowing product tradeoff searches to make the
/// selected encounter and difficulty part of archive identity.
#[allow(clippy::too_many_arguments)]
pub fn archive_point_with_survival(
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
    scfg: &gd_survival::SurvivalConfig,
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

    let primary_res = results.first();
    let (survival, burst) = if let Some(res) = primary_res {
        let breakdown = gd_survival::defense_breakdown(
            &res.sheet,
            scfg.difficulty,
            res.leech.health_per_second,
        );
        let ehp = if breakdown.ehp_reference.is_finite() {
            breakdown.ehp_reference as f32
        } else {
            0.0
        };
        let worst_max_hit = breakdown
            .max_hit_by_type
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold(f64::INFINITY, f64::min);
        let burst = if worst_max_hit.is_finite() && life > 0.0 {
            (worst_max_hit as f32) / life
        } else {
            0.0
        };
        (ehp, burst)
    } else {
        (0.0, 0.0)
    };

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
/// Which writer produced a `gdmm-front-v1` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontFileKind {
    Improvement,
    Search,
}

/// Source universe used for an archived candidate.  Older files omit this
/// field and therefore decode as hypothetical Build-only entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSourceMode {
    Hypothetical,
    Owned,
}

impl Default for CandidateSourceMode {
    fn default() -> Self {
        Self::Hypothetical
    }
}

fn is_hypothetical_source(mode: &CandidateSourceMode) -> bool {
    *mode == CandidateSourceMode::Hypothetical
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveFile {
    pub format: String,
    pub kind: FrontFileKind,
    pub version: u32,
    /// The canonical dimension order (the archive's `scores` maps use these
    /// names).
    pub dimensions: Vec<String>,
    pub epsilons: std::collections::BTreeMap<String, f32>,
    pub target: TargetJson,
    pub generated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontier_schema: Option<FrontierSchema>,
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
    #[serde(default = "default_pack_size")]
    pub pack_size: f32,
    #[serde(default = "default_pack_radius")]
    pub pack_radius: f32,
}

fn default_pack_size() -> f32 {
    TargetProfile::default().pack_size
}

fn default_pack_radius() -> f32 {
    TargetProfile::default().pack_radius
}

impl From<TargetProfile> for TargetJson {
    fn from(t: TargetProfile) -> Self {
        Self {
            resists: t.resists,
            da: t.da,
            armor: t.armor,
            absorption: t.absorption,
            freeze_eligible: t.freeze_eligible,
            pack_size: t.pack_size,
            pack_radius: t.pack_radius,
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
            pack_size: t.pack_size,
            pack_radius: t.pack_radius,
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
    /// Whether this row came from the hypothetical game universe or an
    /// exact owned physical source.  This is explicit so replay cannot
    /// silently treat a missing owned sidecar as a valid candidate.
    #[serde(default, skip_serializing_if = "is_hypothetical_source")]
    pub source_mode: CandidateSourceMode,
    /// Exact physical candidate sidecar, when this entry came from an owned
    /// candidate. Legacy archives omit it and remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<CandidateProvenance>,
    /// Baseline delta, present only in improvement-front files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<crate::delta::ActionableDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontier: Option<FrontierProjection>,
}

impl ArchiveBuildJson {
    /// Decode this archived build and, when present, reattach its exact
    /// physical candidate provenance. Missing provenance is a legacy
    /// Build-only entry; malformed provenance is rejected.
    pub fn candidate(&self) -> Result<Option<CandidateBuild>, String> {
        if self.source_mode == CandidateSourceMode::Owned && self.provenance.is_none() {
            return Err("owned archive row is missing candidate provenance".to_string());
        }
        if self.source_mode == CandidateSourceMode::Hypothetical && self.provenance.is_some() {
            return Err("hypothetical archive row carries owned provenance".to_string());
        }
        let build = build_from_spec_json(&self.build)
            .ok_or_else(|| "archive build is not a valid build spec".to_string())?;
        self.provenance
            .clone()
            .map(|provenance| provenance.into_candidate(build))
            .transpose()
    }

    /// Replay this entry against currently loaded source fingerprints. A
    /// legacy Build-only entry returns `None`; owned entries fail closed when
    /// their source is missing or stale.
    pub fn candidate_against(
        &self,
        source_fingerprints: &std::collections::BTreeMap<String, String>,
    ) -> Result<Option<CandidateBuild>, String> {
        self.candidate()?
            .map(|candidate| {
                candidate.validate_source_fingerprints(source_fingerprints)?;
                Ok(candidate)
            })
            .transpose()
    }
}

/// JSON output for a baseline-relative improve run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImprovementFile {
    pub format: String,
    pub kind: FrontFileKind,
    pub version: u32,
    pub dimensions: Vec<String>,
    pub epsilons: std::collections::BTreeMap<String, f32>,
    pub target: TargetJson,
    pub generated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontier_schema: Option<FrontierSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_cost_weights: Option<gd_model::build_policy::ChangeCostWeights>,
    /// Selected subsystem. `None` means that the ordinary improve search ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<Vec<String>>,
    /// Source metadata copied from the input spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<serde_json::Value>,
    /// User policy copied from the input spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<serde_json::Value>,
    /// Product operation metadata such as the selected encounter, portfolio
    /// preference names, and per-scenario diagnostics. Optional so ordinary
    /// improve fronts keep their existing representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<serde_json::Value>,
    /// Wall-clock discovery times for this run, present only when result
    /// timing was enabled and at least one improvement was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<FrontTiming>,
    pub baseline: ArchiveBuildJson,
    pub improvements: Vec<ArchiveBuildJson>,
}

/// Time-to-first-improvement and time-to-current-best, in seconds from
/// search start. Derived from per-candidate archive-insertion stamps.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrontTiming {
    pub first_improvement_secs: f32,
    pub best_found_secs: f32,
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
        Self::from_front_with_deltas_and_weights(
            front, target, generated, preset, source, policy, deltas, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_front_with_deltas_and_weights(
        front: &ImprovementFront,
        target: &TargetProfile,
        generated: String,
        preset: Option<Vec<String>>,
        source: Option<serde_json::Value>,
        policy: Option<serde_json::Value>,
        deltas: &std::collections::HashMap<u64, crate::delta::ActionableDelta>,
        change_cost_weights: Option<gd_model::build_policy::ChangeCostWeights>,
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
            let owned_candidate = if entry.hash == front.baseline.hash {
                front
                    .baseline_candidate
                    .as_ref()
                    .filter(|candidate| candidate.is_owned())
            } else {
                None
            };
            let provenance = if let Some(candidate) = owned_candidate {
                Some(candidate.provenance())
            } else {
                front.archive.candidate_provenance(entry.hash).cloned()
            };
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
                source_mode: if provenance.is_some() {
                    CandidateSourceMode::Owned
                } else {
                    CandidateSourceMode::Hypothetical
                },
                provenance,
                delta: deltas.get(&entry.hash).cloned(),
                frontier: entry.point.frontier,
            }
        };
        let improvements: Vec<_> = front.ordered_candidates().iter().map(json).collect();
        Self {
            format: "gdmm-front-v1".to_string(),
            kind: FrontFileKind::Improvement,
            version: 1,
            dimensions: DIMENSIONS.map(|d| d.name().to_string()).to_vec(),
            epsilons,
            target: (*target).into(),
            generated,
            frontier_schema: front.baseline.point.frontier.map(|p| p.schema),
            change_cost_weights,
            preset,
            source,
            policy,
            product: None,
            timing: None,
            baseline: json(&front.baseline),
            improvements,
        }
    }

    /// Stable product table for improve output. Columns follow the selected
    /// schema, then the fixed baseline-relative metadata columns.
    fn front_rows(&self) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
        self.front_rows_for(None)
    }

    fn front_rows_for(
        &self,
        requested: Option<&str>,
    ) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
        if let Some(schema) = self.frontier_schema {
            for build in std::iter::once(&self.baseline).chain(self.improvements.iter()) {
                match build.frontier {
                    Some(projection) if projection.schema == schema => {}
                    Some(_) => {
                        return Err(
                            "improvement projection does not match the selected schema".to_string()
                        );
                    }
                    None => {
                        return Err(
                            "improvement build is missing its selected projection".to_string()
                        );
                    }
                }
            }
        }
        let axes: Vec<(String, Option<FrontierAxis>)> = if let Some(schema) = self.frontier_schema {
            let available: Vec<FrontierMetric> =
                schema.axes().iter().map(|axis| axis.metric).collect();
            let metrics = if let Some(requested) =
                requested.filter(|value| !value.trim().is_empty())
            {
                requested
                    .split(',')
                    .map(str::trim)
                    .filter(|token| !token.is_empty())
                    .map(|token| {
                        let metric = FrontierMetric::parse(token)
                            .ok_or_else(|| format!("unknown selected frontier metric {token:?}"))?;
                        if !available.contains(&metric) {
                            return Err(format!(
                                "selected frontier metric {token:?} is not present in the archive schema"
                            ));
                        }
                        Ok(metric)
                    })
                    .collect::<Result<Vec<_>, String>>()?
            } else {
                available
            };
            let mut seen = std::collections::HashSet::new();
            if metrics.is_empty() {
                return Err("no selected frontier metrics requested".to_string());
            }
            if metrics.iter().any(|metric| !seen.insert(*metric)) {
                return Err("selected frontier metric appears more than once".to_string());
            }
            metrics
                .iter()
                .map(|metric| {
                    (
                        metric.name().to_string(),
                        schema
                            .axes()
                            .iter()
                            .copied()
                            .find(|axis| axis.metric == *metric),
                    )
                })
                .collect()
        } else {
            let names = requested
                .filter(|value| !value.trim().is_empty())
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|token| !token.is_empty())
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| self.dimensions.clone());
            let mut axes = Vec::new();
            for name in names {
                if Dimension::parse(&name).is_none() {
                    return Err(format!("unknown archive dimension {name:?}"));
                }
                axes.push((name, None));
            }
            if axes.is_empty() {
                return Err("no archive dimensions selected".to_string());
            }
            axes
        };
        let mut columns = vec!["build".to_string(), "hash".to_string()];
        for (name, _) in &axes {
            columns.push(name.clone());
            columns.push(format!("{name}_delta"));
            columns.push(format!("{name}_percent"));
        }
        columns.extend([
            "weighted_change_cost".to_string(),
            "change_vector".to_string(),
            "confidence".to_string(),
            "explain".to_string(),
        ]);
        let value = |build: &ArchiveBuildJson, name: &str, axis: Option<FrontierAxis>| {
            let projected = axis.and_then(|axis| {
                let projection = build.frontier?;
                if self.frontier_schema != Some(projection.schema) {
                    return None;
                }
                let index = projection
                    .schema
                    .axes()
                    .iter()
                    .position(|candidate| *candidate == axis)?;
                Some(projection.values[index])
            });
            if axis.is_some() {
                projected
            } else {
                build.scores.get(name).copied()
            }
        };
        let baseline = &self.baseline;
        let rows: Vec<Vec<String>> = std::iter::once(&self.baseline)
            .chain(self.improvements.iter())
            .enumerate()
            .map(|(index, build)| {
                let mut row = vec![(index + 1).to_string(), build.hash.clone()];
                for (name, axis) in &axes {
                    let current = value(build, name, *axis);
                    let before = value(baseline, name, *axis);
                    let delta = current
                        .zip(before)
                        .map(|(current, before)| current - before);
                    let percent = current.zip(before).and_then(|(current, before)| {
                        (before != 0.0).then_some((current - before) / before * 100.0)
                    });
                    row.push(current.map(format_value).unwrap_or_else(|| "?".to_string()));
                    row.push(delta.map(format_value).unwrap_or_else(|| "?".to_string()));
                    row.push(percent.map(format_value).unwrap_or_else(|| "?".to_string()));
                }
                let weighted = self
                    .frontier_schema
                    .and_then(|schema| {
                        schema
                            .axes()
                            .iter()
                            .position(|axis| axis.metric == FrontierMetric::ChangeCost)
                    })
                    .and_then(|index| build.frontier.map(|projection| projection.values[index]));
                let vector = build
                    .delta
                    .as_ref()
                    .map(|delta| {
                        serde_json::to_string(&delta.change_cost.vector)
                            .unwrap_or_else(|_| "?".to_string())
                    })
                    .unwrap_or_else(|| "-".to_string());
                let confidence = build
                    .delta
                    .as_ref()
                    .map(|delta| delta.confidence.relative.as_str())
                    .unwrap_or("-");
                let explain = build
                    .delta
                    .as_ref()
                    .map(|delta| delta.explain.command.as_str())
                    .unwrap_or("-");
                row.extend([
                    weighted
                        .map(format_value)
                        .unwrap_or_else(|| "?".to_string()),
                    vector,
                    confidence.to_string(),
                    explain.to_string(),
                ]);
                row
            })
            .collect();
        Ok((columns, rows))
    }

    pub fn render_front_table(&self) -> Result<String, String> {
        let (columns, rows) = self.front_rows()?;
        Ok(render_aligned_table(&columns, &rows))
    }

    /// Render an improvement front over requested selected metrics.
    ///
    /// A schema-bearing file accepts only metrics in its schema, in the
    /// requested order. A legacy file keeps its historical dimensions.
    pub fn render_front_query_table(&self, requested: Option<&str>) -> Result<String, String> {
        let (columns, rows) = self.front_rows_for(requested)?;
        Ok(render_aligned_table(&columns, &rows))
    }

    /// Stable CSV route with the same columns as `render_front_table`.
    pub fn render_front_csv(&self) -> Result<String, String> {
        let (columns, rows) = self.front_rows()?;
        Ok(render_csv_rows(columns, rows))
    }

    /// Render CSV over requested selected metrics.
    pub fn render_front_query_csv(&self, requested: Option<&str>) -> Result<String, String> {
        let (columns, rows) = self.front_rows_for(requested)?;
        Ok(render_csv_rows(columns, rows))
    }
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn render_aligned_table(header: &[String], rows: &[Vec<String>]) -> String {
    let widths: Vec<usize> = (0..header.len())
        .map(|column| {
            header[column]
                .len()
                .max(rows.iter().map(|row| row[column].len()).max().unwrap_or(0))
        })
        .collect();
    let line = |cells: &[String]| {
        cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:>width$}"))
            .collect::<Vec<_>>()
            .join("  ")
    };
    let mut out = line(header);
    out.push('\n');
    for row in rows {
        out.push_str(&line(row));
        out.push('\n');
    }
    out
}

fn render_csv_rows(header: Vec<String>, rows: Vec<Vec<String>>) -> String {
    std::iter::once(header)
        .chain(rows)
        .map(|row| {
            row.iter()
                .map(|value| csv_escape(value))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn format_value(value: f32) -> String {
    if value.is_finite() {
        format!("{value:.3}")
    } else {
        "?".to_string()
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
                source_mode: if archive.candidate_provenance(e.hash).is_some() {
                    CandidateSourceMode::Owned
                } else {
                    CandidateSourceMode::Hypothetical
                },
                provenance: archive.candidate_provenance(e.hash).cloned(),
                delta: None,
                frontier: e.point.frontier,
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
            format: "gdmm-front-v1".to_string(),
            kind: FrontFileKind::Search,
            version: 1,
            dimensions: DIMENSIONS.map(|d| d.name().to_string()).to_vec(),
            epsilons,
            target: (*target).into(),
            generated,
            frontier_schema: archive.schema,
            builds,
        }
    }

    /// Reconstruct the archive and its exact candidate sidecars from a
    /// persisted file. Owned rows are validated against the currently loaded
    /// source fingerprints before insertion; missing or stale sources fail
    /// closed. Legacy hypothetical rows remain Build-only candidates.
    pub fn reconstruct_archive(
        &self,
        source_fingerprints: &std::collections::BTreeMap<String, String>,
    ) -> Result<Archive, String> {
        self.dimensions(None)?;
        let mut config = ArchiveConfig::default();
        for (name, epsilon) in &self.epsilons {
            let Some(dim) = Dimension::parse(name) else {
                return Err(format!(
                    "archive carries unknown epsilon dimension {name:?}"
                ));
            };
            if !epsilon.is_finite() || *epsilon <= 0.0 {
                return Err(format!(
                    "archive epsilon for {name:?} must be positive and finite"
                ));
            }
            config.epsilons[dim as usize] = *epsilon;
        }
        let mut archive = Archive::new_with_schema(config, self.frontier_schema);
        for row in &self.builds {
            let hash = u64::from_str_radix(&row.hash, 16)
                .map_err(|_| format!("invalid archive build hash {:?}", row.hash))?;
            let mut values = [0.0; 8];
            for dim in DIMENSIONS {
                let Some(value) = row.scores.get(dim.name()).copied() else {
                    return Err(format!(
                        "archive row {} is missing {} score",
                        row.hash,
                        dim.name()
                    ));
                };
                values[dim as usize] = value;
            }
            let point = ArchivePoint {
                values,
                frontier: row.frontier,
            };
            let candidate = row
                .candidate_against(source_fingerprints)?
                .unwrap_or_else(|| {
                    CandidateBuild::new(
                        build_from_spec_json(&row.build).expect("validated archive build"),
                    )
                });
            archive
                .insert_candidate(hash, candidate, point)
                .map_err(|reason| format!("archive reconstruction rejected {}", reason.name()))?;
        }
        Ok(archive)
    }

    /// Validate the file structure (format/version/dimension names) and
    /// return the requested dimension subset in the request order (default:
    /// the file's full order).
    pub fn dimensions(&self, requested: Option<&str>) -> Result<Vec<Dimension>, String> {
        if self.format != "gdmm-front-v1" || self.kind != FrontFileKind::Search {
            return Err(format!(
                "not a search front file: format {:?}, kind {:?}; expected gdmm-front-v1 with kind \"search\"",
                self.format, self.kind
            ));
        }
        if self.version != 1 {
            return Err(format!("unsupported archive version {}", self.version));
        }
        if let Some(schema) = self.frontier_schema {
            schema.validate()?;
            if requested.is_some() {
                return Err(
                    "projected archives require typed frontier metrics; use query_metrics"
                        .to_string(),
                );
            }
        }
        for build in &self.builds {
            match (self.frontier_schema, build.frontier) {
                (Some(schema), Some(projection)) if projection.schema == schema => {}
                (None, None) => {}
                (Some(_), None) => {
                    return Err(
                        "archive schema metadata has a build without a projection".to_string()
                    );
                }
                _ => {
                    return Err(
                        "archive build projection does not match archive schema".to_string()
                    );
                }
            }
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

    pub fn query_metrics(&self, requested: Option<&str>) -> Result<Vec<ArchiveMetric>, String> {
        if self.frontier_schema.is_none() {
            return self
                .dimensions(requested)
                .map(|dimensions| dimensions.into_iter().map(ArchiveMetric::Legacy).collect());
        }
        let schema = self.frontier_schema.expect("checked above");
        schema.validate()?;
        let available: Vec<FrontierMetric> = schema.axes().iter().map(|axis| axis.metric).collect();
        let Some(requested) = requested.filter(|value| !value.trim().is_empty()) else {
            return Ok(available.into_iter().map(ArchiveMetric::Frontier).collect());
        };
        let mut selected = Vec::new();
        for token in requested
            .split(',')
            .map(str::trim)
            .filter(|token| !token.is_empty())
        {
            let metric = FrontierMetric::parse(token).ok_or_else(|| {
                format!(
                    "unknown selected frontier metric {token:?} (available: {})",
                    available
                        .iter()
                        .map(|metric| metric.name())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
            if !available.contains(&metric) {
                return Err(format!(
                    "selected frontier metric {token:?} is not present in the archive schema"
                ));
            }
            if selected.contains(&metric) {
                return Err(format!(
                    "selected frontier metric {token:?} appears more than once"
                ));
            }
            selected.push(metric);
        }
        if selected.is_empty() {
            return Err("no selected frontier metrics requested".to_string());
        }
        Ok(selected.into_iter().map(ArchiveMetric::Frontier).collect())
    }

    pub fn render_query_table(&self, requested: Option<&str>) -> Result<String, String> {
        let metrics = self.query_metrics(requested)?;
        if self.frontier_schema.is_none() {
            let dimensions: Vec<Dimension> = metrics
                .into_iter()
                .map(|metric| match metric {
                    ArchiveMetric::Legacy(dimension) => dimension,
                    ArchiveMetric::Frontier(_) => unreachable!(),
                })
                .collect();
            return Ok(self.render_table(&dimensions));
        }
        let (header, rows) = self.selected_rows_for(&metrics)?;
        Ok(render_aligned_table(&header, &rows))
    }

    pub fn render_query_csv(&self, requested: Option<&str>) -> Result<String, String> {
        let metrics = self.query_metrics(requested)?;
        if self.frontier_schema.is_none() {
            let dimensions: Vec<Dimension> = metrics
                .into_iter()
                .map(|metric| match metric {
                    ArchiveMetric::Legacy(dimension) => dimension,
                    ArchiveMetric::Frontier(_) => unreachable!(),
                })
                .collect();
            return Ok(self.render_csv(&dimensions));
        }
        let (header, rows) = self.selected_rows_for(&metrics)?;
        Ok(render_csv_rows(header, rows))
    }

    /// Render the archive as an aligned table over the given dimensions.
    pub fn render_table(&self, dims: &[Dimension]) -> String {
        if self.frontier_schema.is_some() {
            return self.render_selected_table();
        }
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
        if self.frontier_schema.is_some() {
            return self.render_selected_csv();
        }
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

    fn selected_rows(&self) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
        let Some(schema) = self.frontier_schema else {
            return Err("selected archive rendering requires a frontier schema".to_string());
        };
        let metrics = schema
            .axes()
            .iter()
            .copied()
            .map(|axis| ArchiveMetric::Frontier(axis.metric))
            .collect::<Vec<_>>();
        self.selected_rows_for(&metrics)
    }

    fn selected_rows_for(
        &self,
        metrics: &[ArchiveMetric],
    ) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
        let Some(schema) = self.frontier_schema else {
            return Err("selected archive rendering requires a frontier schema".to_string());
        };
        schema.validate()?;
        let columns: Vec<String> = std::iter::once("build".to_string())
            .chain(std::iter::once("hash".to_string()))
            .chain(metrics.iter().map(|metric| match metric {
                ArchiveMetric::Frontier(metric) => metric.name().to_string(),
                ArchiveMetric::Legacy(dimension) => dimension.name().to_string(),
            }))
            .collect();
        let rows = self
            .builds
            .iter()
            .enumerate()
            .map(|(index, build)| {
                let projection = build.frontier.ok_or_else(|| {
                    "archive build is missing its selected frontier projection".to_string()
                })?;
                if projection.schema != schema {
                    return Err("archive build has a mismatched frontier schema".to_string());
                }
                let mut row = vec![(index + 1).to_string(), build.hash.clone()];
                for metric in metrics {
                    let axis = match metric {
                        ArchiveMetric::Frontier(metric) => schema
                            .axes()
                            .iter()
                            .position(|axis| axis.metric == *metric)
                            .ok_or_else(|| {
                                "selected metric is not present in the archive schema".to_string()
                            })?,
                        ArchiveMetric::Legacy(_) => {
                            return Err(
                                "legacy dimensions cannot query a projected archive".to_string()
                            );
                        }
                    };
                    row.push(format_value(projection.values[axis]));
                }
                Ok(row)
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok((columns, rows))
    }

    fn render_selected_table(&self) -> String {
        let Ok((header, rows)) = self.selected_rows() else {
            return "error: archive selected frontier projection is invalid\n".to_string();
        };
        let widths: Vec<usize> = (0..header.len())
            .map(|column| {
                header[column]
                    .len()
                    .max(rows.iter().map(|row| row[column].len()).max().unwrap_or(0))
            })
            .collect();
        let line = |cells: &[String]| {
            cells
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:>width$}"))
                .collect::<Vec<_>>()
                .join("  ")
        };
        let mut out = line(&header);
        out.push('\n');
        for row in rows {
            out.push_str(&line(&row));
            out.push('\n');
        }
        out
    }

    fn render_selected_csv(&self) -> String {
        let Ok((header, rows)) = self.selected_rows() else {
            return "error: archive selected frontier projection is invalid\n".to_string();
        };
        std::iter::once(header)
            .chain(rows)
            .map(|row| {
                row.iter()
                    .map(|value| csv_escape(value))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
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
            ("ascended", &build.gear.ascended),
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
    let mut spec = serde_json::json!({
        "level": build.level,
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
    });
    if let Some(budgets) = &build.point_budgets {
        spec["point_budgets"] = serde_json::json!({
            "skills": budgets.skills,
            "attributes": budgets.attributes,
            "devotions": budgets.devotions,
        });
    }
    spec
}

/// The inverse of [`build_spec_json`]: parse the opaque build-spec JSON back
/// into a `Build` (the warm-start chain's seed). The spec's target fields
/// (`enemy_*`) are evaluation-context metadata and ignored; `None` when the
/// value is not a spec `build_spec_json` would produce.
pub fn build_from_spec_json(value: &serde_json::Value) -> Option<Build> {
    let obj = value.as_object()?;
    let point_budgets = match obj.get("point_budgets") {
        None => {
            if obj
                .get("source")
                .and_then(|source| source.get("import_save"))
                .is_some()
            {
                return None;
            }
            None
        }
        Some(value) => {
            let obj = value.as_object()?;
            let field = |key: &str| -> Option<u32> { obj.get(key)?.as_u64()?.try_into().ok() };
            Some(gd_model::build_spec::PointBudgets {
                skills: field("skills")?,
                attributes: field("attributes")?,
                devotions: field("devotions")?,
            })
        }
    };
    let level: u32 = obj
        .get("level")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .try_into()
        .ok()?;
    if let Some(budgets) = point_budgets {
        budgets.validate_for_level(level).ok()?;
    }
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
                ("ascended", &mut gear.ascended),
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
    let rolls = match obj.get("rolls") {
        None => std::collections::BTreeMap::new(),
        Some(value) => {
            let rolls_obj = value.as_object()?;
            rolls_obj
                .iter()
                .map(|(slot, value)| {
                    let fields = value.as_object()?;
                    let number = |name: &str| -> Option<u32> {
                        fields
                            .get(name)
                            .map_or(Some(0), |value| value.as_u64()?.try_into().ok())
                    };
                    Some((
                        slot.clone(),
                        gd_model::build_spec::SlotRollSeeds {
                            item_seed: number("item_seed")?,
                            component_seed: number("component_seed")?,
                            augment_seed: number("augment_seed")?,
                            seed_rerolls: number("seed_rerolls")?,
                            affix_rerolls: number("affix_rerolls")?,
                        },
                    ))
                })
                .collect::<Option<std::collections::BTreeMap<_, _>>>()?
        }
    };
    Some(Build {
        point_budgets,
        rolls,
        level,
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
    use gd_model::build_spec::Build;

    fn point(v: [f32; 8]) -> ArchivePoint {
        ArchivePoint::new(v)
    }

    #[test]
    fn archive_target_round_trips_pack_geometry_and_reads_legacy_json() {
        use gd_model::clear::{ClearMeta, Pack, clear_score};

        let target = TargetProfile {
            resists: [15.0; gd_model::damage::N_TYPES],
            da: 2_500.0,
            armor: 1_000.0,
            absorption: 80.0,
            freeze_eligible: true,
            pack_size: 12.0,
            pack_radius: 8.0,
        };
        let mut json = serde_json::to_value(TargetJson::from(target)).unwrap();
        let replayed =
            TargetProfile::from(serde_json::from_value::<TargetJson>(json.clone()).unwrap());
        assert_eq!(replayed, target);
        assert_eq!(
            gd_evaluator::hashes::hash_target(&replayed),
            gd_evaluator::hashes::hash_target(&target)
        );
        let meta = ClearMeta {
            radius: 4.0,
            ..ClearMeta::default()
        };
        let expected = clear_score(&meta, &Pack::from_target(&target));
        assert!(expected.score > 0.0);
        assert_eq!(clear_score(&meta, &Pack::from_target(&replayed)), expected);

        let fields = json.as_object_mut().unwrap();
        fields.remove("pack_size");
        fields.remove("pack_radius");
        let legacy = TargetProfile::from(serde_json::from_value::<TargetJson>(json).unwrap());
        let defaults = TargetProfile::default();
        assert_eq!(
            legacy,
            TargetProfile {
                pack_size: defaults.pack_size,
                pack_radius: defaults.pack_radius,
                ..target
            }
        );
    }

    #[test]
    fn archived_legacy_import_cannot_gain_unearned_points() {
        let build = Build {
            level: 42,
            ..Default::default()
        };
        let mut spec = build_spec_json(&build, &TargetProfile::default());
        assert!(build_from_spec_json(&spec).is_some());
        spec["source"] = serde_json::json!({"import_save": "legacy"});
        assert!(build_from_spec_json(&spec).is_none());
        spec["point_budgets"] =
            serde_json::json!({"skills": 31, "attributes": 17, "devotions": 56});
        assert!(build_from_spec_json(&spec).is_none());
        spec["point_budgets"]["devotions"] = serde_json::json!(12);
        assert!(build_from_spec_json(&spec).is_some());
    }

    #[test]
    fn selected_frontier_ignores_unselected_archive_axes() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::StaticDps, true, 10.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let a = schema
            .project(
                &point([100.0, 0.0, 10.0, 0.0, 0.0, 9.0, 200.0, 9.0]),
                FrontierMetrics {
                    static_dps: Some(100.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let b = schema
            .project(
                &point([100.0, 1.0, 10.0, 0.0, 0.0, 1.0, 10.0, 0.1]),
                FrontierMetrics {
                    static_dps: Some(100.0),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(schema.cell(&a), schema.cell(&b));
        assert!(!schema.dominates(&a, &b));
    }

    #[test]
    fn static_and_practical_metrics_are_separate_values() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::StaticDps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 1.0).unwrap(),
        ])
        .unwrap();
        let point = point([10.0; 8]);
        let projection = schema
            .project(
                &point,
                FrontierMetrics {
                    static_dps: Some(10.0),
                    practical_dps: Some(20.0),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(projection.values[..2], [10.0, 20.0]);
    }

    #[test]
    fn selected_archive_axes_change_the_retained_front() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::Dps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let mut archive = Archive::new_with_schema(ArchiveConfig::default(), Some(schema));
        for (hash, survival) in [(1, 10.0), (2, 20.0)] {
            let point = point([100.0, 0.0, survival, 0.0, 0.0, 0.0, 0.0, 0.0]);
            let projection = schema.project(&point, FrontierMetrics::default()).unwrap();
            assert!(
                archive
                    .insert_diagnosed_for_test(
                        hash,
                        Build::default(),
                        point.with_projection(projection),
                    )
                    .is_ok()
            );
        }
        assert_eq!(archive.len(), 1);
        assert!(archive.entries().iter().any(|entry| entry.hash == 2));
    }

    #[test]
    fn explicit_nonlegacy_frontier_axis_changes_generic_archive_selection() {
        let raw = point([100.0, 0.0, 10.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        let lower_dps = point([90.0, 0.0, 10.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        let mut legacy = Archive::new(ArchiveConfig::default());
        legacy
            .insert_diagnosed_for_test(1, Build::default(), raw)
            .unwrap();
        legacy
            .insert_diagnosed_for_test(2, Build::default(), lower_dps)
            .unwrap_err();

        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::Dps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Life, true, 1.0).unwrap(),
        ])
        .unwrap();
        let mut selected = Archive::new_with_schema(ArchiveConfig::default(), Some(schema));
        for (hash, life, candidate_raw) in [(1, 10.0, raw), (2, 20.0, lower_dps)] {
            let projection = schema
                .project(
                    &candidate_raw,
                    FrontierMetrics {
                        life: Some(life),
                        ..Default::default()
                    },
                )
                .unwrap();
            selected
                .insert_diagnosed_for_test(
                    hash,
                    Build::default(),
                    candidate_raw.with_projection(projection),
                )
                .unwrap();
        }
        assert_eq!(legacy.len(), 1);
        assert_eq!(selected.len(), 2);
        assert!(selected.entries().iter().any(|entry| entry.hash == 2));
    }

    #[test]
    fn practical_dps_requires_an_explicit_execution_result() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 3.0).unwrap(),
        ])
        .unwrap();
        assert!(
            schema
                .project(&point([1.0; 8]), FrontierMetrics::default())
                .is_err()
        );
        assert!(
            schema
                .project(
                    &point([1.0; 8]),
                    FrontierMetrics {
                        practical_dps: Some(2.0),
                        ..Default::default()
                    }
                )
                .is_ok()
        );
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

    /// A strong preference on either axis should still retain a genuine
    /// tradeoff point instead of collapsing the other axis to its minimum.
    #[test]
    fn weighted_selection_retains_both_axes_on_a_synthetic_tradeoff() {
        let front: [(f32, f32); 5] = [
            (0.0, 1.0),
            (0.25, 0.75),
            (0.5, 0.5),
            (0.75, 0.25),
            (1.0, 0.0),
        ];
        let mut archive = Archive::new(ArchiveConfig {
            epsilons: [0.01, 0.05, 0.01, 0.25, 0.1, 1.0, 10.0, 0.25],
        });
        for (i, (dps, survival)) in front.iter().enumerate() {
            archive.insert(
                i as u64,
                Build::default(),
                point([*dps, 0.0, *survival, 0.0, 0.0, 0.0, 0.0, 0.0]),
            );
        }
        assert_eq!(archive.len(), front.len(), "one cell per front entry");
        let mut weights = default_weights();
        weights[Dimension::Survival as usize] = 3.0;
        let winner = &archive.entries()[archive.weighted_best(&weights).expect("front")];
        let dps_norm = winner.point.dps();
        assert!(
            dps_norm > 0.1,
            "damage should remain above its bottom decile, got {dps_norm:.3}"
        );
        let surv_norm = winner.point.value(Dimension::Survival);
        assert!(
            surv_norm > 0.25,
            "the survival preference should still be honored, got {surv_norm:.3}"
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

    /// warm-start: `build_from_spec_json` is the exact inverse of
    /// `build_spec_json` — the opaque spec the run report carries round-trips
    /// back into the build the next stage seeds from.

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

    #[test]
    fn improvement_front_rejects_a_primary_regression() {
        let baseline = ArchiveEntry {
            hash: 11,
            build: Build::default(),
            point: point([10000.0, 10.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        let mut front = ImprovementFront::new(ArchiveConfig::default(), baseline);
        // Far worse DPS, better everywhere else: nondominated in the
        // archive, but a regression on the primary metric. The improve
        // product must not present it as an improvement of the build.
        let collapse = ArchiveEntry {
            hash: 12,
            build: Build::default(),
            point: point([100.0, 20.0, 20.0, 5.0, 5.0, 0.0, 0.0, 0.0]),
        };
        assert_eq!(
            front.insert(collapse),
            Err(ImprovementRejection::PrimaryRegression)
        );
        assert_eq!(front.len(), 0);
        // Within one epsilon step of the baseline stays acceptable.
        let near = ArchiveEntry {
            hash: 13,
            build: Build::default(),
            point: point([9600.0, 20.0, 20.0, 5.0, 5.0, 0.0, 0.0, 0.0]),
        };
        front
            .insert(near)
            .expect("a tradeoff inside the dps epsilon is not a regression");
        assert_eq!(front.len(), 1);
    }

    fn small_gain_entry(hash: u64, dps: f32, survival: f32) -> ArchiveEntry {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 3.0).unwrap(),
        ])
        .unwrap();
        ArchiveEntry {
            hash,
            build: Build::default(),
            point: point([dps, 0.0, survival, 0.0, 0.0, 0.0, 0.0, 0.0]).with_projection(
                FrontierProjection {
                    schema,
                    values: [dps, survival, 0.0, 0.0],
                },
            ),
        }
    }

    #[test]
    fn product_front_retains_small_strict_gains_without_losing_baseline() {
        let baseline = small_gain_entry(99, 1204.0, 2.0);
        let mut front = ImprovementFront::new_product(ArchiveConfig::default(), baseline.clone());
        let first = small_gain_entry(10, 1204.0, 2.1);
        front
            .insert_candidate(first.hash, CandidateBuild::new(first.build), first.point)
            .expect("strict survival gain is useful even inside one epsilon cell");
        let better = small_gain_entry(100, 1204.0, 2.2);
        front
            .insert_candidate(better.hash, CandidateBuild::new(better.build), better.point)
            .expect("a strictly better cell representative beats a lower hash");
        assert_eq!(
            front.len(),
            1,
            "candidate compression remains one representative per cell"
        );
        assert_eq!(front.candidates()[0].hash, 100);
        assert_eq!(front.baseline.hash, 99);
        assert_eq!(front.baseline.point.frontier.unwrap().values[1], 2.0);
        let worse = small_gain_entry(1, 1204.0, 2.05);
        assert!(
            front.insert(worse).is_err(),
            "lower hash must not evict the better survival result"
        );
        assert_eq!(front.candidates()[0].hash, 100);
    }

    #[test]
    fn product_front_small_gains_still_obey_raw_improvement_and_floors() {
        let baseline = small_gain_entry(1, 1204.0, 2.0);
        let mut front = ImprovementFront::new_product(ArchiveConfig::default(), baseline.clone());
        for candidate in [
            small_gain_entry(2, 1204.0, 2.0),
            small_gain_entry(3, 1204.0, 1.9),
            small_gain_entry(4, 1203.0, 2.1),
        ] {
            assert_eq!(
                front.insert(candidate),
                Err(ImprovementRejection::BaselineCell)
            );
        }
        let mut floored = ImprovementFront::new_with_practical_dps_floor(
            ArchiveConfig::default(),
            baseline,
            Some(1300.0),
        );
        assert_eq!(
            floored.insert(small_gain_entry(5, 1204.0, 2.1)),
            Err(ImprovementRejection::PrimaryRegression)
        );
    }

    #[test]
    fn small_gain_dominance_respects_minimized_axes() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Buttons, false, 5.0).unwrap(),
        ])
        .unwrap();
        let entry = |hash, buttons| ArchiveEntry {
            hash,
            build: Build::default(),
            point: point([100.0, 0.0, 0.0, 0.0, 0.0, buttons, 0.0, 0.0]).with_projection(
                FrontierProjection {
                    schema,
                    values: [100.0, buttons, 0.0, 0.0],
                },
            ),
        };
        let mut front = ImprovementFront::new_product(ArchiveConfig::default(), entry(1, 3.0));
        front
            .insert(entry(2, 2.0))
            .expect("fewer buttons at the same damage is an improvement");
        assert!(
            front.insert(entry(3, 4.0)).is_err(),
            "more buttons is not a minimized-axis improvement"
        );
    }

    #[test]
    fn product_front_allows_material_primary_tradeoff_for_survival() {
        let baseline = ArchiveEntry {
            hash: 31,
            build: Build::default(),
            point: point([100.0, 0.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]),
        };
        let candidate = ArchiveEntry {
            hash: 32,
            build: Build::default(),
            point: point([50.0, 0.0, 20.0, 2.0, 1.0, 2.0, 20.0, 1.0]),
        };
        let mut front = ImprovementFront::new_product(ArchiveConfig::default(), baseline.clone());
        front
            .insert(candidate.clone())
            .expect("a survival improvement may spend DPS");
        assert_eq!(front.len(), 1);

        let mut floored = ImprovementFront::new_with_practical_dps_floor(
            ArchiveConfig::default(),
            baseline,
            Some(60.0),
        );
        assert_eq!(
            floored.insert(candidate),
            Err(ImprovementRejection::PrimaryRegression)
        );
    }

    #[test]
    fn improvement_front_uses_practical_dps_for_a_practical_projection() {
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 10.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let baseline = ArchiveEntry {
            hash: 21,
            build: Build::default(),
            point: point([100.0, 0.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]).with_projection(
                FrontierProjection {
                    schema,
                    values: [100.0, 10.0, 0.0, 0.0],
                },
            ),
        };
        let mut front = ImprovementFront::new(ArchiveConfig::default(), baseline);
        let candidate = ArchiveEntry {
            hash: 22,
            build: Build::default(),
            // Static DPS falls below the legacy primary threshold, while
            // practical DPS is a one-epsilon improvement.
            point: point([1.0, 0.0, 10.0, 1.0, 1.0, 2.0, 20.0, 1.0]).with_projection(
                FrontierProjection {
                    schema,
                    values: [110.0, 11.0, 0.0, 0.0],
                },
            ),
        };
        front
            .insert(candidate)
            .expect("practical projection should be the admission primary");
    }
}
