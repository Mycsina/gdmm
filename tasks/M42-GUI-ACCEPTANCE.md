# M42 — GUI acceptance and candidate-budget accounting checkpoint

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: live workflow partially accepted; M38 remains acceptance-pending

## Scope and preflight

Record the 2026-09-26 live acceptance on the supported Sorcerer fixture and
the completed product candidate-budget accounting correction from `e0b465b`
and `d892e32`. Impact classes: `INTERACTION`, `PERSISTENCE`, `EVIDENCE`.

The product budget is a soft target for complete-build candidate evaluations
across five portfolio chains. Atomic work can overshoot. Product metadata
`accounting_version: 2` distinguishes search candidate evaluations from full
evaluator API requests; the outer `ImprovementFile.version` remains 1.
`ChainOutcome.evals` is a legacy outcome-work counter and must not be reported
as either candidate evaluations or evaluator requests.

This checkpoint changes no game-data/model, legality, policy, evaluation,
ranking, search-coverage, evaluator identity, or benchmark identity contract.
It does not establish fixed-work parity or global search quality.

## Proof obligations

- Record full evaluator requests, candidate evaluations, and legacy chain
  outcome-work separately for the GUI save and CLI replay.
- Preserve raw acceptance artifacts and correct hash labels, alternative
  counts, and replay interpretation by append/correction.
- Record live interaction outcomes and limitations without promoting M38 to
  full acceptance; keep current-save import/legality and exact-owned blockers
  independent.
- Record the release build, GUI workflow, JSON validation, and CLI replay.

See [[the GD wiki](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48)](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48).

## Handoff

The accounting correction is present on main at `d892e32` (with the preceding
baseline-only inspection prompt at `e0b465b`). The live evidence is partial:
one alternative was available for selection and localized old/new Head
previews were inspected; the exact 960x640 viewport and multi-candidate
transitions were not reached. M38 remains `IMPLEMENTED / ACCEPTANCE-PENDING`.
The CLI invocation without `--only` uses a broader route and is not a valid GUI
parity reference. Explicit-selector CLI replays matched GUI work counts. Two
repeats with the same seed and work retained different candidate hashes, an
observed wall-time search reproducibility limit rather than a parity criterion.
