//! Per-run reports and the final study summary: the metric rows the study
//! requires and the convergence assessment. The CLI layer fills these from
//! search/evaluator instrumentation; this module only declares the schema
//! and its validation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::study::canonical::CanonicalHash;
use crate::study::checkpoint::{CheckpointIdentity, JobStatus, RunKind};
use crate::study::lineage::LineageFingerprint;
use crate::study::path::StudyRelativePath;

pub const RUN_REPORT_SCHEMA: &str = "gdmm-run-report-v1";
pub const STUDY_SUMMARY_SCHEMA: &str = "gdmm-study-summary-v1";

/// operator statistics per operator class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorMetrics {
    pub attempts: BTreeMap<String, u64>,
    pub acceptances: BTreeMap<String, u64>,
    pub improvements: BTreeMap<String, u64>,
}

/// oracle statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OracleMetrics {
    pub calls: u64,
    pub useful_calls: u64,
    pub traps_detected: u64,
    pub traps_closed: u64,
}

/// evaluation-cache statistics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CacheMetrics {
    pub evaluations: u64,
    pub cache_hits: u64,
    pub hit_rate: f64,
}

/// archive statistics. `reference` repeats the declared hypervolume
/// reference so the report row is self-contained; it is never derived from
/// the observed front.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveMetrics {
    pub entries: usize,
    pub hypervolume: f64,
    pub coverage: f64,
    pub reference: BTreeMap<String, f64>,
}

/// Final-build structural diversity across the archive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StructuralDiversityMetrics {
    pub distinct_items: usize,
    pub distinct_devotion_layouts: usize,
    pub mean_pairwise_slot_distance: f64,
}

/// The eight metrics for one completed run (one seed x one budget).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunMetrics {
    pub best_score: f64,
    pub median_score: f64,
    pub score_iqr: f64,
    pub time_to_first_feasible_seconds: f64,
    pub time_to_best_known_seconds: f64,
    pub unique_canonical_builds: usize,
    pub evaluations: u64,
    pub evaluations_per_second: f64,
    pub best_build_hash: CanonicalHash,
    pub operator: OperatorMetrics,
    pub oracle: OracleMetrics,
    pub cache: CacheMetrics,
    pub archive: ArchiveMetrics,
    pub diversity: StructuralDiversityMetrics,
    /// warm-start: wall time of the per-chain coordinate warm-up init.
    /// `#[serde(default)]` keeps v1 reports readable (the v1 schema's
    /// init-only runs report 0).
    #[serde(default)]
    pub init_seconds: f64,
    /// warm-start: wall time of the ALNS search loop.
    #[serde(default)]
    pub search_seconds: f64,
}

/// One completed run, written alongside its checkpoint. `best_build` is the
/// opaque build-spec JSON the warm-start chain resumes from;
/// `seeded_from_budget_seconds` records the parent stage whose best build was
/// injected as the step's starting incumbent (`None` on a fresh stage).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunReport {
    pub schema: String,
    pub lineage_id: String,
    pub identity: CheckpointIdentity,
    pub budget_seconds_cumulative: u64,
    pub budget_seconds_incremental: u64,
    pub wall_seconds_total: f64,
    pub fingerprint: LineageFingerprint,
    pub checkpoint_path: StudyRelativePath,
    pub best_build: serde_json::Value,
    pub metrics: RunMetrics,
    #[serde(default)]
    pub seeded_from_budget_seconds: Option<u64>,
}

impl RunReport {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != RUN_REPORT_SCHEMA {
            return Err(format!(
                "run report schema must be {RUN_REPORT_SCHEMA}, got {}",
                self.schema
            ));
        }
        if self.fingerprint.seed != self.identity.seed {
            return Err("run report fingerprint seed differs from its identity".to_string());
        }
        if !self.wall_seconds_total.is_finite() || self.wall_seconds_total < 0.0 {
            return Err(
                "run report wall_seconds_total must be finite and non-negative".to_string(),
            );
        }
        Ok(())
    }
}

/// The predefined convergence verdicts; never "converged" without evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConvergenceVerdict {
    /// No material improvement from 300s to 900s, low 900s variance, and
    /// no rising late-run improvement rate.
    Converged,
    /// Material best-known or median improvement after 300s.
    StillImproving,
    /// Conflicting seeds, insufficient runs, an evaluator/data warning, or
    /// an unstable front or unresolved checkpoint lineage.
    Uncertain,
}

/// The per-instance convergence evidence and verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvergenceAssessment {
    pub verdict: ConvergenceVerdict,
    /// Human-readable evidence lines for the verdict.
    pub evidence: Vec<String>,
    pub best_known: f64,
    /// Relative change of the best score from 300s to 900s; positive means
    /// the 900s run is better.
    pub improvement_300_to_900_percent: f64,
    /// Operator improvement rate in the late runs (CLI-defined measure).
    pub late_improvement_rate: f64,
    pub canonical_winner: Option<CanonicalHash>,
    pub winner_seed_count: usize,
    /// Score variance across seeds at the 900s budget.
    pub final_seed_variance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceSummary {
    pub name: String,
    pub title: String,
    pub definition_hash: CanonicalHash,
    pub seeds_planned: usize,
    pub seeds_completed: usize,
    pub best_score: f64,
    pub best_budget_seconds: u64,
    pub best_seed: u64,
    pub assessment: ConvergenceAssessment,
}

/// One job row of the study progress (instance, seed, run-kind, budget).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressRow {
    pub instance: String,
    pub seed: u64,
    pub run_kind: RunKind,
    pub budget_seconds: u64,
    pub status: JobStatus,
    pub lineage_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyProgress {
    pub rows: Vec<ProgressRow>,
}

/// Engineering status is reported separately from study-job status in every
/// summary: an integration or test failure is not a study failure, and vice
/// versa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineeringStatus {
    pub integration_pass: bool,
    pub tests_pass: bool,
    pub agent_branches_merged: Vec<String>,
    pub owner_dependent_tasks_pending: Vec<String>,
    pub unexpected_semantic_changes: Vec<String>,
}

/// The study run gates: job accounting, resumability, and the failure
/// ceiling state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateStatus {
    pub jobs_completed: u64,
    pub jobs_total: u64,
    pub jobs_resumable: bool,
    pub corrupt_checkpoints: u64,
    pub consecutive_failures: u64,
    pub max_consecutive_failures: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudySummary {
    pub schema: String,
    pub generated_at_unix: u64,
    pub engineering: EngineeringStatus,
    pub progress: StudyProgress,
    pub instances: Vec<InstanceSummary>,
    pub gates: GateStatus,
}

impl StudySummary {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != STUDY_SUMMARY_SCHEMA {
            return Err(format!(
                "study summary schema must be {STUDY_SUMMARY_SCHEMA}, got {}",
                self.schema
            ));
        }
        Ok(())
    }
}
