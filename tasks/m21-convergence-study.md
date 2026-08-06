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

## Execution design (locked by owner answers)

- **Location**: local on this M5 Macbook (no arise).
- **Stop/resume**: per-(instance, budget, seed) checkpoint files in
  `results/<instance>/` (best-known spec + chain stats + progress);
  `gdmm study --resume` scans for completed/partial checkpoints and
  continues only the missing ones. A killed run loses at most the current
  seed.
- **Warm-start caching**: within a seed, run budgets in increasing order
  (1→5→15→60→300→900) and seed each chain with the previous budget's
  best-known build; across seeds, the study can seed from the global
  best-known so far. This compounds the M12 in-process EvalCache (already
  dedups identical evaluations) and the TC store parse cache.
- **Process economics**: one process per instance; seeds loop in-process
  so the store loads ONCE per instance (~3-5s cached) instead of once per
  seed; search threads capped (default 10) to respect RAM (Store ~1.5GB ×
  threads).
- **Phase 1 early compute**: the 1/5/15/60s rows start on the EXISTING
  `gdmm bench` machinery the moment Wave 1 merges (before the study
  runner lands) — ~3.6 core-hours ≈ 20-25 min wall at 10 threads. Phase 2
  (300/900s) runs after the study runner lands: ~4.5h wall total, fully
  resumable.
- **GT builds**: when the owner's GrimTools links arrive, resolve them
  into specs (the `resolve` subcommand) and add them as additional
  instances or seed specs; the study runner must accept an instance
  definition JSON so new instances need no recompile.

## Acceptance

- All 8 instances × budgets × seeds executed (staged per owner answer) with
  the full metric set in results/.
- The four graphs rendered per instance.
- A convergence verdict per instance: converged (multiple signals agree) /
  still improving / plateau-uncertain, each with evidence.
- Full suite green; no evaluator/search semantic changes (measurement only,
  except where the study exposes a bug — then fix with ledger discipline).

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
