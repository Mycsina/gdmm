# M26-B repair composition boundary

Status: implementation complete on an isolated branch. This report records
the focused fixture results. Real Grenado acceptance remains an integration
gate for the owner worktree.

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
