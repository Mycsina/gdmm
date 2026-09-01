# M26 ALNS controller adequacy gate

Status: `PASS` for the bounded composed-repair controller gate.

This is an isolated experiment from `ca3933839ad1ea6c40c2dca0ee518ce49f3c2e4c`.
It does not change the default search path, evaluator semantics, kernel
domains, ranking, or persisted identities. The direct two-slot and four-slot
topology scans from the earlier M26 evidence are reused. This run measures the
controller after the requirement and +skill composition boundary was closed.

## Matrix

The matrix has 48 serial runs:

| Dimension | Values |
| --- | --- |
| topology | requirement trap, +skill transition, coupled pair, package/set |
| seed | 17, 29, 41, 73 |
| selector | adaptive, uniform, round-robin |
| chain | one |
| iterations | 12 maximum |
| evaluator cap | 160 full evaluator requests per run |
| free scopes | 2 slots for the first three cases; 4 slots for package/set |

Seeds 17 and 29 started from the baseline. Seeds 41 and 73 started from the
alternate feasible endpoint. Each candidate pool was restricted to the
topology's baseline and named transition items. This made the witness and
repair behavior deterministic without adding an artificial search operator.

Machine-readable per-run records are in
[`alns-controller-adequacy/results.json`](alns-controller-adequacy/results.json)
and [`alns-controller-adequacy/results.csv`](alns-controller-adequacy/results.csv).

## Results

| Case | Runs | Repaired | Distinct | Duplicate | Accepted | Improving | New best | Witness crossings | Non-repaired statuses |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| requirement trap | 12 | 144 | 84 | 60 | 68 | 36 | 12 | 12 | 0 |
| +skill transition | 12 | 144 | 96 | 48 | 68 | 36 | 12 | 12 | 0 |
| coupled pair | 12 | 144 | 96 | 48 | 68 | 36 | 12 | 12 | 0 |
| package/set | 12 | 144 | 102 | 42 | 6 | 6 | 6 | 6 | 0 |
| **total** | **48** | **576** | **378** | **198** | **210** | **114** | **42** | **42** | **0** |

All 12 baseline package starts crossed the known package transition. The six
alternate package starts were already at that endpoint; their exact four-slot
repair was still exercised, but no accepted crossing was expected because the
study requires four changes and the endpoint repair moves back to the other
package state.

The requirement, +skill, and pair cases converged to one final frontier hash
per topology from both feasible start variants. Package/set has two endpoint
hashes because the fixed four-change study operator intentionally forces the
two directions of the package transition. This is a fixture property, not a
repair failure.

Every repair status was `Repaired`. There were no infeasible, limit,
backend-failure, translation, authoritative-rejection, or specialized-stage
failure outcomes. The requirement and +skill witnesses were accepted through
the named downstream stages.

## Resource profile

Across all runs:

| Work or timing | Count / time |
| --- | ---: |
| kernel solve requests | 576 |
| kernel repair requests | 576 |
| full evaluator requests | 4,902 |
| fast evaluator requests | 57,138 |
| score-cache requests | 57,138 |
| constraint checks | 61,962 |
| distinct repaired proposals | 378 |
| duplicate repaired proposals | 198 |
| total wall time | 4,948.3 ms |
| composed repair wall time | 4,199.7 ms |
| specialized repair time (included in repair time) | 2,898.2 ms |
| evaluator compute time | 16.2 ms |
| archive time | 615.1 ms |
| controller time | 1.7 ms |

The dominant cost is composed repair: the kernel plus the specialized repair
stages. The evaluator and controller are not the bottleneck in this bounded
study. This does not meet the `RESOURCE-LIMITED` outcome because the cost did
not materially prevent progress: every run completed all 12 iterations and
the repaired candidates were accepted and improved as shown above.

## Decision

The four gate questions are answered as follows:

1. **Movement:** passed. The controller generated 378 distinct legal repaired
   candidates, accepted 210 moves, and recorded 114 improving moves.
2. **Seed sensitivity:** no material divergence was observed for the
   requirement, +skill, or pair topologies. The package difference is caused
   by the deliberately exact four-change transition from an already-package
   start.
3. **Valley crossing:** passed for the newly composed requirement and +skill
   paths, and the earlier pair/package topology evidence remains green. The
   current matrix crossed all 42 applicable witnesses.
4. **Resource use:** composed repair dominates cost; controller overhead is
   negligible and no cap was reached.

The outcome is therefore `PASS` for this bounded experiment. ALNS remains
unproven as a global full-build optimizer: this study used one enabled
destroy/repair pair at a time so that controller behavior was not confounded
with unrelated operators. It establishes that solver-backed composed repairs
give ALNS a healthy feasible movement boundary. A later global adequacy test
must use a broader operator portfolio and real feasible starts before making a
global-search claim.

No real Grenado matrix was added here. The accepted real Grenado two-slot and
four-slot repair evidence was reused as required; this isolated fixture study
did not have a stable real-build seed/scope loader for the new composed path.
That omission is evidence scope, not a claim about real-build ALNS behavior.

## Gates

Focused production-path smoke tests passed:

```text
kernel_alns_repair_uses_an_exact_two_slot_scope_and_authoritative_gates: 1/1
composed_kernel_repair_*: 6/6
m26_alns_controller_adequacy_matrix: 1/1 ignored evidence test
```

The run commands are recorded in
[`alns-controller-adequacy/commands.txt`](alns-controller-adequacy/commands.txt).
No full project gate was run by this agent, as required by the task.

## Limitations and recommendation

The experiment does not justify kernel expansion, ALNS tuning, macro-search,
or a Search Space Compiler. The next global ALNS experiment must use the
healthy composition boundary, preserve the same WorkMeter accounting, and
exercise a broader operator portfolio. The result of that experiment can
choose between retaining ALNS globally, making it local-only, or replacing
the controller.
