# M44 — native manual build editor

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / LIVE-INTERACTION-PENDING

## Scope and preflight

Add a native egui workflow to create a blank draft or import a character, edit
its complete canonical build manually, inspect legal item choices, and define
which baseline layers an improvement search may change. The current native GUI
only imports a player save and searches from that imported build; its equipment
matrix selects optimizer change domains but cannot edit equipped values.

Impact class: `INTERACTION`. No model, legality, policy, evaluator, ranking,
search, persistence schema, or evaluator identity change is authorized.

### Current behavior

- Configuration inspects a save and imports it with a chosen invested attack.
- `Gui::build` is `Option<Build>` and serves as the imported search baseline.
- `ScopeMatrix` represents per-slot Base, Prefix, Suffix, Ascended, Component,
  Augment, Relic bonus and global Skills, Devotions, Attributes selections. It
  round-trips through canonical `--only` selectors.
- `locked_slots` freezes all gear/add-on layers for a slot. There is no
  independent baseline lock for each item layer.
- `Build::default()` exists but is not a usable blank player build: it has an
  invalid duplicate class pair and level zero, and no skill allocation or main
  skill. Shared `BuildValidator` owns build legality; the app/search boundary
  performs ordinary centralized checks.
- The loaded model exposes player-usable base items, exact item eligibility
  helpers, devotion data, skill trees, sparse item stats, localization and DBR
  records. M41 provides localized item names and a tooltip preview, but it
  deliberately omitted numeric stat rendering.

### Relevant implementation

- `crates/gd-gui/src/main.rs`: `Gui`, `ScopeMatrix`, import, request mapping,
  search UI, item catalogs, icon decoding, M41 preview helpers, and GUI tests.
- `crates/gd-model/src/build_spec.rs`: ordinary `Build` and gear layers.
- `crates/gd-model/src/validation.rs`: shared `BuildValidator`.
- `crates/gd-model/src/items.rs`: `affix_reachable`,
  `ascended_affix_allowed_on`, `addon_matches_item`,
  `relic_bonus_matches_item`, slot and usability helpers.
- `crates/gd-model/src/charsheet.rs`: canonical skill and attribute budgets.
- `crates/gd-model/src/devotions.rs`: existing devotion records and rules.
- `crates/gd-app/src/product.rs`: typed improve request and result boundary.

### Exact gap and plan

Add a Build page with two entry paths: start a blank draft or import the current
character. Blank setup selects a distinct mastery pair and level; the editor
then exposes point allocations, a main-skill choice, attributes, legal
constellations, and all equipment layers. Edits remain drafts until applied;
applying them commits a new ordinary `Build` baseline and invalidates prior
results and source-dependent request snapshots.

Render the equipment as a responsive text-first grid of slot cards. Each card
shows the current localized item, editable Base/Prefix/Suffix/Ascended/
Component/Augment/Relic-bonus rows, and independent "allow search changes"
locks. One searchable picker shows localized names, available installed item
icons, requirements, and item-record stat values with a clear note that these
are not final rolled build values. Prefix/Suffix empty choices are available
only when the selected base can legally carry affixes. Changing a base clears
inapplicable dependent layers. Relic bonus applies only to a matching Relic.

Keep optimizer scope separate from manual values: checked layer/global controls
map through the existing canonical selector grammar; locks are relative to the
committed manual baseline. Lock all locks every equipment layer and the
Attributes/Devotions/Skills globals; Unlock all reverses that. Advanced selector
input continues to parse into the same scope state. The existing whole-slot
freeze control remains available alongside the new independent layer controls.

Search is enabled only for a committed build that passes the shared
`BuildValidator`, has a valid selected main skill, and satisfies existing GUI
request checks. Invalid drafts remain editable and show validation messages.
Item choices are filtered using the existing model predicates; the GUI does
not define alternate legality.

### Invariants and evidence

- `INV-INT-01`, `INV-INT-02`, `INV-INT-03`, `INV-INT-04`.
- `INV-SEM-01`, `INV-SEM-03`, `INV-SRCH-01`, `INV-SRCH-07`.
- `INV-ENG-03`, `INV-ENG-05`.
- Current GUI contracts and limitations: `tasks/M38-GUI-REDESIGN.md`,
  `tasks/M41-RESULT-ITEM-PREVIEWS.md`, `tasks/M42-GUI-ACCEPTANCE.md`, and
  `STATE.md` at base commit `00ddf24`.

### Planned files

- `crates/gd-gui/src/main.rs` — workflow state, editor, selection filters,
  draft application, validation gate, and focused tests.
