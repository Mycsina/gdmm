# gdmm near-future roadmap

This roadmap contains active and near-future work. Completed milestone detail
belongs in `OPTIMIZER_PROGRESS.md` and accepted evidence.

## North star

The product is a trustworthy CLI that loads a real Grim Dawn build, evaluates
it under visible assumptions, applies constrained improvements, explains
changes, and discovers credible alternatives.

## Current architecture

### Feasibility

The production feasibility boundary is the hybrid constraint kernel. It
produces ordinary canonical `Build` values. Central legality, policy,
requirements, constraint, and set-parity gates remain authoritative.

### Improve

Constrained `improve` uses compatible uniform LNS:

```text
feasible incumbent -> compatible LNS actions -> uniform scheduling
```

Global basin adequacy remains open and resource-limited. It is evidence debt
`IMPROVE-TOPOLOGY-001`, with status `OPEN / RESOURCE-LIMITED`.

### Discover

M27 evidence is `PORTFOLIO-SUFFICIENT` at the tested objective and archive
level. M30 makes the multi-start skeleton portfolio with local uniform LNS the
current production route. M30 bounded productionization and semantic parity
are complete.

`gdmm` is unreleased. The M30 portfolio route replaces the old staged
discover route. Old staged flags, output paths, and checkpoints are
incompatible historical artifacts. M30 adds no fallback or migration path.

## M27 — bounded search-topology studies

M27 is closed. The discover study produced 30/30 feasible distinct starts,
60/60 completed cells, 54 improved cells, and 11 final pooled archive
members. These are bounded observations. They do not prove globally adequate
LNS.

The improve start-sensitivity matrix is `RESOURCE-LIMITED`. It reached work
caps and used protocol-invalid old A/B inputs. Its provisional `LOCAL-ONLY`
label is superseded. The raw matrix and correction reports remain unchanged
under `evidence/m27/`.

The separate data-drift report records the old/current identity comparison as
historical causal evidence. The operational registry and fixtures now use
latest-only build `24825149`; M27 and M28 do not restore removed pins or
formats.

## M28 — EvaluationSession semantic foundation (complete)

M28 is complete and accepted as a semantic and interaction milestone. It was
not a performance project.

The session owns the lifetime of:

- a reference to the immutable runtime/data identity;
- baseline and current `Build` values;
- `BuildPolicy`;
- target and execution context;
- typed revisions and invalidation;
- session caches and comparisons.

Improve and discover remain operation-owned in M28: the session returns their
existing fronts and archives, but does not own those collections persistently
yet.

The operation flow is:

```text
load once
    -> baseline + current Build
    -> persistent policy/context
    -> typed mutation
    -> selective recalculation
    -> named comparison
    -> improve / discover operations
```

M28 introduces no evaluator semantics. Its first acceptance is identity:

```text
session evaluation == existing standalone evaluation
session mutation + recompute == ordinary BuildDelta/full recomputation
session improve (supported nominal-roll operation) == existing improve semantics
session target/profile change == existing command semantics
```

Session caches must respect build, context, data, roll, and evaluator-version
identity. Invalidation must be typed and visible.

Imported static evaluation and named comparisons remain supported. Imported-roll
improve is a typed deferred operation in M28 because candidate-local roll
identity is not yet preserved through the existing search/evaluator boundary.

Imported mode supports static evaluation and named comparisons. Session improve
returns a typed unsupported-operation error until search can preserve
candidate-local roll identity directly; no post-search recomputation is used.

### M28 action-cost evidence

Instrument one completed LNS action with separate WorkMeter categories:

- kernel solve;
- attribute repair;
- skill repair;
- addon repair;
- full evaluator;
- fast evaluator;
- duplicate or cache-served work;
- archive.

Report raw category counts and cache hits. Do not combine them into a weighted
unit. Use the result to decide which repeated work a session can safely
amortize. A measured lack of reuse is a valid result.

### M28 evidence debt

Keep `IMPROVE-TOPOLOGY-001` open. It needs correct genuine A/B inputs and a
sufficient realistic work budget. Revisit it when the session and cost profile
stabilize, or when the owner wants stronger global-improve evidence.

