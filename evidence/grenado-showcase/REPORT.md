# Grenado tankiness showcase — 2026-08-13

Question: can the optimizer find a build that beats the owner's Grenado
Sorcerer ("bate em mim") on survivability while keeping the damage?

Constraint: Grenado main skill, both Barrelsmith pistols required, everything
else free. To make that expressible, this branch implements the missing
gear-lock constraint: `--lock-item <FRAGMENT>[:COUNT]` (repeatable). A lock
matches equipped items by base-name fragment; unsatisfied locks make a build
infeasible. Init force-equips the locked items, gear mutations skip locked
slots, and the constraint report names violations. Fail-closed: unknown
fragments exit nonzero before searching. Default empty = no behavior change;
bench fingerprint unchanged. 553/553 fast, 595/595 full.

## Runs

All searches: Demolitionist+Arcanist, main skill grenado1, `--lock-item salvo
--lock-item crossfire`, ultimate, enemy DA 3000, armor 4000, absorption 100,
resists 60 (the honest celestial target), seed 1308, 300 s each, ALNS with
60 s init cap. Four runs, ~20 minutes total.

## Baseline: the owner's real build (model)

The imported save spec carries no main skill (dps evaluates to 0); the
baseline below sets it to grenado1.

| Metric | Value |
|---|---|
| DPS | 207,908 (1.157 casts/s reset chain; 119k of it lightning) |
| Life / DA / armor / absorption | 12,006 / 2,446 / 1,779 / 78.4% |
| Sustain | 1,454/s regen |
| Scenario survival | 300 s capped on all six scenarios |
| Large-burst | ttw_no 21 s, burst99 11,544 |
| Celestial | ttw_no 25 s |

The model says this build cannot die. The game disagrees: on 2026-08-12 it
died to Beronath at 17.5 s to at least 11,825 post-mitigation damage inside
0.25 s, with observed recovery ~372/s (see fixtures/captures/sorcerer-lvl100/
encounter-beronath-2026-08-12.json). See Verdict.

## What the search found (1200 s total, lock held 100%)

| Build | DPS | Life | DA | Sustain | Large-burst | Celestial |
|---|---|---|---|---|---|---|
| owner (baseline) | **207,908** | 12,006 | 2,446 | **1,454** | **300 s** | **300 s** |
| balanced scalar (survival w3) | 149,568 | 8,685 | 1,827 | 297 | dies 15 s | dies 22 s |
| diverse extremum | 102,380 | 8,626 | 1,696 | 296 | dies 13 s | dies 16 s |
| tanky-dps (frontier pick) | 68,046 | — | — | 175 | dies 15 s | — |
| survivalist (frontier) | 6,835 | 12,062 | 2,121 | 384 | 49 s | 32 s |
| survival-first (floor 60 s) | 3,344 | 11,830 | 2,980 | 349 | **300 s** | **300 s** |

The diverse archive's 17 nondominated cells span dps 1,752-102,380 and
survival 8.1-31.9 s (full table: evidence/grenado-showcase/06-frontier-table.md).
Every dps-side build dies to the burst scenarios.

The survival-first run (objective survival, `--min-survival celestial=60`)
found the only other all-300s build: DA 2,980, armor 1,990, hit% down to
44-79% (avoidance), celestial ttw_no 33 s vs the owner's 25 s, burst99 9,097
vs 11,544. It tanks strictly better than the owner's build without sustain —
and its dps is 3,344 (1.6% of the owner's). Grenado damage and deep defense
do not co-exist anywhere in the found space.

## Verdict

The tool cannot beat this build, and now says so with data: the owner's build
dominates the entire found frontier on both dps and survival. The tankiest
alternative collapses dps 62x; every high-dps alternative dies to bursts.

That result is itself the finding. The model ranks tankiness mostly by
sustain, and the owner's 1,454/s model regen is the ceiling nothing in the
searched space reaches. But the Beronath capture shows the model over-rates
that sustain ~4x (observed ~372/s) and under-sharpens burst timing (burst99
spread over 3 s vs delivered in 0.25 s). So the model's own baseline says
"this build is unkillable" while the game killed it — the tankiness metric is
miscalibrated against the captures, which is why the search finds nothing
better. Until the M21e burst-window and sustain-composition fixes land, any
"tankier" recommendation from this tool would be unverified.

## Shortcomings spotted this run

1. `--save` is silently ignored by `--objective diverse` (the driver never
   touches it). Found when the knee spec never appeared.
2. Balanced knee with survival weight 3 collapses dps to 4,424 — the
   normalization overshoots; the knee is not a useful middle.
3. The search always picks the level 65 pistol tier; it never chooses the
   level 94 versions the owner wears. Needs a tier-valuation investigation.
4. `import-save` leaves main_skill unset, so an imported build evaluates
   with dps 0 until patched.
5. The diverse run's 12 chains split 300 s; the scalar balanced run found
   46% more dps in the same budget. Chain count vs budget needs tuning.
6. Gear-lock semantics are name-fragment counts: no per-slot pin, no
   record-exact match, no unique-item unicity check (the game disallows
   equipping the same unique base twice).
7. The balanced objective's default baselines are stale (107,931 dps vs the
   re-baselined 207,908).

## Ranked improvements

1. Warm-start search from a spec: wire the existing `initial_build` API to a
   CLI flag so the search IMPROVES the owner's build instead of re-finding
   the frontier from an archetype. This is the highest-value next step for
   the actual goal (the unexplored middle: their damage + the survivalist's
   DA/armor profile).
2. M21e calibration: burst-window semantics and sustain composition against
   the Beronath capture. Makes tankiness verdicts meaningful.
3. Fix `--save` for diverse; bound the balanced knee weights.
4. Tier-valuation investigation (65 vs 94 pistols).
5. Gear-lock upgrades: per-slot pin, exact record, unique-unicity.
6. `import-save` main_skill wiring.

## Artifacts (evidence/grenado-showcase/)

01-02 baseline; 03 diverse archive; 04/05 search logs; 06 frontier table;
07-08 candidate evals; 09 chain summary; 10 survival-first log; 11-12
mid-frontier and survival-first evals; specs/ holds the candidate specs.
