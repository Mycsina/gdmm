# M46 — Base-item level legality

Status: implementation complete on isolated branch; focused gates passed.

## Scope and preflight

- **Current behavior:** `Item.reqs[0]` is parsed from the base record's
  `levelRequirement`. Search's shared `item_requirements_met` rejects items
  whose requirement exceeds the search level. `BuildValidator::validate_gear`
  checks base-item identity, player eligibility, slot, and handedness, but
  omits that independent level rule. Addons, affixes, and relic completion
  bonuses already check their own level requirements.
- **Relevant types/modules:** `Build.level`, `Item.reqs`,
  `BuildValidator::validate_gear`, and
  `gd_search::search::item_requirements_met`.
- **Invariants:** `INV-SEM-03` (legality vs policy), `INV-SRCH-01` (search
  cannot bypass semantics), and `INV-EPI-03` (fact vs inference).
- **Evidence inputs:** the parser maps DBR `levelRequirement` into `Item.reqs[0]`
  (`crates/gd-model/src/items.rs`); the public field comment defines the
  tuple as level/strength/dexterity/intelligence. Search already compares
  `reqs[0]` to the character level. `import_save_spec` preserves imported
  equipment in the emitted spec; subsequent CLI/session validation is the
  authoritative legality boundary. No imported over-level exemption is
  specified. Stale-data specs remain interpreted against the loaded data,
  with fingerprint mismatch warnings.
- **Exact gap:** direct validator/session/build boundaries accept base gear
  above the build's level even though search eligibility rejects it.
- **Planned files:** model validator and focused unit test; this brief, the
  roadmap index, and a concise evidence report.
- **Impact:** `LEGALITY`; no evaluator numbers, ranking, persistence schema,
  or semantic identity change.
- **Required proof:** validator boundary and below/at-requirement fixtures;
  a search fixture showing `gear_requirements_met` and central validation reject
  the same over-level candidate; focused model/search gates, formatting, diff
  check, and focused release Clippy.
- **Non-goals:** folded strength/dexterity/intelligence legality, import
  rewriting, evaluator changes, game-data parser changes, policy behavior.
- **Stop conditions:** if `reqs[0]` does not represent the base item's
  standalone level requirement, or a documented import contract exempts
  imported gear from current legality, stop and report before expanding scope.

## Handoff

Impact: `LEGALITY`. Files: model validator, search parity fixture, this task,
roadmap/state indexes, and evidence report. Invariants: `INV-SEM-03`,
`INV-SRCH-01`, `INV-EPI-03`. Focused tests passed 1 model + 1 search test;
format, diff check, and release Clippy passed. Evaluator and persistence
identities are unchanged. No live ARZ or controlled capture was available.
Commit SHA is recorded in the final handoff. Recommendation: `MERGE`.
