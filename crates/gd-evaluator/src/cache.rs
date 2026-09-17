//! Search-side evaluation caches: folded stat vectors, fast-path
//! scores, damage ledgers, and constraint reports, keyed by the canonical
//! hashes of `crate::hashes`.
//!
//! Three memo caches live here, all keyed by deterministic 64-bit hashes
//! with **exact-input verification on match** (the transposition-table
//! pattern: a hash collision can only cost a missed reuse, never a wrong
//! result):
//!
//! - **fold cache**: whole-build evaluations (`Evaluator::evaluate_targets`)
//!   keyed by the canonical full build hash + main skill + target list +
//!   character config + roll identity + semantics identity. On hit, the
//!   entire stat fold and per-target DPS pipeline are skipped. Collisions
//!   are resolved by comparing the canonical build signatures and the
//!   evaluation identity ([`EvalIdentity`]).
//! - **score cache**: fast-path scores (`score_target*` over a
//!   caller-pre-folded base) keyed by the build hash + roll + semantics
//!   identity. The caller's base is stored in the entry and compared exactly
//!   on match, so callers whose base is *not* a function of the build (the
//!   gear beam's per-slot scratch, whose skill-rank adjustments differ
//!   between the scan and the trim) are handled correctly: a
//!   same-build/different-base request verifies against the stored base and
//!   misses. The roll identity is verified separately because the DPS
//!   pipeline reads roll-dependent terms (the weapon pool, jittered leech)
//!   outside the pre-folded base.
//! - **ledger cache**: full damage ledgers keyed by the build hash +
//!   main skill + target + set-conversion flag + cfg + roll + semantics
//!   identity, exact-verified by the build signature, the combat stats, and
//!   the identity.
//!
//! The **evaluation identity** is what distinguishes two evaluations of the
//! *same structural build*: the roll mode, the actual imported slot rolls,
//! and the game-data fingerprint. Every key mixes it in and every match is
//! verified against it exactly, so a session that switches roll mode or
//! imported rolls (or a future persistent cache facing other data or other
//! evaluator semantics) can never be served a result computed under a
//! different identity.
//!
//! Each cache is bounded (`cap` entries) with FIFO eviction: the search's
//! repeat evaluations happen within a few thousand requests of each other
//! (the allocator re-ranks the move it just applied; the devotion growing
//! beam evaluates each candidate twice), so a small window retains them all.
//!
//! The counters are atomic: the cache lives inside [`crate::build::Evaluator`]
//! and is shared by every rayon worker of a search. Requests count every
//! lookup; hits are the subset served without recomputation. The harness
//! reads them as `SearchOutcome::cache_hits`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use crate::build::BuildResult;
use crate::hashes::BuildSig;
use crate::ledger::DamageLedger;
use gd_model::build_spec::SlotRollSeeds;
use gd_model::items::{SLOTS, Slot};
use gd_model::rolls::RollMode;
use gd_model::vocab::SparseStat;

/// The evaluation identity of a cached computation beyond the build
/// structure: the roll mode, the actual imported slot rolls, and the
/// game-data fingerprint. Two requests that differ in any of these must
/// never share a result: the key mixes `roll_key` and `semantics_key` in,
/// and a key match is exact-verified by [`EvalIdentity::matches`].
#[derive(Clone, PartialEq)]
pub struct EvalIdentity {
    pub roll_mode: RollMode,
    /// The actual imported slot rolls (merged per-slot stat maps), empty
    /// outside `RollMode::Imported`.
    pub imported_rolls: Arc<HashMap<Slot, HashMap<u16, f32>>>,
    /// game-data provenance fingerprint hash (0 = unknown/synthetic
    /// data; in-process caches are per-evaluator, so a constant is sound).
    pub data_fingerprint: u64,
}

impl Default for EvalIdentity {
    fn default() -> Self {
        Self {
            roll_mode: RollMode::Nominal,
            imported_rolls: Arc::new(HashMap::new()),
            data_fingerprint: 0,
        }
    }
}

impl EvalIdentity {
    /// Key component: roll mode + actual imported rolls.
    pub fn roll_key(&self) -> u64 {
        crate::hashes::roll_identity_hash(self.roll_mode, &self.imported_rolls)
    }

    /// Key component: evaluator semantic fingerprint + game-data fingerprint.
    pub fn semantics_key(&self) -> u64 {
        crate::hashes::semantics_identity_hash(self.data_fingerprint)
    }

    /// Exact identity verification. The evaluator semantic fingerprint is
    /// the same compile-time constant for every request in one binary and is
    /// mixed into `semantics_key`, so bumping it changes every key and can
    /// only cause a miss, never a wrong hit.
    pub fn matches(&self, other: &Self) -> bool {
        self.roll_mode == other.roll_mode
            && self.imported_rolls.as_ref() == other.imported_rolls.as_ref()
            && self.data_fingerprint == other.data_fingerprint
    }
}

/// Atomic hit/request counters of one cache tier, plus the total eviction
/// counter (the search's per-eval lookup cost is a couple of relaxed atomic
/// increments).
#[derive(Default)]
pub struct CacheCounters {
    pub fold_requests: AtomicU64,
    pub fold_hits: AtomicU64,
    pub score_requests: AtomicU64,
    pub score_hits: AtomicU64,
    pub ledger_requests: AtomicU64,
    pub ledger_hits: AtomicU64,
    pub evictions: AtomicU64,
}

/// A point-in-time snapshot of the cache counters.
#[derive(Debug, Clone, Copy, Default)]
pub struct CacheStats {
    pub fold_requests: u64,
    pub fold_hits: u64,
    pub score_requests: u64,
    pub score_hits: u64,
    pub ledger_requests: u64,
    pub ledger_hits: u64,
    pub evictions: u64,
}

/// Raw counters for evaluator and search work.
///
/// These counters are requests, not weighted work units. Some counters are
/// nested by design: a full evaluator request can issue a fold-cache request,
/// and a cache hit is also a cache request. Wall time is measured separately.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorkSnapshot {
    /// Calls to the explicit constraint report path.
    pub constraint_checks: u64,
    /// Calls to structural or policy validation paths.
    pub validation_checks: u64,
    /// Candidate probes counted by skill, attribute, gear, addon, affix,
    /// relic, and gear-swap allocator scans.
    pub allocator_probes: u64,
    /// Public fast score requests, including requests served by cache.
    pub fast_evaluator_requests: u64,
    /// Public static full-evaluator requests.
    pub full_evaluator_requests: u64,
    /// Public rotation evaluator requests.
    pub rotation_evaluations: u64,
    /// Fold-cache lookup requests.
    pub fold_requests: u64,
    /// Fast score-cache lookup requests.
    pub score_requests: u64,
    /// Damage-ledger cache lookup requests.
    pub ledger_requests: u64,
    /// Imported-roll reconstruction cache lookup requests.
    pub imported_roll_requests: u64,
    /// Fold-cache hits.
    pub fold_cache_hits: u64,
    /// Score-cache hits.
    pub score_cache_hits: u64,
    /// Ledger-cache hits.
    pub ledger_cache_hits: u64,
    /// Imported-roll reconstruction cache hits.
    pub imported_roll_cache_hits: u64,
    /// Constraint-report cache hits.
    pub constraint_cache_hits: u64,
    /// Compiled-policy cache hits.
    pub policy_cache_hits: u64,
    /// Layer-1 explicit feasibility models compiled for a kernel request.
    pub kernel_model_builds: u64,
    /// Layer-1 backend solve requests.
    pub kernel_solve_requests: u64,
    /// Layer-1 backend requests classified as infeasible.
    pub kernel_infeasible: u64,
    /// Layer-1 backend requests stopped by a configured limit.
    pub kernel_limits: u64,
    /// Layer-1 backend or assignment failures.
    pub kernel_backend_failures: u64,
    /// Solver assignments passed through the gdmm Build translator.
    pub kernel_translations: u64,
    /// Completeness gate attempts on translated builds.
    pub kernel_completeness_gates: u64,
    /// Authoritative BuildValidator gate attempts.
    pub kernel_validator_gates: u64,
    /// CompiledBuildPolicy gate attempts.
    pub kernel_policy_gates: u64,
    /// Whole-build item requirements gate attempts.
    pub kernel_requirement_gates: u64,
    /// Supplied BuildConstraints report gate attempts.
    pub kernel_constraint_report_gates: u64,
    /// Solver set-tier versus authoritative evaluator set parity checks.
    pub kernel_set_parity_checks: u64,
    /// Restricted solver-backed repair requests.
    pub kernel_repair_requests: u64,
}

