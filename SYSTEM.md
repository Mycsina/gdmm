# gdmm — system description (for external review)

This document describes the Grim Dawn build optimizer end-to-end: what it
models from the game data, how it scores builds, how it searches, and the
known approximations. It is updated as correctness bugs are found and fixed.
The "roadmap" section tracks the recommended implementation order from the
expert review, with the done items marked.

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
   target (resists, DA, armor, absorption, freeze eligibility).
4. **Search**: iterated coordinate descent with restarts inside a wall-clock
   budget — exact skill/mastery allocator, devotion beam, exact attribute
   enumeration, per-slot gear beam, set repair, affix picking, and final
   point spending.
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
- **Weapon sets**: the 14-slot model represents ONE active weapon set. The
  game's secondary weapon set (key-swap) is NOT modeled (M8 stance): a spec
  that declares a secondary set is evaluated with the primary set only and
  the validator emits `WeaponSwapUnsupported`. The spec format carries an
  explicit marker (`"weapon_swap": "single"`; any other value or a
  `"secondary_gear"` block declares a secondary set).
- **Item rarity / affixes**: items carry `itemClassification`
  (Common/Magical/Rare/Epic/Legendary/Set). **Only Magical and Rare
  (monster-infrequent) items roll prefixes/suffixes**; Epics and
  Legendaries are fixed as defined, Set pieces are fixed, Commons have no
  affixes. The search, the evaluator, and the validator all enforce this.
  Ascended-affix eligibility (FoA, non-MI items in Ascendant Mode) is NOT
  yet a separate layer — flagged in the roadmap.
- **Epic/legendary stat rolls**: the arz records we read are single-valued;
  the review states the game applies engine-level jitter (community
  reverse-engineering describes a ~±20% jitter layer in the executable).
  Roll-model evaluation modes (nominal/min/max/seed) are roadmap items.
- **Devotions**: constellations with star point costs, affinity given and
  required (5 colors), budget 55 points. The five Crossroads color variants
  are separate records, each granting one color's affinity — **multiple
  Crossroads can be allocated together** (the earlier one-per-family
  restriction was wrong and is removed).
- **Resists**: raw totals, difficulty penalties (Ultimate/Ascendant:
  -50% pierce/fire/cold/lightning/poison, -25% aether/chaos/vitality/
  bleeding), display caps, and overcap measured above the current maximum.
- **Data identity**: every data load is identified by SHA-256 hashes of each
  loaded `.arz` and `.arc` plus the game executable, the detected expansion
  set (base/GDX1/GDX2/GDX3-FoA), and a version string (the executable's PE
  version resource when present, else the Steam appmanifest buildid). The
  provenance block and a stable data fingerprint are printed by every data
  import and in every search result header.
- **Damage conversions**: item, set, skill (transmuter), and devotion
  conversions; residual un-converted types stay.

## 3. Damage model (main skill, e.g. Grenado)

1. Skill base damage per level (flat per damage type, from the skill's
   level arrays), plus gear/stat flat damage where the skill has weapon
   damage (Grenado: 0% weapon damage, so sheet flat weapon damage does NOT
   leak in).
2. **Conversion order (official)**: base skill -> skill modifiers ->
   conversions -> percentage damage bonuses. Percentage bonuses apply
   AFTER conversion and only to the type they name; converted damage gets
   only the NEW type's bonuses. Fixture-verified: 100 physical, 100%
   phys->fire skill-local conversion, +100% physical, +300% fire => 400
   fire. (This replaced the old "converted terms" behavior that moved
   physical% into the fire pool and produced 500 — the likely source of
   the "+254.8% pool formula" mystery.)
3. % damage multipliers: `%X damage`, `%all damage`, `%total damage`,
   elemental/global modifiers, physical% (applies only to unconverted
   physical), class mastery bonuses, set bonuses, devotion auras
   (always-on only).
