# M21d — Oracle usefulness instrumentation

- **Track**: A (autonomous measurement)
- **Status**: not started
- **Depends on**: M14 (oracle), M13 (ALNS stats), M21b instances
- **Blocks**: the go/no-go decision on widening the oracle

## Context

M14's two open items: (1) leftover-point placement samples three variants
before the exact attribute allocator refines; (2) trap detection excludes
skill-/devotion-granted attributes and can over-report traps (exact
candidate checks still protect correctness). The review: treat these as
instrumentation work, not correctness blockers. Measure first on real data,
then decide — no OR-Tools expansion without evidence.

## Scope

1. **Real-data counters** in the ALNS/oracle path (extend M14's trap
   counters): oracle trigger count; true traps; false-positive traps;
   closed traps; accepted oracle proposals; objective gain from accepted
   proposals; total runtime share. Per instance and aggregated.
2. **Decision table** (from the review), implemented as a report, not
   auto-tuning:
   - many false triggers, little time → leave alone
   - many false triggers, meaningful time → include skill/devotion
     attributes in trap detection
   - rare useful closures → reduce invocation frequency
   - frequent high-value closures → widen the frontier
   - no real-data closures across long runs → keep for correctness
     fixtures, heavily down-weight in production
3. **Measurement run**: the 8 M21b instances (or the subset that M21b's
   staged execution makes available), 60s × 10 seeds, reporting the
   counters + the resulting recommendation from the table.
4. **Leftover-point placement**: measure how often the 3-variant sample
   differs from the exact allocator's refinement (agree-rate) — if the
   refinement always wins, the sample is harmless; report the rate.

## Acceptance

- Counters wired into SearchOutcome/BenchReport and printed per run.
- A recommendation per the decision table, with the numbers behind it.
- Leftover-point agree-rate measured and reported.
- No evaluator/search semantic changes unless the measurement shows a
  clear defect (then fix with discipline and document).
- Full suite green.

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- study grenado-real --budgets 60 --seeds 10 --report-oracle
# counter block prints per seed + aggregate
```

## Report back

Files touched; the counter table (paste); the decision-table recommendation;
leftover-point agree-rate; any defects found; OPTIMIZER_PROGRESS.md entry.
