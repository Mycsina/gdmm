# M29 specialized workflow acceptance

## Scope

This slice covers workflow commands whose operation-specific ownership must
remain visible while their build evaluation uses the shared session contract.
The acceptance is semantic. It does not measure or claim a performance gain.

## Synthetic parity evidence

`gearswap::tests::selected_swap_delta_matches_independent_session_comparison`
uses the in-memory item model and an exact physical inventory envelope. It
checks the selected alternative against an independently constructed
`EvaluationSession` comparison, including:

- baseline DPS;
- candidate DPS delta;
- repair tier;
- imported-roll mode and candidate-local roll reconstruction;
- owned candidate identity, source, and every stored seed/record field;
- the complete structured alternative and top-level `gdmm-gear-swap` report
  schema.

The existing session fixture suite separately compares static and complete
custom-rotation results with standalone evaluator results, and checks imported
candidate-local rolls through a named comparison. No live or mutable game data
is required for these checks.

The explain path performs the same nominal session baseline evaluation for
static and complete custom rotation contexts, then compares it to the existing
ablation baseline with `first_disagreement`. Its ablation candidate pools,
honesty checks, and report remain operation-owned. Session assumptions,
including the actual result confidence/approximation report, are rendered
through the shared presentation helper. Imported-roll specs remain accepted
inputs, but explain explicitly reports the pre-M29 nominal ablation contract;
it does not silently claim imported-roll ablation support.

`why` likewise preserves its pre-M29 nominal provenance behavior even when a
spec carries roll metadata. Its session assumptions name that nominal mode
before the specialized ledger source query runs.

## Intentional exclusions

- `why` is a stat/provenance diagnostic. It reuses session construction for
  the parsed build, target, roll identity, provenance, and baseline assumptions
  before invoking its specialized source query. It has no typed mutation or
  front/archive ownership, so it does not become a session operation.
- `optimize` is a specialized addon search. The session owns its parsed build,
  target/roll context, assumptions, and baseline; a forked evaluator is passed
  to the operation-owned `SearchEngine`. Candidate mutation, imported-roll
  behavior, front, and archive ownership remain operation-specific; it is not
  rewritten as nominal session improve.
- `search` and `discover` create builds or skeletons from scratch. Their
  candidate pools, stage budgets, search state, and archives remain owned by
  their operations.
- `respec` constructs devotion paths as a diagnostic operation and has no
  evaluated current build.
- `ledger`, `compare-capture`, and related ledger/capture commands are pure
  evidence diagnostics. They own source attribution, capture reconciliation,
  and experiment output rather than a mutable user-build workflow, so they
  remain outside `EvaluationSession`.
- `front` renders a stored archive; `import-save`, `inventory-build`, resolve,
  map-tags, tooltip, dev, and study inspect data or run maintenance/evidence
  harnesses. None should instantiate a second user workflow session.

These exclusions are architectural dispositions, not deferred performance
work. If one later becomes a build-workflow command, it needs its own parity
proof before promotion to the session contract.
