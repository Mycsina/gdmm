# M13 — Multi-slot ALNS (small initial operator set)

- **Phase**: 2
- **Status**: not started
- **Depends on**: M5, M6, M8, M9, M10, M11, M12, A, B (everything that
  makes the evaluator right, the search exact at the local level, the
  search measurable, and candidate evaluation cheap)
- **Blocks**: M14
- **Gate**: yes — ALNS is only justified if M9 shows the current search
  plateauing on restricted instances; M12 must make delta evaluation cheap

## Context

From the review (revised step 13): ALNS is a good fit because its defining
feature is choosing among competing destroy/repair operators by their
observed performance (ref [6]) — but start with a few operators only, and
add more only when benchmark results justify them. Candidate operators
suggested: random 2-4 gear slots; resistance-deficit slots; complete set
package; skill branch; devotion region; components and augments.

Feasibility-preserving repair: DPS-biased, constraint-first, set-completion,
resistance-deficit, skill-modifier, conversion-coherent, low-button-count
(needs A), farmability-biased. M8's exact allocator and M10's devotion
layout search become repair operators; M12's cache makes repair cheap.

## Scope

1. **ALNS loop** replacing the current phase sequence as the top-level
   search: destroy (choose operator by weight) → repair (choose by weight)
   → accept (SA-style temperature on the objective delta) → update operator
   weights from observed performance (r/w: rank-based score, in
   search/ALNS terms; simple adaptive weights are fine to start).
2. **Initial operator set** (six, per the review): random 2-4 slots;
   resistance-deficit slots; complete set package; skill branch; devotion
   region; components+augments. No more until benchmarks justify it.
3. **Repair pool** reusing existing components: constraint-first repair
   (resistance completion via affixes/components), set completion, exact
   skill allocator (M8), devotion layout search (M10), energy-aware repair
   (M6), button-burden-aware (A), conversion-coherent, low-button-count.
4. **Measurement**: every M9 metric, per-operator success rates (how often
   a destroy+repair improves the incumbent), per-operator runtime. The
   harness is the contract — ALNS must beat the old pipeline on the
   restricted instances and match/beat it on the full-scale instance.
5. Keep the old coordinate pipeline available behind a flag
   (`--search-mode coordinate|alns`) for the benchmark comparison.

## Non-goals

- No CP-SAT (M14).
- No objective/ensemble changes (M15).
- No rotation/survival (M16/M17).
- No new operators beyond the initial six.

## Read first

- `ROADMAP.md` milestone 13 + ref [6]; `SYSTEM.md` §7 (search weaknesses)
- `crates/gd-model/src/search.rs` (current pipeline to restructure),
  M8/M10/M12 deliverables (repair components), M9 harness (contract)

## Acceptance criteria

- ALNS ≥ old pipeline on all restricted instances (M9 floors); strictly
  better on at least one (the M9 gap instance, if any).
- Operator weight evolution printed (debug): weights visibly shift toward
  successful operators over 60 s.
- All M9 metrics recorded per run; per-operator success rates reported.
- No feasible-set regressions (constraint semantics unchanged; validator
  still passes on every final build).
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- bench --all --seconds 60 --seed-count 30
cargo run --release -- search 2 5 --skill grenado --seconds 60 \
  --search-mode alns --top 3
cargo clippy --release
```

## Report back

Before/after benchmark table (old pipeline vs ALNS), operator success
rates, weight evolution sample, the gap instance result, and an
`OPTIMIZER_PROGRESS.md` entry (search architecture change).
