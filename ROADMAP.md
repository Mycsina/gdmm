# gdmm current roadmap

This file is a short map of the current work. The active specifications are
`tasks/m23.md` and `tasks/m23-wave2.md`. The old expert-review roadmap is not
an active task list.

## Current checkpoint

The current implementation checkpoint is `405a959` on `m23/integration`.
This checkpoint includes the merged B2 policy enforcement work.

Completed before this checkpoint:

- Wave 0 charge, cache, data-audit, and item-eligibility work.
- Wave 1 granted-skill, DPS-fidelity, and confidence work.
- Wave 2 B1 BuildPolicy representation and compilation.
- P0-E2 legality checks before archive insertion and optimize results.
- Wave 2 B2 policy enforcement across optimizer mutation and result paths.

The unrestricted search path matches the pre-B2 reference. B3
baseline-relative budgets are next.

## Active order

| Order | Work | Status |
|---|---|---|
| P0-D | Dev-audit investigation and field dispositions | Investigation complete; explicit Unsupported debt and Unclassified failures remain visible |
| P0-D2 | Audit contract: Unsupported debt vs Unclassified failure | Complete |
| P0-E | Player-item eligibility boundary | Complete; required before B2 enforcement |
| B1 | BuildPolicy representation and canonical compilation | Complete at `f2c72f6` |
| P0-E2 | Validate candidates before archive insertion; reject non-player optimize imports | Complete at `34306e7` |
| B2 | Enforce policy on every mutation and result path | Complete at `405a959` |
| B3 | Add baseline-relative change budgets | Next |
| Wave 2 gate | Run full tests, audit, fuzz, parity, and owner-build smoke | After B3 |
| Wave 3 | Build the baseline-relative `improve` workflow | After the Wave 2 gate |

Do not start Wave 3 until the Wave 2 gate passes. Do not add a second
optimizer for a restricted workflow.

## Later work

After Wave 2, follow the sequence in `tasks/m23.md`:

1. `improve` and subsystem presets.
2. Execution profiles and target-by-execution evaluation.
3. Query-selected Pareto fronts and change cost.
4. Restricted real-build acceptance.
5. Outer build discovery.
6. Interactive evaluation sessions.
7. Optional save writing and UI integration.

The research backlog remains in `RESEARCH_BACKLOG.md`. Owner-dependent game
captures are non-blocking and must not be inferred.
