# M37-GUI-V1 — baseline improvement GUI

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / ACCEPTANCE-PENDING

## Why now

The user explicitly requested a first GUI for improving an existing Grim Dawn
character. The first release should make baseline-relative recommendations easy
to judge before the broader discovery toolkit is exposed.

## Decision/question

Can gdmm provide a small native desktop workflow that imports a character and
inventory, configures encounter assumptions and allowed changes, runs the
existing improve operation, plots damage versus survival, and exposes the
existing comparison/confidence detail without creating a second semantic path?

## Impact classes

`INTERACTION SEARCH_PERF`

`PERSISTENCE` is allowed only if a new versioned GUI/session artifact is needed
for resumability or reproducible export. No evaluator, legality, policy,
ranking, or search-coverage change is authorized by this brief.

## Invariants

- `INV-INT-01` — the session owns workflow lifetime and delegates semantics.
- `INV-INT-02` — the GUI is a view/preset over shared operations.
- `INV-INT-03` — assumptions remain visible and reproducible.
- `INV-INT-04` — runtime and evaluator identity boundaries remain explicit.
- `INV-INT-05` — imported-roll improve remains typed unsupported unless exact
  candidate-local identity is available.
- `INV-SEM-01` — one canonical mechanic meaning.
- `INV-SEM-02` — `Build` remains target-independent.
- `INV-SEM-03` — legality and policy remain separate.
- `INV-SRCH-01` — GUI-selected results cross the ordinary validation,
  confidence, and admission gates.
- `INV-SRCH-07` — private search state cannot leak into evaluation/archive use.
- `INV-ENG-01` — one global compute budget; GUI searches and gates are not run
  concurrently on the same machine.
- `INV-ENG-03` — use the smallest sufficient focused gate during implementation.

## Read set

- `STATE.md`, `ROADMAP.md`, `SYSTEM.md`, `docs/INVARIANTS.md`.
- `crates/gd-session/src/lib.rs` — `EvaluationRuntime`,
  `EvaluationSession`, comparisons, assumptions, and improve delegation.
- `crates/gd-search/src/search.rs` — `SearchConfig`, `SearchOutcome`,
  `SearchTelemetry`, source/provenance, timeout and evaluation-bound checks.
- `crates/gd-search/src/archive.rs` and `crates/gd-search/src/delta.rs` —
  serializable fronts, metric deltas, structural changes, and confidence.
- `crates/gd-survival/src/lib.rs` — selected survival score and detailed
  scenario outcomes for burst tolerance and recovery inspection.
- `crates/gd-cli/src/main.rs`, `crates/gd-cli/src/inventory_build.rs` — current
  model loading, save import, build-spec parsing, inventory import, and improve
  orchestration seams.
- Workspace `Cargo.toml` and `Cargo.lock` — current dependency/tooling baseline.
- Existing session, import, inventory, improvement-front, confidence, and
  survival tests.

## Write set

Expected implementation write set:

- `Cargo.toml` and `Cargo.lock` for the selected native GUI dependencies.
- A new `crates/gd-gui` native desktop binary.
- A thin shared application adapter, preferably `crates/gd-app`, only if
  existing CLI-only loading/import/orchestration must be extracted for typed
  reuse. The adapter must not contain evaluator or policy formulas.
- Small `gd-session`/`gd-search` interaction seams only for externally owned
  progress and cancellation, if required by the first usable workflow.

Control-plane-only preparation writes this task brief and the current indexes;
it must not edit production code.

## Implementation status

The first vertical slice is integrated at `aac53ec` and includes the native
`crates/gd-gui` binary, the typed `crates/gd-app` application boundary, and
the cumulative M37 commits `993f68e`, `2de9e7a`, `6642f97`, `6548299`,
`e4567c8`, `d67d426`, and `aac53ec`. The selected technology remains native
Rust `eframe`/`egui` with `egui_plot` and `rfd`; no web runtime or frontend
toolchain was added.

The GUI imports saves and owned sources through shared typed APIs, exposes the
product assumptions and policy controls, runs improve on a worker, shows the
damage/survival front, and exposes the existing inspection/confidence
details. The final implementation also moves model loading and character
save/build parsing off the egui thread. The old synchronous path took 27.6
seconds in direct reproduction with a warm cache, leaving the live form
unchanged while the callback blocked. The fix polls worker completion,
preserves the entered game/save/main-skill values, and shows a spinner/status
or error in the import panel.

The milestone is not fully accepted yet. Live launch and path-entry evidence
exists, but the final import-to-improve-to-plot interaction pass could not be
completed because the macOS console was locked. This is the remaining
interactive acceptance limitation; no additional implementation blocker is
known. Do not claim full M37 acceptance until the retest succeeds with the
console unlocked.

