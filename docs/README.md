# Project document map

These documents describe the current gdmm contracts. Historical iteration
reports and raw study outputs are removable after their accepted facts are
represented here and in current fixtures.

## Read first

- [Current state](../STATE.md) records the product route, data identity,
  confidence admission, evidence limits, and next work.
- [Roadmap](../ROADMAP.md) records current priorities and explicit non-goals.
- [System architecture](../SYSTEM.md) records stable semantic, feasibility,
  evaluator, interaction, and search ownership boundaries.
- [Invariants](INVARIANTS.md) records cross-cutting build and search rules.
- [Epistemic protocol](EPISTEMIC_PROTOCOL.md) records append-accretive evidence
  and supersession rules.
- [Testing](../TESTING.md) records accepted test commands and profile rules.
- [Current search architecture](current-search-architecture.md) records current
  search modes, evaluator boundaries, cache identity, confidence metadata, and
  policy state.

## Operational guidance

The production boundary is:

```text
DataSnapshot -> typed GameModel -> Build -> legality -> BuildPolicy
  -> EvaluationContext -> EvaluationResult -> confidence -> archive
```

Search strategies may use private intermediate state, but evaluator and archive
boundaries consume ordinary complete builds. CLI and session layers compose the
semantic boundary; they do not create alternate evaluators.

Confidence reports are persisted with discover archive entries and checkpoint
identity. Absolute `unsupported` entries are rejected before pooled replay;
approximate entries remain visible and eligible. Current M32 evidence covers
11 retained finalists under the configured target and records the historical
M27 target as separate, non-replayed source context.

## Evidence disposition

Owner tooltip, roll, and exact three-state live-sheet captures remain absent.
`IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`. Preserve unknowns as
unknowns and add new evidence with explicit supersession when a claim changes.
