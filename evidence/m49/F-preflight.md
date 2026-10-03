# F coherent GUI preflight

Status: read-only source and M48 evidence review. No GUI launch, production
change, model/data load, search, or test run in this preflight.

## Scope and current evidence

Package F is `INTERACTION` only. It owns the existing native `gd-gui` layout,
picker, preview, error-copy, and results presentation; evaluator formulas and
confidence are outside F (`tasks/M49-PRODUCT-CORRECTNESS-PLAN.md:483-532`).
M48's observations are genuine GUI evidence at the ordinary 1280-ish viewport,
but the exact 960x640 viewport was not reached, and the GUI's accepted window
size / scale was not established (`evidence/m48-product-audit/gui/access-and-source-observations.md`,
Runtime identity and access). M44's redesigned paper-doll acceptance also
remains open; its evidence is not a substitute for M49 captures (`STATE.md`,
M44 acceptance status).

The current app uses a top navigation panel and one vertically scrolling
central page (`crates/gd-gui/src/main.rs:4779-4803`). Its native initial inner
size is 1280x820 and minimum is 960x640 (`main.rs:6432-6437`); this does not
prove exact client dimensions or scale. Capture actual client/window size and
scale at each requested 1280x852, 1225x768, 960x768, and 960x640 viewport.

## Confirmed causes and bounded repair seams

**Build layout.** The Build page draws the paper-doll editor, then the
`Search locks and allowed changes` frame in the same page flow
(`main.rs:2686-2688, 2995-3029, 3599-3641`). The paper doll is a fixed-size
664x428 design scaled to width (`main.rs:3049-3068`), while its selected-layer
editor is placed in fixed artwork-relative rectangles (`main.rs:3069-3131`).
At the M48 capture, the scope frame and bottom Apply/Discard controls visibly
overlaid the paper-doll's lower slots (`access-and-source-observations.md`,
Build editor and item selection; screenshot `03-build-wide-1280x852.jpg`). The
source-owned seam is the composition among `draw_manual_equipment`,
`draw_scope`, and the terminal validation/actions in `draw_build_editor`;
whether the collision persists at current runtime/scales is not independently
reproduced here. The bounded repair is to give equipment, scope, and draft
actions distinct layout regions with intentional scrolling, then prove all 14
slots and actions reachable at each exact viewport. Preserve the existing
global and per-layer locks and their separate state.

**Picker slot context and layer cues.** Picker headings correctly capture the
requested target slot and layer (`main.rs:3330-3348`), and candidate admission
uses target slot/base compatibility (`main.rs:6012-6103`). However, row labels
render each candidate's stored `item.slot` (`main.rs:3374-3402`), which M48
showed as `Ring 1` while editing Ring 2 and as `Amulet` while picking a Ring 2
prefix (M48 GUI observation record, Build editor and item selection). These
are source-slot/classification labels, not the current target context. Render
the requested slot/layer in the row and preserve a concise compatibility
explanation where the base-affix predicate permits the candidate. The selected
editor currently draws the equipped base item's icon for every non-base layer
(`main.rs:3278-3312`); M48 observed the same Head/Ring base icon repeated for
prefix/suffix/Ascended/component/augment. The picker also substitutes a
placeholder keyed by `item.slot` when the row item's icon is unavailable
(`main.rs:3432-3455`). Use the selected layer's actual icon when available and
otherwise use a clear layer-specific cue; keep empty prefix/suffix actions
visible (`main.rs:3293-3303`). Existing path lookup already traverses each
layer family, so name preview can remain tied to the actual selected record
(`main.rs:6311-6325`).

The picker preview correctly says that row stats are record values, not final
rolled values (`main.rs:3349-3418`), and selected Results changes construct
old/new names from the corresponding build (`main.rs:6201-6248`). Keep that
record-only caveat and do not manufacture exact-roll tooltips. The expanded
item detail currently prints raw stat vocabulary keys (`main.rs:6126-6143`);
M48 observed `characterManaRegen`, `offensiveFireModifier`, etc. in the
Aetherfire preview. Primary player text should use readable labels; technical
record keys can remain in an explicitly technical disclosure. `item_display_name`
returns localized name text verbatim and has only a DBR fallback
(`main.rs:6285-6300`). Although the Aetherfire example has no visible markup,
the broader M48 report records `^kPrismatic Diamond`
(`evidence/m48-product-audit/REPORT.md:52`). Strip or translate game markup at
the shared display boundary and verify that example in the current runtime.

