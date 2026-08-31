# M24-E2 Constraint Solver Prototype

Status: complete, negative evidence. This study did not add a production
solver or a production dependency.

## Decision

The Layer 1 and Layer 2 models did not produce a build that meets the nine
Ultimate resistance floors. The model reaches the observed M24-C boundary.
The missing closure is individual resistance. The ordinary item and addon
model exposes elemental resistance and all resistance. It does not expose
individual poison, pierce, aether, chaos, vitality, or bleeding resistance.
Those values normally enter through affixes or other domains outside Layer 2.

The study therefore stops before Layer 3. It does not add affixes, attributes,
skills, devotions, DPS, or a production ConstraintKernel.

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
| L1 | base gear and nine floors | 7,348 | 23 | 73,480 | 38 | 0/38 |
| L2 | L1 plus factorized addons | 8,336 | 47 | 83,360 | 38 | 0/38 |

The 38 contexts are the full-scale Grenado case, all 32 fixed stage-1
skeleton cells, and five style controls: pet, WPS/DAR, channeler, DoT, and
retaliation/RATA. The exact identities are in `constraint-solver-prototype/cases.csv`.

## Results

HiGHS reports infeasible for every case at both active layers. Mean solver
time is 2.06 ms for Layer 1 and 2.29 ms for Layer 2. Mean total case time,
including Python model construction and translation setup, is 179 ms and
205 ms. The solver reports zero MIP nodes because presolve proves the model
infeasible. No validator-feasible Build exists to translate.

The fixed cohort rate is therefore 0/32 at both layers. Grenado time to a
validator-feasible Build is not applicable. The prototype does not claim that
the current evaluator is slow or wrong.

The source export contains the following resistance fields in raw records:

```text
defensiveAllResistance
defensiveElementalResistance
```

The raw records contain many UI text fields with the word `Resistance`, but
they do not provide player stat fields for each missing resistance type. The
export records this distinction in `raw_resist_fields` and `vocab_resist_names`.
The exporter also inspected 199 set records and their exact tiers. Set
defensive contributions in this data are elemental resistance, not the missing
individual resistance types. Exact set-tier variables therefore do not change
the Layer 1 or Layer 2 infeasibility result.

## Validator boundary

The prototype creates the assignment representation needed for an ordinary
`Build` only after HiGHS returns a solution. Both active models return
infeasible, so no solver assignment reaches the validator. This is a clean
negative result, not a validator mismatch.

As a boundary control, the same complete-slot translation path was run with
the resistance floors removed. The ordinary `gd-cli build` path accepted the
complete gear and evaluated it. The central report returned `resists_ok: false`
with no structural validator error. This confirms that the negative result is
the solver floor, not a broken Build translation.

The authoritative validation order remains:

```text
complete required slots -> BuildValidator -> CompiledBuildPolicy -> requirements -> ConstraintReport
```

The prototype does not weaken any validator rule. It does not run full DPS or
ALNS. A no-floor control assignment was used only during local harness
development and is not included as a feasibility result.

## Expansion boundary

Layer 1 is insufficient because base gear cannot close all nine floors.
Layer 2 is also insufficient because factorized components and augments add
elemental resistance but do not supply the missing individual resistance
closure. The next useful model study must decide whether affix contributions
are an authorized extension of the expansion ladder. This checkpoint does
not silently add them.

Layer 3, attributes and item requirements, was not attempted. Layer 4,
structural skill legality, and Layer 5, devotion affinity, were not attempted.

## Architecture conclusion

This narrow study does not yet justify a production `ConstraintKernel` for
full first-feasible construction. It does show that a solver can represent
the slot and addon assignment structure cheaply, but the active hard floor
needs a wider source domain.

The result is compatible with a future hybrid kernel. A bounded gear solver
can remain useful after its resistance source model includes the required
domains and after solver-to-validator parity is demonstrated. ALNS remains
unproven and must wait for an efficient feasible seed. Search Space Compiler,
beam fallback, corpus seeding, and full DPS modeling remain deferred.

## Reproduction

Run the commands in `constraint-solver-prototype/commands.txt`. The exported
model is generated from the local game data and is not a product artifact.
Machine-readable per-case results are in `cases.json` and `cases.csv`.
