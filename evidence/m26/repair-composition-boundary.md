# M26-B repair composition boundary

Status: implementation and bounded acceptance complete on an isolated branch.
This report records focused fixtures and the real Grenado composition run.
The acceptance does not run ALNS or change default search.

## Boundary

The strict `ConstraintKernel::repair` method still requires all authoritative
gates immediately. The new composition method reuses that solve and
translation path. It can return a pending base-gear assignment only when the
assignment passes completeness, structural validation, compiled policy, and
set-parity checks.

The composition path classifies item requirements before it defers them. An
item level deficit returns a kernel failure. A strength, dexterity, or
intelligence deficit can enter the named attribute stage. No other requirement
deficit can defer.

The request names the addon, attribute, and skill stages. The compiled policy
must permit every requested stage. The existing staged repair machinery then
uses the working build. It does not create a second allocator or evaluator.
The final boundary runs complete canonical validation, policy, requirements,
constraint-report, and set-parity gates.

## Focused results

| Case | Result |
| --- | --- |
| Requirement trap with attribute stage | pass; solver gear assignment reached the existing attribute allocator |
| Same trap with frozen attributes | typed `StageNotPermitted` |
| Level requirement deficit | typed kernel failure; never deferred |
| Ordinary base repair with no downstream stages | pass; attributes and other state stayed unchanged |
| Effective `+skill` change | pass; existing exact skill allocator ran when authorized |
| Kernel API with no stage authorization | pass; attribute and effective-skill deferrals fail closed |
| Invalid specialized output | pass; policy-invalid output is rejected before final evaluation |
| Strict legacy repair API | existing focused test pass |

## Real Grenado composition acceptance

The prototype-only `M26_COMPOSED` harness used the current imported Grenado
fixture, complete player-usable slot domains, and the same frozen Relic and
baseline-relative policy used by the earlier M26 repair run. Each scope
required every selected slot to change. The composition API ran the existing
addon, attribute, and skill stages, then returned only after the complete
authoritative boundary passed.

| Scope | Candidate domains | Required/changed slots | Total time | Kernel model | Work counters | Gates |
| --- | --- | --- | ---: | --- | --- | --- |
| Main Hand + Off Hand | 2,433 / 2,506 | 2 / 2 | 8,121.104 ms | 5,453 vars / 7,574 rows / 7,550,906 nonzeros* | 1 model, 1 solve, 1 translation; 1 each of all kernel gates | all pass |
| Head + Shoulders + Chest + Hands | 744 / 712 / 681 / 215 | 4 / 4 | 2,624.393 ms | 3,031 vars / 370 rows / 12,624 nonzeros* | 1 model, 1 solve, 1 translation; 1 each of all kernel gates | all pass |

The composition wrapper currently exposes the final result and WorkMeter but
not the internal HiGHS model statistics. The model figures marked `*` are the
matching direct-kernel model measurements from the accepted M26 real-scope
run; this harness records `model=kernel-telemetry-not-exposed` rather than
inventing a second measurement. The two runs recorded no infeasible, limit, or
backend-failure outcome. They performed no rotation evaluations.

The composition WorkMeter snapshots were:

```text
Main Hand + Off Hand:
constraint_checks=21713 validation_checks=12612 allocator_probes=21707
fast_evaluator_requests=15407 full_evaluator_requests=6308 fold_requests=6308
score_requests=15407 kernel_model_builds=1 kernel_solve_requests=1
kernel_translations=1 kernel_completeness_gates=2 kernel_validator_gates=2
kernel_policy_gates=2 kernel_requirement_gates=2 kernel_constraint_report_gates=2
kernel_set_parity_checks=1 kernel_repair_requests=1

Head + Shoulders + Chest + Hands:
constraint_checks=21080 validation_checks=6892 allocator_probes=21074
fast_evaluator_requests=17634 full_evaluator_requests=3448 fold_requests=3448
score_requests=17634 kernel_model_builds=1 kernel_solve_requests=1
kernel_translations=1 kernel_completeness_gates=2 kernel_validator_gates=2
kernel_policy_gates=2 kernel_requirement_gates=2 kernel_constraint_report_gates=2
kernel_set_parity_checks=1 kernel_repair_requests=1
```

## Focused verification

The composition and authorization tests passed 8/8: two kernel-stage
authorization tests, five composition-path tests, and one final policy-gate
test. The baseline-relative budget controls passed 2/2. Default-path identity
controls passed 2/2 (`policy_none_preserves_the_pre_wave2_search_path` and
`telemetry_preserves_alns_behavior_identity`). The prototype harness passed
both real Grenado scopes. No evaluator formula, ranking, default search, or
ALNS behavior changed.

An attempted unfiltered `cargo test -p gd-search --lib` was stopped after two
timing-sensitive addon tests failed while many long-running tests competed for
CPU. Those tests are not part of this bounded acceptance; the focused reruns
passed independently. This is recorded as test-infrastructure sensitivity,
not a production semantic failure.

The focused composition test set passed 8/8. The complete gd-search library
test count remains the integration owner's gate. No evaluator formula, ranking,
default search, or ALNS behavior changed.

## Semantic disposition

Impact classes are `LEGALITY`, `POLICY`, `SEARCH_COVERAGE`, and `EVIDENCE`.
The legal result set expands only for callers that explicitly request a
permitted downstream repair stage. The default search path is unchanged.
No evaluator semantic or fingerprint change occurred. No fixture repin is
required.

## Limitations

This milestone does not add attributes, skills, addons, or DPS variables to
HiGHS. The composition API does not run ALNS. Real two-slot and four-slot
Grenado commands must run at integration. Components and augments remain
existing specialized repair stages, not kernel variables.

## Integration verification

The accepted implementation was fast-forwarded onto `m23/integration` from
`221d3333` as `da601d3`. Verification ran serially on the integration tree.

| Gate | Result |
| --- | --- |
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets` | pass; existing warning baseline only |
| `cargo check --workspace --all-targets` | pass |
| composition tests | 8/8 pass |
| Layer-1 kernel tests | 30/30 pass |
| policy-less identity test | 1/1 pass |
| ALNS telemetry identity test | 1/1 pass |
| real Grenado composition | both requested scopes pass |
| `cargo nextest run --release --profile fast` | 1,078/1,078 pass; 72 skipped |
| `cargo nextest run --release --profile full` | 1,145/1,145 pass; 5 skipped |
| `cargo test --doc --workspace` | all eight crates pass; 0 doc tests |

The final real-data command used the installed CrossOver Grim Dawn data and
the fixed `grenado-real-L1.json` fixture. The two-slot Main Hand + Off Hand
scope completed in 8,214.017 ms and changed both requested slots. The
four-slot Head + Shoulders + Chest + Hands scope completed in 1,999.887 ms and
changed all four requested slots. Both ran Addons, Attributes, and Skills and
passed the complete authoritative boundary. WorkMeter recorded one kernel
model, solve, translation, and repair request per scope, with no infeasible,
limit, or backend-failure outcomes.

The full profile had eleven slow tests, all passing. No production changes
were made for timing behavior. Owner untracked files were preserved:
`AGENTS.md`, `MIGRATION_PLAN.md`, `docs/EPISTEMIC_PROTOCOL.md`, the M23
tooltip evidence, and the M24-D/task files.
