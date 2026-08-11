//! Durable atomic writes for every study artifact, reusing the
//! `gd_search::durable_io` protocol: serialize first, write a unique
//! temporary file beside the destination, flush, fsync, atomically rename,
//! then fsync the parent directory where supported. A killed process leaves
//! either the prior valid file or the new one, never a truncated one.
//!
//! Every writer validates its payload before touching the destination: an
//! invalid checkpoint or instance definition cannot replace a valid file.

use std::path::Path;

use gd_search::durable_io::write_json_pretty;
use serde::Serialize;

use crate::study::checkpoint::{CHECKPOINT_SCHEMA, CheckpointEnvelope};
use crate::study::concurrency::StudyStatus;
use crate::study::instance::InstanceDefinition;
use crate::study::path::StudyRelativePath;
use crate::study::report::{RUN_REPORT_SCHEMA, RunReport, STUDY_SUMMARY_SCHEMA, StudySummary};

fn write_durable<T: Serialize>(
    root: &Path,
    path: &StudyRelativePath,
    value: &T,
) -> Result<(), String> {
    let resolved = root.join(path.as_str());
    let parent = resolved
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "destination has no parent directory: {}",
                resolved.display()
            )
        })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("creating {}: {error}", parent.display()))?;
    write_json_pretty(&resolved, value)
}

/// Write a validated checkpoint envelope; an invalid envelope is refused
/// before any file is touched.
pub fn write_checkpoint(
    root: &Path,
    path: &StudyRelativePath,
    checkpoint: &CheckpointEnvelope,
) -> Result<(), String> {
    if checkpoint.schema != CHECKPOINT_SCHEMA {
        return Err(format!(
            "refusing to write a checkpoint with schema {}",
            checkpoint.schema
        ));
    }
    checkpoint.validate()?;
    write_durable(root, path, checkpoint)
}

/// Write a validated instance definition (the provenance copy kept in the
/// instance directory); an instance whose declared hash does not verify is
/// refused.
pub fn write_instance(
    root: &Path,
    path: &StudyRelativePath,
    instance: &InstanceDefinition,
) -> Result<(), String> {
    instance.validate()?;
    instance.verify_declared_hash()?;
    write_durable(root, path, instance)
}

pub fn write_run_report(
    root: &Path,
    path: &StudyRelativePath,
    report: &RunReport,
) -> Result<(), String> {
    if report.schema != RUN_REPORT_SCHEMA {
        return Err(format!(
            "refusing to write a run report with schema {}",
            report.schema
        ));
    }
    report.validate()?;
    write_durable(root, path, report)
}

pub fn write_study_summary(
    root: &Path,
    path: &StudyRelativePath,
    summary: &StudySummary,
) -> Result<(), String> {
    if summary.schema != STUDY_SUMMARY_SCHEMA {
        return Err(format!(
            "refusing to write a study summary with schema {}",
            summary.schema
        ));
    }
    summary.validate()?;
    write_durable(root, path, summary)
}

pub fn write_study_status(
    root: &Path,
    path: &StudyRelativePath,
    status: &StudyStatus,
) -> Result<(), String> {
    write_durable(root, path, status)
}

