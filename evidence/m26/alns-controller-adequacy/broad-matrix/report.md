# M26 ALNS broad controller matrix

Status: `RESOURCE-LIMITED` for this bounded synthetic study. ALNS produced
legal accepted movement and all three starts reached the same best score, but
the current portfolio spent most of its time in the existing attribute and
gear repair operators. This is not evidence for a global full-build claim.

## Study boundary

This is an evidence-only experiment from the composed-repair tip
`e6cf58b`. It uses the normal ALNS loop with `study_kernel_only=false`, the
existing six destroy operators, the existing eleven repair operators, and
`kernel_gear` as the twelfth repair operator. No evaluator, kernel, default
search, acceptance rule, or persisted identity changed.

The matrix has 24 serial one-thread runs:

| Dimension | Values |
| --- | --- |
| start variants | 3 independently built feasible synthetic starts |
| controller seeds | 17, 29, 41, 73 |
| selector | adaptive, uniform |
| iterations | 24 per run |
| evaluator cap | 600 full requests for the kernel study |
| repair scope | 2--4 free slots, 2--4 required base changes |

The three starts differ in neutral shoulders/ring/waist choices. They are not
the requirement, skill, pair, or package target endpoints. No stable normal
loader for a current real Grenado build was available in this isolated test,
so the accepted real Grenado repair evidence and earlier topology crossings
are reused. External validity to real-build ALNS remains open.

## Controller results

All 24 runs completed all 24 iterations. The overall ALNS movement totals were:

| Selector | Runs | Accepted | Rejected | Best score range |
| --- | ---: | ---: | ---: | ---: |
| adaptive | 12 | 72 | 216 | 343.8207--343.8207 |
| uniform | 12 | 80 | 208 | 343.3695--343.8207 |

The three start variants reached these pooled results:

| Start variant | Runs | Best score | Pooled-best gap | Front-hash overlap with pooled | Family escapes |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 (baseline) | 8 | 343.8207 | 0.0000 | 0.50 | 8/8 |
| 1 (independent) | 8 | 343.8207 | 0.0000 | 1.00 | 8/8 |
| 2 (independent) | 8 | 343.8207 | 0.0000 | 1.00 | 8/8 |

`Front-hash overlap with pooled` is a containment ratio, not a Jaccard
similarity. It is retained only for historical comparison. This synthetic
seed result must not be used as a real-build controller verdict.

The final structural family was the package family in all runs. This is a
small synthetic problem, so the convergence result is useful as a controller
witness but does not establish global search adequacy.

The broad portfolio exercised all six destroy names and all twelve repair
names. Kernel repair attempts covered `random_slots`, `resist_deficit`, and
`set_package`, plus the non-gear destroy scopes selected by the existing
portfolio. The 2--4 scope bound produced both pair-sized and larger changed
slot requests where repair was feasible. Across the 24 runs, the kernel
operator itself produced 4 repaired candidates from 24 kernel requests; the
remaining statuses were 56 `NonGearDestroyScope`, 12 `InvalidRequest`, and 8
`Infeasible` across the two selectors. This is a concrete operator-pairing
cost, not a new game-mechanics gap.

The kernel repaired four distinct candidates and no duplicate repaired
candidates. The kernel operator was selected for 80 operator attempts; only
24 of those reached a kernel service request, and four produced a repaired
candidate. The remaining statuses were 56 `NonGearDestroyScope`, 12
`InvalidRequest`, and 8 `Infeasible` across the two selectors. Existing
operators supplied the remaining movement. The kernel
operator recorded no direct improving move in this matrix; existing
`gear_beam`, `attributes`, `skill_branch`, and `resist_deficit` rows recorded
accepted and improving moves. The full per-operator rows are in
`results.json`.

Requested kernel scopes included `Head+Shoulders`, `Head+Chest`,
`Head+Amulet+Medal+Off Hand`, `Chest+Feet+Off Hand`, and
`Shoulders+Ring 2+Off Hand+Relic`. Only the two-slot `Head+Shoulders` request
produced a repaired candidate. The larger requests were exercised as bounded
2--4-slot attempts, but were not demonstrated as successful four-slot kernel
movement in this broad run; the earlier accepted four-slot topology proof
remains the relevant package-transition evidence.

## Resource accounting

Top-level timing buckets are exclusive. `composed_repair` is one top-level
bucket and includes its nested backend and specialized stages. Nested values
must not be added to the top-level total.

| Selector | Total wall ms | Composed repair ms | Backend nested ms | Specialized nested ms | Operator runtime ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| adaptive | 84,027.9 | 761.6 | 9.0 | 719.6 | 83,807.6 |
| uniform | 30,626.4 | 44.6 | 10.0 | 0.0 | 30,440.0 |

Across all runs, raw work was:

| Work category | Adaptive | Uniform |
| --- | ---: | ---: |
| full evaluator requests | 660 | 788 |
| fast evaluator requests | 359,808 | 156,384 |
| kernel model builds | 4 | 8 |
| kernel solve requests | 4 | 8 |
| specialized nested allocator probes | 2,200 | 0 |
| specialized nested full evaluator requests | 32 | 8 |

The existing `attributes` and `gear_beam` operators dominate operator runtime.
The controller itself is small. Adaptive selection is slower on this fixture
because it selected more expensive attribute and gear repairs; both selectors
completed the fixed iteration cap. This supports the `RESOURCE-LIMITED`
disposition for the study, not a claim that adaptive selection is globally
inferior.

## Gate answers

Movement is present: the normal portfolio accepted 152 of 576 iterations,
and its operator rows contain accepted and improving moves. Seed sensitivity
is low for best score on this fixture; all start variants reached the pooled
best and escaped their independent starting family. The earlier exact
two-slot, four-slot, requirement, +skill, and real Grenado repair witnesses
remain the valley-crossing evidence; this broad run does not rerun those
topology proofs.

The current matrix therefore answers resource use, but it does not prove that
ALNS is a suitable global controller. The kernel operator's low direct repair
rate also shows that the existing cross-product pairing wastes attempts on
non-gear destroy scopes. That should be measured before any controller change
is proposed.

No kernel expansion, ALNS tuning, macro search, Search Space Compiler, or
production behavior change is justified by this run.

## Reproducibility

The exact ignored-test command and the machine-readable records are in this
directory:

- `results.json` — 24 per-run records, operator rows, stage timings, and raw work;
- `summary.json` — start-wise front and pooled-best comparison;
- `commands.txt` — command and base identity.
