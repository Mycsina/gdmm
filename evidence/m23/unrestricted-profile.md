# M23 W6.5 — unrestricted search profile

Question: the acceptance campaign left unrestricted search empty on six of
ten builds at 60 seconds. Is that a budget problem or a wasted-work
problem? Answer: both, in that order of payoff.

## Method

1. Re-ran the six empty unrestricted cells at 300 seconds with per-cell
   evaluation counts, cache hit rate, and first-feasible time
   (`gdmm dev campaign --seconds 300 --modes unrestricted ...`).
2. Sampled the live process for 25 seconds mid-run with macOS `sample`
   (300,642 samples; 31.5% on-CPU, the rest waiting).

## Telemetry at 300 seconds

| build | front | best dps | gain | evals | cache hit | first feasible |
|---|---|---|---|---|---|---|
| warder | 0 | - | - | 719,883 | 4.0% | 300.1 s |
| wps-dar | 0 | - | - | 605,459 | 4.0% | 307.0 s |
| channeler-aar | 0 | - | - | 722,883 | 3.9% | 300.0 s |
| pet-necromancer | 1 | 42064 | +60.2% | 592,881 | 3.8% | 311.8 s |
| shapeshift | 1 | 49939 | +170.8% | 566,399 | 4.0% | 301.9 s |
| dot-cold | 1 | 73252 | +150.6% | 460,762 | 3.7% | 307.1 s |

Throughput: roughly 1,500 to 2,400 evaluations per second per build.
Three of the six builds found improvements at five times the campaign
budget, so budget does buy results — but only after evaluation gets
cheaper, see below.

## Sample profile (on-CPU shares)

| share | symbol |
|---|---|
| 22.2% | `core::hash::sip::Hasher::write` |
| 20.5% | `Evaluator::mastery_bonus` |
| 13.8% | `memcmp` + stub (map key equality) |
| 12.8% | `core::hash::BuildHasher::hash_one` (two sites) |
| 4.9% | `Evaluator::gear_skill_bonus` |
| 2.5% | `Evaluator::set_piece_counts` |
| ~3% | `fmt` formatting on hot paths |
| 1.3% | `Evaluator::compute_rr` |
| small | `collect_skill_inputs`, `dependency_charge_bonus` |

Reading:

- Hashing plus key equality is about 48% of on-CPU work. SipHash over
  what look like string-keyed maps dominates.
- Re-walking mastery and gear-skill bonus tables costs another 28% per
  evaluation.
- The M12 result cache hits only 3.7-4.0% of the time during unrestricted
  ALNS. The engine pays the hash cost up front and then misses anyway.

## Findings

**P1 — half the CPU goes to hashing for a 4%-hit cache.** The hot maps
need non-SipHash keys (precomputed or Fx-style), or the structures they
key need to become incremental state instead of lookups. This is the
single largest lever.

**P2 — mastery and gear-skill bonus walks recompute per evaluation.**
These depend mostly on gear and mastery state that changes slowly across
ALNS iterations. A per-incumbent snapshot would remove most of the 28%.

**P3 — feasibility arrives late.** First-feasible lands at or near the
budget end in all six runs, so improvements can only start after the
first feasible restart completes. Warm starts from imported builds should
be feasible immediately; this needs investigation before Wave 7 trusts
short stages.

## Budget recommendation for Wave 7 funnel stages

Do not scale budgets yet. After P1 and P2 land, throughput should rise by
a large factor at identical quality. Then set stage budgets from measured
evaluations-per-second so each stage targets an evaluation count, not a
wall-clock guess:

- stage 1 (skeleton sweep): target ~50k evaluations per skeleton
- stage 2 (prune): no search
- stage 3 (survivors): ~250k evaluations
- stage 4 (top candidates): ~1M evaluations
