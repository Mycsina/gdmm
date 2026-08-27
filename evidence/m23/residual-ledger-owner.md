# Owner save comparison and residual ledger

Status: preliminary diagnosis. No production code changed.

## Scope

This report compares the fixed owner save with the old Sorcerer fixture. It
also records the earliest known damage-sheet difference for Grenado. The
current owner save has no current in-game sheet capture. Values from the old
capture are historical and are not current acceptance targets.

## Reproduction

Worktree: `product/residual-ledger` at commit `9b5b821`.

Commands:

```text
shasum -a 256 \
  /Volumes/Projects/gd/gdmm/fixtures/import/owner_60420b38.gdc \
  fixtures/import/sorcerer_v11_fixture.gdc

cargo run --release -p gd-cli -- dev dump-save \
  /Volumes/Projects/gd/gdmm/fixtures/import/owner_60420b38.gdc \
  fixtures/import/sorcerer_v11_fixture.gdc

cargo run --release -p gd-cli -- import-save \
  /Volumes/Projects/gd/gdmm/fixtures/import/owner_60420b38.gdc \
  --main-skill grenado --output /tmp/owner_60420b38.json

cargo run --release -p gd-cli -- import-save \
  fixtures/import/sorcerer_v11_fixture.gdc \
  --main-skill grenado --output /tmp/sorcerer_v11.json

jq -S 'del(.source)' /tmp/owner_60420b38.json > /tmp/owner.nosource.json
jq -S 'del(.source)' /tmp/sorcerer_v11.json > /tmp/old.nosource.json
diff -u /tmp/old.nosource.json /tmp/owner.nosource.json

cargo run --release -p gd-cli -- build /tmp/owner_60420b38.json \
  --roll-mode imported
```

The final `diff` has no output. The last command is also reproducible with
`/tmp/sorcerer_v11.json`; its relevant result is identical.

## Artifact fingerprints

| artifact | size | SHA-256 |
|---|---:|---|
| current owner `owner_60420b38.gdc` | 51,990 | `60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952` |
| old `sorcerer_v11_fixture.gdc` | 47,319 | `fb377dc91766d2129bc59e1372756cb338eb5c4f90f96ae8461e6e4845ad4e5d` |

Both saves parse with the installed data set:

- game version: `steam-build-24619876`
- executable SHA-256: `219e5506875e49d00f3879bc8cd53bc87a65a0b6ecd81edaea42eebc465d641d`
- data fingerprint: `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`

## Parsed-build comparison

Both saves parse as:

- character `bate em mim`
- level 100
- class tag `tagSkillClassName0205` (classes `[2, 5]`)
- attributes `[50, 15, 44]`
- 55 devotion points spent
- the same equipped items, affixes, components, augments, relic bonus, and
  roll seeds
- the same skill levels and devotion stars used by the importer

The imported build JSON is byte-for-byte equal after removing `.source`.
The only JSON difference is the source path. The main skill is supplied by
the command because a save does not store the user's main attack. The owner
has confirmed that this is Grenado.

The raw parsed-character summaries have these differences:

| field | current owner | old fixture | meaning |
|---|---:|---:|---|
| money | 7,940,185 | 7,549,604 | character state not used by the build spec |
| default pet attack enabled | false | true | saved skill UI state |
| default mana potion enabled | true | false | saved skill UI state |
| Demolitionist passive1 enabled | true | false | saved skill UI state |
| Arcanist Arcane Shield enabled | true | false | saved skill UI state |
| Tempest tier2_13g enabled | true | false | saved devotion-skill UI state |
| Blind Sage tier2_17c enabled | true | false | saved devotion-skill UI state |
| Behemoth tier2_28f enabled | true | false | saved devotion-skill UI state |
| Ulzuin's Torch tier3_14f enabled | true | false | saved devotion-skill UI state |

These flags do not change the imported build JSON. They do show that the two
saves are different snapshots. Current sheet work must record which toggles
are active in game. The importer cannot use the old capture as a current
toggle-state oracle.

## Outer block comparison

The header is the same in both files: header version 2, expansion bitset 7,
archive version 8, and a zero UUID. The block order and versions are also the
same:

```text
1/v5, 2/v8, 3/v11, 4/v11, 5/v1, 6/v1, 7/v1, 17/v2,
8/v8, 12/v1, 13/v5, 14/v7, 15/v1, 16/v12, 10/v2
```

All ordinary block checksums pass. Blocks 3 and 4 are nested and receive the
`nested` status from the walker.

| block kind | meaning | current size | old size | difference |
|---:|---|---:|---:|---:|
| 3 | inventory, including bags and equipped slots | 12,976 | 8,509 | +4,467 |
| 4 | stash | 1,530 | 1,530 | 0 |
| 16 | play summary | 529 | 536 | -7 |
| 10 | tokens | 303 | 92 | +211 |

The larger block 3 is consistent with changed bag contents. The outer dump
does not identify each added item, so this remains an interpretation. The
block 10 and block 16 changes are saved token and play-summary state. The
larger block 3 shifts the offsets of every later block; it does not alter
their versions. No parser boundary or checksum error was found.

