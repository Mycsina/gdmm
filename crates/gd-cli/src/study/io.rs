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
