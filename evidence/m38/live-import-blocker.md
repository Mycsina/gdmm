# Live-save item import blocker

Status: `WAITING_FOR_EVIDENCE` for resolution in a separate `MODEL`/`LEGALITY`
task. This report records a read-only diagnostic; it is not an implementation
change or permission to alter import semantics in M38.

Evidence source: the `live_import_diag_luna` read-only diagnostic handoff dated
2026-09-20. The source and parser paths below were checked in this worktree.
The command is recorded for reproduction; raw terminal output was not included
in the handoff.

## Observed inputs

- Current `player.gdc` size: 21,927 bytes.
- SHA-256: `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`.
- Steam build: `24825149`.
- Game-data fingerprint: `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
- All expansion ARZ files were present.
- The save location is the one recorded in
  [`evidence/m37/gui-v1.md`](../m37/gui-v1.md), which also records the installed
  game-data directory.

## Reproduction and observations

The diagnostic reports using the following zsh command with `GAME_DIR` and
`SAVE` set to those recorded locations:

```zsh
target/release/gd-cli --game-dir "$GAME_DIR" build =(target/release/gd-cli --game-dir "$GAME_DIR" import-save "$SAVE" --main-skill grenado | sed -n '/^{/,$p') --roll-mode nominal
```

The save contains the affix record
`records/items/lootaffixes/prefixunique/a001.dbr`. The data loader in
`crates/gd-model/src/items.rs` places ordinary `/prefix/`, `/suffix/`,
`/lootaffixes/ascended/`, and completion-relic records in their respective
pools, but does not classify `/prefixunique/`. Consequently the save importer
cannot resolve that record as a normal prefix. `gd-app/src/import.rs` emits an
`UNRESOLVED:` marker when an imported prefix is absent from the prefix pool;
`gd-app/src/parser.rs` then reports that it cannot match the prefix.

After the ignored `prefixunique` row was removed from the in-memory diagnostic
model, import exposed another pair of failures: the prefix and suffix on Waist
Woven Cord each fail the existing `AffixInapplicable` legality check. This
shows that simply inserting `prefixunique` records into the normal prefix pool
would not establish legality for the affected waist affixes.

The relevant current code paths are `crates/gd-model/src/items.rs` (record
classification), `crates/gd-app/src/import.rs` (`gear_choice` resolution),
`crates/gd-app/src/parser.rs` (prefix resolution), and the centralized item
legality validation in `crates/gd-model/src/validation.rs`.

## Disposition

This is separate from the GUI interaction redesign. A future task must establish
the correct model representation and legal applicability for unique prefixes
and the Waist Woven Cord prefix/suffix before changing production behavior.
Until then, exact-current-save import acceptance is blocked; no fallback,
relabeling, or GUI-only workaround is accepted. No save, game data, or
production source was modified to produce this report.
