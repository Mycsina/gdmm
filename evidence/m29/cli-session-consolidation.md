# M29 CLI and EvaluationSession consolidation

Status: complete

M29 keeps the CLI as a presentation and orchestration layer. Workflow
commands share the `EvaluationRuntime` and `EvaluationSession` contracts. M29
does not claim a performance gain and does not change evaluator formulas,
legality, policy, ranking, or search behavior.

## Command paths migrated

- `build` static and rotation evaluation use the shared session setup.
- `rerank` uses shared target, execution, roll, and evaluation context.
- `why` and `explain` load through the session-facing helpers. Their ledger
  and ablation report ownership remains in the existing diagnostic code.
- `improve` uses the session policy/context and constrained improve delegate.
  Frontiers and archives remain operation-owned.
- `swap` uses session baseline/current comparison for the selected change.
  Inventory and candidate ownership remain in `gearswap`.
- `optimize` uses the session-loaded baseline and context, then delegates its
  imported-addon search to the existing operation-owned search path.
- `discover` uses the shared runtime evaluator and explicit semantic
  assumptions. Skeleton search, checkpoints, candidate pools, and archives
  remain owned by the discover funnel.

`search` remains a direct search operation when it creates builds rather than
manipulating a loaded user build.

## Shared plumbing removed

The workflow paths now use common setup for build loading, policy/context
construction, target and execution selection, roll handling, comparison
inputs, and assumption reporting. `session_assumptions_json` and the related
rendering helpers expose target, execution, policy change limits, roll mode
and identity, confidence/approximation, and data/evaluator provenance from the
same semantic inputs.

## Compatibility decisions

Existing command names, flags, defaults, output meanings, and file formats are
retained where practical. Standalone operation helpers remain where they are
useful for operation ownership or parity tests. No aliases or deprecations
were needed. Imported static evaluation and comparison remain supported.
Imported-roll improve returns the existing typed deferred/unsupported error;
the CLI never substitutes nominal rolls.

## Semantic parity evidence

The focused parity coverage includes:

- static and complete-rotation session evaluation versus standalone results;
- target and execution profile selection;
- nominal improve through the session named-delta path;
- discover direct evaluator factory versus runtime factory on a bounded
  one-skeleton fixture, including candidate/build/result and archive hashes;
- named comparison with imported candidate-local roll identity;
- imported static evaluation;
- typed imported-roll improve failure;
- swap, optimize, why, and explain specialized workflow contracts.

Tests compare semantic fields and typed outcomes. They do not snapshot prose or
formatting trivia. The final gate counts are recorded below.

## Assumptions and provenance shown to users

Reports keep target and target-ensemble values, execution profile or
ensemble, compiled policy and change limits, roll mode and imported-roll
identity, confidence and approximation status, and data/evaluator provenance
and fingerprints explicit. Explain and why retain their specialized
operation-owned diagnostic semantics and state those boundaries in output.

## Intentional exclusions

Pure extraction and diagnostic commands remain outside a user workflow
session: `import-save`, `inventory-build`, `resolve`, `map-tags`, `respec`,
`tooltip`, `front`, `completions`, `guide`, `dev`, and `study`. Ledger and
capture evidence commands also remain direct. `search` and discover operation
state create builds from scratch, so their candidate pools and archives stay
operation-owned. `optimize` and the explain ablation report retain their
specialized ownership because their input and report semantics differ from
nominal session improve.

## Schema and fingerprint disposition

No evaluator or session semantic fingerprint changed. Discover checkpoints
incremented their operation-owned semantic schema from 1 to 2 to record
skeleton/stage/seed identity and optional candidate/build/result/archive
identity. Legacy cells remain readable but are rerun with an explicit
mismatch reason; no fixture was repinned. This checkpoint schema is not a
transfer of archive ownership to `EvaluationSession`.

## Gates

Serial final gates on the integrated tree produced:

- `cargo fmt --all -- --check`: pass.
- `cargo clippy --workspace --all-targets --all-features`: pass. It emitted
  the repository's existing warning baseline only.
- Focused M29 parity nextest: 76 passed, 163 skipped.
- `cargo nextest run --release --profile fast`: 727 passed, 1 failed, 73
  skipped before nextest cancelled the remaining 412 tests. The failure was
  the known mutable local CrossOver transfer fixture
  (`gd-model::transfer::tests::parses_local_crossover_transfer_files_when_present`).
- `cargo nextest run --release --profile full --no-fail-fast`: 1,197 passed,
  10 failed, 6 skipped. The failures were the known installed
  `steam-build-24825149` versus pinned-fixture drift, live capture drift,
  local transfer-file drift, a nine-save versus eight-save roll-corpus drift,
  missing `c211_head.dbr` in the live roll-validation fixture, and cache
  timing/pinning failure. The named failures were three `compare_capture`
  live-data tests, `archetype_regression_table_is_locked_live_data`,
  `gd-data::real_data::parses_all_databases_live_data`,
  `parses_local_crossover_transfer_files_when_present`,
  `corpus_predictions_over_the_installed_saves_live_data`, two
  `roll_validation` live-data tests, and
  `cache_file_is_served_healed_and_bypassable_live_data`. No M29 parity test
  failed.
- `cargo test --doc --workspace`: pass; all workspace crates reported zero
  doc tests and zero failures.

The full-suite failures remain separate data/evidence lanes. No fixtures were
repinned.

## Outstanding evidence and next milestone

`IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`: it still needs
genuine A/B starts and a realistic work budget. Discover remains
`PORTFOLIO-SUFFICIENT`, with productionization separate from M29. Live-sheet
capture and build-24825149 data drift remain separate evidence lanes.

The next product milestone is discover productionization using the accepted
multi-start skeleton portfolio with local uniform LNS below each start.
