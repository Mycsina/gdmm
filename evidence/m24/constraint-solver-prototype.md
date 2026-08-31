# M24-E2 Constraint Solver Prototype

Status: complete, positive bounded prototype. This study did not add a production
solver or a production dependency.

## Decision

The corrected model produces validator-feasible gear assignments for Grenado
and every cohort context at Layer 1 and Layer 2. The first model had a
prototype bug.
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

For a set with member count m, size n, and threshold q, the binary threshold
variable uses the exact equivalence m - q*y_q >= 0 and m - n*y_q <= q - 1.
Exact tier variables are z_q = y_q - y_(q+1), with z_n = y_n. Thus one tier
is active and lower tiers are not accumulated.

| Layer | Domain | Variables | Constraints | Nonzeros | Cases | Feasible |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| L1 | base gear, set tiers, and nine floors | 8,842 | 2,270 | 96,434 | 38 | 38/38 |
| L2 | L1 plus conditional addons | 9,830 | 3,282 | 588,509 | 38 | 38/38 |

The 38 contexts are the full-scale Grenado case, all 32 fixed stage-1
skeleton cells, and five labeled controls: pet, WPS/DAR, channeler, DoT, and
retaliation/RATA. Each context carries its own classes, main skill, legal
hard-skill ranks, mastery, attributes, devotions, and generated Build spec.
These controls exercise context preservation only; they do not establish
style-quality coverage. Exact identities and spec paths are in
`constraint-solver-prototype/cases.csv`.

## Results

HiGHS reports optimal for every case at both active layers. Mean HiGHS solve
wall time is 1.79 s for Layer 1 and 1.90 s for Layer 2. Mean authoritative
validation time is 1.68 s for both layers. The full measured context, model
construction, solve, translation, and validation path averages 3.84 s for
Layer 1 and 4.65 s for Layer 2.

Grenado reaches a validator-feasible Build in 1.67 s of authoritative
validation after a 1.78 s Layer 1 solve (3.82 s total measured path). Layer 2
takes 1.67 s of validation after a 1.87 s solve (4.59 s total measured path).
The fixed cohort rate is 32/32 at both layers. Grenado uses 83 MIP nodes and
22,854 simplex iterations at Layer 1, and 99 MIP nodes and 20,370 simplex
iterations at Layer 2. The prototype does not run full DPS search.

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
layers. The prototype-only Rust harness calls `BuildValidator`, compiles and
applies the fixed skeleton `CompiledBuildPolicy`, checks each equipped item
with the shared folded requirement predicate, and computes the central
`BuildConstraints` report. It also includes the set-tier parity gate in
`all_gates`. All 76 assignments passed all five recorded gates. No mismatch
occurred. Generated specs are retained under
`constraint-solver-prototype/generated-specs/`.

For Grenado Layer 1, the solver's raw vector in
`[fire,cold,lightning,poison,pierce,aether,chaos,vitality,bleeding]` order was
`[176, 156, 156, 139, 132, 108, 111, 117, 109]`. After Ultimate penalties,
the effective vector was `[126, 106, 106, 89, 82, 83, 86, 92, 84]`. The ordinary
evaluator sheet reports the same values (its report includes physical first)
and `resists_ok: true`.
This is the focused coefficient and solver-to-evaluator parity check. The
positive `set-required` fixture selects all four real `itemset_d007b` members
and tier 4; removing those members makes the L1 model infeasible. Its ordinary
Build passes all gates, and evaluator set-fold deltas match the exported direct
`defensiveChaos` and `defensiveLife` tier values with zero mismatches. The
retained-base control keeps the exact selected base assignment and disables
only tier folding; it is infeasible, while enabling the real tier on those
same bases passes all gates. The positive `addon-required-L2` fixture is
L1-infeasible and selects `compa_ugdenbogleather` on Head at L2, passing all
gates.

The authoritative validation order remains:

```text
complete required slots -> BuildValidator -> CompiledBuildPolicy -> requirements -> ConstraintReport
```

The prototype does not weaken any validator rule. It does not run full DPS or
ALNS. Necessity-fixture metrics and authoritative results are in
`positive-fixture-summary.json`; the separate set parity fixture remains a
diagnostic only.

## Expansion boundary

Layer 1 is sufficient for the 38 tested contexts. Layer 2 adds conditional
component and augment variables and is also sufficient for those contexts,
but no L2 cohort solution selected an addon. The necessity fixtures separately
show that a real set tier and a legal component can be required for closure.
No affixes are required for this result. Addon rows are conditioned on the
selected base item's applicability flags, rather than only on the slot.

Attribute allocation is not a solver variable. Item requirements were checked
against each context's fixed level and folded character state. Layer 4,
structural skill legality, and Layer 5, devotion affinity, were not modeled as
solver domains; the authoritative validator still checked the generated
skill/devotion context. The policy and contexts are bounded synthetic shells
for this feasibility study, not complete user-policy or style-quality models.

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
