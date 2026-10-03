# G — Ascended identity join research

Status: bounded source/model research only. This is not accepted conversion evidence and does not establish any local Ascended path. No Store load, CLI query, converter run, game load, or production edit was made.

## Pinned source and exact source-side identities

The retained calculator payloads are pinned to GT `itemdb.js` SHA-256 `a2b5f1f3e2c8ca08e5bfc2933dd890a5313a06dba7b7036770c72a133e051842` and `calc.js` SHA-256 `263c223b5efcd8aaf57dcf4b46913dac844f3521f969de3863756c4419ae0964`. I parsed those exact files with the existing `parse_maps` helper and read the four retained current payloads. Their 28 populated `ascendedAffix` layers contain 17 unique IDs; every ID is present exactly once as a key in `ascensionAffixData`, and each has an explicit pool/category occurrence in `ascensionAffixes`.

The 17 source IDs have 17 distinct complete GT payloads. Three are plain stat-affix entries in the `affix` pool: `aa16024` (armor), `aa16039` (accessory), and `aa17142` (armor). Fourteen are mastery entries, grouped by exact `modifiedSkillName1` tag and `modifierSkillName1` ID:

| Modified skill tag | GT modifier IDs | Pool category |
|---|---|---|
| `tagClass03SkillName04A` | `sk4791`, `sk4792` | armor, accessory |
| `tagClass03SkillName06A` | `sk4795`, `sk4797`, `sk4799` | armor, weapon/offhand families |
| `tagClass06SkillName05A` | `sk5056`, `sk5057`, `sk5058` | armor, accessory, weapon/offhand families |
| `tagGDX1Class08SkillName06A` | `sk5236`, `sk5241` | armor, accessory |
| `tagGDX1Class08SkillName08A` | `sk5248`, `sk5249`, `sk5250` | armor, accessory, weapon/offhand families |
| `tagGDX1Class08SkillName12A` | `sk5252` | armor |

GT stores each mastery entry in the rare, epic, and legendary category lists. The three plain stat entries occur in common, rare, epic, and legendary lists. The source membership constrains the allowed category/tier; it is not itself a local record identity. The complete stat-only payloads are: `aa16024` = heal increase 8 and `augmentSkillLevel1/2` 6/6; `aa16039` = poison 30, poison max resistance 2, and levels 3/3; `aa17142` = character life 400 and levels 6/6. Their payloads have no `augmentSkillNameN` target. For the 14 skill modifiers, the two fields above are the full affix-level linkage; their referenced GT `itemSkills` records have separate numeric fields and should be compared in full. Several modifier numeric payloads repeat across classes, so the target skill identity is material.

Each source slot still requires its own base-item legality check. Source pool categories include armor, accessory, offhand, one-hand melee, one-hand ranged, and shield. The two weapon IDs (`aa16277`, `aa16538`, `aa16742`) each occur in four weapon categories. The exact GT base item for each slot must first resolve to one local base-item path; then the GT category/tier membership and local table rule must agree with that base item's local type and classification.

## What the current model can prove after identity is resolved

The current parser in `crates/gd-model/src/items.rs` keeps Ascended `LootRandomizer` leaves in the prefix/suffix lookup arrays and records their exact table ancestry in `relic_bonus_tables`. It sets `AscendedTier` from a table's `FileDescription` (`Common`, `Rare / Epic / Legendary`, or neither) and obtains eligible families from the exact `ItemAscensionFormula` field names. `ascended_affix_allowed_on` then checks the selected leaf against the exact equipped base item's classification and type. `BuildValidator` invokes that check for `gear.ascended`. This proves the model has a post-join legality boundary; it does not identify a GT `aa...` source key.

`Item` also retains exact `modified_skill` and `modifier_skill` paths with parsed stats/conversions in `skill_modifiers`. It retains named `augmentSkillNameN`/`augmentSkillLevelN` pairs as `skill_bonuses`. The three GT stat-only payloads have level fields without a corresponding GT augment-skill name, so those numbers cannot be claimed conserved through the named skill-bonus representation. A local candidate's raw field payload must be inspected to establish what those values mean and whether the typed model retains their semantics.

## Mapping status and retained query limits

| Join stage | Proven | Ambiguous | Unresolved |
|---|---:|---:|---:|
| GT source ID → pinned GT payload and source pool/category | 17 IDs | 0 | 0 |
| GT ID → unique local Ascended leaf path | 0 IDs | not measured | 17 IDs |
| Slot → local leaf legal on exact mapped base item | 0 of 28 layers | not measured | 28 layers |

“Ambiguous: not measured” is deliberate: the retained G query summaries contain counts and hashes, not the candidate rows needed to count unique versus tied local paths. The first `G-map-tags-batch.json` retained six generic numeric `Class=LootRandomizer` queries. None requests the GT Ascended IDs' `modifiedSkillNameN`/`modifierSkillNameN` pairs or their source pool membership, and none ties a hit to an Ascended leaf. Those query hit counts therefore prove no Ascended identity. The raw `/tmp` result referenced by the summary is not present in this worktree's retained evidence.

## Minimal follow-up metadata request (prepared, not run)

