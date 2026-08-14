# M21b — Long-budget real-data convergence study

- **Track**: A (autonomous compute)
- **Status**: not started
- **Depends on**: bench infra (M9/M13/M14), archetype fixtures (M5), oracle (M14), archive (M18), caches (M12), store cache (TC)
- **Blocks**: the "is the search converged on real data" question
- **Owner decisions (locked)**: run LOCALLY on this M5 Macbook (it beats
  arise for pure CPU); the study MUST be stop/resume-safe (owner may kill
  and restart); warm-start + caching across budgets is a hard requirement;
  instances come from the M5 archetype fixtures (class+skill definitions)
  until the owner's GrimTools links arrive (those get resolved into
  additional instances/seeds); Grenado real-data instance already exists.

## Context

The 0.00% gaps prove the search recovers the evaluator's optimum on the 17
bounded instances. The full-scale real-data instance has NO known optimum
and was still improving at 60s. This study establishes best-known curves
and convergence signals across real archetypes. Per the review: never call
full-scale results "optimal" — report "best known" + reproducible search
budget + fingerprint.

## Scope

1. **Instance set (8 real archetypes)**: Grenado cooldown caster; AAR
   channeler; WPS/DAR attacker; DoT caster; pet build; retaliation/RATA;
   shapeshift; multi-skill rotation caster. Each as a real-data instance
   (full-scale style, honest celestial-ish target; rotation instance uses
   `--rotation`). Where a character fixture exists (M5 archetypes, honest
   spec), reuse its class/gear seed; otherwise search from scratch.
2. **Budgets × seeds**: {1, 5, 15, 60, 300, 900}s × 20-30 seeds per
   instance. Staged execution (owner answer on compute): 60s-and-below
   locally first, 300/900 on arise or background.
3. **Per-run metrics** (from the review): best score, median, IQR,
   time-to-first-feasible, time-to-best-known, unique canonical builds
   (M12 hash), operator attempts/acceptances/improvements (M13 stats),
   trap detections/closures (M14), cache-hit rate (M12), oracle calls +
   useful oracle calls (M14), Pareto hypervolume or coverage (M18),
   final-build structural diversity.
4. **Convergence signals**: independent seeds reach the same canonical
   build; different init strategies converge to the same basin; long runs
   fail to improve; ablation finds no profitable local move (B harness);
   restricted versions of the same real instance match exhaustive
   solutions; disabling an operator exposes no systematically superior
   alternative.
5. **Outputs**: `gdmm study <instance> --budgets 1,5,15,60,300,900
   --seeds 30 --out results/<instance>/` writing per-run JSON + a summary
   CSV; `scripts/plot-convergence.py` (uv+seaborn per AGENTS.md) rendering:
   best-known vs log(time); median optimality-to-best-known vs time;
   probability of reaching within 0.1/0.5/1% of best-known; operator
   improvement contribution vs time.
6. **Language discipline**: results report "best known (budget B, seeds S,
   fingerprint F)", never "optimal" for full-scale rows.

## Execution design (locked by owner answers + fail-closed review)

- **Location**: local on this M5 Macbook (no arise).
- **Stop/resume with lineage fingerprints**: per-(instance, budget, seed)
  checkpoint files in `results/<instance>/`. Every checkpoint carries:
  git commit SHA; dirty-tree status; binary hash; Cargo.lock hash;
  game-data fingerprint; ARZ/ARC hashes; instance-definition hash;
  target/scenario hash; search-configuration hash; objective and preset;
  seed; thread count; budget completed; warm-start parent checkpoint;
  evaluator semantic version; archive epsilon configuration. **Resume only
  when every semantically relevant field matches.** Otherwise move the old
  result aside (results/<instance>/superseded-<ts>/) and start a new
  lineage. Atomic writes everywhere: write `checkpoint.tmp` → flush/fsync
  → rename to `checkpoint.json`; a killed process leaves either the prior
  valid checkpoint or the new one, never a truncated file. Same protocol
  for archives and final study summaries.
- **One global concurrency budget** (no nested oversubscription): a single
  study process with ONE shared Rayon pool. Global worker budget 8-10;
  seed concurrency 1-2; workers available to each active seed = remaining
  global budget. (Design choice: one process, shared Store + shared
  EvalCache across seeds where safe.)
