# P0-D — dev-mode strict audit investigation (m23/p0d-dev-audit)

Status: HISTORICAL PRE-P0-D2 EVIDENCE. The counts and “unknown” wording below
come from the P0-D investigation before commit `5a42e82` defined the audit
contract. After P0-D2, explicit `Unsupported` fields are reported debt and do
not fail the development audit; only `Unclassified` fields fail. The current
post-D2 inventory is 30,062 unclassified pairs plus 102 unsupported-debt pairs.

Date: 2026-08-15. Branch: m23/p0d-dev-audit (worktree
gdmm-wt-m23-p0d). Game data: Grim Dawn steam-build-24619876 (the
2026-08-11 update), CrossOver install, four ARZ databases, compact store
cache.

## Result in one paragraph

The task premise is wrong. The 2026-08-11 update did NOT add
armorClassification or characterEnergyAbsorptionPercent to npcgear
records, and the 32,865-pair audit failure is not caused by npcgear. The
failure predates the update (32,839 pairs on the previous build) and
spans 337 distinct fields across the whole player-relevant surface;
npcgear contributes 67 pairs (0.2%). npcgear records are also NOT
outside the player-build surface: 203 of them enter the item db, pass
gear validation, and sit in the search slot pools. Branch 3 of the task
(exclude npcgear from the strict audit) is therefore factually
unsupported AND would not green the audit (32,798 pairs would remain).
The two named fields are correctly disposed as: armorClassification =
deliberately ignored (display metadata), characterEnergyAbsorptionPercent
= explicitly unsupported (player-relevant debt). In this pre-P0-D2 report it
was still counted among failing unknown fields. Under the later P0-D2 contract,
that field is reported debt; the remaining unclassified fields are what keep
the strict development audit red. A decision is requested at the end of this
file.

## Reproduction (dev mode, by test name, no --release)

```
export CARGO_TARGET_DIR=/Volumes/Projects/gd/gdmm-wt-m23-p0d/target
cargo test -p gd-model dev_mode_rejects_unknown_fields_on_installed_data_live_data -- --nocapture
```

