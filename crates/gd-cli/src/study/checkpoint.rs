//! Checkpoint files and the resume/supersede decision for a job.
//!
//! A job is one (instance, seed, run-kind, budget) step. Its checkpoint
//! records the completed budget (cumulative and incremental), the total
//! process wall time, the warm-start parent reference, and the full lineage
//! fingerprint. The runner resumes a job only when the fingerprint it can
//! reproduce equals the recorded one; every semantically relevant field is
//! part of the fingerprint, so any environment change invalidates the old
//! lineage and moves it to a `superseded-<ts>/` directory.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::study::budget::{
    CUMULATIVE_BUDGETS_SECONDS, INCREMENTAL_BUDGETS_SECONDS, WarmStartBudgetStep,
};
use crate::study::lineage::LineageFingerprint;
use crate::study::path::{StudyRelativePath, validate_component};

pub const CHECKPOINT_SCHEMA: &str = "gdmm-checkpoint-v1";

/// Whether the job is a warm-start chain step or a cold-start control.
/// Warm and cold lineages of the same (instance, seed) never share files
/// or decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunKind {
    WarmStart,
    ColdStart,
}

/// The status of one job row in the study progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobStatus {
    Pending,
    Running,
    Completed,
    Failed,
    /// The job's lineage was invalidated and moved to a superseded-<ts>/
    /// directory.
    Superseded,
}

/// The (instance, seed, run-kind) triple a checkpoint belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CheckpointIdentity {
    pub instance: String,
    pub seed: u64,
    pub run_kind: RunKind,
}

/// Reference to the warm-start parent checkpoint: the previous budget step
/// of the same lineage, whose best build seeds this step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointParent {
    pub lineage_id: String,
    pub cumulative_seconds: u64,
    pub path: StudyRelativePath,
}

/// What the runner intends to execute: the job identity, the lineage it
/// belongs to, the fingerprint it must be able to reproduce, and the
/// cumulative budget the job completes.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointExpectation {
    pub identity: CheckpointIdentity,
    pub lineage_id: String,
    pub fingerprint: LineageFingerprint,
    pub target_cumulative_seconds: u64,
}

impl CheckpointExpectation {
    pub fn new(
        identity: CheckpointIdentity,
        lineage_id: String,
        fingerprint: LineageFingerprint,
        target_cumulative_seconds: u64,
    ) -> Result<Self, String> {
        if lineage_id.is_empty() {
            return Err("lineage id must not be empty".to_string());
        }
        validate_component(&identity.instance)
            .map_err(|error| format!("identity instance name: {error}"))?;
        if !CUMULATIVE_BUDGETS_SECONDS.contains(&target_cumulative_seconds) {
            return Err(format!(
                "target budget {target_cumulative_seconds} is not a declared cumulative budget"
            ));
        }
        Ok(Self {
            identity,
            lineage_id,
            fingerprint,
            target_cumulative_seconds,
        })
    }
}

/// Why an old lineage cannot resume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupersessionReason {
    /// The reproducible fingerprint differs; the changed field names are
    /// listed.
    FingerprintMismatch { changed: Vec<String> },
    /// The warm-start chain is no longer a contiguous prefix of the locked
    /// schedule, or the target's own checkpoint is missing while a higher
    /// budget exists.
    BrokenChain,
    /// One or more checkpoint files do not parse as valid checkpoints.
    Corrupt,
}

/// The engine's declared answer to "what do I do with this job today?".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointDecision {
    /// The target checkpoint already exists and matches; nothing to run.
    Complete,
    /// Continue the lineage warm-starting from the previous budget step's
    /// best build (its run report).
    Continue {
        from_budget: u64,
        from_path: StudyRelativePath,
    },
    /// No usable lineage exists; start the chain from its first step.
    Fresh,
    /// The old lineage is invalid; the CLI moves the listed paths aside
    /// (their seed directories into `superseded-<ts>/`) and starts fresh.
    Supersede {
        reason: SupersessionReason,
        paths: Vec<StudyRelativePath>,
    },
}

