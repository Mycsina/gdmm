# Project document map

This is the active map for project and agent documents. It keeps current code
facts, task requirements, test commands, and historical evidence separate.

## Read first

- [Current search architecture](current-search-architecture.md) records the
  implementation at the audited checkout. It records search modes, evaluator
  boundaries, cache identity, confidence metadata, and policy state.
- [System architecture](../SYSTEM.md) records the stable semantic,
  feasibility, evaluator, and search-controller boundaries.
- [Invariants](INVARIANTS.md) records cross-cutting build and search rules.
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
- The current checkpoint handoff is
  [post-gear validation](../evidence/m23/post-gear-validation-report.md).
  The current discovery output is
  [the v5 funnel](../evidence/m23/discovery-v5/funnel.md); the sibling
  `evidence/m23/discovery/` tree is preserved v4-era evidence.
- [User guide](user-guide.md) documents player-facing commands and workflows.
- [Capture protocol](capture-protocol.md) and [mechanics matrix](mechanics-matrix.md)
  define live-game evidence workflows.

## Document status

- `ROADMAP.md` is the current short roadmap and checkpoint map. The active
  specifications are the M23 task briefs.
- `STATE.md` is the current checkpoint and decision state.
- `tasks/README.md` is the active task map and verification protocol. The M23
  task briefs contain the detailed work orders.
- [M21 historical report](../evidence/m21-final-report.md) records an older
  checkpoint. Its branch and test counts are not current checkout facts.
- `SYSTEM.md` records stable architecture boundaries. Checkout-specific search
  details remain in [Current search architecture](current-search-architecture.md).

Wave 5 adds optional typed frontier projections over the fixed archive point.
Improve uses practical DPS by default and keeps old archive JSON readable.

The current checkout contains the completed P0-D, P0-D2, P0-E, B1, B2, and B3
work, plus the Wave 3 C1, C2, and C3 search improvements and Wave 4 execution
profiles. See the matching
reports in [M23 evidence](../evidence/m23/) for exact commits, tests, and
known limits. Do not use old checkpoint numbers or test counts as current
facts.

Wave 4 adds one typed `ExecutionProfile` value to the existing rotation
scheduler. The CLI accepts the eight named profiles on `build`, `explain`,
`improve`, and `search`. Rotation output includes a target-by-execution matrix
with text and JSON rows. The matrix does not change the eight `ArchivePoint`
dimensions.

C3 stores the same actionable delta in text, save metadata, and improvement
archives. A saved candidate has a runnable `gdmm explain <saved-path>` command.
An unsaved candidate shows its stable hash and tells the user to save it first.
