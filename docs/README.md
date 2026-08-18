# Project document map

This is the active map for project and agent documents. It keeps current code
facts, task requirements, test commands, and historical evidence separate.

## Read first

- [Current search architecture](current-search-architecture.md) is the source
  of truth for the implementation at the audited checkout. It records the
  search modes, evaluator boundaries, cache identity, confidence metadata, and
  the current B1/B2/B3 policy state.
- [TESTING](../TESTING.md) is the source for test commands, nextest profiles,
  category filters, and checkout-specific count rules.
- [M23 task](../tasks/m23.md) is the active product mission and operating
  protocol.
- [M23 Wave 2](../tasks/m23-wave2.md) records the completed B2/B3 acceptance
  contract and the Wave 2 branch gate.
- [Optimizer progress](../OPTIMIZER_PROGRESS.md) is the append-only semantic
  change log. Its numbers are historical evidence, not current architecture.

## Evidence

- [M23 evidence](../evidence/m23/) contains milestone reports and owner-data
  evidence. Treat each report as fixed evidence for its named commit and data
  fingerprint.
- [User guide](user-guide.md) documents player-facing commands and workflows.
- [Capture protocol](capture-protocol.md) and [mechanics matrix](mechanics-matrix.md)
  define live-game evidence workflows.

## Document status

- `ROADMAP.md` is the current short roadmap and checkpoint map. The active
  specifications are the M23 task briefs.
- `tasks/README.md` is the active task map and verification protocol. The M23
  task briefs contain the detailed work orders.
- [M21 historical report](../evidence/m21-final-report.md) records an older
  checkpoint. Its branch and test counts are not current checkout facts.
- `SYSTEM.md` was removed because it duplicated older architecture and
  evaluator claims. Current system facts now live in
  [Current search architecture](current-search-architecture.md).

At checkpoint `23bb60b`, B1 BuildPolicy representation, P0-E2 legality checks,
B2 universal policy enforcement, and B3 baseline-relative budgets are complete.
The Wave 2 implementation and branch gate are complete. See the
[B3 evidence](../evidence/m23/b3-change-budgets.md) for the budget contract and
gate results.

Wave 3 C1 is the next planned task. It has not started. The owner must decide
when to start it.