/// The recorded outcome fields of a completed job step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckpointState {
    /// Cumulative search budget completed: the step's cumulative budget in
    /// the locked schedule.
    pub budget_seconds_cumulative: u64,
    /// Search seconds allocated to this step since the previous checkpoint:
    /// the schedule increment (1, 4, 10, 45, 240, or 600).
    pub budget_seconds_incremental: u64,
    /// Total process wall time at checkpoint completion.
    pub wall_seconds_total: f64,
    pub warm_start_parent: Option<CheckpointParent>,
    pub completed_at_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckpointEnvelope {
    pub schema: String,
    pub lineage_id: String,
    pub identity: CheckpointIdentity,
    pub fingerprint: LineageFingerprint,
    pub state: CheckpointState,
}

impl CheckpointEnvelope {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let envelope: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("parse checkpoint JSON: {error}"))?;
        envelope.validate()?;
        Ok(envelope)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != CHECKPOINT_SCHEMA {
            return Err(format!(
                "checkpoint schema must be {CHECKPOINT_SCHEMA}, got {}",
                self.schema
            ));
        }
        if self.lineage_id.is_empty() {
            return Err("checkpoint lineage id must not be empty".to_string());
        }
        validate_component(&self.identity.instance)
            .map_err(|error| format!("checkpoint identity instance name: {error}"))?;
        self.fingerprint.validate()?;
        let Some(index) = CUMULATIVE_BUDGETS_SECONDS
            .iter()
            .position(|budget| *budget == self.state.budget_seconds_cumulative)
        else {
            return Err(format!(
                "checkpoint budget {} is not a declared cumulative budget",
                self.state.budget_seconds_cumulative
            ));
        };
        if self.state.budget_seconds_incremental != INCREMENTAL_BUDGETS_SECONDS[index] {
            return Err(format!(
                "checkpoint incremental budget {} does not match the schedule increment {}",
                self.state.budget_seconds_incremental, INCREMENTAL_BUDGETS_SECONDS[index]
            ));
        }
        if !self.state.wall_seconds_total.is_finite() || self.state.wall_seconds_total < 0.0 {
            return Err(
                "checkpoint wall_seconds_total must be finite and non-negative".to_string(),
            );
        }
        self.validate_parent(index)?;
        Ok(())
    }

    fn validate_parent(&self, budget_index: usize) -> Result<(), String> {
        let parent = &self.state.warm_start_parent;
        match (self.identity.run_kind, budget_index, parent) {
            (RunKind::ColdStart, _, Some(_)) => Err(
                "cold-start checkpoints are single-step and must not carry a warm-start parent"
                    .to_string(),
            ),
            (RunKind::ColdStart, _, None) => Ok(()),
            (RunKind::WarmStart, 0, Some(_)) => {
                Err("the first warm-start step must not carry a warm-start parent".to_string())
            }
            (RunKind::WarmStart, 0, None) => Ok(()),
            (RunKind::WarmStart, index, None) => Err(format!(
                "warm-start checkpoint at {}s must reference its {}s parent",
                CUMULATIVE_BUDGETS_SECONDS[index],
                CUMULATIVE_BUDGETS_SECONDS[index - 1]
            )),
            (RunKind::WarmStart, index, Some(parent)) => {
                let expected_parent_budget = CUMULATIVE_BUDGETS_SECONDS[index - 1];
                if parent.lineage_id != self.lineage_id {
                    return Err(
                        "checkpoint warm-start parent belongs to another lineage".to_string()
                    );
                }
                if parent.cumulative_seconds != expected_parent_budget {
                    return Err(format!(
                        "checkpoint warm-start parent budget {} must be {}",
                        parent.cumulative_seconds, expected_parent_budget
                    ));
                }
                let expected_path = StudyRelativePath::checkpoint_path(
                    &self.identity.instance,
                    RunKind::WarmStart,
                    self.identity.seed,
                    expected_parent_budget,
                )?;
                if parent.path != expected_path {
                    return Err(format!(
                        "checkpoint warm-start parent path {} does not match the layout path {}",
                        parent.path.as_str(),
                        expected_path.as_str()
                    ));
                }
                Ok(())
            }
        }
    }
}

