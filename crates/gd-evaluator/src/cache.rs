//! Search-side evaluation caches (M12): folded stat vectors, fast-path
//! scores, damage ledgers, and constraint reports, keyed by the canonical
//! hashes of `crate::hashes`.
//!
//! Three memo caches live here, all keyed by deterministic 64-bit hashes
//! with **exact-input verification on match** (the M10 transposition-table
//! pattern: a hash collision can only cost a missed reuse, never a wrong
//! result):
//!
//! - **fold cache**: whole-build evaluations (`Evaluator::evaluate_targets`)
//!   keyed by the canonical full build hash + main skill + target list. On
//!   hit, the entire stat fold and per-target DPS pipeline are skipped.
//!   Collisions are resolved by comparing the canonical build signatures.
//! - **score cache**: fast-path scores (`score_target*` over a
//!   caller-pre-folded base) keyed by the build hash. The caller's base is
//!   stored in the entry and compared exactly on match, so callers whose
//!   base is *not* a function of the build (the gear beam's per-slot
//!   scratch, whose skill-rank adjustments differ between the scan and the
//!   trim) are handled correctly: a same-build/different-base request
//!   verifies against the stored base and misses.
//! - **ledger cache**: full damage ledgers (M4) keyed by the build hash +
//!   main skill + target + set-conversion flag, exact-verified by the build
//!   signature and the combat stats.
//!
//! Each cache is bounded (`cap` entries) with FIFO eviction: the search's
//! repeat evaluations happen within a few thousand requests of each other
//! (the allocator re-ranks the move it just applied; the devotion growing
//! beam evaluates each candidate twice), so a small window retains them all.
//!
//! The counters are atomic: the cache lives inside [`crate::build::Evaluator`]
//! and is shared by every rayon worker of a search. Requests count every
//! lookup; hits are the subset served without recomputation. The M9 harness
//! reads them as `SearchOutcome::cache_hits`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::build::BuildResult;
use crate::hashes::BuildSig;
use crate::ledger::DamageLedger;
use gd_model::vocab::SparseStat;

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

impl CacheStats {
    pub fn total_hits(&self) -> u64 {
        self.fold_hits + self.score_hits + self.ledger_hits
    }

    pub fn total_requests(&self) -> u64 {
        self.fold_requests + self.score_requests + self.ledger_requests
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
}

/// The whole-build cache stores the results plus the exact build signature
/// they were computed from (collision resolution).
struct FoldEntry {
    results: Arc<Vec<BuildResult>>,
    sig: Arc<BuildSig>,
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
}

/// A fast-path score entry: the results plus the exact inputs they were
/// computed from. On a key match the caller's base/signature/combat are
/// compared against these before the hit is served.
struct ScoreEntry {
    results: Arc<Vec<BuildResult>>,
    base: Arc<Vec<f32>>,
    sig: Arc<BuildSig>,
    combat: Arc<Vec<SparseStat>>,
}

/// A ledger entry: the ledger plus the exact inputs it was built with.
struct LedgerEntry {
    ledger: Arc<DamageLedger>,
    sig: Arc<BuildSig>,
    combat: Arc<Vec<SparseStat>>,
}

/// The evaluation cache of one [`crate::build::Evaluator`]. Defaults to
/// enabled with the search-sized capacities; `EvalCache::disabled()` pins a
/// request-free cache for the exhaustive solver, whose candidates never
/// repeat (and whose per-candidate evals are too cheap to justify hashing).
pub struct EvalCache {
    enabled: bool,
    fold: RwLock<FifoMap<FoldKey, FoldEntry>>,
    score: RwLock<FifoMap<ScoreKey, ScoreEntry>>,
    ledger: RwLock<FifoMap<LedgerKey, LedgerEntry>>,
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
            fold: RwLock::new(FifoMap::new(fold_cap)),
            score: RwLock::new(FifoMap::new(score_cap)),
            ledger: RwLock::new(FifoMap::new(ledger_cap)),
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
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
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

    /// Whole-build evaluation memo: return the cached results when the same
    /// (build, main skill, target list, character config) was evaluated
    /// before (exact signature verified), else compute and store.
    pub fn fold_get_or(
        &self,
        key: &FoldKey,
        sig: &BuildSig,
        compute: impl FnOnce() -> Arc<Vec<BuildResult>>,
    ) -> Arc<Vec<BuildResult>> {
        if !self.enabled {
            return compute();
        }
        self.counters.fold_requests.fetch_add(1, Ordering::Relaxed);
        if let Some(hit) = self.fold_lookup(key, sig) {
            self.counters.fold_hits.fetch_add(1, Ordering::Relaxed);
            return hit;
        }
        let results = compute();
        let mut fold = self.fold.write().unwrap();
        // Re-check under the write lock: another worker may have inserted
        // the same key between the read and the write.
        if let Some(hit) = self.fold_hit_locked(&fold, key, sig) {
            drop(fold);
            self.counters.fold_hits.fetch_add(1, Ordering::Relaxed);
            return hit;
        }
        if fold.insert(
            key.clone(),
            FoldEntry {
                results: results.clone(),
                sig: Arc::new(clone_sig(sig)),
            },
        ) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        results
    }

