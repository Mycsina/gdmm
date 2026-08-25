# M23 — allocator-churn re-profile at v5: premise measured away, stop decision

Worktree `m23/alloc` (integration@6cf57b9, v5 wave close). Question from
`p1p2-hashing-snapshots.md`: candidate clones were "~30% of remaining
on-CPU" after P2 — can buffer reuse / preallocation in the skill
allocator justify a wave? Answer at v5 semantics: **no**. The share did
not survive the M23 mechanics waves; the mission's own stop bar (total
achievable gain under ~5%) applies. Profiling only; no production change.

## Method

- Baseline workload unchanged: skills-only improve on the owner Sorcerer
  (`fixtures/acceptance/sorcerer_ZP4m7YGZ.json`, 60 s budget), release,
  quiet machine. At v5 the beam converges (`unchanged` break) in ~2 s;
  evals are deterministic at 18,646 per run, cache 554/18,648 (3.0%).
- Counters: temporary atomic probes at every allocation site in
  `gd-search::allocator` (`candidate_moves` calls/moves produced,
  `eval_move`, AllocState clones, path-string clones, `state_build`,
  main-line rebuilds, results Vecs), drained per run via a temporary
  `dev alloc-probe` harness (same improve path in-process, N reps).
- Samples: macOS `sample`, 1 ms, two independent 12 s captures of the
  probe process (~4.8k and ~4.4k search-window samples), leaf-attributed
  within the `run_improve_with_profile` subtree.
- Probe code reverted before closing; all gates run on the clean tree.

## Counter rates (per improve run, 18,646 evals, ~1.94 s search)

| site | per run | per second | note |
|---|---|---|---|
| `candidate_moves` scans | 91 | 47/s | 158 moves per scan |
| Move vecs produced | 14,430 | 7,438/s | 1 heap alloc each |
| `eval_move` calls | 18,515 | 9,544/s | = candidate evals |
| AllocState clones | 18,515 | 9,544/s | points Vec ≈ 316 B |
| path-string clones | 25,733 | 13,264/s | apply/restore inserts |
| `state_build` Build clones | 79 | 41/s | full-build clone |
| results Vecs | 18,645 | 9,611/s | 1 per eval |

Churn is real but tiny: the clones are thread-cache-sized hits, and the
sample confirms they cost almost nothing on-CPU.

## Search-window on-CPU attribution (two samples agree)

| share | bucket |
|---|---|
| 24.6% / 25.5% | gearbonus walk (incl. `BonusCache::get` 6.9%/6.4%) |
| 19.2% / 18.7% | SipHash `write` |
| 16.8% / 16.2% | `memcmp` (map key equality) |
| 9.2% / 8.8% | `hash_one` |
| 4.0% / 4.6% | malloc/free/realloc self |
| 1.5% / 1.5% | memmove/memcpy self |
| 2.3–2.7% | resolved_grants; count_button_metrics |

The whole allocator family is **5.5–6.1% of search-window CPU**, and part
of that is evaluator-internal (procstream `allocated_stars` String
clones), not the candidate-clone sites. The clone sites themselves
(`rank_state`/`eval_move` memmoves) show single-digit samples.

## Reading

P2's snapshot work plus the mechanics waves moved both the numerator and
the denominator: per-eval cost fell to ~104 µs (was ~417 µs end-to-end at
the p1p2 baseline) while proc credit, pool routing, and secondary folds
added non-allocation work inside every eval. Candidate clones diluted
from "~30%" to under 2% attributable on-CPU.

**Stop decision (mission bar: <~5%).** Buffer reuse / preallocation in
the skill allocator would recover at most ~1–2% of wall (search is half
of end-to-end; model build dominates the rest). Not forced. The live
levers remain hashing + the gearbonus walk (~45% combined), which belong
to future lookup-side work, not this allocator-buffer wave.

## Gates (clean tree @6cf57b9)

fmt clean; clippy `-p gd-search -p gd-evaluator -p gd-cli --all-targets
--all-features` identical to baseline (13 pre-existing); fast profile
930 passed / 72 skipped; `archetype_regression_table_is_locked_live_data`
green. fixtures untouched; no production diff landed.
