# P0-E — player-item eligibility (m23/p0e-item-eligibility)

Date: 2026-08-15. Game data: Grim Dawn steam-build-24619876 (2026-08-11
update), CrossOver install, compact store cache. Branch:
m23/p0e-item-eligibility.

## Result in one paragraph

The premise "npcgear items are NPC-only" is mostly true but not exactly
true: 16 of the 203 `records/creatures/npcs/npcgear/*` records are
referenced by loot-bearing contexts (enemy drop tables, creature `loot*`
fields) and are legitimate player drops (faction/nemesis shoulders, Kymon's
nemesis shield, the Black Legion captain's focus, two joke weapons). A
path-prefix or field-based classifier is therefore provably wrong: any rule
that excludes all 203 excludes 16 legitimate items, and no record field
separates the 16 from the 187. The evidence-backed rule is a
direct-reference predicate: a gear record is player-usable iff it lives in
the game's item namespace (`records/items/`, `records/endlessdungeon/items/`,
`records/storyelements/rewards/`) OR some non-dev record references it
outside the actor-appearance fields (`default*Piece` on creature records).
This removes 199 records from the search slot pools (187 npcgear + 12
`records/creatures/pc/defaultgear/` body meshes), keeps all 16 legitimate
drops, and keeps every player family (`records/items/*` including the 414
zero-reference white-drop bases, enemygear MIs, faction, upgraded,
transmutes, quest rewards, endless-dungeon items, the Lokarr sign set, the
"Totally Normal Shield" chest drops, and the Gazer-Man quest assets).
It is a single store scan at `build_item_db` time — the recursive
loot-table resolution machine was NOT built, because the direct-reference
scan is exact for the installed data (every obtainable record is named
directly by a loot table, chest table, creature loot field, ruleset, or
reward record; no item is reachable only through a reference chain).

## Why the narrow solution is impossible

Task rule: prefer the simplest classifier; do not build full loot-source
reachability unless the narrow solution is impossible. The audit shows the
narrow solutions are impossible, and the reference predicate is the minimal
classifier that satisfies the task's own boundary requirements ("the
boundary must not exclude legitimate items", "MI items stay").

| candidate rule | verdict | evidence |
|---|---|---|
| exclude by field markers (itemClassification / levelRequirement / loot flags / display names) | impossible | the 16 kept npcgear records carry the same field sets as the 187 excluded (e.g. `npc_shoulder_blacklegion01` vs `npc_shoulder_exile01` — identical field lists; no distinguishing field exists) |
| exclude the `records/creatures/npcs/npcgear/` path family | wrong | 16 records in the family are referenced by `records/items/loottables/enemyspecific/tdyn_npcshoulders_*.dbr` used by real enemies (`lootShouldersItem1` on blacklegion/zealot/necro creatures, `lootLeftHandItem1` on nemesis_kymon_02), plus direct `loot*Item1` references on quest NPCs (Black Legion captain, Kurn chieftain, Black Lodge boy) |
| exclude `records/creatures/` | wrong | same 16 are under `records/creatures/npcs/npcgear/`; the "Totally Normal Shield" portals, Lokarr sign set, and Gazer-Man quest assets live outside it yet are loot-referenced (must stay) |
| reference-based on every record | wrong | 414 `records/items/*` gear records have zero references from any record yet are legitimately obtainable (white-drop bases, vendor stock, level tables) — the item namespace must stay unconditional |
| direct-reference predicate (chosen) | exact | 16/16 loot-referenced npcgear records kept; 187/187 non-loot-referenced npcgear records excluded; 12/12 pc defaultgear excluded; every non-item-namespace story/endless-dungeon record kept iff loot-referenced (signs 4/4, quest assets 2/2, portal entities 3/3, quest rewards 6/6, endless-dungeon items 3/3) |

## The boundary evidence table

Gear-typed record families in the installed data (82,297 records):

