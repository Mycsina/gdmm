# Owner capture request

## Purpose

Use this request to collect the smallest live capture set for the current
Grenado build. The set must separate the open damage-sheet explanations in
`evidence/m23/residual-ledger-owner.md`.

The current owner save is the acceptance input:

```text
fixtures/import/owner_60420b38.gdc
SHA-256 60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952
main skill Grenado
game build steam-build-24619876
data fingerprint d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
```

The old save and the old game values remain regression evidence. They are not
current acceptance targets.

## Existing evidence inventory

The repository contains these owner-related artifacts:

| Location | Contents | Use |
|---|---|---|
| `fixtures/import/owner_60420b38.gdc` | Fixed current save, 51,990 bytes | Current acceptance input |
| `fixtures/import/sorcerer_v11_fixture.gdc` | Old save, 47,319 bytes | Semantic regression fixture |
| `fixtures/captures/sorcerer-lvl100/2026-08-13/` | Manifest, OCR text, supplement, and a report for 26 screenshots | Historical full-build evidence |
| `fixtures/captures/sorcerer-lvl100/manifest.json` | `gdmm-capture-set-v1` equipped fixture manifest | Empty game-value comparison fixture |
| `fixtures/captures/sorcerer-lvl100/manifest-rolls.json` | Three exact amulet roll observations | Roll evidence |
| `fixtures/captures/sorcerer-lvl100/pet-briarthorn-16.json` | Two pet-tooltip screenshots and values | Pet evidence only |
| `fixtures/captures/sorcerer-lvl100/2026-08-12/` | Two pet screenshots, one amulet screenshot, and encounter notes | Pet, roll, and encounter evidence |
| `evidence/m22/full-build-verify.md` | Comparison of the historical full-build capture with the model | Historical residual evidence |
| `evidence/m23/residual-ledger-owner.md` | Current residual ledger and capture blockers | Scope for this request |

The external capture directory contains 34 PNG files, 12 JPG files, and two
video files. The 26 PNG files dated 2026-08-13 cover the sheet, damage pages,
Grenado, and all 14 equipped item tooltips. The raw files are not copied into
the repository.

The 2026-08-13 capture has complete historical item evidence. Reuse those item
tooltips when the fixed save has the same item identity and roll values. Take a
new item tooltip only when an item or roll differs.

## Capture rules

Use the same game build and difficulty for all three states. Use the fixed save
to create the equipped state. Export a `player.gdc` file after each state.

Record this metadata for every state:

- game build and data fingerprint;
- difficulty and location;
- character name and level;
- main skill, which is Grenado on the right mouse button;
- all active toggles and passive skills;
- all temporary buffs and procs;
- all forms, if any;
- skill points, devotion stars, and attribute points;
- equipped items, components, augments, and item rolls;
- the exact save path and SHA-256.

Disable temporary effects and combat procs unless the state tests that effect.
Keep every other input fixed between the equipped state and the Tempest-star
state.

## Required files for each state

Capture these screens in this order:

1. Complete character sheet, including damage per second, attributes, health,
   energy, offensive ability, defensive ability, armor, and all resistances.
2. Damage-per-hit page, including physical, pierce, trauma, fire, cold,
   lightning, and damage-over-time modifier rows.
3. Full Grenado tooltip, including current level, damage ranges, radius,
   charges, recharge, energy cost, and knockdown.
4. Grenado skill-tree pages, including Grenado and its allocated modifiers.

Name the files `01-sheet.png`, `02-damage-page.png`, `03-grenado.png`, and
`04-skill-tree.png`. Add more numbered screens only when one required value is
not visible.

## Manifest

Create one `captures/bate-em-mim/manifest.json` file with schema
`gdmm-capture-set-v1`. Set `main_skill` to
`records/skills/playerclass02/grenado1.dbr`.

Add one state entry for each state below. Each entry must contain the save path,
screenshot paths, toggles, form, notes, and `game_derived` values.

Use these `game_derived` keys when the value is visible:

```text
raw_skill_damage.{type}
flat_modifier_pool.{type}
converted_{source}_to_{type}
pct_pool.{type}
total_damage_multiplier
final_tooltip_min.{type}
final_tooltip_max.{type}
```

Use the lower-case damage type names from the capture tool. Keep a missing or
unreadable value absent. Do not enter an estimate.

The existing 2026-08-13 file uses `gdmm-capture-manifest-v1`. Keep it as
historical evidence. Do not use it as the new comparison manifest.

## State 1: equipped current owner

