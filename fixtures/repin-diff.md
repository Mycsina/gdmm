# gdmm fixtures repin diff (commit this file with the re-pin)

installed build: steam-build-24619876
data fingerprint: d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
pinned builds before: steam-build-24512838, steam-build-24619876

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