| family | records | classification | evidence |
|---|---|---|---|
| records/items/awakened..upgraded (17 dirs incl. enemygear 347, faction 677, gearhead 534, gearweapons 2660, transmutes 96, upgraded 615) | 7,716 in db | player items — ALL kept | the game's item namespace; 414 have zero references yet drop legitimately (white bases, vendor stock) — namespace is the rule |
| records/creatures/npcs/npcgear/ | 203 | 187 excluded, 16 kept | the 187 are referenced only by creature `default*Piece` (appearance) fields or not at all; the 16 are referenced by loot tables / creature `loot*Item*` fields (drops) |
| records/creatures/pc/defaultgear/ | 12 | excluded | the player avatar's body meshes; referenced only by `default*Piece` on pc/creature records |
| records/storyelements/rewards/ (quest reward rings/necklaces) | 6 | kept | item namespace; quest-granted |
| records/storyelements/signs/ (Lokarr set) | 4 | kept | referenced by `records/items/loottables/enemyspecific/tdyn_plant.dbr` used by livingplant enemies (`lootMisc2Item1`) |
| records/storyelements/questassets/ + storyelementsgdx2/questassets/ | 2 gear-typed | kept | `q000_torso` (Gazer Man) via `clone_g01[lootMisc2Item1]`; `areag_n` (Wilhelm's Wondrous Wargem) via `sand_01[lootMisc3Item1]` |
| records/endlessdungeon/items/ | 3 gear-typed | kept | item namespace; `a001_ring` (Leovinus' Ring) in `loottables/gearaccessories/tdyn_ring_a001`; `q001_torso` in every dungeon ruleset's `allowedItems` |
| records/endlessdungeon/scriptentities/ (portal maces) | 3 | kept | "Totally Normal Shield" referenced by `lootchests/questchests/chestloot_shield*.dbr[loot1Name1]` |
| records/sandbox/*, records/dummy, records/developer, */test_* | — | excluded already | `is_dev_record` (pre-existing rule) |

## The predicate

Centralized in `crates/gd-model/src/items.rs`:

- `not_player_usable_paths(store)` — one scan of the store: collect every
  path referenced by any non-dev record in any field except
  `default*Piece` on records under `records/creatures/` or
  `records/endlessdungeon/creatures/` (the actor-appearance namespaces);
  a gear-typed record outside the item namespace that is not referenced is
  not player-usable.
- `ItemDb::not_player_usable: HashSet<String>` — computed once by
  `build_item_db`; records stay in `by_path` (imports resolve, validation
  diagnoses) but never enter `by_slot` (the search pools).
- `ItemDb::is_player_usable(&self, path) -> bool` — the public predicate
  BuildPolicy (B1) item resolution must call before admitting an item.

Known boundary notes (documented, not hacks): the three "Clothing"
npcgear torsos (`npc_torso001b/002/004b`) stay because the female player
character record (`records/creatures/pc/femalepc01.dbr`) references them
from its corpse-loot template fields (`lootChestItem1..3`) — the same
loot-typed fields that reference the player's default `records/items`
gear on the male record. They are level-1 clothing (armor 12, 1-2 stats)
with no competitive weight in any level-100 search.

## Enforcement sites

- `crates/gd-model/src/items.rs` — `build_item_db` computes the predicate
  and gates `by_slot` (search pools); `ItemDb::is_player_usable` is the
  single public predicate.
- `crates/gd-model/src/validation.rs` — `validate_gear` emits the new
  `ViolationCode::NonPlayerItem` (Severity::Error) with a specific
  diagnostic naming the item and slot.
- `crates/gd-search/src/search.rs` — `validate_locks` (lock resolution
  fails closed when only non-player records match), `force_equip_locks`
  (never force-equips a non-player record), `set_repair` (never equips a
  non-player set member; relevant because `npc_solaelleader_shoulder01a`
  is a member of `itemset_d021`).
- Gear beam, ALNS repairs, attrs+gear oracle, target reseeds — consume the
  filtered `by_slot` pools; no further changes needed.
- `crates/gd-cli/src/main.rs` — `import_save` preserves non-player gear in
  the imported spec (resolves through `by_path`) and prints a per-slot
  diagnosis warning; the lock-resolution error hint filters non-player
  names.

## Imported saves

Non-player gear stays in the imported spec with the plain record path
(resolvable; preserved for diagnosis), and the import prints
`WARNING: <slot> uses <path>, which is not player-usable ...`. `gdmm build`
/ `gdmm validate` then reject the build with the `NonPlayerItem`
diagnostic. Search never proposes such items (they are not in any slot
pool); a warm-started build that still wears one loses it at the first gear
pass (unless optimize-mode exact-gear slots freeze it — the diagnosis
behavior).

## Counts removed (installed data)

- 199 records removed from the slot pools: 187 `records/creatures/npcs/
  npcgear/*` + 12 `records/creatures/pc/defaultgear/*`.
- By slot: Head 80, Chest 53, Legs 28, Shoulders 14, Feet 12, Hands 12.
  (No weapons: the only npcgear weapons — the two "Alkamos' Scythe" joke
  weapons, Kymon's shield, the Black Legion focus — are loot-referenced
  and stay.)
- Slot-pool entries: 9,980 -> 9,781.
- 16 npcgear records kept with evidence (12 via enemy loot tables/fields:
  9 faction shoulders, Kymon's shield, the Black Legion captain's focus,
  the Kurn chieftain axe, the Black Lodge boy's stuffed bear; 3 via the
  player-character corpse-loot template fields).

## Impact

- Bounded benchmarks: unaffected — all known-optimum instances are
  synthetic models whose `ItemDb` fixtures leave `not_player_usable`
  empty, so their feasible sets are unchanged. `BENCH_FINGERPRINT`
  (`crates/gd-search/src/bench.rs:65`) is NOT bumped: the optima table
  it guards was computed over synthetic instances whose pools are
  identical; the only live-data bench instance (full-scale) has no known
  optimum.
- `EVALUATOR_SEMANTIC_VERSION` (`crates/gd-evaluator/src/hashes.rs:133`)
  is NOT bumped: evaluation of any given build is unchanged; only the
  search feasible set shrank.
- Owner build: all owner gear is legitimate player items — the
  optimize-mode owner-spec smoke, the imported-save anchors test (sheet
  153,043 line), the granted-skills smoke, and the acceptance fixture with
  imported rolls all pass with unchanged numbers.
- No fixture repins, no bench-table changes.

## Regression tests

- `items::tests::player_eligibility_excludes_unreferenced_actor_gear_and_keeps_referenced_drops`
- `items::tests::player_eligibility_keeps_the_item_namespace_and_sandbox_references_do_not_count`
- `validation::tests::non_player_item_is_flagged_with_the_specific_code`
- `search::tests::locks_ignore_non_player_usable_items_and_fail_closed_when_only_npc_gear_matches`
- `search::tests::set_repair_never_equips_non_player_set_members`
- `search::tests::player_eligibility_pools_exclude_npc_only_records_live_data` (live data; pins 199 excluded and the kept drops)
- `tests::spec_with_npc_only_item_fails_validation_with_the_specific_diagnostic_live_data` (gd-cli, live data)

## Commands run

- `cargo check --workspace --all-targets` — clean.
- `cargo fmt --check` — clean.
- `cargo clippy -p gd-model -p gd-search -p gd-cli --all-targets` — no new
  warnings (same warning set as the pristine tree).
- `cargo affected run` — 417 affected tests pass (261 skipped/live-gated).
- New tests by name (not in the coverage DB): 7 new tests, all pass.
- Live-data tests by name with `GDMM_REAL_TEST=1 --release`: the three
  owner-build smokes, the acceptance roll fixture, and the two new
  live-data eligibility tests — all pass.
- gd-model full lib suite: 205 passed, 1 pre-existing failure
  (`audit::tests::dev_mode_rejects_unknown_fields_on_installed_data_live_data`
  — the documented P0-D strict-audit failure, reproduced identically on
  the pristine tree).
