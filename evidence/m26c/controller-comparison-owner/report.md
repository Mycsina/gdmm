# M26-C minimal controller comparison

## Scope and disposition

This is the fixed one-start Phase-2 matrix: uniform, adaptive ALNS, and UCB
compatible scheduling; seeds 17, 29, 41, and 73; one repeat; seven-action
allowlist `1025,1028,1031,1034,1281,1283,1538`; one worker; and product
admission limits of 60,000 ms, 2,000 full evaluator requests, and 20,000
allocator probes. No action-count budget was substituted.

The exact owner start was regenerated from
`fixtures/import/owner_60420b38.gdc` with the recorded `import-save` command.
Its verified build hash is `8949771906268911992`. The run used `GDMM_NO_CACHE=1`
because the default best-effort cache directory was unavailable; this does
not change the product limits.

The artifact is `controller-comparison.json`. All 12 cells were persisted
atomically: 4 uniform, 4 adaptive, and 4 UCB. Every cell admitted complete
actions and stopped at `wall-time-cap`; there were no failed cells. The
runner's Rust resume check currently rejects the artifact because its
persisted terminal/overshoot wall value differs from recomputation by a few
microseconds (for example, cell uniform/17: 64.608417 ms persisted versus
64.608413 ms recomputed). The Python validator reaches the front-view check
first and rejects Rust's compact `Debug` strings because its `_rust_f32`
formatter expands them. These are telemetry/validator defects, not altered
experiment results; the raw cell records are retained unchanged.

## Paired cell results

The common initial score was 53,949.65 for every seed. Scores below use the
persisted f32 values. `front` is the final typed frontier-entry count; work is
reported as allocator probes / full evaluator requests.

| Controller | Seed | Best score | Gain | Front | Iterations | Distinct | Improvements | Wall ms | Work | Stop |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| uniform | 17 | 79,671.82 | 25,722.17 | 4 | 13 | 7 | 4 | 72,765.97 | 10,338 / 441 | wall-time-cap |
| uniform | 29 | 73,519.28 | 19,569.63 | 2 | 8 | 5 | 3 | 61,243.17 | 5,980 / 211 | wall-time-cap |
| uniform | 41 | 64,950.43 | 11,000.78 | 2 | 7 | 5 | 3 | 60,649.91 | 5,331 / 189 | wall-time-cap |
| uniform | 73 | 72,877.19 | 18,927.54 | 3 | 6 | 3 | 1 | 60,146.81 | 9,610 / 20 | wall-time-cap |
| adaptive | 17 | 55,580.86 | 1,631.21 | 2 | 12 | 5 | 2 | 69,154.39 | 7,360 / 210 | wall-time-cap |
| adaptive | 29 | 74,394.64 | 20,444.99 | 4 | 14 | 8 | 4 | 60,668.69 | 5,225 / 221 | wall-time-cap |
| adaptive | 41 | 73,317.67 | 19,368.02 | 2 | 5 | 3 | 1 | 64,618.24 | 5,985 / 335 | wall-time-cap |
| adaptive | 73 | 62,608.45 | 8,658.79 | 2 | 9 | 2 | 1 | 60,680.77 | 6,129 / 111 | wall-time-cap |
| UCB | 17 | 75,907.25 | 21,957.60 | 2 | 9 | 4 | 3 | 68,950.13 | 7,872 / 110 | wall-time-cap |
| UCB | 29 | 69,822.52 | 15,872.87 | 3 | 9 | 4 | 3 | 60,726.12 | 6,933 / 215 | wall-time-cap |
| UCB | 41 | 75,898.59 | 21,948.94 | 3 | 7 | 5 | 3 | 60,614.00 | 4,164 / 714 | wall-time-cap |
| UCB | 73 | 71,153.15 | 17,203.50 | 2 | 8 | 4 | 3 | 61,254.67 | 4,189 / 692 | wall-time-cap |

All cells have nonzero admission and completion boundaries. Terminal work was
approximately 56.6–64.6 ms and 2 evaluator requests per cell. Wall overshoot
was 146.8–12,766.0 ms; allocator and evaluator overshoot were zero in every
cell. The wall-time limit is therefore the active product boundary on all
12 cells.

## Informative controller signal

The formal persisted decision is empty (`verdicts=[]`, `simplest_adequate=null`)
because the runner marks wall-censored cells as `limit`, and the predeclared
decision rule only treats `completed` cells as usable. For planning, treating
these limit cells as paired observations gives:

