# M27 resource-limited close preflight

## Current behavior

The integration branch has the accepted uniform compatible-action search path,
but it does not contain the approved Family C repair or the study-only runner.
The raw study artifacts exist on an isolated execution tip. Their provisional
`LOCAL-ONLY` label is not accepted.

## Relevant implementation and evidence

- `tools/prototypes/m27_improve_start_sensitivity.rs` is the study-only runner
  from the accepted runner tip.
- `tools/prototypes/m27_prepare_starts.rs` loads and validates study inputs.
- `evidence/m27/family-c-repair/` contains the accepted minimal-repair result.
- `evidence/m27/improve-start-sensitivity-run-20260904/` contains the raw
  execution records.
- `evidence/m27/improve-start-sensitivity-report.md` and `STATE.md` still
  describe the earlier waiting state.

## Exact gap

The raw run reached the full-evaluator cap in 11 cells and the allocator cap in
one cell, although the runner recorded those cells as completed. The executed
A/B inputs were source-derived or repaired `[50,0]` fixtures, not the requested
genuine `[50,50]` real-save inputs. The report therefore cannot support a
topology conclusion.

## Planned changes

- Integrate the accepted Family C repair and generic study runner.
- Retain raw output as superseded evidence.
- Make cap precedence explicit in study classification.
- Use conventional even-cardinality medians.
- Enforce source provenance and fixture class contracts before a study runs.
- Add focused tests for those three rules.
- Update current-state and M27 evidence with a `RESOURCE-LIMITED` decision.

## Impact and non-goals

Impact is `EVIDENCE` and study-only `SEARCH_COVERAGE` diagnostics. Production
evaluator, legality, policy, ranking, and search behavior must not change.
Do not rerun or extend the matrix. Do not reopen controller, discovery,
mechanics, data-drift, or EvaluationSession work.

## Verification

Run focused prototype tests, formatter, normal clippy, fast tests, then the
accepted full integration gates without competing workloads.
