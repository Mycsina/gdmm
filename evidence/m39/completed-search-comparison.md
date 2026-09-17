# Completed restricted search comparison

Status: DO_NOT_MERGE on current performance evidence. No meaningful search gain is established.

## Measurement correction

The previous budget-8 harness compared different counters and stopped before printing results.
This report supersedes that measurement blocker, not its preserved logs.
Both binaries return successfully with engine counter 10 and outcome counter 3,038 at requested budget 8.
Telemetry on and off produce the same counters. Neither version executes an ALNS iteration at that budget.
The original telemetry test passes: 1 passed, 349 filtered out, in both prior release runs and two subsequent candidate debug runs.
No constructor or telemetry regression was observed.

The revised evidence-only example prints counters and results without asserting that the outcome counter equals the requested limit.
The unchanged fixture uses requested budget 128 to reach actual search. This is not a hard-budget compliance claim.
No production budget, fixture, lock, evaluator, or confidence behavior changed.

## Method

Baseline source: `98cff42`. Candidate production difference: `b1fffbf`, on evidence parent `8b444d4`.
Both worktrees use identical `crates/gd-search/examples/m39_fixed_search.rs` and release builds.
Fixture: existing `restricted-r7-conversion`. ALNS seed: 37. Workers: 1. Safety timeout: 30 seconds.
Each fresh process receives `M39_EVALS=128 RAYON_NUM_THREADS=1`.
The example measures `SearchEngine::run` separately from fixture construction and report output.
Process wall measurements include those operations.

```sh
cargo build --release -p gd-search --example m39_fixed_search
M39_EVALS=128 RAYON_NUM_THREADS=1 target/release/examples/m39_fixed_search
```

After the pilot, 12 pairs alternate baseline-first and candidate-first order. Runs are serial, after compilation completes.
Both versions complete all runs without rejection.

## Results

| Measurement | Main | Candidate |
| --- | ---: | ---: |
| Median search time | 71.195 ms | 70.902 ms |
| Minimum search time | 70.716 ms | 69.848 ms |
| Maximum search time | 74.117 ms | 71.959 ms |
| Median process wall time | 75.954 ms | 75.599 ms |
| Engine counter | 130 | 130 |
| Outcome counter | 21,297 | 21,297 |
| ALNS iterations | 41 | 41 |
| Generated candidates | 41 | 41 |
| Accepted / rejected | 2 / 39 | 2 / 39 |

Median paired search ratio is 1.00483. The difference is small relative to observed variation.
Reported work, ranked result debug output, build hashes, archive points, and provenance match across all 24 runs.
This comparison establishes equal observed work and outputs, not strict enforcement of the requested evaluation limit.

Local raw logs and timing rows: `target/m39-counter-check/`, including `repeats.json` and `pair-<index>-<variant>.log`.
The harness can reproduce the workload. These local artifacts preserve the full output from every pair.

## Disposition

This fixture exercises actual search, but it is restricted synthetic search-engine evidence.
It does not establish owner-workflow or GUI gains, broad coverage, or a measured hotspot.
Evaluator semantic identity and serialized identities remain unchanged. No fixture repin occurred.
The signature optimization remains isolated and unmerged. Further optimization requires profiling a representative completed search workload.
