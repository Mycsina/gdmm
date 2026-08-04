# gdmm — system description (for external review)

This document describes the Grim Dawn build optimizer end-to-end: what it
models from the game data, how it scores builds, how it searches, and the
known approximations. The goal is to get an experienced player/developer's
input on what the optimizer gets wrong or could model better. It is updated
as correctness bugs are found and fixed; the "open questions" section is the
current list of things we would love a second opinion on.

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
- **Exclusives**: only one exclusive skill may have points (legality rule
  + validator error). Reckless Power and Star Pact are both verified
  exclusive toggles (`exclusiveSkill=1`, `Skill_BuffSelfToggled`; the wiki
  lists Star Pact as Active/Toggle/Exclusive "must be toggled, only one
  Exclusive Skill can be active").
- **Active skills**: a type-based classifier counts press-to-cast skills,
  default-attack replacers, and toggles (used by the `--actives` limiter).
  Verified with records + wiki: Stun Jacks is an ACTIVE skill (mana cost +
  3 s cooldown); Flame Touched is a toggle aura; Vindictive Flame is a
  toggle (always-on passive part + procced nova); passives and procs
  (`Skill_OnHit*`, `Skill_Passive*`, `Skill_Secondary*`) are not actives.
- **Gear**: 14 slots; each piece = base item + prefix + suffix + component
  + augment; relics add their completion bonus; set bonuses by equipped
  piece count (tiered). Affix pools are per-family (armor/jewelry/weapon/
  shield/focus) from the loot-affix table names.
- **Item rarity / affixes**: items carry `itemClassification`
  (Common/Magical/Rare/Epic/Legendary/Set). **Only Magical and Rare
  (monster-infrequent) items roll prefixes/suffixes**; Epics and
  Legendaries are fixed as defined, Set pieces are fixed, Commons have no
  affixes. The search, the evaluator, and the validator all enforce this —
  a prefix/suffix on any other classification is an error and is ignored
  in evaluation. (This was a major correctness bug: the search used to
  stack +2 Grenado "Arcane Balance" suffixes on 11 legendary slots.)
- **Epic/legendary stat rolls**: we scanned the equipped legendaries for
  ranged stat arrays and found none in this data (v1.3.0.5) — stats are
  single values. If the game does roll epic/legendary stats within ranges,
  the range encoding is not in the arz records we read; please tell us
  where it lives.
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
   elemental resist debuff), (c) **negative `defensive{Type}` fields on
   allocated non-sheet skills** — e.g. Olexra's Flash Freeze's buff record
   (`SkillBuff_DebufFreeze`, "massive freeze + cold dmg pbaoe debuff with
   reduced fire resist") debuffs -10%..-125% fire resist per level, now
   consumed as % RR. Per-type RR is printed in debug.
5. OA/DA roll: hit chance (vs target DA) and crit chance/multiplier via the
   standard Grim Dawn formulas.
6. Physical damage is mitigated by the TARGET's armor/absorption (never the
   player's sheet armor).
7. Cast rate: skill cooldown after CDR, energy cost per use and per second.
8. DPS = (per-hit damage) x rate, summed over the post-conversion type
   breakdown.

Example (the "celestial" Sorcerer build, honest gear): RR = Fire 91%
(27% Thermite Mines + 64% Flash Freeze at 8 levels) and Cold/Lightning 27%.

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
64) → set repair → affix picking (greedy per pool, Magical/Rare items
only) → final point spend. Restarts continue until the deadline; only
restarts that completed a gear pass are reported.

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
5. **Skill SA plateaus — currently CRITICAL.** The main skill is
   under-invested in practice. This was masked by the affix bug: the old
   builds stacked +2 Grenado suffixes on 11 legendary slots (effective
   Grenado 24 from 1 base point). With affixes restricted to Magical/Rare
   items, the search now keeps Grenado at 16 base (init maxes it and the
   SA holds it), but the annealer still spreads the remaining points into
   6-point dips across every skill instead of stacking the % damage engine
   (Flame Touched, Iskandra's, Fabric of Reality at 12; Star Pact; % gear),
   so honest builds score ~5k DPS against the celestial target. The skill
   phase needs real work (greedy coordinate ascent after the gear pass,
   or main-skill-anchored moves); this is the #1 problem to fix.
6. **Affix values fixed at max-ish single values** (no seeded variance);
   relic completion bonuses are modeled as a leaf stat. Ranged epic/
   legendary stat rolls were not found in the arz data (see section 2).
7. ~~Main-skill debuff RR was missed~~ — FIXED: negative defensive{Type}
   fields on allocated non-sheet skills are consumed as % RR (Olexra's
   Flash Freeze fire debuff verified at -10%..-125% per level).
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
- 121 unit tests pass (constraints, affix legality, exclusives, actives
  classifier, devotion families, RR debuffs, validator).

## 10. Open questions we would love a player/developer to weigh in on

1. **Skill valuation (critical).** For a 0%-weapon-damage caster skill
   (Grenado), how much is base skill level worth vs maxed modifiers +
   % damage stack? Our annealer currently drains the base skill; with the
   affix crutch gone this costs ~99% of DPS. Is the marginal value of
   Grenado 16 over Grenado 1 huge (we measured +8% when gear carried it to
   24, but +40x now that it doesn't)? What do real Grenado builds do?
2. **Pool formula.** The model needs an additive +254.8% bonus to match the
   game's Grenado number at model levels (or +348.3% at game levels). No
   known stat provides this; is there a hidden per-level multiplier, a
   mastery-derived bonus, or a global damage pool term we are missing?
3. **Proc modeling.** What uptime assumptions do experienced builders use
   for on-hit vs on-being-hit vs on-life procs (e.g. Vindictive Flame's
   nova, Arcane Will, Blast Shield)? We want an expected-value model:
   chance x duration / trigger-rate per proc class.
4. **Itemization check.** Are we right that only Magical + Rare (MI) items
   roll affixes, and Epics/Legendaries/Set pieces never do? Any exceptions
   (e.g. items that spawn with fixed affixes, or items with affix slots)?
   And: where do epic/legendary stat ROLL ranges live — we found none in
   the arz records (single-valued stats in v1.3.0.5 data).
5. **Devotion respec.** The in-game "take a small devotion for affinity,
   remove it later, re-spend elsewhere" pattern: how often do serious builds
   do this, and is a final-layout-only optimizer (no respec) missing
   meaningful options?
6. **Overcap.** What band do serious builds keep (30-60 over cap?), and
   should components/augments carry it while gear carries damage/RR, or is
   that preference not worth optimizing?

## 11. Reproducing

```sh
# full search, celestial target, playable rotation, wide overcap band
cargo run --release -- search 2 5 --skill grenado --seconds 120 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 --enemy-da 3000 \
  --enemy-armor 4000 --enemy-absorption 100 --min-overcap 30 \
  --max-overcap 90 --min-life 15000 --min-da 2800 --min-armor 1800 \
  --actives 1-3 --save build.json

# evaluate a spec (also prints the resistance sheet, actives, RR debug)
GDMM_DEBUG=1 cargo run --release -- build build.json
```
