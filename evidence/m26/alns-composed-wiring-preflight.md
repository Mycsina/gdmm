# ALNS composed-repair wiring preflight

## Current behavior

The default ALNS path uses its existing destroy and repair operators. The
previous experimental solver-backed path is opt-in through `SearchConfig`, but
its gear operator calls the strict kernel repair API before the specialized
composition boundary. It therefore cannot exercise requirement or effective
skill transitions.

## Relevant implementation

- `crates/gd-search/src/search.rs`: `SearchConfig`, `run_alns`, and the kernel
  gear repair path.
- `crates/gd-search/src/alns.rs`: ALNS statistics and opt-in repair bounds.
- `crates/gd-search/src/constraint_kernel.rs`: solver-backed base gear and
  `repair_composed` boundary.
- `crates/gd-evaluator/src/cache.rs`: categorized `WorkSnapshot`.

## Evidence and invariants

M26-B proved the requirement and +skill composition boundary, while the prior
ALNS gate stopped at `REPAIR-LIMITED`. The relevant search contracts are
`INV-SRCH-01..05`, `INV-SRCH-07`, `INV-ENG-01`, `INV-ENG-02`, `INV-ENG-04`, and
`INV-EPI-03`.

## Exact gap

The adequacy study needs an opt-in kernel gear operator that frees two to four
policy-mutable slots, uses the composed repair boundary, observes run caps,
and reports distinct candidate, outcome, and work accounting. A selector
control is also needed to compare adaptive ALNS with uniform/round-robin
selection under identical repairs and limits.

## Planned files

- `crates/gd-search/src/search.rs`
- `crates/gd-search/src/alns.rs`
- focused search tests and study evidence only as needed

## Impact

`EVIDENCE`, `SEARCH_PERF`, and opt-in `SEARCH_COVERAGE`. No default search,
evaluator, ranking, kernel domain, or persistence semantics change.

## Tests

Focused actual ALNS-loop tests will cover composed requirement, +skill, pair,
package, fail-closed and no-fallback behavior, selector parity, work
reconciliation, and default identity.

## Non-goals and stop conditions

No long experiment, ALNS tuning, macro-search, components/augments in HiGHS,
or changes to the default path. Stop after the bounded harness and focused
tests are complete.
