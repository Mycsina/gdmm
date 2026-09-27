# M46 — Base-item level legality

Status: implementation and focused gates complete.

## Finding

`gd-model::items::Item.reqs[0]` is populated from the base record's
`levelRequirement` field. `Item` documents `reqs` as level, strength, dexterity,
and intelligence. `gd_search::search::item_requirements_met` rejects a gear
candidate when `level < item.reqs[0]`; the constraint kernel also treats item
level deficits as hard failures.

Before this change, `BuildValidator::validate_gear` resolved base items and
checked slot compatibility, player eligibility, and loadout legality without
checking `item.reqs[0]` against `Build.level`. Other equipped layers already
reported level violations. This left direct validation and session mutation
less strict than search.

## Disposition

Central validation now reports `BaseItemLevelRequirement` when an equipped
base item's `levelRequirement` exceeds `Build.level`. A positive fixture at
the exact required level and a negative fixture one level below cover the
boundary. The search fixture checks that `gear_requirements_met` and central
validation both reject the same over-level candidate; no search predicate or
evaluator code changes are needed.

Save import continues to preserve the imported spec for diagnosis. No contract
exempts imported gear from later validation. As elsewhere, loaded game data is
the interpretation source; a stale fingerprint warning does not bypass current
legality.

No raw live ARZ or controlled in-game capture was available in this worktree.
The evidence is the current parser mapping plus established search and
constraint-kernel eligibility rules; this change does not claim new live-game
revalidation.

Impact class: `LEGALITY`. Evaluator formulas, numerical results for builds that
pass legality, ranking, persisted schemas, and evaluator semantic identity are
unchanged. Search candidate reachability is unchanged; direct validation now
rejects the same under-level base-item case that search already rejected.

## Verification

- `cargo test --release -p gd-model base_item_level_requirement_is_checked_at_character_level` — 1 passed.
- `cargo test --release -p gd-search composed_kernel_repair_never_defers_level_requirement` — 1 passed.
- `cargo fmt --all -- --check` — passed.
- `git diff --check` — passed.
- `cargo clippy --release -p gd-model -p gd-search --all-targets` — passed with existing warnings in unrelated model, evaluator, constraint, and search code; no warning points to the changed validator or parity assertion.
