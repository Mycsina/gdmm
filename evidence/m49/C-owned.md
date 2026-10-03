# M49 C1 — owned inventory resolver census

Status: one read-only run of the current `gd-model` builder and `gd-search`
physical resolver against the retained M48 CCarlos inventories. No source
inventory, save, transfer file, or installed game data was changed.

The loader used the installed Grim Dawn data store at
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program
Files (x86)/Steam/steamapps/common/Grim Dawn`. It returned the same data
fingerprint recorded in C1 preflight:
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
The Store cache was a read-only hit. The production `build_item_db` and
`resolve_physical_pool` code were used; the raw input envelopes were the M48
files `ccarlos-with-transfer.json` and `ccarlos.json`.

| Envelope | Input rows | Candidate gear (`resolved`) | Typed known non-candidates | Blocking unresolved | Restored physical rows |
|---|---:|---:|---:|---:|---:|
| Player save + shared transfer | 210 | 67 | 143 | 0 | 210 |
| Player save only | 44 | 39 | 5 | 0 | 44 |

Known non-candidate counts in the 210-row envelope were 52 components, 4
augments, 39 one-shot consumables, 17 quest items, 14 faction boosters, 4
usable-skill items, 4 difficulty unlocks, 3 notes, 2 devotion resets, 2
attribute resets, and 2 faction warrants. The 44-row envelope contained 3
notes, 1 one-shot consumable, and 1 augment. The typed counts sum exactly to
143 and 5 respectively.

The four equipped story-sign rows are `signh.dbr` (Head), `signt.dbr` (Chest),
`signf.dbr` (Feet), and `signs.dbr` (Shoulders). Store classes and the decoded
equipment slots agree. The current `ItemDb::is_player_usable` predicate returns
`true` for all four, and none is in `not_player_usable`; therefore the current
resolver counted them as candidate gear (67/39, rather than 63/35). This is a
precise result of the existing predicate, not independent proof that the
player can obtain those story records as loot. Retain this limitation in any
claim about player usability. The existing predicate must be reviewed before
any stricter source rule is introduced.

For each envelope, the census compared every original `OwnedItemInstance`
against the snapshot produced by `into_inventory_snapshot`, keyed by its
existing physical `instance_id`; all IDs and all row fields matched. Both
`source_fingerprints` maps were unchanged, and every incoming unresolved
diagnostic remained present. No rows, seeds, layers, reroll counters, or stack
counts were changed. The raw envelopes, complete per-row ledger, and original
fingerprints are documented in `evidence/m49/C1-preflight.md`.

Focused code gates passed before this census: `cargo test -p gd-model --lib`
(332 passed), `cargo test -p gd-search item_pool::tests --lib` (18 passed), and
`cargo test -p gd-cli owned_mode_rejects_legacy_pool_rows --bin gd-cli` (1
passed). The one-shot census also asserted row/fingerprint conservation. Its
temporary example source was removed after the run.