4. **Enemy resists — three RR families** (community-verified stacking):
   - `-X% Resistance` (`offensive*ReductionPercent`, negative
     `defensive*` debuff fields): stacks additively.
   - `X% Reduced Target's Resistance` (`offensive*ResistanceReduction-
     Percent`): only the strongest applicable value, multiplicative
     (sign-flips when the resist is already negative).
   - `X Reduced Target's Resistance` (`offensive*ResistanceReduction-
     Absolute`): only the strongest applicable value, applied last.
   Elemental variants affect fire/cold/lightning only; Total variants
   affect all types. Debug prints per-type stack/reduced/flat.
   **Conditional debuffs**: Olexra's Flash Freeze's fire-resist debuff
   only applies to frozen targets — the target profile carries
   `freeze_eligible` (default false; `--enemy-freeze-eligible`), and
   skills whose terminal buff is `SkillBuff_DebufFreeze` contribute their
   debuff RR only when it is set.
5. OA/DA roll: hit chance (vs target DA) and crit chance/multiplier via the
   standard Grim Dawn formulas.
6. Physical damage is mitigated by the TARGET's armor/absorption (never the
   player's sheet armor).
7. Cast rate: skill cooldown after CDR; energy cost per use and per second.
   **Cooldown-reset passives** (Ulzuin's Chosen's "chance for 100% skill
   cooldown reduction"): skills with `skillCooldownReduction >= 100` and a
   paired `skillCooldownReductionChance` get the review's isolated model —
   `a` = minimum time between consecutive casts (the skill's cast/animation
   time: authored `skillChargeTime`, else its named cast animation's
   duration resolved through the player animation table, else the default
   spell-cast animation; scaled by cast speed), `C` = post-CDR cooldown from
   cast initiation, `q` = per-cast reset chance (capped 0.95), with
   expected interval = `q·a + (1-q)·max(C, a)` and rate = 1/interval. The
   reset-chain count 1/(1-q) is kept as a named ledger term (extra casts
   consume energy). Energy cost per second = per-use cost × the sustained
   rate.
8. DPS = (per-hit damage) x crit multiplier x rate, summed over the
   post-conversion type breakdown.
9. Life leech is a target-specific, source-attributed output of the same
   damage pipeline. Installed production data authors fixed ADCTH in
   `offensiveLifeLeechMin` (a nonzero `Max` is a true range endpoint, not a
   required partner); `offensiveLifeLeechChance` is a percent chance paired
   with its source. Skill-local ADCTH applies to all eligible direct damage
   of that skill. Equipment/global ADCTH applies only through the skill's
   weapon-damage effect, scaled by `min(weaponDamagePct, 100)%`. Both use
   damage after target resistance, physical armor, and crit. DoT contributes
   zero. WPS rows retain their own local source and WD scale. Modeled
   rotation devotion procs use the same contract; static/unbound damage
   procs are explicit zero-healing terms because their trigger rate is not
   scheduled. Pet damage is explicit zero player healing because it heals
   the pet, not the player. Item-granted skills are retained as named unknown
   zero terms because their trigger/damage streams are not yet scheduled.
   Unknown sources are never inferred from total DPS.

## 4. Survival model

- Life (flat + % from physique/mastery/gear), DA, OA, armor + absorption
  (armor x absorption percent is the tankiness metric used in the balanced
  objective), resists with difficulty penalties, and the M17 defense inputs:
  authored life-leech fields (offensiveLifeLeechMin/Max/Chance; the sheet
  scalar is reporting only), flat/percent damage absorbed
  (damageAbsorption/damageAbsorptionPercent), dodge (characterDodgePercent),
  crowd-control resistance (defensiveCrowdControl + its max),
  shield block (`defensiveBlock`/`defensiveBlockChance` and the shield's
  `blockRecoveryTime` in seconds). Additive
  `characterDefensiveBlockRecoveryReduction` sources reduce that recovery
  time by a total clamped to 0-100%.
- Proc-gated stats are excluded from the "full-health, no-procs" sheet:
  `Skill_PassiveOnLifeBuffSelf` (Arcane Will, Blast Shield) contribute
  nothing; `Skill_OnHit*` (Vindictive Flame) contribute their always-on
  parts (life regen, total speed, retaliation). Active-skill stats never
  leak into the idle sheet.
- **Scenario survival (M17)**: the survival scalar is replaced by an
  ensemble over six incoming-damage scenarios (trash/AoE, fast small hits,
  large burst, spell burst, sustained boss, celestial). Each scenario
  defines the attacker's OA/crit, attack rate, expected incoming DPS by
  type, a normalized hit-size mixture, a burst-window percentile, the CC it
  applies, and the enemy's defensive profile (the leech source). Per
  scenario the model reports: time to death without healing, time to death
  with sustain (life regen + the evaluator's target-specific health returned
  per second, from the static skill or M16 rotation), the mitigated
  99th-percentile burst-window damage, burst
  survival with and without circuit-breaker coverage, and CC exposure
  (seconds CC-vulnerable per second after CC resistance). The model is a
  deterministic event simulation (never Monte Carlo): the OA/DA roll,
  dodge enter as expected values per hit. Shield block uses the landed-hit
  renewal correction: for base block probability `p`, landed-hit rate `λ`,
  and effective recovery `c`, successful blocks occur at
  `pλ/(1 + pλc)` and the per-landed-hit probability is
  `p/(1 + pλc)`. Health is piecewise linear between circuit-breaker events,
  and burst percentiles use a
  compound-Poisson normal approximation (`E + Φ⁻¹(p)·σ`).
- **Circuit breakers (M17)**: stateful defensive events, not averages.
  `Skill_PassiveOnLifeBuffSelf` records (Blast Shield, Arcane Will) trigger
  when expected health drops to `lifeMonitorPercent`, apply their payload
  (flat/percent absorb, DA, resists, deflect, dodge) for `skillActiveDuration`,
  and re-arm after `skillCooldownTime`. On-hit defensive procs (Vindictive
  Flame) deliver attacker CC (stun/slow/fumble) at the §8.1 renewal rate on
  the scenario's landed-hit stream. Pressed defensive buffs (Arcane Shield)
  apply their payload during the M16 action stream's windows. The sheet's
  full-health baseline leaks pressed-buff stats, so the survival evaluator
  subtracts each active-buff breaker's payload and re-applies it during the
  windows.
- **Known limitations (documented)**: fumble is unmodeled on the player
  side (the installed data carries no player-side fumble stat; M1 coverage
  lists `offensiveFumble*` as attacker stats); percent-life heals
  (skillLifePercent) are not modeled as sustain; the burst percentile
  ignores the crit roll's own variance and squares expected post-block damage
  instead of modeling the block event's Bernoulli variance; the percentile
  event is realized as a uniform rate multiplier over the burst window.

## 5. Constraints (all hard unless noted)

- The search optimizes ONE active weapon set (primary). Weapon swap is
  unsupported: requirements are satisfied by the single set of attributes
  for the primary set, and a spec declaring a secondary set is evaluated
  with the primary set only (validator warning `WeaponSwapUnsupported`).
- `--min-resist` (default 80 effective after difficulty penalty),
  `--min-overcap`, `--max-overcap` (SOFT: excess overcap discounts the
  objective by 50% of its normalized amount; never makes a build
  infeasible — a hard ceiling was starving the gear beam),
  `--min-life`, `--min-da`, `--min-armor`, `--min-absorption`,
  `--max-energy-deficit` (energy/sustain), `--actives min-max` (active
  skill count range).
- Lexicographic ranking: feasible > infeasible; infeasible builds close
  constraint deficits first, never trade them for DPS.

## 6. Objectives

- `dps`: maximize main-skill DPS within the feasible set.
- `balanced`: maximize `(dps/baseline_dps)^w1 * surv^w2` where surv is the
  geometric mean of life/DA/armor ratios vs a configurable baseline.
  DEPRECATED (M17): kept as the compat mode for the old scalar; the
  scenario ensemble is `robust` (alias `survival`).
- `robust` (alias `survival`): the M17 scenario ensemble — the per-scenario
  TTW-with-sustain scores (capped at 300 s) aggregated with the M15 modes
  (weighted/geometric/worst/cvar20/primary-with-floor), with the
  per-scenario floors (`--min-survival <scenario>=<seconds>`, or `--floor`
  under this objective) enforced as hard constraints.
- Roadmap: Pareto archive (main-target DPS, burst survival, sustained
  survival, energy sustainability, rotation complexity, attainability).

## 7. Search architecture (all inside one wall-clock budget)

Per restart: random init (mastery split, main skill + modifiers maxed,
sprinkle remaining points, attributes) → 3 passes of:
exact skill/mastery allocator (a seeded beam of allocations refined by
greedy local search whose every move is evaluated exactly by the
evaluator — multi-point moves (±1, to breakpoint, to max/zero), sibling
shifts on the main line, exclusive swaps, mastery unlocks; legality:
budget, hard caps, prerequisites, one-exclusive rule, active range, gear
requirements; the first pass runs wide, later passes refine with the gear
present) → devotion layout search (growing-beam rounds seed an
add/remove/swap beam over final layouts, affinity checked, transposition
table + dominance pruning) → attribute allocator (exhaustive enumeration
of every legal distribution of the attribute budget, each evaluated
exactly, gear requirements enforced) → per-slot greedy gear beam (beam
width 64) → set repair → affix picking (greedy per pool, Magical/Rare
items only) → final point spend. Restarts continue until the deadline; only
restarts that completed a gear pass are reported.

**Known search weaknesses (roadmap: ALNS):** the phase order is
coordinate-dependent; set completion bonuses, skill modifiers,
conversions, resistance repair, gear skill ranks, and CDR-reset interact
nonseparably. The review recommends feasibility-preserving Adaptive Large
Neighborhood Search over the whole build (destroy operators: gear slots,
weapon/off-hand package, a complete set, components/augments, a skill
branch, low-value skill points, a devotion region, resistance-deficit
items, conversion items; repair operators: DPS-biased, constraint-first,
set-completion, resistance-deficit, skill-modifier, conversion-coherent,
low-button-count, farmability-biased), with CP-SAT as a repair oracle
(linear surrogate generates legal completions, the exact evaluator scores
them), an exact skill-point optimizer (beam/DP over the two trees using
the evaluator's exact marginal gains), devotion add/remove moves with a
transposition table, and multi-slot joint gear repair.

## 8. Known approximations (the "what's wrong with it" list)

1. **Procs are binary, not expected value.** Chance-based skills are either
   always-on or completely ignored. ✅ Circuit breakers are stateful
   defensive events (M17: on-life threshold breakers with window + cooldown
   from the M16 stream, on-hit procs at the §8.1 renewal rate, active
   defensive buffs at the stream's window cadence). Remaining: expected
   uptime for buff procs beyond the defensive family uses the §8.1 formulas
   on the stream values (M16); devotion proc chances depend on the bound
   skill's cooldown/duration (community formula).
2. **No rotation modeling.** A build is "the main skill at its cooldown
   rate" (plus the Ulzuin's Chosen reset). Buff durations, potions,
   charges, and multi-skill rotations are not scored. The cooldown-reset
   rate is the isolated model (`q·a + (1-q)·max(C, a)`); it ignores other
   skills consuming the character's animation time (action occupancy) and
   uses the unarmed animation set as the canonical player cast animations
   (weapon-set-specific durations are a rotation-scheduler concern).
   Cast-animation durations come from the `.anm` headers (frames/fps) in
   `Creatures.arc` resolved through `records/creatures/pc/anm_malepc.dbr`;
   when the animation data is unavailable the reset rate falls back to the
   old 1/(1-q) behavior (`a = 0`).
3. ✅ **Devotion layout search can respec (FIXED by M10).** The search now
   produces final layouts with add/remove/swap moves over constellations (a
   growing add-only beam seeds an add/remove/swap beam), so feeders can be
   dropped when the constellations they enabled self-support: a completed
   constellation supports its own affinity (official rule), and a removed
   feeder's granted affinity no longer supports dependent stars. Legality is
   shared with the validator (`DevotionRules`). Construction/respec *paths*
   are still not generated (M19).
4. ✅ **Skill SA plateaus — CRITICAL (FIXED by M8).** With the affix crutch
   removed, the annealer spread points into 6-point dips instead of
   stacking the % damage engine; honest builds scored ~6k DPS vs the
   celestial target. Replaced by the exact allocator: a seeded beam of
   allocations refined by greedy local search whose moves are decided by
   the evaluator's exact rank (multi-point moves ±1/to-breakpoint/to-max/
   zero, sibling shifts, exclusive swaps, mastery unlocks), plus the
   attribute enumeration. The Grenado fixture search rose from 177k to
   294k DPS at the same 30 s wall clock on the default target, and the
   honest-fixture search from an infeasible 1.2k to a feasible 19.5k.
5. **Per-slot greedy gear beam, no backtracking.** Roadmap: multi-slot
   repair, Pareto-prune only across identical semantic features (slot,
   handedness, set, granted skills, modifiers, conversions, procs, reqs).
6. **No seed/jitter rolls.** Epic/legendary stats are single-valued in the
   arz; the game applies ~±20% engine jitter. Roadmap: RolledStat
   (nominal/min/max/roll model) + evaluation modes (nominal/min/max/
   seed/conservative/expected). Ascended-affix eligibility as a separate
   layer. ✅ Hashes of loaded arz/arc files + executable are stored
   alongside the version (M1: provenance block + data fingerprint).
7. **No leveling path.** Endgame-only. Roadmap: verify a legal
   construction/respec path exists per final layout and emit one.
8. **Energy reserve / toggles**: toggles reserve part of the pool
   (`characterManaLimitReserve` at effective level, summed over allocated
   toggle-class skills; available = max − reserved, and a build whose
   toggles reserve more than the pool is infeasible). Sustained cost is the
   main-skill rotation cost; no per-second toggle upkeep exists in the data,
   so toggles use reservation, not drain.
9. **No boss mechanics**: CC, player debuff uptime, movement, AoE
    assumptions outside the model; the target is a static profile.
    ✅ Scenario survival (M17) models the incoming side of boss mechanics:
    attacker CC vs the player's CC resistance, attacker OA/crit vs the
    player's DA, hit-size mixtures, and burst-window percentiles; movement
    and positioning remain unmodeled.
10. **Attached-effect scaling**: effects (incl. RR) delivered through
    <100% weapon damage should scale with the weapon-damage percent —
    noted but not yet modeled (irrelevant for 0%-WD Grenado).

## 9. Validation status

- Acceptance fixture: the owner's real Sorcerer (Demolitionist + Arcanist,
  Grenado) — model sheet matches the in-game sheet 1:1 on life/DA/OA/
  armor/resists/speeds; DPS number is fixture-relative and changes as the
  damage model is corrected.
- The game's save file format is cracked: a character export can be dumped
  and compared item-by-item against the model's gear parsing (seed-to-roll
  derivation still open).
