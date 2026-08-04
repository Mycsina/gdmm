# M15 — Target ensembles, robust objectives, separate clear score

- **Phase**: 3
- **Status**: not started
- **Depends on**: M5 (evaluator correct across archetypes before scoring
  across targets)
- **Blocks**: M16 (rotation across profiles), M17, M18
- **Gate**: no — but the review warns the single-target objective invites
  target-exploiting builds; heavy search tuning after M13 should not happen
  before this lands (note in M13: prefer landing M15 early if the harness
  shows target exploitation)

## Context

From the review (revised step 15): the evaluator scores one main skill vs
one configurable target. Add a target ensemble:

- ordinary boss
- high-DA boss
- high-armor physical target
- high-resistance target
- freeze-immune target
- celestial
- dense trash pack
- Shattered Realm boss room

Aggregations to expose: weighted average; geometric mean; worst profile;
worst 20% / CVaR-like; user-selected primary profile with robustness floor.

Constraint example from the review:

```
maximize celestial DPS
subject to: boss DPS >= X, clear score >= Y, no profile below Z% of baseline
```

Clear/AoE must be a separate score, not collapsed into single-target DPS
(v1.3 rebalanced Shattered Realm against single-target burst; ref [4]).
Initial approximate clear score: expected targets hit, area/radius,
projectile count, pierce/chain behavior, cooldown, damage per target,
movement and placement penalty.

## Scope

1. **Target profiles library**: the 8 profiles above as first-class
   `TargetProfile` presets (existing fields + per-profile freeze eligibility,
   DA, armor/absorption, resists, pack density for clear).
2. **Ensemble scoring**: `Objective` gains aggregation modes
   (weighted-avg / geometric-mean / worst-profile / CVaR20 / primary-with-
   floor); robustness floor as a constraint (`--no-profile-below 0.5`).
3. **Clear score**: a separate `clear_score` model (per the approximation
   above), scored on the trash-pack and SR profiles; exposed as its own
   objective (`--objective clear`) and as a floor constraint; printed per
   build.
4. Search: ensemble objective feeds the ALNS/exact allocator objective;
   the allocator's marginal gains are computed against the ensemble (this
   may require per-profile marginals aggregated — keep the exactness rule
   from M8).
5. Regression: the M9 bench instances get an ensemble-mode variant.

## Non-goals

- No rotation engine (M16) — clear score uses the current rate model.
- No survival simulation (M17).
- No Pareto archive (M18).

## Read first

- `ROADMAP.md` milestone 15 + refs [4]; `SYSTEM.md` §3 (TargetProfile),
  §6 (objectives), §7
- `crates/gd-model/src/damage.rs` (TargetProfile), `search.rs` (Objective),
  `crates/gd-cli/src/main.rs` (objective flags)

## Acceptance criteria

- A build optimized on the celestial profile alone performs measurably
  worse on the high-resistance profile than a build optimized with the
  robustness floor (demonstrate on a fixture; document the numbers).
- Clear score is nonzero only for builds with area/projectile/multi-target
  mechanics and responds to radius/projectile-count changes.
- The example constraint (celestial primary, boss ≥ X, clear ≥ Y, no
  profile < Z% of baseline) is expressible via CLI and enforced as a
  constraint (not just a ranking term).
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- search 2 5 --skill grenado --objective ensemble \
  --primary celestial --floor 0.5 --min-clear 0.8 --seconds 60
cargo clippy --release
```

## Report back

Ensemble aggregation semantics, the target-exploitation demonstration,
clear-score model details, and an `OPTIMIZER_PROGRESS.md` entry (objective
semantics change).
