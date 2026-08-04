# M6 — Toggle reserve, upkeep, burst/sustained energy

- **Phase**: 0
- **Status**: not started
- **Depends on**: nothing (parallel with M7)
- **Blocks**: M8 (energy budgets), M13, M17 (burst windows)
- **Gate**: yes — energy sustainability is already a hard constraint; a
  build must never be declared feasible while its selected toggles leave
  insufficient usable energy

## Context

From the review: toggle energy reservation is only a "known limitation"
today and must be modeled before advanced search, because `--max-energy-
deficit` can certify a build feasible while its toggles leave no usable
energy. Model, separately: maximum energy, reserved energy, available
energy, passive regeneration, cost per activation, sustained cost per
second, burst-window demand, recovery after burst. Split energy feasibility
into three verdicts: sustained rotation feasible; burst rotation feasible
for N seconds; recovery time after burst.

Example given by the review: a caster that runs dry after 14 seconds may be
fine for campaign packs but invalid for a sustained celestial profile.

## Scope

1. **Reserve model**: toggles (always-on buffs, auras, stances — e.g.
   Flame Touched, Vindictive Flame, Star Pact) reserve their activation cost
   from maximum energy; only available energy = max − reserved feeds the
   burst and rotation budgets. Toggle activation cost is parsed from the
   skill records (already partially present — verify coverage via M1).
2. **Three verdicts** replacing the single `--max-energy-deficit` check:
   - `sustained`: per-second cost (rotation + upkeep) ≤ regen.
   - `burst_seconds`: how long the full rotation can run before dry
     (available energy / net burn rate), configurable N (default 14 s).
   - `recovery`: time to refill after burst to a configurable floor
     (e.g. 50%) at regen rate.
3. Constraint surface: `--max-burst-deficit` / `--max-recovery-time`
   (or folded into the existing energy constraint with new flags — follow
   the existing CLI style). Keep backwards compatibility of the existing
   flag semantics where sensible (document any rename in
   `OPTIMIZER_PROGRESS.md`).
4. Search: the reserve/burst/recovery values join the `ConstraintReport`
   and are printed per result; energy-sensitive phases (SA fitness, beam
   ranking) consume the sustained verdict.
5. Regression: existing energy tests stay green or are explicitly upgraded
   with the three-verdict semantics.

## Non-goals

- No rotation engine (M16) — burst is modeled with the current rate model.
- No survival scenarios (M17).
- No search architecture changes (M8/M13).

## Read first

- `crates/gd-model/src/quality.rs` (constraints, `ConstraintReport`,
  energy deficit path), `build.rs` (energy folding), `skills.rs`
  (toggle/active classifier), `crates/gd-cli/src/main.rs` (energy flags)
- `ROADMAP.md` milestone 6; `SYSTEM.md` §5 (constraints), §8 item 8

## Acceptance criteria

- A build whose toggles exceed maximum energy is infeasible (new test).
- Sustained/burst/recovery are computed and printed per evaluated build
  (debug + result output), with burst length and recovery seconds.
- Existing feasible-set behavior unchanged for builds without toggles.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- build <spec-with-toggles>   # energy block shows
# max/reserved/available, sustained, burst N s, recovery M s
cargo clippy --release
```

## Report back

Verdict semantics chosen, flag changes (for `OPTIMIZER_PROGRESS.md`), any
toggle cost fields missing from the parser (link to M1 coverage), test
changes.
