# M7 — Correct isolated cooldown-reset rate

- **Phase**: 0
- **Status**: 🔶 current implementation is a useful approximation; to be
  corrected here
- **Depends on**: nothing (parallel with M6)
- **Blocks**: M8 (allocator marginals), M16 (rotation scheduler)
- **Gate**: yes — for the exact allocator, marginal gains must come from a
  rate model that does not overstate sustained throughput

## Context

From the review: the current Ulzuin's Chosen model uses
`expected casts per cycle = 1/(1-q)`, which correctly estimates the expected
number of casts in a reset chain but overestimates sustained throughput when
multiplied into the ordinary cast rate, because it ignores cast animation
time and global action occupancy.

Status reclassification (already applied in ROADMAP.md):
- ✅ Reset-chain count (current `1/(1-q)`)
- 🔶 Sustained rate approximation — THIS milestone
- ⬜ Rotation-aware scheduling — M16

## Scope

1. Replace the sustained-rate term for a skill with a cooldown-reset
   passive using the review's isolated model:

   ```
   a = minimum time between consecutive casts (cast/animation time)
   C = post-CDR cooldown measured from cast initiation
   q = reset probability (per-cast, capped as today at 0.95)

   expected interval = q·a + (1-q)·max(C, a)
   cast rate = 1 / expected interval
   ```

2. Keep the reset-chain count term where it feeds energy cost (extra casts
   consume energy) — but make the two terms explicit and named in the
   ledger (M4).
3. Re-run the Ulzuin's Chosen fixture; the honest build's rate must drop
   relative to the current 0.571/s when `a > 0` (i.e. when cast time is
   non-negligible vs the 1.75 s post-CDR cooldown, the old model is fine;
   when `a ≈ C` it materially overstates).
4. `a` comes from the skill record's cast/attack fields; if the parser does
   not surface it, use the M1 coverage gap list and add the field (that is
   in scope here).
5. Document the residual approximation ("ignores other skills consuming
   animation time") in `SYSTEM.md` §8 and the fixture.

## Non-goals

- No rotation engine (M16).
- No energy-model changes beyond the already-committed reset-cost term
  (M6 is separate).
- No search changes.

## Read first

- `crates/gd-model/src/build.rs` (reset implementation: scan for
  `skillCooldownReduction`/`skillCooldownReductionChance`, rate multiplier,
  energy scaling), `skills.rs`
- `SYSTEM.md` §3.7 (current model) and §10 item 4
- M1 coverage output for cast-time fields

## Acceptance criteria

- Unit tests for the new expected-interval formula: q=0 (rate = 1/max(C,a)),
  q→1 (rate → 1/a), and the reported fixture numbers with a > 0.
- Honest-build fixture DPS decreases by the expected amount (no more than
  the 1/(1-q) overstatement); the rate is reported as
  `sustained rate (reset approx)`.
- Ledger shows reset-chain casts vs sustained-rate casts as separate terms.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- build /tmp/gdmm-celestial-honest.json   # reset rate line
cargo clippy --release
```

## Report back

New rate vs old for the fixture, the cast-time source used, tests added,
`OPTIMIZER_PROGRESS.md` entry (evaluator rate change).
