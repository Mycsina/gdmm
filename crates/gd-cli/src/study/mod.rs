//! Stable file-format and resume contracts for the M21b convergence study.
//!
//! This module deliberately contains no CLI, scheduling, signal handling, or
//! search integration. It defines the versioned data exchanged by those
//! layers and validates it before any result is resumed or published.
//!
//! # Declared contracts
//!
//! - **Budgets**: warm-start chains are cumulative per seed with
//!   incremental allocations 1, 4, 10, 45, 240, 600 s
//!   ([`CUMULATIVE_BUDGETS_SECONDS`], [`INCREMENTAL_BUDGETS_SECONDS`]); a
//!   completed 900 s lineage consumes 900 search-seconds per seed, not the
//!   sum of the cumulative stages. Every report row records the cumulative
//!   search budget, the incremental runtime since the previous checkpoint,
//!   and the total process wall time as separate numbers.
//! - **Instances**: `data/instances/*.json` declares name/title/classes/
//!   main-skill/rotation, the target and search configuration, the
//!   definition hash, and the confidence manifest ([`ConfidenceManifest`]):
//!   a per-instance list of the mechanics it exercises with a trust level
//!   of `verified` | `capture-calibrated` | `evaluator-only`. The runner
//!   refuses an instance whose declared definition hash does not match the
//!   recomputed one (fail-closed, no post-hoc instance changes).
//! - **Lineages**: per (instance, seed) checkpoints
//!   ([`CheckpointEnvelope`]) record the git commit, dirty-tree status,
//!   binary hash, Cargo.lock hash, game-data fingerprint (ARZ/ARC hashes),
//!   the three definition hashes, objective, preset, seed, thread count,
//!   budgets, warm-start parent, and wall time ([`LineageFingerprint`]).
//!   Resume only when every semantically relevant field matches; otherwise
//!   the old lineage moves to a `superseded-<ts>/` directory
//!   ([`StudyRelativePath::superseded_dir`]) and a new lineage starts.
//! - **Writes**: `checkpoint.tmp` → flush → fsync → atomic rename →
//!   parent-directory fsync, via the `gd_search::durable_io` protocol
//!   reused by the [`write_checkpoint`]/[`write_run_report`]/
//!   [`write_study_summary`] writers; a killed process leaves either the
//!   prior valid file or the new one, never a truncated file.
//! - **Concurrency**: one global Rayon pool per study process
//!   ([`GlobalBudget`]), seed concurrency 1-2, workers per active seed =
//!   remaining global budget (8-10), graceful SIGINT/SIGTERM
//!   checkpoint-then-exit ([`ShutdownRequest`]), and a heartbeat status
//!   file refreshed every 30 s ([`Heartbeat`]). The CLI layer wires the OS
//!   pieces (signal handlers); this module declares the flag semantics and
//!   cadence.
//!
//! # What the CLI layer must do
//!
//! 1. Load every `data/instances/*.json` with [`InstanceFile::parse`] and
//!    [`InstanceFile::verify_declared_hash`], then map it onto the
//!    search/evaluator call. The declared `search` block is the single
//!    source of truth for the search-configuration hash: fold every
//!    search-affecting option into the file instead of passing it ad hoc.
//! 2. Once per job, build [`LineageInputs`] from [`collect_git_revision`],
//!    [`collect_binary_hash`], [`collect_cargo_lock_hash`], the store's
//!    provenance (`game_data_files(&provenance)`), the instance, and the
//!    evaluator semantic version, then [`LineageInputs::fingerprint`] for
//!    the job's seed and thread count.
//! 3. Scan the seed directory with [`scan_checkpoints`] and decide the job
//!    with [`decide_job`]. On `Supersede`, move the listed checkpoints'
//!    seed directories into [`StudyRelativePath::superseded_dir`]; on
//!    `Continue`, warm-start from the parent's run report
//!    ([`read_run_report`]); on `Fresh`, start the chain from its first
//!    budget step.
//! 4. Build one [`GlobalBudget`] and call
//!    [`GlobalBudget::configure_global_rayon_pool`] exactly once; run at
//!    most [`MAX_SEED_CONCURRENCY`] seeds in parallel, each with
//!    [`GlobalBudget::workers_per_seed`] workers.
//! 5. Install SIGINT/SIGTERM handlers that set the [`ShutdownRequest`]
//!    flag; check it between checkpoint writes, finish the current
//!    checkpoint atomically, then exit with [`GRACEFUL_SHUTDOWN_EXIT_CODE`].
//! 6. Publish the heartbeat via [`Heartbeat`] + [`write_study_status`]
//!    whenever [`Heartbeat::due`] fires (every 30 s), and abort cleanly
//!    once the [`FailureCeiling`] is reached.
//! 7. After each step: [`write_checkpoint`] + [`write_run_report`] (the
//!    report carries the best build the next step resumes from). After each
//!    lineage: [`validate_checkpoint_chain`]. At the end:
//!    [`write_study_summary`] with engineering status kept separate from
//!    study-job status.

