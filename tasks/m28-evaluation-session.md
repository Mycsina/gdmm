# M28 — EvaluationSession foundation

Status: PLANNED

## Why now

M27 closed the discover portfolio study as `PORTFOLIO-SUFFICIENT`. The
improve start study is `RESOURCE-LIMITED` because it used incorrect A/B inputs
and reached work caps. The next product architecture is therefore the
semantic EvaluationSession foundation.

Action costs range from fractions of a second to about one minute. The first
M28 measurement must describe repeated work. It must not force a performance
design.

## Decision/question

Can one persistent session retain build and context state, apply typed
mutations, invalidate affected data, and preserve the existing evaluation,
improve, and discover semantics?

## Preflight

### Current behavior

- Standalone commands load a build and context, then call the existing
  evaluator, `BuildDelta` path, comparison, improve, or discover operation.
- `Build` is target-independent. Target and execution profiles belong to the
  evaluation context.
- `BuildDelta` provides incremental evaluation and has differential tests
  against full evaluation.
- `BuildPolicy`, validation, confidence, ledger, and archive boundaries are
  already shared by the product operations.
- WorkMeter already records categorized work snapshots in evaluator and search
  paths.

### Relevant types and modules

- `Build`, `BuildPolicy`, `EvaluationContext`, and `EvaluationResult` in the
  semantic model and evaluator crates.
- `BuildDelta` and full evaluator entry points in `gd-evaluator`.
- Target and execution profiles in `gd-model`.
- Improve, discover, repair, and archive operations in `gd-search`.
- WorkMeter and `WorkSnapshot` in `gd-evaluator` and search telemetry.

### Invariants affected

`INV-SEM-01`, `INV-SEM-02`, `INV-SEM-03`, `INV-EVAL-01`, `INV-EVAL-02`,
`INV-EVAL-03`, `INV-SRCH-01`, `INV-SRCH-02`, `INV-INT-01`, `INV-INT-02`,
`INV-INT-03`, `INV-EPI-01`, `INV-EPI-02`, `INV-EPI-03`, `INV-EPI-04`,
`INV-ENG-01`, `INV-ENG-02`, `INV-ENG-03`, `INV-ENG-05`, and `INV-ENG-06`.

### Evidence inputs

- `evidence/m27/m27-search-topology-checkpoint.md`.
- `evidence/m27/improve-start-sensitivity-correction.md`.
- `evidence/m27/resource-limited-close-preflight.md`.
- `evidence/m26/alns-controller-final.md` for action-cost scale.
- `SYSTEM.md`, especially the EvaluationSession and cache identity sections.
- `docs/INVARIANTS.md`, especially evaluation, interaction, evidence, and
  raw-work rules.
- `docs/EPISTEMIC_PROTOCOL.md`.

### Exact gap

The repository has the semantic parts of a session but no persistent
interaction boundary. `STATE.md` and `ROADMAP.md` also contain stale future
ALNS-gate wording and do not state the accepted M27-to-M28 order.

### Planned files

- Session implementation files selected by the implementation preflight.
- Focused tests for semantic identity and typed invalidation.
- `STATE.md`, `ROADMAP.md`, and this task brief for the control-plane contract.

### Semantic impact class

The implementation declares `INTERACTION`, `EVALUATION`, `PERSISTENCE`,
`EVIDENCE`, and `SEARCH_PERF` for telemetry only. Session caches must not
change evaluator numbers, legal or policy-feasible builds, ranking, search
coverage, or persisted identity without a separate decision.

### Tests and measurements required

- Session evaluation equals standalone evaluation for the same build and
  context.
- Session mutation and recompute equals ordinary `BuildDelta` and full
  recomputation.
- Session improve equals existing improve semantics.
- Session target or execution profile changes equal existing command
  semantics.
- Typed invalidation prevents stale results and preserves unaffected reuse.
- One completed LNS action reports these raw work categories separately:
  kernel solve, attribute repair, skill repair, addon repair, full evaluator,
  fast evaluator, duplicate/cache-served work, and archive.
- Report counts and cache hits. Do not combine categories into a weighted
  performance score.

### Explicit non-goals

- Do not make M28 a performance project.
- Do not add evaluator formulas or alternate semantic paths.
- Do not change improve scheduling or claim global improve adequacy.
- Do not implement macro or hierarchical improve.
- Do not implement discover productionization in this task.
- Do not repin game data or change semantic fixtures.
- Do not claim that session persistence reduces work before measurement.

### Stop conditions

- Stop if the implementation needs a new impact class.
- Stop if identical inputs produce different evaluation results.
- Stop if invalidation cannot prove cache identity and context visibility.
- Stop if a cache requires hidden mutable global evaluator state.
- Stop if the requested improve evidence still requires genuine starts or a
  larger work budget; record that as `IMPROVE-TOPOLOGY-001` evidence debt.
- Stop performance work when telemetry answers which repeated work is present.

## Scope

Implement the persistent semantic session around existing Build, policy,
context, evaluator, comparison, improve, and discover operations. Add typed
mutation and invalidation boundaries. Add named comparison support. Add the
minimum WorkMeter attribution needed to identify repeated work in one completed
LNS action.

## Acceptance

The initial acceptance is semantic identity:

```text
session evaluation == existing standalone evaluation
session mutation + recompute == ordinary BuildDelta/full recomputation
session improve (supported nominal-roll operation) == existing improve semantics
session target/profile change == existing command semantics
```

Persistence is accepted only when it preserves those identities. Any work
reduction is a later measured result, not an architecture gate.

Imported-roll improve is a typed deferred operation in M28. The session
returns `UnsupportedOperation` for it because correct candidate-local scoring
requires a future shared search/evaluator identity change. Imported static
evaluation and named comparisons remain supported; this acceptance does not
imply imported improve support.

## Improve evidence debt

`IMPROVE-TOPOLOGY-001` is `OPEN / RESOURCE-LIMITED`.

It needs correct genuine A/B inputs and a sufficient realistic work budget.
Revisit it when the session and cost profile stabilize, or when the owner
wants stronger global-improve evidence.

## Gates

Run focused session, differential evaluator, invalidation, comparison, and
telemetry tests first. Run the full accepted project gate at integration or
checkpoint boundaries.

## Evidence output

Record observation, interpretation, decision, and remaining unknowns in an
M28 evidence report. Preserve M27 raw artifacts. Mark superseded conclusions
without rewriting their source files.

## Handoff

- SHA
- impact classes
- invariants
- changed files
- identity tests and telemetry counts
- semantic and fingerprint disposition
- evidence supersession notes
- limitations
- `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`
