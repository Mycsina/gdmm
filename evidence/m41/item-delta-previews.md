# M41 Results item-delta previews

## Observation

Results inspection printed structural delta paths and values directly. A gear
replacement could appear as `slot.Head: records/items/... -> records/items/...`
without naming the item or showing its details.

## Implementation

Item delta rows now identify the equipment slot and layer, resolve names from
the loaded `Item` pools, and show `Empty` for an absent item. If a record is not
available in the item model, the row uses a readable filename; the full record
path appears only in that item's hover details.

Hovering a base item shows the matching baseline or candidate slot: the base
item's level, classification, requirements, and any loaded prefix, suffix,
Ascended bonus, component, augment, or Relic completion bonus. Each non-base
item-layer row has its own localized name and item details on hover. Blank,
`?`, or filename-stem item names use the readable filename, with the canonical
path kept in the hover detail. True localized names remain unchanged. Skills,
devotions, attributes, and other non-item changes stay on the existing delta
renderer.

Numeric item stat lines are omitted. Loaded `Item.stats` can contain weighted
armor contributions, omit exact imported `Build.rolls`, and lack complete
units. Showing those values as player-facing item stats would imply precision
the current model does not provide.

The GUI has no equipment-icon renderer, so previews use existing loaded names,
basic item details, and build layers as text. No item asset or parallel item
model was introduced.

## Verification

Initial implementation gates:

- `cargo test -p gd-gui item_delta_`: 2 passed.
- `cargo test -p gd-gui -p gd-app`: 55 GUI and 27 application tests passed.
- `cargo check -p gd-gui -p gd-app`: passed.
- `cargo clippy -p gd-gui -p gd-app --all-targets`: passed with existing
  workspace and GUI test-style warnings; no new GUI production warning remains.

After the review adjustment:

- `cargo test -p gd-gui item_delta_`: 2 passed.
- `cargo fmt --all -- --check`: passed.
- `git diff --check`: passed.

## Limits

No live Results-window interaction or visual capture was performed. Confirm the
old/new hover content and narrow-window wrapping in the owner acceptance run.
The change affects `INTERACTION` and `EVIDENCE` only: evaluator numbers,
legality, policy, ranking, search coverage, persisted schemas, fingerprints,
and evaluator semantic identity are unchanged.

## Live acceptance attempt — 2026-09-21

The current release GUI imported the supported Grenado fixture and completed
three searches: broad scope at 128/30 and 512/60, then Gear-only at 512/60.
All returned baseline only (155,707 practical DPS, 300.0 seconds survival).
No item delta was available to hover. Clicking the baseline plot point exposed
its coordinates, but the inspection pane remained unselected. Therefore this
run neither verifies nor falsifies localized required-change names, item hover
details, fallback names, or composed baseline/candidate layers; M41 remains
live-acceptance-pending.

Screenshots preserving the picker/import and search scopes/results are in the
ignored `target/m38-gui-acceptance/m41-20260921/` directory, including
`02-save-skills.png`, `05-search-budget.png`, `09-results-current.png`,
`14-targeted-gear-scope.png`, `15-targeted-budget-512-60.png`, and
`17-gear-only-result.png`. No production code, game data, or character save
was modified.

## Live acceptance update — 2026-09-26

The M42 run inspected localized old and new base Head previews. Both showed
item level, rarity, requirements, and the actual equipped slot's component
and augment. This accepts only the observed base-Head hover path. Other item
layers, other slots, fallback names, and narrow-window wrapping remain
unverified; full M41 live acceptance is pending. See
[`../m42/gui-acceptance.md`](../m42/gui-acceptance.md) and the ignored raw
screenshots under `target/m38-gui-acceptance/m42-20260926/`.
