# M27 search-topology integration preflight

Status: **ready for one integration pass**.

## Current behavior

Constrained `improve` starts from a feasible incumbent and uses compatible
joint-action LNS with uniform scheduling. `discover` remains a separate raw
search route. It does not depend on controller experiments.

The M27 improve study did not run LNS. The current real-save corpus contains
two accepted feasible starts for the fixed Grenado problem. It does not contain
the required third genuine fixed-mastery start. Family C has a Pierce value of
77 against the required floor of 80.

The M27 discover study completed its configured matrix. It produced 30/30
feasible distinct starts and 60/60 matrix cells. It improved 54 cells. The
pooled archive retained 11 members from 57 entries after normal Pareto
domination. The corrected decision is `PORTFOLIO-SUFFICIENT` at the tested
objective and archive level. Bloody Pox has a specific harness defect and a
local-search failure signal. It is not evidence of a missing family.

The installed game is build `24825149`. Historical live-data fixtures remain
pinned to older builds. No fixture refresh is part of this pass.

## Relevant modules and types

- `gd-search::Archive` and its authoritative insertion predicate.
- `tools/prototypes/discover_portfolio_starts.rs`, the study-only discover
  start and matrix runner.
- `tools/prototypes/m27_prepare_starts.rs`, the study-only improve start
  materializer.
- `STATE.md`, `ROADMAP.md`, `OPTIMIZER_PROGRESS.md`, and
  `RESEARCH_BACKLOG.md`.

## Invariants

This pass affects evidence and bounded search-coverage diagnostics only. It
must preserve `INV-SEM-01`, `INV-SEM-02`, `INV-SEM-03`, `INV-EVAL-01`,
`INV-SRCH-01`, `INV-SRCH-02`, `INV-SRCH-03`, `INV-SRCH-05`, `INV-SRCH-07`,
`INV-SRCH-08`, `INV-SRCH-09`, `INV-SRCH-10`, `INV-INT-03`, `INV-EPI-01` through
`INV-EPI-04`, and `INV-ENG-01` through `INV-ENG-06`.

## Evidence inputs

- M27 discover raw starts, matrix, provenance, and corrected report.
- M27 Bloody Pox diagnostic addendum.
- M27 improve source audit, blocked report, and retained start artifacts.
- M26-D data-drift preflight.
- Existing M26-C controller evidence and current code.

## Exact gap

The improve topology question remains unanswered because there are fewer than
three materially different feasible real starts under one shared problem.
EvaluationSession remains blocked until that question is resolved.

## Planned files

- Accepted M27 evidence under `evidence/m27/`.
- Separate M26-D report under `evidence/m26d/`.
- Study-only runners and their dependency declarations.
- One generic archive replay diagnostic and focused test.
- Current-state, roadmap, progress, and backlog documentation.

## Impact and required gates

Impact is `EVIDENCE`, with bounded `SEARCH_COVERAGE` diagnostics and no
evaluator, legality, policy, ranking, persistence, or production discover
default change. Run focused archive, portfolio, and controller-route tests,
then formatting, normal workspace Clippy, fast nextest, full nextest, and doc
tests in sequence.

## Explicit non-goals

Do not rerun search, compare ALNS or UCB, repair Family C, refresh fixtures,
change discover defaults, implement GA, macro search, a larger MILP domain, a
Search Space Compiler, or EvaluationSession.

## Stop conditions

Stop after the documentation and evidence integration, requested gates, and
one commit. Return to the owner for the next decision.
