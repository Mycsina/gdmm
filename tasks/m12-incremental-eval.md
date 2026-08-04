# M12 — Incremental evaluation, caching, contribution provenance

- **Phase**: 1
- **Status**: not started
- **Depends on**: M9 (harness measures evals/sec and cache hit rate)
- **Blocks**: M13 (ALNS cost model), B (ablation provenance)
- **Gate**: yes — before ALNS, so candidate evaluation is cheap and
  attributable

## Context

From the review (revised step 12): ALNS will generate many candidates
differing in a small section; rebuilding the entire stat vector and damage
model per candidate becomes the dominant cost. Add:

- canonical build hash
- subsystem hashes (skills, gear, devotion, attributes)
- cached folded stat vectors
- cached skill damage ledgers
- reversible source contributions
- dirty flags for affected calculations
- Zobrist-style hashes for transposition tables

Example from the review: changing boots must not force recomputation of
skill-tree legality, unaffected item skill modifiers, devotion affinity, or
base skill-rank arrays.

This milestone also enables explainability (B): every final statistic
retains its source provenance.

## Scope

1. **Hashes**: canonical `BuildId` (ordered fields), subsystem hashes
   (skills/gear/devotion/attributes), Zobrist-style incremental hash for
   layouts (devotion transposition table in M10, gear in M13).
2. **Caches** keyed by the hashes:
   - folded stat vector (build.rs output)
   - skill damage ledger (M4 structure) per skill-subsystem state
   - constraint report cache
3. **Dirty-flag evaluation**: a `BuildDelta` API — change boots →
   recompute only gear-dependent slices; skill/attribute/level sets
   unchanged branches short-circuit. Full rebuild remains the reference;
   incremental paths must agree bit-for-bit (or within tolerance) with the
   full path on random mutations (metamorphic test: eval(full) ==
   eval(delta-accumulated)).
4. **Provenance**: StatRefs entries already carry sources; extend so every
   folded stat line retains its source list and can render
   `why is fire% 214%` answers (the B milestone consumes this).
5. Wire the M9 harness metrics: evals/sec and cache hit rate across the
   benchmark instances; report before/after.

## Non-goals

- No ALNS (M13).
- No user-facing ablation reports (B).
- No objective changes (M15).

## Read first

- `crates/gd-model/src/build.rs` (fold, StatRefs, ledger),
  `search.rs` (evaluation hot path), `devotions.rs` (layout state),
  `quality.rs` (constraint evaluation)
- `ROADMAP.md` milestone 12; `SYSTEM.md` §7 (search), §9 (metamorphic list)
- M9 harness output (baseline evals/sec)

## Acceptance criteria

- Metamorphic test: random single-slot mutations evaluated incrementally
  equal full-path evaluation (within f32 tolerance), 1000 iterations.
- Cache hit rate > 0 and evals/sec improved vs M9 baseline on the
  restricted instances (paste both numbers).
- Changing boots does not recompute skill legality / devotion affinity /
  base skill-rank arrays (observable via a debug counter or the dirty
  flags test).
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- bench restricted-one-mastery --seconds 10
# cache hit rate and evals/sec present and improved
cargo clippy --release
```

## Report back

Cache architecture (key scheme), the metamorphic test results, before/after
evals/sec + hit rate table, and an `OPTIMIZER_PROGRESS.md` entry
(performance semantics; equivalence guaranteed by the metamorphic test).
