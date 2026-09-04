# M27 improve start-sensitivity runner preflight

## Current behavior

The repository contains the accepted uniform compatible-action LNS path and a
study-only discovery portfolio harness. It does not contain a runner for the
three accepted real Grenado starts. The existing M27 improve report therefore
remains waiting and must not be treated as a completed search result.

## Relevant implementation

- `crates/gd-search/src/search.rs` owns `SearchConfig`, initial-build
  preservation, compatible repair, archive output, and categorized work.
- `crates/gd-search/src/alns.rs` owns `SearchMode::Alns`, joint action
  configuration, and the uniform selector.
- `tools/prototypes/discover_portfolio_starts.rs` contains reusable study
  setup, practical primary evaluation, archive replay, and telemetry
  serialization patterns.
- `tools/prototypes/m27_prepare_starts.rs` and
  `evidence/m27/real-starts/manifest.json` identify the two feasible source
  starts and the repaired Family C input.

## Evidence inputs

- `evidence/m27/real-starts/manifest.json`
- `evidence/m27/real-starts/{survivalist,high-dps,tanky-dps}.json`
- `evidence/m27/family-c-repair/report.md`
- `evidence/m27/family-c-repair/family-c-repaired.json`
- `evidence/m27/improve-start-sensitivity-report.md`

Family C is used only with repaired hash `718b6f8f757a7325` and the label
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`. Its source save/spec identity
and repair delta remain separate fields in the study output.

## Exact gap

The planned study needs exactly 12 unique cells: three named starts and seeds
17, 29, 41, and 73. It must use the same current data, target, execution,
policy, domains, constraints, uniform compatible actions, and product limits.
Partial output must fail closed and be written separately.

## Planned changes

- Add one study-only binary, `m27-improve-start-sensitivity`.
- Load the committed ordinary start specs and verify their identities and
  gates.
- Run no cells unless explicitly requested by the study command.
- Record per-cell search, work, distance, and family-movement metrics.
- Encode the predeclared `RESOURCE-LIMITED`, `BROAD-ENOUGH`, `LOCAL-ONLY`, and
  `AMBIGUOUS` checks as report logic only.
- Add unit tests for exact-cell validation and decision precedence.

## Impact and non-goals

Impact is `EVIDENCE` with bounded `SEARCH_COVERAGE` diagnostics. No evaluator,
legality, policy, ranking, persistence, or production search behavior changes.
This task does not add controllers, alter ALNS, modify discovery, refresh game
data, or implement EvaluationSession.

## Verification

Run formatter/check for the prototype binary and its focused unit tests. The
12-cell matrix is not run in this implementation task.