impl WorkSnapshot {
    /// Categorized work performed between two snapshots from the same meter.
    pub fn saturating_delta(self, earlier: Self) -> Self {
        macro_rules! delta {
            ($($field:ident),+ $(,)?) => {
                Self { $($field: self.$field.saturating_sub(earlier.$field)),+ }
            };
        }
        delta!(
            constraint_checks,
            validation_checks,
            allocator_probes,
            fast_evaluator_requests,
            full_evaluator_requests,
            rotation_evaluations,
            fold_requests,
            score_requests,
            ledger_requests,
            imported_roll_requests,
            fold_cache_hits,
            score_cache_hits,
            ledger_cache_hits,
            imported_roll_cache_hits,
            constraint_cache_hits,
            policy_cache_hits,
            kernel_model_builds,
            kernel_solve_requests,
            kernel_infeasible,
            kernel_limits,
            kernel_backend_failures,
            kernel_translations,
            kernel_completeness_gates,
            kernel_validator_gates,
            kernel_policy_gates,
            kernel_requirement_gates,
            kernel_constraint_report_gates,
            kernel_set_parity_checks,
            kernel_repair_requests
        )
    }

    pub fn add_assign(&mut self, other: Self) {
        macro_rules! add {
            ($($field:ident),+ $(,)?) => { $(self.$field += other.$field;)+ };
        }
        add!(
            constraint_checks,
            validation_checks,
            allocator_probes,
            fast_evaluator_requests,
            full_evaluator_requests,
            rotation_evaluations,
            fold_requests,
            score_requests,
            ledger_requests,
            imported_roll_requests,
            fold_cache_hits,
            score_cache_hits,
            ledger_cache_hits,
            imported_roll_cache_hits,
            constraint_cache_hits,
            policy_cache_hits,
            kernel_model_builds,
            kernel_solve_requests,
            kernel_infeasible,
            kernel_limits,
            kernel_backend_failures,
            kernel_translations,
            kernel_completeness_gates,
            kernel_validator_gates,
            kernel_policy_gates,
            kernel_requirement_gates,
            kernel_constraint_report_gates,
            kernel_set_parity_checks,
            kernel_repair_requests
        );
    }
}

#[derive(Default)]
struct WorkCounters {
    constraint_checks: AtomicU64,
    validation_checks: AtomicU64,
    allocator_probes: AtomicU64,
    fast_evaluator_requests: AtomicU64,
    full_evaluator_requests: AtomicU64,
    rotation_evaluations: AtomicU64,
    fold_requests: AtomicU64,
    score_requests: AtomicU64,
    ledger_requests: AtomicU64,
    imported_roll_requests: AtomicU64,
    fold_cache_hits: AtomicU64,
    score_cache_hits: AtomicU64,
    ledger_cache_hits: AtomicU64,
    imported_roll_cache_hits: AtomicU64,
    constraint_cache_hits: AtomicU64,
    policy_cache_hits: AtomicU64,
    kernel_model_builds: AtomicU64,
    kernel_solve_requests: AtomicU64,
    kernel_infeasible: AtomicU64,
    kernel_limits: AtomicU64,
    kernel_backend_failures: AtomicU64,
    kernel_translations: AtomicU64,
    kernel_completeness_gates: AtomicU64,
    kernel_validator_gates: AtomicU64,
    kernel_policy_gates: AtomicU64,
    kernel_requirement_gates: AtomicU64,
    kernel_constraint_report_gates: AtomicU64,
    kernel_set_parity_checks: AtomicU64,
    kernel_repair_requests: AtomicU64,
}

/// Shared, opt-in raw work meter for one evaluator/search session.
///
/// The meter is thread-safe and uses relaxed atomics. Disabled meters take a
/// single branch and do not update counters, which keeps ordinary evaluator
/// callers free of accounting cost unless a search enables the meter.
pub struct WorkMeter {
    enabled: AtomicBool,
    // Active run count; u64::MAX is a short reset lock. The compare-exchange
    // protocol makes reset and begin_run mutually exclusive while permitting
    // independent searches to share one evaluator concurrently.
    active_runs: AtomicU64,
    counters: WorkCounters,
}

/// Marks one search run as active. Work-meter reset is rejected while this
/// guard exists, so reset remains a pre-run operation.
pub struct WorkRunGuard {
    meter: Arc<WorkMeter>,
}

impl Drop for WorkRunGuard {
    fn drop(&mut self) {
        self.meter.active_runs.fetch_sub(1, Ordering::Release);
    }
}

impl Default for WorkMeter {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            active_runs: AtomicU64::new(0),
            counters: WorkCounters::default(),
        }
    }
}

impl WorkMeter {
    pub fn enable(&self) {
        self.enabled.store(true, Ordering::Relaxed);
    }

    pub fn disable(&self) {
        self.enabled.store(false, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn begin_run(self: &Arc<Self>) -> Result<WorkRunGuard, &'static str> {
        let mut active = self.active_runs.load(Ordering::Acquire);
        loop {
            if active == u64::MAX {
                return Err("work meter reset is in progress");
            }
            let next = active
                .checked_add(1)
                .ok_or("work meter has too many active runs")?;
            match self.active_runs.compare_exchange(
                active,
                next,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Ok(WorkRunGuard {
                        meter: Arc::clone(self),
                    });
                }
                Err(observed) => active = observed,
            }
        }
    }

    pub fn reset(&self) -> Result<(), &'static str> {
        self.active_runs
            .compare_exchange(0, u64::MAX, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| "work meter reset is only valid before a run")?;
        for counter in [
            &self.counters.constraint_checks,
            &self.counters.validation_checks,
            &self.counters.allocator_probes,
            &self.counters.fast_evaluator_requests,
            &self.counters.full_evaluator_requests,
            &self.counters.rotation_evaluations,
            &self.counters.fold_requests,
            &self.counters.score_requests,
            &self.counters.ledger_requests,
            &self.counters.imported_roll_requests,
            &self.counters.fold_cache_hits,
            &self.counters.score_cache_hits,
            &self.counters.ledger_cache_hits,
            &self.counters.imported_roll_cache_hits,
            &self.counters.constraint_cache_hits,
            &self.counters.policy_cache_hits,
            &self.counters.kernel_model_builds,
            &self.counters.kernel_solve_requests,
            &self.counters.kernel_infeasible,
            &self.counters.kernel_limits,
            &self.counters.kernel_backend_failures,
            &self.counters.kernel_translations,
            &self.counters.kernel_completeness_gates,
            &self.counters.kernel_validator_gates,
            &self.counters.kernel_policy_gates,
            &self.counters.kernel_requirement_gates,
            &self.counters.kernel_constraint_report_gates,
            &self.counters.kernel_set_parity_checks,
            &self.counters.kernel_repair_requests,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        self.active_runs.store(0, Ordering::Release);
        Ok(())
    }