- Grenado tooltip capture confirmed the model's base damage (2,475-2,955
  physical at tooltip level).
- **Data provenance (M1)**: the loaded data is hashed at model-load time
  (SHA-256 per `.arz`/`.arc` plus the executable; version via PE resource or
  Steam buildid), and every search result header and data import prints the
  provenance block and a stable data fingerprint. **Schema coverage (M1)**:
  `gdmm coverage` reports per skill-template support (supported / parsed,
  evaluation unsupported / partial / unsupported) and per stat-field support
  (supported / ignored / unsupported), plus records that failed
  normalization with their reasons. Fields that are neither consumed by the
  evaluation nor listed as deliberately ignored are a warning per field in
  release mode and a test failure in development builds.
- 241 unit tests pass (constraints, affix legality, exclusives, actives
  classifier, toggle reserve, RR categories + freeze gating,
  conversion-order fixture, Ulzuin's reset-rate model, soft overcap,
  validator incl. the weapon-swap stance, provenance hashing/version
  detection, field-coverage classification, allocator-vs-exhaustive
  enumeration on reduced budgets, attribute-enumeration dominance, the
  reset-model tests covering q=0 → 1/max(C,a), q→1 → 1/a, cast-speed
  scaling, and the honest fixture numbers).
- Roadmap validation: restricted known-optimum instances (one mastery, ten
  skills, no gear; four slots x twenty candidates; one devotion region;
  no procs/conversion; then add interactions), 30-seed variance,
  feasibility rate, Pareto diversity; metamorphic tests (base-rank up =>
  DPS up; valid RR never reduces damage; legendary cannot take a magic
  suffix; equip-order independence; 100% conversion leaves no residue;
  zero-WD Grenado ignores weapon flat; OFF RR vanishes on a
  freeze-ineligible target; a temporary devotion feeder may be absent from
  a valid final layout).

