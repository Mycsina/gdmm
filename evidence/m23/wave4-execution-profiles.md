# M23 Wave 4 execution profiles

## Scope

Wave 4 adds typed execution profiles and target-by-execution evaluation. The
existing rotation scheduler remains the only action-stream evaluator.

## Profile contract

The model exposes these named profiles:

| Profile | Duration | Utilization | Ready delay | Movement loss | Maximum APM |
|---|---:|---:|---:|---:|---:|
| isolated-perfect | 30 s | 100% | 0 s | 0% | unlimited |
| rotation-perfect | 30 s | 100% | 0 s | 0% | unlimited |
| practical | 30 s | 75% | 0.10 s | 15% | 90 |
| relaxed | 30 s | 50% | 0.25 s | 30% | 60 |
| burst-5s | 5 s | 100% | 0 s | 0% | unlimited |
| burst-15s | 15 s | 100% | 0 s | 0% | unlimited |
| sustained-30s | 30 s | 100% | 0 s | 0% | unlimited |
| sustained-60s | 60 s | 100% | 0 s | 0% | unlimited |

All profiles start fresh. Charges are full, skills are ready, temporary
pressed buffs are inactive, and toggles activate at time zero.

## Scheduler semantics

Utilization limits each skill's isolated opportunity rate before actor
contention. It is not a final-DPS multiplier. Utilization changes casts,
charge consumption, Ulzuin interactions, devotion triggers, damage-over-time
refresh, proc uptime, filler, and energy use. A zero-utilization profile makes
no active casts. Toggles still activate.

Ready delay applies to the first cast and every later ready opportunity.
Movement pauses and the APM limiter remain scheduler constraints. Energy
dry-out remains a diagnostic. The stream does not stop at dry-out. Finite
windows keep the existing boundary behavior and do not add catch-up casts.

## Matrix contract

`EvaluationCase` is the product of one target profile and one execution
profile. Cases expand in target-major, execution-minor order. A case weight is
the product of its target and execution weights. The primary target and
primary execution identify the primary cell. Floors check every non-primary
cell, including zero-valued cells. Weighted mean, geometric mean, worst,
CVaR, and primary-with-floor aggregation are available.

The matrix does not add dimensions to `ArchivePoint`. Search can use one
selected execution profile, or a selected execution list with
`--execution-aggregation`, as its objective input.

## C3 and CLI

`gdmm build`, `gdmm explain`, `gdmm improve`, and `gdmm search` accept
`--execution-profile`. Search also accepts `--execution-profiles` and
`--execution-aggregation`. Rotation output prints a text matrix and a JSON
matrix report. C3 reports practical DPS from a separate post-search practical
baseline and candidate evaluation. Structural and confidence fields keep the
actual search results and rotation profile. Static DPS remains static DPS.

## Final verification

The final rotation test run passed 26 tests.

The post-merge release fast gate passed 795 tests and skipped 63. It includes
the final channel-release regression. The post-merge full gate passed 854
tests, with 18 slow and 4 skipped, in 263.857 seconds.

The matrix, CLI, and search focused tests passed. These include the matrix
aggregation and floor tests, the eight-profile CLI matrix report, relaxed
improve with a post-search practical delta, the execution-aware archive gate,
and the default improve parity test.

The narrowed obsolete-feeder test passed standalone in 0.19 seconds. It
keeps the feeder-removal and DPS assertions. The ordinary-search test also
passed.

Two independent reviews returned MERGE.

The parallel affected run remains a secondary timing diagnostic only. It
showed existing parallel timing sensitivity, while the focused and release
gates above passed. No assertion was weakened and no execution-profile code
hides a test result.
