# M17 — Scenario-based survival + circuit breakers

- **Phase**: 3
- **Status**: not started
- **Depends on**: M6 (burst/recovery energy), M15 (target ensembles),
  M16 (rotation-aware sustain)
- **Blocks**: M18
- **Gate**: no

## Context

From the review (revised step 17): replace the current survival scalar
(geometric mean of life/DA/armor×absorption) — not physically meaningful
for endgame builds — with scenario profiles. Scenarios from the review:
trash/AoE, fast small hits, large burst, spell burst, sustained boss,
celestial. Model: burst percentiles, time to death with/without healing,
circuit-breaker coverage, CC exposure. Armor/DA/absorption are nonlinear;
block, fumble, dodge, sustain, CC exposure are currently unmodeled.

## Scope

1. **Scenario profiles**: per-scenario incoming-damage model (hit size
   distribution, hit rate, damage types, CC, burst windows). Each scenario
   defines: effective hit chance (vs player DA), expected incoming DPS
   (by type), burst profile (percentiles of window damage).
2. **Outcome metrics** per scenario: time to death (no healing), time to
   death with sustain (life regen/leech at rotation-derived rates from
   M16), burst-survival percentile (e.g. survives 99th-percentile window),
   circuit-breaker coverage (which procs/cooldowns trigger and their
   contribution), CC exposure (time CC-vulnerable given CC-immune uptime).
3. **Player defense model**: flat/damage-reduction mechanics from the
   sheet, absorption vs physical, %damage-absorbed sources, block/fumble/
   dodge if data supports (else documented approximation with M1 coverage
   reference).
4. **Wiring**: survival becomes an ensemble over scenarios (M15
   aggregation machinery reused: worst-scenario floor, primary-with-floor);
   the old `survival_weight`/baseline flags are superseded (keep a compat
   mode that maps the old scalar onto the balanced preset, documented in
   `OPTIMIZER_PROGRESS.md`).
5. Circuit breakers (Blast Shield, Arcane Will etc.) modeled as stateful
   defensive events (cooldown/refresh per M16 stream), not averages.

## Non-goals

- No Pareto archive (M18).
- No leveling (M19).
- No full combat simulation of player movement/positioning.

## Read first

- `ROADMAP.md` milestone 17; `SYSTEM.md` §4 (survival), §8 items 1, 9
- M6 (energy verdicts for sustain), M15 (ensemble machinery), M16
  (rotation sustain rates)
- `crates/gd-model/src/charsheet.rs` (defense folding), `quality.rs`
  (survival constraints)

## Acceptance criteria

- Each scenario produces the outcome metrics; a build's TTW-with-healing
  tracks its leech/regen inputs linearly on a fixture (unit test).
- Circuit breaker: a build with Blast Shield survives a burst window it
  dies to without (fixture), and the proc's cooldown/refresh is
  rotation-derived.
- Worst-scenario floor constraint expressible via CLI
  (`--min-survival <scenario>=<floor>` style).
- Old balanced objective still reproducible via compat mode (numbers
  differ but semantics documented).
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- build <spec> --scenarios all
cargo run --release -- search 2 5 --skill grenado --objective robust \
  --floor celestial=1.5 --seconds 60
cargo clippy --release
```

## Report back

Scenario definitions, outcome metric semantics, circuit-breaker model,
compat-mode behavior, and an `OPTIMIZER_PROGRESS.md` entry (survival
semantics change).