    /// Fast-path score memo over a caller-pre-folded base. The key hashes
    /// the build only; the exact base, signature, and combat stats are
    /// compared before a hit is served, so requests whose base is not a
    /// function of the build (the gear beam's per-slot scratch) still miss
    /// correctly.
    pub fn score_get_or(
        &self,
        key: &ScoreKey,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
        compute: impl FnOnce() -> Arc<Vec<BuildResult>>,
    ) -> Arc<Vec<BuildResult>> {
        if !self.enabled {
            return compute();
        }
        self.counters.score_requests.fetch_add(1, Ordering::Relaxed);
        if let Some(hit) = self.score_lookup(key, base, sig, combat) {
            self.counters.score_hits.fetch_add(1, Ordering::Relaxed);
            return hit;
        }
        let results = compute();
        let mut score = self.score.write().unwrap();
        if let Some(hit) = self.score_hit_locked(&score, key, base, sig, combat) {
            drop(score);
            self.counters.score_hits.fetch_add(1, Ordering::Relaxed);
            return hit;
        }
        let entry = ScoreEntry {
            results: results.clone(),
            base: Arc::new(base.to_vec()),
            sig: Arc::new(clone_sig(sig)),
            combat: Arc::new(combat.to_vec()),
        };
        if score.insert(key.clone(), entry) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        results
    }

