# M21 roll-engine validation against the live game (11 items, 110 tooltip lines)

Date: 2026-08-12. Branch: m21/roll-validation. Engine: `crates/gd-model/src/rollengine.rs`
(the M20 GDIA port). Data: installed game (steam-build-24619876), owner's live character
saves, and OCR-verified tooltip captures (`/tmp/ocr-items.txt`, screenshots
`/Volumes/Projects/gd/captures/10001255*.jpg`).

## Result

| Count | Value |
|---|---|
| Items validated | 11 (plus the M20 amulet as sanity) |
| Tooltip stat lines checked | 110 on the 11 items (+ 12 amulet sanity lines) |
| Engine matches the game | 109 of 110 (121 of 122 with the amulet) |
| Mismatches | 1 (the Signet's "+31% to All Damage"; see Finding 1) |

This is the first real validation of **base-record (jitter) rolls** — the
legendary [70-103]-style ranges are the base records' own 20% jitter, which
the port had no test data for before. Every one of them matches.

## Seed provenance

All eleven captured items are equipped on the character **"bate em mim"**
(`.../userdata/182501360/219990/remote/save/main/_bate em mim/player.gdc`).
The seeds below are the save's `seed` values (`crates/gd-model/src/save.rs`
`read_item`). The fixture save `fixtures/import/sorcerer_v11_fixture.gdc`
does not contain these items.

| Item (OCR name) | Slot | Base record (save) | Prefix | Suffix | Seed |
|---|---|---|---|---|---|
| Stormserpent Mask | Head | `gearhead/c211_head.dbr` | — | — | 1837011752 |
| Mythical Rune Armor of Ignaffar | Chest | `geartorso/d107_torso.dbr` | — | — | 929844897 |
| Mythical Stormcage Legguards | Legs | `upgraded/gearlegs/d012_legs.dbr` | — | — | 1174989305 |
| Stormbearers | Feet | `gearfeet/d110_feet.dbr` | — | — | 834505925 |
| Cindertouch | Hands | `gearhands/d110_hands.dbr` | — | — | 247162380 |
| Impervious Imperial Signet of the Gildam Arcanum | Ring 1 | `gearaccessories/rings/a006_ring03.dbr` | `lootaffixes/prefix/ad009b_res_piercepoison_05.dbr` | `lootaffixes/suffix/b_ar009_je_c.dbr` | 2114719605 |
| Allagast's Stormgem | Ring 2 | `gearaccessories/rings/d115_ring.dbr` | — | — | 1425403669 |
| Mythical Ultos' Spaulders | Shoulders | `upgraded/gearshoulders/d019_shoulder.dbr` | — | — | 226303682 |
| Warding Kymons Badge of Thunder | Medal | `gearaccessories/medals/b004d_medal.dbr` | `lootaffixes/prefix/ad018b_res_aether_04.dbr` | `lootaffixes/suffix/a031b_off_dmg%lightning_09_je.dbr` | 598306578 |
| Mythical Barrelsmith's Crossfire | Main Hand | `upgraded/gearweapons/guns1h/d009_gun1h.dbr` | — | — | 1283873106 |
| Mythical Barrelsmith's Salvo | Off Hand | `upgraded/gearweapons/guns1h/d008_gun1h.dbr` | — | — | 1949576675 |
| Unyielding Preserver Amulet of Squalls (sanity) | Amulet | `gearaccessories/necklaces/a08_necklace02.dbr` | `b_ar020_je_f.dbr` | `b_ar040_ar_f.dbr` | 344955278 |

## Method

1. Read `/tmp/ocr-items.txt` (the 11 tooltip blocks).
2. Parsed every character save with `crates/gd-model/src/save.rs` and dumped
   each equipped item's slot, base/prefix/suffix record paths, and the three
   seeds (integration test `crates/gd-model/tests/roll_validation.rs`,
   `dump_equipped_items_with_seeds_live_data`).
3. Matched the OCR names to save items by record path/display name: all on
   "bate em mim".
4. Fed each item's records and save seed to `roll_item`, and compared every
   OCR stat line against the engine's rolled value
   (`seed_engine_reproduces_ocr_tooltips_live_data`).

Engine input construction (documented in the test):
- one `InputStat` per record field, value = the field's last float value;
- text fields (`Class`, conversion type names) kept;
- zero-valued numeric fields dropped — the game never draws them (pinned by
  the M20 amulet oracle: its records also carry ~600 authored zero fields,
  and the pruned inputs reproduce the game exactly);
