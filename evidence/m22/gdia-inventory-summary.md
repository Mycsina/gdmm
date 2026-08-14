# M22 GDIA stash inventory summary — 2026-08-13

Companion to `gdia-format.md`. Source:
`~/Library/Application Support/CrossOver/Bottles/Steam/drive_c/users/crossover/AppData/Local/EvilSoft/IAGD/data/userdata.db`
(read-only, 231,395,328 bytes, mtime 2026-07-27 20:11).

## Totals

| Measure | Value |
|---|---|
| Stash rows (`PlayerItem`) | 4,033 |
| Distinct base records | 1,427 |
| Softcore / hardcore | 4,033 / 0 |
| Mod | vanilla (`""`) only |
| Stacks (`StackCount > 1`) | 0 |
| With prefix and/or suffix | 664 |
| With component (`MateriaRecord`) | 55 |
| With augment (`EnchantmentRecord`) | 0 |
| With relic completion bonus | 0 |
| With transmute record | 1,152 |
| Seed = 0 | 3 |
| Level 94+ | 1,261 |
| Unresolved in IA's own ARZ index | 5 (`c301`/`c303` records, name "", level 0, Rarity "Unknown") |

## Rarity (IA labels; game mapping in gdia-format.md §2.1)

| IA label | Game classification | Count |
|---|---|---|
| Blue | Epic | 2,773 |
| Epic | Legendary | 587 |
| Green | Rare | 668 |
| Unknown | — | 5 |

## Level bands

| Band | Count |
|---|---|
| 1–19 | 97 |
| 20–39 | 522 |
| 40–54 | 657 |
| 55–69 | 458 |
| 70–83 | 741 |
| 84–93 | 297 |
| 94+ | 1,261 |

## Items per slot

Slot = `DatabaseItemStat_v2.Stat='Class'` on the base record.

| Slot (IA Class) | Items | Distinct bases | Items lvl 94+ |
|---|---|---|---|
| ArmorProtective_Chest | 307 | 111 | 114 |
| ArmorProtective_Head | 293 | 93 | 88 |
| ArmorProtective_Feet | 272 | 63 | 98 |
| WeaponArmor_Offhand | 242 | 103 | 60 |
| ArmorProtective_Hands | 239 | 77 | 69 |
| ArmorProtective_Shoulders | 231 | 81 | 61 |
| ArmorProtective_Legs | 229 | 65 | 79 |
| WeaponHunting_Ranged1h | 226 | 65 | 84 |
| WeaponHunting_Ranged2h | 214 | 77 | 82 |
| WeaponArmor_Shield | 199 | 70 | 56 |
| ArmorJewelry_Medal | 187 | 86 | 36 |
| ArmorProtective_Waist | 176 | 67 | 55 |
| WeaponMelee_Mace | 159 | 52 | 52 |
| ArmorJewelry_Amulet | 159 | 82 | 30 |
| WeaponMelee_Axe | 156 | 51 | 37 |
| ArmorJewelry_Ring | 154 | 80 | 28 |
| WeaponMelee_Sword | 133 | 47 | 41 |
| WeaponMelee_Axe2h | 113 | 32 | 24 |
| WeaponMelee_Sword2h | 93 | 23 | 54 |
| WeaponMelee_Scepter | 87 | 27 | 43 |
| WeaponMelee_Dagger | 84 | 42 | 28 |
| WeaponMelee_Mace2h | 62 | 22 | 33 |
| WeaponMelee_Spear2h | 13 | 6 | 9 |
| (unresolved) | 5 | 5 | — |

## Duplicates (top offenders by identical base+seed)

| Base record | Copies |
|---|---|
| records/items/gearaccessories/medals/c118_medal.dbr | 9 |
| records/items/gearaccessories/medals/d110_medal.dbr | 9 |
| records/items/gearfeet/c111_feet.dbr | 9 |
| records/items/gearhead/c114_head.dbr | 9 |
| records/items/gearshoulders/b011d_shoulder.dbr | 9 |
| records/items/geartorso/c115_torso.dbr | 9 |
| records/items/geartorso/c210_torso.dbr | 9 |
| records/items/geartorso/c212_torso.dbr | 9 |
| records/items/gearweapons/blunt1h/c203_blunt.dbr | 9 |
| records/items/gearweapons/caster/c110_scepter.dbr | 9 |

"Totally Normal Arbiter" (`records/items/gearweapons/blunt1h/d220_blunt.dbr`,
seed 356668220) appears 5 times with identical seed; each copy is its own
`PlayerItem` row (own Id/cloudid) — GDIA keeps duplicates by design.

## Sample items (proof of reading; first 20 rows)

