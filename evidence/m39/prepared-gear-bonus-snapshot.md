# Prepared gear-bonus snapshot: real-search gain, restricted-fixture regression

Status: superseded by `evidence/m39/prepared-gear-bonus-snapshot-v2.md` (review fixes, lazy
prepare, fixture regression resolved). This report remains for its original measurements.
Scope: `SEARCH_PERF EVIDENCE`. No `EVALUATION`, `RANKING`, `LEGALITY`, `POLICY`, `PERSISTENCE`, or `MODEL` impact.

## Change

`GearBonusSources` snapshots were already cached, but `Evaluator::gear_skill_bonus` paid one
`BonusCache::get` (hash + shard-lock + exact `GearSourcesKey` walk) per skill query, dozens per
evaluation across the evaluator, ledger, confidence, rotation, and survival.

The patch resolves the snapshot **once per evaluation** in a new evaluation-scoped context,
`PreparedGearBonuses<'e,'data>` (`crates/gd-evaluator/src/gearbonus.rs`), which borrows the exact
`&Evaluator` and `&Build` (private fields; the borrow prevents mutation while it is live) and
exposes `skill_bonus(path)` directly against the `Arc` snapshot — no per-query hash, shard lock,
or key walk. `Evaluator::prepare_gear_bonuses(&build)` resolves once; public wrappers
(`evaluate`, `evaluate_target(s)`, `score*`, `fold_skills*`, `toggle_reserved`, `combo_generator_cap`,
`global_life_leech_pct`, `leech_report_for_direct`, rotation, confidence, ledger) create it at their
entry points and thread it to internal `_prepared` variants. Public method signatures are unchanged;
internal propagation is crate-private.

## Explicitly not covered (external one-off paths)

- `gd-session/src/lib.rs:768` — single diagnostic query in session code.
- `gd-cli/src/main.rs:9495-9497` — two one-off CLI tooltip/explain queries.
- Ledger's temporary skill-only rebuild (`fold_skills_scoped`, 2 sites in `ledger.rs`) — those build
  different `Build`s, so reusing a snapshot bound to the original build would be **incorrect**;
  they prepare or use their own state, preserving correctness over convenience.
- Survival (`gd-survival`) folds via `fold_*` and evaluates via `evaluate_targets`, which are
  covered; it has no direct `gear_skill_bonus` loop.

## Tests

- Existing gear-snapshot tests pass unchanged: concurrent-equal-build `Arc` identity, exact
  source coverage, master/Ascended/set-tier parity, delta metamorphic live-data parity.
- Added/extended: `gear_skill_bonus_includes_ascended_affixes_augments_and_components` now
  asserts 32 prepared queries match, per-layer invalidation (items/prefix/ascended/augment/
  component/relic/skill-only change → fresh `resolve`, values match reference), 7-way concurrent
  distinct-build thread scope with no snapshot leakage, and the prepared snapshot surviving
  shard replacement by other candidates. `mastery_and_set_skill_effects_use_only_the_active_piece_tier`
  asserts tier boundary (1-piece vs 2-piece) values from two distinct prepared contexts.
- `cargo test --release -p gd-evaluator`: **202 lib + 2 integration** (1 ignored manual bench), 0 failed.
- `cargo test --release -p gd-rotation -p gd-survival --lib`: 28 + suite, 0 failed.
- `cargo test --release -p gd-session --lib`: **18 passed**, 0 failed.
- `cargo fmt --all --check`: clean. Clippy: no new errors (pre-existing warnings only).

## Real-search measurement (owner-accepted workload)

Known completing command (unchanged inputs, defaults, fresh processes, no competing builds):

```sh
gd-cli --game-dir "$GD" improve <abs>/target/m39-workflow/nominal.json \
  --seconds 15 --single-objective --only devotions,attributes,components,augments \
  --front <unique>.front.json
```

24 fresh runs in 12 alternating ABBA blocks (before = preserved signature-only binary
`4437597f…` at `target/m39-before-prepared-ef94150/gd-cli`, and main `98cff42`'s binary
`3600e32b…`; after = prepared candidate, CLI SHA `8b23b8f9…`). All exit 0.

| variant | wall median (s) | user median (s) | sys median (s) | n |
| --- | ---: | ---: | ---: | ---: |
| before (signature-only) | 11.275 | 10.955 | 0.285 | 6 |
| before (main 98cff42) | 11.390 | 11.060 | 0.300 | 6 |
| after (prepared) | 8.140 | 7.835 | 0.275 | 12 |

All 24 front files byte-identical (`b20579f2…`): `improvements: 0`,
`baseline evaluation requests 42`, `dispatch Some("alns")`, build hash `cf478c8ca3fa7169`,
DPS 142636.891, survival 300.000 — identical work/results/telemetry in every run.
Workload gain is **−3.135 s median (−27.8 %) vs the signature-only binary and −3.250 s (−28.5 %) vs main**.
Prior evidence holds: the signature-only patch alone showed no significant gain; the combination
(signature + prepared snapshot) does.

## Restricted-fixture evidence runner (deterministic parity + counter honesty)

`crates/gd-search/examples/m39_fixed_search.rs` (budget 128 via `M39_EVALS`, identical in both
trees; compiled baseline `15.57 s`, cohesion `32.85 s`). 6 baseline + 6 cohesion runs.

Parity: stable stdout SHA `aa97030c…` in **all 12 runs across both binaries** — engine evals 130,
outcome evals 21,297, 41 ALNS iterations, accepted 2/rejected 39, restarts 1, all work-cache
counters, build hash `15674056069988864410`, and archive point identical. Determinism holds.

Timing direction on this fixture is **regression**: cohesion warm runs ~0.100 s vs baseline
~0.069 s (+45 %). Isolation confirmed the cause: a clean `ef94150` worktree (signature-only,
no prepared snapshot) measured the same ~0.070 s medians as the baseline build, while the
prepared-snapshot candidate measured ~0.100 s in the same session (12 fresh alternating runs;
stable output SHA `aa97030c…` identical across all 12, all counts/results identical).
The regression is therefore attributable to the prepared-snapshot change on this synthetic
instance, not to machine drift. This is reported as measured; no fixed-work speedup is claimed
on this fixture. The 128-eval budget request is **not** a strict cap here (outcome 21,297;
engine gate 130) — the engine gates at its own counter, the fixture is tiny, and every extra
evaluation follows the same deterministic trajectory. Raw logs, `.time`, and `.front.json` are
preserved (24 real + 24 restricted runs, none unlinked).

## Disposition

- No hash, filler/confidence/rotation, ordering, or serialized-identity changes; patch is pure
  reuse of an already-immutable snapshot, so `INV-EVAL-01` numbers are unchanged by construction
  and confirmed by the byte-identical fronts and identical fixture work/results.
- First timing pair was 11.67 s → 8.37 s; the 12-block ABBA confirms it is reproducible
  (−3.135 s / −27.8 % vs signature-only; −3.250 s / −28.5 % vs main).
- The restricted-fixture warm-run slowdown is unexplained (a ~31 ms absolute difference, small
  in absolute terms; the fixture is synthetic and the real workload moved in the opposite
  direction). No product/GUI gain claim is made from it.
- Recommendation: `WAITING_FOR_EVIDENCE` — parent review of the fixture direction before merge;
  real-search direction is a clear improvement but does not by itself satisfy the brief's
  acceptance without the fixture question resolved.
