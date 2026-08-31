# M24-E2 Constraint Solver Prototype

Status: complete, positive bounded prototype. This study did not add a production
solver or a production dependency.

## Decision

The corrected model produces validator-feasible builds for Grenado and every
cohort context at Layer 1 and Layer 2. The first model had a prototype bug.
It searched only for fields ending in `Resistance`, while gdmm uses direct
fields such as `defensiveFire` and `defensiveLife`.

The study stops before Layer 3. It does not add affixes, attributes, skills,
devotions, DPS, or a production ConstraintKernel.

## Base and data

The base commit is `a32640d`, on top of E0 commit `6b94ff7` and integration
commit `73752db`. The Rust exporter uses the ordinary `gd-model` ItemDb.
The game data is Steam build `24619876` with fingerprint
`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.

The solver is HiGHS `1.15.1` through `highspy` `1.15.1`. The HiGHS core uses
the MIT license. Bundled external code has separate notices, including
BSD-3-Clause code. The ephemeral environment uses `uv run --with highspy`.
See `constraint-solver-prototype/environment.txt` for the recorded values.

## Model

The model uses one binary variable for each candidate assignment. Every
required slot has exactly one base item. Main-hand two-hand items are removed
when an off-hand slot is present. Player-item eligibility is applied from
`ItemDb::is_player_usable`. Layer 2 adds at most one legal component and one
legal augment per slot. Addon applicability uses the exported slot flags.

The nine rows require raw resistance after the difficulty penalty to reach
80. The required raw floors are 130 for fire, cold, lightning, poison, and
pierce. The required raw floors are 105 for aether, chaos, vitality, and
bleeding. The objective is a deterministic tie-break only. It is not a
quality objective.

| Layer | Domain | Variables | Constraints | Nonzeros | Cases | Feasible |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| L1 | base gear, set tiers, and nine floors | 8,846 | 2,270 | 96,494 | 38 | 38/38 |
| L2 | L1 plus conditional addons | 9,834 | 3,282 | 588,823 | 38 | 38/38 |

The 38 contexts are the full-scale Grenado case, all 32 fixed stage-1
skeleton cells, and five style controls: pet, WPS/DAR, channeler, DoT, and
retaliation/RATA. The exact identities are in `constraint-solver-prototype/cases.csv`.

## Results

HiGHS reports optimal for every case at both active layers. Mean HiGHS solve
wall time is 1.69 s for Layer 1 and 1.73 s for Layer 2. Mean ordinary
`gd-cli build` validation time is 2.52 s for both layers. The full measured
context, model construction, solve, translation, and validation path averages
4.79 s for Layer 1 and 6.02 s for Layer 2.

Grenado reaches a validator-feasible Build in 2.51 s of validation after a
1.70 s Layer 1 solve (4.80 s total measured path). Layer 2 takes 2.51 s of
validation after a 1.73 s solve (5.96 s total measured path). The fixed cohort
rate is 32/32 at both layers. The Grenado solves use 7 MIP nodes and 10,002
simplex iterations at Layer 1, and 21 MIP nodes and 11,117 simplex iterations
at Layer 2. The prototype does not run full DPS search.

The source export contains the following canonical resistance fields:

```text
defensiveFire, defensiveCold, defensiveLightning
defensivePoison, defensivePierce, defensiveAether
defensiveChaos, defensiveLife, defensiveBleeding
defensiveElementalResistance, defensiveAllResistance
```

The exporter maps `defensiveLife` to the vitality index. This is the same
spelling rule as `gd_model::damage::field_name` and the evaluator sheet refs.
The export records the mapping in `vocab_resist_names`.
The exporter also inspected 199 set records and their exact tiers. Set-tier
variables use the same direct, elemental, and all-resistance coefficient
mapping as item records. Threshold rows select the exact active tier; lower
tiers are not added again. This keeps set bonuses in parity with the
authoritative sheet calculation.

## Validator boundary

Every selected assignment is translated to an ordinary complete `Build`.
HiGHS returned an optimal assignment for all 38 contexts at both active
layers. All 76 assignments passed the ordinary `gd-cli build` path and the
hard constraint report. No solver/validator mismatch occurred. The cohort
does not contain a compiled user policy fixture, so policy is recorded as
`pass (no policy fixture)` and is not evidence of policy coverage.

For Grenado, the solver's raw resistance vector was
`[141, 141, 141, 137, 142, 114, 108, 112, 115]`. After the same Ultimate
penalties, the effective vector was `[91, 91, 91, 87, 92, 89, 83, 87, 90]`.
The ordinary validator log reports the same values and `resists_ok: true`.
This is the focused coefficient and solver-to-evaluator parity check.

The authoritative validation order remains:

```text
complete required slots -> BuildValidator -> CompiledBuildPolicy -> requirements -> ConstraintReport
```

The prototype does not weaken any validator rule. It does not run full DPS or
ALNS. A no-floor control assignment was used only during local harness
development and is not included as a feasibility result.

## Expansion boundary

Layer 1 is sufficient for every tested context. Layer 2 adds conditional
component and augment choices and is also sufficient for every tested context.
No affixes are required for this result. The addon rows are conditioned on the
selected base item's applicability flags, rather than only on the slot.

Layer 3, attributes and item requirements, was not attempted. Layer 4,
structural skill legality, and Layer 5, devotion affinity, were not attempted.

## Architecture conclusion

This bounded study supports a `ConstraintKernel` for gear and defensive
feasibility. It does not prove that every build domain belongs in one model.
A hybrid architecture remains appropriate if later skill or devotion domains
need specialized solvers. The neutral objective is only a deterministic
feasibility tie-break, not product quality.

ALNS remains unproven and must wait for solver-backed feasible repair.
Search Space Compiler, beam fallback, corpus seeding, and full DPS modeling
remain deferred. No production kernel was integrated by this prototype.

## Reproduction

Run the commands in `constraint-solver-prototype/commands.txt`. The exported
model is generated from the local game data and is not a product artifact.
Machine-readable per-case results are in `cases.json` and `cases.csv`.