- `tasks/M44-MANUAL-BUILD-EDITOR.md` — this scope/preflight and final handoff.
- [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) — engineering and live acceptance
  evidence, if interactive environment permits.

### Tests and acceptance

- Build draft defaults and class-pair changes preserve only compatible
  allocations and never leave an invalid main-skill selection.
- Skill and attribute allocations map to ordinary `Build` fields and obey
  shared budgets; devotion selection round-trips through the shared validator.
- Item picker choices use exact slot/base applicability predicates, base edits
  clear illegal dependent layers, and Relic completion bonuses remain matched.
- Stats, icons, empty placeholders, and fallback item names render from loaded
  model data without model changes.
- Each gear layer and each global lock affects only its corresponding
  `ScopeMatrix` cell; Lock all/Unlock all round-trip through canonical selectors
  without changing the committed build.
- Invalid drafts cannot start Search. Applying an edited draft invalidates any
  prior result/snapshot and search evaluates the new committed baseline.
- Run focused `cargo test -p gd-gui`, `cargo check -p gd-gui`, format and diff
  checks. Perform visual acceptance at wide and narrow sizes when UI control is
  available.

### Explicit non-goals

- Changes to semantic crates, game rules, evaluator math, ranking, search
  coverage/strategy, owned roll identity, save mutation, build/front schemas,
  and model/evaluator fingerprints.
- Persisting builds or editor drafts in GUI settings.
- Replacing the native eframe/egui workflow, introducing a new dependency, or
  bundling game artwork.

### Stop conditions

- A requested item asset cannot be derived from loaded records and installed
  archives or its texture format cannot be decoded by the existing decoder.
- Correct item-stat presentation requires changing shared model semantics or
  claiming nominal/static record values are final rolled values.
- Any item eligibility, build validation, or search request behavior requires
  an alternate GUI-only legality rule.
- An unmet requirement expands impact beyond `INTERACTION`.

## Handoff

The native editor implements blank and imported build flows, full manual
allocations, shared-helper item selection, previews, and independent search
locks. Focused checks pass; visual wide/narrow interaction acceptance remains
open because no interactive GUI control was available. The evidence report is
[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48).

- Impact: `INTERACTION`.
- Invariants composed: `INV-INT-01..04`, `INV-SEM-01`, `INV-SEM-03`,
  `INV-SRCH-01`, `INV-SRCH-07`, `INV-ENG-03`, and `INV-ENG-05`.
- Files: `crates/gd-gui/src/main.rs`, this task brief, and
  [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48).
- Gates: `cargo fmt --all -- --check`; `cargo test -p gd-gui` (63 passed);
  `cargo check -p gd-gui`; `cargo clippy -p gd-gui --all-targets` (passes with
  existing workspace and test-style warnings); `git diff --check`.
- Semantic disposition: no evaluator, legality, policy, ranking, search,
  persistence-schema, or fingerprint code changed. Existing base-item level
  validation is a separate shared legality task; the picker displays and
  disables over-level options without adding GUI-only semantics.
- Remaining evidence: live visual acceptance at wide and narrow sizes.
- Recommendation: `MERGE` the interaction implementation while keeping live
  GUI acceptance explicitly pending.

Commit SHA: original editor `4a54cea632a237a32a787fa45f7ce9650df0928a`;
responsiveness and transition-test follow-up is recorded in the subsequent
GUI branch commit.

## 2026-09-27 visual follow-up

The user rejected the full-width equipment matrix and supplied a GrimTools
paper-doll screenshot as visual direction. Use the installed
`character/inspectcharacterimage.tex` frame as the paper-doll surface, with 14
clickable model gear slots, installed item icons, and classification-colored
borders. The approximate frame-cell mapping is a visual design inference; the
extra bottom-right cell stays decorative and is not a model slot. Give each
slot a descriptive name. A selected-slot panel shows its current localized
item, record stats, editable item layers, and the existing per-layer and
whole-slot search locks. If the installed frame is missing or invalid, use the
native egui silhouette as fallback. Keep Apply and Discard reachable at the
bottom of the scrollable Build page.

Reuse the installed UI.arc slot placeholders and Items.arc item bitmaps through
the current TEX decoder. Decode only the verified 664x428 frame through a
separate bounded path; leave the ordinary icon size limit unchanged. Affixes
without bitmap fields use the base item's icon as slot context; do not invent
affix art or bundle game artwork.

Impact remains `INTERACTION`. Preserve the canonical `ScopeMatrix`, shared item
predicates, draft/application behavior, and model/evaluator identities. Visual
acceptance must confirm all 14 slots and Apply/Discard at 1225x768 and the
narrow 960px viewport; check that opening the Head picker produces no egui ID
clash warnings.
