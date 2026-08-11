//! The declared concurrency and liveness contract of a study run.
//!
//! This layer declares the contract; it does not run the runner loop:
//!
//! - ONE global Rayon pool per study process, built once via
//!   [`GlobalBudget::configure_global_rayon_pool`]. Global worker budget
//!   8-10; seed concurrency 1-2; workers available to each active seed is
//!   the remaining global budget divided by the number of active seeds.
//! - Graceful SIGINT/SIGTERM: the CLI layer registers handlers (for example
//!   with the `signal-hook` flag module) that set [`ShutdownRequest`]; the
//!   runner checks [`ShutdownRequest::requested`] between checkpoints,
//!   finishes the current checkpoint atomically, and exits with
//!   [`GRACEFUL_SHUTDOWN_EXIT_CODE`].
//! - A heartbeat status file at [`StudyRelativePath::status_file`],
//!   refreshed every [`DEFAULT_HEARTBEAT_INTERVAL_SECONDS`] seconds via
//!   [`Heartbeat::due`] and the `write_study_status` writer.
//! - A failure-count ceiling ([`FailureCeiling`]): abort cleanly after N
//!   consecutive seed failures.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::study::path::StudyRelativePath;
use crate::study::report::StudyProgress;

/// The locked global worker budget: 8-10 workers.
pub const DEFAULT_GLOBAL_WORKERS: usize = 8;
pub const MIN_GLOBAL_WORKERS: usize = 1;
pub const MAX_GLOBAL_WORKERS: usize = 10;
/// The locked seed concurrency: 1-2 active seeds at a time.
pub const MAX_SEED_CONCURRENCY: usize = 2;
/// The locked heartbeat cadence: refresh `study-status.json` every 30 s.
pub const DEFAULT_HEARTBEAT_INTERVAL_SECONDS: u64 = 30;
/// Exit code a gracefully shutdown study exits with (128 + SIGINT).
pub const GRACEFUL_SHUTDOWN_EXIT_CODE: i32 = 130;
pub const STUDY_STATUS_SCHEMA: &str = "gdmm-study-status-v1";

/// The one global concurrency budget of a study process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalBudget {
    workers: usize,
}

impl Default for GlobalBudget {
    fn default() -> Self {
        Self {
            workers: DEFAULT_GLOBAL_WORKERS,
        }
    }
}

impl GlobalBudget {
    pub fn new(workers: usize) -> Result<Self, String> {
        if !(MIN_GLOBAL_WORKERS..=MAX_GLOBAL_WORKERS).contains(&workers) {
            return Err(format!(
                "global worker budget must be between {MIN_GLOBAL_WORKERS} and \
                 {MAX_GLOBAL_WORKERS} (owner locked 8-10), got {workers}"
            ));
        }
        Ok(Self { workers })
    }

    pub fn workers(&self) -> usize {
        self.workers
    }

    /// Workers available to each active seed: the remaining global budget
    /// divided by the active seed count, at least one. `active_seeds` must
    /// stay within the locked seed concurrency.
    pub fn workers_per_seed(&self, active_seeds: usize) -> Result<usize, String> {
        if active_seeds == 0 || active_seeds > MAX_SEED_CONCURRENCY {
            return Err(format!(
                "active seed count must be between 1 and {MAX_SEED_CONCURRENCY}, got \
                 {active_seeds}"
            ));
        }
        Ok((self.workers / active_seeds).max(1))
    }

    /// Build a pool with this budget (embedding/tests; a new pool per call).
    pub fn pool(&self) -> Result<rayon::ThreadPool, String> {
        rayon::ThreadPoolBuilder::new()
            .num_threads(self.workers)
            .build()
            .map_err(|error| format!("building the Rayon pool: {error}"))
    }

    /// Build THE global Rayon pool of the study process. Fails if a global
    /// pool already exists: the study must have exactly one.
    pub fn configure_global_rayon_pool(&self) -> Result<(), String> {
        rayon::ThreadPoolBuilder::new()
            .num_threads(self.workers)
            .build_global()
            .map_err(|error| format!("building the global Rayon pool: {error}"))
    }
}

/// The graceful-shutdown flag. The CLI layer registers SIGINT/SIGTERM
/// handlers (e.g. via `signal-hook`'s flag registration on
/// [`ShutdownRequest::shared_flag`]); the runner checks
/// [`ShutdownRequest::requested`] between checkpoint writes and exits
/// cleanly after finishing the current checkpoint.
#[derive(Debug, Clone, Default)]
pub struct ShutdownRequest {
    flag: Arc<AtomicBool>,
}

impl ShutdownRequest {
    pub fn new() -> Self {
        Self::default()
    }

    /// The shared flag, for external handler registration.
    pub fn shared_flag(&self) -> Arc<AtomicBool> {
        self.flag.clone()
    }