## Preflight

### Current behavior

gdmm is a Rust Cargo workspace with a CLI binary and library crates for typed
game data, builds, evaluation, survival, search, archives, and sessions. The
session already exposes baseline/current builds, context, policy, comparisons,
assumptions, and delegated improve/discover operations. The shared `gd-app`
boundary now owns model loading, save import, build-spec parsing, inventory
source resolution, and product front post-processing for both the CLI and GUI.

The improve front already carries practical DPS/survival metrics, structural
changes, confidence, and source/provenance metadata. Detailed `BuildResult` and
`SurvivalScores` values are in-memory and are not a stable serialized GUI DTO.

Search has bounded timeout/evaluation behavior and internal telemetry, but the
session improve boundary has no caller-owned live progress stream or general
external cancellation token. A synchronous call cannot run on the GUI thread.

### Relevant types/modules

- `EvaluationRuntime` and `EvaluationSession` in `gd-session`.
- `Build`, `CandidateBuild`, `InventorySnapshot`, and save parsing in
  `gd-model`.
- `SearchConfig`, `SearchOutcome`, `SearchTelemetry`, `SearchSource`, and
  `ImprovementFile` in `gd-search`.
- `ActionableDelta` in `gd-search::delta`.
- `SurvivalConfig`, `SurvivalScores`, and `ScenarioOutcome` in `gd-survival`.
- Current CLI seams in `gd-cli` for `load_model`, `import_save`,
  `parse_build_spec`, and `run_improve_with_profile`.

### Resolved gap and remaining proof

The former CLI-only seam was resolved by the shared `gd-app` boundary and the
native GUI. A subprocess wrapper was avoided, preserving typed results,
provenance, progress, and cancellation. The remaining gap is empirical: the
unlocked macOS console must permit a final interactive run through import,
improve, plot selection, inspection, and save.

### Technology decision

Use native Rust `eframe`/`egui` with `egui_plot` and `rfd`:

- one native binary for macOS, Windows, and Linux;
- native open/save dialogs without a browser or server;
- interactive damage-survival scatter plots with hover/selection;
- direct reuse of Rust session/search types;
- standard-library worker threads, channels, and an atomic stop token;
- no Node toolchain, WebView IPC, CORS, or frontend build system.

`iced` is a sound native alternative but adds custom plot and dialog work for
this workflow. Tauri is reserved for a later product that needs a large web
frontend; its WebView, IPC, security configuration, and Node build cost are not
justified by this first vertical slice. A local Axum server is suitable for a
prototype but is weaker for desktop packaging and filesystem access.

## Scope

1. Import an existing character save and an optional exact inventory envelope or
   GDIA/owned source through the existing parsers and provenance checks.
2. Present encounter assumptions, roll mode, locks, and allowed-change
   selectors; preserve the canonical policy and source metadata.
3. Run baseline-relative `improve` off the UI thread using the existing
   `EvaluationSession` and search pipeline.
4. Show baseline and retained alternatives on a two-axis plot: practical DPS on
   the horizontal axis and selected-encounter survival on the vertical axis.
5. Let the user select an alternative and inspect existing structural changes,
   metric deltas, burst tolerance, recovery/sustain fields, and confidence.
6. Save the selected build/front through the existing stable build/front paths.
7. Add the smallest focused tests for UI state transitions, typed operation
   request/result conversion, and worker completion/cancellation behavior.

The first release is an improve-existing-build workflow. Discovery, broad
manual build construction, and save-file writing remain outside this task.

## Non-goals

- Reimplementing evaluator, survival, legality, policy, archive, or confidence
  logic in the GUI.
- Exposing the full `discover` toolkit or a generalized build editor.
- Writing `player.gdc` files or mutating game files.
- A web frontend, local HTTP service, GrimTools integration, or cloud service.
- Claiming global optimality, live-game calibration, or stronger confidence than
  the existing evaluator reports.
- Adding a database, async runtime, chart framework, state-management crate,
  or packaging service before the first vertical slice proves the need.

## Acceptance

### Scenario A — imported baseline

Given a valid imported `player.gdc` plus a selected main skill, the GUI loads
the existing build, displays character/source identity and assumptions, and
evaluates the baseline through the session boundary. Invalid or missing source
fingerprints fail visibly and do not create a candidate.

### Scenario B — hypothetical improve

Given a valid baseline, encounter profile, locks, and allowed-change policy,
the GUI runs portfolio improve on a worker thread and displays the baseline and
all retained front alternatives. The plot coordinates equal the existing
front/delta metrics for the same context; no GUI-derived formula is used.

### Scenario C — owned improve

