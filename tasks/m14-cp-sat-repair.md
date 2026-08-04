# M14 — Optional CP-SAT repair oracle

- **Phase**: 2
- **Status**: not started
- **Depends on**: M9 (failure measurement), M13 (identify where beams fail)
- **Blocks**: nothing (optional; do not start until beams demonstrably fail
  at the listed repair classes)
- **Gate**: no — explicitly optional. Progression: (1) ALNS repair with
  existing beams; (2) measure failures and bottlenecks; (3) add CP-SAT only
  for repairs where the beam repeatedly fails.

## Context

From the review: keep CP-SAT optional. It suits discrete feasibility and
integer linear surrogates but cannot directly represent the exact nonlinear
DPS model (ref [5]). Candidate repair classes it would target:
resistance completion, slot compatibility, set counts, requirements, skill
budgets, component/augment legality.

## Scope

1. Measure (from M13 logs) which repair classes fail repeatedly — output a
   failure table per repair class. If none fail at meaningful rates, this
   milestone is "measured, not needed" and stops there (record the
   measurement as the deliverable).
2. Only for demonstrated bottlenecks: an integer linear surrogate of the
   repair subproblem (variables = candidate items/affixes/skills;
   constraints = the class's legality; objective = linearized DPS proxy or
   constraint completion), solved via an OR-Tools CP-SAT binary or a
   maintained exact solver dependency (check the repo's dependency
   conventions first — nothing heavyweight without justification).
3. Integration: the ALNS repair operator consults the oracle; the exact
   evaluator re-scores the oracle's completions (oracle result is a
   candidate, never a verdict).
4. Guard: oracle-candidate builds must pass the full validator.

## Non-goals

- No general MILP/NLP solver for the DPS objective.
- No CP-SAT if the failure table does not justify it.
- No changes to the evaluator.

## Read first

- `ROADMAP.md` milestone 14 + ref [5]; `SYSTEM.md` §7
- M13 per-operator failure logs; M9 harness

## Acceptance criteria

- Failure table produced; either (a) "no bottleneck: milestone closed with
  measurement", or (b) CP-SAT repairs the demonstrated class with 100%
  validator pass on its candidates and measurable repair-success
  improvement vs the beam-only operator.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- bench --all --seconds 60 --search-mode alns \
  --report-failures
cargo clippy --release
```

## Report back

The failure table (or the "not needed" verdict with evidence), the oracle
integration if built, and an `OPTIMIZER_PROGRESS.md` entry.
