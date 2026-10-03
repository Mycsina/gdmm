# G — prepared bounded Phase 2 metadata request

Status: prepared only; **not run**. No Store load or metadata query was issued for this phase. Request JSON is separate from the accepted Phase 1 evidence and remains uncommitted pending owner review/compute release.

## Pinned inputs and query interface

- Current GT lookup files: `evidence/m48-product-audit/corpus/raw-gt/itemdb.js` SHA-256 `a2b5f1f3e2c8ca08e5bfc2933dd890a5313a06dba7b7036770c72a133e051842`; `calc.js` SHA-256 `263c223b5efcd8aaf57dcf4b46913dac844f3521f969de3863756c4419ae0964`.
- Phase 1 request/result identities are recorded in `G-ascended-identity.md`; the compact result is `G-ascended-phase1-result-summary.json`.
- Existing `gd-cli map-tags` accepts `tags` as exact name tags or exact `.dbr` paths and `queries` of `{fields:{field:[values]}}`. Query fields are conjunctive; candidate values within a field are disjunctive. The returned row contains full path, class and fields. Float predicates match within 0.51 and are candidate filters only; final source-to-local comparison must compare every semantic field explicitly, including full arrays.

## Exact prepared request scope

The request is [`G-ascended-phase2-prepared-request.json`](G-ascended-phase2-prepared-request.json). It has **155 tag/path buckets**: all 30 Phase 1 source tags (24 equipped item tags plus six modified-skill name tags) and **125 unique exact table-root paths** extracted from the nine actual `ItemAscensionFormula` rows. These roots are from the six source pool families: armor 22; accessory 22; offhand 21; one-hand melee 21; one-hand ranged 21; shield 21. The four weapon-family pools share one affix root, hence the family counts sum to 128 while the unique path set is 125. This retains full local fields for the source-tag candidate records and exact table-root parents in one bounded batch.

The request also has **23 field queries**:

- 10 `LootRandomizer` queries, one per local numbered `modifiedSkillName1..10` field. Each requires `Class=LootRandomizer`, `lootRandomizerJitter=0`, and a value from the 15 local paths actually returned for the six source target tags. OR-grouping within the one field captures all six tags and every exact Phase 1 path candidate without selecting the player, item-skill, NPC or sandbox copy in advance.
- 10 `Skill_Modifier` queries, one for each distinct numeric payload signature among 14 source `modifierSkillName1` IDs. Each requires `Class=Skill_Modifier` and every explicit numeric field (including source zeroes) from the exact pinned `itemSkills` source payload. The source uses GT template alias `t88`, which is not a verified local `templateName` value; the local class and template values must be retained from the returned full record and compared after the query, not guessed into a filter. Source rows also carry the same two 13-entry refresh-trigger arrays: `OnEquip`, `OnKill`, `LowHealth`, `LowMana`, `AttackEnemy`, `CastBuff`, `CastDebuf`, `HitByEnemy`, `HitByMelee`, `HitByProjectile`, `HitByCrit`, `AttackEnemyCrit`, `Block`. Query filtering cannot require complete array equality, so the returned full rows must be compared against the complete source payload, including both arrays and the local template identity. An absent field is not treated as an explicit source zero; a requested field must exist for the predicate to match.
- 3 `LootRandomizer` queries, one per plain stat-only source ID (`aa16024`, `aa16039`, `aa17142`), each requiring `Class=LootRandomizer`, `lootRandomizerJitter=0`, and every numeric field from the complete source affix payload. The source-only `augmentSkillLevelN` values have no corresponding `augmentSkillNameN`; they remain semantically unknown even if a raw numeric candidate matches.

The tag portion is expected to return 30 source-tag buckets (the Phase 1 baseline was 77 rows) plus up to 125 exact root rows. Query hit counts are unknown until an authorized run; they are limited by exact target paths or multi-field source signatures, not a broad class scan. The result still needs a path-only follow-up for each exact root's returned `randomizerNameN` children; child paths are deliberately not guessed into this request.

## Independent identity evidence and failure conditions

