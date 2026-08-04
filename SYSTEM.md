# gdmm — system description (for external review)

This document describes the Grim Dawn build optimizer end-to-end: what it
models from the game data, how it scores builds, how it searches, and the
known approximations. The goal is to get an experienced player's input on
what the optimizer gets wrong or could model better.

## 1. Pipeline overview

1. **Extraction**: the game's `.arz` databases (base + GDX1/2/3) and
   `.arc` text archives are parsed directly into typed records — no manual
   transcription. Record paths (e.g. `records/skills/playerclass02/
   grenado1.dbr`) are the canonical keys; display names come from the
   localization tags.
2. **Typed model**: class trees (skills + modifiers + transmuters),
   items (base items, affixes, components, augments, relics, sets),
   devotions (constellations, star stats, affinities).
3. **Evaluation**: fold a full build (attributes, mastery, skills, gear,
   addons, devotions, set bonuses, relic completion bonus) into a stat
   vector, derive a character sheet (life, DA, OA, armor, resists, speeds,
   CDR, energy), and compute main-skill DPS against a configurable enemy
   target (resists, DA, armor, absorption).
4. **Search**: iterated coordinate descent with restarts inside a wall-clock
   budget — skill simulated annealing, devotion beam, attribute annealing,
   per-slot gear beam, set repair, affix picking, and final point spending.
5. **Validation**: a structural validator (legality) + an acceptance
   fixture (the owner's real level-100 Sorcerer, compared sheet-vs-sheet).

## 2. What the model knows about a build

- **Level 100**; two masteries (50/50 default), attribute points
  (physique/cunning/spirit) from the level budget.
- **Skills**: per-skill level tables parsed from the game arrays; gear
  `+X to skill` bonuses raise the effective level toward the ultimate cap;
  modifiers/transmuters fold into their parent skill's damage; mastery
  bars are cumulative per point.
- **Exclusives**: only one exclusive skill may have points (legality rule);
  the evaluator folds only the active exclusive's stats.
- **Active skills**: a type-based classifier counts press-to-cast skills,
  default-attack replacers, and toggles (used by the `--actives` limiter).
- **Gear**: 14 slots; each piece = base item + prefix + suffix + component
  + augment; relics add their completion bonus; set bonuses by equipped
  piece count (tiered). Affix pools are per-family (armor/jewelry/weapon/
  shield/focus) from the loot-affix table names.
- **Devotions**: constellations with star point costs, affinity given and
  required (5 colors), one pick per Crossroads family; budget 55 points.
- **Resists**: raw totals, difficulty penalties (Ultimate/Ascendant:
  -50% pierce/fire/cold/lightning/poison, -25% aether/chaos/vitality/
  bleeding), display caps, and overcap measured above the current maximum.
- **Damage conversions**: item, set, skill (transmuter), and devotion
  conversions; residual un-converted types stay.

## 3. Damage model (main skill, e.g. Grenado)

1. Skill base damage per level (flat per damage type, from the skill's
   level arrays), plus gear/stat flat damage where the skill has weapon
   damage (Grenado: 0% weapon damage, so sheet flat weapon damage does NOT
   leak in).
2. % damage multipliers: `%X damage`, `%all damage`, `%total damage`,
   elemental/global modifiers, physical% (converted share), class mastery
   bonuses, set bonuses, devotion auras (always-on only).
3. Conversions applied; damage type mix after conversion.
4. Enemy resists: `effective_resist = target_resist - RR_pct - RR_flat`
   where RR comes from (a) `offensiveXReductionPercent/Absolute` stats on
   gear/devotions/skills, (b) pet debuffs (Thermite Mines' negative
   elemental resist debuff). Per-type RR is printed in debug.
5. OA/DA roll: hit chance (vs target DA) and crit chance/multiplier via the
   standard Grim Dawn formulas.
6. Physical damage is mitigated by the TARGET's armor/absorption (never the
   player's sheet armor).
7. Cast rate: skill cooldown after CDR (Grenado 0.65 s at 74% CDR in the
   celestial build), energy cost per use and per second.
8. DPS = (per-hit damage) x rate, summed over the post-conversion type
   breakdown.

## 4. Survival model

- Life (flat + % from physique/mastery/gear), DA, OA, armor + absorption
  (armor x absorption percent is the tankiness metric used in the balanced
  objective), resists with difficulty penalties.
- Proc-gated stats are excluded from the "full-health, no-procs" sheet:
  `Skill_PassiveOnLifeBuffSelf` (Arcane Will, Blast Shield) contribute
  nothing; `Skill_OnHit*` (Vindictive Flame) contribute their always-on
  parts (life regen, total speed, retaliation). Active-skill stats never
  leak into the idle sheet.

## 5. Constraints (all hard, all per the 9 primary non-physical resists)

- `--min-resist` (default 80 effective after difficulty penalty),
  `--min-overcap` / `--max-overcap` (overcap band above the current cap),
  `--min-life`, `--min-da`, `--min-armor`, `--min-absorption`,
  `--max-energy-deficit` (energy/sustain), `--actives min-max` (active
  skill count range).
- Lexicographic ranking: feasible > infeasible; infeasible builds close
  constraint deficits first, never trade them for DPS.

## 6. Objectives

- `dps`: maximize main-skill DPS within the feasible set.
- `balanced`: maximize `(dps/baseline_dps)^w1 * surv^w2` where surv is the
  geometric mean of life/DA/armor ratios vs a configurable baseline.

## 7. Search architecture (all inside one wall-clock budget)

Per restart: random init (mastery split, main skill + modifiers maxed,
sprinkle remaining points, attributes) → 3 passes of:
skill SA (4000 steps, linear cooling, 50% of moves touch the main skill) →
devotion beam (adds constellations round by round, beam width 64, affinity
checked) → attribute SA (800 steps) → per-slot greedy gear beam (beam width
64) → set repair → affix picking (greedy per pool) → final point spend.
Restarts continue until the deadline; only restarts that completed a gear
pass are reported.

## 8. Known approximations (the "what's wrong with it" list)

1. **Procs are binary, not expected value.** Chance-based skills are either
   always-on (folded into the sheet, e.g. Vindictive Flame's always-on
   parts) or completely ignored (Arcane Will, Blast Shield). There is no
   uptime model: on-hit, on-being-hit, and on-life procs should contribute
   `chance x duration / trigger-rate` expected values instead.
2. **No rotation modeling.** A build is "the main skill at its cooldown
   rate". Buff durations, potions, skills with charges, and multi-skill
   rotations are not scored.
3. **Devotion beam cannot respec.** It only grows the set; a constellation
   taken for its affinity can never be removed and replaced after the
   affinity is no longer needed (in-game respec refunds the points).
4. **Per-slot greedy gear beam, no backtracking.** A hard constraint that
   forms a narrow feasible ridge (e.g. a tight max-overcap band) can starve
   the beam: once every candidate for a slot violates, later slots stay
   empty. Wide ceilings work; tight ones need beam re-planning.
5. **Skill SA plateaus.** The main skill is under-invested in practice
   (the celestial build had 1 base point + 23 gear levels; moving points
   into Grenado is worth +8% DPS) and points get parked in no-op actives.
6. **Affix values are fixed at max roll** (no seeded variance); relic
   completion bonuses are modeled as a leaf stat.
7. **Main-skill debuff RR may be missed**: RR is consumed from
   `offensive*ReductionPercent/Absolute` stats and pet debuffs only;
   negative enemy-resist fields on ordinary skill debuff records are not
   verified as RR (Thermite's is; e.g. a -63% fire source seen in GT is
   NOT reproduced by the model — source still unknown).
8. **No leveling path.** Endgame-only: devotion respec during leveling and
   the order of skill investments are not modeled.
9. **Energy reserve / toggles**: toggle costs (energy reserve) are not
   modeled; only main-skill per-use/per-sec costs.
10. **No boss mechanics**: CC, debuff uptime on the player, enemy skills,
    movement, and AoE assumptions are outside the model. The target is a
    static profile: resists, DA, armor, absorption.

## 9. Validation status

- Acceptance fixture: the owner's real Sorcerer (Demolitionist + Arcanist,
  Grenado) — model sheet matches the in-game sheet 1:1 on life/DA/OA/
  armor/resists/speeds; DPS 123,176 (pool formula) vs the in-game tooltip
  base damage.
