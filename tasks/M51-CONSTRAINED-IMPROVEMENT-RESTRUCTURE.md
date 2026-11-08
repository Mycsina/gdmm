# M51 — explicit Grim Dawn improvement workflow

Status: ACTIVE (2026-11-08). The shared workflow is implemented on local main.
The full release gate remains unaccepted: 1,272 passed, 3 failed, 2 skipped.
See `evidence/m51/verification.md` for the identity and feasibility findings.

## Purpose and scope

The product supports Grim Dawn. Its primary workflow finds build improvements
under explicit user constraints. The owner requested three Luna 6 High audits:
behavioral tests, implicit state machines, and assumptions without confirmation.

The first implementation makes the shared improvement boundary explicit.
Completed operations own an exportable front. Canceled operations retain their
verified baseline and diagnostics, without exportable partial recommendations.
The GUI carries each running operation with its input snapshot and request metadata.

This task does not introduce an abstraction for other games. Existing discovery
and diagnostic tools remain available. Their removal needs a separate decision.

## Implementation preflight

- Current behavior: `ProductImproveResult` stores a status beside optional file
  data and independent front/recommendation fields. Three cancellation paths
  construct the same baseline-only result. Consumers check these fields separately.
- Relevant modules: `gd-app::product`, CLI tradeoff improvement, and GUI operation
  completion. `Application` uses a shared busy flag with manual release.
- Affected invariants: INV-INT-01, INV-INT-02, INV-INT-03, INV-INT-04,
  INV-INT-05, INV-SRCH-01, INV-EPI-03, INV-ENG-03.
- Evidence: current source, M49 owned cancellation acceptance, and three
  independent Luna 6 High audits reviewed by the integration owner.
- Exact gap: the type permits completed results without files and canceled
  results with recommendations. A panic can leave operation ownership reserved.
  The GUI stores a running operation, metadata, and snapshot independently.
- Planned files: `crates/gd-app/src/product.rs`, its responsibility modules,
  `crates/gd-app/src/lib.rs`, CLI and GUI improvement consumers, and task evidence.
  `SYSTEM.md`, `README.md`, and `ROADMAP.md` record the owner-defined product scope.
  The stale GDIA exporter fixture receives physical-copy behavior checks in
  `scripts/test-gdia-export.py`. `TESTING.md` includes both Python adapter checks.
- Impact classes: INTERACTION, EVIDENCE. Canonical game models and file formats
  retain their existing meanings.
- Required proof: completed empty and nonempty fronts remain exportable.
  Cancellation withholds partial results. Completion, cancellation, errors, and
  unwind release operation ownership. Existing policy and identity checks pass.
- Non-goals: formula changes, confidence upgrades, guessed quest rewards or
  activation rules, strategy replacement, save writes, game launches, and benchmarks.
- Stop conditions: a refactor needs a numerical, legality, policy, ranking,
  search-coverage, or serialized-format change. Such work requires a new preflight.

## Responsibility boundaries

The application layer resolves source inputs, compiles the allowed changes,
executes the bounded search, and exposes its outcome. Its modules separate
requests, physical sources, operation ownership, result types, policy composition,
and build inspection. Game formulas remain in the existing semantic crates.

Tests prove user constraints, mathematical rules, identity conservation, and
operation behavior. Strategy names and enum inequality are not acceptance oracles.

Assumption findings require explicit disposition. The audit does not authorize
inventing game behavior. Root review corrected two initial audit claims:
archives already persist most DPS-target inputs and candidate ownership mode.
Pack geometry remains absent from the inspected target serialization.

## Verification and handoff

Focused application and consumer gates run serially. The accepted workspace gate
runs at integration. Every result records its actual source and selected tests.
Evaluator identity remains v14 unless an independently authorized semantic change
requires a new version. No benchmark improvement or live-game accuracy is claimed.

The final evidence records each audit finding, its disposition, changed files,
actual gates, and remaining game-rule or owner-evidence dependencies.
