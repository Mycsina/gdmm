# Current owner sheet: scoped engine trace

Status: static trace only. No evaluator change is supported by this report.

This trace covers only hypotheses H1 through H6 in
`evidence/m23/current-sheet-residual.md`. It uses the fixed current owner save,
the installed game data, the existing reverse-engineering notes, and the
controlled evaluator tests. It does not use the old `160642` sheet value as a
current acceptance target.

## Static boundary and live limit

The earliest static boundary that can produce a different result is the
skill-attribute accumulator consumer. Skill-chain attributes are collected
first. The accumulator then has separate ordinary and chance arrays, and its
`GetValue(type, bool)` operation decides whether to include the chance arrays.
Conversion, percent pools, tooltip filtering, and charge rate are later model
stages.

This is the earliest *static* boundary found. It is not proof that the current
owner's live sheet first differs there. No current game capture exists under
`captures/bate-em-mim/`, so the earliest *live* divergence remains unknown.

## Static artifacts

The trace used these installed artifacts:

| artifact | value |
|---|---|
| game library | `x64/Game.dll` |
| Game.dll SHA-256 | `d91c184b65ace035672403a00eb7ba4f67dc506e635b6090d77c1d54b91e48d7` |
| data file | `database/database.arz` |
| database SHA-256 | `2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd` |
| executable SHA-256 | `219e5506875e49d00f3879bc8cd53bc87a65a0b6ecd81edaea42eebc465d641d` |
| data fingerprint | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` |

The x64 image base is `0x180000000`. Relevant exports and symbols are:

| function | address | relevance |
|---|---:|---|
| `SkillAttributeAccumulator::AddValue` | `0x1805089e0` | ordinary values |
| `SkillAttributeAccumulator::AddChanceValue` | `0x1805089f0` | chance values |
| `SkillAttributeAccumulator::AddModifier` | `0x180508a00` | ordinary modifiers |
| `SkillAttributeAccumulator::AddChanceModifier` | `0x180508a10` | chance modifiers |
| `SkillAttributeVal::AddToAccumulator` | `0x1805083e0` | routes value outputs |
| `SkillAttributeMod::AddToAccumulator` | `0x1805084f0` | routes modifier outputs |
| `SkillAttributeAccumulator::GetValue(type,bool)` | `0x180508a20` | chooses chance inclusion |
| `SkillAttribute::GetTotalValue` | `0x180507c00` | full authored chance value at runtime |
| `Skill::AddModifierSkillAttributes` | `0x18047d9c0` | skill-chain producer |
| `Skill_Modifier::CollectModifierSkillAttributes` | `0x1804e4d80` | modifier producer |
| `SkillAttributeStore::AddToAccumulator` | `0x180508cb0` | attribute-store loop |
| `SkillProfile::GetSkillAttributes` | `0x180531a80` | profile-store forwarding |
| `CombatDisplayAccumulator::GetChanceMultiplier` | `0x1801085d0` | display chance multiplier |
| `CombatDisplayAccumulator::EvaluateChance` | `0x180920c38` | display chance operation |
| `Player::CalculateSkillDps` | `0x1809565f2` | player skill DPS path |
| `Player::CalculateSkillValues` | `0x1808f5166` | player skill value path |

`GetValue(type,bool)` reads ordinary values and modifiers, then reads the
chance arrays only when its boolean argument is true. It applies the modifier
as:

```text
base + abs(base) * modifier / 100
```

The existing trace does not identify the Grenado caller's boolean value. It
therefore confirms the boundary but not the current display choice.

## Relevant data records

The installed records report:

| record | relevant fields |
|---|---|
| `records/skills/playerclass02/grenado1.dbr` | `offensivePhysicalMin/Max` at level 26 are `2475/2955`; cooldown `2.5`; one projectile |
| `records/skills/playerclass02/grenado1b.dbr` | transmuter record; current ledger identifies 100% physical-to-lightning conversion |
| `records/skills/playerclass02/grenado2.dbr` | physical modifier `310` and fire flat `808` at the imported effective level |
| `records/skills/playerclass02/grenado3.dbr` | fire modifier `122` at the imported effective level |
| `records/skills/devotion/tier2_13e.dbr` | `FileDescription = Tempest`; lightning modifier `250`; modifier chance `30`; total speed modifier `4` |

The current model represents the Tempest damage term as `250 x 30% = 75` in
the skill-side expected-value stream. The current model result is:

```text
combat DPS: 300596
sheet DPS: 125914
sheet per-hit: 95167
rate: 1.3231/s
```

## Hypothesis assessment

### H1: skill-side chance routing or display consumer

Supporting evidence:

- Game.dll has distinct ordinary and chance value arrays.
- Game.dll has distinct ordinary and chance modifier arrays.
- `SkillAttribute::GetTotalValue` supplies the full authored value to the
  chance output when the chance test succeeds.
- `SkillAttributeAccumulator::GetValue(type,bool)` explicitly controls chance
  inclusion.
- Controlled evaluator tests cover 0%, 30%, and 100% chance and expect
  `250 x 30% = 75` for the deterministic sheet stream.

Contradicting evidence and limits:

- No static call-site trace identifies the boolean passed by the current
  Grenado sheet path.
- The current owner has no live sheet or tooltip capture.
- The historical lightning difference is compatible with this hypothesis but
  is not current-owner evidence.

Remaining uncertainty:

The engine's current Grenado display consumer may exclude the chance channel,
include its authored value, or apply an expected-value-like display operation.
The static trace cannot select between those cases.

Minimum distinguishing capture:

Capture the current equipped sheet and full Grenado tooltip, including
lightning modifier rows. Repeat after removing only Tempest. If those two
states do not distinguish the routing, perform a controlled live test with a
known chance modifier at 0%, an intermediate value, and 100%, while recording
the sheet and repeated combat values.

### H2: Tempest sheet exclusion

Supporting evidence:

- The Tempest record is a concrete `+250% lightning` modifier with `30%`
  chance.
- Historical sheet evidence showed about 250 fewer lightning modifier points
  than the old model, which is compatible with excluding the authored Tempest
  value from an always-on sheet pool.
- The current ordinary model pool is lightning `2526 + 82 = 2608`; the
  expected `+75` remains in the chance stream.

Contradicting evidence and limits:

- The historical capture belongs to an earlier owner state.
- The static collector trace contains no Tempest-specific exclusion.
- The same old difference could come from flat composition, tooltip skill
  selection, or saved/live state differences.

Remaining uncertainty:

It is unknown whether the current game sheet includes Tempest in the lightning
row, includes it through a different channel, or excludes it.

Minimum distinguishing capture:

Use the fixed current state and capture `equipped-current`, then remove only
the Tempest star if the one-star change is legal. Record lightning modifier,
total speed, and sheet DPS in both states. If removal is not legal, record the
exact affinity blocker and do not substitute a multi-star change.

### H3: flat-damage composition or sheet-only skill mix

Supporting evidence:

- The current model's direct combat hit is about `114736`, while its displayed
  tooltip hit is `95167`.
- The model has separate base skill, skill-modifier, item-skill, global-flat,
  converted-in, and tree-modifier-flat paths.
- Grenado's transmuter and projectile modifier records provide multiple valid
  sources that a sheet path could select differently.

Contradicting evidence and limits:

- No Game.dll trace in scope identifies which flat records the Grenado sheet
  selects.
- The `19569` combat-versus-tooltip difference is a model path difference,
  not a measured current live residual.
- No flat constant can be inferred from the current evidence.

Remaining uncertainty:

The current game may use a different flat source set or skill-chain mix for
its damage page and tooltip than the model uses for the direct hit.

Minimum distinguishing capture:

Capture naked Grenado with gear removed and tree skill modifiers retained,
recording the complete damage page and tooltip rows. Capture the same rows in
the equipped state. If the difference remains, add or remove one known flat
source at a time and repeat the relevant rows.

### H4: transmuted tooltip excludes uncovered tree flat

Supporting evidence:

- The current evaluator has an explicit `excluded_tree_mod_flat` path.
- The tooltip path removes uncovered tree-modifier flat while the combat path
  retains it.
- Grenado's transmuter changes the damage type, making source coverage a
  relevant distinction.

Contradicting evidence and limits:

- This is a model rule, not a live-game observation.
- The static Game.dll trace confirms skill collection and chance handling but
  does not prove this tooltip filtering rule for Grenado.

Remaining uncertainty:

It is unknown whether the game tooltip excludes the same uncovered tree flat,
includes it, or uses another source-selection rule.

Minimum distinguishing capture:

Capture a naked Grenado state with the Grenado tree modifiers active, then an
equipped state with all other inputs recorded. Compare physical/tree-flat rows
and final tooltip values against model calculations with and without the
excluded tree flat.

### H5: charge-cycle rounding

Supporting evidence:

- The evaluator's `charge_cycle_rate` uses the displayed cooldown after
  rounding to one decimal place.
- The controlled test reproduces the reference three-charge identity using
  displayed recharge `1.2` and a cast gate near `0.357` seconds.
- The current model independently reports three charges, effective cooldown
  `1.152`, displayed recharge `1.2`, cast time `0.356`, and rate `1.3231/s`.

Contradicting evidence and limits:

- The old `0.357` cast value is not a current owner measurement.
- Current live charge count, recharge, cast time, and sheet rate are unknown.

Remaining uncertainty:

The current game may display a different recharge or cast-time value, or may
use a different charge-cycle display rule for this build.

Minimum distinguishing capture:

One current Grenado tooltip and sheet capture showing charge count, recharge,
cast speed, and sheet DPS is sufficient. Record difficulty, form, toggles,
and temporary effects in case they alter the displayed values.

### H6: current saved/live state differs from the old capture

Supporting evidence:

- The fixed current save differs from the historical save in inventory size,
  tokens, play summary, and several saved enabled flags.
- The current save and CrossOver source save are byte-identical, so the fixed
  fixture is a stable current input.
- Current build-relevant imported gear and skills are known, but the game UI
  state has not been captured.

Contradicting evidence and limits:

- The known build-relevant imports match the current model specification.
- There is no evidence that the saved-state differences change the current
  sheet until the game is opened and captured.

Remaining uncertainty:

The current live character may have different difficulty, form, toggles,
temporary effects, equipment, or display state than the imported model.
There is no useful numeric bound without a current capture.

Minimum distinguishing capture:

Use the fixed save and record its exported hash. Capture the equipped sheet,
damage page, Grenado tooltip, difficulty, form, active toggles, temporary
effects, and visible equipment state. Keep these values with the capture
bundle's game and data fingerprints.

## Exact scope and next step

This trace does not identify the earliest current live mismatch and does not
justify an evaluator correction. The minimum next step is the existing owner
capture request:

1. `equipped-current`;
2. `naked`;
3. `equipped-without-tempest-star`, only if that one-star change is legal.

For each state, missing game-derived values must remain unknown. Do not fit a
multiplier or residual term to the current `125914` model result.

If implementation is later authorized by live evidence, the only expected
trace artifact from this task is this report. Rust source, fixtures,
fingerprints, semantic logs, and capture files are explicitly out of scope.

## Read-only checks

The following checks were run without changing repository files:

```sh
target/release/gd-cli resolve records/skills/playerclass02/grenado1.dbr --show
target/release/gd-cli resolve records/skills/playerclass02/grenado1b.dbr --show
target/release/gd-cli resolve records/skills/playerclass02/grenado2.dbr --show
target/release/gd-cli resolve records/skills/playerclass02/grenado3.dbr --show
target/release/gd-cli resolve records/skills/devotion/tier2_13e.dbr --show
rg -n "chance_gated_modifier|charge_cycle_rate|sheet_mode|excluded_tree_mod_flat" \
  crates/gd-evaluator/src/build.rs crates/gd-cli/src/main.rs
```

The record fields, Game.dll symbols, source paths, and controlled-test names
matched the findings above. No source or semantic behavior changed.