The binary files differ immediately and have 47,147 differing byte positions
in their shared 47,319-byte range. This is expected for two encrypted save
snapshots. Binary equality is not required for build equality.

## Why the imports match

The importer keeps the build-relevant state: attributes, skills, devotion
stars, equipped item records, addons, and roll seeds. It does not put money,
bag contents, tokens, play summary, or the saved enabled flags into the build
spec. Therefore the current owner save and the old save can be different
files while producing the same imported build.

This supports the agreed fixture roles:

- current owner save: current acceptance input
- old save: evaluator regression fixture

The old fixture's expected result is pinned to its evaluator rules and
evidence. A reviewed evaluator-rule change may update that expectation, but
must record the reason.

## Current model result

With `--roll-mode imported`, both imported specs currently produce:

```text
DPS 300596
SHEET-MODE dps 125914
per-hit 95167 x rate 1.323/s
```

These are model results at commit `9b5b821`. They are not current game-sheet
values.

The old owner capture reported a game sheet DPS of **160,642** on 2026-08-03.
That value is historical. The current evaluator result reports model
`SHEET-MODE 125,914`, also historical when compared with that old capture.
The difference is 34,728, or about 21.6%.

Earlier evaluator results reported model `153,043` against the same
historical game anchor. That result is also historical. It must not be used
as the current acceptance target.

## Preliminary hypothesis packet

### H1 — skill-side percentage or chance-gated modifier routing

**Observation.** Base Grenado damage, local skill modifiers, flat additions,
and conversion have named ledger sources. The ledger currently lists:

- Grenado base physical damage from
  `records/skills/playerclass02/grenado1.dbr`
- skill-chain fire damage from `grenado2.dbr`
- item-skill lightning damage from the D009 modifier
- physical-to-lightning conversion from `grenado1b.dbr`
- skill-side physical and fire modifiers from `grenado2.dbr` and `grenado3.dbr`
- a 75-point expected-value lightning modifier from the Tempest star

The current evaluator has a separate expected-value path for paired
`offensive{Type}Modifier` and `offensive{Type}ModifierChance` fields.

**Interpretation.** The earliest known damage-sheet divergence is in the
skill-side percentage stage, after flat damage and conversion and before the
final tooltip multiplier. The engine may route some skill-side values through
a separate accumulator. The known Tempest pair is one supported example:
`tier2_13e.dbr` carries +250 lightning with 30% chance, giving +75 expected
value.

**Alternatives.**

1. The game sheet may exclude the Tempest star from its character pool. The
   old per-type comparison recorded game lightning 2607 versus model 2858,
   a +251 difference consistent with that star plus rounding.
2. The remaining difference may be in flat-damage composition or the
   sheet-only skill mix. Existing evidence does not identify that term.
3. The current owner may have different enabled toggles, temporary effects,
   difficulty, or forms. The save comparison proves that the binary snapshot
   changed, not that its live sheet state matches the old capture.

**Discriminating tests.**

- Capture the current Grenado tooltip and full damage sheet with the exact
  owner save state. Record game build, difficulty, forms, toggles, and
  temporary effects.
- Repeat with all gear removed and no spirit placed into skills. This
  separates raw Grenado damage from equipped skill-side and character pools.
- Respec the Tempest star only, then read the Lightning Modifier row. The
  old historical test expected 2607 if the sheet excludes the star, or 2357
  if it includes the full +250 star.

**Result.** Supported as the earliest known model boundary. The current
owner-specific magnitude is unknown because no current game-derived value was
provided. No constant is fitted.

**Implementation consequence.** Keep the modifier routing evidence-backed
and separate from ordinary character pools. Do not change production code
from this packet alone. Keep the Tempest sheet treatment `Approximate` until
the controlled capture or equivalent engine evidence is available.

### H2 — old capture is not a current oracle

**Observation.** The owner and old saves import to the same build, but their
raw snapshots differ in inventory size, tokens, play summary, money, and
eight enabled flags.

**Interpretation.** The old sheet value can serve as a historical regression
anchor only. It cannot prove the current owner sheet.

**Falsifying test.** A current capture with identical build state and recorded
sheet values would allow a direct comparison.

**Confidence.** Confirmed for the snapshot difference; unknown for its effect
on the current sheet.

## Minimum missing owner state

For current reconciliation, the minimum owner evidence is one current
equipped-state capture containing:

1. the complete character sheet, including damage-per-second and per-type
   damage modifier rows;
2. the full Grenado tooltip, including current level, min/max damage, and
   charges;
3. game version/build, difficulty, form, and active toggle/temporary-effect
   state;
4. confirmation that this state was made from the fixed owner save.

For earliest-divergence attribution, one additional naked Grenado state is
needed. It must use the same game build and difficulty, with gear removed and
no temporary effects. More captures are optional until these two states are
compared.

## Blockers and limits

- No current owner game-sheet values are available.
- No current owner Grenado tooltip is available.
- The eight saved enabled-flag differences need live-state metadata before
  they can be treated as active effects.
- The report does not trace Game.dll broadly.
- The importer result has structural and build-state comparison evidence, but
  this is not a byte-exact save round-trip claim.
