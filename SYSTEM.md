# gdmm system architecture

This document describes the stable architecture of gdmm.

It intentionally does **not** contain milestone history, current test counts, current benchmark values, or the active roadmap. Current work belongs in `STATE.md` and `ROADMAP.md`; durable research findings belong in the existing GD wiki at `../knowledge/`.

The core design goal is semantic singularity:

> Every product surface must describe, validate, evaluate, compare, and search the same build model through the same contracts.

The only supported game is Grim Dawn. The primary product takes an existing
or manually edited build and searches for improvements under explicit constraints.
The baseline, allowed changes, physical sources, and evaluation assumptions
define the problem. Search strategies operate inside that problem.

## 1. System shape

The architecture separates Grim Dawn semantics, constrained search, and user
operations. Evidence and task control support those responsibilities.

```text
                         EPISTEMIC PLANE
               evidence / confidence / provenance
                              |
                              v
SEMANTIC PLANE
DataSnapshot
    -> GameModel
    -> BuildSpec
    -> resolved Build
    -> GameLegality
    -> CompiledBuildPolicy
    -> EvaluationContext
    -> EvaluationResult

                              |
                 -------------------------
                 |                       |
                 v                       v
OPTIMIZATION PLANE                  INTERACTION PLANE
ConstraintKernel                   EvaluationSession
FeasibleInitializer
Exact local solvers                typed actions
Repair operators                   comparisons
SearchStrategy                     improve/discover/swap
CandidateGate                      CLI / native UI
Pareto archive
                 \                       /
                  \                     /
                   ------- CONTROL ------
                     state/tasks/gates
```

Production crates depend on semantic contracts, not on control-plane documents.

## 2. Stable semantic abstractions

### 2.1 DataSnapshot

A specific loaded Grim Dawn data universe.

Identity includes all semantically relevant ARZ/ARC/executable/version information already represented by the project data fingerprint.

Rule:

> No empirical or cached result may silently cross a data identity boundary.

### 2.2 GameModel

Typed, normalized records derived from one DataSnapshot.

It owns domain facts such as:

- skills and skill relationships;
- items, affixes, components, augments, relics, sets;
- devotions and affinity;
- item/player eligibility;
- vocabulary and normalized stat identities.

Parsing support and mechanic evaluation support are separate concepts.

### 2.3 BuildSpec

Serialized/user-facing intent.

A BuildSpec may require resolution and may contain user policy/input metadata.

It is not an evaluator result and should not acquire target-specific derived state.

### 2.4 Build

The complete canonical build state consumed by validators/evaluators/search.

Build identity is structural and target-independent.

A Build may carry explicit character point budgets for skills (including
masteries), attributes and devotions. Import derives these ceilings from saved
allocations and point counters. Redistributing points does not increase them.
Absence means the documented hypothetical maximum assumption. Central legality
and every search operator honor the same ceilings; narrower search caps may
restrict spending further without changing the source resource identity.

Equipped gear keeps its base item, ordinary prefix and suffix, dedicated GDX3
Ascended bonus, components, augments, relic completion bonus, and imported roll
identity as separate canonical fields. The transfer-stash-only second
two-handed Ascended field remains physical inventory metadata until game
evidence defines its selection rule.

Search strategies may use private partial representations internally, but they must cross the evaluator/archive boundary as an ordinary Build.

### 2.5 GameLegality

Answers only:

> Could this complete build exist under the modeled game rules?

Examples:

- item/player eligibility;
- slot/weapon compatibility;
- mastery and skill legality;
- attribute requirements;
- devotion affinity/layout;
- equipment restrictions.

GameLegality does not encode owner preferences.

### 2.6 CompiledBuildPolicy

Answers:

> Of the game-legal universe, what is the user allowing this operation to change or require?

Policy is always evaluated against its immutable structural baseline when baseline-relative limits are involved.

Policy failures and game-legality failures remain distinct.

### 2.7 EvaluationContext

Everything required to ask a numerical question of a Build without mutating the Build:

- TargetProfile / target ensemble;
- ExecutionProfile / execution ensemble;
- roll mode and imported rolls;
- scenario/survival assumptions;
- selected evaluation mode.

The context must make assumptions explicit enough that two evaluations can be compared reproducibly.

### 2.8 EvaluationResult

One canonical evaluation output, decomposed rather than opaque.

It includes or can derive:

- offence/DPS source contributions;
- static/sheet/rotation distinctions;
- survival/scenario outputs;
- energy and execution outputs;
- confidence;
- provenance/ledger;
- metrics used by archive projections.

No CLI command owns a second numerical interpretation of the same mechanic.

## 3. Epistemic contract

An EvaluationResult is not only a number.

It carries a trust statement.

The confidence model must fail closed when an unsupported headline mechanic materially affects a claim. Missing confidence registration is itself a correctness bug.

Unknown mechanics are never silently treated as zero if doing so can make the build appear trusted.

The existing GD wiki records research findings with the same honesty rule; see
`docs/EPISTEMIC_PROTOCOL.md`. The owner replaced evidence-file retention with
wiki consolidation on 2026-11-08.