| Candidate | Median paired relative gain vs uniform | Wins / 4 | Uniform-front cells | Covered | Coverage | Material signal |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| adaptive | -24.89% | 2 | 11 | 0 | 0.00 | no |
| UCB | -11.87% | 1 | 11 | 0 | 0.00 | no |

The informative result is strongly against a material adaptive/UCB advantage,
but the formal decision remains unset until the telemetry/validation defects
are corrected without changing limits. Uniform is the simplest provisional
controller.

## Action usage and work distributions

Rows below aggregate the four seeds for each controller. Selected equals
attempted for every row. Wall, allocator, and evaluator columns are per-cell
ranges among the four seed cells, not a combined work score.

| Controller | Action ID | Typed action | Selected | Distinct | Accepted | Improved | Wall ms | Alloc probes | Eval requests |
| --- | ---: | --- | ---: | ---: | ---: | ---: | --- | --- | --- |
| uniform | 1025 | skill_branch + constraint_first | 4 | 3 | 3 | 0 | 0–1,161.6 | 0–0 | 0–7 |
| uniform | 1028 | skill_branch + skills_greedy | 6 | 6 | 5 | 5 | 0–21,060.8 | 0–0 | 0–406 |
| uniform | 1031 | skill_branch + attributes | 6 | 4 | 4 | 2 | 15,335.4–31,740.3 | 1,998–3,980 | 3–5 |
| uniform | 1034 | skill_branch + attrs_gear_joint | 5 | 5 | 5 | 2 | 0–37,778.1 | 0–3,982 | 0–6 |
| uniform | 1281 | devotion_region + constraint_first | 5 | 0 | 0 | 0 | 0–240.1 | 0–0 | 0–9 |
| uniform | 1283 | devotion_region + skills_exact | 6 | 2 | 2 | 2 | 0–18,381.5 | 0–6,896 | 0–10 |
| uniform | 1538 | components_augments + set_completion | 2 | 0 | 0 | 0 | 0–269.0 | 0–0 | 0–6 |
| adaptive | 1025 | skill_branch + constraint_first | 6 | 2 | 2 | 0 | 147.6–801.5 | 0–0 | 3–6 |
| adaptive | 1028 | skill_branch + skills_greedy | 6 | 5 | 4 | 3 | 5,029.9–19,413.1 | 0–0 | 85–321 |
| adaptive | 1031 | skill_branch + attributes | 7 | 3 | 3 | 3 | 12,139.0–50,954.5 | 1,993–5,795 | 2–7 |
| adaptive | 1034 | skill_branch + attrs_gear_joint | 5 | 4 | 2 | 2 | 4,153.8–35,103.5 | 334–3,232 | 2–5 |
| adaptive | 1281 | devotion_region + constraint_first | 9 | 0 | 0 | 0 | 0–330.4 | 0–0 | 0–12 |
| adaptive | 1283 | devotion_region + skills_exact | 2 | 1 | 1 | 0 | 0–8,257.3 | 0–1,993 | 0–3 |
| adaptive | 1538 | components_augments + set_completion | 5 | 3 | 0 | 0 | 0–2,250.6 | 0–0 | 0–20 |
| UCB | 1025 | skill_branch + constraint_first | 5 | 4 | 4 | 1 | 137.2–1,284.6 | 0–0 | 3–7 |
| UCB | 1028 | skill_branch + skills_greedy | 6 | 5 | 5 | 5 | 4,837.2–31,829.3 | 0–0 | 83–692 |
| UCB | 1031 | skill_branch + attributes | 5 | 2 | 2 | 2 | 10,756.5–32,789.2 | 1,293–3,889 | 2–5 |
| UCB | 1034 | skill_branch + attrs_gear_joint | 5 | 4 | 2 | 2 | 8,397.1–30,560.1 | 873–3,167 | 2–6 |
| UCB | 1281 | devotion_region + constraint_first | 4 | 0 | 0 | 0 | 75.8–83.4 | 0–0 | 3–3 |
| UCB | 1283 | devotion_region + skills_exact | 4 | 2 | 2 | 2 | 4,422.9–8,831.5 | 1,402–1,998 | 2–3 |
| UCB | 1538 | components_augments + set_completion | 4 | 0 | 0 | 0 | 88.7–157.6 | 0–0 | 3–4 |

The fixed seven-action portfolio is visibly heterogeneous even inside one
controller: action 1034 frequently consumes tens of seconds, actions 1025,
1281, and 1538 are often sub-second, and actions 1031/1283 can consume large
allocator budgets. This supports the M26-C decision to compare controllers by
realistic product resources rather than action count.
