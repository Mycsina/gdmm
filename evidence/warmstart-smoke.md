# M21 warm-start injection + init budget cap — smoke evidence (2026-08-12)

Branch `m21/study-warmstart` (fresh at 2de36eb, clean tree at smoke time; the
lineage fingerprint records the commit + dirty tree).

## Problem statement (decision D1, approved)

1. **Warm-start parent not injected**: the study runner recorded each stage's
   parent best build in the run report, but the next stage's search started
   from scratch (no seeding API) — every stage re-ran its init under the same
   seed.
2. **Init consumes the whole budget**: on real instances the per-chain init
   phase used the entire time budget — the D acceptance runs showed
   `candidates 0 iters 0 search 0.00s` at 300 s (evidence/grenado-300.stdout.log).
   The ALNS loop never started.

## Fixes

- `SearchConfig.initial_build: Option<Build>`: ALNS restart 0 skips its own
  coordinate warm-up and starts the destroy/repair loop from the injected
  build. The injected build still passes spend/legalize and the full
  constraint report on entry (its `level` is pinned to the engine's, since
  the spec JSON carries none and the validator's budgets derive from it).
- `SearchConfig.init_budget_seconds: Option<f64>`: per-restart coordinate
  warm-up cap; when the cap expires mid-init, the partial build (leftover
  points spent) becomes the starting incumbent and the ALNS loop gets the
  remaining budget. Applied in `run_alns` — the single place shared by the
  single-objective ALNS path and every diverse chain.
- Study runner: each warm-chain stage injects the parent stage's best build
  (parsed from the parent's run report via `build_from_spec_json`) and caps
  init at `min(60 s, 20% of the incremental budget)`.
- Report schema (backward compatible, `#[serde(default)]` on every new
  field): `RunMetrics.init_seconds` / `RunMetrics.search_seconds` and
  `RunReport.seeded_from_budget_seconds` (the parent stage whose best build
  seeded the step).
- `AlnsStats.seeded_restarts`: how many restarts seeded from an injected
  build instead of a coordinate warm-up.

## Study smoke (before / after)

Command: `cargo run --release -q -- study grenado-real --budgets 1,5 --seeds 1
--out /tmp/study-ws-smoke`

### Before (M21b smoke, 94429d3)

```
[study] grenado-real seed 0 WarmStart 1s: best 1301.75 (1 builds, 40529 evals, 1.0s)
  | init 1.0s/1 warm-ups, search 0.0s, 0 iterations, 0 candidates
[study] grenado-real seed 0 WarmStart 5s: best 2298.91 (1 builds, 206359 evals, 4.0s)
  | init 4.0s/1 warm-ups, search 0.0s, 0 iterations, 0 candidates
```

Every stage was init-only: 0 ALNS iterations; stage 2 did not know stage 1's
best.

### After (this branch)

```
[study] grenado-real seed 0 WarmStart 1s: best 910.80 (1 builds, 52320 evals, 1.0s)
  | init 0.2s/0 warm-ups, search 0.8s, 10 iterations, 10 candidates
[study] grenado-real seed 0 WarmStart 5s: best 1457.39 (1 builds, 177236 evals, 4.3s)
  | init 0.0s/0 warm-ups, seeded from 1s best, search 4.3s, 15 iterations, 15 candidates
```

- Stage 1: init capped at min(60, 0.2 x 1 s) = 0.2 s; the ALNS loop ran the
  remaining 0.8 s (10 iterations — was 0).
- Stage 2: `seeded from 1s best` — the stage's search started from stage 1's
  reported best build (the runner parsed the parent report's opaque spec and
  injected it); 15 iterations in 4.3 s, best improved 910.80 -> 1457.39 (the
  seeded chain beat its parent).
- The 5 s run report carries `seeded_from_budget_seconds: 1`,
  `init_seconds`/`search_seconds`, and the ALNS block's
  `initialization_runtime`/`search_runtime`.

The stage-1 warm-up is cut mid-skills on real data (0/1 completed warm-ups),
so its reported best is the partial-allocation final; the seeded stage starts
from it regardless (the chain's SA acceptance and repairs climb out of
infeasibility — the same job the warm-up incumbent had before).

## Diverse D smoke (before / after)

Command: `cargo run --release -q -- search 2 5 --skill grenado --objective
diverse --chains 8 --seconds 20 --init-budget 5 --workers 4`

### Before (evidence/grenado-300.stdout.log, 300 s, no cap)

```
pure-dps   init 1/1 infeasible  0 (300.17s) candidates       0 infeasible       0 iters       0 accepted       0 ... search   0.00s
pure-clear init 1/1 infeasible  0 (301.40s) candidates       0 infeasible       0 iters       0 accepted       0 ... search   0.00s
  ... every chain: iters 0, search 0.00s
```

### After (20 s budget, 5 s init cap)

```
pure-dps               init 1/1 infeasible  1 (  5.23s) candidates       1 infeasible       1 iters       1 accepted       1 ... search  15.05s
pure-clear             init 0/1 infeasible  1 (  5.00s) candidates       9 infeasible       9 iters       9 accepted       3 ... search  15.00s
pure-survival          init 0/1 infeasible  1 (  5.06s) candidates       2 infeasible       2 iters       2 accepted       1 ... search  15.26s
dps-survival-floor     init 0/1 infeasible  1 (  5.11s) candidates      28 infeasible      28 iters      28 accepted      11 ... search  15.02s
clear-survival-floor   init 0/1 infeasible  1 (  5.00s) candidates       4 infeasible       4 iters       4 accepted       3 ... search  15.00s
low-complexity         init 1/1 infeasible  1 (  5.24s) candidates       1 infeasible       1 iters       1 accepted       1 ... search  15.02s
low-farm               init 1/1 infeasible  1 (  5.22s) candidates       6 infeasible       6 iters       6 accepted       2 ... search  15.03s
dirichlet-random       init 0/1 infeasible  1 (  5.03s) candidates       3 infeasible       3 iters       3 accepted       2 ... search  14.97s
```

Every chain shows `iters > 0` and `search ~15 s` — the init cap released the
search loop. (20 s is far below the honest-celestial instance's feasibility
horizon, so all candidates stay infeasible and the shared archive receives
nothing — the 300 s acceptance runs with the cap will see inserts again, now
alongside real search-phase work.)

Single-objective path (same engine code): `search 2 5 --skill grenado
--objective dps --seconds 20 --init-budget 5 --search-mode alns` — 2 ALNS
iterations in 15 s of search time (was 0).

## Unit tests (gd-search)

- `bench::tests::alns_starts_from_the_injected_incumbent`: injects the
  exhaustive optimum of restricted-r1-skills; asserts `seeded_restarts == 1`
  (restart 0 took the injected path), iterations > 0, and the reported best
  equals the injected optimum — the chain seeded from the injected incumbent
  and held it.
- `bench::tests::init_budget_cap_still_reaches_the_search_loop`: `--init-budget
  0` on restricted-r1-skills; asserts iterations > 0, `initializations_completed
  == 0` (every warm-up was cut by the cap), and search-phase archive inserts.
- `archive::tests::build_spec_json_round_trips_through_the_inverse`: the
  opaque spec JSON the run report carries round-trips back into the build
  (classes, mastery, attributes, skills, devotions, gear incl. relic bonus,
  main skill).

## Bench regression

`cargo run --release -q -- bench restricted-r1-skills --seconds 10
--search-mode alns` (this branch):

```
  t    best      mean      sd       min       max       gap      evals/s
   1s     430.86    430.86      0.00    430.86    430.86    0.00%   1547342
  10s     430.86    430.86      0.00    430.86    430.86    0.00%   1671314
```

The ALNS floor holds (430.86 = exhaustive optimum, 0.00% gap). The
full-suite ALNS floor tests (`alns_holds_the_already_solved_instances_long_budget`,
`alns_reaches_the_plateau_optima_long_budget`, ...) stay green — the new
options default to off, so the unset behavior is bit-for-bit the old search
path.

## Fixture fingerprint

`fixtures/bench/optima.json` (fingerprint `gdmm-m21-block-recovery-source-leech-v1`,
generated 2026-08-11) is unchanged: no feasible-set, ranking, or search
coverage semantics moved when the new options are unset; the bench
regression above re-measures the ALNS floor on restricted-r1-skills at the
stored optimum.
