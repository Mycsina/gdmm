# M26 ALNS compatibility-control correction

Status: `CONTROLLER-FAIL` for the current independent operator selector,
with a study-control limitation recorded below.

The earlier report in `report.md` and its `results.json` are preserved as
superseded evidence. They used an owner-only item pool, the full Grenado
constraint set, and a public study selector variant. This addendum corrects
those defects and does not rewrite the earlier artifact.

## Corrected study design

The study uses the exact accepted M26-B composition constraint set:
`BuildConstraints::ultimate()`, with the nine resistance floors only. It uses
the accepted frozen-Relic and baseline-relative policy, with a four-base-change
budget. Owner, two-slot composed, and four-slot composed starts all passed the
following gates before any ALNS cell ran:

* structural validator errors: none;
* compiled policy: valid;
* loadout legality: valid;
* accepted resistance constraint report: feasible.

The current owner start hash is `8949771906268911992`; the accepted composed
pair start hash is `12082647406285552123`; the accepted composed four-slot
start hash is `8802238645192978554`.

The candidate pool is the complete player-usable ItemDb domain loaded through
the normal game-data path, not an owner-only subset:

| slot | candidates |
| --- | ---: |
| Main Hand | 2,433 |
| Off Hand | 2,506 |
| Head | 744 |
| Shoulders | 712 |
| Chest | 681 |
| Hands | 215 |
| Legs | 262 |
| Waist | 309 |
| Feet | 179 |
| Amulet | 432 |
| Medal | 419 |
| Ring 1 / Ring 2 | 399 / 399 |
| Relic | 91 |

Game data fingerprint: `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.
The owner input was produced by the normal import-save path from the fixed
owner fixture.

## Controls

Natural subject cells use the unchanged production ALNS portfolio and the
unchanged adaptive or uniform independent selector. They use one thread,
seeds 17 and 41, a 60-second cell deadline, and a 2,000-request legacy
evaluation budget. Scheduled controls use a 120-second deadline, no legacy
local evaluation budget, and a 100,000 pre-finalization full evaluator
requests cap. These
limits are not identical. The control proves compatibility and repair
reachability, not quality parity or equal resource efficiency.
There are 12 natural cells: two selectors x two seeds x three starts.

The compatible control is implemented only in the ignored prototype schedule.
It does not add a public `KernelSelector` variant or alter production ALNS.
It calls the existing kernel-only study path with a fixed compatible gear
scope and `RoundRobin` over its one enabled destroy/repair pair. It runs eight
iterations per included cell, with a 120-second deadline and no legacy local
evaluation budget. This larger control budget is necessary because one
full-domain two-slot solve can exceed the previous 2,000-request limit.

The scheduled owner cells are:

| scope | seeds | attempts | repaired | distinct | pre-finalization full evaluator requests | accepted | improving | new best |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Main Hand + Off Hand | 17, 41 | 16 | 16 | 2 | 45,824 | 0 | 0 | 0 |
| Head + Shoulders + Chest + Hands | 17, 41 | 16 | 16 | 4 | 55,168 | 2 | 2 | 2 |

Each scheduled cell met the quota of eight observed kernel attempts. The
two-slot repairs were repeatedly valid but duplicate the same assignment and
did not improve the incumbent. The four-slot repairs produced one accepted
improving candidate per seed.

The scheduled controls are intentionally not claimed to be an apples-to-apples
replacement for the full portfolio. They isolate the compatibility and repair
path after the natural selector has been shown to starve it. Therefore this is
a controller-selection failure finding, not authorization to change the
production selector without a follow-up design review. The four-slot result
repeats a deterministic compatible repair across seeds; it is not independent
discovery.

## Natural ALNS results

Across 12 natural cells:

* 74 iterations, 11 accepted and 63 rejected proposals;
* seven `kernel_gear` selections;
* zero repaired kernel candidates;
* five `NonGearDestroyScope` failures and two kernel `Limit` failures;
* 22,038 full evaluator requests;
* 859,008 allocator probes;
* 171,399 unique proposal hashes.

The natural selector therefore did not deliver a usable solver-backed repair
neighborhood. Other operators did accept ordinary moves, so this is not a
claim that the entire ALNS loop made no progress. The specific failure is that
independent destroy/repair selection and competing expensive operators leave
the kernel path ineffective.

## Resource accounting

The scheduled controls required substantial work:

* two-slot: 148.96 seconds total for two cells, 45,824 pre-finalization full
  evaluator requests, 253,664 allocator probes;
* four-slot: 99.63 seconds total for two cells, 55,168 pre-finalization full
  evaluator requests, 379,828 allocator probes.

Kernel backend and specialized nested time are retained in each raw result.
Controller time is negligible. The dominant cost is evaluator/allocator work
inside repair, not controller bookkeeping. This is an important resource
finding, but it does not explain away the natural pairing failure: the
scheduled control reaches all eight requested repairs, while the natural
selector reaches only seven attempts and repairs none.

## Fronts and seed dependence

The raw output stores the exact frontier hash set for every cell. Pairwise
Jaccard is computed only between runs with the same mode, start, and selector;
it is not a comparison against a pooled front. The corrected output contains
eight pairwise comparisons:

* natural owner/adaptive: 0.0;
* natural owner/uniform: 0.0;
* natural composed pair/adaptive: 1.0;
* natural composed pair/uniform: 0.0;
* natural composed four-slot/adaptive: 1.0;
* natural composed four-slot/uniform: 0.0;
* scheduled two-slot owner: 1.0;
* scheduled four-slot owner: 1.0.

The scheduled controls are stable across the two seeds for their fixed scopes,
but the four-slot equality is a deterministic repeated repair, not independent
discovery. Natural fronts are seed-dependent in several cells, but the natural
cells do not expose enough kernel movement to classify ALNS basin quality. No
pooled-best gap is asserted for an absent common front; exact per-run best and
front hashes remain in the machine-readable output. Cross-start front
comparison was not measured: the corrected raw output has front hashes, but no
matched cross-start experiment with a common selector and scope.

## Earlier broad synthetic seed evidence

The separate broad synthetic matrix remains useful only as a bounded seed and
resource witness: all 24 runs completed their fixed iteration cap, and all
three synthetic starts reached the same best score. Its former
`frontier_jaccard_to_pooled` field was a front-overlap ratio, not Jaccard, and
is not reported as Jaccard here. That matrix is not real Grenado evidence and
does not change this corrected verdict.

## Decision

`CONTROLLER-FAIL` applies to independent destroy/repair selection in this
gate:
the compatibility-aware fixed schedule succeeds materially on the same real
starts and kernel repair service, while natural selection produces no repaired
kernel candidate and records invalid non-gear pairings or limits.

Global ALNS quality and cross-start seed sensitivity remain unproven. This does
not authorize production ALNS tuning. The next implementation study must choose
how to schedule compatible pairs while retaining the full portfolio, then rerun
the controller comparison. Do not infer `LOCAL-ONLY` or global ALNS adequacy
from this gate. Do not broaden the kernel or modify evaluator semantics.

## Verification and artifacts

* Prototype release build: passed.
* Start-gate validation: 3/3 starts passed.
* Scheduled kernel quota: 4/4 included cells met eight attempts.
* Production semantic tests and full project gates: not run; this is an
  isolated evidence study.
* Corrected raw results: `corrected-results-final.json`.
* Corrected machine summary with pairwise Jaccard: `corrected-summary-final.json`.
* Superseded raw run: `results.json`.
