# M8 — Exact mastery/skill/attribute allocator

- **Phase**: 1
- **Status**: not started
- **Depends on**: M4, M5 (hard gate — marginals must be correct), M6
  (energy budgets), M7 (rate model)
- **Blocks**: M9 (harness benchmarks it), M13, B
- **Gate**: yes — replaces skill SA; the review's "most important
  modification" after the ledger/matrix gates

## Context

From the review (revised step 5): replace the separate skill SA AND the
attribute SA with an exact allocator over mastery, skill, and attribute
points, including equipment requirements and breakpoint moves. Attribute
allocation is too small for SA: with only Physique/Cunning/Spirit you can
enumerate all legal distributions, or compute minimum allocations for
equipment requirements and enumerate the remainder. Jointly solve
attributes and equipment requirements during gear repair.

Also: the review flags that the 14-slot model represents one active weapon
set; the game supports a secondary weapon set. Decide and document: either
model weapon swap or explicitly mark it unsupported (the spec format gains
an explicit marker either way).

## Scope

1. **Exact allocator** replacing `skills_sa` (and attribute SA) with one of:
   beam/DP over the two mastery trees using the evaluator's exact marginal
   gains (per-point, per-breakpoint), with multi-point moves:
   - ±1 point, to breakpoint, max/zero, sibling moves, mastery unlocks
   - respect exclusives legality (one exclusive max), active-count
     constraints (A), point budget, energy (M6), rate (M7)
2. **Attribute solving**: enumerate legal attribute distributions
   (or minimum-for-requirements + enumerate remainder), jointly with gear
   repair for equipment requirements of both weapons (both sets if weapon
   swap is modeled).
3. **Weapon swap decision**: document the chosen stance in `SYSTEM.md`
   §3/§5 and the spec format; if unsupported, validator emits a warning
   when a secondary set is present in a spec; if supported, requirements
   must be satisfiable by one set of attributes.
4. The allocator is deterministic (seeded) and exposed as a standalone
   component so M9 can benchmark it against exhaustive enumeration.
5. Marginal gains come from the evaluator, not a surrogate (exactness
   requirement), using the M12 cache later if speed requires.

## Non-goals

- No devotion changes (M10).
- No whole-build ALNS (M13).
- No CP-SAT (M14).
- No rolls (M11).

## Read first

- `crates/gd-model/src/search.rs` (`skills_sa`, `spend_remaining`,
  `random_init`, attribute SA), `quality.rs` (constraints), `skills.rs`
- `ROADMAP.md` milestones 8; `SYSTEM.md` §5, §7 (search), §10 item 5
- M4 ledger output (marginal correctness), M6/M7 results

## Acceptance criteria

- On the Grenado fixture and one spam-caster archetype, the allocator
  matches exhaustive enumeration on a reduced point budget (test with
  budget ≤ 30 points; enumerate brute-force in the test).
- Attribute phase: given fixed gear, enumerating legal distributions beats
  or matches the old attribute SA on the same budget (benchmark in M9).
- Weapon-swap stance is documented and enforced by validator/tests.
- Honest-build DPS strictly improves over the current SA result (~6.4k)
  on the same wall clock; no feasible build regresses on constraints.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- search 2 5 --skill grenado --seconds 30 --top 3
# compare: DPS >= previous SA result, constraints all met
cargo clippy --release
```

## Report back

Allocator design chosen, enumeration-vs-allocator test results, weapon-swap
stance, honest-build comparison table (old SA vs exact), and an
`OPTIMIZER_PROGRESS.md` entry (search semantics change — skill SA retired).
