# gdmm system architecture

This document records the current architecture after M24-E3. It defines
boundaries between game semantics, feasibility, quality, and search control.

## Planes

The semantic plane defines data, `Build`, legality, policy, evaluation context,
and evaluation results. The optimization plane searches the legal and policy
feasible universe. The evaluator computes numerical quality. The controller
selects and repairs candidates.

The evaluator and archive consume ordinary complete canonical `Build` values.
Private optimization states can be partial or infeasible. They must cross the
complete `Build` boundary before validation, evaluation, or archive insertion.

## Feasibility boundary

The target architecture is:

```text
SearchProblem
     |
     +-----------------------+
     |                       |
     v                       v
Constraint Kernel       gdmm Evaluator
cheap / explicit        expensive / nonlinear
     |                       |
     +-----------+-----------+
                 |
                 v
          Search Controller
```

The first kernel domain is gear, defensive totals, and restricted resource
repair. It can use an exact solver backend for additive and discrete rules.
Existing specialized skill and devotion solvers remain separate. A single
monolithic model is not an architecture requirement.

The production search boundary remains:

```text
BuildSkeleton
    -> construction and repair
    -> ordinary complete Build
    -> central legality
    -> BuildPolicy
    -> existing search and evaluator
```

Explicit structural legality does not require full evaluator calls when the
rule is expressible by explicit model constraints. Evaluator-dependent floors
remain outside the kernel until a reviewed model and parity evidence exist.

## Constraint kernel contract

The kernel can receive a complete skeleton or a restricted destroy set. It
returns a complete candidate or a typed failure with a trace. The trace names
the phase, rejected domain, and remaining deficit. It does not return a
quality score.

The initial model can cover slot occupancy, player-item eligibility,
weapon/offhand compatibility, exact set tiers, legal components and augments,
and additive resistance totals. It must preserve central validator checks and
policy checks after translation. The kernel must not weaken a validator rule
to obtain a feasible solver result.

The kernel does not encode practical DPS, rotation scheduling, proc renewal,
crit math, nonlinear resistance reduction, full conversion behavior,
target-by-execution quality, survival objectives, or Pareto objectives.

## Search controllers

ALNS is a replaceable controller, not a feasibility mechanism. It remains
`UNPROVEN` until a future experiment uses solver-backed restricted repair.
That experiment must destroy variables, obtain a feasible complete `Build`,
validate it, evaluate it, and then apply the ALNS accept or reject rule.

Constructive initializer experiments are closed negative. The product does
not add a greedy-to-beam fallback. Beam search, corpus seeding, and a separate
Search Space Compiler remain deferred until new evidence shows independent
value.

## Authority and identity

The central game validator defines structural legality at the complete `Build`
boundary. `CompiledBuildPolicy` defines the user-permitted subset. The gdmm
evaluator defines numerical quality for an accepted complete build. Search
operators must not create alternate legality, policy, or evaluator semantics.

Constraint models use source values and assumptions that remain explicit in
their evidence. A model-family count is not a runtime coverage claim. The E1
count of 22/25 is source-level model-family coverage only.

## Evidence

M24-E0 records raw work categories and its partial legacy budget counter.
M24-E1 records explicit and evaluator-dependent constraints. M24-E2 records
the bounded HiGHS prototype. M24-E3 records the hybrid architecture decision.
These reports preserve limitations and do not authorize production kernel
integration.