/// The result of scanning one seed directory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointScan {
    /// (path, envelope) pairs for every valid checkpoint found.
    pub valid: Vec<(StudyRelativePath, CheckpointEnvelope)>,
    /// Paths of checkpoint-named files that did not parse as valid
    /// checkpoints; they force a supersession.
    pub corrupt: Vec<StudyRelativePath>,
}

/// Scan a seed directory for `checkpoint-*.json` files. A missing directory
/// is an empty scan; unparseable or invalid files land in `corrupt`.
pub fn scan_checkpoints(
    root: &Path,
    seed_dir: &StudyRelativePath,
) -> Result<CheckpointScan, String> {
    let directory = root.join(seed_dir.as_str());
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CheckpointScan::default());
        }
        Err(error) => {
            return Err(format!("reading {}: {error}", directory.display()));
        }
    };
    let mut scan = CheckpointScan::default();
    for entry in entries {
        let entry = entry.map_err(|error| format!("reading {}: {error}", directory.display()))?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.starts_with("checkpoint-") || !file_name.ends_with(".json") {
            continue;
        }
        let relative = seed_dir.join(&file_name)?;
        let bytes = std::fs::read(entry.path())
            .map_err(|error| format!("reading {}: {error}", entry.path().display()))?;
        match CheckpointEnvelope::parse(&bytes) {
            Ok(envelope) => scan.valid.push((relative, envelope)),
            Err(_) => scan.corrupt.push(relative),
        }
    }
    Ok(scan)
}

/// Decide what the runner must do for one job given what already exists.
///
/// Corrupt files always supersede, even when a matching target checkpoint
/// exists: an unreadable checkpoint means the lineage cannot be trusted.
pub fn decide_job(
    expectation: &CheckpointExpectation,
    existing: &[(StudyRelativePath, CheckpointEnvelope)],
    corrupt_paths: &[StudyRelativePath],
) -> Result<CheckpointDecision, String> {
    let target_index = CUMULATIVE_BUDGETS_SECONDS
        .iter()
        .position(|budget| *budget == expectation.target_cumulative_seconds)
        .ok_or_else(|| {
            format!(
                "target budget {} is not a declared cumulative budget",
                expectation.target_cumulative_seconds
            )
        })?;
    let candidates: Vec<(StudyRelativePath, CheckpointEnvelope)> = existing
        .iter()
        .filter(|(_, envelope)| envelope.identity == expectation.identity)
        .cloned()
        .collect();
    let candidate_paths = candidates
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    if !corrupt_paths.is_empty() {
        let mut paths = corrupt_paths.to_vec();
        paths.extend(candidate_paths);
        return Ok(CheckpointDecision::Supersede {
            reason: SupersessionReason::Corrupt,
            paths,
        });
    }
    let Some((path, best)) = candidates
        .iter()
        .max_by_key(|(_, envelope)| envelope.state.budget_seconds_cumulative)
    else {
        return Ok(CheckpointDecision::Fresh);
    };
    let matches = best.fingerprint == expectation.fingerprint;
    if best.state.budget_seconds_cumulative == expectation.target_cumulative_seconds {
        if matches {
            return Ok(CheckpointDecision::Complete);
        }
        return Ok(CheckpointDecision::Supersede {
            reason: supersession_reason(best, expectation),
            paths: candidate_paths,
        });
    }
    if best.state.budget_seconds_cumulative > expectation.target_cumulative_seconds {
        return Ok(CheckpointDecision::Supersede {
            reason: SupersessionReason::BrokenChain,
            paths: candidate_paths,
        });
    }
    if !matches {
        return Ok(CheckpointDecision::Supersede {
            reason: supersession_reason(best, expectation),
            paths: candidate_paths,
        });
    }
    let predecessor = CUMULATIVE_BUDGETS_SECONDS[target_index - 1];
    if best.state.budget_seconds_cumulative != predecessor {
        return Ok(CheckpointDecision::Supersede {
            reason: SupersessionReason::BrokenChain,
            paths: candidate_paths,
        });
    }
    Ok(CheckpointDecision::Continue {
        from_budget: best.state.budget_seconds_cumulative,
        from_path: path.clone(),
    })
}

