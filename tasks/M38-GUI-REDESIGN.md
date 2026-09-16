# M38-GUI-REDESIGN — usable baseline-improvement desktop workflow

Status: ACTIVE

## Why now

M37 proved that the native GUI can import a character, run the shared improve
operation, and inspect its damage/survival front without duplicating product
semantics. The first live screenshot also exposed a product-level interaction
failure: configuration, constraints, execution, results, and diagnostic detail
are presented as one dense form. Labels do not consistently precede controls,
paths are not retained, and the window has no task-oriented navigation or
responsive result workspace.

The next iteration must make the existing workflow understandable before the
full discovery toolkit is exposed.

## Decision/question

Can the existing native GUI become a clear Configuration/Search/Results
workflow with durable local path settings and responsive search/result panes,
without changing any model, policy, evaluator, ranking, or search semantics?

## Impact classes

`INTERACTION PERSISTENCE`

`PERSISTENCE` covers only version-tolerant local GUI settings. It does not
authorize changes to build, front, checkpoint, evaluator, or search identity.
Any newly required impact class is a stop/replan event.

## Invariants

- `INV-INT-01` — the session/application boundary owns workflow lifetime and
  delegates semantics.
- `INV-INT-02` — the GUI remains a view/preset over shared operations.
- `INV-INT-03` — assumptions remain visible and reproducible.
- `INV-INT-04` — runtime and evaluator identity boundaries remain explicit.
- `INV-INT-05` — unsupported imported-roll operations continue to fail typed
  and visibly.
- `INV-SEM-01` — one canonical mechanic meaning.
- `INV-SEM-03` — legality and policy remain separate.
- `INV-SRCH-01` — GUI-selected results cross the ordinary semantic gates.
- `INV-SRCH-07` — private search state cannot leak into evaluation/archive use.
- `INV-ENG-01` — do not contend long search and full gates on one machine.
- `INV-ENG-03` — use the smallest sufficient focused gate during development.
- `INV-ENG-05` — stop before expanding the declared semantic scope.

## Read set

- `STATE.md`, `ROADMAP.md`, `SYSTEM.md`, and the invariant IDs above.
- `tasks/M37-GUI-V1.md` and `evidence/m37/gui-v1.md` for the implemented
  workflow, accepted engineering evidence, and remaining live acceptance gap.
- `crates/gd-gui/src/main.rs` for UI state, request mapping, workers, plot,
  inspection, and current focused tests.
- `crates/gd-gui/Cargo.toml`, workspace `Cargo.toml`, and `Cargo.lock` for the
  existing egui/eframe feature set.
- `crates/gd-app/src/product.rs` for immutable product request/result and named
  recommendation contracts.

## Write set

Expected production write set:

- `crates/gd-gui/src/main.rs` — navigation, responsive page composition,
  presentation hierarchy, typed selector-matrix state/round-trip, presets, and
  state transitions.
- `crates/gd-gui/src/settings.rs` — the small serializable local settings DTO
  if keeping it separate makes persistence and tests clearer.
- `crates/gd-gui/Cargo.toml` and `Cargo.lock` — enable eframe persistence and
  direct serde use; no new UI framework.

Expected control/evidence write set:

- `tasks/M38-GUI-REDESIGN.md`.
- `STATE.md` and `ROADMAP.md`.
- `evidence/m38/gui-redesign.md` plus bounded visual acceptance artifacts.

Do not edit semantic crates unless the brief is amended after owner review.

## Inputs/evidence

- The user-provided first-launch screenshot is direct evidence of the dense,
  flat form and weak visual hierarchy.
- The user explicitly requires labels before dropdowns, a configuration tab
  with saved paths, and a separate search workspace for locks and allowed
  changes.
- Review requires a visual typed per-slot/per-part editor for Base, Prefix,
  Suffix, Ascended, Component, Augment, and the Relic-only completion bonus.
  The matrix must round-trip through the existing canonical selector grammar;
  raw selectors remain an advanced escape hatch.
- M37 engineering results remain valid and must be retained, including the
  background-worker responsiveness fix and its accepted focused/full gates.
- Full M37 import-to-plot interaction remained acceptance-pending because the
  macOS console was locked. M38 must run that workflow against the redesigned
  interface rather than rewriting or deleting the M37 evidence.

## Preflight

### Current behavior

`gd-gui` is one native `eframe` application. One vertically stacked central
panel contains path configuration, import, encounter assumptions, all policy
controls, search execution, plot, result list, inspection, and raw provenance.
Model loading, character import, and improve run on workers and are polled from
the UI thread. Typed requests and results come from `gd-app`.

eframe persistence is not enabled. The application always starts with empty
paths and contains runtime handles, loaded models, builds, and result state
that must never be serialized as user preferences.

### Relevant types/modules

- `Gui`, `RunState`, `BackgroundTask`, and the existing `draw_*` methods in
  `crates/gd-gui/src/main.rs`.
