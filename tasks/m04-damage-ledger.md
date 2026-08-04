# M4 — Damage ledger + controlled tooltip audit

- **Phase**: 0
- **Status**: not started
- **Depends on**: M1 (soft — audits must be attributed to a data version)
- **Blocks**: M5 (hard gate), M8
- **Gate**: yes — the audit list below must pass before exact search work

## Context

The review's second immediate change. The conversion-order fix (M3) removed
the invented "+254.8% pool formula" term, but the residual term is
unexplained and must be settled with a damage ledger: controlled differences
(deltas, not totals) per single input change, so every objective term is
either derived from a rule or explicitly known.

Audit list that must pass (each is a controlled-delta experiment vs the
in-game tooltip, Grenado fixture first, then each M5 archetype):

1. Rank sweep with no gear (naked rank 1-16).
2. Percentage-damage increments (+100% phys, +100% fire).
3. Local and global conversion (one conversion at a time).
4. Flat item skill modifiers (+2 Grenado etc.).
5. `% total damage`.
6. Crit damage modifiers.
7. Spirit/Cunning contribution.
8. Cooldown and cast-speed changes.
9. Direct damage vs DoT.
10. Weapon-damage scaling.
11. Life-steal scaling.
12. Multiple item modifiers on the same skill.

## Scope

1. A **ledger builder** in `gd-model`: for a given build, list each damage
   term with its source chain (record path + field + level/stack count),
   accumulated by type, in the official order (base → modifiers →
   conversion → % bonuses). Every final DPS component must be traceable.
2. A **controlled-diff harness** (test + CLI): change one input, record the
   delta in every ledger line. Any term whose delta cannot be attributed to
   a consumed field is a bug.
3. Reconcile the ledger against captured tooltips for the audit list.
   Accept only rule-derived terms; no constant fudge factors.
4. Fix whatever the ledger exposes (expected: some %-bonus double-counting
   paths or attribution errors in `build.rs` / `damage.rs`).

## Non-goals

- No search changes.
- No archetype work beyond Grenado (M5).
- No jitter/roll modeling (M11).
- Do not reintroduce any constant residual term.

## Read first

- `crates/gd-model/src/build.rs` (StatRefs, fold, DPS pipeline),
  `damage.rs` (effective_resist, hit/crit, conversion),
  `skills.rs` (level arrays)
- `SYSTEM.md` §3 (damage model + known approximations) and §10 item 3
- `crates/gd-cli/src/bin/` — tooltip capture tooling used to validate
  Grenado base damage earlier; `fixtures/acceptance/sorcerer_ZP4m7YGZ.json`

## Acceptance criteria

- All 12 audit experiments pass on Grenado with every ledger line
  attributable.
- The ledger is emitted by a CLI command (`gdmm ledger <spec>` or similar)
  with the source chain per term.
- Zero unexplained residual terms in the Grenado fixture (no constants).
- 122+ tests pass; new tests cover the diffs that previously produced the
  phantom +254.8%.

## Verification

```
cargo test --release
cargo run --release -- ledger fixtures/acceptance/sorcerer_ZP4m7YGZ.json
# compare each delta against tooltip captures from the game
cargo clippy --release
```

## Report back

The 12 audit results (expected vs model delta each), every bug found and
fixed, the residual ledger for the acceptance fixture, and an
`OPTIMIZER_PROGRESS.md` entry (evaluator-attribution change).