- **Exclusive compute phase**: no agent compilation or full test suites
  run while the long study is executing. Safeguards: maximum RSS
  threshold; minimum free disk threshold; maximum output/archive size;
  graceful SIGINT/SIGTERM checkpoint (finish the current checkpoint
  atomically, then exit); per-job wall-clock ceiling; heartbeat/status
  file (results/study-status.json, refreshed every 30s); failure-count
  ceiling (abort cleanly after N consecutive seed failures). macOS: the
  study runs under `caffeinate -dimsu -- gdmm study ...`.
- **Warm-start semantics (cumulative)**: budgets are CUMULATIVE per seed —
  1→5→15→60→300→900s, each chain seeded with the previous budget's
  best-known build (the warm-start parent is recorded in the checkpoint).
  Runtime arithmetic uses increments of 1, 4, 10, 45, 240, and 600 s, for
  900 s total per lineage. Phase 1 through the 60 s checkpoint costs
  (1+4+10+45)×8×20 = 9,600 core-s ≈ 16 min at 10 workers. Phase 2 costs
  (240+600)×8×20 = 134,400 core-s ≈ 3h44m at 10 workers. The complete
  lineage costs 144,000 core-s ≈ 4 h at 10 workers, or about 4.5-5 h with
  overhead. Each report must include:
  cumulative search budget; incremental runtime since previous checkpoint;
  total process wall time — for every row.
- **Cold-start control (warm-start bias check)**: a continued 900s chain
  and an independent cold 900s run estimate different things. Run a
  validation subset: 2-3 archetypes × 5 cold-start seeds × {60s, 900s},
  compared against the corresponding warm-start results. Report whether
  continuation systematically helps or traps the chains.
- **Predeclared instances (hashes computed and validated at runtime, never
  post-hoc)**: the eight instance definitions are declared in
  `data/instances/*.json` BEFORE execution, from the M5 archetype
  fixture metadata: (1) grenado 2/5 cooldown caster; (2) AAR channeler;
  (3) DAR/WPS attacker (fire-strike); (4) DoT caster (devouring-swarm);
  (5) pet build (briarthorn 6/5); (6) retaliation/RATA (cadence);
  (7) shapeshift (claw-attack); (8) multi-skill rotation
  (grenado+canister). The runner computes each instance's
  definition-hash and refuses to run if it mismatches the declared value
  (prevents silent post-hoc instance changes).
- **Hypervolume reference point**: fixed BEFORE the study (a declared,
  documented reference per instance), never derived from the best observed
  front at each budget — otherwise hypervolume is incomparable across
  15/60/300/900s rows.
- **GT builds**: when the owner's GrimTools links arrive, resolve them
  into specs (the `resolve` subcommand) and add them as additional
  instances or seed specs; the study runner accepts instance-definition
  JSON so new instances need no recompile.

## Acceptance

- All 8 instances × budgets × seeds executed (cumulative warm-start model,
  cold-start control subset included) with the full metric set in results/.
- The four graphs rendered per instance.
- A convergence verdict per instance per the PREDEFINED criteria (never
  "converged" without the evidence):
  - **Converged**: no best-known improvement 300→900s across all or nearly
    all seeds; low variance at 900s; repeated canonical winner or
    equivalent epsilon cell; local ablation finds no improving move; no
    operator class with a rising late-run improvement rate.
  - **Still improving**: material best-known or median improvement after
    300s; late operator improvements continue; archive hypervolume keeps
    rising materially.
  - **Uncertain**: conflicting seeds; insufficient runs; evaluator/data
    warning; unstable front or unresolved checkpoint lineage.
  Reaching 0.00% on bounded benchmarks is NOT convergence evidence for
  real-data instances.
- **Study failures are separate from test failures** in every report: the
  final summary states integration PASS/FAIL, tests PASS/FAIL, study jobs
  completed x/y, study jobs resumable, corrupt checkpoints count, agent
  branches merged, owner-dependent tasks (pending), unexpected semantic
  changes. A partial resumable study is not an engineering failure.
- Full suite green; no evaluator/search semantic changes (measurement
  only, except where the study exposes a bug — then fix with ledger
  discipline).

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- study grenado-real --budgets 1,5,15,60 --seeds 5   # smoke
cargo run --release -- study --all --budgets 1,5,15,60,300,900 --seeds 30 --out results/
uv run scripts/plot-convergence.py results/ out/
```

## Report back

Files touched; the summary CSV (paste); per-instance convergence verdicts;
any bugs exposed; graphs rendered; OPTIMIZER_PROGRESS.md entry (baseline
best-known table).