Given an exact inventory envelope, the GUI passes physical rows and source
fingerprints through the existing owned search path. Duplicate physical copies
remain distinguishable, stale/unresolved sources fail closed, and imported roll
identity is preserved or the existing typed unsupported result is shown.

### Scenario D — inspection

Selecting a plotted candidate shows its existing structural delta, required
changes, DPS/survival/burst metrics, per-scenario time-to-wall and recovery
inputs when available, confidence verdicts, approximation reasons, and data,
roll, and policy assumptions.

### Scenario E — cancellation and repeatability

The UI remains responsive during search. Cancellation stops at a documented
search boundary and reports a partial/cancelled run without presenting it as a
complete front. Repeating the same request with the same data, seed, context,
and budget preserves the existing deterministic result contract.

### Scenario F — persistence

Saving a selected build produces a file that the existing CLI can evaluate.
If a GUI session/front artifact is persisted, it has an explicit schema and
round-trips without dropping assumptions, provenance, or confidence.

## Stop conditions

- Implementation requires evaluator, legality, policy, ranking, or search
  semantics to be duplicated or changed.
- Progress/cancellation cannot be added without an undeclared impact class or
  breaking deterministic/default CLI behavior.
- Existing private CLI seams require a broad refactor larger than the first
  vertical slice; narrow the adapter and preserve the current CLI path.
- A required detailed metric is unavailable without silently estimating it;
  expose the existing unknown/unsupported state instead.
- Packaging requires a new runtime or frontend toolchain before the native
  vertical slice works.
- Owner/live evidence would be required to claim the GUI numbers are calibrated.

## Gates

Focused first:

- `cargo fmt --check`.
- `cargo check --workspace` including the GUI binary.
- Focused `gd-model` import/inventory tests and `gd-session`/`gd-cli`
  improve/confidence tests.
- One synthetic end-to-end GUI application request using existing fixtures,
  with front coordinates and selected inspection fields checked against the
  shared result structures.
- One worker responsiveness/cancellation test using a short deterministic
  evaluation budget.

At integration/checkpoint close, run the accepted workspace check, format,
Clippy, fast/full nextest profiles, and doc tests as required by `TESTING.md`.
Do not run long search gates concurrently with GUI compilation.

### Completed gate evidence

- Before the responsive-import fix,
  `cargo nextest run --release --profile fast --workspace --all-targets`
  reported **1,257 passed and 68 skipped**. Workspace format/check, focused
  tests, and doc tests passed. Strict workspace Clippy still reports only the
  pre-existing `gd-model` type-complexity diagnostics; GUI Clippy has no
  errors and reports style warnings.
- After `aac53ec`, `cargo fmt --all -- --check`,
  `cargo check -p gd-gui -p gd-app`, and `git diff --check` passed.
  `cargo test -p gd-gui` reported **12 passed** and `cargo test -p gd-app`
  reported **10 passed**. `cargo clippy -p gd-gui --all-targets` exited
  successfully with the existing warning set.
- The live report records native launch and path-entry observations. The full
  interactive import, improve, plot, inspection, and save sequence remains
  unverified because the macOS console was locked during the final pass.

## Evidence output

The tracked implementation evidence report is [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48). The
raw acceptance artifact is retained at
`target/m37-gui-acceptance-20260915/acceptance-report.md`, with screenshots in
the same directory. Those generated files are evidence inputs only and are not
part of the control-plane commit. The report separates the observed launch and
path-entry behavior from the incomplete interactive conclusion. No owner/live
calibration claim is made.

## Handoff

- SHA: `aac53ec` (integrated implementation; this control-plane update is a
  separate documentation commit).
- Impact classes: `INTERACTION SEARCH_PERF`; `PERSISTENCE` only if a new
  versioned artifact is introduced.
- Invariants: `INV-INT-01..05`, `INV-SEM-01..03`, `INV-SRCH-01`,
  `INV-SRCH-07`, `INV-ENG-01`, `INV-ENG-03`.
- Before/after: CLI-only interaction surface before; native baseline-improve
  workflow after.
- Tests: focused GUI/application checks plus the accepted project gate at
  integration.
- Version/fingerprint disposition: no evaluator semantic or game-data
  fingerprint change expected.
- Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48), plus
  `target/m37-gui-acceptance-20260915/acceptance-report.md` and its
  screenshots; generated artifacts remain outside Git.
- Limitations: bounded improve remains best-known; owner calibration and full
  discovery remain out of scope; final interactive acceptance is blocked only
  by the locked macOS console and must be rerun unlocked.
- Recommendation: `WAITING_FOR_EVIDENCE` until the unlocked interactive
  acceptance proves the remaining scenarios; then `MERGE` if no semantic drift
  is found.
