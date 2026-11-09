# M51 — explicit Grim Dawn improvement workflow

Status: COMPLETE (2026-11-09). The shared workflow and owner-directed cleanup
are implemented. The business-only release gate passed all 656 Rust tests;
three Python checks also pass. Earlier gate results describe their recorded
source and test scope, not the current suite.
See [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08) for the identity and feasibility findings.

## Purpose and scope

The product supports Grim Dawn. Its primary workflow finds build improvements
under explicit user constraints. The owner requested three Luna 6 High audits:
behavioral tests, implicit state machines, and assumptions without confirmation.

### Owner-directed cleanup (2026-11-08)

The owner subsequently requested removal of every non-business test and the
entire evidence-file collection. Important information belongs only in the
existing GD wiki at `../../knowledge/`. This instruction supersedes this task's
earlier requirement to retain internal integrity checks and evidence artifacts.
Haiku could not run because its CLI lacked login. The owner selected Luna as
the replacement; Luna completed the wiki consolidation and evidence deletion.

- Current behavior: the suite mixes game/constraint rules with protocol,
  persistence, cache, orchestration, and representation checks. The wiki coexists
  with 487 repository evidence files and has stale current-state headings.
- Relevant modules: tests across all eleven crates, Python adapter checks,
  current documentation indexes, and the existing GD wiki chapters.
- Invariants: INV-ENG-03 and INV-EPI-01 through INV-EPI-04. Evidence-file retention
  yields to the owner's explicit wiki-consolidation instruction. Applicability
  and the distinction between observation, inference, and decision still apply.
- Inputs: current source, the three audit returns, existing wiki, and existing
  reports. Previously documented limits must not be called newly unknown rules.
- Gap: technical tests exceed the requested scope; important knowledge is split
  across redundant files, with unresolved questions mixed with historical claims.
- Planned changes: remove technical test cases and unused test helpers; update
  `TESTING.md`; curate knowledge into existing wiki topics; remove all evidence
  files; redirect current indexes and any retained fixture dependencies.
- Impact: EVIDENCE only. No evaluation, legality, policy, ranking, search coverage,
  persisted format, evaluator identity, or benchmark identity change is intended.
- Verification: compile retained tests, run business gates, formatting and lint,
  and check removed-path dependencies. Record exact results in the existing wiki.
- Non-goals: new game research, mechanical fixes, data/capture repins, game or
  save mutation, and replacement of the wiki with a new report/archive folder.
- Stop conditions: unavailable requested agent, knowledge that cannot yet be
  preserved accurately, or a necessary production semantic change. Resolve the
  specific dependency without blocking independent test classification work.

The first implementation makes the shared improvement boundary explicit.
Completed operations own an exportable front. Canceled operations retain their
verified baseline and diagnostics, without exportable partial recommendations.
The GUI carries each running operation with its input snapshot and request metadata.

This task does not introduce an abstraction for other games. Existing discovery
and diagnostic tools remain available. Their removal needs a separate decision.

## Implementation preflight (recorded before module extraction)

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

Retained tests prove user constraints, mathematical rules, physical ownership,
legality, ranking, and admission. Internal lifecycle, dispatch, persistence, and
representation checks were removed under the owner's later scope instruction.

Assumption findings require explicit disposition. The audit does not authorize
inventing game behavior. Root review corrected two initial audit claims:
archives already persist most DPS-target inputs and candidate ownership mode.
Pack geometry remains absent from the inspected target serialization.

## Verification and handoff

Focused application and consumer gates run serially. The accepted workspace gate
runs at integration. Every result records its actual source and selected tests.
Evaluator identity remains v14 unless an independently authorized semantic change
requires a new version. No benchmark improvement or live-game accuracy is claimed.

The existing GD wiki records findings, dispositions, actual gates, and remaining
game-rule or owner dependencies. No replacement evidence archive exists.

## Cleanup handoff

- Recorded gate source: `5b03ed2` plus the pre-existing owner ledger patch and
  cleanup. The reviewed ledger patch is integrated separately as `45f4af4`;
  the owner authorized integrating this cleanup checkpoint on 2026-11-09.
- Impact: EVIDENCE. No evaluation numbers, legality/policy universe, ranking,
  reachable search coverage, persistence schema, or benchmark identity changed.
  Evaluator identity remains v14. No fixture was repinned.
- Source inventory: 1,279 to 656 Rust tests; 16 to three Python tests. Mixed
  cases lost technical assertions and unused test helpers were removed.
- Storage: all 487 evidence files removed after curation into the existing GD
  wiki. Current indexes and task citations resolve to wiki topics.
- Gates: 656/656 release tests, zero skips; Python 2+1; format and diff checks;
  Clippy with warnings; workspace documentation checks with zero examples.
- Limits: the reduced suite does not establish external-format compatibility or
  new live-game accuracy. Progression, activation, confidence cancellation, pet
  semantics, and remaining GUI lifecycle work are indexed in the wiki.
- Recommendation: MERGE the cleanup independently of unresolved semantic work.
