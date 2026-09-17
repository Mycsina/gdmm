# Prepared gear-bonus snapshot v2: review fixes, regression resolved

Status: implementation complete, unmerged. Scope: `SEARCH_PERF EVIDENCE`.
Supersedes `evidence/m39/prepared-gear-bonus-snapshot.md` (kept for its measurements).

## Review findings and fixes (all applied)

1. **Score closures re-prepared.** The score-cache miss closures called the unprepared
   `score_target_inner`, which resolved a second snapshot. All six score/evaluate families
   (`score`, `score_target`, `score_target_with_sets`, `score_targets_with_sets`,
   `evaluate_target(s)`) now take `&Build`; the miss closures resolve once and call
   `*_inner_prepared` directly. `score_target_inner` (the re-preparing wrapper) is deleted.
2. **Eager prepares on hit/empty paths removed.** `evaluate_targets`, `score*`, and
   `build_ledger_cached` resolve only inside the cache-miss closures, so hits pay zero prepare.
   `toggle_reserved` exits before preparing when the reserve stat is absent;
   `dependency_charge_bonus` exits before preparing when the charge field is absent;
   empty/missing early returns never prepare.
3. **Ledger propagation.** New `fold_build_base_prepared(&prepared, cfg)`; the ledger's
   `build_ledger_prepared` and `capture_terms` use it, and the two label-formatting
   `gear_skill_bonus` queries use the prepared context. Public `fold_build_base` keeps its
   signature and prepares once.
4. **Boundary honesty.** Rotation: only `reset_chance_total` has a repeated-query loop and
   resolves one snapshot per call; other rotation/survival operations prepare per operation
   through public wrappers. No claim of a rotation- or survival-wide snapshot; no cross-crate
   rewrite performed (documented in the code).

## Test-only instrumentation and robustness

`BonusCache` gained `#[cfg(test)]`-only `gets`/`resolves` counters (absent from release builds,
so measurements are undistorted) and a test-only shard selector. New tests
(build.rs, run under the normal parallel suite):

- Cold public query = 1 get + 1 resolve; warm public query = 1 get + 0 resolve;
  prepare on warm cache = 1 get + 0 resolve; 32 prepared queries = 0 gets, 0 resolves.
- Suffix mutation invalidates the snapshot (value parity maintained).
- Deterministic same-shard eviction: brute-forced collision pair (`test_shard_of`),
  6 alternating rounds, each transition re-resolves exactly once (no stale reuse), exact values.
- Existing correctness/concurrency tests retained and passing.

Counts: `gd-evaluator` 203 lib (+1) + 2 integration, `gd-rotation` 39, `gd-survival` 28,
`gd-session` 18, `gd-app` 10, `gd-cli` 223 + integration suites, all 0 failed.
`cargo fmt --check` clean; clippy warnings pre-existing only. Pre-existing full-suite-parallel
`gd-search` flake (2 `addon_search` wall-clock tests) is unchanged by this diff and passes at
`--test-threads=4` (verified in the prior session, both trees).

## Restricted fixture (fixed-work parity + timing)

Unchanged workload: `restricted-r7-conversion`, seed 37, workers 1, `M39_EVALS=128`.
6 runs per build, alternating ABBA. Deterministic stable-output SHA `aa97030c…` identical in
**all 24 runs** across four builds: engine 130, outcome 21,297, 41 ALNS iterations,
2/39 accepted/rejected, identical work snapshot, build hash, archive point.

| build | median search s |
| --- | ---: |
| baseline `98cff42` | 0.068909 |
| signature-only `ef94150` | 0.069022 |
| prepared 7c372bf (reviewed defect) | 0.099716 |
| corrected (this fix) | **0.065888** |

The +45 % fixture regression is resolved: corrected is 4.4 % faster than baseline and 34 %
faster than the original prepared build, with identical work and outputs.

## Real search (owner workload, 15 s improve --single-objective)

Command unchanged (fresh processes, unique fronts, all artifacts preserved). Invalid runs from a
mis-built binary (see limitations) retained but excluded. Valid pairs: 6 vs main, 6 vs
signature-only, 12 corrected.

| binary | SHA-256 | wall median |
| --- | --- | ---: |
| main `98cff42` | `3600e32b…` | 11.095 s |
| signature-only `ef94150` | `4437597f…` | 11.215 s |
| corrected candidate | `403f3346…` | **7.940 s** |

−3.16 s (−28.4 %) vs main, −3.28 s (−29.2 %) vs signature-only. All valid fronts byte-identical
(`b20579f2…`): `improvements: 0`, dispatch ALNS, hash `cf478c8ca3fa7169` — identical results.

## Work-accounting correction (audit)

"42 baseline evaluation requests" is the pre-search baseline evaluation count printed by the
CLI, **not** total search work. Prior evidence that implied identical "total work" on the
real workload is corrected: the real-search route exposes no total work counter on this path;
only the restricted fixture provides fixed-work parity (identical engine/outcome/ALNS/work
counters above). Real-search acceptance is result parity (byte-identical fronts) plus timing.

## Limitations

- The first 12 real-search "corrected" runs used a stale binary (`4943e9c8…`, identical to the
  preserved 7c372bf build, because `cargo build -p gd-cli --example m39_fixed_search` rebuilds
  only the example target). They are retained as `run0/run2/…-corrected` and marked invalid;
  the valid set is `run1xx-corrected` with SHA `403f3346…`.
- Fixtures and fronts are synthetic/local evidence; no product/GUI gain claim is made.
- The corrected fixture speedup (−4.4 %) is a synthetic-instance observation, not fixed-work
  product evidence.

## Disposition

No hash, ordering, or semantic changes; identical inputs produce identical numbers
(byte-identical fronts and fixture outputs). Impact: `SEARCH_PERF EVIDENCE` only.
Recommendation: `MERGE` candidate for owner review — the reviewed fixture regression is
resolved with parity maintained and a larger real-search gain than the pre-fix build.