For each source `aa` ID, the pinned GT data gives the complete affix payload, explicit `ascensionAffixes` tier/family/pool membership, and for mastery entries the exact `modifiedSkillName1` tag plus GT `modifierSkillName1` ID. The modifier path is independently constrained by the complete `itemSkills` source payload. A local candidate must therefore satisfy the target tag's returned local path, the complete local modifier record compared field-for-field, and the source outer affix fields. Matching target or numeric stats alone is insufficient.

Separately, each equipped slot has a pinned source base item ID and `itemNameTag`; all 24 exact base tags are included so full local candidate fields can be compared to the complete GT `allItems` row. The local base path/type/classification is then joined to the exact `ItemAscensionFormula` family root, through its actual table children and ancestry, to prove source pool category/tier and per-slot legality. These two checks are independent: matching a modifier payload does not prove a legal tier/family on the equipped base, and table eligibility does not prove modifier identity. Any zero or multiple complete joins stays unresolved.

### Source pool memberships and equipped occurrences

| GT ID | GT tier/family/pool membership | Equipped source occurrences (build/slot/item/tag) |
|---|---|---|
| `aa16024` | common:armor:affix,rare:armor:affix,epic:armor:affix,legendary:armor:affix | ritualist_N4DWQyxN/hands/it12252/tagGDX2HandsD204 |
| `aa16039` | common:accessory:affix,rare:accessory:affix,epic:accessory:affix,legendary:accessory:affix | ritualist_N4DWQyxN/waist/it7968/tagGDX1WaistC103 |
| `aa16271` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | conjurer_2ELAo6PN/shoulders/it9212/tagShoulderD010 |
| `aa16272` | rare:accessory:mastery,epic:accessory:mastery,legendary:accessory:mastery | conjurer_2ELAo6PN/ring1/it7874/tagRingB005,conjurer_2ELAo6PN/ring2/it7874/tagRingB005,conjurer_2ELAo6PN/amulet/it8989/tagNecklaceD004 |
| `aa16275` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | conjurer_2ELAo6PN/head/it9147/tagHeadD008,conjurer_2ELAo6PN/feet/it8006/tagGDX1FeetC101 |
| `aa16277` | rare:offhand:mastery,rare:oneHandMelee:mastery,rare:oneHandRanged:mastery,rare:shield:mastery,epic:offhand:mastery,epic:oneHandMelee:mastery,epic:oneHandRanged:mastery,epic:shield:mastery,legendary:offhand:mastery,legendary:oneHandMelee:mastery,legendary:oneHandRanged:mastery,legendary:shield:mastery | conjurer_2ELAo6PN/weapon2/it8618/tagGDX1FocusB107,conjurer_2ELAo6PN/weapon1/it8530/tagGDX1WeaponCaster1hD102 |
| `aa16279` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | conjurer_2ELAo6PN/legs/it8157/tagLegsB003 |
| `aa16536` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | conjurer_2ELAo6PN/chest/it9254/tagTorsoD010,conjurer_2ELAo6PN/hands/it8041/tagGDX1HandsD102,ritualist_N4DWQyxN/shoulders/it12401/tagGDX2ShoulderD214 |
| `aa16537` | rare:accessory:mastery,epic:accessory:mastery,legendary:accessory:mastery | conjurer_2ELAo6PN/medal/it8960/tagMedalD012,conjurer_2ELAo6PN/waist/it12219/tagGDX2WaistD205,ritualist_N4DWQyxN/amulet/it17007/tagNecklaceC021 |
| `aa16538` | rare:offhand:mastery,rare:oneHandMelee:mastery,rare:oneHandRanged:mastery,rare:shield:mastery,epic:offhand:mastery,epic:oneHandMelee:mastery,epic:oneHandRanged:mastery,epic:shield:mastery,legendary:offhand:mastery,legendary:oneHandMelee:mastery,legendary:oneHandRanged:mastery,legendary:shield:mastery | ritualist_N4DWQyxN/weapon2/it17062/tagFocusC008 |
| `aa16728` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | ritualist_N4DWQyxN/feet/it8006/tagGDX1FeetC101 |
| `aa16733` | rare:accessory:mastery,epic:accessory:mastery,legendary:accessory:mastery | ritualist_N4DWQyxN/medal/it12136/tagGDX2MedalD208 |
| `aa16740` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | ritualist_N4DWQyxN/chest/it11758/tagGDX2TorsoD213 |
| `aa16741` | rare:accessory:mastery,epic:accessory:mastery,legendary:accessory:mastery | cabalist_ZoXG4R9N/ring1/it7919/tagGDX1RingD103,ritualist_N4DWQyxN/ring1/it17010/tagGDX1RingC103,ritualist_N4DWQyxN/ring2/it17010/tagGDX1RingC103 |
| `aa16742` | rare:offhand:mastery,rare:oneHandMelee:mastery,rare:oneHandRanged:mastery,rare:shield:mastery,epic:offhand:mastery,epic:oneHandMelee:mastery,epic:oneHandRanged:mastery,epic:shield:mastery,legendary:offhand:mastery,legendary:oneHandMelee:mastery,legendary:oneHandRanged:mastery,legendary:shield:mastery | ritualist_N4DWQyxN/weapon1/it12487/tagGDX2WeaponBluntB201 |
| `aa16744` | rare:armor:mastery,epic:armor:mastery,legendary:armor:mastery | cabalist_ZoXG4R9N/hands/it9113/tagHandsD004 |
| `aa17142` | common:armor:affix,rare:armor:affix,epic:armor:affix,legendary:armor:affix | ritualist_N4DWQyxN/head/it15927/tagGDX3HeadD319,ritualist_N4DWQyxN/legs/it8157/tagLegsB003 |

