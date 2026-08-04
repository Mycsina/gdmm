# M16 — Rotation scheduler + rotation-aware proc/devotion binding

- **Phase**: 3
- **Status**: not started
- **Depends on**: M7 (correct isolated rate), M15 (target ensembles),
  A (button-burden model)
- **Blocks**: M17 (survival sustain), (revisits M10 7B/7C proc binding)
- **Gate**: no

## Context

From the review (revised step 16): a rotation engine that models skill
priorities, cast times, cooldown resets, charges, buff/debuff refresh
rules, movement interruption, energy, and a player-defined maximum button
rate. This upgrades M7's "rotation-aware scheduling" from ⬜ to ✅ and
revisits devotion proc binding (M10's 7B approximate binding → 7C
rotation-aware rebinding).

## Scope

1. **Rotation scheduler**: given a build's active skills (per A's
   classification), simulate a player following a priority list:
   - cast time per skill, post-CDR cooldown from cast initiation
   - resets (M7 q per skill), charges, buff/debuff refresh windows
   - movement interruption (configurable uptime loss, default 0)
   - energy (M6 sustained/burst budgets)
   - maximum button rate (A)
   Output: sustained DPS per target profile, action log, energy trace.
   Deterministic event simulation (tick-based), not Monte Carlo, to keep
   it exact and fast.
2. **Rotation-aware proc binding**: devotion procs bound to skills
   recompute expected trigger rates from the simulated action stream
   (on-attack/on-crit/on-hit/on-cast rates, per-target); proc uptime model
   from `SYSTEM.md` §8.1 (refreshable `1-e^(-pλd)`, cooldown
   `min(1, d/(c+1/(pλ)))`) evaluated on the stream.
3. **Rotation-aware devotion rebinding**: the M10 layout search may
   re-bind procs to skills maximizing the new expected-value rates (this
   is 7C; 7B stays as the offline approximation until this exists).
4. Objective/constraint wiring: rotation DPS replaces the static rate
   DPS in the ensemble objective (M15) once validated on the fixtures;
   `--max-actions-per-minute` style constraint from A.

## Non-goals

- No survival simulation (M17).
- No Pareto archive (M18).
- No leveling (M19).

## Read first

- `ROADMAP.md` milestone 16; `SYSTEM.md` §3.7, §8 items 1-2
- M7 deliverable (rate model), A deliverable (button-burden classes), M10
  (binding structures), M15 (ensemble wiring)
- `crates/gd-model/src/build.rs` (rate/DPS pipeline), `damage.rs`

## Acceptance criteria

- Two-skill rotation fixture: scheduler DPS matches hand-computed
  expectation for a scripted priority list (test).
- Energy trace matches M6 verdicts on the same build (dry-out time
  reproduced exactly).
- Proc binding changes vs 7B only when the action stream differs
  materially; each binding decision is ledger-attributable (M4/M12).
- M9 benches: rotation-mode variant included; no worse than static-mode
  floors on the non-rotation instances.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- build <rotation-spec> --rotation   # action log + DPS
cargo run --release -- bench --all --seconds 60 --rotation
cargo clippy --release
```

## Report back

Scheduler design (tick model, priorities), fixture evidence, proc-binding
delta vs 7B, and an `OPTIMIZER_PROGRESS.md` entry (evaluation semantics:
rotation replaces static rate in DPS).
