# Optimizer progression log

This file records changes that can alter the optimizer's feasible set, ranking,
or search coverage. Add a dated entry whenever one of those semantics changes;
performance-only work should also record the benchmark fixture and whether the
returned build stayed equivalent.

## 2026-08-02 — viability-first objective

Primary goal: find a legal, playable Grim Dawn build, then maximize damage
within the requested defensive envelope. DPS alone is not build quality.

Correctness progression in this working checkpoint:

1. Added centralized structural build validation (classes, point budgets,
   skills, devotions, gear slots, handedness, addon existence/applicability,
   and addon level requirements).
2. Added explicit build constraints for effective resistance, resistance
   overcap, life, DA, armor, armor absorption, and energy sustain.
3. Made Ultimate the default search difficulty. Resistance feasibility now
   uses the type-specific penalties from the installed player difficulty
   adjustment record instead of testing raw resistance against 80.
4. Made gear-beam scoring aware of exact set tiers, including the current set
   conversion tier.
5. Audited components and augments against real base + expansion data. Search
   now matches them to the actual equipped item subtype, retains their level
   requirements, and includes their stat and conversion effects.
6. Replaced the old weighted resistance/DPS shortcut with lexicographic
   constraint ranking: feasible always beats infeasible; an infeasible build
   must close violations before extra DPS can help it.
7. Corrected the level-100 progression model from the installed
   `playerlevels.dbr`: 237 level-granted + 13 quest skill points, and 99
   level-granted + 10 quest attribute points. Each allocated attribute point
   grants 8 stat, and all three base attributes are 50 in 1.3.0.0.
8. Moved attribute-derived life, energy, OA, and DA calculation after the full
   stat fold. Mastery, item, devotion, and percentage attribute bonuses now
   contribute instead of only the raw allocation vector contributing.
9. Applied `defensiveAbsorptionModifier` multiplicatively to the base 70%
   armor absorption; components such as Sacred Plating can now satisfy an
   absorption constraint instead of being ignored.
10. Matched the installed combat equations for OA and DA. The final +53 is
    added after the percentage modifier, and final cunning/physique is used;
    the old approximation incorrectly multiplied the +53 term.
11. Added the attribute-derived health/energy regeneration rules used by Grim
    Tools: Physique contributes base health regen, while final Spirit adds base
    energy regen and scales bonus energy regeneration.
12. Corrected displayed armor from a sum of every armor piece to the game's
    hit-region average (15/15/26/12/20/12 percent), with belt armor applied to
    every region. Slot-local `defensiveBonusProtection` from affixes and
    components now receives the same weighting in full and fast search paths.
13. Retained skill-level bonuses and level requirements on affixes, components,
    and augments. Their skill bonuses now participate in effective skill level,
    and affix conversions are included alongside base-item and socketed-addon
    conversions during evaluation.

First real acceptance character:

- Level 100 Demolitionist + Arcanist (Sorcerer)
- Grim Tools: <https://www.grimtools.com/calc/ZP4m7YGZ>
- The shared page embeds a `window.buildInfo` JSON object containing the build
  selections. The eight-character share token is a server lookup key, not a
  self-contained encoding of the full character: eight Base64 characters can
  carry at most 48 bits, while this build's embedded JSON is 4,591 bytes.
- Its reported 450 physique / 170 cunning / 402 spirit decodes exactly to
  50 / 15 / 44 allocated points from the 50-stat base at 8 stat per point;
  those allocations consume all 109 available points.
- It spends 247 of the available 250 skill points and reports 3 unspent,
  independently confirming the corrected skill budget.
- Next validation step: import/map the Grim Tools IDs to local record paths,
  evaluate the build, and compare the resulting sheet with Grim Tools and the
  in-game character panel. Record every mismatch and its resolved game rule.

Remaining correctness stages:

1. Grim Tools/build-save import and a checked-in normalized acceptance fixture.
2. Boss/threat profiles so life, DA, armor, absorption, healing, and incoming
   damage can be constrained from a named encounter rather than manual generic
   thresholds.
3. Exact prefix/suffix reachability through the game's randomizer-table graph,
   plus search over legal affix pairs. The evaluator folds affixes, but the
   optimizer must not invent impossible item/affix combinations.
4. Devotion affinity/path legality and remaining equipment unicity/dual-wield
   rules.
5. Proc, buff uptime, cooldown, sustain, crowd-control resistance, circuit
   breaker, healing, and other mechanics needed for encounter-grade scoring.
6. Deterministic regression comparisons against the acceptance character and
   additional archetypes before throughput optimization.

The performance progression and required benchmark measurements are documented
in the README's **Optimization progression** section.

### Search benchmark

Fixture: release build, Demolitionist + Arcanist, Grenado, seed 7, beam 16,
requested search budget 5 seconds, top 1, installed base + GDX1-3 data.

- Before inner-loop deadline checks: 147,495 evaluations; search-reported
  elapsed time 12.0 seconds; process wall time 13.67 seconds; maximum resident
  set size 2,803,220,480 bytes. The direct cause of the budget overrun was that
  the deadline was checked only between whole optimization phases.
- After deadline enforcement and the character-sheet corrections: 143,395
  evaluations; search-reported elapsed time 5.1 seconds; process wall time
  6.71 seconds (including model load); maximum resident set size 2,802,958,336
  bytes; peak memory footprint 2,468,006,408 bytes. The wall-clock search
  budget is now honored to one in-flight work chunk rather than overrunning by
  an entire phase.
- Result was constraint-feasible under the default Ultimate resistance profile,
  but this short run is a runtime smoke test rather than a build-quality
  baseline. Repeat after deadline enforcement and after acceptance-fixture
  import before treating evaluations/second as comparable.
