# M26-C Phase 1 owner action portfolio

This is the owner-only portion of the v2 action characterization. It uses the
normal real Grenado owner spec and one forced compatible action per cell.
The product admission limits were fixed at 60,000 ms, 2,000 full evaluator
requests, 20,000 allocator probes, and one worker. Action count was not used
as a resource budget.

The machine-readable artifact is
`owner-action-profile-v2.json`. Its `summaries` array contains the complete
typed action-level ranges. This report is an aggregate view by destroy family,
repair family, and seed; no combined work score is defined.

## Disposition

The planned owner matrix is 69 compatible actions x 4 seeds x 1 repeat = 276
cells. The owner-stop request arrived while the last farmability cell was in
flight. Atomic persistence completed that cell during the stop race, so the
artifact contains 275 completed cells. The only unrun cell is:

* `components_augments + farmability_repair`, seed `73`, repeat `0`.

The missing cell is intentionally not fabricated or restarted. All persisted
cells have status `completed` and stop reason `action-attempt-cap`; no persisted
cell is censored or failed. The runner process is stopped.

## Overall observations

Across 275 cells, 91 produced a distinct candidate (0.331) and 35 improved the
incumbent (0.127). Improvement magnitudes range from 0 to 22,084.008. Wall
time ranges from 340.494 to 60,341.582 ms; allocator probes range from 0 to
1,998; evaluator requests range from 5 to 2,005.

| Destroy family | Cells | Distinct | Improve | Wall ms | Allocator probes | Evaluator requests | Magnitude | Cells with any overshoot |
| --- | ---: | ---: | ---: | --- | --- | --- | --- | ---: |
| `random_slots` | 48 | 0.021 | 0.000 | 340.5–47,848.8 | 0–1,998 | 5–2,003 | 0–0 | 15 |
| `resist_deficit` | 48 | 0.042 | 0.021 | 341.3–46,392.5 | 0–1,997 | 5–2,003 | 0–6,941.2 | 12 |
| `set_package` | 48 | 0.042 | 0.000 | 372.4–60,341.6 | 0–1,998 | 5–2,003 | 0–0 | 13 |
| `skill_branch` | 44 | 0.909 | 0.364 | 662.2–55,635.8 | 0–1,998 | 7–2,005 | 0–22,084.0 | 8 |
| `devotion_region` | 44 | 0.909 | 0.364 | 392.3–56,779.5 | 0–1,998 | 7–2,005 | 0–22,084.0 | 8 |
| `components_augments` | 43 | 0.140 | 0.047 | 366.9–55,331.7 | 0–1,998 | 5–2,005 | 0–6,699.3 | 11 |

Probabilities are fractions of the listed cells. The lower cell count for
`skill_branch`, `devotion_region`, and `components_augments` reflects the
typed action census (11, 11, and 11 actions respectively; the final family
has one skipped seed-73 cell).

| Repair family | Cells | Distinct | Improve | Wall ms | Allocator probes | Evaluator requests | Magnitude |
| --- | ---: | ---: | ---: | --- | --- | --- | --- |
| `constraint_first` | 24 | 0.417 | 0.083 | 394.9–55,331.7 | 0–1,997 | 6–2,005 | 0–6,699.3 |
| `set_completion` | 24 | 0.375 | 0.000 | 342.7–815.0 | 0–0 | 6–9 | 0–0 |
| `skills_exact` | 24 | 0.333 | 0.333 | 4,524.9–7,268.2 | 1,997–1,998 | 5–7 | 0–16,931.0 |
| `skills_greedy` | 24 | 0.333 | 0.333 | 1,910.9–16,086.5 | 0–0 | 107–597 | 0–9,871.7 |
| `devotions` | 24 | 0.000 | 0.000 | 897.7–1,066.7 | 0–0 | 2,003–2,003 | 0–0 |
| `gear_beam` | 24 | 0.333 | 0.000 | 1,901.3–2,443.9 | 687–687 | 5–7 | 0–0 |
| `attributes` | 24 | 0.333 | 0.333 | 8,076.2–11,800.1 | 1,997–1,998 | 5–7 | 0–10,841.4 |
| `energy` | 24 | 0.333 | 0.000 | 340.5–776.3 | 0–0 | 6–8 | 0–0 |
| `button_burden` | 24 | 0.333 | 0.000 | 341.3–781.7 | 0–0 | 6–8 | 0–0 |
| `attrs_gear_joint` | 24 | 0.542 | 0.333 | 9,480.9–14,061.1 | 1,997–1,997 | 5–7 | 0–22,084.0 |
| `farmability_repair` | 23 | 0.348 | 0.000 | 34,437.4–57,512.1 | 1,997–1,998 | 2,003–2,005 | 0–0 |
| `kernel_gear` | 12 | 0.250 | 0.083 | 644.5–60,341.6 | 0–1,995 | 5–2,003 | 0–6,941.2 |

## Boundary telemetry

All 275 persisted cells were admitted and completed. Admission boundaries were
monotonic and within the fixed limits. Absolute boundary ranges were:

* admission: 7.857–13.420 ms, 0 allocator probes, 2 evaluator requests;
* after atomic action: 54.775–60,025.164 ms, 0–1,998 allocator probes,
  3–2,003 evaluator requests;
* terminal reporting work: 35.376–373.452 ms, 0 allocator probes, 2 evaluator
  requests per cell.

Terminal work and atomic action work can cross the admission boundary. The
reconciled overshoot was nonzero in 67 cells: evaluator overshoot in 65 cells
(2–4 requests, 150 total), wall-time overshoot in 2 cells (323.769–341.582
ms, 665.350 total), and no allocator-probe overshoot. This is recorded in
each cell's `budget_telemetry`; it was not treated as a cell failure.

## Seed variance and scope

Seed cell counts are 69, 69, 69, and 68 for seeds 17, 29, 41, and 73. The
distinct/improvement probabilities are respectively 0.319/0.116,
0.362/0.145, 0.348/0.130, and 0.294/0.118. Wall ranges are 348.5–60,341.6,
340.5–56,753.4, 350.6–56,439.1, and 349.9–60,323.8 ms. These are seed
descriptive ranges, not a controller comparison.

This run has one real owner start only, so cross-start variance is not
estimable. The composed Head+Shoulders+Chest+Hands start remains unrun because
its serialized spec is unavailable; it must not be materialized or inferred
from this artifact.
