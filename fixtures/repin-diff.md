# gdmm fixtures repin diff (commit this file with the re-pin)

installed build: steam-build-24619876
data fingerprint: d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
pinned builds before: steam-build-24512838, steam-build-24619876

## 2026-08-25 — M23 mech-fold (family #2): no pin moved

Uptime-weighted proc buff/debuff folds change evaluator outputs only for
builds whose modeled procs carry stat windows. The locked fixture set
(archetype rows, bench optima, acceptance sheet) allocates no such proc:
fast profile 899/899 green with every fixture row identical — nothing to
re-pin. A devotion-proc-heavy demo spec (Tempest + Ulzaad + Behemoth
carrier) moved by design: static DPS 4920 -> 4990, rotation DPS
7138 -> 7251; ledger residual stays 0.000000
(evidence/m23/mech-fold.md §3). EVALUATOR_SEMANTIC_VERSION bump remains
pending for the wave (orchestrator applies at merge).

## 2026-08-25 — m23/mech-fix RE corrections: no pin moved

The mech-defense corrections (energy absorption demoted to report-only
income; large-burst preset Knockdown -> Stun; CC caps bound only where
authored) change survival outputs only. The locked fixture set pins
DPS-side metrics (archetype rows, bench optima, acceptance sheet); the
full fast profile re-ran green — no fixture row moved, nothing to
re-pin. One EVALUATOR_SEMANTIC_VERSION bump remains pending for the
wave (orchestrator applies it at merge); survival outputs differ for
builds carrying the affected fields, so a post-bump re-run of the
fixture set is still required before merge.

Known non-pins: the two `addon_search_*` search.rs tests fail when the
suite runs at default thread count on this loaded machine and pass at
<= 4 threads; verified identical failure at base integration@4a8d55e
(wall-clock deadline in `pick_addon_best`), pre-existing flake, not a
mech-fix regression.
## 2026-08-25 — M23 mech-triggers (family #1): no archetype pin moved

Static and rotation evaluation now schedule the modeled auto-cast
trigger streams (family #1). The synthetic archetype fixtures allocate
no damage-bearing devotion procs and no auto-cast item grants, so every
archetype row re-evaluated identical (`gdmm dev archetypes` green after
all family commits). The owner acceptance fixture (sorcerer_ZP4m7YGZ,
rolls from fixtures/import/sorcerer_v11_fixture.gdc) moves by design:
static DPS 245678 -> 262830, rotation DPS 404268 -> 413312; the
stormfield and Stormcage Chain Lightning grant rows switch from blanket
unsupported reasons to approximate trigger-stream DPS numbers with the
documented encounter assumption inline. Not pinned anywhere; the wave
still needs one EVALUATOR_SEMANTIC_VERSION bump (not applied by the
family agent) because evaluator results change for builds carrying
modeled procs.

## 2026-08-25 — M23 mech-defense (families #9/#10): no pin moved

Survival-side consumption of the per-type CC resists and
characterEnergyAbsorptionPercent changes survival outputs only for builds
carrying those stats. The locked fixture set pins DPS-side metrics only
(archetype rows, bench optima, acceptance sheet); all fast-profile fixture
tests re-verified green after both family commits — nothing to re-pin.
The wave still needs one EVALUATOR_SEMANTIC_VERSION bump (not applied by
the family agent) because evaluator/search results can differ for builds
that carry the newly consumed fields.

- steam-build-24619876 retaliation [cadence] dps: 1850.1
+ steam-build-24619876 retaliation [cadence] dps: 2465.1
- steam-build-24619876 retaliation [cadence] per_hit: 424.7
+ steam-build-24619876 retaliation [cadence] per_hit: 734.7
- steam-build-24619876 retaliation [cadence] retal_dps: 1148.1
+ steam-build-24619876 retaliation [cadence] retal_dps: 1250.4

archetype rows: re-evaluated against the installed build, no value changes

## 2026-08-25 — wave bump v2→v3: pet model corrections (m23/mech-pets)

Two rows in fixtures/archetypes/pet.json moved, both [thorned-horror]
pet_dps/dps: 1317.400 -> 1450.520 (+10.1%). Cause: pet crit now rolls
the shared OA-vs-DA table (OA 152 from the linear bio equation; innate
+33% crit damage at level 16 gives x1.10103; 1317.42 x 1.10103 =
1450.52). All other archetype rows verified unchanged. Evidence:
mech-pets final report, pet-300 campaign deltas, OPTIMIZER_PROGRESS
2026-08-25 entry.
