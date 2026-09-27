# M45 — Prefixunique affix import and reachability

Status: `IMPLEMENTED / FOCUSED-GATES-PASSED`; evidence confidence: `SUPPORTED`.

## Observation

The supported unmodded save is 21,927 bytes with SHA-256
`37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`. It is
from Steam build `24825149`; the installed data fingerprint is
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.

The save importer produced two unresolved Ring prefixes at
`records/items/lootaffixes/prefixunique/a001.dbr` before this change. The
supported installation's four ARZ files are:

| Database | SHA-256 |
| --- | --- |
| `database/database.arz` | `68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` |
| `gdx1/database/GDX1.arz` | `a3d0917dbff0337af144ac8b89ed980a8956e72b1c81c434c7ad00098ad2d4f8` |
| `gdx2/database/GDX2.arz` | `e40df57744bf751c1876a9baa785d3e759cd7bbec4529b44598b458343545a81` |
| `gdx3/database/GDX3.arz` | `a5ae5024515272f2ba7158c13ebb9cd9920e5206e7f9a31535ca258ffd5ba9b2` |

In those ARZ records, `prefixa001.dbr` is a `LootRandomizerTable`; its
`randomizerName1` points to `prefixunique/a001.dbr`, a `LootRandomizer` with
`itemClassification=Legendary`. The save's corresponding base is
`records/endlessdungeon/items/a001_ring.dbr`, a `Common` `ArmorJewelry_Ring`.
The same record audit found 208 prefixunique `LootRandomizer` leaves, each
reachable from one or more `LootRandomizerTable`s under
`records/items/lootaffixes/prefix/`, and no suffix-table links. The table
families remain derived from the parent table names through the existing
classifier.

The retained ARZ audit summary had 208 prefixunique records, 208 distinct
reachable leaves, zero suffix tables, and zero non-prefix tables. The exact
save identity is cross-referenced in
`evidence/m38/live-import-blocker.md`; no original save or game file is part of
this change.

A follow-up polarity audit parsed the same four ARZ files by the hashes above,
then applied the installed root-to-expansion override order before resolving
each `LootRandomizerTable` edge. It found 394 source-shaped prefix table paths
with 24,821 valid ordinary or prefixunique leaf edges (2,904 distinct leaves)
and 460 source-shaped suffix table paths with 31,486 ordinary leaf edges
(2,286 distinct leaves). No generic or otherwise non-polarized parent table
reached any ordinary `/prefix/`, `/suffix/`, or `/prefixunique/`
`LootRandomizer` leaf. All four ARZ parses reported zero parse errors. This
confirms that table-path polarity preserves the supported installed-data
candidate set while rejecting ambiguous synthetic or unknown parent paths.

## Interpretation

The database path and table edge establish prefix polarity. Legality must
derive that polarity from the containing table, because a prefixunique leaf
does not live under `/prefix/`. Its parent table still determines the
equipment family. The Common base / Legendary affix pair in the exact save
also shows that `itemClassification` on this affix is not a base-rarity gate.

The table graph and the exact save support this model rule; they do not prove
the engine's complete table-selection control flow or every modded-data rule.
No special case for the save, Ring slot, or affix `a001` is added.

## Implementation and verification

`ItemDb` indexes prefixunique `LootRandomizer` records in its prefix pool.
Central legality and search use the table path to determine prefix/suffix
polarity, while the existing table-name family classifier continues to limit
equipment families. Unknown table paths and suffix-only links are rejected for
prefix selection.

On the exact save, `gd-cli import-save --main-skill grenado` exited 0, returned
zero `UNRESOLVED:` paths, and resolved both Ring 1 and Ring 2 to
`prefixunique/a001.dbr`. `gd-cli build <imported-spec> --roll-mode nominal`
exited 0 with no legality violation. Both commands used the installed game
directory and matching data fingerprint above; the save and game files were
read-only.

- `cargo test -p gd-model affix`: 14 passed.
- `cargo test -p gd-search affix`: 7 passed.
- `cargo fmt --all -- --check`: passed.
- `git diff --check`: passed.
- `cargo clippy -p gd-model -p gd-search --all-targets`: passed with existing
  warnings; no new warning was emitted by the changed code.

The change affects `DATA`, `MODEL`, `LEGALITY`, `SEARCH_COVERAGE`, and
`EVIDENCE`. It changes which installed prefixes can resolve, validate, and
enter search. It does not change evaluation numbers, ranking, Build or
persistence schemas, evaluator semantic identity, benchmark identity, or the
data fingerprint. M43's Waist family correction remains an independent rule.
