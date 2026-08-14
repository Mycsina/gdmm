# M22 GDIA loot-pool investigation — owner's Item Assistant database

Date: 2026-08-13. Branch: `m22/gdia-investigation`. Baseline: fb70fe4
(`m21/integration` HEAD). Investigation only: no code changes, the GDIA
database was never opened for writing. Companion files:
`gdia-schema.sql` (full schema dump) and `gdia-inventory-summary.md`
(item counts, samples, per-slot tables).

The owner wants loot-aware search: the search's item pool should be the
items in their GDIA (Grim Dawn Item Assistant) stash instead of the full
game database. This document records where the GDIA database lives on this
machine, what format it has, how items are stored inside it, and what an
exporter must produce so the search can build spec items from it.

## 1. Database location

Item Assistant for Grim Dawn ("IA:GD") stores its state under
`%LocalAppData%\EvilSoft\IAGD\` (`GlobalPaths.CoreFolder` in
`iagd/IAGrim/Utilities/GlobalPaths.cs:291`, LocalAppData resolved at
`GlobalPaths.cs:19`; the SQLite file name is `userdata.db`,
`GlobalPaths.cs:304`, stored in the `data` subfolder, `GlobalPaths.cs:264`).

This machine runs GDIA inside the CrossOver "Steam" bottle, where Wine maps
`LocalAppData` to `drive_c/users/crossover/AppData/Local`:

- **DB**: `~/Library/Application Support/CrossOver/Bottles/Steam/drive_c/users/crossover/AppData/Local/EvilSoft/IAGD/data/userdata.db`
  — 231,395,328 bytes, modified 2026-07-27 20:11.
- Backup copy `userdata.db.bak` in the same folder (221,401,088 bytes,
  2026-07-23 22:18).
- `settings.json` next to it: softcore, no mod (vanilla), loot-from stash
  page 0. No hardcore stash (`PlayerItem.IsHardcore` = 0 for all rows).
- `iagd_hook.log`, `log.txt*`, `itemqueue/`, `replica/`, `backup/` live in
  the same `IAGD` folder; `backup/Monday.zip` (1.4 MB) is a daily backup.
- IA:GD version from `log.txt`: 1.5.9702.23804 (built 2026-07-25), hook DLL
  1.5.9688.8602 — a current build with Asterkarn (FoA) support (see
  `AddAsterkarnFieldsToPlayerItem` in the migration log).

## 2. Format

SQLite 3 (magic `SQLite format 3`, UTF-8, 4096-byte pages, 56,493 pages,
writer/read version 2, file change counter 46, schema cookie 4).
Not encrypted, not a custom format; managed by NHibernate
(`hibernate.sqlite.cfg.xml`, `iagd/IAGrim/Database/SessionFactoryLoader/`).
Schema was evolved in place by migrations (`IAGrim/Database/Migrations/`);
the DB is in **WAL journal mode** (migration `EnableWalJournalMode`).

Full schema: `evidence/m22/gdia-schema.sql`. The tables that matter:

| Table | Role |
|---|---|
| `PlayerItem` | **The stash.** One row per physical item copy. |
| `PlayerItemRecord` | Search index: record paths (base + affixes + materia + pet records) per item, as plain text. Not item data. |
| `DatabaseItem_v2` | IA's ARZ index of all base records (22,413 rows): `baserecord` (unique), `name`, `hash`. |
| `DatabaseItemStat_v2` | ARZ stats per base record (1.85M rows): `Stat`/`TextValue`/`val1`. Slot = `Stat='Class'`. |
| `ComputedItemStat` | Precomputed seed-applied stats per player item (34,987 rows; stat filter support). |
| `buddyitems_v6` | Cloud-shared items (empty on this machine). |
| `deletedplayeritem_v3` | Tombstones of items deposited back in-game (empty). |
| `settings` | Empty here; runtime settings live in `settings.json`. |

### 2.1 How an item is stored (`PlayerItem` columns)

| Column | Meaning (source-verified) |
|---|---|
| `baserecord` | Base item record path, e.g. `records/items/geartorso/b011b_torso.dbr` |
| `PrefixRecord` / `SuffixRecord` | Affix record paths (empty when none) |
| `ModifierRecord` | Modifier record (rarely used) |
| `TransmuteRecord` | Transmute/visual-override record (set on 1,152 of 4,033 items — see pitfalls) |
| `MateriaRecord` | **Component** record path (`records/items/materia/compa_*.dbr`); empty when none |
| `RelicCompletionBonusRecord` | Relic completion bonus record (empty on all 4,033 items) |
| `RelicSeed` | Component seed (u32) |
| `EnchantmentRecord` | **Augment** record path (empty on all items) |
| `EnchantmentSeed` | Augment seed |
| `MateriaCombines` | Component-combine count (0 everywhere) |
| `Seed` | **Item seed (u32)** — drives all stat rolls |
| `StackCount` | Stack size (1 on all items) |
| `RerollsUsed` / `AffixRerollsUsed` | FoA reroll counters (0 everywhere) |
| `AscendantAffixNameRecord` / `AscendantAffix2hNameRecord` | FoA ascendant affixes (empty everywhere) |
| `Name` / `namelowercase` | Display name **including affix text**, computed by IA from the ARZ (empty only for 5 unresolved items) |
| `Rarity` | IA rarity label, **remapped** from the game's `itemClassification` (`DatabaseItem.cs:86`): game `Legendary` → IA `"Epic"`, `Epic` → `"Blue"`, `Rare` → `"Green"`, `Magical` → `"Yellow"` |
| `PrefixRarity` | Double-affix marker 0/1/2 (380 items = 1, 76 items = 2) |
| `LevelRequirement` | REAL; IA-computed (max `levelRequirement` over base + affix records) |
| `Mod` | Mod label; `""` = vanilla |
| `IsHardcore` | 0 everywhere |
| `cloudid`, `cloud_hassync` | Cloud identity/sync flag |
| `created_at` | Mixed epoch units: seconds (old rows, e.g. 1623046722) vs milliseconds (new rows, 1784930918252) |
| `UNKNOWN` | Padding field, 0 everywhere |

The column set mirrors IA's in-game transfer CSV format
(`CsvParsingService.cs:249`, 17 `;`-separated columns: mod, isHardcore,
base, prefix, suffix, seed, rerolls, modifier, materia, completion bonus,
relic seed, enchantment, enchantment seed, transmute, ascendant,
ascendant2h, affix rerolls).

### 2.2 Where the fields come from (game-side serialization)

IA parses `transfer.gst`/`transfer.gsh` and character files with
`iagd/Parser/Stash/Item.cs` / `iagd/Parser/Character/GDItem.cs`. The
on-disk item record (stash format v8+) is, in order: BaseRecord,
PrefixRecord, SuffixRecord, ModifierRecord, TransmuteRecord, Seed(u32),
MateriaRecord, RelicCompletionBonusRecord, RelicSeed(u32),
EnchantmentRecord, AscendantRecord, AscendantRecord2H, UNKNOWN(u32),
EnchantmentSeed(u32), MateriaCombines(u32), StackCount(u32), Rerolls(u32),
XOffset(u32), YOffset(u32) — strings length-prefixed u32. In the transfer
files the values are XOR-obfuscated (`GDCryptoDataBuffer`); **the database
stores them decrypted as plain text**, so the exporter reads `PlayerItem`
directly and never touches the crypto layer.

The character-file reader (`GDItem.cs`) confirms the game-side semantics:
MateriaRecord = component, RelicCompletionBonusRecord = completion bonus,
RelicSeed = component seed, EnchantmentRecord = augment, EnchantmentSeed =
augment seed, MateriaCombines = unknown2.

## 3. Inventory (pool richness)

See `gdia-inventory-summary.md` for the full tables and the 20-item sample
proof. Headline numbers:

- **4,033 items** in the stash, **1,427 distinct base records**, all
  softcore vanilla, 0 stacked (StackCount = 1).
- **1,261 items at level 94+** — the endgame pool is rich. All 23 GD item
  slots are covered; 94+ coverage is ≥ 9 items per slot (chest 114, feet
  98, head 88, ranged1h 84, ranged2h 82 … spear2h 9).
- Affixes: 664 items carry a prefix and/or suffix (662 each; 2 items have
  only one — worth an exporter sanity check). 55 items carry a component.
  0 augments, 0 relic completion bonuses, 0 ascendants.
- Rarity (IA labels, see §2.1): Blue 2,773 (game Epic), Epic 587 (game
  Legendary), Green 668 (game Rare), Unknown 5.
- **Duplicates are real**: 9 copies each of several (baserecord, seed)
  pairs (e.g. `c118_medal`, `c114_head`, `c212_torso`), 5 copies of
  "Totally Normal Arbiter" with identical seed 356,668,220. GDIA keeps
  every deposited copy as its own row (own `Id`/`cloudid`) by design.
- 3 items have `Seed = 0` ("Witch's Effigy" b006a_focus, "Manticore
  Longsword" b008c_sword, "Fortified Doublet" b003a_torso) — fixed-stat or
  quest items as far as the pool is concerned.
- 5 items (`c301`/`c303` records: gun2h, waist, focus, blunt1h, feet) are
  **unresolved inside GDIA itself**: no row in `DatabaseItem_v2`, empty
  `Name`, `LevelRequirement` 0, `Rarity` "Unknown" — i.e. items from a
  newer game build than IA's parsed ARZ. `IsHardcore` 0, `Mod` "".

## 4. Export plan (what the exporter must produce)

One JSON array, one object per `PlayerItem` row (include `Id` as
`gdia_id` for traceability):

```json
{
  "gdia_id": 1683,
  "name": "Mythical Dawnshard Grip",
  "base_record": "records/items/gearhands/d205_hands.dbr",
  "prefix_record": "",
  "suffix_record": "",
  "modifier_record": "",
  "transmute_record": "",
  "component_record": "records/items/materia/compa_corpsedust.dbr",
  "relic_completion_bonus_record": "",
  "augment_record": "",
  "seed": 398867014,
  "relic_seed": 0,
  "enchantment_seed": 0,
  "stack_count": 1,
  "level_requirement": 94.0,
  "rarity": "Epic",
  "rarity_game": "Legendary",
  "slot": "ArmorProtective_Hands",
  "prefix_rarity": 0,
  "is_hardcore": false,
  "mod": ""
}
```

Query shape (Python `sqlite3`, `mode=ro`; see §6 for the CLI caveat):

```sql
SELECT pi.Id, pi.Name, pi.baserecord, pi.PrefixRecord, pi.SuffixRecord,
       pi.ModifierRecord, pi.TransmuteRecord, pi.MateriaRecord,
       pi.RelicCompletionBonusRecord, pi.EnchantmentRecord, pi.Seed,
       pi.RelicSeed, pi.EnchantmentSeed, pi.StackCount,
       pi.LevelRequirement, pi.Rarity, pi.PrefixRarity, pi.IsHardcore, pi.Mod,
       COALESCE((SELECT s.TextValue FROM DatabaseItemStat_v2 s
                 WHERE s.id_databaseitem = d.id_databaseitem AND s.Stat='Class'), '') AS slot
