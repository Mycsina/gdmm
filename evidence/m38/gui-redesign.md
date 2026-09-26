# M38 GUI redesign evidence

## Observations

- The production diff is limited to `gd-gui`, its dependency lockfile, and this evidence report. It does not edit evaluator, model, legality, policy, ranking, or search code.
- Configuration, Search, and Results are separate pages. Search remains unavailable until import, Results remains unavailable until a result, successful import moves to Search, and a completed run moves to Results.
- Native eframe storage serializes only five path strings and the owned-source preference. The main skill, loaded model, imported build, operation, result, and selection are excluded.
- The allowed-change editor is typed state with 15 equipment rows and Base, Prefix, Suffix, Ascended, Component, Augment, and Relic-bonus columns. Relic bonus is available only for the Relic row. Whole-slot locks remain canonical `UserPolicy` locks and override selected cells.
- Visual launch at the 1280x820 default showed the Configuration form as three bounded groups with labels before fields. A temporary, reverted preview state showed the wide Search layout with encounter/scope controls on the left and the complete lock matrix plus generated summary on the right. No preview-only code remains in the tree.
- A narrow-window resize attempt could not be attributed reliably because an older release GUI process was already open. The 1050-pixel branch is implemented against the current central-panel width, but narrow live composition remains to be confirmed in final acceptance.
- The full real-data import, improve, Results inspection, persistence restart, and JSON-save workflow was not performed in this worktree. It remains an owner-console acceptance item.

## Automated evidence

- The initial M38 implementation passed `cargo test -p gd-gui` (18 tests),
  workspace release check, fast workspace nextest (1,265 passed, 68 skipped),
  workspace doc tests, formatting, Clippy, and `git diff --check`. These counts
  predate the final identity/freshness and accessibility fixes below.

Post-review verification on the current implementation:

- `cargo test -p gd-gui`: 27 passed, 0 failed.
- `cargo check -p gd-gui`: passed.
- `cargo clippy -p gd-gui --all-targets`: passed. It reports existing
  dependency warnings and GUI test-initializer suggestions; no errors.
- `cargo fmt --all -- --check`: passed.
- `git diff --check`: passed.
- The workspace release check, workspace nextest, workspace doc gate, and
  interactive acceptance were not rerun after these final fixes. The earlier
  workspace counts above are retained as prior-snapshot evidence only.

M38 branch save-identity review at `fa70d85`:

- Current player-save bytes are SHA-256 checked only on Search entry/start,
  Results entry, and save actions. A changed or unreadable save invalidates the
  imported build and result with a visible re-import reason; the update loop
  does not hash files.
- Owned result snapshots require their `player.gdc` source fingerprint to
  equal the imported character-save digest. Request and live collector
  fingerprints are checked before search admission, on Results refresh, and
  again before saving.
- Whole-slot checkboxes have unique accessible names such as
  `Head — lock all layers`, while the compact matrix shows no repeated visible
  checkbox text.
- `cargo test -p gd-gui`: 33 passed, 0 failed. `cargo check -p gd-gui`,
  `cargo clippy -p gd-gui --all-targets` (with existing warnings), formatting,
  and `git diff --check` passed after these fixes. No new live or workspace
  release acceptance was performed.

Focused tests cover settings round-trip/corruption/default behavior, exclusion
of runtime and main-skill state, import-to-Search navigation, mixed matrix
canonical round-trip, Relic-bonus applicability, all four presets, generated
lock summaries, invalid advanced selectors, request policy mapping, lock
precedence, cancellation bundle retention, plot hit selection, unique matrix
accessibility names, inventory edits that stale the input snapshot without
discarding the imported build, in-place player-save replacement in both source
modes, unreadable and unchanged save checks, and imported-save/source-digest
binding.

M39 worker-resolution integration update (supersedes the request-time source
collection behavior described above):

- GUI requests pass owned-source paths to the application worker without
  collecting inventory on the UI thread. On completion, the worker's source
  fingerprints bind the result snapshot only when `player.gdc` matches the
  imported character-save digest. Async source refresh checks those
  fingerprints again on Results entry and before saving; no per-frame file
  hashing is used.
- `cargo test -p gd-gui`: 35 passed, 0 failed. `cargo check -p gd-gui` and
  `cargo fmt --all` passed. No workspace release or live acceptance was
  performed as part of this integration.

Async freshness follow-up (supersedes the synchronous player-save check noted
in the earlier branch save-identity review):

- Search entry/start, Results entry, and save actions now request one
  coalesced background freshness task. File reads, source collection, and
  hashing run on its worker thread; the UI update loop only polls the result.
- Both hypothetical and owned modes compare current `player.gdc` bytes with
  the imported digest. Changed or unreadable saves invalidate the imported
  character and results with a re-import reason. Owned inventory fingerprints
  are checked with the same freshness result, while the application worker
  still resolves sources again for the search itself.
- Tests verify unchanged, replaced (both modes), and unreadable saves,
  coalescing, worker-thread execution, and deferred search handling.
- `cargo test -p gd-gui`: 36 passed, 0 failed. `cargo check -p gd-gui`,
  `cargo clippy -p gd-gui --all-targets`, formatting, and `git diff --check`
  passed. Existing dependency and test-initializer warnings remain. No
  workspace release or live acceptance was performed.

Owned-source freshness scope correction:

- Search entry/start hashes only the current player save. Owned inventory
  collection for search remains in the application worker, whose returned
  fingerprints bind the completed snapshot.