- `ProductImproveRequest`, `ProductImproveResult`, `ProductAlternative`, and
  `named_recommendations` in `gd-app`.
- `eframe::App`, `CreationContext`, `Storage`, `get_value`, and `set_value`.
- Existing `rfd` native dialogs and `egui_plot` point selection.

### Exact gap

The semantic workflow exists, but the interaction model does not match the
user's tasks. Setup is mixed with per-run controls; allowed changes and locks
are hard to scan; result comparison competes for the same vertical stream; and
restart loses filesystem configuration. Empty domain checkboxes also look like
"nothing allowed" while the current empty selector means unrestricted search,
which is a misleading presentation state that must be made explicit without
changing request semantics.

### Planned files

Use the write set above. Keep lifecycle and request construction in the
existing GUI crate. Prefer small drawing helpers over a new application
architecture, state-management crate, async runtime, or web layer.

### Semantic disposition

- Identical resolved build/context inputs must produce identical evaluator
  numbers: unchanged.
- Legal and policy-feasible universes: unchanged.
- Ranking and reachable search coverage: unchanged.
- Search/build/front/checkpoint schemas and identities: unchanged.
- Evaluator semantic identity and benchmark identity: unchanged.
- Local GUI settings gain a private, version-tolerant persistence record.

### Tests/benchmarks required

- Focused settings round-trip/default/corruption tests.
- Focused page availability and import/search completion transition tests.
- Focused proof that the allowed-domain presentation maps honestly to the
  unchanged `ProductImproveRequest`.
- Focused typed-matrix canonical serialization/parse round-trip with Base,
  Prefix, Suffix, Ascended, Component, Augment, and Relic bonus coverage.
- Focused tests for `Everything`, `Gear + add-ons`, `Add-ons only`, and `Clear`
  preset state plus the derived scope summary.
- Existing request mapping, slot-lock, worker completion, cancellation, and
  plot-selection tests.
- Manual responsive acceptance at wide and narrow window sizes.
- Full accepted project gate only at integration/checkpoint close.

### Explicit non-goals

- Full discovery, manual build construction, or save-file mutation.
- New evaluator, survival, policy, ranking, archive, or confidence formulas.
- A Tauri/web frontend, local server, database, async runtime, state-management
  framework, custom chart framework, or custom font/icon asset system.
- Computing baseline DPS/survival during import through a second evaluation
  path. Metrics appear when the shared improve result supplies them.
- Packaging, installers, auto-update, telemetry, or cloud settings sync.

### Stop conditions

- The redesign requires changing a semantic crate or an undeclared impact
  class.
- Persisting settings would serialize loaded models, builds, operations,
  results, source contents, or credentials rather than path/preferences only.
- The UI cannot represent current selector meaning without silently changing
  the request.
- Responsive composition requires a second frontend framework or broad
  application rewrite.
- A requested value is unavailable from the shared result and would need a
  GUI-only estimate.

## Scope

### 1. Persistent Configuration tab

- Add explicit top navigation for `Configuration`, `Search`, and `Results`.
- Put game-data, character-save/main-skill, and optional owned-inventory paths
  in grouped configuration sections.
- Lay out every control group throughout the application with its label before
  its fields, choices, or actions. Do not use combo-box APIs that place the
  control before its label.
- Derive roll/source mode from owned-source selection and explain it; do not
  expose two controls for the same invariant.
- Save path strings and owned-source preference through eframe's native local
  storage. Use serde defaults so absent or older fields load safely. Invalid
  storage falls back to defaults and remains visible rather than blocking app
  startup.
- Do not persist the main-skill field. It is character/import context, not a
  filesystem preference, and must be resolved from each imported build.
- Never persist runtime/search state.

### 2. Search tab and constraint workspace

- Enable Search only after a character is imported. Successful import moves to
  Search without discarding configuration.
- Use a constraint pane plus a search summary/action pane on wide windows; stack
  those same sections in one scroll view on narrow windows.
- Group encounter assumptions, allowed domains, equipment locks, advanced
  selectors/item locks, change budgets, and work limits by task.
- Make whole-slot `Editable`/`Locked` state scannable. Add a typed matrix with
  one row per equipment slot and columns for Base, Prefix, Suffix, Ascended,
  Component, Augment, and Relic bonus where applicable. Each cell shows whether
  that layer may change; a whole-slot policy lock visibly overrides its cells.
- Make the typed matrix the normal allowed-scope editor. Serialize it in stable
  canonical order to the existing selector grammar and parse that grammar back
  to identical typed state. Invalid advanced text is visible and cannot start a
  search. Raw selector text remains collapsed under Advanced.
- Provide `Everything`, `Gear + add-ons`, `Add-ons only`, and `Clear` presets.
  They update non-slot domains and every applicable matrix cell together. Show
  a concise scope summary with enabled systems, editable cell count, and any
  overriding whole-slot/item locks before Run Search.
