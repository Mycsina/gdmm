# M40 — known-zero filler confidence

## Observation

The M39 workflow pilot recorded a valid four-row default-attack filler plan
whose simulator stream executed zero swings. Before this change, the stream
was indistinguishable from an absent outcome, so matching weapon-pool grants
were reported unsupported and the improve baseline confidence gate rejected
the build.

The rotation result now retains a filler report when the plan and completed
stream exist, including an attack count of zero. It publishes a zero outcome
only for granted weapon-pool skills represented in that plan. The evaluator
reports those rows as `Evaluated` with `proc_dps: 0.0`. Positive-swing rows
remain `Approximate` with the cadence assumption. A disabled/static/missing
plan or a missing row after positive swings remains `Unsupported`. The leech
exclusion path consumes a known-zero row without adding an unknown exclusion;
it keeps the exclusion for a missing row. When a rotation has no filler
outcome, the reason now describes the missing stream without claiming that
`--no-filler` was selected.

## Interpretation

The repair changes confidence classification and baseline admission, not the
damage ledger or numerical objective. A zero-swing stream contributes no WPS
DPS. Positive streams still carry their cadence assumption. The evaluator
semantic identity moved from v11 to v12 because confidence reports and
persisted identities change even when numeric metrics do not. Old local
checkpoints fail exact identity comparison. Numeric fixtures were not
repinned.

The focused zero/positive/missing regression passed:

```text
cargo test -p gd-rotation granted_wps_filler_outcomes_distinguish_positive_zero_and_missing -- --nocapture
1 passed; 38 filtered out
```

The same fixture compares aggregate DPS, rotation DPS, and leech amounts with
the same schedule evaluated with filler disabled; all numeric values match.
It also checks that the no-stream reason does not claim `--no-filler` was used.

The focused evaluator unsupported-grant test, search confidence gate test,
and v11 checkpoint rejection test each passed 1/1. The live CLI confidence
integration suite passed 4/4 against the installed game data, including
zero-versus-positive WPS state reporting.

```text
cargo test -p gd-evaluator grant_reports_mark_unbindable_procs_unsupported_in_both_modes -- --nocapture
1 passed; 204 filtered out
cargo test -p gd-search product_confidence_gate_rejects_before_shared_dominance -- --nocapture
1 passed; 349 filtered out
cargo test -p gd-cli --bin gd-cli evaluator_semantics_change_rejects_v11_local_checkpoint -- --nocapture
1 passed; 163 filtered out
cargo test -p gd-cli --test confidence -- --nocapture
4 passed
```

## Decision

Accept the explicit-zero classification for matching WPS rows when both a
valid filler plan and completed simulator stream are present. Continue to fail
closed when either is absent, or when a positive stream has no authored grant
row. Keep M39 performance scope and evidence unchanged.

Three checked-in `.gdc` saves were imported with main skill `grenado`. To use
the documented hypothetical nominal path, only the imported top-level `rolls`
map was removed from each generated spec, matching the M39 pilot procedure.
Each then ran the same bounded command, with the corresponding spec path:

```sh
target/debug/gd-cli --game-dir "$GAME_DIR" improve <nominal-spec.json> \
  --seconds 1 --top 1 --portfolio-candidate-evals 5 \
  --execution-profile practical
```

| Save fixture | Exit | Baseline confidence | Search reached | Improvements |
|---|---:|---|---|---:|
| `sorcerer_fixture.gdc` | 0 | accepted | yes, `== improve portfolio ==` | 0 |
| `sorcerer_v11_fixture.gdc` | 0 | accepted | yes, `== improve portfolio ==` | 0 |
| `owner_60420b38.gdc` | 0 | accepted | yes, `== improve portfolio ==` | 0 |

Each run printed the damage, balanced, and survival portfolio choices. This is
workflow acceptance under a one-second search timeout and five evaluator
requests, not an optimization-quality or performance claim. Baseline/model
preparation took roughly two minutes per run, substantially longer than the
search timeout.

An additional owner-save exact-owned probe built an inventory envelope with
90 physical entries, 58 resolved base records, and 32 unresolved rows. The
product correctly stopped with `owned search requires complete source
fingerprints and zero unresolved inventory rows`; this does not establish
exact-owned improve acceptance.

## Remaining unknowns

- Exact-owned improve still needs an inventory envelope with complete source
  fingerprints and no unresolved rows.
- No live-game damage calibration or WPS frequency calibration was performed.
- The bounded nominal smokes reached search but returned no improvements; they
  do not prove search coverage, useful-work quality, or performance.
- Evaluator identity v12 requires old v11 checkpoint/archive identities to be
  rebuilt or rejected as incompatible; no numeric result repinning is
  required by this confidence-only change.

Final gates passed: `cargo fmt --all -- --check`, `cargo check --workspace`,
`cargo clippy -p gd-rotation -p gd-evaluator -p gd-search -p gd-cli
--all-targets`, and `git diff --check`. Clippy and workspace check emitted
existing warnings in unrelated code; both commands exited successfully.

## Current-main GUI smoke — 2026-09-21

The integrated release GUI imported `fixtures/import/sorcerer_v11_fixture.gdc`
with Grenado using installed Steam data and hypothetical/nominal items. Three
bounded searches reached Results: broad scope at 128 evaluations/30 seconds,
the same broad scope at 512/60, and targeted Gear-only at 512/60. Each showed
the baseline (155,707 practical DPS; 300.0 seconds survival) and zero
alternatives. Reaching Results shows that this fixture/request combination was
not rejected by the baseline confidence gate. The GUI did not expose filler
outcome rows, so this is not direct evidence for the M40 zero-swing WPS rule;
the focused rotation/evaluator and live CLI confidence tests above remain the
direct evidence. The implementation is integrated at `eda5e04`.