Result: FAILED. "unknown fields not consumed by the model: ... and 32815
more" — 32,865 (record, field) pairs. The printed pairs are sorted by
record path, so the first 50 lines are all
records/creatures/npcs/npcgear/*.dbr; the remainder is invisible in the
test output. This sorted-first-50 display is what misled the M23 wave-1
diagnosis ("the update added two fields to npcgear records").

## Ground truth: before vs after the 2026-08-11 update

Both data versions decoded from the on-disk store caches
(~/Library/Caches/gdmm) and re-audited with the current audit code:

| build | records | unknown pairs | distinct unknown fields | armorClassification | characterEnergyAbsorptionPercent |
|---|---|---|---|---|---|
| steam-build-24512838 (Aug 5 cache) | 82,222 | 32,839 | 336 | 2,674 | 118 |
| steam-build-24619876 (Aug 11 cache) | 82,297 | 32,865 | 337 | 2,701 | 118 |

(counts for the compact store the dev gate loads; armorClassification /
characterEnergyAbsorptionPercent = records carrying the field with a
non-zero/non-empty value).

The update's audit delta is exactly 29 pairs:

- 27 pairs: armorClassification added to 27 regular player-gear records
  (records/items/gearhead/d323_head, gearhead/d324_head, gearlegs/
  d311_legs, gearshoulders/d323_shoulder, geartorso/d319_torso, and the
  four transmute sets). Zero npcgear records.
- 2 pairs: selfTarget added to records/skills/playerclass03/
  summon_hellhound1 and summon_raven1.

The dev audit was ALREADY failing on the pre-update data: 32,839 pairs,
336 distinct fields.

## npcgear record family (230 records)

All 230 records are gear-typed templates (ArmorProtective_Head/Chest/
Shoulders/Legs/Hands/Feet, WeaponArmor_Offhand/Shield, WeaponMelee_Mace,
WeaponMelee_Spear2h), so `model_visited` (gd-model/src/audit.rs:209)
visits them and the strict audit covers them. The audit failure lists 67
npcgear pairs (0.2% of 32,865).

The two named fields on npcgear:

- armorClassification: string, values Light / Heavy / Caster, on 50
  npcgear records (22 Chest, 16 Head, 12 Shoulders). Same field on 2,651
  player-gear records. It is the armor appearance class (mesh set).
- characterEnergyAbsorptionPercent: float 25.0, on 15 npcgear head
  records. Same field on 234 other records in the full store, including
  playerclass skills (playerclass04/passive1, playerclass05/
  sphereofprotection2), player gear (gearaccessories, gearhead,
  gearlegs, gearrelic, gearweapons), lootaffixes (prefix/suffix/
  completion), components (materia), devotion pets, and item skills.
  Energy absorption is a defensive mechanic, not display data.

## Can npcgear enter a player-build evaluation path? YES (structural)

Consumer trace:

1. build_item_db (crates/gd-model/src/items.rs:1432) parses every
   record; parse_item (items.rs:1014) is type-only (slot_for_type).
   The only path exclusion is is_dev_record (items.rs:498):
   sandbox/developer/test_/dummy. records/creatures/npcs/npcgear is not
   dev. Result: 203 npcgear items in db.items, by_path, and by_slot.
2. Gear validation (crates/gd-model/src/validation.rs:557): path exists
   in by_path, slot fills, loadout legality. No player-only rule. A
   probe build wearing records/creatures/npcs/npcgear/
   npc_head_blacklegion01.dbr (armor 153, level 50) produced no gear
   violation; loadout_legal = true.
3. Search pools (crates/gd-search/src/search.rs:5527): build_pools uses
   items.by_slot directly, so npcgear ids are in every slot pool;
   slot_candidates (search.rs:5444) has no level or family filter.
   Some npcgear items are competitive: npc_f203b_head ("Bysmiel
   Stormshroud Headguard") has armor 1510 at level 90, 11 stats.
4. Gear folding reads the item db; an equipped npcgear item folds its
   stats into the sheet and damage pipeline.
5. Import path: parse_build_spec resolves gear paths through by_path;
   npcgear paths resolve.

Conclusion: branch 3 of the task ("classify npcgear as outside the
strict player-build evaluation surface") is factually unsupported. The
model has no exclusion of NPC-only gear, and one exists in the game:
these items are worn by NPCs and are not player-lootable. That is a
genuine (pre-existing) player-model surface finding: the search pool
contains NPC-only base items.

## Field dispositions (branch 4, since npcgear CAN reach builds)

- armorClassification: DELIBERATELY IGNORED (added to KNOWN_IRRELEVANT,
  gd-data/src/coverage.rs). Rationale: armor weight class is the visual
  armor appearance set; the values are the three appearance classes, the
  field sits among mesh fields on armor records, and no armor-class
  mechanic exists in the model's vocabulary or the project knowledge
  base. It is display metadata, not a stat. Disposing it as ignored
  changes no evaluation semantics (the model never read it).
- characterEnergyAbsorptionPercent: UNSUPPORTED (explicit debt after P0-D2;
  it was left unknown in this historical report). It
  appears on player-relevant records (playerclass skills, gear, affixes,
  components). The model does not consume it. P0-D2 reports it as known debt
  without treating it as an audit failure. It remains a real coverage gap for
  the owner to decide whether to model.

## What remained red before P0-D2

The strict dev audit still fails: 32,865 - 2,701 = ~30,164 pairs, 336
distinct fields. The 335 remaining fields include player-relevant ones
the model does not consume: defensiveStun (2,164 records — player stun
resistance), defensiveFreeze/Knockdown/Trap/Petrify/Sleep, characterRunSpeed
(1,768), characterSpellCastSpeed (2,003), healSkillDelay (1,182),
refreshCooldownTrigger, racialBonusRace, isPetBonusScaling, and others;
plus non-player-relevant metadata (charLevel/minLevel/maxLevel on
monster skill-scaling, 2,003 records each). Greening the audit requires
a full disposition campaign over these fields, with owner decisions for
each player-relevant mechanic — a scope far beyond P0-D hygiene.

## Changes in this commit

- crates/gd-data/src/coverage.rs: armorClassification added to
  KNOWN_IRRELEVANT (display metadata, with rationale comment).
- crates/gd-model/src/audit.rs: reject_unknown now summarizes by field
  name with record counts and example paths (the release warning's
  format), so a failure cannot again be misdiagnosed from a sorted
  first-50 listing. The strict gate itself is unchanged.
- crates/gd-model/src/audit.rs: three new unit tests — the two field
  dispositions, and an npcgear boundary test proving the audit boundary
  is per-field classification (npcgear records stay strict; a fully
  classified npcgear record passes).
- evidence/m23/p0d-dev-audit.md (this file).

No evaluation semantics changed: feasible set, evaluator output,
ranking, and archive membership are untouched. No fingerprint bump.
Release-mode behavior: the armorClassification warning line disappears
from the release unknown-field report; nothing else changes.

## Decision requested from the owner

P0-D as written cannot meet its acceptance ("strict dev audit green")
without either:

1. a full 337-field disposition campaign (new scope, with per-mechanic
   decisions for player-relevant fields such as energy absorption and
   the CC-resistance family), or
2. an owner ruling that some families/fields are out of scope for the
   player-build surface, encoded as explicit disposition lists — not a
   blanket ignore, and not release-only gating.

The wave-1 owner-decision entry (#1) should be updated with these
findings. Suggested next step: accept this commit as the investigation
+ hygiene result, and re-scope the audit-green work as its own task.

## Commands run

- cargo test -p gd-model dev_mode_rejects_unknown_fields_on_installed_data_live_data
  -- --nocapture  (dev) — reproduced the failure: 32,865 pairs.
- Standalone probes (outside the repo, /tmp/gdmm-probe): ARZ family
  census; npcgear field census; item-db + validation reachability;
  pre/post cache audits; audit pair diff.