- Results and Save checks hash the player save once, then collect transfer,
  GDIA, and envelope fingerprints. The collector does not reread the player
  save; an error from another source blocks freshness without triggering a
  second player-save read.
- Call-count tests show StartSearch skips owned-source collection and
  ResultsPage plus both Save actions invoke it once. `cargo test -p gd-gui`:
  38 passed, 0 failed. Coalesced Results checks upgrade a pending Search
  digest check. Focused check, Clippy, formatting, and diff checks are
  recorded with the implementation commit; no live/workspace gate was run.

## Interpretation

The redesign removes the single vertically stacked request form and presents the product as setup, constrained search, and comparison. Visible allowed-change state now maps through the existing selector parser, while locks continue through the existing `UserPolicy`; the GUI does not create another semantic path. Raw selectors, budgets, provenance, and hashes are progressively disclosed.

## Decision

Keep native `eframe`/`egui`. The original failure was hierarchy and state presentation. Tabs, responsive panels, native storage, the existing plot, and AccessKit are sufficient without adding a web runtime or IPC boundary.

## Remaining unknowns

- Confirm the stacked Search and Results layouts at 960x640 on the final binary.
- Confirm explicit Save settings and automatic close persistence across restart on macOS.
- Run real game-data load, character import, bounded improve, cancellation, recommendation/plot/table selection, detailed inspection, and both JSON save actions.
- Capture final wide and narrow screenshots only after those checks pass.

Recommendation: `WAITING_FOR_EVIDENCE` until the final unlocked live workflow passes. The implementation and focused gates are merge-ready for integration review.

## M38 player-facing UX follow-up

The earlier statement that the production diff is limited to `gd-gui`, its
dependency lockfile, and this report describes the initial GUI redesign only.
It is superseded for the player-facing UX follow-up: that change also updates
`gd-app/src/product.rs` and `gd-app/src/lib.rs` to carry typed unsupported
baseline-effect context to the GUI. The change only affects error typing and
presentation; evaluator numbers and search semantics remain unchanged. See
[`player-ux.md`](player-ux.md) for the follow-up implementation and gates.

## Live acceptance attempt — 2026-09-21

### Observations

- Current `main` and `origin/main` both resolved to `12cfc68324277ce4e0895cab3a3f68c329c7c7f6` before the documentation-only worktree was created. The isolated release GUI built successfully.
- A temporary minimal `.app` wrapper was needed for Sky accessibility. The installed Steam data directory loaded. The supported `fixtures/import/sorcerer_v11_fixture.gdc` save exposed Canister Bomb, Flashbang, and Grenado in the save-derived picker; Grenado `12/16` was selected and import moved to Search. The picker screenshot shows the icons.
- The broad hypothetical/nominal scope allowed Devotions and all equipment item layers (Base, Prefix, Suffix, Ascended, Components, Augments, and Relic completion bonus); Skills and Attributes were locked. At 128 evaluations/30 seconds, Results contained only the baseline: 155,707 practical DPS and 300.0 seconds survival. No alternatives were retained.
- The same scope at 512 evaluations/60 seconds also returned baseline only. The targeted Gear-only 512/60 run with Devotions, Skills, and Attributes locked returned baseline only again. No additional search was run after that.
- The Results plot showed the baseline point and values. Its hover displayed the baseline coordinates; the inspection pane remained at “Select a recommendation, plot point, or table row.” The selected-build Save action did not open a dialog without a selected alternative.
- The complete-front Save action wrote a temporary JSON file through the GUI. Python's standard JSON parser accepted it; its format was `gdmm-front-v1`, kind `improvement`, with a baseline and zero improvements. The temporary JSON was then deleted. No selected-build JSON could be produced.
- Sky screenshots measured 1199x768. Drag attempts at the visible lower-right and right edges did not resize the window; those locations were at the capture boundary/scrollbar. The 960x640 layout could not be reached in this environment.

### Interpretation and disposition

The supported fixture imports and reaches Results, and the save-derived Grenado picker is visibly usable. The requested result inspection could not proceed because every bounded search retained zero alternatives. This leaves named-recommendation/list/alternative plot consistency, burst/recovery, required-change, confidence, energy-sustain, and item-hover acceptance unverified. M38 remains `IMPLEMENTED / ACCEPTANCE-PENDING`; the exact-current-save `prefixunique`/Waist legality issue and exact-owned inventory remain separate.

The installed binary and acceptance screenshots are under the ignored
`target/m38-gui-acceptance/m41-20260921/` directory. Relevant captures include
`02-save-skills.png`, `03-import-result.png`, `05-search-budget.png`,
`09-results-current.png`, `11-search-budget-512-60.png`,
`14-targeted-gear-scope.png`, `15-targeted-budget-512-60.png`, and
`17-gear-only-result.png`. This run does not supersede M37 history or claim
exact-current-save or owned-source acceptance.

## Live acceptance update — 2026-09-26

The supported Sorcerer fixture imported with Canister Bomb selected. Two GUI
runs each retained one alternative. Alternative selection and inspection,
old/new Head hovers, both JSON save actions, and path/preference restart
persistence passed. Search and Results stacked and remained scrollable at
961x769; exact 960x640 and transitions among distinct alternatives remain
untested. This supersedes the 2026-09-21 zero-alternative result for the
supported fixture only. Exact-current-save legality and exact-owned inventory
remain separate. Full details and raw artifacts are indexed in
[`../m42/gui-acceptance.md`](../m42/gui-acceptance.md).
