# gdmm near-future roadmap

This roadmap contains only active and near-future work.

Completed milestone history belongs in `OPTIMIZER_PROGRESS.md`.
Detailed current capability status belongs in `STATE.md` and accepted evidence.

## North star

The near-term product is:

> A trustworthy CLI that can load a real Grim Dawn build, evaluate it under explicit assumptions, make constrained improvements, explain the changes, and discover credible alternatives without wasting most of its budget before entering the legal build space.

The next architecture must optimize for both user value and agent legibility.

## COMPLETE — M25: production hybrid constraint kernel

Status: **accepted; Layer 1 and restricted repair integrated**

M24-B and M24-C initializer experiments are negative and closed. The
constraint-kernel study found that explicit gear and defensive feasibility is
tractable, while skills, devotions, and evaluator-dependent quality remain
specialized or black-box concerns.

The production kernel provides:

- keep a solver-independent backend boundary;
- model only proven Layer-1 gear, compatibility, policy, set-tier, and
  resistance/resource feasibility;
- translate every assignment into an ordinary canonical `Build`;
- pass the central validator, `CompiledBuildPolicy`, requirements, and
  constraint-report gates before evaluation;
- expose typed infeasible, limit, and backend-failure outcomes;
- support restricted solver-backed repair before ALNS adequacy is tested.

Do not add a beam fallback, corpus prerequisite, full DPS model, or
benchmark-specific production path.

## COMPLETE — M26 ALNS repair composition and adequacy evidence

Starts only after the production kernel can produce and repair reliable
feasible canonical Builds. M25 established this boundary for Layer 1 and M26-B
closed the requirement and +skill composition gap.

The corrected bounded ALNS study found a healthy compatible repair path, but
the unchanged independent selector produced no repaired kernel candidate in
the natural real-Grenado cells. The result is `CONTROLLER-FAIL` for
independent destroy/repair selection only. Global ALNS quality and real
cross-start seed sensitivity remain unproven. See
`evidence/m26/alns-controller-final.md`.

### M26-B — Repair composition boundary (complete)

The strict kernel repair path stays unchanged. The composition path passes a
kernel-produced gear assignment to the existing addon, attribute, and skill
stages only when the request and compiled policy permit those stages. Only
strength, dexterity, and intelligence deficits can defer. Level requirements
remain kernel failures. The final repair boundary runs every authoritative
gate.

The accepted ALNS evidence does not authorize production selector changes,
macro-search, kernel expansion, or a Search Space Compiler.

## COMPLETE — M26-C compatible-action controller

The compatible joint-action implementation is now the controller basis for
constrained `improve`. It computes the applicable destroy/repair rows from the
feasible incumbent and samples those rows uniformly. The accepted owner and
controller evidence records 275/276 completed action profiles, 91 distinct
builds, and 35 improvements. Real action cost spans about 0.3 to 60 seconds.

Adaptive ALNS did not justify its extra complexity: median gain versus uniform
was -24.89%, with 2/4 wins. UCB was -11.87%, with 1/4 wins and also missed the
predeclared improvement threshold. Stop this controller research. Do not
rerun the comparison.

This closure does not claim global LNS adequacy. The remaining `improve`
question is real start sensitivity across materially different feasible real
builds. `discover` remains a separate raw-search problem, expected to use a
multi-start skeleton portfolio with local improvement underneath.

M27 completed the bounded discover portfolio study and stopped the improve
start-sensitivity study before LNS because the current real-save corpus lacks
the required third feasible fixed-policy start. The next owner input is a
third genuine source or approval to repair Family C. Do not infer global LNS
adequacy from the stopped study.

Do not implement GA, macro search, larger MILP domains, or a Search Space
Compiler from this checkpoint.

Questions:

1. Does ALNS produce legal, distinct, evaluated proposals after initialization?
2. Does it accept and improve candidates at a meaningful rate?
3. Do materially different feasible seeds converge to comparable fronts?
4. Can the existing operator/repair portfolio cross coupled valleys?
5. If it fails, is the problem:
   - repair feasibility;
   - local basin trapping;
   - duplicate/low-diversity proposals;
   - irrelevant candidate pools;
   - or evaluator cost?

Minimum topology fixtures:

- coupled two-item improvement where each item alone is worse;
- set/package transition with poor mixed intermediates;
- damage-conversion transition requiring coupled changes;
- requirement trap requiring item + attributes/addons;
- +skill gear change requiring skill reoptimization.

Outcomes:

### PASS

ALNS is adequate as the current outer coordinator.

Proceed to the next interaction milestone.

### LOCAL-ONLY

ALNS optimizes a basin but does not reliably cross coherent archetype/package transitions.

M26 becomes macro/hierarchical search:

```text
outer coherent package move
 -> existing repair/exact solvers
 -> ALNS/local refinement
```

EvaluationSession moves to M26.

### CONTROLLER-FAIL

Feasible repairs exist, but independent destroy/repair selection does not
reach them reliably. A future study must test compatible scheduling before a
global ALNS decision. Do not tune production ALNS or start macro-search from
this bounded result.

### IRRELEVANT-POOL BOTTLENECK

Do not automatically start broad survival calibration, another mechanics
survey, a full discovery campaign, save writing, or UI work. Those items and
other deferred research remain in `RESEARCH_BACKLOG.md`.

## M24 feasibility architecture

M24-A telemetry and M24-E0 raw work accounting are complete. M24-B and M24-C
constructive initializer experiments are negative and closed. No behavior from
the rejected initializer commit is retained.

M24-E1 extracted the explicit and evaluator-dependent constraint families.
Its 22/25 value is source-level model-family coverage only. It is not a
runtime or solver-readiness percentage.