    #[inline]
    fn add(counter: &AtomicU64, enabled: &AtomicBool) {
        if enabled.load(Ordering::Relaxed) {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_constraint_check(&self) {
        Self::add(&self.counters.constraint_checks, &self.enabled);
    }

    pub fn record_validation_check(&self) {
        Self::add(&self.counters.validation_checks, &self.enabled);
    }

    pub fn record_allocator_probe(&self) {
        Self::add(&self.counters.allocator_probes, &self.enabled);
    }

    pub fn record_fast_evaluator_request(&self) {
        Self::add(&self.counters.fast_evaluator_requests, &self.enabled);
    }

    pub fn record_full_evaluator_request(&self) {
        Self::add(&self.counters.full_evaluator_requests, &self.enabled);
    }

    pub fn record_rotation_evaluation(&self) {
        Self::add(&self.counters.rotation_evaluations, &self.enabled);
    }

    fn record_fold_request(&self) {
        Self::add(&self.counters.fold_requests, &self.enabled);
    }

    fn record_score_request(&self) {
        Self::add(&self.counters.score_requests, &self.enabled);
    }

    fn record_ledger_request(&self) {
        Self::add(&self.counters.ledger_requests, &self.enabled);
    }

    fn record_fold_hit(&self) {
        Self::add(&self.counters.fold_cache_hits, &self.enabled);
    }

    fn record_score_hit(&self) {
        Self::add(&self.counters.score_cache_hits, &self.enabled);
    }

    fn record_ledger_hit(&self) {
        Self::add(&self.counters.ledger_cache_hits, &self.enabled);
    }

    fn record_imported_roll_request(&self) {
        Self::add(&self.counters.imported_roll_requests, &self.enabled);
    }

    fn record_imported_roll_hit(&self) {
        Self::add(&self.counters.imported_roll_cache_hits, &self.enabled);
    }

    pub fn record_constraint_cache_hit(&self) {
        Self::add(&self.counters.constraint_cache_hits, &self.enabled);
    }

    pub fn record_policy_cache_hit(&self) {
        Self::add(&self.counters.policy_cache_hits, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_model_build(&self) {
        Self::add(&self.counters.kernel_model_builds, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_solve_request(&self) {
        Self::add(&self.counters.kernel_solve_requests, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_infeasible(&self) {
        Self::add(&self.counters.kernel_infeasible, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_limit(&self) {
        Self::add(&self.counters.kernel_limits, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_backend_failure(&self) {
        Self::add(&self.counters.kernel_backend_failures, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_translation(&self) {
        Self::add(&self.counters.kernel_translations, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_completeness_gate(&self) {
        Self::add(&self.counters.kernel_completeness_gates, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_validator_gate(&self) {
        Self::add(&self.counters.kernel_validator_gates, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_policy_gate(&self) {
        Self::add(&self.counters.kernel_policy_gates, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_requirement_gate(&self) {
        Self::add(&self.counters.kernel_requirement_gates, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_constraint_report_gate(&self) {
        Self::add(&self.counters.kernel_constraint_report_gates, &self.enabled);
    }

    #[inline]
    pub fn record_kernel_set_parity_check(&self) {
        Self::add(&self.counters.kernel_set_parity_checks, &self.enabled);
    }

    /// Record one restricted solver-backed repair request.
    #[inline]
    pub fn record_kernel_repair_request(&self) {
        Self::add(&self.counters.kernel_repair_requests, &self.enabled);
    }

    pub fn snapshot(&self) -> WorkSnapshot {
        let c = &self.counters;
        WorkSnapshot {
            constraint_checks: c.constraint_checks.load(Ordering::Relaxed),
            validation_checks: c.validation_checks.load(Ordering::Relaxed),
            allocator_probes: c.allocator_probes.load(Ordering::Relaxed),
            fast_evaluator_requests: c.fast_evaluator_requests.load(Ordering::Relaxed),
            full_evaluator_requests: c.full_evaluator_requests.load(Ordering::Relaxed),
            rotation_evaluations: c.rotation_evaluations.load(Ordering::Relaxed),
            fold_requests: c.fold_requests.load(Ordering::Relaxed),
            score_requests: c.score_requests.load(Ordering::Relaxed),
            ledger_requests: c.ledger_requests.load(Ordering::Relaxed),
            imported_roll_requests: c.imported_roll_requests.load(Ordering::Relaxed),
            fold_cache_hits: c.fold_cache_hits.load(Ordering::Relaxed),
            score_cache_hits: c.score_cache_hits.load(Ordering::Relaxed),
            ledger_cache_hits: c.ledger_cache_hits.load(Ordering::Relaxed),
            imported_roll_cache_hits: c.imported_roll_cache_hits.load(Ordering::Relaxed),
            constraint_cache_hits: c.constraint_cache_hits.load(Ordering::Relaxed),
            policy_cache_hits: c.policy_cache_hits.load(Ordering::Relaxed),
            kernel_model_builds: c.kernel_model_builds.load(Ordering::Relaxed),
            kernel_solve_requests: c.kernel_solve_requests.load(Ordering::Relaxed),
            kernel_infeasible: c.kernel_infeasible.load(Ordering::Relaxed),
            kernel_limits: c.kernel_limits.load(Ordering::Relaxed),
            kernel_backend_failures: c.kernel_backend_failures.load(Ordering::Relaxed),
            kernel_translations: c.kernel_translations.load(Ordering::Relaxed),
            kernel_completeness_gates: c.kernel_completeness_gates.load(Ordering::Relaxed),
            kernel_validator_gates: c.kernel_validator_gates.load(Ordering::Relaxed),
            kernel_policy_gates: c.kernel_policy_gates.load(Ordering::Relaxed),
            kernel_requirement_gates: c.kernel_requirement_gates.load(Ordering::Relaxed),
            kernel_constraint_report_gates: c
                .kernel_constraint_report_gates
                .load(Ordering::Relaxed),
            kernel_set_parity_checks: c.kernel_set_parity_checks.load(Ordering::Relaxed),
            kernel_repair_requests: c.kernel_repair_requests.load(Ordering::Relaxed),
        }
    }
}

impl CacheStats {
    pub fn total_hits(&self) -> u64 {
        self.fold_hits + self.score_hits + self.ledger_hits
    }

    pub fn total_requests(&self) -> u64 {
        self.fold_requests + self.score_requests + self.ledger_requests
    }
}

/// A stage of evaluator work measured by the optional M24 search telemetry.
/// The stages are intentionally separate because the static evaluator and
/// rotation evaluator do not share the same score path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingPhase {
    StaticFold,
    StaticScore,
    RotationFold,
    RotationScore,
    FastScore,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimingSnapshot {
    pub static_fold_ns: u64,
    pub static_fold_calls: u64,
    pub static_score_ns: u64,
    pub static_score_calls: u64,
    pub rotation_fold_ns: u64,
    pub rotation_fold_calls: u64,
    pub rotation_score_ns: u64,
    pub rotation_score_calls: u64,
    pub fast_score_ns: u64,
    pub fast_score_calls: u64,
}

impl TimingSnapshot {
    /// Categorized evaluator compute time between two action/run boundaries.
    /// Timing is diagnostic only, so counter wrap/reset is handled in the
    /// same fail-soft manner as [`WorkSnapshot::saturating_delta`].
    pub fn saturating_delta(self, earlier: Self) -> Self {
        Self {
            static_fold_ns: self.static_fold_ns.saturating_sub(earlier.static_fold_ns),
            static_fold_calls: self
                .static_fold_calls
                .saturating_sub(earlier.static_fold_calls),
            static_score_ns: self.static_score_ns.saturating_sub(earlier.static_score_ns),
            static_score_calls: self
                .static_score_calls
                .saturating_sub(earlier.static_score_calls),
            rotation_fold_ns: self
                .rotation_fold_ns
                .saturating_sub(earlier.rotation_fold_ns),
            rotation_fold_calls: self
                .rotation_fold_calls
                .saturating_sub(earlier.rotation_fold_calls),
            rotation_score_ns: self
                .rotation_score_ns
                .saturating_sub(earlier.rotation_score_ns),
            rotation_score_calls: self
                .rotation_score_calls
                .saturating_sub(earlier.rotation_score_calls),
            fast_score_ns: self.fast_score_ns.saturating_sub(earlier.fast_score_ns),
            fast_score_calls: self
                .fast_score_calls
                .saturating_sub(earlier.fast_score_calls),
        }
    }
}

#[derive(Default)]
struct TimingCounters {
    static_fold_ns: AtomicU64,
    static_fold_calls: AtomicU64,
    static_score_ns: AtomicU64,
    static_score_calls: AtomicU64,
    rotation_fold_ns: AtomicU64,
    rotation_fold_calls: AtomicU64,
    rotation_score_ns: AtomicU64,
    rotation_score_calls: AtomicU64,
    fast_score_ns: AtomicU64,
    fast_score_calls: AtomicU64,
}

/// RAII timing scope. It does no work when timing is disabled because the
/// cache returns `None` before constructing this guard.
pub struct TimingGuard {
    counters: Arc<TimingCounters>,
    phase: TimingPhase,
    started: Instant,
}

impl Drop for TimingGuard {
    fn drop(&mut self) {
        let nanos = self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let (duration, calls) = match self.phase {
            TimingPhase::StaticFold => (
                &self.counters.static_fold_ns,
                &self.counters.static_fold_calls,
            ),
            TimingPhase::StaticScore => (
                &self.counters.static_score_ns,
                &self.counters.static_score_calls,
            ),
            TimingPhase::RotationFold => (
                &self.counters.rotation_fold_ns,
                &self.counters.rotation_fold_calls,
            ),
            TimingPhase::RotationScore => (
                &self.counters.rotation_score_ns,
                &self.counters.rotation_score_calls,
            ),
            TimingPhase::FastScore => (
                &self.counters.fast_score_ns,
                &self.counters.fast_score_calls,
            ),
        };
        duration.fetch_add(nanos, Ordering::Relaxed);
        calls.fetch_add(1, Ordering::Relaxed);
    }
}

/// A bounded hash map with FIFO eviction: `order` tracks insertion order and
/// entries beyond `cap` evict the oldest keys. Shared behind one lock so the
/// order queue and the map stay consistent.
struct FifoMap<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    cap: usize,
}

impl<K: Clone + std::hash::Hash + Eq, V> FifoMap<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn get(&self, k: &K) -> Option<&V> {
        self.map.get(k)
    }

    /// Insert (or replace) and evict the oldest entry when over capacity.
    /// Returns true when an eviction happened (the caller counts it).
    fn insert(&mut self, k: K, v: V) -> bool {
        let inserted = self.map.insert(k.clone(), v).is_none();
        if inserted {
            self.order.push_back(k);
        }
        if self.order.len() > self.cap {
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
            true
        } else {
            false
        }
    }
}

/// Key of the whole-build evaluation cache.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FoldKey {
    /// Canonical full build hash.
    pub build: u64,
    /// Main skill path hash (0 = none).
    pub main_skill: u64,
    /// Target list fingerprint.
    pub target: u64,
    /// Character config fingerprint (level + attribute values + mastery).
    pub cfg: u64,
    /// Roll identity: roll mode + actual imported rolls.
    pub roll: u64,
    /// Semantics identity: evaluator semantic fingerprint + game-data
    /// fingerprint.
    pub semantics: u64,
}

/// The whole-build cache stores the results plus the exact build signature
/// and evaluation identity they were computed from (collision resolution).
struct FoldEntry {
    results: Arc<Vec<BuildResult>>,
    sig: Arc<BuildSig>,
    identity: EvalIdentity,
}

/// Key of the fast-path score cache.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ScoreKey {
    /// Canonical full build hash.
    pub build: u64,
    /// Combat-stats fingerprint.
    pub combat: u64,
    /// Target list fingerprint.
    pub target: u64,
    /// `include_set_conversions` flag of the DpsContext.
    pub flag: bool,
    /// score-path proc credit toggle (results differ by the closed-form
    /// credit when on).
    pub proc_credit: bool,
    /// Roll identity: roll mode + actual imported rolls.
    pub roll: u64,
    /// Semantics identity: evaluator semantic fingerprint + game-data
    /// fingerprint.
    pub semantics: u64,
}

/// Key of the damage-ledger cache.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LedgerKey {
    /// Canonical full build hash.
    pub build: u64,
    /// Main skill path hash.
    pub skill: u64,
    /// Target fingerprint.
    pub target: u64,
    /// `include_set_bonuses` flag.
    pub flag: bool,
    /// Character config fingerprint.
    pub cfg: u64,
    /// Roll identity: roll mode + actual imported rolls.
    pub roll: u64,
    /// Semantics identity: evaluator semantic fingerprint + game-data
    /// fingerprint.
    pub semantics: u64,
}

/// A fast-path score entry: the results plus the exact inputs they were
/// computed from. On a key match the caller's base/signature/combat/identity
/// are compared against these before the hit is served.
struct ScoreEntry {
    results: Arc<Vec<BuildResult>>,
    base: Arc<Vec<f32>>,
    sig: Arc<BuildSig>,
    combat: Arc<Vec<SparseStat>>,
    identity: EvalIdentity,
}

/// A ledger entry: the ledger plus the exact inputs it was built with.
struct LedgerEntry {
    ledger: Arc<DamageLedger>,
    sig: Arc<BuildSig>,
    combat: Arc<Vec<SparseStat>>,
    identity: EvalIdentity,
}

/// Exact-input key of the imported-roll reconstruction memo: every slot's
/// equipped base/prefix/suffix paths in canonical `SLOTS` order plus the
/// full seed table. Compared exactly (never hashed), so a hit is
/// definitionally the same reconstruction.
///
/// Merged per-slot rolled values, keyed by vocab index — the shape
/// [`crate::build::Evaluator::imported_slot_rolls`] carries.
pub type SlotRollValues = HashMap<Slot, HashMap<u16, f32>>;

type RollsMemoEntry = (ImportedRollsKey, Option<Arc<SlotRollValues>>);

#[derive(Clone)]
pub struct ImportedRollsKey {
    slots: Vec<EquippedPaths>,
    seeds: BTreeMap<String, SlotRollSeeds>,
}

#[derive(Clone)]
struct EquippedPaths {
    slot: Slot,
    base: Option<String>,
    prefix: Option<String>,
    suffix: Option<String>,
}

impl ImportedRollsKey {
    fn capture(
        gear_items: &HashMap<Slot, String>,
        prefix: &HashMap<Slot, String>,
        suffix: &HashMap<Slot, String>,
        seeds: &BTreeMap<String, SlotRollSeeds>,
    ) -> Self {
        Self {
            slots: SLOTS
                .iter()
                .map(|slot| EquippedPaths {
                    slot: *slot,
                    base: gear_items.get(slot).cloned(),
                    prefix: prefix.get(slot).cloned(),
                    suffix: suffix.get(slot).cloned(),
                })
                .collect(),
            seeds: seeds.clone(),
        }
    }

    fn matches(
        &self,
        gear_items: &HashMap<Slot, String>,
        prefix: &HashMap<Slot, String>,
        suffix: &HashMap<Slot, String>,
        seeds: &BTreeMap<String, SlotRollSeeds>,
    ) -> bool {
        self.seeds == *seeds
            && self.slots.iter().all(|paths| {
                paths.slot_is(
                    gear_items.get(&paths.slot),
                    prefix.get(&paths.slot),
                    suffix.get(&paths.slot),
                )
            })
    }
}

impl EquippedPaths {
    fn slot_is(
        &self,
        base: Option<&String>,
        prefix: Option<&String>,
        suffix: Option<&String>,
    ) -> bool {
        self.base.as_deref() == base.map(String::as_str)
            && self.prefix.as_deref() == prefix.map(String::as_str)
            && self.suffix.as_deref() == suffix.map(String::as_str)
    }
}

/// The evaluation cache of one [`crate::build::Evaluator`]. Defaults to
/// enabled with the search-sized capacities; `EvalCache::disabled` pins a
/// request-free cache for the exhaustive solver, whose candidates never
/// repeat (and whose per-candidate evals are too cheap to justify hashing).
pub struct EvalCache {
    enabled: bool,
    work: Arc<WorkMeter>,
    timing_enabled: AtomicBool,
    timing: Arc<TimingCounters>,
    /// score-path proc credit toggle: when false, the fast score path
    /// (`score_target_inner_prepared`) adds no closed-form trigger-stream
    /// credit and its scores are bit-identical to the pre-credit pipeline.
    /// Atomic because workers read it on every score call; set once at
    /// evaluator setup.
    proc_credit: AtomicBool,
    fold: RwLock<FifoMap<FoldKey, FoldEntry>>,
    score: RwLock<FifoMap<ScoreKey, ScoreEntry>>,
    ledger: RwLock<FifoMap<LedgerKey, LedgerEntry>>,
    rolls: RwLock<Option<RollsMemoEntry>>,
    counters: CacheCounters,
}

impl Default for EvalCache {
    fn default() -> Self {
        Self::new(4096, 8192, 2048)
    }
}

impl EvalCache {
    pub fn new(fold_cap: usize, score_cap: usize, ledger_cap: usize) -> Self {
        Self {
            enabled: true,
            work: Arc::new(WorkMeter::default()),
            timing_enabled: AtomicBool::new(false),
            timing: Arc::new(TimingCounters::default()),
            proc_credit: AtomicBool::new(true),
            fold: RwLock::new(FifoMap::new(fold_cap)),
            score: RwLock::new(FifoMap::new(score_cap)),
            ledger: RwLock::new(FifoMap::new(ledger_cap)),
            rolls: RwLock::new(None),
            counters: CacheCounters::default(),
        }
    }

    /// A cache that never stores anything and never counts: used by the
    /// exhaustive solver, whose candidates never repeat.
    pub fn disabled() -> Self {
        let mut c = Self::default();
        c.disable();
        c
    }

    pub fn disable(&mut self) {
        self.enabled = false;
        self.clear();
    }

    /// Drop every entry (counters are retained).
    pub fn clear(&mut self) {
        self.fold.write().unwrap().map.clear();
        self.fold.write().unwrap().order.clear();
        self.score.write().unwrap().map.clear();
        self.score.write().unwrap().order.clear();
        self.ledger.write().unwrap().map.clear();
        self.ledger.write().unwrap().order.clear();
        *self.rolls.write().unwrap() = None;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Return the shared raw work meter for this evaluator session.
    pub fn work_meter(&self) -> Arc<WorkMeter> {
        Arc::clone(&self.work)
    }

    /// Enable raw work accounting for search or an explicit measurement.
    pub fn enable_work_meter(&self) {
        self.work.enable();
    }

    /// Disable raw work accounting. This does not change cache behavior.
    pub fn disable_work_meter(&self) {
        self.work.disable();
    }

    /// Reset counters before a run. This fails while a search run is active.
    pub fn reset_work_meter(&self) -> Result<(), &'static str> {
        self.work.reset()
    }

    pub fn begin_work_run(&self) -> Result<WorkRunGuard, &'static str> {
        self.work.begin_run()
    }

    pub fn work_snapshot(&self) -> WorkSnapshot {
        self.work.snapshot()
    }

    #[inline]
    pub fn record_constraint_check(&self) {
        self.work.record_constraint_check();
    }

    #[inline]
    pub fn record_validation_check(&self) {
        self.work.record_validation_check();
    }

    #[inline]
    pub fn record_allocator_probe(&self) {
        self.work.record_allocator_probe();
    }

    #[inline]
    pub fn record_fast_evaluator_request(&self) {
        self.work.record_fast_evaluator_request();
    }

    #[inline]
    pub fn record_full_evaluator_request(&self) {
        self.work.record_full_evaluator_request();
    }

    /// Record a direct fold performed by a caller-owned evaluator path.
    /// Normal cache-backed folds record this internally; this hook is for
    /// exact specialist paths which fold into their own scratch buffer.
    #[inline]
    pub fn record_fold_request(&self) {
        self.work.record_fold_request();
    }

    /// Record a direct score performed by a caller-owned evaluator path.
    /// Normal cache-backed scores record this internally; this hook is for
    /// exact specialist paths which score an already-folded candidate.
    #[inline]
    pub fn record_score_request(&self) {
        self.work.record_score_request();
    }

    #[inline]
    pub fn record_rotation_evaluation(&self) {
        self.work.record_rotation_evaluation();
    }

    #[inline]
    pub fn record_constraint_cache_hit(&self) {
        self.work.record_constraint_cache_hit();
    }

    #[inline]
    pub fn record_policy_cache_hit(&self) {
        self.work.record_policy_cache_hit();
    }

    #[inline]
    pub fn record_kernel_translation(&self) {
        self.work.record_kernel_translation();
    }

    /// Enable optional evaluator stage timings. This is off by default so
    /// normal searches do not pay for timing instrumentation.
    pub fn enable_timing(&self) {
        self.timing_enabled.store(true, Ordering::Relaxed);
    }

    /// Disable optional evaluator stage timings.
    pub fn disable_timing(&self) {
        self.timing_enabled.store(false, Ordering::Relaxed);
    }

    /// Clear accumulated stage timings without changing cache entries or
    /// cache hit/request counters.
    pub fn reset_timing(&self) {
        for counter in [
            &self.timing.static_fold_ns,
            &self.timing.static_fold_calls,
            &self.timing.static_score_ns,
            &self.timing.static_score_calls,
            &self.timing.rotation_fold_ns,
            &self.timing.rotation_fold_calls,
            &self.timing.rotation_score_ns,
            &self.timing.rotation_score_calls,
            &self.timing.fast_score_ns,
            &self.timing.fast_score_calls,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
    }

    /// Begin an optional stage timing scope. A cache hit never enters the
    /// corresponding evaluator compute closure, so it never records compute
    /// time in these counters.
    pub fn timing_guard(&self, phase: TimingPhase) -> Option<TimingGuard> {
        self.timing_enabled
            .load(Ordering::Relaxed)
            .then(|| TimingGuard {
                counters: Arc::clone(&self.timing),
                phase,
                started: Instant::now(),
            })
    }

    pub fn timing_snapshot(&self) -> TimingSnapshot {
        TimingSnapshot {
            static_fold_ns: self.timing.static_fold_ns.load(Ordering::Relaxed),
            static_fold_calls: self.timing.static_fold_calls.load(Ordering::Relaxed),
            static_score_ns: self.timing.static_score_ns.load(Ordering::Relaxed),
            static_score_calls: self.timing.static_score_calls.load(Ordering::Relaxed),
            rotation_fold_ns: self.timing.rotation_fold_ns.load(Ordering::Relaxed),
            rotation_fold_calls: self.timing.rotation_fold_calls.load(Ordering::Relaxed),
            rotation_score_ns: self.timing.rotation_score_ns.load(Ordering::Relaxed),
            rotation_score_calls: self.timing.rotation_score_calls.load(Ordering::Relaxed),
            fast_score_ns: self.timing.fast_score_ns.load(Ordering::Relaxed),
            fast_score_calls: self.timing.fast_score_calls.load(Ordering::Relaxed),
        }
    }

    /// The score-path proc credit toggle (default ON).
    pub fn proc_credit_enabled(&self) -> bool {
        self.proc_credit.load(Ordering::Relaxed)
    }

    /// Set the score-path proc credit toggle. Call before any scoring
    /// happens; cached score results are keyed by the flag, so a mid-process
    /// switch only re-computes rather than serving stale rows.
    pub fn set_proc_credit_enabled(&self, on: bool) {
        self.proc_credit.store(on, Ordering::Relaxed);
    }

    pub fn stats(&self) -> CacheStats {
        let c = &self.counters;
        CacheStats {
            fold_requests: c.fold_requests.load(Ordering::Relaxed),
            fold_hits: c.fold_hits.load(Ordering::Relaxed),
            score_requests: c.score_requests.load(Ordering::Relaxed),
            score_hits: c.score_hits.load(Ordering::Relaxed),
            ledger_requests: c.ledger_requests.load(Ordering::Relaxed),
            ledger_hits: c.ledger_hits.load(Ordering::Relaxed),
            evictions: c.evictions.load(Ordering::Relaxed),
        }
    }

    /// Imported-roll reconstruction memo: the merged per-slot stat maps are
    /// pure in the equipped base/prefix/suffix paths and the seed table, but
    /// reconstruction scans every item-db pool per equipped slot, so a
    /// roll-mode session re-paid that scan on each of thousands of
    /// candidate evaluations. Single-entry: gear changes (ALNS moves) simply
    /// miss once and replace it. Verified exactly against the live maps
    /// (never a hash), so a hit is definitionally the same reconstruction.
    pub fn rolls_get_or(
        &self,
        gear_items: &HashMap<Slot, String>,
        prefix: &HashMap<Slot, String>,
        suffix: &HashMap<Slot, String>,
        seeds: &BTreeMap<String, SlotRollSeeds>,
        compute: impl FnOnce() -> Option<Arc<SlotRollValues>>,
    ) -> Option<Arc<SlotRollValues>> {
        if !self.enabled {
            return compute();
        }
        self.work.record_imported_roll_request();
        {
            let guard = self.rolls.read().unwrap();
            if let Some((key, value)) = guard.as_ref()
                && key.matches(gear_items, prefix, suffix, seeds)
            {
                self.work.record_imported_roll_hit();
                return value.clone();
            }
        }
        let value = compute();
        *self.rolls.write().unwrap() = Some((
            ImportedRollsKey::capture(gear_items, prefix, suffix, seeds),
            value.clone(),
        ));
        value
    }

    /// Whole-build evaluation memo: return the cached results when the same
    /// (build, main skill, target list, character config, evaluation
    /// identity) was evaluated before (exact signature and identity
    /// verified), else compute and store.
    pub fn fold_get_or(
        &self,
        key: &FoldKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
        compute: impl FnOnce() -> Arc<Vec<BuildResult>>,
    ) -> Arc<Vec<BuildResult>> {
        if !self.enabled {
            return compute();
        }
        self.counters.fold_requests.fetch_add(1, Ordering::Relaxed);
        self.work.record_fold_request();
        if let Some(hit) = self.fold_lookup(key, identity, sig) {
            self.counters.fold_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_fold_hit();
            return hit;
        }
        let results = compute();
        let mut fold = self.fold.write().unwrap();
        // Re-check under the write lock: another worker may have inserted
        // the same key between the read and the write.
        if let Some(hit) = self.fold_hit_locked(&fold, key, identity, sig) {
            drop(fold);
            self.counters.fold_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_fold_hit();
            return hit;
        }
        if fold.insert(
            key.clone(),
            FoldEntry {
                results: results.clone(),
                sig: Arc::new(clone_sig(sig)),
                identity: identity.clone(),
            },
        ) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        results
    }

    /// Fast-path score memo over a caller-pre-folded base. The key hashes
    /// the build + roll + semantics identity; the exact base, signature,
    /// combat stats, and evaluation identity are compared before a hit is
    /// served, so requests whose base is not a function of the build (the
    /// gear beam's per-slot scratch) or whose roll-dependent reads sit
    /// outside the base (the weapon pool, jittered leech) still miss
    /// correctly.
    pub fn score_get_or(
        &self,
        key: &ScoreKey,
        identity: &EvalIdentity,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
        compute: impl FnOnce() -> Arc<Vec<BuildResult>>,
    ) -> Arc<Vec<BuildResult>> {
        if !self.enabled {
            return compute();
        }
        self.counters.score_requests.fetch_add(1, Ordering::Relaxed);
        self.work.record_score_request();
        if let Some(hit) = self.score_lookup(key, identity, base, sig, combat) {
            self.counters.score_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_score_hit();
            return hit;
        }
        let results = compute();
        let mut score = self.score.write().unwrap();
        if let Some(hit) = self.score_hit_locked(&score, key, identity, base, sig, combat) {
            drop(score);
            self.counters.score_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_score_hit();
            return hit;
        }
        let entry = ScoreEntry {
            results: results.clone(),
            base: Arc::new(base.to_vec()),
            sig: Arc::new(clone_sig(sig)),
            combat: Arc::new(combat.to_vec()),
            identity: identity.clone(),
        };
        if score.insert(key.clone(), entry) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        results
    }

    /// Damage-ledger memo, exact-verified by the build signature, the
    /// combat stats, and the evaluation identity (the ledger consumes them
    /// when the caller passes them). The compute closure returns a `Result`:
    /// a failing ledger build is never stored.
    pub fn ledger_get_or(
        &self,
        key: &LedgerKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
        combat: &[SparseStat],
        compute: impl FnOnce() -> Result<Arc<DamageLedger>, String>,
    ) -> Result<Arc<DamageLedger>, String> {
        if !self.enabled {
            return compute();
        }
        self.counters
            .ledger_requests
            .fetch_add(1, Ordering::Relaxed);
        self.work.record_ledger_request();
        if let Some(hit) = self.ledger_lookup(key, identity, sig, combat) {
            self.counters.ledger_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_ledger_hit();
            return Ok(hit);
        }
        let results = compute()?;
        let mut ledger = self.ledger.write().unwrap();
        if let Some(hit) = self.ledger_hit_locked(&ledger, key, identity, sig, combat) {
            drop(ledger);
            self.counters.ledger_hits.fetch_add(1, Ordering::Relaxed);
            self.work.record_ledger_hit();
            return Ok(hit);
        }
        let entry = LedgerEntry {
            ledger: results.clone(),
            sig: Arc::new(clone_sig(sig)),
            combat: Arc::new(combat.to_vec()),
            identity: identity.clone(),
        };
        if ledger.insert(key.clone(), entry) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        Ok(results)
    }

    fn fold_lookup(
        &self,
        key: &FoldKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
    ) -> Option<Arc<Vec<BuildResult>>> {
        let fold = self.fold.read().unwrap();
        fold.get(key)
            .filter(|e| {
                identity.matches(&e.identity) && crate::hashes::signatures_equal(&e.sig, sig)
            })
            .map(|e| e.results.clone())
    }

    fn fold_hit_locked(
        &self,
        fold: &FifoMap<FoldKey, FoldEntry>,
        key: &FoldKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
    ) -> Option<Arc<Vec<BuildResult>>> {
        fold.get(key)
            .filter(|e| {
                identity.matches(&e.identity) && crate::hashes::signatures_equal(&e.sig, sig)
            })
            .map(|e| e.results.clone())
    }

    fn score_lookup(
        &self,
        key: &ScoreKey,
        identity: &EvalIdentity,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<Vec<BuildResult>>> {
        let score = self.score.read().unwrap();
        score
            .get(key)
            .filter(|e| {
                identity.matches(&e.identity)
                    && e.base.as_slice() == base
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.results.clone())
    }

    fn score_hit_locked(
        &self,
        score: &FifoMap<ScoreKey, ScoreEntry>,
        key: &ScoreKey,
        identity: &EvalIdentity,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<Vec<BuildResult>>> {
        score
            .get(key)
            .filter(|e| {
                identity.matches(&e.identity)
                    && e.base.as_slice() == base
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.results.clone())
    }

    fn ledger_lookup(
        &self,
        key: &LedgerKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<DamageLedger>> {
        let ledger = self.ledger.read().unwrap();
        ledger
            .get(key)
            .filter(|e| {
                identity.matches(&e.identity)
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.ledger.clone())
    }

    fn ledger_hit_locked(
        &self,
        ledger: &FifoMap<LedgerKey, LedgerEntry>,
        key: &LedgerKey,
        identity: &EvalIdentity,
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<DamageLedger>> {
        ledger
            .get(key)
            .filter(|e| {
                identity.matches(&e.identity)
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.ledger.clone())
    }
}

fn clone_sig(sig: &BuildSig) -> BuildSig {
    BuildSig {
        components: sig.components.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hashes::BuildSig;

    fn sig_of(v: &[u64]) -> BuildSig {
        BuildSig {
            components: v.to_vec(),
        }
    }

    #[test]
    fn work_meter_is_opt_in_and_cache_hits_reconcile() {
        let cache = EvalCache::new(16, 16, 16);
        let identity = EvalIdentity::default();
        let key = FoldKey {
            build: 1,
            main_skill: 0,
            target: 0,
            cfg: 0,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let sig = sig_of(&[1]);
        assert_eq!(cache.work_snapshot(), WorkSnapshot::default());

        cache.enable_work_meter();
        cache.fold_get_or(&key, &identity, &sig, || Arc::new(Vec::new()));
        cache.fold_get_or(&key, &identity, &sig, || Arc::new(Vec::new()));
        let work = cache.work_snapshot();
        let cache_stats = cache.stats();
        assert_eq!(work.fold_requests, 2);
        assert_eq!(work.fold_cache_hits, 1);
        assert_eq!(work.fold_requests, cache_stats.fold_requests);
        assert_eq!(work.fold_cache_hits, cache_stats.fold_hits);

        let gear = HashMap::new();
        let prefix = HashMap::new();
        let suffix = HashMap::new();
        let seeds = BTreeMap::new();
        cache.rolls_get_or(&gear, &prefix, &suffix, &seeds, || {
            Some(Arc::new(HashMap::new()))
        });
        cache.rolls_get_or(&gear, &prefix, &suffix, &seeds, || {
            Some(Arc::new(HashMap::new()))
        });
        let work = cache.work_snapshot();
        assert_eq!(work.imported_roll_requests, 2);
        assert_eq!(work.imported_roll_cache_hits, 1);
    }

    #[test]
    fn work_meter_reset_is_rejected_during_a_run() {
        let cache = EvalCache::default();
        let guard = cache.begin_work_run().expect("run starts idle");
        assert_eq!(
            cache.reset_work_meter(),
            Err("work meter reset is only valid before a run")
        );
        drop(guard);
        assert_eq!(cache.reset_work_meter(), Ok(()));
    }

    #[test]
    fn fold_cache_hits_repeat_requests_and_misses_on_changes() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let target = 7u64;
        let identity = EvalIdentity::default();
        let mk = |build: u64| FoldKey {
            build,
            main_skill: 0,
            target,
            cfg: 1,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        let k1 = mk(1);
        let s1 = sig_of(&[1, 2]);
        cache.fold_get_or(&k1, &identity, &s1, compute);
        cache.fold_get_or(&k1, &identity, &s1, compute);
        cache.fold_get_or(&k1, &identity, &s1, compute);
        assert_eq!(computed.get(), 1, "repeat requests hit");
        let k2 = mk(2);
        cache.fold_get_or(&k2, &identity, &s1, compute);
        assert_eq!(computed.get(), 2, "a different build misses");
        // A build hashing to the same key but with a different signature
        // must not be served the cached result.
        let s3 = sig_of(&[9, 9]);
        cache.fold_get_or(&k1, &identity, &s3, compute);
        assert_eq!(
            computed.get(),
            3,
            "signature mismatch resolves the collision"
        );
        let stats = cache.stats();
        assert_eq!(stats.fold_requests, 5);
        assert_eq!(stats.fold_hits, 2);
    }

    #[test]
    fn fold_cache_does_not_share_results_across_roll_identities() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let nominal = EvalIdentity::default();
        let imported = EvalIdentity {
            roll_mode: RollMode::Imported,
            imported_rolls: Arc::new(HashMap::from([(
                Slot::Ring1,
                HashMap::from([(7u16, 450.0f32)]),
            )])),
            data_fingerprint: 0,
        };
        let other_data = EvalIdentity {
            data_fingerprint: 9,
            ..EvalIdentity::default()
        };
        // Identical build hash + identical signature: only the identity
        // differs. Every request must recompute.
        let k = |identity: &EvalIdentity| FoldKey {
            build: 1,
            main_skill: 0,
            target: 0,
            cfg: 0,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let s = sig_of(&[1, 2, 3]);
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        cache.fold_get_or(&k(&nominal), &nominal, &s, compute);
        cache.fold_get_or(&k(&nominal), &nominal, &s, compute);
        assert_eq!(computed.get(), 1, "the identical request hits");
        // The same structural build under a different roll mode must not be
        // served the nominal result.
        cache.fold_get_or(&k(&imported), &imported, &s, compute);
        assert_eq!(
            computed.get(),
            2,
            "a different roll mode must not share the nominal result"
        );
        // The same roll mode with different imported rolls must miss too.
        let mut other_rolls = imported.clone();
        other_rolls.imported_rolls = Arc::new(HashMap::from([(
            Slot::Ring1,
            HashMap::from([(7u16, 300.0f32)]),
        )]));
        cache.fold_get_or(&k(&other_rolls), &other_rolls, &s, compute);
        assert_eq!(
            computed.get(),
            3,
            "different imported rolls must not share the result"
        );
        // A different game-data fingerprint must miss (future persistent
        // caches must never serve results computed over other data).
        cache.fold_get_or(&k(&other_data), &other_data, &s, compute);
        assert_eq!(
            computed.get(),
            4,
            "a different data fingerprint must not share the result"
        );
        let stats = cache.stats();
        assert_eq!(stats.fold_requests, 5);
        assert_eq!(stats.fold_hits, 1);
    }

    #[test]
    fn score_cache_verifies_the_base_exactly() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let base_a = vec![1.0f32, 2.0, 3.0];
        let base_b = vec![1.0f32, 2.0, 4.0];
        let sig = sig_of(&[1, 2, 3]);
        let identity = EvalIdentity::default();
        let key = |build: u64| ScoreKey {
            build,
            combat: 0,
            target: 0,
            flag: true,
            proc_credit: false,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        cache.score_get_or(&key(1), &identity, &base_a, &sig, &[], compute);
        // Same build + same base: hit.
        cache.score_get_or(&key(1), &identity, &base_a, &sig, &[], compute);
        assert_eq!(computed.get(), 1);
        // Same build + different base (the gear-beam trim case): the exact
        // base comparison must force a miss, not serve a stale result.
        cache.score_get_or(&key(1), &identity, &base_b, &sig, &[], compute);
        assert_eq!(
            computed.get(),
            2,
            "a different base for the same build misses"
        );
        // Same build + base but different combat stats: miss.
        cache.score_get_or(
            &key(1),
            &identity,
            &base_a,
            &sig,
            &[(0u16, 5.0f32)],
            compute,
        );
        assert_eq!(computed.get(), 3, "different combat stats miss");
        let stats = cache.stats();
        assert_eq!(stats.score_requests, 4);
        assert_eq!(stats.score_hits, 1);
    }

    #[test]
    fn score_cache_does_not_share_results_across_roll_identities() {
        // The score cache verifies the pre-folded base, but roll-dependent
        // reads live outside the base (the weapon pool, the jittered leech
        // terms). Identical base + build + combat with a different roll
        // identity must miss.
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let base = vec![1.0f32, 2.0, 3.0];
        let sig = sig_of(&[1, 2, 3]);
        let nominal = EvalIdentity::default();
        let imported = EvalIdentity {
            roll_mode: RollMode::Imported,
            imported_rolls: Arc::new(HashMap::from([(
                Slot::MainHand,
                HashMap::from([(3u16, 50.0f32)]),
            )])),
            data_fingerprint: 0,
        };
        let k = |identity: &EvalIdentity| ScoreKey {
            build: 1,
            combat: 0,
            target: 0,
            flag: true,
            proc_credit: false,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        cache.score_get_or(&k(&nominal), &nominal, &base, &sig, &[], compute);
        cache.score_get_or(&k(&imported), &imported, &base, &sig, &[], compute);
        assert_eq!(
            computed.get(),
            2,
            "the imported-roll request must not reuse the nominal result"
        );
        cache.score_get_or(&k(&nominal), &nominal, &base, &sig, &[], compute);
        assert_eq!(
            computed.get(),
            2,
            "the nominal request must still hit its own entry"
        );
        let stats = cache.stats();
        assert_eq!(stats.score_requests, 3);
        assert_eq!(stats.score_hits, 1);
    }

    #[test]
    fn disabled_cache_never_counts_and_never_stores() {
        let mut cache = EvalCache::default();
        cache.disable();
        let computed = std::cell::Cell::new(0u64);
        let identity = EvalIdentity::default();
        let k = FoldKey {
            build: 1,
            main_skill: 0,
            target: 0,
            cfg: 0,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let s = sig_of(&[]);
        for _ in 0..3 {
            cache.fold_get_or(&k, &identity, &s, || {
                computed.set(computed.get() + 1);
                Arc::new(Vec::new())
            });
        }
        assert_eq!(computed.get(), 3);
        let stats = cache.stats();
        assert_eq!(stats.fold_requests, 0);
        assert_eq!(stats.fold_hits, 0);
    }

    #[test]
    fn fifo_eviction_bounds_memory() {
        let cache = EvalCache::new(4, 4, 4);
        let identity = EvalIdentity::default();
        for i in 0..10u64 {
            let k = FoldKey {
                build: i,
                main_skill: 0,
                target: 0,
                cfg: 0,
                roll: identity.roll_key(),
                semantics: identity.semantics_key(),
            };
            let s = sig_of(&[i]);
            cache.fold_get_or(&k, &identity, &s, || Arc::new(Vec::new()));
        }
        let stats = cache.stats();
        assert!(stats.evictions > 0, "capacity must evict");
        assert_eq!(cache.fold.read().unwrap().map.len(), 4);
        // The oldest keys were evicted: re-requesting them recomputes.
        let old = FoldKey {
            build: 0,
            main_skill: 0,
            target: 0,
            cfg: 0,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let s_old = sig_of(&[0]);
        let computed = std::cell::Cell::new(0u64);
        cache.fold_get_or(&old, &identity, &s_old, || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        });
        assert_eq!(computed.get(), 1, "evicted key recomputes");
    }

    #[test]
    fn ledger_cache_round_trips() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let identity = EvalIdentity::default();
        let key = |build: u64| LedgerKey {
            build,
            skill: 3,
            target: 4,
            flag: true,
            cfg: 1,
            roll: identity.roll_key(),
            semantics: identity.semantics_key(),
        };
        let ledger = DamageLedger {
            lines: Vec::new(),
            hit: [0.0; gd_model::damage::N_TYPES],
            final_per_type: [0.0; gd_model::damage::N_TYPES],
            crit_mult: 1.0,
            rate: 1.0,
            dps: 42.0,
        };
        let s = sig_of(&[1]);
        let compute = || {
            computed.set(computed.get() + 1);
            Ok(Arc::new(ledger.clone()))
        };
        let a = cache.ledger_get_or(&key(1), &identity, &s, &[], compute);
        let b = cache.ledger_get_or(&key(1), &identity, &s, &[], compute);
        assert_eq!(computed.get(), 1);
        assert_eq!(a.unwrap().dps, b.unwrap().dps);
        let _ = cache.ledger_get_or(&key(2), &identity, &s, &[], compute);
        assert_eq!(computed.get(), 2, "a different build misses");
        // Same build but different combat stats: miss (the ledger consumes
        // them when the caller passes them).
        let _ = cache.ledger_get_or(&key(1), &identity, &s, &[(0u16, 1.0f32)], compute);
        assert_eq!(computed.get(), 3);
        // Same build + combat but a different roll identity: miss.
        let mut imported = identity.clone();
        imported.roll_mode = RollMode::Imported;
        let key_imported = LedgerKey {
            roll: imported.roll_key(),
            ..key(1)
        };
        let _ = cache.ledger_get_or(&key_imported, &imported, &s, &[], compute);
        assert_eq!(
            computed.get(),
            4,
            "the imported-roll request must not reuse the nominal ledger"
        );
        let stats = cache.stats();
        assert_eq!(stats.ledger_hits, 1);
        assert_eq!(stats.ledger_requests, 5);
    }

    #[test]
    fn evaluator_timing_is_opt_in_and_counts_computed_work() {
        let cache = EvalCache::default();
        {
            let _guard = cache.timing_guard(TimingPhase::StaticFold);
        }
        assert_eq!(cache.timing_snapshot(), TimingSnapshot::default());

        cache.enable_timing();
        {
            let _guard = cache.timing_guard(TimingPhase::StaticFold);
            std::thread::sleep(std::time::Duration::from_micros(10));
        }
        let snapshot = cache.timing_snapshot();
        assert_eq!(snapshot.static_fold_calls, 1);
        assert!(snapshot.static_fold_ns > 0);

        cache.reset_timing();
        assert_eq!(cache.timing_snapshot(), TimingSnapshot::default());
        cache.disable_timing();
        {
            let _guard = cache.timing_guard(TimingPhase::FastScore);
        }
        assert_eq!(cache.timing_snapshot(), TimingSnapshot::default());
    }

    #[test]
    fn timing_snapshot_delta_reconciles_action_boundaries() {
        let before = TimingSnapshot {
            static_fold_ns: 10,
            static_fold_calls: 2,
            fast_score_ns: 7,
            fast_score_calls: 1,
            ..Default::default()
        };
        let after = TimingSnapshot {
            static_fold_ns: 35,
            static_fold_calls: 5,
            fast_score_ns: 9,
            fast_score_calls: 3,
            ..Default::default()
        };
        let delta = after.saturating_delta(before);
        assert_eq!(delta.static_fold_ns, 25);
        assert_eq!(delta.static_fold_calls, 3);
        assert_eq!(delta.fast_score_ns, 2);
        assert_eq!(delta.fast_score_calls, 2);
        assert_eq!(before.saturating_delta(after), TimingSnapshot::default());
    }

    #[test]
    fn evaluator_timing_accumulates_across_workers() {
        let cache = Arc::new(EvalCache::default());
        cache.enable_timing();
        const WORKERS: usize = 8;
        std::thread::scope(|scope| {
            for _ in 0..WORKERS {
                let cache = Arc::clone(&cache);
                scope.spawn(move || {
                    let _guard = cache.timing_guard(TimingPhase::FastScore);
                    std::hint::spin_loop();
                });
            }
        });
        let snapshot = cache.timing_snapshot();
        assert_eq!(snapshot.fast_score_calls, WORKERS as u64);
        assert!(snapshot.fast_score_ns > 0);
    }
}
