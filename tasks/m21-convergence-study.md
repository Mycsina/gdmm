# M21b — Long-budget real-data convergence study

- **Track**: A (autonomous compute)
- **Status**: not started
- **Depends on**: bench infra (M9/M13/M14), archetype fixtures (M5), oracle (M14), archive (M18), caches (M12), store cache (TC)
- **Blocks**: the "is the search converged on real data" question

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
