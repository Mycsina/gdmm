# M18 — Pareto archive + user-facing presets

- **Phase**: 3
- **Status**: not started
- **Depends on**: M15 (ensemble objectives), M17 (scenario survival)
- **Blocks**: nothing (final user-facing milestone; M19/M20 are parallel
  tracks)
- **Gate**: no

## Context

From the review (revised step 18): the current "balanced" preset collapses
everything into one scalar. Replace with a Pareto archive (epsilon-
dominance) exposed behind presets. The review's earlier architecture notes:
Pareto archive with epsilon dominance over (main-target DPS, burst
survival, sustained survival, energy sustainability, rotation complexity,
attainability); presets map to points/selections on the front.

## Scope

1. **Pareto archive**: maintain a nondominated set of final builds over
   the objective dimensions (from M15 aggregates + M17 outcomes + M16
   rotation metrics + A complexity + M11 attainability proxy — farmability
   per reviewer). Epsilon-dominance grid with configurable epsilon per
   dimension; archive insertion after each ALNS iteration.
2. **Diversity**: no duplicate-equivalent builds in the archive (semantic
   equivalence via M12 canonical hashes); unique nondominated count is an
   M9 metric (already tracked).
3. **Presets**: map the current `--objective dps|balanced` onto archive
   selections (dps = primary-objective extremum; balanced = knee-point or
   weighted selection); add `--preset` flags for e.g. "celestial-killer",
   "campaign-clear", "survivalist", with documented selection rules.
4. **Output**: `--archive <path>` writes the full front (JSON: builds +
   per-dimension scores); `gdmm archive <path> --dimensions ...` renders a
   table/CSV for the user.
5. Regression: the M9 benches report unique-nondominated-count; archive
   behavior pinned on a small instance (known front computable by
   enumeration).

## Non-goals

- No new scenario/objective work (M15/M17).
- No leveling (M19).
- No seed optimization (M20).

## Read first

- `ROADMAP.md` milestone 18; `SYSTEM.md` §6 (objectives), §7
- M9 (unique-nondominated metric), M12 (hashes for dedup), M15/M17
  (dimensions)

## Acceptance criteria

- Small-instance test: archive front equals the enumerated known front
  (within epsilon); no duplicate-semantic entries.
- `--objective dps` selects the archive extremum; `balanced` selects a
  documented knee/weighted point; each preset maps to a selection rule
  with a test.
- Archive JSON round-trips through `gdmm archive` rendering.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- search 2 5 --skill grenado --archive front.json \
  --seconds 60
cargo run --release -- archive front.json --dimensions dps,survival,clear
cargo clippy --release
```

## Report back

Archive design (epsilon grid, insertion), preset selection rules, the
known-front test, and an `OPTIMIZER_PROGRESS.md` entry (output/objective
surface change).
