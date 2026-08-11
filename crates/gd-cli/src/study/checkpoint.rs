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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::budget::WarmStartBudgetPlan;
    use crate::study::lineage::new_lineage_id;
    use crate::study::test_support::{sample_fingerprint, sample_inputs, sample_instance};

    fn warm_expectation(target: u64) -> CheckpointExpectation {
        let instance = sample_instance();
        let identity = CheckpointIdentity {
            instance: instance.name.clone(),
            seed: 42,
            run_kind: RunKind::WarmStart,
        };
        let fingerprint = sample_fingerprint(&sample_inputs(&instance));
        CheckpointExpectation::new(
            identity,
            new_lineage_id(&instance.name, 42, 1_700_000_000),
            fingerprint,
            target,
        )
        .unwrap()
    }

    fn checkpoint_at(
        expectation: &CheckpointExpectation,
        cumulative: u64,
        fingerprint: Option<&LineageFingerprint>,
    ) -> CheckpointEnvelope {
        let index = CUMULATIVE_BUDGETS_SECONDS
            .iter()
            .position(|budget| *budget == cumulative)
            .unwrap();
        let parent = if index == 0 {
            None
        } else {
            let parent_budget = CUMULATIVE_BUDGETS_SECONDS[index - 1];
            Some(CheckpointParent {
                lineage_id: expectation.lineage_id.clone(),
                cumulative_seconds: parent_budget,
                path: StudyRelativePath::checkpoint_path(
                    &expectation.identity.instance,
                    RunKind::WarmStart,
                    expectation.identity.seed,
                    parent_budget,
                )
                .unwrap(),
            })
        };
        CheckpointEnvelope {
            schema: CHECKPOINT_SCHEMA.to_string(),
            lineage_id: expectation.lineage_id.clone(),
            identity: expectation.identity.clone(),
            fingerprint: fingerprint
                .cloned()
                .unwrap_or_else(|| expectation.fingerprint.clone()),
            state: CheckpointState {
                budget_seconds_cumulative: cumulative,
                budget_seconds_incremental: INCREMENTAL_BUDGETS_SECONDS[index],
                wall_seconds_total: cumulative as f64 * 1.1,
                warm_start_parent: parent,
                completed_at_unix: 1_700_000_000 + cumulative,
            },
        }
    }

    fn envelope_path(expectation: &CheckpointExpectation, cumulative: u64) -> StudyRelativePath {
        StudyRelativePath::checkpoint_path(
            &expectation.identity.instance,
            expectation.identity.run_kind,
            expectation.identity.seed,
            cumulative,
        )
        .unwrap()
    }

    #[test]
    fn envelope_round_trips_and_validates() {
        let expectation = warm_expectation(60);
        let envelope = checkpoint_at(&expectation, 60, None);
        let bytes = serde_json::to_vec_pretty(&envelope).unwrap();
        let parsed = CheckpointEnvelope::parse(&bytes).unwrap();
        assert_eq!(parsed, envelope);

        let first = checkpoint_at(&expectation, 1, None);
        assert!(first.state.warm_start_parent.is_none());
        assert!(first.validate().is_ok());
    }

    #[test]
    fn envelope_validation_rejects_structural_violations() {
        let expectation = warm_expectation(60);
        let mut envelope = checkpoint_at(&expectation, 60, None);

        envelope.schema = "gdmm-checkpoint-v0".to_string();
        assert!(envelope.validate().is_err());
        let envelope = checkpoint_at(&expectation, 60, None);

        let mut wrong_increment = envelope.clone();
        wrong_increment.state.budget_seconds_incremental = 60;
        assert!(wrong_increment.validate().is_err());

        let mut out_of_schedule = envelope.clone();
        out_of_schedule.state.budget_seconds_cumulative = 30;
        assert!(out_of_schedule.validate().is_err());

        let mut negative_wall = envelope.clone();
        negative_wall.state.wall_seconds_total = -1.0;
        assert!(negative_wall.validate().is_err());

        let mut orphan_parent = envelope.clone();
        orphan_parent.state.warm_start_parent = None;
        assert!(orphan_parent.validate().is_err());

        let mut alien_parent = envelope.clone();
        alien_parent
            .state
            .warm_start_parent
            .as_mut()
            .unwrap()
            .lineage_id = "other".to_string();
        assert!(alien_parent.validate().is_err());

        let mut wrong_parent_path = envelope.clone();
        wrong_parent_path
            .state
            .warm_start_parent
            .as_mut()
            .unwrap()
            .path = StudyRelativePath::parse("pet/seed-000000007/checkpoint-0001s.json").unwrap();
        assert!(wrong_parent_path.validate().is_err());

        let mut cold_with_parent = envelope.clone();
        cold_with_parent.identity.run_kind = RunKind::ColdStart;
        assert!(cold_with_parent.validate().is_err());

        let mut cold_single = envelope.clone();
        cold_single.identity.run_kind = RunKind::ColdStart;
        cold_single.state.warm_start_parent = None;
        assert!(cold_single.validate().is_ok());
    }

    #[test]
    fn decide_job_fresh_complete_continue_and_supersede() {
        let expectation = warm_expectation(60);

        assert_eq!(
            decide_job(&expectation, &[], &[]).unwrap(),
            CheckpointDecision::Fresh
        );

        let target = checkpoint_at(&expectation, 60, None);
        let target_path = envelope_path(&expectation, 60);
        assert_eq!(
            decide_job(&expectation, &[(target_path.clone(), target)], &[]).unwrap(),
            CheckpointDecision::Complete
        );

        let first = checkpoint_at(&expectation, 15, None);
        let first_path = envelope_path(&expectation, 15);
        assert_eq!(
            decide_job(&expectation, &[(first_path.clone(), first)], &[]).unwrap(),
            CheckpointDecision::Continue {
                from_budget: 15,
                from_path: first_path,
            }
        );

        let mut mismatched = checkpoint_at(&expectation, 60, None);
        mismatched.fingerprint.git_commit = "f".repeat(40);
        let decision = decide_job(&expectation, &[(target_path.clone(), mismatched)], &[]).unwrap();
        assert_eq!(
            decision,
            CheckpointDecision::Supersede {
                reason: SupersessionReason::FingerprintMismatch {
                    changed: vec!["git_commit".to_string()]
                },
                paths: vec![target_path],
            }
        );
    }

    #[test]
    fn decide_job_rejects_gaps_higher_budgets_and_corruption() {
        let expectation = warm_expectation(60);

        let first = checkpoint_at(&expectation, 1, None);
        let first_path = envelope_path(&expectation, 1);
        let decision = decide_job(&expectation, &[(first_path.clone(), first)], &[]).unwrap();
        assert_eq!(
            decision,
            CheckpointDecision::Supersede {
                reason: SupersessionReason::BrokenChain,
                paths: vec![first_path.clone()]
            }
        );

        let over_target = checkpoint_at(&expectation, 300, None);
        let over_path = envelope_path(&expectation, 300);
        let decision = decide_job(&expectation, &[(over_path.clone(), over_target)], &[]).unwrap();
        assert_eq!(
            decision,
            CheckpointDecision::Supersede {
                reason: SupersessionReason::BrokenChain,
                paths: vec![over_path.clone()]
            }
        );

        let corrupt_path =
            StudyRelativePath::parse("grenado/seed-000000042/checkpoint-0060s.json").unwrap();
        let matching = checkpoint_at(&expectation, 60, None);
        let decision = decide_job(
            &expectation,
            &[(target_path(&expectation), matching)],
            std::slice::from_ref(&corrupt_path),
        )
        .unwrap();
        let CheckpointDecision::Supersede { reason, paths } = decision else {
            panic!("corruption must supersede");
        };
        assert_eq!(reason, SupersessionReason::Corrupt);
        assert!(paths.contains(&corrupt_path));

        let mut invalid_target = warm_expectation(60);
        invalid_target.target_cumulative_seconds = 30;
        assert!(decide_job(&invalid_target, &[], &[]).is_err());
    }

    fn target_path(expectation: &CheckpointExpectation) -> StudyRelativePath {
        envelope_path(expectation, expectation.target_cumulative_seconds)
    }

    #[test]
    fn decide_job_ignores_other_identities() {
        let expectation = warm_expectation(900);
        let mut other = checkpoint_at(&expectation, 60, None);
        other.identity.seed = 43;
        let decision = decide_job(
            &expectation,
            &[(envelope_path(&expectation, 60), other)],
            &[],
        )
        .unwrap();
        assert_eq!(decision, CheckpointDecision::Fresh);
    }

    #[test]
    fn full_chain_validates_and_breakage_is_detected() {
        let expectation = warm_expectation(900);
        let chain: Vec<CheckpointEnvelope> = CUMULATIVE_BUDGETS_SECONDS
            .iter()
            .copied()
            .map(|budget| checkpoint_at(&expectation, budget, None))
            .collect();
        assert!(validate_checkpoint_chain(&chain).is_ok());
        assert!(validate_checkpoint_chain(&chain[..1]).is_ok());

        let mut gap = chain.clone();
        gap.remove(1);
        assert!(validate_checkpoint_chain(&gap).is_err());

        let mut duplicate = chain.clone();
        duplicate[1] = duplicate[0].clone();
        assert!(validate_checkpoint_chain(&duplicate).is_err());

        let mut drift = chain.clone();
        drift[3].fingerprint.git_commit = "f".repeat(40);
        assert!(validate_checkpoint_chain(&drift).is_err());

        let mut alien_lineage = chain.clone();
        alien_lineage[2].lineage_id = "other-lineage".to_string();
        assert!(validate_checkpoint_chain(&alien_lineage).is_err());

        let mut wrong_parent = chain.clone();
        wrong_parent[4]
            .state
            .warm_start_parent
            .as_mut()
            .unwrap()
            .cumulative_seconds = 15;
        assert!(validate_checkpoint_chain(&wrong_parent).is_err());

        assert!(validate_checkpoint_chain(&[]).is_err());

        let cold = {
            let mut envelope = checkpoint_at(&expectation, 900, None);
            envelope.identity.run_kind = RunKind::ColdStart;
            envelope.state.warm_start_parent = None;
            envelope
        };
        assert!(validate_checkpoint_chain(std::slice::from_ref(&cold)).is_ok());
        assert!(validate_checkpoint_chain(&[cold, chain[0].clone()]).is_err());
    }

    #[test]
    fn incremental_seconds_follow_the_locked_schedule() {
        let plan = WarmStartBudgetPlan::new(&CUMULATIVE_BUDGETS_SECONDS).unwrap();
        for step in plan.steps() {
            assert_eq!(
                incremental_seconds(step.cumulative_seconds).unwrap(),
                step.incremental_seconds
            );
        }
        assert!(incremental_seconds(30).is_err());
    }

    #[test]
    fn scan_finds_valid_and_corrupt_checkpoints() {
        let root = std::env::temp_dir().join(format!(
            "gdmm-study-scan-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let expectation = warm_expectation(60);
        let seed_dir =
            StudyRelativePath::seed_dir(&expectation.identity.instance, RunKind::WarmStart, 42)
                .unwrap();
        std::fs::create_dir_all(root.join(seed_dir.as_str())).unwrap();

        let good = checkpoint_at(&expectation, 60, None);
        std::fs::write(
            root.join(envelope_path(&expectation, 60).as_str()),
            serde_json::to_vec_pretty(&good).unwrap(),
        )
        .unwrap();
        std::fs::write(
            root.join(seed_dir.join("checkpoint-0005s.json").unwrap().as_str()),
            b"not json at all",
        )
        .unwrap();
        std::fs::write(
            root.join(seed_dir.join("unrelated.txt").unwrap().as_str()),
            b"ignored",
        )
        .unwrap();

        let scan = scan_checkpoints(&root, &seed_dir).unwrap();
        assert_eq!(scan.valid.len(), 1);
        assert_eq!(scan.corrupt.len(), 1);
        assert_eq!(
            scan.corrupt[0].as_str(),
            "grenado/seed-000000042/checkpoint-0005s.json"
        );

        assert_eq!(
            scan_checkpoints(&root, &seed_dir.join("missing").unwrap())
                .unwrap()
                .valid
                .len(),
            0
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