- `defensive*MaxResist` fields dropped (see Finding 2).

## Validation table (engine vs game)

"Game" is the OCR-verified tooltip value; "range" is the tooltip's bracket
range; "engine" is `roll_item`'s merged value. Conversions display rounded
(the engine's float value is shown).

### Stormserpent Mask (seed 1837011752)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage (flat) | 2-21 | (1-14)-(4-23) | 2 / 21 | MATCH |
| Cold Damage | +98% | [74-110] | 98 | MATCH |
| Lightning Damage | +75% | [74-110] | 75 | MATCH |
| Frostburn Damage | +105% | [74-110] | 105 | MATCH |
| Electrocute Damage | +100% | [74-110] | 100 | MATCH |
| Piercing -> Lightning | 23% | [20-30] | 22.65 | MATCH |
| Physical Resistance | 4% | [3-5] | 4 | MATCH |
| Aether Resistance | 19% | [15-21] | 19 | MATCH |
| Chaos Resistance | 33% | [28-42] | 33 | MATCH |
| Skill Cooldown Reduction | +4% | [3-5] | 4 | MATCH |

### Mythical Rune Armor of Ignaffar (seed 929844897)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Fire Damage | +85% | [58-86] | 85 | MATCH |
| Lightning Damage | +82% | [58-86] | 82 | MATCH |
| Burn Damage | +85% | [58-86] | 85 | MATCH |
| Electrocute Damage | +75% | [58-86] | 75 | MATCH |
| Health | +808 | [624-936] | 808 | MATCH |
| Defensive Ability | +122 | [84-124] | 122 | MATCH |
| Energy Regenerated / sec | +5.5 | [5.5-5.5] | 5.5 | MATCH |
| Chance to Avoid Projectiles | 3% | [3-5] | 3 | MATCH |
| Physical Resistance | 4% | [2-4] | 4 | MATCH |
| Poison & Acid Resistance | 17% | [15-21] | 17 | MATCH |
| Chaos Resistance | 39% | [32-48] | 39 | MATCH |
| Reduced Stun Duration | 24% | [20-30] | 24 | MATCH |

### Mythical Stormcage Legguards (seed 1174989305)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage | +120% | [84-126] | 120 | MATCH |
| Electrocute Damage | +117% | [84-126] | 117 | MATCH |
| Spirit | +9% | [7-9] | 9 | MATCH |
| Offensive Ability | +86 | [64-96] | 86 | MATCH |
| Defensive Ability | +65 | [64-96] | 65 | MATCH |
| Elemental Resistance | 20% | [16-24] | 20 | MATCH |
| Lightning Retaliation | 424 | [304-456] | 424 | MATCH |
| All Retaliation Damage | +76% | [60-90] | 76 | MATCH |

### Stormbearers (seed 834505925)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Fire Damage | +78% | [70-103] | 78 | MATCH |
| Lightning Damage | +102% | [70-103] | 102 | MATCH |
| Burn Damage | +89% | [70-103] | 89 | MATCH |
| Electrocute Damage | +77% | [70-103] | 77 | MATCH |
| Defensive Ability | +67 | [56-84] | 67 | MATCH |
| Movement Speed | +7% | [6-8] | 7 | MATCH |
| Physical Resistance | 4% | [3-5] | 4 | MATCH |
| Vitality Resistance | 33% | [28-42] | 33 | MATCH |
| Elemental Resistance | 19% | [15-21] | 19 | MATCH |
| Fire Retaliation | 277 | [240-360] | 277 | MATCH |
| Lightning Retaliation | 1-878 | (1-802)-(2-1203) | 1 / 878 | MATCH |

### Cindertouch (seed 247162380)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage (flat) | 14-16 | (11-13)-(14-18) | 14 / 16 | MATCH |
| Fire Damage | +100% | [70-103] | 100 | MATCH |
| Lightning Damage | +100% | [70-103] | 100 | MATCH |
| Burn Damage | +88% | [70-103] | 88 | MATCH |
| Electrocute Damage | +77% | [70-103] | 77 | MATCH |
| Offensive Ability | +88 | [61-91] | 88 | MATCH |
| Attack Speed | +10% | [8-12] | 10 | MATCH |
| Casting Speed | +12% | [8-12] | 12 | MATCH |
| Chaos Resistance | 23% | [20-28] | 23 | MATCH |
| Reduced Freeze Duration | 18% | [16-24] | 18 | MATCH |

### Impervious Imperial Signet of the Gildam Arcanum (seed 2114719605)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| All Damage | +31% | [26-39] | 24 | **MISMATCH** (Finding 1) |
| Energy | +411 | [349-501] | 411 | MATCH |
| Casting Speed | +7% | [5-7] | 7 | MATCH |
| Pierce Resistance | 52% | [44-52] | 52 | MATCH |
| Poison & Acid Resistance | 58% | [54-66] | 58 | MATCH |
| Chaos Resistance | 12% | [12-16] | 12 | MATCH |
| Skill Disruption Protection | 34% | [33-47] | 34 | MATCH |
| Chance of Skill Cooldown Reduction | 4% of +73% | [58-82] | 73 | MATCH |

### Allagast's Stormgem (seed 1425403669)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage | +106% | [84-123] | 106 | MATCH |
| Aether Damage | +113% | [84-123] | 113 | MATCH |
| Electrocute Damage | +109% | [84-123] | 109 | MATCH |
| Cold -> Aether | 23% | [20-30] | 22.62 | MATCH |
| Health | +241 | [176-264] | 241 | MATCH |
| Offensive Ability | +4% | [3-5] | 4 | MATCH |
| Pierce Resistance | 30% | [20-30] | 30 | MATCH |
| Poison & Acid Resistance | 21% | [16-24] | 21 | MATCH |
| Vitality Resistance | 14% | [10-14] | 14 | MATCH |
| Max Vitality Resistance | +3% | [3-3] | 3 (fixed) | MATCH |

### Mythical Ultos' Spaulders (seed 226303682)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Physical Damage | +99% | [70-103] | 99 | MATCH |
| Lightning Damage | +89% | [70-103] | 89 | MATCH |
| Internal Trauma Damage | +91% | [70-103] | 91 | MATCH |
| Electrocute Damage | +71% | [70-103] | 71 | MATCH |
| Offensive Ability | +77 | [69-103] | 77 | MATCH |
| Defensive Ability | +26 | [20-28] | 26 | MATCH |
| Health Regeneration | +25% | [20-30] | 25 | MATCH |
| Physical Resistance | 5% | [3-5] | 5 | MATCH |
| Bleeding Resistance | 23% | [21-31] | 23 | MATCH |

### Warding Kymons Badge of Thunder (seed 598306578)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Fire Damage | +44% | [43-63] | 44 | MATCH |
| Lightning Damage | +168% | [147-183] | 168 | MATCH |
| Burn Damage | +51% | [43-63] | 51 | MATCH |
| Electrocute Damage | +166% | [147-183] | 166 | MATCH |
| Physique Requirement (weapons) | -15% | [15-15] | 15 (fixed) | MATCH |
| Aether Resistance | 44% | [40-48] | 44 | MATCH |
| Chaos Resistance | 47% | [33-49] | 47 | MATCH |

### Mythical Barrelsmith's Crossfire (seed 1283873106)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage (flat) | 15-29 | (14-27)-(19-38) | 15 / 29 | MATCH |
| Fire Damage | +222% | [212-319] | 222 | MATCH |
| Lightning Damage | +289% | [212-319] | 289 | MATCH |
| Burn Damage | +287% | [212-319] | 287 | MATCH |
| Electrocute Damage | +280% (dur +61%) | [212-319] [56-84] | 280 / 61 | MATCH |
| Fire -> Lightning | 44% | [36-54] | 44.42 | MATCH |
| Total Speed | +10% | [8-10] | 10 | MATCH |
| Base Lightning Damage | 52-92 | — | 52 / 92 (fixed) | MATCH |

### Mythical Barrelsmith's Salvo (seed 1949576675)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage (flat) | 25-28 | (21-24)-(29-34) | 25 / 28 | MATCH |
| Fire Damage | +233% | [212-319] | 233 | MATCH |
| Lightning Damage | +288% | [212-319] | 288 | MATCH |
| Burn Damage | +235% | [212-319] | 235 | MATCH |
| Electrocute Damage | +301% (dur +64%) | [212-319] [56-84] | 301 / 64 | MATCH |
| Fire -> Lightning | 40% | [36-54] | 39.86 | MATCH |
| Total Speed | +10% | [8-10] | 10 | MATCH |
| Base Lightning Damage | 52-92 | — | 52 / 92 (fixed) | MATCH |

### Unyielding Preserver Amulet of Squalls (sanity, seed 344955278)

| Stat | Game | Range | Engine | Match |
|---|---|---|---|---|
| Lightning Damage | +60% | [57-71] | 60 | MATCH |
| Electrocute Damage | +65% | [57-71] | 65 | MATCH |
| Spirit | +26 | [22-26] | 26 | MATCH |
| Physique | +7% | [5-7] | 7 | MATCH |
| Offensive Ability | +37 | [35-43] | 37 | MATCH |
| Defensive Ability | +38 | [36-44] | 38 | MATCH |
| Energy Regenerated / sec | +4 | [4-4] | 4 (fixed) | MATCH |
| Shield Damage Blocked | +20% | [20-24] | 20 | MATCH |
| Pierce Resistance | 24% | [20-24] | 24 | MATCH |
| Aether Resistance | 23% | [20-24] | 23 | MATCH |
| Elemental Resistance | 27% | [27-33] | 27 | MATCH |
| Reduced Stun Duration | 20% | [18-22] | 20 | MATCH |

## Findings

### Finding 1 — the game scales `offensiveTotalDamageModifier`; the engine does not (MISMATCH)

The Signet's "+31% to All Damage [26-39]" rolls from the ring base record's
`offensiveTotalDamageModifier = 25` (jitter 20%, `attributeScalePercent =
30`). The engine jitters to 24 and leaves it unscaled; the game shows 31 —
exactly `apply_scale(24, 30) = 31.2 -> 31` — and the displayed range
[26-39] is the scaled jitter range (25x0.8x1.3 = 26, 25x1.2x1.3 = 39). The
engine's `NON_SCALING` list ("crit/total damage modifiers do NOT take item
scale") is wrong for `offensiveTotalDamageModifier` in this game build.
(`offensiveCritDamageModifier` is not covered by any observation here.)

### Finding 2 — `defensive*MaxResist` fields trip the unmodeled guard

The engine's DEF-store notes say resistance caps draw no RNG and are fixed,
but `is_fixed`/`is_concerning` do not exempt them: Allagast's Stormgem
carries `defensiveLifeMaxResist = 3` and `roll_item` refuses the whole item
(`Unmodeled ["defensiveLifeMaxResist"]`), even though the game shows the
fixed value "[3-3]". The validation harness drops the field (0 draws, so
the stream is unchanged) and the remaining 9 lines match.

### Finding 3 — zero-valued fields never draw, but the raw-record path bails on them

Every record in the game's table carries a full authored stat table
(~600 fields, most zero). The game draws nothing for zero values (pinned by
the M20 oracle: the amulet's records are equally dense and the pruned inputs
reproduce the game exactly). Feeding raw records to `roll_item` bails on
`Unmodeled` for the zero-valued fields (e.g. `defensivePierceDuration`,
`offensiveFireXOR`, `defensiveAetherChance`). The typed-model/corpus path
drops zeros (SparseBuilder), which is why the corpus works. This is a
harness-input concern, not a roll-value concern: with zero fields dropped,
all 11 items roll and match.

### Finding 4 (open question) — the game's flat-pair range display

For flat damage pairs the tooltip ranges do not equal the jitter ranges of
the pair's components: Salvo "25-28 [(21-24)-(29-34)]" has observed values
OUTSIDE its own displayed ranges (25 not in 21-24, 28 not in 29-34);
Stormbearers "1-878 [(1-802)-(2-1203)]" likewise (1-802 is not a 20% jitter
range of 1). Every observed value still falls inside the engine's possible
range, and all observed values match the engine exactly. The game's
pair-range display formula is not understood and is display-layer only.

## Open questions

- Exact flat-pair range display formula (Finding 4).
- Whether `offensiveCritDamageModifier` also scales (Finding 1 has data only
  for total damage).
- Component/augment rolls (`componentSeed`/`augmentSeed`) are not covered by
  this set (the captured components show no ranges; the game rolls them with
  the component's own records and seed).

## Verification

- `cargo test --release -p gd-model --test roll_validation` (the three tests
  above: provenance dump, record/roll dump, OCR assertion) — all pass.
- The assertion test is `_live_data`-marked (needs the installed game and the
  owner's saves), so the fast suite excludes it.