## 4. Comparison layer

Comparison is a first-class abstraction between evaluation and optimization.

A comparison contains:

- immutable baseline identity;
- candidate identity;
- ActionableDelta / structural change vector;
- baseline and candidate EvaluationResults;
- selected Pareto projection;
- confidence delta;
- explanation links.

This is the common substrate for:

- `improve`;
- owned gear advice;
- future interactive comparison;
- future UI.

Do not implement separate ad-hoc “before/after” math in each command.

## 5. Solver primitives

Exact/local solvers are domain intelligence, not subordinate implementation details.

Current examples include:

- exact attribute enumeration;
- exact/structured skill allocation;
- devotion layout search;
- addon optimization;
- owned one-slot gear enumeration;
- bounded pair repair;
- set/requirement repair.

Each solver/operator has an explicit contract:

```text
inputs
allowed domains
legality assumptions
policy assumptions
completeness claim
output build(s)
telemetry
```

Completeness claims are local and narrow. Do not generalize them to full-build global optimality.

## 6. Search architecture

Search is decomposed into four responsibilities.

### 6.1 ConstraintKernel

The constraint kernel is a solver-independent feasibility service owned by
gdmm. It accepts explicit candidate domains, fixed decisions, policy
restrictions, structural constraints, and additive resource floors. It returns
an assignment or a typed infeasible, limit, or backend-failure result with
categorized telemetry.

The first production layer covers base gear, exact set tiers,
player eligibility, weapon/offhand compatibility, policy restrictions, and
the nine resistance floors. It may use an exact backend such as HiGHS behind
the backend interface. Components and augments are deferred until this
boundary is proven.

The kernel is never authoritative over game semantics. Every assignment is
translated into an ordinary canonical `Build`, then checked by the central
validator, `CompiledBuildPolicy`, requirements, and constraint report before
evaluation. Skills and devotions remain in their existing specialized
solvers. DPS, rotation, survival, conversion quality, and Pareto scoring
remain evaluator concerns.

Restricted repair freezes most of a feasible Build, frees a selected subset
of gear/resource decisions, and asks the kernel for another validated Build.
This repair service must remain independent of ALNS; ALNS is tested only after
solver-backed repair exists.

Composition-aware repair has a separate boundary. It can return a pending
base-gear assignment only when structural, policy, and kernel-owned checks
pass. An item level requirement remains a kernel failure. A strength,
dexterity, or intelligence deficit can pass to the explicitly authorized
attribute stage. The existing addon and skill stages can also run only when
the request authorizes them and the compiled policy permits them. The final
boundary always runs complete canonical validation, policy, requirements,
constraint-report, and set-parity gates.

The repair request can require a caller-selected minimum number of changed base
decisions. The requested maximum is intersected with the compiled policy
maximum. When a policy has an immutable baseline, that baseline anchors the
maximum-change row; the incumbent baseline remains the anchor for the repair
minimum and neutral tie-break.

### 6.2 FeasibleInitializer

Produces one or more complete game-legal, policy-valid seed Builds for a search problem.

Its first objective is feasibility, not DPS.

The initializer is independently measurable and replaceable.

It returns an `InitializationTrace` or equivalent with phase costs/failures.

### 6.3 SearchStrategy

Consumes feasible seed Builds and explores alternatives.

ALNS is the current major strategy, but it is not a foundation of the semantic architecture.

A future macro/hierarchical strategy may coexist with or wrap ALNS.

### 6.4 CandidateGate

Centralized final admission path:

```text
complete Build
 -> game legality
 -> BuildPolicy
 -> constraints
 -> evaluation/confidence
 -> archive/result admission
```

Operators should avoid invalid candidates, but the gate remains fail-closed.

### 6.5 Archive/front

Stores trusted or explicitly labelled nondominated candidates.

A front is an output of search, not the definition of evaluation.

Typed 2-4D views project the existing metric vector for product use.

## 7. Search adequacy is empirical

A heuristic search strategy is accepted based on measured behavior, not architectural preference.

Important questions:

- does initialization reliably enter the feasible region?
- what fraction of repaired proposals are legal?
- does the strategy make accepted moves?
- do different feasible seeds converge to comparable fronts?
- can it cross deliberately constructed multi-domain valleys?
- which operator classes create improvements?
- does a known-optimum bounded fixture remain recoverable?

Full-scale results are “best known under budget/seed/fingerprint”, never globally optimal unless enumeration/proof exists.

## 8. EvaluationRuntime and EvaluationSession

The interaction boundary has two deliberately separate objects. `EvaluationRuntime`
is created once for one loaded `DataSnapshot`/`GameModel`; it owns the borrowed
evaluator and its identity-keyed caches. `EvaluationSession` is the per-workflow
state layered over that runtime. A runtime may serve multiple sessions without
global mutable evaluator state.

The runtime owns:

- immutable model/data references and data fingerprint;
- evaluator semantic and roll identity;
- existing evaluator caches and imported-roll reconstruction identity.

The session owns:

```text
reference to the immutable runtime/model identity
baseline Build
current Build
CompiledBuildPolicy
selected TargetProfile values
selected ExecutionProfile values
session-owned caches
comparison history
current build state
revision identities
```

It accepts typed actions:

```text
change skill rank
change devotion
equip item
change component/augment
move attributes
change target
change execution profile
run restricted improve
run gear advice
```

Improve/discover operations own their fronts and archive admission state. A
session may retain operation results for presentation, but it does not become
the archive or redefine archive semantics.

Only affected dependency domains are invalidated. Mutations, target/profile
changes, policy changes, and roll identity changes use named typed invalidation;
the invalidation record is observable and cache entries are never reused across
an incompatible build, context, data, roll, or evaluator-version identity.

The session delegates numerical evaluation to the existing evaluator and
incremental `BuildDelta`/full paths. It delegates improve and discover to the
existing search operations. Nominal-roll improve is supported and must retain
existing improve semantics. Imported static evaluation and comparisons are
supported. Imported improve requires a complete exact-owned physical source
and candidate-local roll identity across search and archive admission. An
unresolved source fails closed before search; it does not fall back to nominal
rolls.

EvaluationSession must not become a new evaluator and must not use PoB-style uncontrolled global mutable calculator state.

## 9. CLI and native UI

`gd-app::product` owns the shared constrained-improvement operation. Its request,
physical-source, policy, inspection, operation, and outcome modules have separate
responsibilities. Numerical mechanics remain in the existing semantic crates.

An operation acquires an exclusive application lease. Scope exit releases that
lease on completion, cancellation, returned errors, or panic unwinding. Its
progress monitor also stops before the operation leaves scope.

`ProductOutcome::Completed` owns the front, recommendations, and exportable file.
An empty completed front is valid. `ProductOutcome::Canceled` retains the
verified baseline and diagnostics without an exportable partial front.

The GUI keeps each worker with its original snapshot, request metadata, and
previous selection. Input invalidation cancels the worker and withholds obsolete
completion. The CLI handles cancellation before output writes.

The native workspace follows Character → Allowed changes → Search → Compare.
Character discovery reads CrossOver Steam Cloud saves; source identity, point
ceilings and hypothetical assumptions stay visible. Equipment controls and
change constraints compose existing legality and policy, rather than defining
another game model. Recommendation summaries derive benefits, complete changes,
physical ownership, confidence and unknown cost from accepted product facts.
The item picker owns one typed idle/loading/ready/failed lifecycle and checks
model/build/slot/layer identity before publishing a scan result.

Relative numerical confidence does not cancel on matching labels alone. Reports
retain the uncertainty of both builds unless contribution evidence justifies
exclusion; empty numerical evidence is not capture validation. Evaluator semantic
identity covers reports and numbers, so a trust correction invalidates cached
results even when numerical formulas are unchanged.

CLI commands are presets/views over the same semantic and interaction contracts.

Long term, the user-facing mental model should be smaller than the command count:

```text
load a build
inspect/evaluate it
change/compare it
improve within a policy
discover alternatives
explain why
persist/export
```

CLI cleanup should happen with EvaluationSession rather than creating a second round of aliases over command-local state.

## 10. Survival

Survival remains a decomposed, assumption-visible model rather than a promise to simulate a specific boss perfectly.

Future improvements should prefer named outputs such as:

- damage-type maximum hit;
- sustained TTW;
- burst survival;
- recovery/sustain;
- mitigation contributors;

rather than one unexplained EHP scalar.

Target/scenario assumptions must remain visible.

## 11. Mechanics support

Mechanics work is demand-led.

Priority comes from product reachability and ranking impact, not raw unsupported field count.

A mechanic becomes high priority when it:

- appears in a real/corpus build;
- appears in discovery;
- changes a headline metric;
- blocks trusted ranking;
- or causes a confidence-registration hole.

Obscure unsupported mechanics stay explicit debt until the product encounters them.

## 12. Cache and identity rules

Cached values must include every semantically relevant identity dimension.

A change that alters evaluation semantics requires an explicit evaluator semantic-version disposition.

A change that alters benchmark/search contract requires the corresponding benchmark/search lineage disposition.

A session cache may improve lifetime/reuse but must preserve the same identity guarantees.

## 13. One-way ownership rules

- data/model code does not depend on search;
- evaluator code does not depend on CLI;
- search does not redefine game legality, policy, or mechanics;
- CLI does not own numerical semantics;
- wiki and control-plane files do not affect production behavior;
- session owns state lifetime, not mechanic meaning.

Violating one of these rules requires an explicit architecture decision, not an incidental convenience change.

## 14. Validation philosophy

Use several proof forms because they answer different questions:

- synthetic unit fixtures for exact rule semantics;
- metamorphic/property tests for invariants;
- differential ledger/full-path tests for evaluator consistency;
- bounded enumeration for local-search optimality;
- real builds for product behavior;
- owner captures for game parity;
- multi-seed/full-scale studies for heuristic search behavior.

No single fixture is allowed to stand in for all of them.