- Make unrestricted/all-domain behavior explicit. The visible state and request
  mapping must agree.
- Keep progress, cancellation, errors, and bounded-search language visible.

### 3. Results tab and comparison workspace

- Enable Results only when a product result exists. A completed search moves to
  Results; failure stays on Search and cancellation remains clearly typed.
- On wide windows, show the plot/alternative choices beside a persistent
  inspection pane. Stack them at narrow widths.
- Lead with baseline and selected DPS/survival values and deltas.
- Use the existing damage/balanced/survival named recommendations for concise
  choices, followed by the complete retained alternatives.
- Keep plot legend categories concise: baseline, alternatives, selected.
- Order inspection by required changes, burst/recovery, confidence, then
  collapsed assumptions/provenance.
- Keep selected-build and complete-front save actions visible without changing
  their existing file contracts.

### 4. Consistent product shell

- Add one restrained visual hierarchy using built-in egui styles, spacing,
  grouped frames, and semantic colors.
- Set the initial viewport to `1280x820`, the minimum to `960x640`, and use
  `1050 px` as the explicit breakpoint between split and stacked layouts.
- Keep system fonts and native dialogs. Accessibility labels, keyboard focus,
  readable contrast, visible disabled reasons, and error text are required.

## Acceptance

### A. Restartable configuration

Given valid configured paths, closing and reopening the application restores
the path strings and owned-source preference from native local storage. The
main skill is not restored. Missing, old, or corrupt settings fall back safely.
Loaded data, imported build, search operation, and result are not restored as
if still valid.

### B. Task-oriented navigation

The application opens on Configuration. Search is unavailable with an explicit
reason before import, becomes available after successful import, and receives
focus automatically. Results is unavailable before a result and receives focus
after a completed run. Returning to Configuration or Search does not destroy a
valid result unless an input change actually invalidates it under existing
rules.

### C. Honest constraints

Every control group, including encounter and aggregation, has its label before
its controls. Allowed domains, the typed slot/part matrix, whole-slot locks,
advanced selectors, change limits, and work limits are visually distinct. The
unrestricted/all-domain state is unambiguous, and the resulting request equals
the existing canonical policy/selector mapping.

A representative mixed matrix selection (including Head base, Ring 1
component, Main Hand prefix, an Ascended cell, and the Relic completion bonus)
serializes to canonical selectors, parses back to the same cells, and produces
the same shared request selection. Non-Relic relic-bonus cells are unavailable.
The four presets produce their documented domain/cell sets, and the scope
summary reports them accurately. Advanced raw selectors parse into the matrix;
an invalid raw selector blocks search with a specific error.

### D. Responsive search

At `1280x820`, constraints and search state are visible in separate panes
without excessive empty space. Below the `1050 px` breakpoint, down to the
`960x640` minimum, the same controls stack without clipping, overlap, or
inaccessible actions. Background work never blocks window interaction.

### E. Useful result comparison

The Results view shows the baseline, the retained alternatives, and the
existing named damage/balanced/survival choices on the shared damage-survival
axes. Selecting a plot point, named recommendation, or list row selects the
same candidate and updates DPS/survival deltas, required changes, burst,
recovery, confidence, and provenance from the shared result.

### F. Full live workflow

On the unlocked macOS console, run configuration through data load, character
import, hypothetical or owned improve, cancellation where practical, plot
selection, inspection, and JSON save. Capture wide and narrow views and record
any platform-specific persistence path or dialog limitation. This closes the
remaining M37 interaction gap only if the full redesigned workflow passes.

## Gates

Focused development gates:

- `cargo test -p gd-gui`.
- `cargo check -p gd-gui`.
- `cargo clippy -p gd-gui --all-targets`.
- `cargo fmt --check`.
- Existing focused `gd-app` product tests if request/result use changes.

Integration/checkpoint gates:

- `cargo check --workspace --release`.
- `cargo nextest run --release --profile fast --workspace --all-targets`.
- Workspace documentation gate from `TESTING.md`.
- Unlocked interactive acceptance for scenarios A-F.
- `git diff --check` and final clean-tree/worktree verification.

Do not run long search acceptance concurrently with the full compilation/test
gate.

## Evidence output

Write `evidence/m38/gui-redesign.md` and separate:

- observations: screenshots, viewport sizes, state transitions, storage path,
  commands, and actual test counts;
- interpretation: which interaction defects are resolved;
- decision: accepted layout and persistence behavior;
- remaining unknowns: platform coverage or untested live paths.

Preserve `evidence/m37/gui-v1.md` and its raw artifacts as historical evidence.

## Handoff

- SHA;
- impact classes: `INTERACTION PERSISTENCE`;
- invariants touched;
- before/after workflow;
- files changed;
- focused and checkpoint gates with actual counts;
- evaluator/search/build/front identity disposition;
- evidence and screenshots;
- platform and any remaining selector-matrix limitations;
- `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`.
