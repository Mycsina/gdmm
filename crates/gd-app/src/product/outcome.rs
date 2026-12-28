//! Improvement results and their evaluation evidence.

use gd_model::build_spec::{Build, CandidateBuild, CandidateProvenance};
use gd_model::rolls::RollMode;
use gd_search::archive::ImprovementFront;
use std::collections::BTreeMap;
use std::{error::Error as StdError, fmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedBaselineEffect {
    pub record: String,
    pub mechanic: String,
    pub relevance: gd_evaluator::confidence::Relevance,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProductError {
    BaselineUsesUnsupportedEffects {
        effects: Vec<UnsupportedBaselineEffect>,
    },
}

impl fmt::Display for ProductError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BaselineUsesUnsupportedEffects { effects } => write!(
                formatter,
                "baseline uses {} effect(s) that gdmm does not model",
                effects.len()
            ),
        }
    }
}

impl StdError for ProductError {}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProductPlotMetrics {
    pub practical_dps: f32,
    pub selected_encounter_survival: f32,
    pub ehp_reference: f32,
    pub worst_max_hit: f32,
    pub max_hit_by_type: [f32; gd_model::damage::N_TYPES],
    pub life_regen_per_sec: f32,
    pub leech_per_sec: f32,
    pub total_recovery_per_sec: f32,
    pub resistance_effective: [f32; gd_model::damage::N_TYPES],
}

/// Inspectable build record. Candidate and provenance are always present;
/// hypothetical builds carry an empty provenance sidecar.
#[derive(Debug, Clone)]
pub struct ProductInspection {
    pub build: Build,
    pub canonical_build_hash: u64,
    pub result: gd_evaluator::build::BuildResult,
    pub survival: gd_survival::SurvivalScores,
    pub constraint: gd_evaluator::quality::ConstraintReport,
    pub confidence: gd_evaluator::confidence::ConfidenceReport,
    pub candidate: CandidateBuild,
    pub provenance: CandidateProvenance,
    pub metrics: ProductPlotMetrics,
}

#[derive(Debug, Clone)]
pub struct ProductAlternative {
    pub identity_hash: u64,
    pub objective: f32,
    pub inspection: ProductInspection,
    pub delta: gd_search::delta::ActionableDelta,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProductTelemetry {
    pub phase: String,
    /// Complete-build candidate evaluations consumed by the portfolio.
    pub search_evals: u64,
    /// Categorized full-evaluator requests, available after work collection.
    pub total_evaluator_requests: Option<u64>,
    /// Legacy alias for `search_evals`.
    pub evals: u64,
    pub chains_completed: usize,
    pub chains_total: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProductWork {
    /// Complete-build evaluations for the session and projection baselines.
    pub baseline_evals: u64,
    /// Complete-build candidate evaluations consumed by the bounded portfolio.
    pub search_evals: u64,
    /// Complete-build candidate evaluations made while materializing entries.
    pub postprocess_evals: u64,
    /// Sum of baseline, search, and postprocess candidate evaluations.
    pub total_evals: u64,
    /// Full evaluator API requests in the categorized work snapshots.
    pub total_evaluator_requests: u64,
    pub baseline: gd_evaluator::cache::WorkSnapshot,
    pub search: gd_evaluator::cache::WorkSnapshot,
    pub postprocess: gd_evaluator::cache::WorkSnapshot,
    pub total: gd_evaluator::cache::WorkSnapshot,
}

#[derive(Debug, Clone)]
pub struct ProductAssumptions {
    pub encounter: String,
    pub scenarios: Vec<String>,
    pub floors: Vec<(String, f32)>,
    pub aggregation: gd_evaluator::ensemble::Aggregation,
    pub difficulty: gd_evaluator::quality::Difficulty,
    pub roll_mode: RollMode,
    pub source_fingerprints: BTreeMap<String, String>,
}

impl serde::Serialize for ProductAssumptions {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("ProductAssumptions", 7)?;
        state.serialize_field("encounter", &self.encounter)?;
        state.serialize_field("scenarios", &self.scenarios)?;
        state.serialize_field("floors", &self.floors)?;
        state.serialize_field("aggregation", &format!("{:?}", self.aggregation))?;
        state.serialize_field("difficulty", &format!("{:?}", self.difficulty))?;
        state.serialize_field("roll_mode", &format!("{:?}", self.roll_mode))?;
        state.serialize_field("source_fingerprints", &self.source_fingerprints)?;
        state.end()
    }
}

/// A completed search owns the only exportable front and recommendations.
/// An empty set of alternatives is a valid completed search.
pub struct CompletedImprovement {
    pub alternatives: Vec<ProductAlternative>,
    pub named_recommendations: Vec<(String, ProductAlternative)>,
    pub front: ImprovementFront,
    pub file: gd_search::archive::ImprovementFile,
}

/// Cancellation retains evaluation evidence without publishing a partial front.
pub enum ProductOutcome {
    Completed(Box<CompletedImprovement>),
    Canceled,
}

pub struct ProductImproveResult {
    pub outcome: ProductOutcome,
    pub baseline: ProductInspection,
    pub chains: Vec<gd_search::diverse::ChainOutcome>,
    pub telemetry: ProductTelemetry,
    pub assumptions: gd_session::SessionAssumptions,
    pub product_assumptions: ProductAssumptions,
    pub work: ProductWork,
}

impl ProductImproveResult {
    pub fn completed(&self) -> Option<&CompletedImprovement> {
        match &self.outcome {
            ProductOutcome::Completed(completed) => Some(completed),
            ProductOutcome::Canceled => None,
        }
    }

    pub fn alternatives(&self) -> &[ProductAlternative] {
        self.completed()
            .map_or(&[], |completed| completed.alternatives.as_slice())
    }

    pub fn named_recommendations(&self) -> &[(String, ProductAlternative)] {
        self.completed()
            .map_or(&[], |completed| completed.named_recommendations.as_slice())
    }

    pub fn file(&self) -> Option<&gd_search::archive::ImprovementFile> {
        self.completed().map(|completed| &completed.file)
    }
}
