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

## After the fixes

Same six cells, same 300 second budget, binary rebuilt with:

- `set_piece_counts` returns a slot-order `Vec` instead of building a
  SipHash map per call, and `gear_skill_bonus` splits into a wrapper plus
  an indexed form so fold loops hoist one set-count pass
- `mastery_bonus` drops its per-call `format!` and nested tree scans; it
  resolves the tree through the existing `skill_index` and matches the two
  mastery-bar records without allocation

| build | evals before | evals after | evals/s before | evals/s after | uplift | result change |
|---|---|---|---|---|---|---|
| warder | 719,883 | 733,721 | 2,400 | 2,446 | 1.02x | still empty |
| wps-dar | 605,459 | 729,771 | 2,018 | 2,433 | 1.21x | still empty |
| channeler-aar | 722,883 | 967,409 | 2,410 | 3,225 | 1.34x | still empty |
| pet-necromancer | 592,881 | 1,184,138 | 1,976 | 3,947 | 2.00x | same gain, found faster |
| shapeshift | 566,399 | 733,841 | 1,888 | 2,446 | 1.30x | lost its improvement |
| dot-cold | 460,762 | 723,894 | 1,536 | 2,413 | 1.57x | +150.6% -> +208.0% |

Locked archetype rows stay bit-identical (`archetype_regression_table_is_
locked_live_data` passes). Notes: shapeshift lost a marginal candidate
that the old, slower run kept — front membership at equal budget is not
guaranteed monotonic across throughput changes. warder/wps-dar/
channeler-aar remain evaluation-starved even at 1.0-1.3x, which points at
P2-style state reuse rather than more hashing wins.

## Other inconsistencies spotted by the end-to-end captures

- skills exact allocator (Sorcerer capture): about 71% of samples sit in
  allocator churn (`free`/`realloc`/`memmove`/`malloc`). The phase clones
  candidate builds per skill step. Follow-up: buffer reuse or in-place
  mutation.
- optimize addon scan (Dervish capture): roughly 76% of wall time in
  `cvwait` while active phases show only mastery/hash work. Either worker
  threads idle between rounds or the scan finishes early and lingers.
  Follow-up: find the wait source before trusting addon-stage budgets.
- `gd_model::audit::audit_fields` appears during an improve invocation
  (18% of a small devotions capture taken during startup). Verify the
  audit is dev-gated and does not run per model load in product paths.
- ~1-3% formatting on hot paths traces to `format!` calls that used to
  live in `mastery_bonus`; that share disappears with the fix above.

## Budget recommendation for Wave 7 funnel stages

Do not scale budgets yet. After P1 and P2 land, throughput should rise by
a large factor at identical quality. Then set stage budgets from measured
evaluations-per-second so each stage targets an evaluation count, not a
wall-clock guess:

- stage 1 (skeleton sweep): target ~50k evaluations per skeleton
- stage 2 (prune): no search
- stage 3 (survivors): ~250k evaluations
- stage 4 (top candidates): ~1M evaluations

Update after the fixes above: measured ceiling moved to ~2,400-3,900
evals/s. Stage budgets in evaluations stay the plan; re-measure after P1
(P2-style state reuse for warder/wps-dar/channeler-aar) lands.

## Gear-mode retest after the N fixes (2026-08-24)

With imported-roll evaluation roughly ten times cheaper, gear-1 and
gear-2 cells on dervish, pet-necromancer, and zealot still returned
empty fronts at 60 seconds. Speed was never the gear-mode blocker: the
single-swap neighborhood does not produce a nondominated candidate for
well-geared baselines inside a minute. Gear advice needs its own design
work (targeted swap scoring against the owner's stash, not generic ALNS
with a tiny budget). Recorded as a standalone follow-up, separate from
Wave 7 discovery.