/// Read and validate a run report (the warm-start seed source).
pub fn read_run_report(root: &Path, path: &StudyRelativePath) -> Result<RunReport, String> {
    let resolved = root.join(path.as_str());
    let bytes = std::fs::read(&resolved)
        .map_err(|error| format!("reading {}: {error}", resolved.display()))?;
    let report: RunReport = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse run report {}: {error}", resolved.display()))?;
    report.validate()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::checkpoint::{
        CheckpointIdentity, CheckpointParent, CheckpointState, RunKind,
    };
    use crate::study::test_support::{sample_fingerprint, sample_inputs, sample_instance};
    use std::path::PathBuf;

    fn test_root(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "gdmm-study-io-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn sample_checkpoint() -> CheckpointEnvelope {
        let instance = sample_instance();
        CheckpointEnvelope {
            schema: CHECKPOINT_SCHEMA.to_string(),
            lineage_id: "grenado-42-1700000000".to_string(),
            identity: CheckpointIdentity {
                instance: instance.name.clone(),
                seed: 42,
                run_kind: RunKind::WarmStart,
            },
            fingerprint: sample_fingerprint(&sample_inputs(&instance)),
            state: CheckpointState {
                budget_seconds_cumulative: 60,
                budget_seconds_incremental: 45,
                wall_seconds_total: 61.0,
                warm_start_parent: Some(CheckpointParent {
                    lineage_id: "grenado-42-1700000000".to_string(),
                    cumulative_seconds: 15,
                    path: StudyRelativePath::parse("grenado/seed-000000042/checkpoint-0015s.json")
                        .unwrap(),
                }),
                completed_at_unix: 1_700_000_061,
            },
        }
    }

    #[test]
    fn checkpoint_write_is_durable_and_round_trips() {
        let root = test_root("checkpoint");
        let path =
            StudyRelativePath::parse("grenado/seed-000000042/checkpoint-0060s.json").unwrap();
        write_checkpoint(&root, &path, &sample_checkpoint()).unwrap();
        let bytes = std::fs::read(root.join(path.as_str())).unwrap();
        assert_eq!(
            CheckpointEnvelope::parse(&bytes).unwrap(),
            sample_checkpoint()
        );
        assert!(
            std::fs::read_dir(root.join("grenado/seed-000000042"))
                .unwrap()
                .next()
                .is_some()
        );
        write_checkpoint(&root, &path, &sample_checkpoint()).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn invalid_payloads_never_reach_the_destination() {
        let root = test_root("invalid");
        let path =
            StudyRelativePath::parse("grenado/seed-000000042/checkpoint-0060s.json").unwrap();
        let mut invalid = sample_checkpoint();
        invalid.schema = "wrong".to_string();
        assert!(write_checkpoint(&root, &path, &invalid).is_err());
        assert!(!root.join(path.as_str()).exists());

        let instance_path = StudyRelativePath::parse("grenado/instance.json").unwrap();
        let mut tampered = sample_instance();
        tampered.main_skill = "Bruising".to_string();
        assert!(write_instance(&root, &instance_path, &tampered).is_err());
        assert!(!root.join(instance_path.as_str()).exists());

        let summary_path = StudyRelativePath::summary_file();
        let mut summary = crate::study::report::StudySummary {
            schema: STUDY_SUMMARY_SCHEMA.to_string(),
            generated_at_unix: 0,
            engineering: crate::study::report::EngineeringStatus {
                integration_pass: false,
                tests_pass: false,
                agent_branches_merged: vec![],
                owner_dependent_tasks_pending: vec![],
                unexpected_semantic_changes: vec![],
            },
            progress: crate::study::report::StudyProgress { rows: vec![] },
            instances: vec![],
            gates: crate::study::report::GateStatus {
                jobs_completed: 0,
                jobs_total: 0,
                jobs_resumable: false,
                corrupt_checkpoints: 0,
                consecutive_failures: 0,
                max_consecutive_failures: 3,
            },
        };
        summary.schema = "wrong".to_string();
        assert!(write_study_summary(&root, &summary_path, &summary).is_err());
        assert!(!root.join(summary_path.as_str()).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stale_temp_files_do_not_block_writes() {
        let root = test_root("stale-temp");
        let path =
            StudyRelativePath::parse("grenado/seed-000000042/checkpoint-0060s.json").unwrap();
        let stale = root.join("grenado/seed-000000042/.checkpoint-0060s.json.tmp.12345.0");
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, b"half-written garbage").unwrap();
        write_checkpoint(&root, &path, &sample_checkpoint()).unwrap();
        let bytes = std::fs::read(root.join(path.as_str())).unwrap();
        assert_eq!(
            CheckpointEnvelope::parse(&bytes).unwrap(),
            sample_checkpoint()
        );
        assert_eq!(std::fs::read(&stale).unwrap(), b"half-written garbage");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn instance_and_status_writes_round_trip() {
        let root = test_root("artifacts");
        let instance = sample_instance();
        let instance_path = StudyRelativePath::parse("grenado/instance.json").unwrap();
        write_instance(&root, &instance_path, &instance).unwrap();
        let parsed = InstanceDefinition::parse(
            std::fs::read(root.join(instance_path.as_str()))
                .unwrap()
                .as_slice(),
        )
        .unwrap();
        assert_eq!(parsed, instance);

        let status = StudyStatus {
            schema: crate::study::concurrency::STUDY_STATUS_SCHEMA.to_string(),
            started_at_unix: 1_700_000_000,
            updated_at_unix: 1_700_000_030,
            heartbeat_interval_seconds: 30,
            global_workers: 8,
            active_seeds: 1,
            consecutive_failures: 0,
            progress: crate::study::report::StudyProgress { rows: vec![] },
        };
        let status_path = StudyRelativePath::status_file();
        write_study_status(&root, &status_path, &status).unwrap();
        let parsed_status: StudyStatus = serde_json::from_slice(
            std::fs::read(root.join(status_path.as_str()))
                .unwrap()
                .as_slice(),
        )
        .unwrap();
        assert_eq!(parsed_status, status);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