## M29 — CLI consolidation around the session (complete)

M29 is complete. Workflow CLI commands are thin presets and views over the
shared session and semantic operations. They keep one evaluation, typed
mutation, named comparison, constrained improve, and discover contract.
Target, execution, policy, roll, confidence, approximation, and provenance
assumptions remain visible.

Required proof covers static and rotation evaluation, target/execution profile
configuration, nominal-roll improve, discover, named comparison, imported-roll
static evaluation, and the typed imported-roll improve failure. Prefer
command-level semantic parity tests over presentation snapshots.

Commands that inspect files, extract data, render stored archives, or run
maintenance and benchmark harnesses may remain outside the session. The
criterion is a build-workflow command, not command-count uniformity.

M29 does not change evaluator formulas, legality, policy, ranking, Pareto or
archive ownership, or search semantics. It does not rerun
`IMPROVE-TOPOLOGY-001`, begin discover productionization, or optimize caches.
See `tasks/m29-cli-consolidation.md`.

The `optimize` command remains an intentional specialized exception: its
imported-addon search consumes imported-save semantics that do not match the
nominal session improve contract, so it stays operation-owned. `explain` also
retains its ablation/report operation ownership; it reuses session assumptions
for presentation but remains a pure diagnostic command rather than a workflow
mutation.

## M30 — discover portfolio productionization (complete)

Use the accepted multi-start skeleton portfolio with local uniform LNS below
each start, then pool the results for comparison and archive admission. This
is the M30 productization lane. The bounded retry used 9 available skeletons,
27 starts, and 54 local runs. See
`evidence/m30/discover-portfolio-productionization.md`.

The retry retained 17 archive entries after ordered replay. It proves bounded
production routing and semantic parity. It does not prove global optimality or
globally adequate LNS.

## Later — improve topology evidence

Revisit global improve topology only when both conditions hold:

1. correct genuine improve starts exist;
2. the work budget is realistic and affordable after session and cost-profile
   stabilization.

The owner can also request stronger global-improve evidence. Do not rerun the
invalid or resource-censored M27 matrix. Do not treat `LOCAL-ONLY` as current.

Park macro or hierarchical improve. Consider it only if new evidence shows
that compatible uniform LNS cannot cross required basins. Do not implement it
from architectural preference.

## Parallel lanes

### Discover productionization

Keep this as the next product lane:

- multi-start skeleton portfolio;
- local uniform LNS below each start;
- pooled comparison and archive admission.

Do not implement discover productionization as part of this documentation
cleanup or the M28 semantic foundation.

### Owner evidence

Obtain the current three-state live sheet capture. Owner evidence is not a
blocker for unrelated work.

### Data drift (complete)

M31 reconciled the latest-only `steam-build-24825149` identity and its active
fixtures, formats, and tests. Old pins and operational artifacts are removed.
The report states old/current facts without restoring old operational paths.
No evaluator, search, ranking, legality, policy, confidence, or persistence
semantics changed. Archive hashes remain report-only metadata.

M31 found no `ConfirmedDataDrift`. Mutable save and transfer inputs remain
explicitly mutable. Owner tooltip and roll captures remain absent.

## Not current work

- adaptive ALNS or UCB controller research;
- GA search;
- macro or hierarchical improve without evidence;
- Search Space Compiler without measured irrelevant-pool dominance;
- broad mechanics sweep;
- general CP-SAT;
- full survival encounter simulation;
- save writing;
- UI work before the session foundation.

## Next product milestone

Narrow Bloody Pox finalization-path correctness. M31 data drift evidence did
not cause the Bloody Pox result. Keep live-sheet capture and improve-topology
work as separate evidence lanes.

## Evidence and history

M27 raw studies remain immutable. The corrected M27 reports supersede the raw
topology interpretation without rewriting raw outputs. The current cockpit is
in `STATE.md`; stable architecture is in `SYSTEM.md`; contracts are in
`docs/INVARIANTS.md`; evidence rules are in `docs/EPISTEMIC_PROTOCOL.md`.