## 10. Roadmap (expert-review implementation order)

1. ✅ Three-category RR + conditional debuff eligibility (done: stack /
   strongest-multiplicative / strongest-flat; OFF freeze-gated).
2. ✅ OFF RR removed from ordinary celestial calculations (done:
   `freeze_eligible` default false).
3. 🔶 Conversion + tooltip scaling audit: the 400-fixture is fixed; the
   "+254.8% pool formula" needs the damage ledger (controlled differences:
   naked rank sweep 1-16, +100% phys, +100% fire, one conversion, one
   modifier, Spirit increments; deltas, not totals) before any residual
   term is accepted.
4. ✅ Ulzuin's Chosen reset modeled; deterministic skill-rank marginal
   gains are the basis for the exact allocator (next).
5. ✅ Replace skill SA with an exact or beam-based skill allocator
   (done: M8 — evaluator-exact beam + greedy local search over the two
   mastery trees, multi-point moves, main-line skeleton at cap; attribute
   allocation is exhaustive enumeration).
6. ⬜ Seed/jitter rolls (RolledStat + evaluation modes) and Ascended-affix
   eligibility layer. ✅ Hash loaded arz/arc files (M1).
7. ✅ Devotion removals: the search optimizes final layouts with add/remove/
   swap moves, a transposition table keyed by the allocated star set
   (Zobrist, shared with the M12 caching scheme), and dominance pruning
   (M10). Proc-binding optimization and legal construction/respec *path*
   generation remain (M19).
8. ✅ Max-overcap is a soft waste penalty (done: 50% of normalized excess
   discounted from the objective).
9. ⬜ Multi-slot ALNS repair using the existing beams; CP-SAT repair oracle
   optional.
10. ⬜ Scenario-based survival (trash/AoE, fast small hits, large burst,
    spell burst, sustained boss, celestial) with burst percentiles, time
    to death with/without healing, circuit-breaker coverage, CC exposure;
    Pareto archive (epsilon-dominance) exposed behind presets.

## 11. Reproducing

```sh
# full search, celestial target, playable rotation, soft overcap ceiling
cargo run --release -- search 2 5 --skill grenado --seconds 120 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 --enemy-da 3000 \
  --enemy-armor 4000 --enemy-absorption 100 --min-overcap 30 \
  --max-overcap 90 --min-life 15000 --min-da 2800 --min-armor 1800 \
  --actives 1-3 --save build.json

# evaluate a spec (resistance sheet, actives, RR debug, reset debug)
GDMM_DEBUG=1 cargo run --release -- build build.json
```