mod budget;
mod canonical;
mod checkpoint;
mod concurrency;
mod instance;
mod io;
mod lineage;
mod path;
mod report;
mod runner;
#[cfg(test)]
mod test_support;

pub use budget::{
    CUMULATIVE_BUDGETS_SECONDS, ColdStartBudget, INCREMENTAL_BUDGETS_SECONDS, WarmStartBudgetPlan,
    WarmStartBudgetStep,
};
pub use canonical::{CanonicalHash, canonical_json_bytes, canonical_json_hash};
pub use checkpoint::{
    CHECKPOINT_SCHEMA, CheckpointDecision, CheckpointEnvelope, CheckpointExpectation,
    CheckpointIdentity, CheckpointParent, CheckpointScan, CheckpointState, JobStatus, RunKind,
    SupersessionReason, decide_job, incremental_seconds, scan_checkpoints,
    validate_checkpoint_chain,
};
pub use concurrency::{
    DEFAULT_GLOBAL_WORKERS, DEFAULT_HEARTBEAT_INTERVAL_SECONDS, FailureCeiling,
    GRACEFUL_SHUTDOWN_EXIT_CODE, GlobalBudget, Heartbeat, MAX_GLOBAL_WORKERS, MAX_SEED_CONCURRENCY,
    MIN_GLOBAL_WORKERS, STUDY_STATUS_SCHEMA, ShutdownRequest, StudyStatus,
};
pub use instance::{
    CONFIDENCE_SCHEMA, ConfidenceEvidence, ConfidenceLevel, ConfidenceManifest, EvidenceKind,
    HypervolumeDefinition, INSTANCE_SCHEMA, InstanceDefinition, InstanceFile,
    InstanceInitialization, MechanicConfidence, N_ENEMY_RESISTS, RotationDefinition, SEARCH_MODES,
    SearchDefinition, TargetDefinition,
};
pub use io::{
    read_run_report, write_checkpoint, write_instance, write_run_report, write_study_status,
    write_study_summary,
};
pub use lineage::{
    GameDataFile, GameDataFileKind, GameDataHash, LINEAGE_SCHEMA, LineageFingerprint,
    LineageInputs, collect_binary_hash, collect_cargo_lock_hash, collect_git_revision,
    game_data_files, new_lineage_id,
};
pub use path::StudyRelativePath;
pub use report::{
    ArchiveMetrics, CacheMetrics, ConvergenceAssessment, ConvergenceVerdict, EngineeringStatus,
    GateStatus, InstanceSummary, OperatorMetrics, OracleMetrics, ProgressRow, RUN_REPORT_SCHEMA,
    RunMetrics, RunReport, STUDY_SUMMARY_SCHEMA, StructuralDiversityMetrics, StudyProgress,
    StudySummary,
};
pub use runner::{StudyExit, print_instance_hash, run_study};