    /// Damage-ledger memo, exact-verified by the build signature and the
    /// combat stats (the ledger consumes them when the caller passes them).
    /// The compute closure returns a `Result`: a failing ledger build is
    /// never stored.
    pub fn ledger_get_or(
        &self,
        key: &LedgerKey,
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
        if let Some(hit) = self.ledger_lookup(key, sig, combat) {
            self.counters.ledger_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(hit);
        }
        let results = compute()?;
        let mut ledger = self.ledger.write().unwrap();
        if let Some(hit) = self.ledger_hit_locked(&ledger, key, sig, combat) {
            drop(ledger);
            self.counters.ledger_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(hit);
        }
        let entry = LedgerEntry {
            ledger: results.clone(),
            sig: Arc::new(clone_sig(sig)),
            combat: Arc::new(combat.to_vec()),
        };
        if ledger.insert(key.clone(), entry) {
            self.counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
        Ok(results)
    }

    fn fold_lookup(&self, key: &FoldKey, sig: &BuildSig) -> Option<Arc<Vec<BuildResult>>> {
        let fold = self.fold.read().unwrap();
        fold.get(key)
            .filter(|e| crate::hashes::signatures_equal(&e.sig, sig))
            .map(|e| e.results.clone())
    }

    fn fold_hit_locked(
        &self,
        fold: &FifoMap<FoldKey, FoldEntry>,
        key: &FoldKey,
        sig: &BuildSig,
    ) -> Option<Arc<Vec<BuildResult>>> {
        fold.get(key)
            .filter(|e| crate::hashes::signatures_equal(&e.sig, sig))
            .map(|e| e.results.clone())
    }

    fn score_lookup(
        &self,
        key: &ScoreKey,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<Vec<BuildResult>>> {
        let score = self.score.read().unwrap();
        score
            .get(key)
            .filter(|e| {
                e.base.as_slice() == base
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.results.clone())
    }

    fn score_hit_locked(
        &self,
        score: &FifoMap<ScoreKey, ScoreEntry>,
        key: &ScoreKey,
        base: &[f32],
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<Vec<BuildResult>>> {
        score
            .get(key)
            .filter(|e| {
                e.base.as_slice() == base
                    && crate::hashes::signatures_equal(&e.sig, sig)
                    && e.combat.as_slice() == combat
            })
            .map(|e| e.results.clone())
    }

    fn ledger_lookup(
        &self,
        key: &LedgerKey,
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<DamageLedger>> {
        let ledger = self.ledger.read().unwrap();
        ledger
            .get(key)
            .filter(|e| {
                crate::hashes::signatures_equal(&e.sig, sig) && e.combat.as_slice() == combat
            })
            .map(|e| e.ledger.clone())
    }

    fn ledger_hit_locked(
        &self,
        ledger: &FifoMap<LedgerKey, LedgerEntry>,
        key: &LedgerKey,
        sig: &BuildSig,
        combat: &[SparseStat],
    ) -> Option<Arc<DamageLedger>> {
        ledger
            .get(key)
            .filter(|e| {
                crate::hashes::signatures_equal(&e.sig, sig) && e.combat.as_slice() == combat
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
    fn fold_cache_hits_repeat_requests_and_misses_on_changes() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let target = 7u64;
        let mk = |build: u64| FoldKey {
            build,
            main_skill: 0,
            target,
            cfg: 1,
        };
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        let k1 = mk(1);
        let s1 = sig_of(&[1, 2]);
        cache.fold_get_or(&k1, &s1, compute);
        cache.fold_get_or(&k1, &s1, compute);
        cache.fold_get_or(&k1, &s1, compute);
        assert_eq!(computed.get(), 1, "repeat requests hit");
        let k2 = mk(2);
        cache.fold_get_or(&k2, &s1, compute);
        assert_eq!(computed.get(), 2, "a different build misses");
        // A build hashing to the same key but with a different signature
        // must not be served the cached result.
        let s3 = sig_of(&[9, 9]);
        cache.fold_get_or(&k1, &s3, compute);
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
    fn score_cache_verifies_the_base_exactly() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let base_a = vec![1.0f32, 2.0, 3.0];
        let base_b = vec![1.0f32, 2.0, 4.0];
        let sig = sig_of(&[1, 2, 3]);
        let key = |build: u64| ScoreKey {
            build,
            combat: 0,
            target: 0,
            flag: true,
        };
        let compute = || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        };
        cache.score_get_or(&key(1), &base_a, &sig, &[], compute);
        // Same build + same base: hit.
        cache.score_get_or(&key(1), &base_a, &sig, &[], compute);
        assert_eq!(computed.get(), 1);
        // Same build + different base (the gear-beam trim case): the exact
        // base comparison must force a miss, not serve a stale result.
        cache.score_get_or(&key(1), &base_b, &sig, &[], compute);
        assert_eq!(
            computed.get(),
            2,
            "a different base for the same build misses"
        );
        // Same build + base but different combat stats: miss.
        cache.score_get_or(&key(1), &base_a, &sig, &[(0u16, 5.0f32)], compute);
        assert_eq!(computed.get(), 3, "different combat stats miss");
        let stats = cache.stats();
        assert_eq!(stats.score_requests, 4);
        assert_eq!(stats.score_hits, 1);
    }

    #[test]
    fn disabled_cache_never_counts_and_never_stores() {
        let mut cache = EvalCache::default();
        cache.disable();
        let computed = std::cell::Cell::new(0u64);
        let k = FoldKey {
            build: 1,
            main_skill: 0,
            target: 0,
            cfg: 0,
        };
        let s = sig_of(&[]);
        for _ in 0..3 {
            cache.fold_get_or(&k, &s, || {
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
        for i in 0..10u64 {
            let k = FoldKey {
                build: i,
                main_skill: 0,
                target: 0,
                cfg: 0,
            };
            let s = sig_of(&[i]);
            cache.fold_get_or(&k, &s, || Arc::new(Vec::new()));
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
        };
        let s_old = sig_of(&[0]);
        let computed = std::cell::Cell::new(0u64);
        cache.fold_get_or(&old, &s_old, || {
            computed.set(computed.get() + 1);
            Arc::new(Vec::new())
        });
        assert_eq!(computed.get(), 1, "evicted key recomputes");
    }

    #[test]
    fn ledger_cache_round_trips() {
        let cache = EvalCache::new(16, 16, 16);
        let computed = std::cell::Cell::new(0u64);
        let key = |build: u64| LedgerKey {
            build,
            skill: 3,
            target: 4,
            flag: true,
            cfg: 1,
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
        let a = cache.ledger_get_or(&key(1), &s, &[], compute);
        let b = cache.ledger_get_or(&key(1), &s, &[], compute);
        assert_eq!(computed.get(), 1);
        assert_eq!(a.unwrap().dps, b.unwrap().dps);
        let _ = cache.ledger_get_or(&key(2), &s, &[], compute);
        assert_eq!(computed.get(), 2, "a different build misses");
        // Same build but different combat stats: miss (the ledger consumes
        // them when the caller passes them).
        let _ = cache.ledger_get_or(&key(1), &s, &[(0u16, 1.0f32)], compute);
        assert_eq!(computed.get(), 3);
        let stats = cache.stats();
        assert_eq!(stats.ledger_hits, 1);
        assert_eq!(stats.ledger_requests, 4);
    }
}