### Source target and modifier records

- `aa16024`: stat-only affix; complete numeric payload `{"augmentSkillLevel1": 6.0, "augmentSkillLevel2": 6.0, "characterHealIncreasePercent": 8.0}`; there is no `augmentSkillNameN` target.
- `aa16039`: stat-only affix; complete numeric payload `{"augmentSkillLevel1": 3.0, "augmentSkillLevel2": 3.0, "defensivePoison": 30.0, "defensivePoisonMaxResist": 2.0}`; there is no `augmentSkillNameN` target.
- `aa16271`: target tag `tagClass03SkillName04A`; source modifier `sk4791`; complete numeric itemSkills signature `{"offensiveCritDamageModifier": 3.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16272`: target tag `tagClass03SkillName04A`; source modifier `sk4792`; complete numeric itemSkills signature `{"offensiveCritDamageModifier": 5.0, "skillMaxLevel": 4.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16275`: target tag `tagClass03SkillName06A`; source modifier `sk4795`; complete numeric itemSkills signature `{"defensiveAllResistance": -1.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16277`: target tag `tagClass03SkillName06A`; source modifier `sk4797`; complete numeric itemSkills signature `{"defensiveAllResistance": -4.0, "skillMaxLevel": 2.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16279`: target tag `tagClass03SkillName06A`; source modifier `sk4799`; complete numeric itemSkills signature `{"characterDefensiveAbility": -50.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16536`: target tag `tagClass06SkillName05A`; source modifier `sk5056`; complete numeric itemSkills signature `{"offensiveCritDamageModifier": 3.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16537`: target tag `tagClass06SkillName05A`; source modifier `sk5057`; complete numeric itemSkills signature `{"offensiveCritDamageModifier": 5.0, "skillMaxLevel": 4.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16538`: target tag `tagClass06SkillName05A`; source modifier `sk5058`; complete numeric itemSkills signature `{"offensiveCritDamageModifier": 5.0, "skillMaxLevel": 2.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16728`: target tag `tagGDX1Class08SkillName06A`; source modifier `sk5236`; complete numeric itemSkills signature `{"characterDefensiveAbilityModifier": 2.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16733`: target tag `tagGDX1Class08SkillName06A`; source modifier `sk5241`; complete numeric itemSkills signature `{"characterLife": 100.0, "skillLifeBonusBuffDuration": 200.0, "skillMaxLevel": 4.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16740`: target tag `tagGDX1Class08SkillName08A`; source modifier `sk5248`; complete numeric itemSkills signature `{"defensiveAllResistance": -1.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16741`: target tag `tagGDX1Class08SkillName08A`; source modifier `sk5249`; complete numeric itemSkills signature `{"defensiveAllResistance": -3.0, "skillMaxLevel": 4.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16742`: target tag `tagGDX1Class08SkillName08A`; source modifier `sk5250`; complete numeric itemSkills signature `{"defensiveAllResistance": -4.0, "skillMaxLevel": 2.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa16744`: target tag `tagGDX1Class08SkillName12A`; source modifier `sk5252`; complete numeric itemSkills signature `{"skillChanceWeight": 5.0, "skillMaxLevel": 6.0}`; shared source fields include `templateName=t88` and full refresh cooldown/duration trigger arrays.
- `aa17142`: stat-only affix; complete numeric payload `{"augmentSkillLevel1": 6.0, "augmentSkillLevel2": 6.0, "characterLife": 400.0}`; there is no `augmentSkillNameN` target.

