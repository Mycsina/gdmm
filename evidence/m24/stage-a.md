# M24 Stage A: search telemetry

Status: complete. This stage adds opt-in diagnostics only. It does not change
candidate ordering, acceptance, or evaluator results. Stage B is not included.

## Gates

- `cargo fmt --check`: pass.
- `cargo test -p gd-search telemetry_preserves_alns_behavior_identity -- --nocapture`: pass.
- `cargo test -p gd-cli funnel::tests -- --nocapture`: 10 pass.
- `cargo check --workspace --all-targets`: pass.
- The final-tree benchmark captures below all reached the known optimum at the
  1 s and 10 s points, with 100% feasible runs and one archive result.

## Exact benchmark commands

Each command used one seed, one search worker, ALNS mode, and the 1 s/10 s
time-quality curve. Commands ran sequentially.

- `cargo run --release -q -- dev bench archetype-aar --seconds 10 --seed-count 1 --threads 1 --search-mode alns --telemetry`
  - Optimum 2021.79; 4,434,689 evaluations; 4,542,683 cache hits; 79,806
    iterations; 5 restarts; 1 s throughput 369,559 evaluations/s.
  - Raw command: `aar-static.command.txt`; raw output: `aar-static.stdout.log`.
- `cargo run --release -q -- dev bench archetype-aar --seconds 10 --seed-count 1 --threads 1 --search-mode alns --telemetry --rotation`
  - Optimum 2021.79; 3,349,433 evaluations; 3,285,411 cache hits; 60,328
    iterations; 4 restarts; 1 s throughput 292,710 evaluations/s.
  - At 10 s, rotation compute recorded 0.40 s across 319,856 rotation folds
    and 0.90 s across 133,820 rotation scores.
  - Raw command: `aar-rotation.command.txt`; raw output: `aar-rotation.stdout.log`.
- `cargo run --release -q -- dev bench archetype-pet --seconds 10 --seed-count 1 --threads 1 --search-mode alns --telemetry`
  - Optimum 960.00; 5,591,234 evaluations; 5,725,803 cache hits; 99,469
    iterations; 6 restarts; 1 s throughput 439,801 evaluations/s.
  - Raw command: `pet.command.txt`; raw output: `pet.stdout.log`.
- `cargo run --release -q -- dev bench restricted-r7-conversion --seconds 10 --seed-count 1 --threads 1 --search-mode alns --telemetry`
  - Optimum 353.81; 2,350,227 evaluations; 3,830,414 cache hits; 11,334
    iterations; 2 restarts; 1 s throughput 140,891 evaluations/s.
  - At 10 s, the gear repair dominated the measured search work: 2,188,372
    gear-beam evaluations and 3.26 s of uncached fast-score compute.
  - Raw command: `r7.command.txt`; raw output: `r7.stdout.log`.

## Fixed 32-cell discovery cohort

The cohort is the first 32 entries (indices 0 through 31) from the M23
checkpoint `evidence/m23/discovery-v5/discovered-skeletons.json`. It is fixed
by the explicit `--limit` list in `discovery-32.command.txt`. The run used
1,000/2,000/4,000 evaluation budgets for stages 1/3/4, 8 survivors, 4
finalists, a 1-second cell wall cap, and telemetry.

All 32 stage-1 cells produced no restart-final within the 1-second initializer
cap. Stage 1 used 82 full evaluator requests in total; zero cells recorded a
first feasible initializer build. The dominant whole-search pre-evaluation
rejections were `skill_rank_cap` (15,984), `skill_point_budget` (7,154), and
`skill_exclusive_conflict` (3,176). The result is an initializer-completion
bottleneck, not evidence that the archive rejected feasible builds.

Raw command/output: `discovery-32.command.txt` and `discovery-32.stdout.log`.
Per-cell checkpoints and telemetry are under `discovery-32/`; the summary is
`discovery-32/funnel.md`. Every checkpoint carries `telemetry_schema: 1`.

## Telemetry definitions

- Evaluator timing is uncached compute only. Cache hits do not enter a timing
  scope. Static fold and static score are separate. Rotation score includes
  the rotation fold and scheduler work; the separate rotation-fold value is
  shown for attribution, not added again.
- `fast-score` is uncached fast evaluator score compute. Mutation,
  legality/repair, hashing, and archive values are wall-time boundaries.
- `top-reject` is a whole-search counter. Initializer pool and phase counters
  identify initializer work separately.
- Restart-final gate totals are reported as constraint, validator, and policy
  counts. Archive wall time excludes frontier projection work.
- Front-improvement telemetry covers search archive insertions only. Improve
  and other product workflows are outside this Stage A profiling scope.

