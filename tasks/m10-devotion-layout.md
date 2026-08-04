# M10 — Devotion final-layout add/remove search

- **Phase**: 1
- **Status**: not started
- **Depends on**: M4, M5 (evaluator correctness; devotion stats feed the
  sheet), M1 (coverage — devotion fields)
- **Blocks**: M13 (devotion-region repair), M19 (construction paths), B
- **Gate**: no (parallel with M8)

## Context

From the review (revised step 10): split devotion work into four pieces —
7A final-layout optimizer (this milestone), 7B approximate proc-binding,
7C rotation-aware rebinding (M16), 7D construction/respec path (M19). The
urgent correctness fix is 7A: the current beam only grows the set and can
never respec. Official rule to implement: a completed constellation
supports its own affinity after feeder removal, so final layouts can drop
feeders.

## Scope

1. **Add/remove search** over devotion layouts: replace/augment
   `devotions_beam` with moves that add a constellation, remove a
   constellation (valid only if all completed stars stay legal), and
   swap. State: final star set (what is allocated), scored by the
   evaluator exactly as today.
2. **Legality**: star point budget (55), affinity requirements —
   a removed feeder's granted affinity may no longer support dependent
   stars (the "completed constellation supports own affinity" rule applies
   only to the constellation's own stars), one Crossroads variant per
   color allowed, all-variants rule retained (multiple Crossroads colors
   may coexist).
3. **Search strategy**: a small local search or beam over layouts with the
   remove move (start from the current beam result), dominance pruning
   (a layout that gives a subset of granted stats with higher cost is
   dominated). A transposition table keyed by allocated star set (Zobrist
   hash — the M12 scheme can reuse it).
4. Validator additions: devotion layout must be legal in isolation (no
   dependence on feeders that are absent), matching the final-layout
   semantics.

## Non-goals

- No construction-path generation (M19).
- No proc-binding optimization (7B is out of this milestone's scope —
  binding stays "always-on devotion auras + current defaults").
- No rotation-aware anything (M16).
- No ALNS (M13).

## Read first

- `crates/gd-model/src/devotions.rs` (constellations, affinities, stars),
  `search.rs` (`devotions_beam`, `fill_devotions`), `validation.rs`
- `ROADMAP.md` milestone 10; `SYSTEM.md` §2 (devotions), §8 item 3,
  §10 item 7
- M1 coverage (devotion stat fields consumed)

## Acceptance criteria

- A fixture where the beam's growing set is suboptimal vs a removable-
  layout search: the add/remove search finds the strictly better layout
  (construct the fixture: a cheap feeder grants affinity for a strong
  constellation that then makes the feeder obsolete).
- Feeder-removal legality tests: removing a feeder is allowed only when no
  other allocated star depends on its affinity (completed-own-affinity
  rule included).
- Validator rejects layouts with missing feeder support.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- search 2 5 --skill grenado --seconds 30 --top 1
# devotion layout printed; compare vs beam-only baseline on the fixture
cargo clippy --release
```

## Report back

Search structure chosen (local search vs beam), the fixture proving
add/remove value, legality edge cases handled, and an
`OPTIMIZER_PROGRESS.md` entry (devotion search semantics change).
