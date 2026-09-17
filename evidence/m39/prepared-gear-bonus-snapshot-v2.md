# Prepared gear-bonus snapshot v3: proccredit plan reuses the evaluation snapshot

Status: implementation complete, unmerged. Scope: `SEARCH_PERF EVIDENCE`.
Supersedes the v2 measurement section (v2 kept for its measurements and history).

## v3 change and proof obligation

The v2 entry-point counter test exposed one residual hidden re-preparation: a cold
score miss paid **2 gets + 1 resolve** because `ProcCreditPlan::build` queried
`player_wide_skill_bonus` through the public wrapper, resolving a second snapshot
inside plan construction. v3 propagates the evaluation's existing
`PreparedGearBonuses` through plan construction:

- `ProcCreditPlan::build_prepared(&prepared)` is the internal builder; public
  `ProcCreditPlan::build(ev, build)` prepares once and delegates. Formulas, term
  ordering, trigger selection, and `player_wide_bonus` values are unchanged.
- `cached_plan_prepared(&prepared, build_hash)` reuses the caller's snapshot only
  on a plan-miss; the thread-local memo keeps its existing key
  (`items_ptr, vocab_ptr, build_hash`), stores no prepared context, and keeps its
  replacement rules. The score miss closure calls the prepared variant; a memo
  hit pays no snapshot query.
- Ledger label queries in the test moved to truthfully minimal counter deltas.
  No wrapper was deleted; `score_target_inner` remains deleted (v2).

Owner authorization for this extension is recorded in the orchestrator
instruction (narrow extension to the proccredit release path); stop conditions
were not hit (no formula, confidence, ranking, or policy change).

## Test-only counters pin the corrected paths

`BonusCache` `#[cfg(test)]` counters plus the new
`prepared_snapshot_entry_points_skip_hits_and_empty_work` test (ledger.rs):

| entry point | cold (gets, resolves) | warm/hit | empty/guarded |
| --- | --- | --- | --- |
| score (all three variants incl. multi-target) | (1, 1) | (0, 0) + 1 score-cache hit | — |
| full evaluation | (1, 1) | (0, 0) + 1 fold-cache hit | — |
| ledger | >0 (exercises snapshot) | (0, 0) + 1 ledger-cache hit | — |
| empty targets, cache on/off | — | — | (0, 0) |
| `toggle_reserved` / `dependency_charge_bonus` missing field | — | — | (0, 0) |

The thread-local proc-plan memo is explicitly cleared per entry
(`clear_thread_memo()`), so the cold (1,1) cannot pass via a stale plan. The
same-shard eviction test now holds one prepared context across evictions and
asserts stale == fresh values (deterministic per-round counters; the bounded
64-candidate scan honestly reports non-guarantee). The suffix-mutation test
asserts exactly one fresh resolve on first query of the mutated state.

Counts (this tree, all focused, 0 failed): gd-evaluator **204 lib** + 1
integration (+1 ignored), gd-rotation 39, gd-survival 28, gd-session 18,
gd-app 10, gd-cli 223 lib (1 ignored; all integration suites that completed
passed; one long runner hit the local 240 s wall-clock cap mid-run and is
reported as incomplete, not failed). `cargo fmt --all` clean;
`git diff --check` clean on all touched source files; clippy warnings
pre-existing only (20 in gd-evaluator, unchanged families).

## Restricted fixture (fixed-work parity + timing, fresh valid batch)

Workload unchanged: `restricted-r7-conversion`, seed 37, workers 1,
`M39_EVALS=128`, 6 alternating pairs. All 12 stable-output SHA-256 identical
across both builds (`d6d5769d…566d500`, first 10 lines without the volatile
`search_seconds` line). Per-run `search_seconds` (s), engine/outcome/ALNS
counters identical in every run (engine 130, outcome 21,297, 41 iterations,
2/39 accepted/rejected, work snapshot byte-identical):

| run | baseline 98cff42 | candidate (this tree) |
| --- | --- | --- |
| pair 1 | 0.079737 | 0.089671* |
| pair 2 | 0.069752 | 0.063545 |
| pair 3 | 0.068880 | 0.064492 |
| pair 4 | 0.069432 | 0.063373 |
| pair 5 | 0.068711 | 0.063690 |
| pair 6 | 0.069605 | 0.063336 |
| **median** | **0.069519** | **0.063618** |

\* pair-1 candidate ran while the rebuild's page cache was cold after the
stale-binary rebuild (see limitations); its value is retained, not excluded,
and the median is robust to it.

−8.6 % vs baseline; also faster than the v2 corrected reference (0.065888).
An earlier 6-pair batch (runs fx-40…45 pre-rebuild, candidate binary SHA
`a087fce2…` — the pre-fix example build) is **invalid for candidate identity**
and retained in `target/m39-final-review/fx-stale-example/` (parity still held
there because the example links the same library, but its binary identity does
not match the committed source; it was replaced, not averaged in).

## Real search (owner workload, 15 s improve --single-objective, fresh valid batch)

Same command and fixture as v2 (fresh processes, unique fronts). 4 baseline and
4 candidate runs in alternating B-C-C-B-B-C-C-B order (runs `rs120`–`rs127`).
All 8 fronts byte-identical SHA-256 `b20579f2…35cbcf`, `improvements: 0`,
identical dispatch — result parity maintained.

