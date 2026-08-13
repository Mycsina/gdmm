# M22 loot goals — the unconstrained best's farm list

Date: 2026-08-13. Companion to `loot-pool-validation.md`. Method: the
unconstrained search (same command as the pooled one minus
`--item-pool`, seed 1308) was diffed against the GDIA stash pool
(`scripts/pool-gear-diff.py /tmp/gdia-pool.json /tmp/uncon-best.json`).
Every equipped base item of the unconstrained best that is not in the
stash is a farm target. Names resolved via `gdmm resolve` on the record
tags (`itemNameTag`) / `FileDescription`.

Unconstrained best: objective DPS 187,364 (vs the pooled best 135,890 —
the stash costs 27% at the search target). 13 equipped slots, 2 owned
(Hands: Empowered Zealot's Gauntlets; Legs: Mythical Legplates of Valor).

| Slot | Item (farm target) | Record |
|---|---|---|
| Main Hand | Adversary (upgraded gun2h) | `records/items/upgraded/gearweapons/guns2h/d005_gun2h.dbr` |
| Head | Dawnshard Gaze | `records/items/gearhead/d205_head.dbr` |
| Chest | Miss Gazer Man (endless-dungeon) | `records/endlessdungeon/items/q001_torso.dbr` |
| Shoulders | Coven Lifebinder Mantle | `records/items/faction/shoulders/f102b_shoulder.dbr` |
| Waist | Tinker's Ingenuity | `records/items/upgraded/gearaccessories/waist/d006_waist.dbr` |
| Feet | Obsidian Stompers (awakened) | `records/items/awakened/gearfeet/c303_feet.dbr` |
| Amulet | Vilgazor's Heart | `records/items/gearaccessories/necklaces/b102e_necklace.dbr` |
| Medal | Kymon's Badge | `records/items/gearaccessories/medals/b004e_medal.dbr` |
| Ring 1/2 | Solael Stormfire Seal x2 | `records/items/faction/accessories/rings/f205a_ring.dbr` |
| Relic | Iskandra's Balance | `records/items/gearrelic/d021_relic.dbr` |

Notes:

- The pooled best found owned substitutes for most of these slots
  (Vilgazor's Heart is owned as another variant; the pooled run equipped
  it). The farm list is the marginal wish-list of the unrestricted
  search, not a build plan.
- "Miss Gazer Man" is a Shattered Realm/endless-dungeon quest item; the
  search treats it as ordinary gear (it is in the game database).
- The awakened/upgraded records are the FoA Ascended variants of the
  same base items; the stash holds the non-ascended bases for some of
  these slots.
