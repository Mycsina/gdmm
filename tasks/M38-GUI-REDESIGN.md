# M38-GUI-REDESIGN — usable baseline-improvement desktop workflow

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / ACCEPTANCE-PENDING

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
- `tasks/M37-GUI-V1.md` and [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) for the implemented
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
- [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48), [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48), plus bounded
  visual acceptance artifacts.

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
- The latest user review adds player-facing acceptance for an allocated-skill
  picker, explanatory aggregation help, grammar-backed selector/item-lock
  completion, clear relic-bonus naming, readable scope/freshness/result copy,
  and actionable unsupported-calculation errors. These are presentation and
  workflow requirements; shared search/evaluation semantics remain
  authoritative.
- Skill-icon reverse engineering and runtime implementation are complete for
  the current game data. [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) records the save-skill
  `skillUpBitmapName` to installed `resources/UI.arc` entry mapping, a corpus
  census, and decoded hashes. The GUI reads the configured installation at
  runtime and does not bundle extracted game assets. Full live GUI acceptance
  remains pending.
- Live-save import diagnostics found a separate item-model/legality blocker for
  `prefixunique` and Waist Woven Cord affixes. Its tracked read-only evidence is
  [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149). That blocker is `WAITING_FOR_EVIDENCE`
  for a future `MODEL`/`LEGALITY` task and is not permission to add a GUI import
  workaround or broaden M38 semantics.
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
changing request semantics. The user review also found a typed main-skill field
instead of a save-derived picker, aggregation choices without explanations, no
selector/item-lock completion, an unexplained `Relic+` lock, a selector Apply
button overlapping the search summary, scope copy that suggests gear changes
when only add-ons are mutable, a noisy successful-import freshness message, a
bounded-search disclaimer in setup, and an internal confidence-gate error
shown as product copy. The updated acceptance below makes each issue testable.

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
- Focused picker test proving choices come from the imported character's
  allocated skills and preserve canonical paths/ranks; verify icon assignment
  against reverse-engineering evidence before accepting icon coverage.
- Focused tests for aggregation labels/tooltips against each shared enum value,
  selector and item-lock completion sources/validation, and multiline selector
  apply layout at minimum and wide viewport sizes.
- Focused installed-archive icon tests for path mapping, TEX v2 DDSR decoding of
  BGRA32 and BGR24, and texture-cache reuse; visually verify allocated-skill
  icons in the picker. Use generated test bytes rather than copied game assets.
- Focused copy/state checks for scope summaries, quiet freshness, Results-only
  bounded-search explanation, and structured unsupported-calculation details.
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
  framework, custom chart framework, or generic hand-authored icon set. Skill
  icons come from the user's installed game data at runtime.
- Computing baseline DPS/survival during import through a second evaluation
  path. Metrics appear when the shared improve result supplies them.
- Packaging, installers, auto-update, telemetry, or cloud settings sync.

### Stop conditions

- The redesign requires changing a semantic crate or an undeclared impact
  class. In particular, the live-save `prefixunique`/Waist affix issue stays
  outside M38 and must be handled by a separate `MODEL`/`LEGALITY` task.
- Persisting settings would serialize loaded models, builds, operations,
  results, source contents, or credentials rather than path/preferences only.
- The UI cannot represent current selector meaning without silently changing
  the request.
- The installed `UI.arc` is missing or the referenced skill texture cannot be
  decoded according to the verified TEX layout. Keep the readable skill name
  and report the missing icon; do not substitute a guessed or generic icon.
- Selector or item-lock completion cannot explain the referenced game item or
  its effect from loaded data/parser contracts. Stop and report the missing
  source instead of inventing a description.
- The shared confidence report does not identify the unsupported effect and
  reason needed by the player-facing error. Do not fabricate a GUI-only cause;
  request a separately scoped shared-boundary change before claiming acceptance.
- Responsive composition requires a second frontend framework or broad
  application rewrite.
- A requested value is unavailable from the shared result and would need a
  GUI-only estimate.

## Scope

### 1. Persistent Configuration tab

- Add explicit top navigation for `Configuration`, `Search`, and `Results`.
- Put the game-data path, character-save path, save-derived main-skill picker,
  and optional owned-inventory path in grouped configuration sections. Populate
  the picker from skills allocated in the selected save; do not ask the user to
  type a skill name or canonical path.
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
- After reading the selected save, offer a main-skill picker populated only
  from its allocated abilities. Each choice uses a readable in-game name and
  shows mastery and rank; the canonical path is secondary detail, not text the
  player must type. Show the exact game icon identified by the skill's verified
  `skillUpBitmapName`, read from the configured installation's `resources/UI.arc`
  at runtime. Cache decoded native textures for the session; do not bundle
  extracted game artwork or substitute guessed/generic icons.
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
  search. Raw selector text remains a multiline editor under Advanced, with its
  Apply action and search summary kept in separate layout regions so resizing
  cannot overlap them.