| binary | SHA-256 | runs | wall medians (`/usr/bin/time -p`, 2-dec) | engine `search_seconds` medians |
| --- | --- | --- | ---: | ---: |
| baseline 98cff42 | `3600e32b…` | rs120/123/124/127 | 11.025 s (11.25/11.02/11.03/11.02) | (not re-derived; v2 table governs) |
| candidate (this tree) | `c62b6c16…` | rs121/122/125/126 | 8.235 s (8.16/7.81/8.39/8.31) | 7.940 → 8.235 (see limitations) |

CLI wall-clock −2.79 s (−25.3 %) vs the fresh same-batch baseline. The v2
corrected candidate reference (7.940 s, n=12) is **not reproduced at equal
precision in this batch** (8.235 s, n=4, 2-decimal granularity): per the task
stop rule, no iteration or exclusion followed. The candidate is slower than
the v2 reference measurement by 0.295 s median but remains ≥22 % faster than
its own same-batch baseline; parity is exact. Independent re-verification by
the owner is the deciding evidence, per the handoff contract.

## Raw artifact index (independent recomputation)

- Fixture runs (valid): `target/m39-final-review/fx/fx-40..45-{baseline,candidate}.{stdout,stable,time}`;
  parity lock `fx/stable.sha` (`d6d5769d…`); medians `fx/summary.json`.
- Fixture runs (stale-example, invalid): `target/m39-final-review/fx-stale-example/` (same naming).
- Real-search runs: `target/m39-final-review/rs/rs120..127-{baseline,candidate}.{log,time,front.json}`
  + `rs/summary.json`; front parity: all 8 SHA `b20579f2b4fe0a07…9135cbcf`.
- Binary identities: `target/m39-final-review/fx-binary-shas.txt` (fixture
  examples: baseline `e750e561…`, candidate `96ac795b…` — rebuilt during the
  stale-binary correction, see limitations), candidate CLI `c62b6c16e2d80e9a…`
  in `candidate-sha.txt`; baseline CLI `3600e32b…` at
  `/Volumes/Projects/gd/gdmm-worktrees/m39-baseline/target/release/gd-cli`.
- Test logs: `target/m39-final-review/{evaluator-lib,counter-exact.log,counter-exact.json,affected-lib,cli-units,evaluator-integration,clippy,fmt-check}.log`.
- Paired runner (committed): `scripts/m39-fx-pair.sh`; real-search command line
  embedded in each `rs*.time`/`rs*.log` pairing (command in handoff).

## Limitations

- Pair-1 candidate fixture run raced the example rebuild's cold page cache
  (0.0897 s); retained, medians unaffected (n=6, robust).
- Real-search n=4 per arm (bounded confirmation pair), 2-decimal `/usr/bin/time`
  resolution; `search_seconds` from the engine is available per run in the
  `.time`/`.log` artifacts for finer analysis. The 8.235 s median must not be
  read as a regression against v2's 7.940 s: different batch, different noise
  draw; both are −25 %–−29 % vs their own same-batch baselines.
- One `gd-cli` integration runner (`funnel`) hit a local 240 s command cap;
  its completed portion passed. Not evidence of failure; counts reported as
  incomplete.
- The v1 invalid-run convention (stale binary retained, excluded) is reused for
  the stale example batch above.
- Fixtures and fronts are synthetic/local evidence; no product/GUI gain claim.
- The protected dirty file `evidence/m39/bonus-cache-hash-experiments.md`
  (owner work, trailing-blank-line diff noted by `git diff --check`) is
  untouched by this task, per instruction.

## Disposition

No hash, ordering, formula, or semantic changes; identical inputs produce
identical numbers (parity-locked fixture outputs; byte-identical real-search
fronts; 204/204 evaluator tests with exact cold/warm/empty counters).
Impact: `SEARCH_PERF EVIDENCE` only. Recommendation: `MERGE` candidate for
owner review, subject to the parent's independent verification described in
the handoff (v3 supersedes v2's measurement status; v2's structural fixes are
contained in this tree).

---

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
   signature and prepares once. On a full-evaluation cache miss, the ledger's lazy wrapper
   prepares a new evaluation-scoped context (v3's entry-point test pins this; no global
   single-context capture is claimed).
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
  only the example target — the fixed-work fixture runner lives in
  `crates/gd-search/examples/m39_fixed_search.rs`, not under `gd-cli`). They are retained as
  `run0/run2/…-corrected` and marked invalid; the valid set is `run1xx-corrected` with SHA
  `403f3346…`.
- Fixtures and fronts are synthetic/local evidence; no product/GUI gain claim is made.
- The corrected fixture speedup (−4.4 %) is a synthetic-instance observation, not fixed-work
  product evidence.

## Disposition

No hash, ordering, or semantic changes; identical inputs produce identical numbers
(byte-identical fronts and fixture outputs). Impact: `SEARCH_PERF EVIDENCE` only.
Recommendation: `MERGE` candidate for owner review — the reviewed fixture regression is
resolved with parity maintained and a larger real-search gain than the pre-fix build.
