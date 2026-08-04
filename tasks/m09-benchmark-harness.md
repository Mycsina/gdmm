# M9 — Search benchmark harness + exact small-instance solver

- **Phase**: 1
- **Status**: not started
- **Depends on**: M8 (the allocator is the first subject)
- **Blocks**: M12, M13, M14, A, B
- **Gate**: yes — without known optima, ALNS "may feel better while merely
  producing different builds"

## Context

From the review (revised step 9, third immediate change): restricted
instances and metamorphic tests exist as validation ideas but must become
an explicit roadmap gate with known optima. For small fixtures, use
exhaustive enumeration or CP-SAT to establish the optimum, then measure
every search implementation against:

- best objective at 1s / 10s / 60s
- optimality gap where known
- feasible-solution time
- feasibility rate
- variance over 30 seeds
- number of unique nondominated solutions
- evaluations per second
- cache hit rate

CP-SAT remains optional (M14); the harness itself may use brute-force
enumeration for the small instances.

## Scope

1. **Instance library** (fixtures):
   - Restricted: one mastery, ten skills, no gear; four slots × 20
     candidates; one devotion region; no procs/conversion; then add
     interactions one at a time.
   - Archetype-derived: the M5 fixture specs at reduced scale (so optima
     are computable).
   - One full-scale instance for time-quality curves only (no known
     optimum).
2. **Exhaustive solver** for the restricted instances (the instance
   generator guarantees enumeration feasibility: small enough state space).
   Store optima + runtime in a fixture table.
3. **Harness CLI** (`gdmm bench <instance> --seconds 1/10/60`): runs the
   current search pipeline, records all metrics above, prints a table; a
   `--seed-count 30` mode emits variance stats.
4. **Regression guard**: a test that pins best-objective-at-60s per
   instance (floor, not exact — tight enough to catch regressions, loose
   enough to not flake across machines). Cache hit rate counts anything the
   M12 layer adds later.
5. Wire harness into CI-able form: `cargo test --release --bench` or a
   plain test with generous timeout.

## Non-goals

- No new search algorithms (M13).
- No caching implementation (M12) — only the metrics for it.
- No CP-SAT (M14).
- No objective changes (M15).

## Read first

- `crates/gd-model/src/search.rs` (pipeline, restart structure, beams),
  `ROADMAP.md` milestone 9, `SYSTEM.md` §7, §9 (validation list)
- M5 fixture specs (reduced versions), M8 allocator

## Acceptance criteria

- Harness runs all restricted instances at 1/10/60 s and prints all eight
  metrics; optima table exists for each restricted instance.
- 30-seed variance printed and stable within tolerance across two runs.
- Regression test pins the 60 s floors; full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- bench restricted-one-mastery --seconds 10
cargo run --release -- bench --all --seconds 60 --seed-count 30
cargo clippy --release
```

## Report back

The full benchmark table (paste), the optima found by enumeration, any
instance where the current search cannot reach the optimum (gap %), and an
`OPTIMIZER_PROGRESS.md` entry (benchmark baseline established — the table
becomes the contract M13 must beat).
