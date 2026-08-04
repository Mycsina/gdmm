# M5 — Archetype evaluator matrix

- **Phase**: 0
- **Status**: not started
- **Depends on**: M4 (hard gate — each fixture uses the ledger methodology)
- **Blocks**: M8, M13, M15
- **Gate**: yes — before any exact search (M8) the evaluator must be correct
  for these paths

## Context

The review's second immediate change. The current evaluator is
Grenado-correct (zero-WD cooldown caster) but several evaluation paths are
untested or unsupported. A perfect optimizer over a Grenado-correct but
WPS-incorrect evaluator is unusable as a general Grim Dawn modeller.

## Fixtures (one spec + one captured tooltip/sheet per row)

| Fixture | Main mechanic | Expected new evaluator work |
|---------|---------------|------------------------------|
| Grenado (exists) | Zero-WD cooldown caster | — (regression anchor) |
| Spam caster | Cast-speed-limited skill | cast-time vs cooldown interplay on rate |
| AAR | Channeled skill | channeled damage (per-channel-tick), channeling fields incl. v1.3 defensive-while-channeling |
| Fire Strike / Cadence | Default attack replacer | attack-speed-driven rate |
| DAR + several WPS | Weapon-pool distribution | WPS renormalization when probabilities total > 100% (official combat guide, ref [2]) |
| Bleed/poison build | DoT stacking and duration | DoT independent per source; duration stacking rules |
| Pet build | Player/pet stat separation | pet stat inheritance (player % bonuses vs pet-only), pet skill levels |
| Retaliation build | Retaliation and RATA | retaliation base + retaliation-% conversion, RATA attacks |
| Berserker build | Shapeshift/form state | `Skill_Shapeshift` form stats (FoA), transformation duration/uptime |
| Cooldown rotation | Multiple interacting casts | multi-skill rotation rate (see also M16; here only a static two-skill fixture) |

Each fixture: legal spec (per existing validation), ledger-controlled
deltas, and a captured in-game reference (tooltip for damage, character
sheet for defense). Follow the tooltip-capture convention established for
Grenado (see M4 "Read first").

## Scope

1. Extend the evaluator (`gd-model`) with the mechanics above, each gated
   and tested in isolation before combination:
   - channeling (damage per tick, channel duration, energy-per-second)
   - default-attack replacers driven by attack speed
   - WPS pool renormalization
   - DoT (per-source independent, duration/stack rules)
   - pet stats (player/pet separation, pet scaling)
   - retaliation + RATA
   - shapeshift form states (stat swap + uptime model)
2. One fixture spec + reference capture per row; fixture scores locked in a
   regression table (table printed by a `gdmm archetypes` command).
3. Cross-check each new field used against the M1 coverage report (do not
   rely on fields the parser does not surface).

## Non-goals

- No search changes (M8/M13).
- No rotation scheduler (M16) — the cooldown-rotation fixture is static.
- No survival scenarios (M17).
- No jitter/roll modeling (M11).
- Weapon swap (M8).

## Read first

- `ROADMAP.md` "Archetype validation matrix" + refs [2]
- `crates/gd-model/src/build.rs`, `damage.rs`, `skills.rs`, `store.rs`,
  `vocab.rs` (which fields are consumed today)
- M1 coverage output (which templates/fields are unsupported)
- `SYSTEM.md` §3, §8 (known approximations that this milestone retires
  partially: WPS, DoT, pet, retaliation, shapeshift)
- Existing fixture: `fixtures/acceptance/sorcerer_ZP4m7YGZ.json`

## Acceptance criteria

- All 10 fixtures evaluate with ledger-attributable terms (M4 method).
- WPS renormalization test: three WPS at 50% each → each effective 33.3%
  (or per official rule); DoT: two sources of the same DoT type stack
  independently with correct durations.
- Pet build: player-side % bonuses do not leak into pet stats (and vice
  versa); shapeshift fixture changes the sheet exactly per the form record.
- `gdmm archetypes` prints the full table with locked values; any later
  evaluator change that moves a row fails the regression table test.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- archetypes   # regression table output
cargo clippy --release
```

## Report back

Per-fixture: what was implemented, the reference-vs-model delta, and any
mechanics left partial (with why). New tests added. `OPTIMIZER_PROGRESS.md`
entry (evaluator coverage change).
