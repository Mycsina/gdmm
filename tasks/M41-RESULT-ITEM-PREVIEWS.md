# M41 — player-facing required-change item previews

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / GATES-PASSED; base Head preview accepted; full live acceptance pending

## Why now

Live M38 Results acceptance exposed that required-change rows show canonical
record paths, for example `slot.Head: records/items/gearhead/...`. This does
not tell a player which item changed or let them inspect its relevant details.

## Decision/question

Can Results show localized item names and useful hover previews for every
item-layer change while keeping other categories readable and preserving the
shared delta and build semantics?

## Impact classes

`INTERACTION`, `EVIDENCE`

## Preflight

- Current behavior: `draw_inspection` sends all structural categories to
  `structural_change_group`, which prints raw `path`, `current`, and
  `candidate` values. `ActionableDelta` distinguishes base gear, affixes and
  Ascended bonuses, components, augments, skills, devotions, attributes, and
  rotation changes.
- Relevant model/presentation data: `gd_app::LoadedModel` owns localized
  `Item.name`, item pools and stats, `StatVocab`, localized `Skill.name`,
  devotion names, and the Store. Candidate and baseline inspections retain
  their ordinary `Build` values. No equipment icon or item-preview UI helper
  currently exists.
- Invariants: `INV-INT-01`, `INV-INT-02`, `INV-INT-03`, `INV-SEM-01`,
  `INV-ENG-03`, `INV-ENG-05`, and `INV-EPI-03`.
- Evidence inputs: `tasks/M38-GUI-REDESIGN.md`, [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48),
  [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48), `tasks/M40-ZERO-SWING-CONFIDENCE.md`,
  [the GD wiki](../../knowledge/12-key-mechanics.md#current-source-status-2026-09-27), and current Results/delta/model
  code.
- Exact gap: player-facing Results expose canonical DBR paths as primary
  labels, and old/new item-layer entries have no hover details.
- Planned files: `crates/gd-gui/src/main.rs`, this brief, `STATE.md`, and
  [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48).
- Semantic disposition: no evaluator numbers, legality or policy universe,
  ranking, search coverage, persistent schema, evaluator identity, or benchmark
  identity changes. The existing canonical delta remains authoritative.
- Tests and gates: focused tests for item-name resolution and fallback, item
  layer routing, and preview data construction; `cargo test -p gd-gui -p
  gd-app`, package check/Clippy, formatting, and diff checks.
- Non-goals: new item/model types, delta schema changes, item asset/icon
  extraction, build editing, or localization beyond labels already present in
  the loaded model. Do not add a numeric item-stat or roll formatter.
- Stop conditions: if the required preview needs new shared model semantics,
  evaluation, or a separate item asset pipeline, stop and report that scope
  change rather than adding it here.

## Scope

- Render base gear, prefix, suffix, Ascended, component, augment, and Relic
  completion-bonus changes by readable slot/layer and localized old/new names.
- Hovering each present item name shows item level, classification, and
  requirements. Base-gear hovers represent the actual old/new equipped slot
  state, including attached layers from the corresponding baseline/candidate
  build. Numeric stat lines are omitted because loaded values do not capture
  all roll and slot semantics.
- Keep skills, devotions, attributes, mastery points, button skills, and
  rotation changes legible; equipment previews apply only to item-layer deltas.
- Preserve a readable fallback when a loaded record lacks a localized name.
- Show individual item previews for affix, Ascended, component, augment, and
  Relic completion-bonus rows. Base equipment previews also show the matching
  build's attached layers.
- Keep non-item delta rendering on its existing path.

## Acceptance

- Each item-layer row identifies its slot/layer and shows old/new localized
  names. Hovering either present name shows a useful preview. A base gear hover
  includes the actual old/new equipped slot layers when available.
- A literal `none` is shown as a clear empty state and has no preview.
- No canonical DBR path is used as the primary Results row label or value.
- Components, augments, affixes, Ascended bonuses, skills, devotions, Relic
  completion bonuses, attributes, and mastery changes remain identifiable and
  readable.
- Missing, blank, `?`, or filename-stem item-name data falls back to a
  human-readable record name; a full path may appear only as hover detail.
- Focused tests cover name resolution, fallback, preview composition, and
  routing so only item-layer changes receive item previews.
- Semantic and persisted identities remain unchanged.

## Handoff

Record commit SHA, impact classes, changed files, invariants touched, focused
gate counts, semantic/fingerprint disposition, known limitations, remaining
owner acceptance, and `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`.

## Live acceptance attempt — 2026-09-21

The installed-data GUI imported the supported Grenado fixture, but the broad
128/30 and 512/60 searches and the targeted Gear-only 512/60 search all
returned zero alternatives. Results contained only the baseline; therefore no
old/new item delta rows or hovers were available to inspect. The baseline plot
point displayed its coordinates, while the inspection pane still asked for a
recommendation, plot point, or table row. M41 remains live-acceptance-pending;
this run does not establish either pass or failure of localized row names or
hover composition. See [the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) and the retained
screenshots under `target/m38-gui-acceptance/m41-20260921/`.

## Live acceptance update — 2026-09-26

The M42 supported-save run selected Canister Bomb and retained one alternative
in each of two runs. For the first run, the old and new base Head names opened
localized previews showing item level, rarity, requirements, and the actual
slot's component and augment. This accepts the observed base-Head preview path.
It does not verify other base slots, standalone affix/Ascended/component/
augment/Relic rows, fallback names, or narrow-window wrapping. Full M41 live
acceptance remains pending. See [[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48)](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48)
and ignored screenshots `08-item-preview-old.png` and `09-item-preview-new.png`
under `target/m38-gui-acceptance/m42-20260926/`.