M24-E2 is a positive bounded prototype. HiGHS produced validator-feasible
assignments for 38/38 bounded contexts at Layers 1 and 2. The fixed 32-cell
cohort was 32/32 at both layers. The contexts and policies are synthetic and
bounded, and Layer 2 did not select addons in the broad cohort.

M24-E3 adopts a hybrid feasibility architecture. The first production domain
is gear, defensive totals, and restricted resource repair. Existing
specialized skill and devotion solvers remain. The central validator,
`CompiledBuildPolicy`, and evaluator keep their existing authority.

M25 completed production design and integration of a narrow gear and
defensive kernel. It defines a reviewed backend boundary, solver-backed
restricted repair, solver-to-`Build` parity tests, and typed failure behavior.
Components and augments remain the next optional layer only after a separate
boundary review.

ALNS remains unproven as a global controller. Search Space
Compiler, beam fallback, corpus seeding, and broad mechanics work remain
deferred.
Only if M24-D measures candidate-pool irrelevance as the dominant post-init cost should a Search Space Compiler become M25.

## NEXT PRODUCT ARCHITECTURE — EvaluationSession

Recommended after the search adequacy gate unless M24-D exposes a core search-topology defect.

Goal:

```text
load once
 -> mutate
 -> selectively recalculate
 -> named comparison
 -> preserve caches/context/front
```

Session owns:

- immutable game/data references;
- baseline Build;
- current Build;
- CompiledBuildPolicy;
- targets;
- execution profiles;
- session caches;
- comparison history;
- front/archive state;
- typed revision identities.

The session introduces no new evaluator semantics.

CLI cleanup occurs with this milestone so commands become presets over one persistent interaction model.

## PARALLEL DEMAND-LED MECHANICS LANE

Not a broad milestone.

Promote a mechanic only when an active build/corpus/discovery case requires it or confidence registration can mis-rank a build.

Current high-value candidates:

1. Onslaught consumers.
2. Pure retaliation stream + confidence registration.
3. Cooldown/duration refresh.
4. DoT modifier chance.
5. Player-scaling pets.
6. Repeated secondary effects reached by finalists.
7. Low-health/low-mana confidence holes.
8. `augmentAllLevel`.

A mechanic task is narrow, evidence-backed, and returns to the main roadmap after closure.

## PARALLEL OWNER-EVIDENCE LANE

Current known request:

- current three-state owner sheet capture.

Owner evidence does not block unrelated autonomous work.

If the capture exposes a headline evaluator bug, perform the smallest scoped correction and re-run affected acceptance.

## LATER — named defensive outputs

After offence/search/session are stable, broaden defensive comparison using named metrics rather than one opaque EHP scalar.

Candidates:

- damage-type max hit;
- sustained TTW;
- burst survival;
- recovery/sustain;
- mitigation attribution.

Keep assumptions target/scenario-specific and visible.

## LATER — Search Space Compiler

Do not start from architectural taste.

Promote only if post-initialization telemetry proves that broad irrelevant candidate pools dominate resources or prevent useful traversal.

If promoted:

- conversion-aware relevance;
- semantic equivalence classes;
- safe dominance first;
- full/reference bypass retained;
- known-optimum retention is a hard gate.

## NOT CURRENT WORK

- broad mechanics sweep;
- full survival encounter simulation;
- full strict-field “support everything” campaign;
- general CP-SAT;
- exhaustive two-slot owner oracle;
- >4D product hypervolume;
- exact item seed inversion;
- perfect save-byte reconstruction;
- test deletion by count;
- UI before EvaluationSession.

## Roadmap decision principle

Every large milestone starts from a measured bottleneck or explicit user workflow.

Every large search architecture has a falsifier.

Every heuristic remains replaceable until evidence earns permanence.

## COMPLETE — M27 bounded search-topology studies

### `improve` real-start sensitivity

The retained 12-cell run is **RESOURCE-LIMITED**. Eleven cells reached the
2,000 full-evaluator cap, and Family A seed 73 reached the 20,000
allocator-probe cap. The raw report called these cells `completed` because it
checked only the wall limit. The corrected runner now gives work-cap hits
precedence.

The run also used old `[50,0]` source-derived or materialized A/B fixtures,
not the requested genuine `[50,50]` real-save inputs. Its provisional
`LOCAL-ONLY` result is superseded and cannot support a basin or global-topology
conclusion. Family C is retained as
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`; one Main Hand augment change
raises Pierce from 77 to 85.

If this study resumes later, first obtain the correct genuine inputs and use
action-family cost profiling or a revised realistic raw-work budget. Do not
rerun or extend the matrix in this checkpoint. EvaluationSession remains
blocked under the current order.

### `discover` multi-start portfolio

The fixed study completed 60/60 cells from 30/30 feasible distinct starts.
Fifty-four cells improved. The pooled archive processed 57 entries, accepted
12, and retained 11 final members after normal Pareto domination. The result
is **PORTFOLIO-SUFFICIENT** at the tested objective and archive level. Channel
and Devouring Swarm entries were dominated in the pooled archive. Bloody Pox
has a specific harness defect with a local-search failure signal, so it is not
a structural-gap finding.

Use the multi-start skeleton portfolio with local improvement underneath for
`discover`. Keep production defaults unchanged. This result does not establish
global LNS adequacy and does not justify a macro, hierarchical, GA, larger
MILP, or Search Space Compiler study.

### Separate data drift checkpoint

M26-D records installed build `24825149` and fingerprint `689b...` while live
fixtures remain pinned to older builds. It preserves historical provenance and
waits for a reviewed fixture refresh. Do not repin fixtures in this checkpoint.
