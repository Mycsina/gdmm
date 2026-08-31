# gdmm near-future roadmap

This roadmap contains only active and near-future work.

Completed milestone history belongs in `OPTIMIZER_PROGRESS.md`.
Detailed current capability status belongs in `STATE.md` and accepted evidence.

## North star

The near-term product is:

> A trustworthy CLI that can load a real Grim Dawn build, evaluate it under explicit assumptions, make constrained improvements, explain the changes, and discover credible alternatives without wasting most of its budget before entering the legal build space.

The next architecture must optimize for both user value and agent legibility.

## NOW — M24-C: feasible initialization

Status: **in progress**

Question:

> Can gdmm construct a complete game-legal, policy-valid full-scale seed reliably and early enough that the downstream search strategy receives meaningful budget?

Boundaries:

- do not redesign evaluator semantics;
- do not build a general Search Space Compiler;
- do not tune ALNS as a substitute for feasibility construction;
- do not add benchmark-specific production behavior;
- return ordinary complete Builds at the search boundary;
- preserve centralized validation/policy.

Required output:

- initializer design decision;
- deterministic trace of construction/repair phases;
- fixed-cohort and Grenado results;
- explicit negative result if the design fails.

Checkpoint stops after the M24-C decision/acceptance.

## NEXT DECISION GATE — M24-D: ALNS adequacy and feasible-space topology

Starts only after M24-C can produce reliable feasible seeds.

This is primarily an experimental gate.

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

Proceed to M25 EvaluationSession.

### LOCAL-ONLY

ALNS optimizes a basin but does not reliably cross coherent archetype/package transitions.

M25 becomes macro/hierarchical search:

```text
outer coherent package move
 -> existing repair/exact solvers
 -> ALNS/local refinement
```

EvaluationSession moves to M26.

### REPAIR FAILURE

Most destroyed/proposed states cannot be repaired into legal neighbors.

M25 becomes proposal/repair representation redesign.

Do not switch algorithms before isolating the repair failure.

### IRRELEVANT-POOL BOTTLENECK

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
