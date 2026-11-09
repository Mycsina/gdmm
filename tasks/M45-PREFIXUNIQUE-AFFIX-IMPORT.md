# M45 — Import source-backed prefixunique affixes

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / FOCUSED-GATES-PASSED

## Preflight

- **Current behavior:** `ItemDb` loads `LootRandomizer` records under ordinary
  `/prefix/` and `/suffix/`, but omits `/prefixunique/`. Save import therefore
  marks the current character's two `prefixunique/a001.dbr` ring prefixes as
  unresolved. Central legality also derives affix polarity from the leaf path,
  so a prefixunique leaf cannot pass even though the installed prefix table
  reaches it.
- **Relevant code:** `gd-model/src/items.rs` record classification,
  `relic_bonus_tables`, and `affix_reachable`; `gd-model/src/validation.rs`
  centralized affix validation; `gd-app/src/import.rs` save item resolution;
  `gd-app/src/parser.rs` imported build-spec resolution; `gd-search/src/search.rs`
  table-derived prefix pools.
- **Invariants:** `INV-SEM-03`, `INV-SRCH-01`, `INV-EPI-03`.
- **Evidence inputs:** supported Steam build `24825149`; game-data fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`; the
  four installed ARZ hashes retained in `target/belt-affix-rule/report.json`;
  exact current `player.gdc` SHA-256
  `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`;
  [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149) and M43's source-backed table-family
  evidence.
- **Exact gap:** prefixunique leaves are not in the prefix lookup pool and
  polarity is inferred from the leaf path instead of the reachable table.
  The exact installed `prefixa001.dbr` links to `prefixunique/a001.dbr`; all
  retained prefixunique leaves are reached through tables under
  `/lootaffixes/prefix/`. Their parent table names provide the existing
  equipment-family restriction. The saved base ring is Common while its
  affix record is marked Legendary, so affix rarity must not be treated as a
  base-item applicability gate.
- **Planned files:** `gd-model/src/items.rs` and focused model/search tests;
  this task, `STATE.md`, and a new append-only evidence report. Update the
  current index without editing the older M38 diagnostic.
- **Impact classes:** `DATA`, `MODEL`, `LEGALITY`, `SEARCH_COVERAGE`,
  `EVIDENCE`.
- **Semantic impact:** imported affix resolution and table-reachable legal and
  searchable prefixes expand to installed prefixunique records. Evaluator
  numbers/ranking, Build and persistence schemas, evaluator semantic identity,
  benchmark identity, and data fingerprint remain unchanged.
- **Required checks:** focused model affix tests, focused search affix-pool
  tests, exact current CrossOver save import plus build legality, format, and
  focused Clippy/check. Coordinate compilation with concurrent GUI work.
- **Non-goals:** special-casing the live save or its two ring slots; bypassing
  centralized legality; accepting leaves without a prefix-table path;
  treating affix rarity as base rarity; changing M43 Waist families, save
  schema, evaluator semantics, or unrelated UI behavior.
- **Stop conditions:** installed data links a prefixunique record through a
  suffix table or has conflicting prefix/suffix polarity; implementing the
  source-backed table path requires a broader base-item family/rank rule; or
  exact save import exposes an unrelated unresolved legality defect.

## Acceptance

- Prefixunique records linked from a prefix table resolve as prefixes.
- `affix_reachable` derives prefix/suffix polarity from the containing table
  and rejects suffix-only or unknown table paths.
- Family restrictions continue to come from each parent table name, including
  Jewelry-only records; no broad equipment-path guess is introduced.
- Ordinary `/prefix/` and `/suffix/` behavior is unchanged.
- The exact current save imports both `prefixunique/a001.dbr` prefixes without
  `UNRESOLVED` markers and its build passes centralized legality.
- No save, ARZ, or executable is modified.

## Results

- The loader indexes `prefixunique` LootRandomizer leaves as prefixes. Central
  legality and search derive polarity from the containing prefix/suffix table;
  family selection still uses the existing table-name classifier.
- Exact current save import passed for SHA-256
  `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` on
  Steam build `24825149` and fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
  Both Ring 1 and Ring 2 resolved to
  `records/items/lootaffixes/prefixunique/a001.dbr`; the import contained zero
  `UNRESOLVED:` values. Building the imported spec in nominal mode exited 0
  with no legality violation.
- `cargo test -p gd-model affix`: 14 passed.
- `cargo test -p gd-search affix`: 7 passed.
- `cargo fmt --all -- --check` and `git diff --check` passed.
- Focused `cargo clippy -p gd-model -p gd-search --all-targets` passed with
  existing warnings, including the known type-complexity warnings.
- No evaluator numbers/ranking, schemas, evaluator semantic identity, data
  fingerprint, or benchmark identity changed. Search can now reach the
  source-linked prefixunique leaves through their table families.
- See [the GD wiki](../../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149) for the artifact observation,
  source interpretation, acceptance commands, and remaining limits.
