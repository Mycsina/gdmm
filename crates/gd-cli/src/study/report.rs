//! Per-run reports and the final study summary: the metric rows the review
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

/// M13 operator statistics per operator class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorMetrics {
    pub attempts: BTreeMap<String, u64>,
    pub acceptances: BTreeMap<String, u64>,
    pub improvements: BTreeMap<String, u64>,
}

/// M14 oracle statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OracleMetrics {
    pub calls: u64,
    pub useful_calls: u64,
    pub traps_detected: u64,
    pub traps_closed: u64,
}

/// M12 evaluation-cache statistics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CacheMetrics {
    pub evaluations: u64,
    pub cache_hits: u64,
    pub hit_rate: f64,
}

/// M18 archive statistics. `reference` repeats the declared hypervolume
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

/// The eight review metrics for one completed run (one seed x one budget).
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
    /// M21 warm-start: wall time of the per-chain coordinate warm-up init.
    /// `#[serde(default)]` keeps v1 reports readable (the v1 schema's
    /// init-only runs report 0).
    #[serde(default)]
    pub init_seconds: f64,
    /// M21 warm-start: wall time of the ALNS search loop.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::test_support::{sample_fingerprint, sample_inputs, sample_instance};

    fn sample_report() -> RunReport {
        let instance = sample_instance();
        let identity = CheckpointIdentity {
            instance: instance.name.clone(),
            seed: 7,
            run_kind: RunKind::WarmStart,
        };
        RunReport {
            schema: RUN_REPORT_SCHEMA.to_string(),
            lineage_id: "grenado-7-1700000000".to_string(),
            identity,
            budget_seconds_cumulative: 60,
            budget_seconds_incremental: 45,
            wall_seconds_total: 61.5,
            fingerprint: sample_fingerprint(&sample_inputs(&instance)),
            checkpoint_path: StudyRelativePath::parse(
                "grenado/seed-000000007/checkpoint-0060s.json",
            )
            .unwrap(),
            best_build: serde_json::json!({"spec": "opaque to the engine"}),
            seeded_from_budget_seconds: Some(1),
            metrics: RunMetrics {
                best_score: 100.0,
                median_score: 80.0,
                score_iqr: 12.5,
                time_to_first_feasible_seconds: 0.2,
                time_to_best_known_seconds: 41.0,
                unique_canonical_builds: 9,
                evaluations: 10_000,
                evaluations_per_second: 163.9,
                best_build_hash: sample_fingerprint(&sample_inputs(&instance)).instance_hash,
                operator: OperatorMetrics {
                    attempts: BTreeMap::from([("swap-slot".to_string(), 400)]),
                    acceptances: BTreeMap::from([("swap-slot".to_string(), 90)]),
                    improvements: BTreeMap::from([("swap-slot".to_string(), 12)]),
                },
                oracle: OracleMetrics {
                    calls: 120,
                    useful_calls: 30,
                    traps_detected: 2,
                    traps_closed: 2,
                },
                cache: CacheMetrics {
                    evaluations: 10_000,
                    cache_hits: 3_100,
                    hit_rate: 0.31,
                },
                archive: ArchiveMetrics {
                    entries: 22,
                    hypervolume: 0.71,
                    coverage: 0.34,
                    reference: BTreeMap::from([("dps".to_string(), 0.0)]),
                },
                diversity: StructuralDiversityMetrics {
                    distinct_items: 18,
                    distinct_devotion_layouts: 4,
                    mean_pairwise_slot_distance: 6.2,
                },
                init_seconds: 41.0,
                search_seconds: 20.0,
            },
        }
    }

    #[test]
    fn run_report_round_trips_and_validates() {
        let report = sample_report();
        assert!(report.validate().is_ok());
        let bytes = serde_json::to_vec_pretty(&report).unwrap();
        let parsed: RunReport = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed, report);

        let mut broken = report.clone();
        broken.schema = "wrong".to_string();
        assert!(broken.validate().is_err());

        let mut mismatched = report.clone();
        mismatched.fingerprint.seed = 8;
        assert!(mismatched.validate().is_err());

        let mut negative_wall = report.clone();
        negative_wall.wall_seconds_total = -2.0;
        assert!(negative_wall.validate().is_err());
    }

    #[test]
    fn summary_round_trips_and_verdict_names_are_declared() {
        let summary = StudySummary {
            schema: STUDY_SUMMARY_SCHEMA.to_string(),
            generated_at_unix: 1_700_000_000,
            engineering: EngineeringStatus {
                integration_pass: true,
                tests_pass: true,
                agent_branches_merged: vec!["m21/study-contracts".to_string()],
                owner_dependent_tasks_pending: vec!["grimtools links".to_string()],
                unexpected_semantic_changes: vec![],
            },
            progress: StudyProgress {
                rows: vec![ProgressRow {
                    instance: "grenado".to_string(),
                    seed: 7,
                    run_kind: RunKind::WarmStart,
                    budget_seconds: 60,
                    status: JobStatus::Completed,
                    lineage_id: "grenado-7-1700000000".to_string(),
                }],
            },
            instances: vec![InstanceSummary {
                name: "grenado".to_string(),
                title: "Grenado cooldown caster".to_string(),
                definition_hash: sample_fingerprint(&sample_inputs(&sample_instance()))
                    .instance_hash,
                seeds_planned: 20,
                seeds_completed: 20,
                best_score: 100.0,
                best_budget_seconds: 900,
                best_seed: 3,
                assessment: ConvergenceAssessment {
                    verdict: ConvergenceVerdict::StillImproving,
                    evidence: vec!["best-known improved 4.2% from 300s to 900s".to_string()],
                    best_known: 100.0,
                    improvement_300_to_900_percent: 4.2,
                    late_improvement_rate: 0.0,
                    canonical_winner: None,
                    winner_seed_count: 0,
                    final_seed_variance: 0.3,
                },
            }],
            gates: GateStatus {
                jobs_completed: 120,
                jobs_total: 120,
                jobs_resumable: true,
                corrupt_checkpoints: 0,
                consecutive_failures: 0,
                max_consecutive_failures: 3,
            },
        };
        assert!(summary.validate().is_ok());
        let bytes = serde_json::to_vec_pretty(&summary).unwrap();
        let parsed: StudySummary = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed, summary);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["instances"][0]["assessment"]["verdict"],
            "still-improving"
        );
        assert_eq!(value["progress"]["rows"][0]["status"], "completed");
        assert_eq!(value["progress"]["rows"][0]["run_kind"], "warm-start");
    }
}