**Results plot and capped score.** The plot puts the encounter-specific title
on the y axis (`main.rs:4174-4182`); the M48 screenshot's vertical title
overlaps left-axis tick labels (GUI observation record, Search and current
error state; screenshot `15-results-baseline-only-1280x852.jpg`). Use a short
axis label and put the encounter title outside the plotting area, or reserve
enough left margin, then check tick/title separation at wide and narrow layouts.
The plot and table format survival as an ordinary number / seconds
(`main.rs:4147-4242`), while survival scoring is capped at the 300-second
horizon (`gd-survival/src/lib.rs:74-78,1739`; M48 observed exactly `300.0s`).
At the UI boundary label the horizon value as capped / `≥ 300 s` and explain
the cap; do not alter evaluation or imply unbounded time-to-death. Existing
inspection already shows baseline deltas, confidence, burst/recovery, and
required changes (`main.rs:4255-4385`); current M48 did not retain an
alternative, so old/new hover and synchronized alternative inspection remain
unobserved.

**Errors and recovery.** `set_error` stores only one display string and clears
`technical_error` (`main.rs:2167-2176`). Save read and game-data load failures
currently interpolate low-level errors directly into the display copy
(`main.rs:1780,1807`), and Configuration renders the error inline without a
Technical details block (`main.rs:2627-2637`). M48 confirmed missing and
truncated saves separately, but the displayed messages included filesystem
paths/OS details and block parser details (`access-and-source-observations.md`,
Live invalid and corrupt save checks). Use typed/user-facing recovery copy for
missing or unreadable save, corrupt/truncated save, missing game data, invalid
draft, unresolved inventory, stale source, and unsupported mechanic; put path,
OS, parser, and record internals in Technical details. Unsupported headline
mechanics already receive localized user-level explanation plus technical
record details on Search (`main.rs:2178-2229,4025-4028`). The M48 unsupported
Thermite Mine message remained visible after navigating back to Configuration
and Build, so stale errors need operation/page-scoped clearing or dismissal
when the relevant operation recovers. No single typed error taxonomy is
currently evident from `set_error`; keep product text keyed to the actual
failure class rather than parsing arbitrary error strings.

## Minimum write set and proof

The minimum production write set is `crates/gd-gui/src/main.rs`: layout
composition (`draw_build_editor` / `draw_manual_equipment` / `draw_scope`),
picker row and selected-layer rendering (`draw_item_picker` /
`draw_selected_equipment` / `draw_item_icon`), item display/technical detail,
error presentation, and Results labels/plot. Verify presentation through actual
runtime interaction and captures; do not add label, copy, or formatting tests.
`crates/gd-gui/src/settings.rs` already round-trips the persisted paths and
source choice and falls back on corrupted settings (`settings.rs:3-27,49-63`);
F needs isolated-storage restart acceptance, not a settings schema change
unless that manual proof exposes a defect. Do not change game assets or GUI
technology.

Manual acceptance remains separate from source/unit checks:

- At exact 1280x852, 1225x768, 960x768, and 960x640, record actual client and
  window dimensions plus scale, then navigate to all 14 slots and verify no
  clipped/overlapping layer or action control.
- At 1280x852, complete a supported import/search with a real retained
  alternative, select via plot and list, inspect baseline deltas/confidence/
  changes, and hover both old and selected item layers. Exercise keyboard
  navigation, picker filters/selection, locks, error cases, cancellation and
  stale results, and settings restart persistence in isolated storage.
- At 960x640, repeat visibility, Ring 2 picker context, layer/whole-slot/global
  lock behavior, Results selection/inspection, plot tick/title separation, and
  old/new layer identity hover using a genuine pointer-capable session.
- Keep visual acceptance and workflow acceptance distinct. Missing/truncated
  inputs and recovery must be demonstrated; do not substitute wording tests or
  screenshots from M42/M48 for current runtime evidence.

No runtime, pointer, resize, workflow, or persistence proof was attempted in
this preflight. The bounded root causes are source-visible, but exact narrow
viewport behavior, localized-name markup, supported end-to-end alternative,
pointer hover, and cancellation/recovery remain manual proof obligations.