Create the state from `fixtures/import/owner_60420b38.gdc`. Keep the full
current gear, components, augments, skills, devotions, and attributes.

Use the name `equipped-current`. Export:

```text
captures/bate-em-mim/equipped-current/player.gdc
captures/bate-em-mim/equipped-current/01-sheet.png
captures/bate-em-mim/equipped-current/02-damage-page.png
captures/bate-em-mim/equipped-current/03-grenado.png
captures/bate-em-mim/equipped-current/04-skill-tree.png
```

This state answers the current acceptance question. It also records the live
state of the eight saved enabled flags that differ from the old save.

### Required values

Record the following values in `game_derived` or in the state note:

- character-sheet damage per second;
- all damage-per-hit ranges and modifier rows;
- Grenado level, charges, recharge, radius, energy cost, and each damage type;
- active toggle and proc status;
- every state value listed in the metadata section.

Do not use the historical value 160,642 as a pass condition.

## State 2: naked Grenado

CAUTION: Never overwrite `fixtures/import/owner_60420b38.gdc`. Keep this file
as the fixed source save. Restore the fixed source save after any attribute
respec.

Start from the current owner character. Remove all gear, components, augments,
and item-granted effects. Set manually assigned spirit points to zero. Keep
the character level, classes, Grenado allocation, modifier allocation, and
devotion allocation unchanged where the game permits it.

Use the name `naked`. Export the same four required screens and the save file.

This state separates raw Grenado and skill-tree damage from gear, character
damage pools, item conversions, and item skill modifiers.

### Expected discriminating outcomes

- If raw Grenado and modifier values match the model within display rounding,
  the remaining equipped-state difference comes from gear or sheet folding.
- If raw Grenado differs, investigate skill records, level selection, or the
  skill-tree chain before investigating gear.
- If the naked state has active effects, mark the state invalid and repeat it.

The naked state is an ablation. It does not replace the equipped acceptance
state.

## State 3: Tempest star removed

Try to start from the equipped-current state. Remove only the assigned star
`records/skills/devotion/tier2_13e.dbr`.

Keep all gear, components, augments, skills, attributes, toggles, forms, and
other devotion stars unchanged. Collect this state only when the game accepts
the one-star change without any other devotion change.

If affinity legality forces another star change, do not collect a confounded
state. Record the exact legality blocker and the attempted changes. Let the
engine trace arbitrate the Tempest question.

If the one-star change is legal, use the name `equipped-without-tempest-star`.
Export the same sheet, damage page, Grenado tooltip, skill tree, and save file.

### Expected discriminating outcomes

Compare this state with `equipped-current`:

| Observation | Meaning |
|---|---|
| Lightning modifier does not change | The game sheet excludes the Tempest star from that pool. |
| Lightning modifier decreases by about 250 points | The game sheet includes the star. Search for another source of the old residual. |
| Attack speed decreases by about 4 points | The game sheet includes the star's total-speed value. |
| Attack speed does not change | The game sheet excludes the star's total-speed value. |
| Both values change by another amount | Record the exact delta. The state has evidence for a different routing rule. |

The old equipped capture recorded 2,607% lightning. That value is a historical
comparison only. Do not use it as a current acceptance target.

## Comparison order

Compare the states in this order:

1. Compare `naked` with its imported model.
2. Compare `equipped-current` with its imported model.
3. If the Tempest change is legal, compare
   `equipped-without-tempest-star` with `equipped-current`.
4. If the Tempest change is not legal, record the named blocker for engine
   trace review.
5. Attribute only differences that change in a valid controlled pair.

Use a table with these columns:

```text
term | model | game-derived | difference | state pair | evidence | confidence
```

Keep an unexplained difference as a named residual. Do not fit a constant to
the result.

## Optional evidence

Do not collect these files for the minimum set:

- all item tooltips, when the fixed save matches the existing 14 item records;
- live combat videos or event logs;
- one-item gear swaps;
- spirit increments;
- all-damage, conversion, or toggle experiments;
- the Life Steal row, unless display confidence is also required.

Add an item tooltip only when the item identity or roll differs. Add a screen
only when a required value is unreadable in the required screen.

## Completion condition

The request is complete when `equipped-current` and `naked` have matching
metadata, exported saves, and the four required screens.

The request is also complete when the Tempest pair is valid, or when the owner
records a named affinity-legality blocker and does not collect a confounded
state.

The analysis is complete when each residual has a named cause, a bounded
unknown, or an explicit unsupported result. The historical values 160,642 and
125,914 remain regression evidence and do not become current targets.
