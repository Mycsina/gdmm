# M35 — Baseline-relative damage/survival tradeoffs

Status: COMPLETE — implementation and integration gates passed

## Goal

Turn `improve` into a constrained product workflow that searches a small fixed
portfolio of damage/survival preferences from one feasible baseline, pools the
validated candidates in one nondominated improvement front, and presents a
small set containing the damage endpoint, a reproducible balanced knee, and the
survival endpoint. The selected encounter profile drives the survival axis;
all six modeled scenarios remain diagnostics. The balanced knee is the default
saved choice.

## Preflight

- Implemented behavior: `improve` runs five fixed preferences from one feasible
  baseline, defaults to practical execution, and persists one shared
  `ImprovementFront`; `search --objective diverse` still runs its nine fixed
  chains, and production `discover` remains a separate bounded skeleton
  portfolio.
- Relevant types/modules: `SearchConfig`, `Objective::Diverse`,
  `DiverseScalar`, `DiverseConfig`, `SharedArchive`, `FrontierSchema`,
  `ImprovementFront`, `EvaluationSession`, `SessionContext`, and the CLI
  `improve` orchestration.
- Invariants: INV-SEM-01/02/03, INV-EVAL-01/04/05, INV-SRCH-01/02/03/07/09,
  INV-INT-01/02/03/04/05, INV-ENG-01/02/03/05, INV-EPI-02/03.
- Evidence inputs: current code and focused search/archive/session/CLI tests;
  current installed data identity and evaluator v11 remain unchanged. No
  owner/live evidence is required or inferred.
- Resolved gap: the user-facing improve operation now runs the fixed
  damage/survival portfolio, carries the selected survival scenario into
  diverse evaluation, and persists portfolio configuration plus per-scenario
  diagnostics.
- Planned files: `crates/gd-search/src/search.rs`,
  `crates/gd-search/src/diverse.rs`, `crates/gd-search/src/archive.rs`,
  `crates/gd-session/src/lib.rs`, `crates/gd-cli/src/main.rs`, and focused
  tests/docs as needed.
- Semantic impact: `RANKING`, `SEARCH_COVERAGE`, `PERSISTENCE`,
  `INTERACTION`, and `CONFIDENCE` admission plumbing. No evaluator formula or
  evaluator semantic identity change is intended.
- Required proof: deterministic five-chain fixture; selected encounter and
  explicit scenario floors affect search; all-scenario diagnostics survive
  output; central legality/policy/lock/change-budget gates remain active;
  shared epsilon admission and baseline-relative filtering remain correct;
  persisted front/config round-trips; existing single-objective/diverse paths
  remain green.
- Explicit non-goals: no thirteenth objective, no new optimizer, no adaptive
  ALNS research, no global-optimality claim, no graphical UI, and no
  imported-roll improve support.
- Stop conditions: stop on a conflict with current semantic contracts, on a
  required formula change, or if selected-config identity cannot be made
  explicit in assumptions/checkpoints/front output without broad unrelated
  schema changes.

## Product contract

The portfolio has exactly five preferences: damage endpoint, damage-lean,
balanced, survival-lean, and survival endpoint. Its only player axes are
practical DPS and selected-encounter survival. Change cost and user minimums
remain policy constraints or diagnostics. The complete front is persisted; the
terminal view selects the three named choices, deduplicating identical builds.

## Review record

- Implemented the fixed five-chain portfolio from one feasible baseline, with
  selected-encounter survival and explicit baseline-relative DPS floors.
- Shared nondominated admission remains centralized; legality, policy, locks,
  change budgets, and confidence admission remain authoritative.
- Portfolio metadata, selected configuration, and per-scenario diagnostics
  round-trip through saved improvement output. The balanced knee is the
  default saved choice.

## Handoff

- Implementation commit: `3c53323` (candidate commit before integration).
- Impact classes: `RANKING`, `SEARCH_COVERAGE`, `PERSISTENCE`,
  `INTERACTION`, and confidence-admission plumbing.
- Invariants touched: INV-SEM-01/02/03, INV-EVAL-01/04/05,
  INV-SRCH-01/02/03/07/09, INV-INT-01/02/03/04/05, INV-ENG-01/02/03/05,
  and INV-EPI-02/03.
- Gates passed: gd-search focused groups 3, 4, 8, and 21 tests; gd-session
  16 tests; gd-cli 148 passed and 1 ignored; workspace check; `cargo fmt
  --all -- --check`; `git diff --check`; and Clippy with pre-existing
  warnings only.
- Evaluator formulas and evaluator semantic identity `v11` are unchanged.
  The persisted product metadata is optional and preserves legacy file reads.
- Limitations: portfolio improve does not support imported-roll candidates; the
  five-chain route is bounded heuristic search and makes no global-optimum
  claim. Owner tooltip, roll, and live-sheet captures remain absent and were
  neither required nor inferred.
- Recommendation: `MERGE`.