- Provide keyboard- and pointer-accessible completion while editing canonical
  selectors and required-item fragments. Suggestions come from the shared
  selector grammar and currently loaded game data; each explains the slot or
  layer it targets and the resolved item's name/effect. Validate complete
  selectors on apply, show the invalid fragment and reason, and keep item-lock
  completion separate from change-scope completion. Never silently rewrite an
  unrecognized path or fragment.
- Label the `Relic+` matrix cell `Relic completion bonus` everywhere. Explain
  that it permits changing the bonus attached to the equipped Relic; it is not
  a second relic slot or an item-wide lock. It is available only on Relic.
- Explain each scenario aggregation choice in plain language with adjacent
  help: weighted average combines profile DPS by their weights; geometric mean
  penalizes low and zero-scoring profiles; worst profile uses the lowest
  profile score; CVaR 20% averages the lowest weighted fifth; primary with
  floor scores the selected primary profile while applying the configured
  minimum to every other profile. Labels/help must map to the existing enum
  without changing calculations.
- Provide `Everything`, `Gear + add-ons`, `Add-ons only`, and `Clear` presets.
  They update non-slot domains and every applicable matrix cell together. Show
  a concise scope summary with enabled systems and any overriding whole-slot or
  item locks before Run Search. Do not show editable/frozen equipment-cell
  counts; describe the search as one that may change the build.
- Make unrestricted/all-domain behavior explicit. The visible state and request
  mapping must agree.
- Describe scope in player language, e.g. `This search may change your build`,
  followed by enabled systems and locked items/slots. Do not summarize an
  add-ons-only preset as if it can change equipment.
- Keep progress and cancellation visible. Explain bounded five-preference
  search and its lack of a global-optimum guarantee in Results, alongside the
  returned alternatives, rather than in Search setup.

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
- A successful import has no noisy `save matches character` freshness banner.
  Show a freshness warning only when the selected save/build changed since
  import and the user needs to re-import before running or inspecting a result.
- Replace internal confidence gate wording with a structured, player-facing
  explanation when no result can be produced: state that recommendations were
  withheld because a named effect is not modeled well enough to compare builds,
  identify that effect in plain language, and offer the technical game record
  and reason under expandable details. Do not expose phrases such as `headline
  confidence`, `unsupported baseline`, or `product result withheld` as the
  primary message. Keep the existing fail-closed behavior.
- Put the bounded five-preference/no-global-optimum note here, next to the
  result and alternatives, rather than in Search setup.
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
summary reports enabled systems and locks without editable/frozen equipment-cell
counts. Advanced raw selectors parse into the matrix;
an invalid raw selector blocks search with a specific error. The multiline
editor stays separate from the search summary at both supported widths.
Canonical selector and item-lock completion shows grammar-backed choices,
human-readable item names/effects, and the selector layer; malformed fragments
remain visible with a specific reason and are not applied.

The scope summary says that the search may change the build and lists enabled
systems and locks accurately, without equipment-cell counts. It never implies
that an add-ons-only preset can replace gear. Successful imports show no
redundant freshness message; stale input gets a clear re-import action. Search
setup contains no global-optimum disclaimer. Results explain the
five-preference bound without claiming global optimality. If a blocking
unsupported effect prevents a result, the player sees
a plain-language explanation and the named affected effect; technical
record/reason are available in details while the fail-closed rule stays intact.

### D. Skill picker and explanations

The main-skill picker contains only abilities allocated in the imported save;
it shows readable skill and mastery names plus rank without requiring a
canonical path. It reads each icon through its verified game-data reference
from the configured `resources/UI.arc`, decodes the supported texture formats,
and reuses cached native textures. It does not bundle extracted game assets or
use guessed icons. Evidence verifies Grenado's
`records/skills/playerclass02/grenado1.dbr` field
`skillUpBitmapName = ui/skills/icons/class02/skillicon_grenado1_up.tex` maps to
`skills/icons/class02/skillicon_grenado1_up.tex` in the installed `UI.arc`
after stripping the leading `ui/`. The mapping research is complete and
tracked in [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48); runtime extraction, decoding, and
cache are implemented. Visual live acceptance remains pending.
Each aggregation choice has help describing the current shared calculation in
player terms. The Relic matrix cell is named and explained as the equipped
Relic's completion bonus.

### E. Responsive search

At `1280x820`, constraints and search state are visible in separate panes
without excessive empty space. Below the `1050 px` breakpoint, down to the
`960x640` minimum, the same controls stack without clipping, overlap, or
inaccessible actions. Background work never blocks window interaction.

### F. Useful result comparison