### Query index

- `_query0`: LootRandomizer, jitter=0, modifiedSkillName1 in 15 Phase-1 local candidates
- `_query1`: LootRandomizer, jitter=0, modifiedSkillName2 in 15 Phase-1 local candidates
- `_query2`: LootRandomizer, jitter=0, modifiedSkillName3 in 15 Phase-1 local candidates
- `_query3`: LootRandomizer, jitter=0, modifiedSkillName4 in 15 Phase-1 local candidates
- `_query4`: LootRandomizer, jitter=0, modifiedSkillName5 in 15 Phase-1 local candidates
- `_query5`: LootRandomizer, jitter=0, modifiedSkillName6 in 15 Phase-1 local candidates
- `_query6`: LootRandomizer, jitter=0, modifiedSkillName7 in 15 Phase-1 local candidates
- `_query7`: LootRandomizer, jitter=0, modifiedSkillName8 in 15 Phase-1 local candidates
- `_query8`: LootRandomizer, jitter=0, modifiedSkillName9 in 15 Phase-1 local candidates
- `_query9`: LootRandomizer, jitter=0, modifiedSkillName10 in 15 Phase-1 local candidates
- `_query10`: Skill_Modifier, numeric conjunction for sk4791/sk5056; source template alias `t88` is not used as a local filter
- `_query11`: Skill_Modifier, numeric conjunction for sk4792/sk5057; source template alias `t88` is not used as a local filter
- `_query12`: Skill_Modifier, numeric conjunction for sk4795/sk5248; source template alias `t88` is not used as a local filter
- `_query13`: Skill_Modifier, numeric conjunction for sk4797/sk5250; source template alias `t88` is not used as a local filter
- `_query14`: Skill_Modifier, numeric conjunction for sk4799; source template alias `t88` is not used as a local filter
- `_query15`: Skill_Modifier, numeric conjunction for sk5058; source template alias `t88` is not used as a local filter
- `_query16`: Skill_Modifier, numeric conjunction for sk5236; source template alias `t88` is not used as a local filter
- `_query17`: Skill_Modifier, numeric conjunction for sk5241; source template alias `t88` is not used as a local filter
- `_query18`: Skill_Modifier, numeric conjunction for sk5249; source template alias `t88` is not used as a local filter
- `_query19`: Skill_Modifier, numeric conjunction for sk5252; source template alias `t88` is not used as a local filter
- `_query20`: LootRandomizer, jitter=0, all numeric fields from aa16024
- `_query21`: LootRandomizer, jitter=0, all numeric fields from aa16039
- `_query22`: LootRandomizer, jitter=0, all numeric fields from aa17142

No loader/CLI execution is authorized by this preparation. Acceptance remains blocked until the unique full modifier, table ancestry/tier/family, and exact base-item legality joins are independently checked; this request does not complete canonical conversion or address bindings, potion configuration, or itemSkills grants.