fn supersession_reason(
    best: &CheckpointEnvelope,
    expectation: &CheckpointExpectation,
) -> SupersessionReason {
    SupersessionReason::FingerprintMismatch {
        changed: best
            .fingerprint
            .changed_relative_to(&expectation.fingerprint)
            .into_iter()
            .map(str::to_string)
            .collect(),
    }
}

/// Validate that a set of checkpoints is one complete, consistent lineage:
/// same identity and lineage, budgets forming a contiguous prefix of the
/// locked schedule from the first step, identical fingerprints, and parent
/// references wiring every step to its predecessor.
pub fn validate_checkpoint_chain(checkpoints: &[CheckpointEnvelope]) -> Result<(), String> {
    if checkpoints.is_empty() {
        return Err("checkpoint chain must not be empty".to_string());
    }
    let first = &checkpoints[0];
    first.validate()?;
    if first.identity.run_kind == RunKind::ColdStart {
        if checkpoints.len() != 1 {
            return Err("a cold-start lineage is a single checkpoint".to_string());
        }
        return Ok(());
    }
    let mut budgets: Vec<u64> = checkpoints
        .iter()
        .map(|envelope| envelope.state.budget_seconds_cumulative)
        .collect();
    budgets.sort_unstable();
    budgets.dedup();
    if budgets.len() != checkpoints.len() {
        return Err("checkpoint chain repeats a budget step".to_string());
    }
    if !checkpoints
        .windows(2)
        .all(|window| window[0].identity == window[1].identity)
    {
        return Err("checkpoint chain mixes identities".to_string());
    }
    if !checkpoints
        .windows(2)
        .all(|window| window[0].lineage_id == window[1].lineage_id)
    {
        return Err("checkpoint chain mixes lineages".to_string());
    }
    let expected_budgets = &CUMULATIVE_BUDGETS_SECONDS[..budgets.len()];
    if budgets != expected_budgets {
        return Err(format!(
            "checkpoint chain budgets {:?} are not a contiguous prefix of {:?}",
            budgets, CUMULATIVE_BUDGETS_SECONDS
        ));
    }
    for envelope in checkpoints {
        if envelope.fingerprint != first.fingerprint {
            return Err("checkpoint chain fingerprints drift across steps".to_string());
        }
    }
    for (index, envelope) in checkpoints.iter().enumerate() {
        if index == 0 {
            if envelope.state.warm_start_parent.is_some() {
                return Err("the first checkpoint of a chain must not carry a parent".to_string());
            }
            continue;
        }
        let parent = envelope.state.warm_start_parent.as_ref().ok_or_else(|| {
            format!(
                "checkpoint at {}s must reference its parent",
                envelope.state.budget_seconds_cumulative
            )
        })?;
        let previous_budget = checkpoints[index - 1].state.budget_seconds_cumulative;
        if parent.cumulative_seconds != previous_budget {
            return Err(format!(
                "checkpoint at {}s references parent budget {} instead of {}",
                envelope.state.budget_seconds_cumulative,
                parent.cumulative_seconds,
                previous_budget
            ));
        }
        let expected_path = StudyRelativePath::checkpoint_path(
            &envelope.identity.instance,
            RunKind::WarmStart,
            envelope.identity.seed,
            previous_budget,
        )?;
        if parent.path != expected_path {
            return Err(format!(
                "checkpoint at {}s references parent path {} instead of {}",
                envelope.state.budget_seconds_cumulative,
                parent.path.as_str(),
                expected_path.as_str()
            ));
        }
    }
    Ok(())
}

/// The incremental allocation for a cumulative budget step.
pub fn incremental_seconds(cumulative_seconds: u64) -> Result<u64, String> {
    Ok(WarmStartBudgetStep::for_cumulative(cumulative_seconds)?.incremental_seconds)
}
