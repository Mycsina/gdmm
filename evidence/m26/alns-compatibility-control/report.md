# SUPERSEDED — M26 ALNS compatibility-control addendum

This report and `results.json` are retained as historical evidence only.
They are superseded by `corrected-addendum.md`,
`corrected-results-final.json`, and `corrected-summary-final.json`. The old
run used invalid study constraints, an owner-only item pool, a public study
selector, and insufficient kernel observations.

## Scope

This is a study-only control for the ALNS adequacy gate. It compares the
unchanged adaptive independent selector, the unchanged uniform independent
selector, and a compatibility-aware uniform selector. The compatibility-aware
selector keeps `kernel_gear` paired with one of the three gear destroy scopes:
`random_slots`, `resist_deficit`, or `set_package`. All other operators, repair
stages, acceptance, policy checks, evaluator, work limits, and one-thread
execution are unchanged.

No production default or evaluator behavior was changed. The only code change
is the opt-in study selector and its contract test.

## Inputs and reproducibility

* Base: isolated study line from `ca393383` plus its accepted evidence history.
* Game data: normal production model-store load from the local Grim Dawn
  install; fingerprint `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.
* Owner input: `/private/tmp/gdmm-alns-compat-owner.json`, produced by the
  normal `gd-cli import-save` path from `fixtures/import/owner_60420b38.gdc`.
* Starts: the imported owner build and an ordinary `Build` produced by the
  production composed two-slot repair API for `MainHand + OffHand`, with all
  downstream repair stages enabled.
* Seeds: 17, 29, 41, and 73. Seeds 29 and 73 were added because the initial
  17/41 sample reached no kernel iteration.
* Runs: 2 starts x 3 selectors x 4 seeds = 24.
* Limits: one Rayon thread per run, four-second wall deadline, 120 evaluator
  budget, 12 ALNS iteration limit, 120 kernel evaluator-request limit, one
  restart.

The owner import and the composed start were loaded through the normal model
and production repair path. The study parser preserves the imported build
identity and exact item choices; it uses nominal roll evaluation because the
study does not change imported-roll semantics.

## Results

| selector | runs | iterations | accepted | rejected | full evaluator requests | allocator probes | unique proposals | kernel attempts | kernel repaired |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| adaptive | 8 | 24 | 10 | 14 | 824 | 42,827 | 38,901 | 0 | 0 |
| uniform | 8 | 15 | 5 | 10 | 943 | 20,986 | 19,054 | 0 | 0 |
| compatibility uniform | 8 | 17 | 8 | 9 | 908 | 42,051 | 38,133 | 0 | 0 |

No selector reached `kernel_gear`, so the following kernel rates are all
undefined in the meaningful sense, with zero observations: service, repaired,
distinct, accepted, improving, and new-best. The zero counts are not evidence
that the kernel cannot repair. The accepted M26 composition fixtures already
cover that service. They show that this real full-portfolio run exhausted its
small work budget before the kernel operator was selected.

The operator ledger identifies the cost. Across the matrix, expensive ordinary
repairs included `farmability_repair` (evaluator-heavy), `skills_exact`, and
the allocator probes performed by those paths. Some runs reached the four
second deadline after one ordinary operator. This is the same resource
starvation that the control was intended to distinguish, and it prevents a
fair controller comparison under these limits.

## Fronts and structural movement

Every run emitted the exact internal frontier-hash set `[]`. Therefore every
pairwise Jaccard comparison is the degenerate empty-vs-empty value `1.0`; it
must not be read as comparable search fronts. No accepted kernel candidate
existed from which to measure structural escape or a kernel pooled-best gap.
The machine-readable output retains the exact per-run sets and the explicit
degenerate-Jaccard marker.

Initial study hashes were stable by start:

* owner: `8949771906268911992`, initial fitness `-16.049564361572266`;
* composed `MainHand + OffHand`: `12082647406285552123`, initial fitness
  `-16.113563537597656`.

These initial fitness values are infeasible-state constraint fitness values,
not DPS. The study therefore does not claim a quality conclusion from the
selector best scores.

## Decision

**RESOURCE-LIMITED / CONTROLLER GATE INCONCLUSIVE.**

The compatibility-aware selector did not fail. It was never given a kernel
iteration. The independent selectors also never reached one. The real
portfolio's ordinary repair and allocator work consumed the available budget.
This does support a resource diagnosis: the present ALNS gate cannot judge
controller adequacy until the experiment has a budget or operator scheduling
that produces observed solver-backed repairs.

Do not label this `CONTROLLER-FAIL`, `LOCAL-ONLY`, or `PASS`. Do not tune
production ALNS based on this run. The next experiment should retain the
current selectors as subjects and add a separately labelled kernel-observation
control or a justified resource allocation that guarantees enough kernel
observations without changing production semantics.

## Correction to the earlier broad report

The earlier broad matrix's claim that kernel pairing was directly responsible
for a controller outcome was too broad for the evidence. It established
pairing waste in its synthetic/operator accounting, but it did not establish a
real Grenado controller verdict. Also, the earlier field named
`frontier_jaccard_to_pooled` was not a pairwise Jaccard metric. This addendum
uses only exact pairwise Jaccard over frontier-hash sets and marks the current
empty-front case as degenerate.

## Gates

* Normal production ALNS selector and repair code: unchanged.
* Study selector contract test: passed.
* Prototype release build: passed.
* Normal full project gates: intentionally not run; this is an evidence-only
  isolated study as requested.