FROM PlayerItem pi
LEFT JOIN DatabaseItem_v2 d ON d.baserecord = pi.baserecord;
```

(If the base name matters, `d.name` is the ARZ-record name; `pi.Name`
includes affix text and is IA-computed — use it only for cross-checking.)

gdmm-side consumption: a spec item = base record + optional prefix/suffix +
optional component + optional augment, with `seed`/`relic_seed`/
`enchantment_seed` attached. The M20 seed engine already reconstructs exact
per-stat rolls from these seeds (this is how `m22/full-build-verify`
reproduced every captured tooltip value), so the pool can feed both
nominal and imported-roll modes. Slots need a small mapping table from
IA's `Class` strings (`ArmorProtective_Chest`, `WeaponHunting_Ranged1h`,
`WeaponArmor_Offhand`, …) to gdmm's slot enum; all 23 IA Class values
appear in this stash (list in the inventory summary).

## 5. Pitfalls

1. **Duplicates** — GDIA keeps every deposited copy as a separate row;
   identical (baserecord, seed) items appear up to 9 times. Either
   dedupe on (base, prefix, suffix, component, augment, seed) or keep
   multiplicity as pool weight. Never assume row count = pool size.
2. **No-ARZ-counterpart items** — 5 rows are already unresolved in IA's
   own index (new-build `c301`/`c303` records, empty name, level 0). The
   exporter must also verify each base/affix record resolves in gdmm's
   ARZ; drop or quarantine failures. (The full record path list to verify:
   1,427 base + the ~200 distinct affix + 20 materia records.)
3. **WAL journal** — the DB runs in WAL mode. If GDIA is running, recent
   commits live in `userdata.db-wal`; a read of only the main file can
   miss the latest items. Open with `mode=ro` + `immutable=1` only when
   GDIA is closed, or copy main + `-wal` + `-shm` together. **Never open
   for writing** — a journal write would modify the owner's live DB.
4. **macOS `/usr/bin/sqlite3` cannot open this file** (3.54.0 fails with
   `unable to open database file (14)` even on a byte-identical copy).
   Python's `sqlite3` with `file:...?mode=ro` works; the exporter should
   use a library, not the CLI.
5. **Rarity remapping** — IA's labels are shifted one step from the game's
   (`Epic`→Blue, `Legendary`→Epic, `Rare`→Green). Export both, or export
   the raw label and map in gdmm.
6. **`created_at` mixed units** (seconds vs milliseconds across rows) —
   do not use for filtering without normalizing.
7. **Seed = 0** on 3 items — fixed/quest items; decide whether the roll
   engine should refuse them or treat them as no-roll.
8. **`TransmuteRecord` set on 1,152 items** — visual-override records,
   stat-irrelevant, but keep them in the export for fidelity.
9. **Stacks** — `StackCount` = 1 everywhere today; still export the field,
   components/materials would use it if the owner ever deposits any.
10. **IA-computed fields** — `Name` and `LevelRequirement` are derived by
    IA from its parsed ARZ, not read from the game. `Name` will disagree
    with gdmm's naming for the same records; treat as metadata only.

## 6. Blockers

None for reading the database: format, schema, encoding and inventory are
all verified above. Open questions for the implementing agent (not
blocking, decision items):

- Which records (base + affix + materia) fail to resolve in gdmm's ARZ
  (the 5 `c3xx` records fail in IA's index already).
- Whether pool multiplicity (duplicates) should become search weight.
- Whether seed=0 and unresolved items are excluded or surfaced.

The GDIA DB was only ever read (`mode=ro`, plus one byte-copy to
`/private/tmp` for querying); nothing in the bottle or in the repo was
modified.