The exact executable Phase 1 `map-tags` request is [G-ascended-metadata-phase1-request.json](G-ascended-metadata-phase1-request.json). It contains 30 unique source tags: 24 unique equipped-base `itemNameTag` values used by the 28 Ascended layers and the six unique modified-skill tags above. It has one field query, `Class = ItemAscensionFormula`, because the current parser's category roots are the exact `*TablesAffix`/`*TablesMastery` fields of that class. The first G batch had 29 of these 30 tag keys, but its 28 MB result file is absent; its retained summary has only counts/hash. The retained M48 pet/GT map likewise contains none of these 30 tag keys. Re-requesting 30 exact tags avoids rerunning unrelated G mappings. The request is 867 bytes; expected output scope is about 30 tag buckets (roughly 24 base records plus six skill records if unique) and the actual `ItemAscensionFormula` root rows. Exact row/byte counts remain unknown until a permitted query; a comparable 30-key retained map was 688 KB/42 candidate rows, only an order-of-magnitude reference, not a prediction of these specific matches.

Phase 2 is constructed only from Phase 1's exact local skill paths and formula table paths, plus the pinned source payloads. It requests: (a) exact formula-referenced table paths for only the families used by the GT pools—affix armor/accessory and mastery armor/accessory/offhand/one-hand melee/one-hand ranged/shield—then follows only their returned `randomizerNameN` child paths; (b) candidate `Class=LootRandomizer`, `lootRandomizerJitter=0` records keyed by each of the six exact local modified-skill paths, checking numbered `modifiedSkillName1..10` fields to avoid assuming a position; (c) candidate `Class=Skill_Modifier` records for the 10 distinct full `itemSkills` payload signatures behind the 14 GT modifier IDs; and (d) three `Class=LootRandomizer`, jitter-zero queries using all numeric fields of each plain stat-affix payload. Candidate and table responses must include full path/class/field rows. Queries use exact source values only; numeric matching is a candidate filter and every returned row is compared across its complete field maps.

This is intentionally staged: candidate local modifier paths and formula table paths do not exist in the retained evidence, so a fully exact Phase 2 JSON cannot be generated before Phase 1 returns them. Phase 2 has 60 modified-skill/field-position queries, 10 deduplicated modifier-payload queries, 3 plain-stat queries, and exact table-path tags whose count comes from the formula roots. Its expected unique joined result, if source/local semantics agree, is 17 Ascended leaf rows, 10 modifier rows, plus only the actual referenced table rows; actual candidate and recursive child counts are unknown until queried. Every recursion step is restricted to exact paths named by a returned parent table, never a whole-Store class scan. If a parent table's direct children are already leaves, the two calls suffice; only a genuinely nested table edge requires one more exact-path expansion call.

The decisive identity key is the unique local leaf whose full numbered modifier pairs resolve to the same modified-skill path and complete local `Skill_Modifier` payload (or whose complete stat payload matches for plain affixes), whose exact table ancestry reproduces the GT pool category/tier, and which is legal on that slot's exact base item. Any zero- or multi-candidate join stays unresolved. No ID suffix, numeric residual, or first-candidate fallback is acceptable. The three source-only `augmentSkillLevelN` fields without `augmentSkillNameN` targets stay explicitly unknown until the local raw candidate fields establish their meaning; they are not assigned to all class skills.

### Related itemSkills note

The two separate source `data.itemSkills` rows (`sk2467`/`sk913` on `it8960` and `it12136`) are not Ascended modifiers. Their comparison can reuse the existing `ItemGrant` representation: exact local item path, grant skill path, resolved level, and auto-controller. This remains an independent check; no new schema is indicated by this source-side inspection.

## Phase 1 query addendum (supersedes the unrun-query statements above)

The approved, bounded Phase 1 `map-tags` query completed against the current
installed Store cache. The exact argv was
`/Volumes/Projects/gd/gdmm/target/release/gd-cli map-tags evidence/m49/G-ascended-metadata-phase1-request.json --out /tmp/m49-ascended-phase1-results.json`.
The request SHA-256 is
`2d04011424b20b87896c819c6a267dec5cc995e2decf8cc5b9c0cb7103fb44f4`; the
CLI SHA-256 before and after is
`f119bf811576534ed598a17019fda9133deb4d22b2e904290f52c85f82281d98`. The
raw result was 3,523,604 bytes with SHA-256
`f53efeccef8d9977eff027d8ad91511e3591588e5c822570c12a472f351dc1c2`. It
reported Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, a
cache hit, 82,448 records, and base+GDX1+GDX2+GDX3 (FoA). The request returned
all 30 tag buckets (77 rows) with no missing tags, plus nine
`ItemAscensionFormula` rows. The compact retained result records every returned
path/class for those tag rows, relevant returned identity fields, and each
formula row's exact `*TablesAffix`/`*TablesMastery` paths:
[G-ascended-phase1-result-summary.json](G-ascended-phase1-result-summary.json).

This narrows the next source query but does not identify any `aa...` modifier:
base-item tags return multiple local records (including upgraded/awakened or
other same-tag rows), and skill tags can return player and non-player records.
The formula query supplies the actual category-root table paths. GT-to-local
Ascended identity and per-slot legality therefore remain unresolved; no
numeric-only mapping or candidate choice was made. Phase 2 remains unrun pending
a separately approved exact-path request. Full conversion remains blocked by
the unresolved bindings, potions, itemSkills and Ascended fields stated in the
current intake report.

## Source mastery ID validation correction

The source converter previously called `int()` directly on mastery IDs, which
would accept a fractional JSON number such as `6.9` by truncating it and would
accept `true` as integer `1`. `source_mastery_ids` now accepts integer values
except booleans and ASCII decimal digit strings, and rejects other types or
string forms without a fallback. The four retained current payloads still
resolve as `[3, 8]`, `[3, 6]`, `[3, 6]`, and `[8, 6]` in source slot order.
Focused converter tests pass (13 tests), including rejection of `6.9`,
`true`, Unicode digits, and boolean object values. This is input validation
only; it changes no canonical model or evaluator semantics.
