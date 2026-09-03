# M27 Bloody Pox diagnostic addendum

## Scope and provenance

This addendum diagnoses only the persisted `dot-pox` starts (`S0`, `S1`,
`S2`) and their six existing uniform compatible-action LNS cells. It does not
compare controllers or rerun the 60-cell matrix.

The six cells were rerun once with the exact M27 settings: installed
`steam-build-24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, boss
target, practical rotation, nominal rolls, shared policy, one Rayon worker,
seeds `17` and `41`, 128 actions, 2,000 evaluator requests, 20,000 allocator
probes, 60 seconds, and one restart. The diagnostic executable was built from
`b82f7ef44561cfeffed9dd488154ff5916993988` with temporary reporting-only
instrumentation; no production search code or study artifact was changed.

## Persisted starts

All three starts are valid feasible incumbents. The persisted start records
show all six authoritative gates true (`complete`, `validator`, `policy`,
`requirements`, `constraint_report`, and `set_parity`), distinct hashes, and
gear distances S0-S1 = 4, S0-S2 = 8, S1-S2 = 4. An independent evaluation of
each start using the exact boss/practical primary path and `BuildConstraints::ultimate`
also found zero violations and zero deficits:

| start | primary DPS | feasible | violations | resistance deficits | other deficits |
|---|---:|---|---:|---|---|
| S0 | 725.0757 | yes | 0 | none | none |
| S1 | 736.37683 | yes | 0 | none | none |
| S2 | 729.6382 | yes | 0 | none | none |

Confidence in the start-side conclusion is **high**: it is supported by the
persisted six-gate records and the matched target/profile re-evaluation on the
same installed data.

## Cell diagnosis

Every cell used an injected warm start (`seeded_restarts=1`, no coordinate
initialization). Every attempted action candidate was rejected as
constraint-infeasible; no candidate was successful, distinct, accepted, or
improving. The seed-17 cells ran two iterations; the seed-41 cells ran seven.
The selected action patterns were identical across S0/S1/S2:

| seed | iterations | candidates | infeasible candidates | selected actions (all failed) |
|---:|---:|---:|---:|---|
| 17 | 2 | 2 | 2 | ResistDeficit+ConstraintFirst (1); SetPackage+Energy (1) |
| 41 | 7 | 7 | 7 | RandomSlots+ConstraintFirst (1); ResistDeficit+SkillsExact (1); ResistDeficit+FarmabilityRepair (1); SkillBranch+GearBeam (3); SkillBranch+Energy (1) |

The one `restart_gate_rejections.constraint_infeasible` count in each
existing cell is the completed restart-final gate, not rejection of the
injected start. The final-gate diagnostic was:

| start | final gate | violations | resistance deficits | normalized deficit | minimum margin |
|---|---|---:|---|---:|---:|
| S0 (both seeds) | rejected | 3 | Pierce 27, Cold 4, Poison 5 | 0.45 | -0.3375 |
| S1 (both seeds) | rejected | 3 | Pierce 27, Cold 4, Vitality 20 | 0.63750005 | -0.3375 |
| S2 (both seeds) | rejected | 3 | Pierce 2, Cold 12, Vitality 21 | 0.4375 | -0.2625 |

All other reported deficits were zero (life, DA, armor, absorption, energy,
burst, recovery, reserved energy, rotation buttons, ground-targeted buttons,
movement, and APM). The final gate was otherwise true: complete, validator,
requirements, loadout, and policy all passed.

Therefore `constraint_infeasible:1` and the empty front are explained by the
finalized `best` build losing resistance feasibility after the injected
feasible incumbent entered the search/finalization path. The action telemetry
also shows that no feasible transition was found before that final gate. This
is an **evidence/harness defect** for the Pox result, with a secondary local
search failure signal; it is not evidence that the Pox structural family is
absent or that the start factory produced an invalid incumbent. The six-cell
result must not be used to call Pox a structural gap or to claim global LNS
adequacy.

## Portfolio disposition

The overall M27 **STRUCTURAL-GAPS** disposition stands because the complete
portfolio matrix retained pooled entries from only attacker, caster, and pet
families; channel and DoT were absent from the pooled frontier. This Pox
addendum narrows the DoT absence: Bloody Pox is a diagnosed finalization/local
feasibility failure, not a demonstrated missing feasible structural family.
The accepted disposition and controller decision remain unchanged. No further
controller research is authorized by this addendum.

## Evidence inputs

- `starts.json` — persisted Pox gates, hashes, DPS, and structural distances.
- `lns.json` — original six cell identities, work counters, and
  `constraint_infeasible:1`/empty-front records.
- Temporary diagnostic rerun — six same-budget cells, action telemetry and
  final constraint reports; raw logs remain outside the repository.