- The game's save file format is cracked: a character export can be dumped
  and compared item-by-item against the model's gear parsing (seed-to-roll
  derivation still open).
- Grenado tooltip capture confirmed the model's base damage (2,475-2,955
  physical at tooltip level).

## 10. Open questions we would love a player to weigh in on

1. Pool formula: the model needs an additive +254.8% bonus to match the
   game's Grenado number at model levels (or +348.3% at game levels). No
   known stat provides this; is there a hidden per-level multiplier, a
   mastery-derived bonus, or a global damage pool term we are missing?
2. RR sources: which real sources give -63% fire RR in a build whose only
   modeled RR is Thermite's -31% elemental? (Suspect: main-skill debuff
   records we do not consume.)
3. Proc modeling: what uptime assumptions do experienced builders use for
   on-hit vs on-being-hit vs on-life procs (e.g. Vindictive Flame's nova,
   Arcane Will, Blast Shield)?
4. Skill valuation: for a 0%-weapon-damage caster skill, is base skill
   level worth more than maxed modifiers + % damage stack, and does the
   answer change with CDR? (Our annealer under-invests the base skill.)
5. Overcap: what band do serious builds keep (30-60 over cap?), and should
   components/augments carry it while gear carries damage/RR, or is that
   preference not worth optimizing?

## 11. Reproducing

```sh
# full search, celestial target, playable rotation, wide overcap band
cargo run --release -- search 2 5 --skill grenado --seconds 120 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 --enemy-da 3000 \
  --enemy-armor 4000 --enemy-absorption 100 --min-overcap 30 \
  --max-overcap 90 --min-life 15000 --min-da 2800 --min-armor 1800 \
  --actives 1-3 --save build.json

# evaluate a spec (also prints the resistance sheet, actives, RR debug)
cargo run --release -- build build.json
```
