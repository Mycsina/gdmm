# gdmm current roadmap

This file is a short map of the current work. The active specifications are
`tasks/m23.md` and `tasks/m23-wave2.md`. The old expert-review roadmap is not
an active task list.

## Current checkpoint

The current implementation checkpoint is the M23 Wave 4 execution-profile
work on `m23/wave4-execution-profiles`. It includes the merged Wave 3 work and
the Wave 4 scheduler and matrix surfaces.

Completed before this checkpoint:

- Wave 0 charge, cache, data-audit, and item-eligibility work.
- Wave 1 granted-skill, DPS-fidelity, and confidence work.
- Wave 2 B1 BuildPolicy representation and compilation.
- P0-E2 legality checks before archive insertion and optimize results.
- Wave 2 B2 policy enforcement across optimizer mutation and result paths.
- Wave 2 B3 baseline-relative change budgets.
- The Wave 2 branch gate and its recorded audit disposition.

The unrestricted search path matches the pre-B2 reference. B3 adds the
baseline-relative policy limits for restricted searches.

## Active order

| Order | Work | Status |
|---|---|---|
| P0-D | Dev-audit investigation and field dispositions | Investigation complete; explicit Unsupported debt and Unclassified failures remain visible |
| P0-D2 | Audit contract: Unsupported debt vs Unclassified failure | Complete |
| P0-E | Player-item eligibility boundary | Complete; required before B2 enforcement |
| B1 | BuildPolicy representation and canonical compilation | Complete at `f2c72f6` |
| P0-E2 | Validate candidates before archive insertion; reject non-player optimize imports | Complete at `34306e7` |
| B2 | Enforce policy on every mutation and result path | Complete at `405a959` |
| B3 | Add baseline-relative change budgets | Complete at `5fc54f2`; merged at `23bb60b` |
| Wave 2 gate | Run full tests, audit, fuzz, parity, and owner-build smoke | Complete after `23bb60b` |
| Wave 3 C1 | Build the baseline-relative `improve` workflow | Complete |
| Wave 3 C2 | Add subsystem policy presets | Complete |
| Wave 3 C3 | Add actionable baseline deltas | Complete |
| Wave 4 D1-D3 | Add execution profiles, utilization, and target×execution evaluation | Complete; two unrelated search fixtures remain visible in the affected fast gate |

Wave 3 is complete in this checkout. Do not add a second optimizer for a
restricted workflow.

## Later work

After Wave 4, follow the sequence in `tasks/m23.md`:

1. Query-selected Pareto fronts and change cost.
2. Restricted real-build acceptance.
3. Outer build discovery.
4. Interactive evaluation sessions.
5. Optional save writing and UI integration.

The research backlog remains in `RESEARCH_BACKLOG.md`. Owner-dependent game
captures are non-blocking and must not be inferred.