The Results view shows the baseline, the retained alternatives, and the
existing named damage/balanced/survival choices on the shared damage-survival
axes. Selecting a plot point, named recommendation, or list row selects the
same candidate and updates DPS/survival deltas, required changes, burst,
recovery, confidence, and provenance from the shared result.
The five-preference and no-global-optimum explanation is shown beside the
results.

### G. Full live workflow

On the unlocked macOS console, run configuration through data load, character
import, hypothetical or owned improve, cancellation where practical, plot
selection, inspection, and JSON save. Capture wide and narrow views and record
any platform-specific persistence path or dialog limitation. The verified
current-save import issue in [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149) is a separate
`WAITING_FOR_EVIDENCE` item: exact-save acceptance cannot pass until a dedicated
`MODEL`/`LEGALITY` task resolves prefixunique and Waist Woven Cord affix
applicability. It does not authorize M38 to patch import/model semantics. The
remaining GUI workflow may use a known-supported save fixture, with that
limitation stated explicitly.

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
- Unlocked interactive acceptance for scenarios A-G.
- `git diff --check` and final clean-tree/worktree verification.

Do not run long search acceptance concurrently with the full compilation/test
gate.

## Evidence output

Write [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) and separate:

- observations: screenshots, viewport sizes, state transitions, storage path,
  commands, and actual test counts;
- interpretation: which interaction defects are resolved;
- decision: accepted layout and persistence behavior;
- remaining unknowns: platform coverage or untested live paths.

Preserve [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) and its raw artifacts as historical evidence.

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

## Integrated checkpoint

The player-facing implementation is merged on `main` through `2f0fb9b`
(`redesign native GUI workflow`), `2d48011` (`extend M38 player UX acceptance`),
and `b2f6269` (`make M38 controls player-facing`). Follow-up implementation
commits include `4dc2c9b`, `70e50d2`, `2026a47`, and `ea023de`.

Final engineering gates passed: workspace release nextest reported 1,320
passed and 69 skipped; the focused integration run reported 656 passed and 52
skipped. The focused GUI/application gates reported 53 GUI and 27 application
tests before merge. Workspace release check, formatting, documentation, and
Clippy passed. Code reviews approved the integrated changes. These gates do not
replace manual GUI acceptance.

The verified icon mapping and installed-archive implementation are recorded in
[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48). Exact-current-save acceptance remains blocked by
the separate `prefixunique` and Waist Woven Cord applicability issue in
[the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149); no M38 semantic workaround was made.
The release GUI binary builds and launches, but the required live interaction
acceptance could not be completed because `@oai/sky` Computer Use requires
`NODE_REPL_TRUSTED_SERVICES`, which is unavailable in the current environment.
Therefore M38 is `IMPLEMENTED / ACCEPTANCE-PENDING`, not complete. Run the full
workflow with Computer Use available against a supported save, then repeat on
the current save after the separate import blocker is resolved.

## Live acceptance attempt — 2026-09-21

Computer Use was available for this run, superseding the tooling limitation
above. The installed Steam data loaded and
`fixtures/import/sorcerer_v11_fixture.gdc` imported with Grenado (`12/16`)
selected from the save-derived attack picker. The picker visibly showed the
three available attacks with icons. Hypothetical/nominal searches used the
requested Gear + Ascended + Components + Augments + Devotions scope with
Skills and Attributes locked, first at 128 evaluations/30 seconds and then at
512/60. A targeted Gear-only 512/60 pass preserved the item-layer cells while
locking Devotions, Skills, and Attributes. All three completed with the
baseline only (155,707 practical DPS; 300.0 seconds survival) and zero retained
alternatives. No candidate selection, comparison details, or item-change
inspection was available. See [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) and
[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) for exact limits and screenshots.

The complete-front JSON action saved a temporary valid `gdmm-front-v1` file
with a baseline and zero improvements; it was deleted after validation. The
selected-build action did not open a save dialog because no recommendation was
selectable. Sky captured the app at 1199x768 and edge drags did not resize it,
so 960x640 acceptance could not be attempted. M38 remains
`IMPLEMENTED / ACCEPTANCE-PENDING`; exact-current-save and exact-owned evidence
remain separate.

## M42 live acceptance update — 2026-09-26

This supported-save run supersedes the 2026-09-21 interaction results above,
but does not close M38. The supported Sorcerer fixture imported with Canister
Bomb selected. Two GUI runs each retained one alternative. Plot/table and
recommendation selection, comparison and inspection, old/new Head previews,
complete-front and selected-build JSON saves, and settings/path persistence
after restart passed. The stacked Search and Results panes remained scrollable
at 961x769. Exact 960x640 and transitions among distinct alternatives remain
untested. M38 stays `IMPLEMENTED / ACCEPTANCE-PENDING`; exact-current-save
import/legality and exact-owned evidence remain separate. See
[[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48)](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48).