    pub fn request(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn requested(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// The heartbeat cadence and status-file location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heartbeat {
    interval_seconds: u64,
    path: StudyRelativePath,
}

impl Heartbeat {
    pub fn new(interval_seconds: u64, path: StudyRelativePath) -> Result<Self, String> {
        if interval_seconds == 0 {
            return Err("heartbeat interval must be at least 1 second".to_string());
        }
        Ok(Self {
            interval_seconds,
            path,
        })
    }

    pub fn interval_seconds(&self) -> u64 {
        self.interval_seconds
    }

    pub fn path(&self) -> &StudyRelativePath {
        &self.path
    }

    /// Whether the status file is due for a refresh given the last publish
    /// time (both as unix seconds).
    pub fn due(&self, now_unix: u64, last_publish_unix: u64) -> bool {
        now_unix.saturating_sub(last_publish_unix) >= self.interval_seconds
    }
}

/// The failure-count ceiling: abort the study cleanly after N consecutive
/// seed failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureCeiling {
    max_consecutive: u64,
    consecutive: u64,
}

impl FailureCeiling {
    pub fn new(max_consecutive: u64) -> Result<Self, String> {
        if max_consecutive == 0 {
            return Err("failure ceiling must be at least 1".to_string());
        }
        Ok(Self {
            max_consecutive,
            consecutive: 0,
        })
    }

    /// Record a failed job; returns true when the ceiling is reached and
    /// the study must abort cleanly.
    pub fn record_failure(&mut self) -> bool {
        self.consecutive += 1;
        self.consecutive >= self.max_consecutive
    }

    pub fn record_success(&mut self) {
        self.consecutive = 0;
    }

    pub fn consecutive_failures(&self) -> u64 {
        self.consecutive
    }

    pub fn aborted(&self) -> bool {
        self.consecutive >= self.max_consecutive
    }
}

/// The live heartbeat payload written to `study-status.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudyStatus {
    pub schema: String,
    pub started_at_unix: u64,
    pub updated_at_unix: u64,
    pub heartbeat_interval_seconds: u64,
    pub global_workers: usize,
    pub active_seeds: usize,
    pub consecutive_failures: u64,
    pub progress: StudyProgress,
}

impl StudyStatus {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != STUDY_STATUS_SCHEMA {
            return Err(format!(
                "study status schema must be {STUDY_STATUS_SCHEMA}, got {}",
                self.schema
            ));
        }
        if self.heartbeat_interval_seconds == 0 {
            return Err("study status heartbeat interval must be positive".to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_budget_validates_and_splits_workers_per_seed() {
        assert_eq!(GlobalBudget::default().workers(), DEFAULT_GLOBAL_WORKERS);
        assert!(GlobalBudget::new(0).is_err());
        assert!(GlobalBudget::new(11).is_err());
        assert!(GlobalBudget::new(10).is_ok());

        let budget = GlobalBudget::new(8).unwrap();
        assert_eq!(budget.workers_per_seed(1).unwrap(), 8);
        assert_eq!(budget.workers_per_seed(2).unwrap(), 4);
        assert!(budget.workers_per_seed(0).is_err());
        assert!(budget.workers_per_seed(3).is_err());

        let pool = budget.pool().unwrap();
        assert_eq!(pool.current_num_threads(), 8);

        let tight = GlobalBudget::new(1).unwrap();
        assert_eq!(tight.workers_per_seed(2).unwrap(), 1);
    }

    #[test]
    fn shutdown_request_flag_semantics() {
        let shutdown = ShutdownRequest::new();
        assert!(!shutdown.requested());
        shutdown.request();
        assert!(shutdown.requested());
        let clone = shutdown.clone();
        assert!(clone.requested());
    }

    #[test]
    fn heartbeat_due_respects_the_interval() {
        let heartbeat = Heartbeat::new(
            DEFAULT_HEARTBEAT_INTERVAL_SECONDS,
            StudyRelativePath::status_file(),
        )
        .unwrap();
        assert!(!heartbeat.due(1_700_000_029, 1_700_000_000));
        assert!(heartbeat.due(1_700_000_030, 1_700_000_000));
        assert!(heartbeat.due(1_700_000_100, 1_700_000_000));
        assert!(Heartbeat::new(0, StudyRelativePath::status_file()).is_err());
    }

    #[test]
    fn failure_ceiling_aborts_after_n_consecutive_failures() {
        let mut ceiling = FailureCeiling::new(3).unwrap();
        assert!(!ceiling.record_failure());
        assert!(!ceiling.record_failure());
        assert!(ceiling.record_failure());
        assert!(ceiling.aborted());
        assert_eq!(ceiling.consecutive_failures(), 3);
        ceiling.record_success();
        assert!(!ceiling.aborted());
        assert_eq!(ceiling.consecutive_failures(), 0);
        assert!(FailureCeiling::new(0).is_err());
    }

    #[test]
    fn status_payload_round_trips_and_validates() {
        let status = StudyStatus {
            schema: STUDY_STATUS_SCHEMA.to_string(),
            started_at_unix: 1_700_000_000,
            updated_at_unix: 1_700_000_030,
            heartbeat_interval_seconds: 30,
            global_workers: 8,
            active_seeds: 1,
            consecutive_failures: 0,
            progress: StudyProgress { rows: vec![] },
        };
        assert!(status.validate().is_ok());
        let bytes = serde_json::to_vec(&status).unwrap();
        let parsed: StudyStatus = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed, status);
        let mut invalid = status.clone();
        invalid.schema = "wrong".to_string();
        assert!(invalid.validate().is_err());
    }
}
