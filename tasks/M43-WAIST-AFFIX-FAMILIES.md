# M43 — Waist ordinary affix families

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / FOCUSED-GATES-PASSED

## Why now

The supported unmodded save contains ordinary Waist items with Jewelry-table
affixes. Current centralized legality rejects them, and search omits those
tables from Waist pools. The read-only evidence is `target/belt-affix-rule/`;
tracked findings will be [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149).

## Decision

Model ordinary Waist items as accepting both Armor and Jewelry affix families,
while excluding JewelryRing, based on shared installed item type/template and
multiple saved natural-affix examples.

## Impact classes and invariants

`MODEL`, `LEGALITY`, `SEARCH_COVERAGE`, `EVIDENCE`.

`INV-SEM-03`, `INV-SRCH-01`, `INV-EPI-03`.

## Preflight

- Current rule: `affix_families_for_item` maps Waist to Armor only; centralized
  `affix_reachable` uses this family set for legality and search pool building
  derives its pools from the same table-family classifier.
- Evidence: fingerprinted Steam build `24825149`, ARZ fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, and
  the unmodded save/table corpus in `target/belt-affix-rule/report.json`.
  Preliminary `findings.md` records the earlier Woven-only unknown and is
  superseded for slot-wide inference by the later four-row, three-base corpus.
  Jewelry-only leaves occur on two base records. All 309 Waist DBRs share
  `ArmorProtective_Waist` / `armor_waist.tpl`; no per-record ordinary family
  selectors were found. Confidence remains supported, not engine-confirmed.
- Exact gap: the item-family mapping omits Jewelry for Waist despite repeated
  game-data-backed observations; JewelryRing must remain excluded.
- Planned files: `crates/gd-model/src/items.rs`, focused model/search tests,
  this brief, `STATE.md`, `ROADMAP.md`, and tracked evidence.
- No evaluator number, Build schema, persistence schema, or semantic
  fingerprint changes are expected.

## Scope

- Change only the shared Waist family set to Armor + Jewelry.
- Add positive tests for Armor-only, Jewelry-only leaves on Woven Cord and a
  second Waist base, and a leaf shared by Armor and Jewelry tables.
- Add negative tests for JewelryRing-only, Shield-only, and weapon-only leaves,
  plus prefix/suffix polarity.
- Record observations, inference, implementation decision, focused gates, and
  remaining engine-level uncertainty in [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149).

## Non-goals

- Do not classify `/prefixunique/`, alter import behavior, or work around the
  separate prefixunique blocker.
- Do not change table-name classification, other slot mappings, evaluator,
  Build representation, persistence, or evaluator identity.
- Do not claim engine-confirmed dispatch from static symbol evidence.

## Gates

Run focused `gd-model` affix-reachability tests and `gd-search` affix-pool
tests, formatting, and relevant lint/check gates. Record actual counts.

## Stop conditions

Stop if a shared family helper change implies another slot, classification,
policy, evaluator, or persistence change; amend the task before expanding scope.

## Handoff

Record commit SHA, files and invariants, impact classes, tests/gates and counts,
semantic/fingerprint disposition, limitations, and `MERGE`, `DO_NOT_MERGE`, or
`WAITING_FOR_EVIDENCE`.

Implementation is on the isolated branch `fix/m43-waist-affix-families`.
Focused `gd-model` affix tests passed 13/13 and `gd-search` affix tests passed
7/7. Formatting passed. Package Clippy passed with existing warnings; strict
`-D warnings` remains blocked by existing `gd-model` type-complexity findings
in `build_spec.rs` and `rollcorpus.rs`. The evaluator semantic version and data
fingerprint are unchanged. Engine dispatch remains unconfirmed; observed
unmodded items plus exact table leaves support the rule. Recommendation:
`MERGE` after review; do not merge or push from this worktree.
