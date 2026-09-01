# ALNS repair expressiveness preflight

Status: complete on isolated experiment `m26/alns-kernel-wiring`.

## Preflight

The experiment selected gear destroy scopes of two to four slots. It asked the
Layer-1 kernel to make at least two base changes. It translated each result to
an ordinary `Build`, then ran the existing coupled component, augment,
attribute, and skill repair and the authoritative gates. The default search
path remained unchanged.

Relevant implementation is in the disposable experiment branch, with the
production repair boundary in `crates/gd-search/src/constraint_kernel.rs`.
Existing evidence is `evidence/m25/constraint-kernel-repair.md` and the Layer-1
fixtures under `evidence/m24/constraint-solver-prototype`.

The gap was that one-slot repair and a synthetic two-slot API exercise did not
prove two-slot, four-slot/set, requirement-trap, +skill, or real full-domain
transitions.

Impact was `EVIDENCE`, with diagnostic `SEARCH_COVERAGE` only. No evaluator,
ranking, policy, or default search behavior changed. No ALNS controller
judgment, evaluator mechanics, widened production cap, fallback, or broad
search was run.

## Results

The gate stopped with `REPAIR-LIMITED`. The synthetic two-slot and four-slot
package transitions passed. Both real Grenado scopes produced ordinary builds
that passed completeness, validator, policy, requirements, constraint-report,
and set-parity gates.

The requirement-trap witness did not pass through the production
kernel-to-attribute-repair composition. A Head replacement requiring 100
strength is repairable by the existing attribute repair when given the
candidate. The kernel rejects it first because its authoritative requirements
gate runs before attribute repair. This is an ordering and representation
limitation, not a solver or harness failure.

The existing exact skill reallocation test passed independently. It covers the
specialized +skill repair path and preserves unrelated state. It does not close
the requirement-trap gap because the kernel must emit the base candidate before
the specialized repair stage can receive it.

### Measured real-data scopes

| Scope | Candidate domains | Changed slots | Model | Total/backend ms | Gates |
| --- | --- | --- | --- | ---: | --- |
| Main Hand + Off Hand | 2,433 / 2,506 | 2 | 5,453 vars / 7,574 rows / 7,550,906 nonzeros | 6,622.476 / 5,909 | all true |
| Head + Shoulders + Chest + Hands | 744 / 712 / 681 / 215 | 4 | 3,031 vars / 370 rows / 12,624 nonzeros | 197.651 / 133 | all true |

Both runs used full player-usable domains, the frozen Grenado policy, and an
exact minimum and maximum change count equal to the free-slot count. WorkMeter
recorded one repair request, model build, solve, translation, and set-parity
check per run. Baseline and repaired builds each passed the other authoritative
gates.

Machine-readable results are in `results.json`.

## Decision

`REPAIR-LIMITED` is the stop result for this preflight. Do not classify ALNS as
`PASS`, `LOCAL-ONLY`, or `CONTROLLER-FAIL` from this run. The next work must
make attribute and requirement repair composable with solver-backed gear repair,
or narrow the controller study to transitions the current kernel can represent.
No production workaround was added in the experiment.