| Id | Name | Lvl | Rarity | Slot | Base | Prefix | Suffix | Component |
|---|---|---|---|---|---|---|---|---|
| 1 | Vigorous Fleshwarped Platemail of Spellweaving | 35 | Green | Chest | b011b_torso | aa007a_lifemod_01 | a066e_off_dmg%coldlightning_01_ar | — |
| 2 | Mighty Viloth's Ring of Fortitude [Corpse Dust] | 20 | Green | Ring | b006b_ring | aa005b_phymod_01 | a002a_ch_att_phy_02 | compa_corpsedust |
| 3 | Chaosgaze | 30 | Blue | Amulet | c203_necklace | — | — | — |
| 4 | Vigorous Fleshwarped Pauldrons of the Boar | 38 | Green | Shoulders | b013a_shoulder | aa007a_lifemod_01 | a006b_ch_att_physpi_06 | — |
| 5 | Legplates of Valor | 40 | Blue | Legs | c008_legs | — | — | — |
| 6 | Flamebrand | 43 | Blue | Sword | c009_sword | — | — | — |
| 7 | Handguards of Perdition | 40 | Blue | Hands | c014_hands | — | — | — |
| 8 | Preserving Obsidian Defender of Protection | 39 | Green | Shield | b205b_shield | ad016b_res_life_03 | a019a_ch_da_04 | — |
| 9 | Fused Carapace Armor | 40 | Blue | Chest | c010_torso | — | — | — |
| 10 | Vigorous Fleshwarped Platemail of Psyche | 35 | Green | Chest | b011b_torso | aa007a_lifemod_01 | a003b_ch_att_spi_05 | — |
| 11 | Demolitionist's Rift Scourge Slicer of Frostbite | 20 | Green | Dagger | b011b_dagger | aa012a_demolitionist15_je | a029c_off_dmg%cold_01b_we | — |
| 12 | Poisoned Dermapteran Slicer of Alacrity | 24 | Green | Sword | b012a_sword | ao006b_poison_04 | a014a_ch_speedattack_02_we | — |
| 13 | Stalwart Fleshwarped Casque of Venom | 35 | Green | Head | b014b_head | aa010a_damod_01 | a034e_off_dmg%poison_04_ar | — |
| 14 | Arcanist's Rift Scourge Slicer of Corrosion | 35 | Green | Dagger | b011c_dagger | aa015a_arcanist13_je | a032c_off_dmg%acid_02b_we | — |
| 15 | Inquisitor's Bloodsworn Codex of Blood | 35 | Green | Offhand | b009b_focus | aa022a_inquisitor19_je | a035a_off_dmg%bleed_04_fo | — |
| 16 | Charged Cronley's Signet of Spellweaving | 25 | Green | Ring | b002_ring_outlawleader | ao007a_lightning_04 | a079b_off_dmg%vitalityaether_01_je | — |
| 17 | Madness | 15 | Blue | Sword | c004_sword | — | — | — |
| 18 | Mystic Incendiary Shoulderplates of the Wolf | 26 | Green | Shoulders | b002_shoulder | aa006a_spimod_01 | a004b_ch_att_cunphy_05 | — |
| 19 | Voidblade | 22 | Blue | Dagger | c005_dagger | — | — | — |
| 20 | Vampiric Bonescythe of Celerity | 35 | Green | Axe | b005b_axe | ao008b_lifeleech_02 | a016a_ch_speedcast_02_we | — |

(Base/Prefix/Suffix/Component paths abbreviated to the filename; full paths
are `records/items/geartorso/b011b_torso.dbr` style,
`records/items/lootaffixes/{prefix,suffix}/…`, `records/items/materia/…`.)

## Level-94+ sample (rows 1683+)

| Id | Name | Lvl | Rarity | Slot | Seed |
|---|---|---|---|---|---|
| 1683 | Mythical Dawnshard Grip | 94 | Epic | Hands | 398867014 |
| 1684 | Mageslayer's Armguard | 94 | Epic | Hands | 178176683 |
| 1696 | Chilled Alkamos' Scythe of Scorched Runes | 94 | Green | Axe2h | 398268870 |
| 1697 | Mythical Zolhan's Battle Plate | 94 | Blue | Chest | 1532011771 |
| 1741 | Totally Normal Arbiter | 94 | Epic | Mace | 356668220 |
| 1984 | Mythical Codex of Malligosta | 94 | Blue | Offhand | 501363261 |
| 1985 | Mythical Razor of the Blind Assassin | 94 | Blue | Sword | 758231880 |
| 1987 | Mythical Spellsage Boots | 94 | Blue | Feet | 1400184409 |
| 1992 | Mythical Cesarin's Conviction | 94 | Blue | Sword2h | 1197876437 |

## The 5 unresolved items (missing from IA's own ARZ index)

| Id | Base record | Seed |
|---|---|---|
| 4023 | records/items/gearweapons/guns2h/c301_gun2h.dbr | 466154111 |
| 4025 | records/items/gearaccessories/waist/c303_waist.dbr | 425032025 |
| 4044 | records/items/gearweapons/focus/c303_focus.dbr | 574624440 |
| 4046 | records/items/gearweapons/blunt1h/c301_blunt.dbr | 770927562 |
| 4048 | records/items/gearfeet/c301_feet.dbr | 907072408 |

All have `Name` = "", `LevelRequirement` = 0, `Rarity` = "Unknown" —
items from a game build newer than IA's parsed ARZ.

## Seed = 0 items

| Id | Name | Base | Level |
|---|---|---|---|
| 179 | Witch's Effigy | records/items/gearweapons/focus/b006a_focus.dbr | 35 |
| 2045 | Manticore Longsword | records/items/gearweapons/swords1h/b008c_sword.dbr | 70 |
| 3850 | Fortified Doublet | records/items/geartorso/b003a_torso.dbr | 20 |

## Auxiliary tables (context, not items)

- `PlayerItemRecord`: 5,767 rows — record-path search index (base +
  affix + materia + pet records per item; ≤ 5 per item here).
- `ComputedItemStat`: 34,987 rows — seed-applied stats per item for SQL
  filtering (`__computed__` marker + stat names like `characterLife`,
  `defensiveElementalResistance`).
- `DatabaseItem_v2` / `DatabaseItemStat_v2`: 22,413 base records,
  1.85M stat rows — IA's ARZ index of the whole game database (this is
  what makes the file 231 MB; the stash itself is ~4k rows).
- `buddyitems_v6` (cloud) and `deletedplayeritem_v3`: empty.
