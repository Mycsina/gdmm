# M1 — Extractor provenance + schema-coverage report

- **Phase**: 0 (do first — the review's #1 immediate change)
- **Status**: not started
- **Depends on**: nothing (root milestone)
- **Blocks**: M4 (soft), M5 (coverage feeds archetype work), M11, M20
- **Gate**: no

## Context

The review's first immediate change: hash and version provenance must come
first, because the v1.3.0.x patch series introduced new templates and stat
fields (`Skill_WPAttack_Radius`, `% Total Resist`, `% Crowd Control Resist`,
channeling-time defensive attributes, fixed-order skill-modifier loading,
new loot-table behavior). Current version tracking is a displayed version
string; the current official build is v1.3.0.2 Hotfix 2. A parser that
silently ignores a new field produces plausible but wrong builds.

Review principle: unknown relevant fields are a **warning in release mode**
and a **test failure in development mode**.

## Scope

1. **Provenance block** — emitted by every data import (`census`, `index`,
   and any subcommand that loads data), including:
   - game executable version string AND file hash
   - SHA-256 (or similar) of each loaded `.arz` and `.arc` file
   - expansion set detected (base/GDX1/GDX2/GDX3 / FoA)
   - record count by template
2. **Coverage report** (`cargo run --release -- coverage` or extended
   `census` output):
   - per skill template: `supported` / `parsed, evaluation unsupported` /
     `partial` / `unsupported` (e.g. `Skill_AttackSpell`, `Skill_WPAttack`,
     `Skill_WPAttack_Radius`, `Skill_Channeler`, `Skill_PetAttack`)
   - per stat field: `supported` / `unsupported` / `ignored` (e.g.
     `defensiveFire`, `defensiveTotalResistanceModifier`,
     `defensiveCrowdControlResistanceModifier`)
   - records that failed normalization, with the failure reason
3. **Field-tracking instrumentation** in `gd-data`: records and fields that
   the typed model does not consume must be enumerable. Distinguish
   "known-irrelevant" (ignored deliberately, listed) from "unknown"
   (not classified — the warning/test-failure case). Reject any record
   whose normalizer drops an unknown field in `cfg(debug_assertions)`.
4. Hash the loaded data at model-load time and surface it in every search
   result header and in `SYSTEM.md` validation section.

## Non-goals

- No evaluator behavior changes (this milestone is observational).
- No new archetype mechanics (M5).
- No seed/jitter roll parsing (M11).
- Do not fail release-mode startup on unknowns — warn and continue (the
  failure case is development-mode tests).

## Read first

- `crates/gd-data/src/arz.rs`, `arc.rs`, `record.rs`, `census.rs`
- `crates/gd-cli/src/main.rs` (subcommand wiring: `census`, `index`)
- `ROADMAP.md` §"The three changes to make immediately" and ref [1]

## Acceptance criteria

- `cargo run --release -- census` (or `coverage`) prints the full provenance
  block (hashes for every arz/arc, version, expansion set, record counts)
  and the coverage tables for skill templates and stat fields.
- Every unknown field encountered during a dev-mode data load fails a test;
  release mode logs a warning per record path + field name.
- Counts are stable across two runs (hash/idempotency).
- Existing 122-test suite still passes; `cargo clippy --release` clean.

## Verification

```
cargo test --release
cargo run --release -- census
# then inspect: provenance block present, coverage tables present,
# no record in the "failed normalization" bucket without a reason
cargo clippy --release
```

## Report back

Files touched, the coverage tables themselves (paste the output), whether
any previously-unknown v1.3 fields surfaced (e.g. the ones from the review),
and a ready-to-paste `OPTIMIZER_PROGRESS.md` entry (data-provenance change).
