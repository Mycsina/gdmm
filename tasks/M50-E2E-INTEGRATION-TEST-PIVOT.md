# M50 — real E2E and integration test pivot

Status: PREFLIGHT; inventory only, implementation batches await root review.

The owner authorized cutting down unit tests and prioritizing E2E and
integration tests without mocks. This supersedes the earlier unit-heavy gate
strategy. Test counts are not quality or correctness scores.

## Scope

Inventory actual boundaries, data sources, and independent oracles. Propose
small deletion batches and concrete CLI/public-workflow replacements using
the installed game data and copied real saves. Do not merely relocate unit
tests into integration-test folders or introduce a test framework.

Keep original saves read-only. Require the installed database in real-data
gates; missing data must not silently turn a required check into success.
Distinguish import/provenance/legality/lock integrity from independently
verified combat numbers. Successful execution alone does not prove damage.

The active M49 implementation tree is not a test-pruning target until its
search changes are integrated. Shared files and expensive gates are serialized.
Preserve owner files and current evidence. No production semantic change,
evaluator identity change, or mock backend is authorized by this test pivot.

## Required handoff

Report test inventory by actual behavior and oracle, deletion batches, real
E2E/integration commands and evidence inputs, lost or replaced proof, remaining
mechanics without an independent oracle, and the smallest final gate. Root
reviews exact batches before edits and interprets the evidence.
