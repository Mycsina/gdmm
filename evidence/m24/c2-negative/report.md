# M24-C2 negative result: constructive-greedy initializer

Date: 2026-08-31

Integration baseline: `691689f36d0e8a673bb69e2ad14351aa2cba9d96`

Clean implementation under test: `bf282ef4116f12c61b2a648d188c7210656f4ab8`
Disposition: **REJECT; no production behavior merged**

## Decision and scope

The selected direction remains **A, constructive domain-by-domain greedy**.
The implementation used the intended ordinary boundary:

```text
BuildSkeleton -> constructive phases -> ordinary complete Build
             -> central legality -> BuildPolicy -> existing search
```

It reused the existing domain solvers/repair machinery and returned typed
initializer failures plus opt-in compact traces. The clean commit is rejected
because it did not produce an acceptably early or reliable feasible seed, not
because it violated this boundary.

**B, feasibility beam, is deferred.** There is no beam fallback, conditional
or unconditional. **C, corpus seeding, remains an optional future shortcut**
and is not a discover prerequisite.

## Disposable four-cell design evidence

The temporary trace hook compared greedy width 1 with width 16 on four cells:
Blade Arc (cell 0), Grenado (cell 6), Summon Hellhound (cell 17), and
Eviscerate (cell 22). It was run in disposable worktrees and is not production
evidence or retained behavior.

The width-1 traces show the same shape across the four cells: skills leave a
large resistance deficit, devotions reduce it, attributes do not materially
change it, and gear reaches feasibility:

| cell | skill phase | devotion phase | attributes | gear phase |
|---|---:|---:|---:|---:|
| 0 | 12.225 deficit / 9 violations | 5.6375 / 6 | 5.6375 / 6 | feasible, 13 slots |
| 6 | 12.225 / 9 | 5.4375 / 6 | 5.4375 / 6 | feasible, 13 slots |
| 17 | 10.350 / 9 | 4.8125 / 8 | 4.8125 / 8 | feasible, 13 slots |
| 22 | 11.850 / 9 | 5.0625 / 6 | 5.0625 / 6 | feasible, 14 slots |

The captured width-16 traces spent the comparable three-second window in
skills/devotions and did not reach gear or feasibility. Their final deficits
were 7.3625 (cells 0 and 6), 7.0125 (cell 17), and 7.9250 (cell 22). The
observed result is more expensive and less successful for width 16; it does
not justify implementing a beam fallback.

Source summaries: `/private/tmp/m24c-trace-w1-1788181160/` and
`/private/tmp/m24c-trace-rw16-1788181561/`. The copied compact rows are in
[`trace-summary.txt`](trace-summary.txt).

## Clean implementation acceptance

The fixed 32-cell cohort, using the historical 1,000-evaluation stage budget,
produced **0/32 productive cells** and **0 initializer first-feasible events**.
This does not meet the required materially-positive cohort result.

The Grenado single-cell probe produced an initializer-feasible build at
**30.15 seconds / evaluation 33,727**. The mandated isolated three-seed,
30-second full-scale run reported:

| seed | first feasible | ALNS iterations | archive |
|---:|---:|---:|---|
| 0 | 30.16 s @ 26,907 | 0 | no accepted ALNS result |
| 1 | 30.15 s @ 26,907 | 0 | no accepted ALNS result |
| 2 | 30.17 s @ 26,907 | 0 | no accepted ALNS result |

Aggregate feasibility was **33.3%**, with one unique nondominated result. The
required initializer bound of `<=15 s` and the requirement for `ALNS iterations
> 0` both fail. The raw full-scale summary also reports 9 restarts, 1,466,284
total evaluations, and 0 ALNS iterations.

The raw telemetry rows show `front 1` at the 30-second checkpoints, while the
acceptance summary marks each per-seed archive outcome as no feasible result
and reports aggregate feasibility 33.3%. We preserve this reporting ambiguity;
neither front count nor endpoint timing is treated as ALNS progress.

## Shared-path regressions

All requested focused regressions passed: search pet optimum, small
requirements optimum, both rotation-button-ceiling tests, WPS chance
renormalization, granted WPS mixing, pet/player pool separation,
components/augments conversions, channel rotation, and the hand-computed
two-skill rotation schedule. These passes show no shared evaluator/search
regression, but they do not repair initializer feasibility.

## Evaluation-accounting gap

Exact allocator probes increment local phase counters while calling evaluator
fast paths directly. Those requests are not fully reflected in
`SearchEngine::evals_used()` or engine-wide `budget_evals`. Acceptance telemetry
therefore mixes phase-local work with ordinary engine evaluation counts. This
must be corrected or explicitly separated before using evaluation counts as a
reproducible initializer budget.

## STOP and reprofile disposition

M24-C2 stops as a rejected implementation. No initializer behavior from
`bf282ef` is integrated, and no replacement initializer is proposed here.
The next named evidence need is an isolated reprofile with unified evaluator
accounting and phase rows, demonstrating (or disproving) a feasible Grenado
seed within 15 seconds followed by at least one ALNS iteration. Until that
evidence exists, keep greedy failure as a typed failure plus compact trace and
do not add beam fallback.

Auditable commands and source artifact names are in [`commands.txt`](commands.txt).
