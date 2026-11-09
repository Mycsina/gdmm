# gdmm cross-cutting invariants

Invariant IDs are stable references for tasks, tests, evidence, and reviews.

A task brief should name the invariants it can affect.

## Semantic invariants

### INV-SEM-01 — One mechanic meaning

There is one canonical semantic interpretation of each supported mechanic.

CLI, static evaluation, rotation, search scoring, ledger, explainability, and survival may consume different projections, but may not independently reinterpret the same field/mechanic without an explicit rule split.

### INV-SEM-02 — Build is target-independent

A Build does not contain target-specific or execution-specific derived values.

### INV-SEM-03 — Legality and policy are different

Game legality defines the modeled legal build universe.

BuildPolicy defines the user-permitted subset.

Errors, telemetry, and tests keep them separate.

### INV-SEM-04 — No fitted truth

No unexplained multiplier/residual constant may be introduced solely to match an owner capture.

### INV-SEM-05 — Owner evidence is never inferred

Missing live observations remain missing.

## Evaluation invariants

### INV-EVAL-01 — Identical identity means identical evaluation

For fixed:

- Build;
- EvaluationContext;
- roll/imported identity;
- game-data fingerprint;
- evaluator semantic version;

evaluation is deterministic within declared numerical tolerances.

### INV-EVAL-02 — Ledger/full-path honesty

When a ledger/explanation claims a numerical contribution, recomposition or full re-evaluation must agree within the documented tolerance.

### INV-EVAL-03 — Incremental/full equivalence

Any BuildDelta/incremental path must equal full recomputation for the same resulting Build and EvaluationContext.

### INV-EVAL-04 — Unsupported headline mechanics fail closed

If an unsupported mechanic can materially affect a headline result, the trusted result cannot silently remain fully supported.

### INV-EVAL-05 — Confidence registration is part of correctness

A missing confidence component that permits mis-ranking is a semantic bug even when the numerical model intentionally omits the mechanic.

## Search invariants

### INV-SRCH-01 — Search cannot bypass semantics

Every accepted result passes centralized game legality, policy, constraints, confidence rules, and result admission.

### INV-SRCH-02 — Strategy replaceability

Initializer, ALNS, macro search, exact local solvers, and future strategies are implementation strategies behind the search contract.

No semantic layer depends on ALNS-specific state.

### INV-SRCH-03 — Initialization is independently measurable

Initialization has its own success/failure trace and budget accounting.

A run that never enters adaptive search must be reported as initialization failure/starvation, not generic “search found nothing.”

### INV-SRCH-04 — Local exactness claims stay local

An exact skill, attribute, devotion-region, or one-slot gear result does not imply global full-build optimality.

### INV-SRCH-05 — Full-scale language is best-known

Without exhaustive proof, full-scale claims include budget, seeds, relevant fingerprints, and say “best known”, not “optimal”.

### INV-SRCH-06 — Heuristic pruning needs a reference path

Any future heuristic candidate culling must retain a full/reference mode until known-optimum and real-build parity justify removing it.

### INV-SRCH-07 — Invalid-state internals do not leak

A strategy may use partial/invalid private states internally, but the evaluator/archive boundary consumes complete Builds and centralized validation remains authoritative.

### INV-SRCH-08 — Constraint kernel is feasibility-only

The constraint kernel may solve explicit structural and resource feasibility or
restricted repair. It must not encode DPS, rotation, survival quality,
conversion quality, or Pareto ranking. Its backend is replaceable and its
assignment is never authoritative over central game validation or policy.

### INV-SRCH-09 — Solver assignments cross the canonical boundary

Every kernel assignment is translated to an ordinary complete canonical Build
before validator, policy, requirements, constraint-report, evaluator, or
archive use. Infeasible, limit, and backend errors fail closed with typed
status and telemetry.

### INV-SRCH-10 — Composable repair stages own named constraints

An intermediate repair stage owns only its named constraints. A deferred
constraint requires a named downstream stage that the request authorizes and
the compiled policy permits. The final repair boundary always runs complete
canonical validation, policy, requirements, constraint-report, and set-parity
gates. An invalid intermediate build cannot reach evaluation or archive use.

## Interaction/session invariants

### INV-INT-01 — Session owns lifetime, not semantics

`EvaluationRuntime` owns one loaded model/evaluator identity and its existing
identity-keyed caches. `EvaluationSession` owns workflow lifetime: baseline and
current builds, policy/context, typed revisions/invalidation, comparisons, and
presentation state. A session may retain operation results, but improve/discover
operations own front/archive state and admission semantics.

The session may not introduce alternative mechanic formulas. It delegates
evaluation, `BuildDelta`, improve, and discover to the existing operations.

### INV-INT-04 — Runtime/session boundary is explicit

Runtime reuse is safe only for the same loaded data and evaluator identity.
Session cache reuse is safe only for matching build, context, roll, data, and
evaluator-version identities. Typed mutation and context changes invalidate
affected domains; no hidden mutable global evaluator state is permitted.

### INV-INT-05 — Imported improve requires exact owned provenance

Imported static evaluation and named comparison remain supported. Imported
improve is supported when a complete exact-owned physical source resolves and
candidate-local provenance and roll identity remain intact through search,
evaluation, and archive. Without exact-owned provenance, Imported improve
fails closed before search and does not fall back to nominal rolls.

### INV-INT-02 — CLI is a preset/view

Commands compose shared Build/Evaluation/Comparison/Search operations rather than implementing separate product semantics.

### INV-INT-03 — Assumptions remain visible

Target, execution, survival, and approximation assumptions survive into output/persistence sufficiently to reproduce a comparison.

## Evidence/provenance invariants

### INV-EPI-01 — Knowledge retains applicability

Important empirical knowledge belongs in the existing GD wiki at
`../../knowledge/`. Preserve its identity, method, and limits when consolidating
reports. Date corrected claims and explain supersession. The owner's
2026-11-08 evidence-file removal instruction supersedes artifact retention;
it does not permit invented observations or removal of uncertainty labels.

### INV-EPI-02 — Claims identify applicability

Benchmark/capture claims state enough identity to know which code/data/semantic state they apply to.

### INV-EPI-03 — Fact, inference, and decision are distinct

Evidence reports distinguish:

- observation/measurement;
- derived result;
- architectural inference;
- owner/product decision.

### INV-EPI-04 — Current indexes resolve supersession

An agent should be able to discover the current accepted claim without reading every historical report.

## Engineering/resource invariants

### INV-ENG-01 — One global compute budget

Do not run long search, full test gates, and heavy compilation concurrently when they contend for the same machine.

### INV-ENG-02 — Deterministic semantics before wall-clock performance

Where possible, use evaluation counts or deterministic fixtures for algorithmic correctness and separate wall-clock measurements for latency/performance.

### INV-ENG-06 — Raw work categories remain distinct

WorkMeter records categorized validation checks, allocator probes, evaluator
requests, rotations, folds, scores, and relevant cache hits separately. It
must not collapse them into an invented weighted unit or be confused with
wall-clock time.

### INV-ENG-03 — Smallest sufficient gate

Use focused tests during task work; full accepted gates at checkpoint/integration boundaries.

### INV-ENG-04 — No benchmark-specific production behavior

A benchmark may configure public/diagnostic knobs but production code must not branch on benchmark identity to create artificial success.

### INV-ENG-05 — Scope expansion is explicit

If implementation requires an undeclared semantic impact class, stop and amend the task instead of silently broadening it.
