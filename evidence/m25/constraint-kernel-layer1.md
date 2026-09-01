# M25 Layer-1 production constraint-kernel acceptance

Base: `bf4ebd4` (`m24-e1-kernel`).

The acceptance harness is `tools/prototypes/layer1_acceptance.rs`. It loads
the real Grim Dawn store, creates ordinary gdmm `Build` values from the
accepted compact contexts, creates all player-usable gear domains from the
authoritative `ItemDb`, and invokes the production
`ConstraintKernel<HighsBackend>`. No Python model, search, initializer, ALNS,
archive, DPS objective, or macro-search is involved.

## Result

All 38 Layer-1 cases solved and passed all authoritative gates. The final
production run preserved the source non-modeled context in all 38 cases:
attributes, skills, devotions, classes, mastery, and main skill hashes match.

* Grenado: 1/1, validator-feasible; HiGHS 1,014 ms; total 1,878.070 ms.
  This case also exercised a frozen relic base/affix policy and a zero
  max-base-change budget.
* Fixed cohort: 32/32, total time 8,283.616–8,383.029 ms (mean 8,341.730 ms).
* Structural controls: pet, WPS/DAR, channeler, DoT, and retaliation/RATA all
  passed (5/5).
* Solver/validator mismatches: 0.
* The ordinary 37 cases used 10,659 variables, 7,716 rows, and 7,554,751
  nonzeros. Grenado's frozen-policy rows used 7,718 rows and 7,564,520
  nonzeros; both models have 10,659 variables.
* The solver backend was the maintained `highs` binding
  (`highs-2.4.0/highs-sys-1.15.0/HiGHS-1.15.0`).

Each solved case passed `complete`, `BuildValidator`, `CompiledBuildPolicy`,
whole-build item requirements, the supplied `BuildConstraints` report, and
set-tier parity. The full per-case record is in `cases.json`; the compact
summary is in `cases.csv`.

The separate nonzero preservation control in
`nonzero-context/cases.json` used attributes `[50, 15, 44]`, one legal
devotion star, and the Grenado skill. It passed all gates with an unchanged
context hash (10,659 variables, 7,716 rows, 7,554,751 nonzeros).
The existing rich Sorcerer acceptance fixture was also run separately. It
retains its nonzero attributes, skills, and 55 exact devotion stars, and
passed all gates with an unchanged context hash (7,391 ms HiGHS; 8,269.574 ms
total). It is a preservation control, not a solver domain: its skills and
devotions remain fixed context while only base gear is selected.

## WorkMeter reconciliation

For every case the shared meter reported exactly:

```
kernel_model_builds              1
kernel_solve_requests            1
kernel_translations              1
kernel_completeness_gates        1
kernel_validator_gates           1
kernel_policy_gates              1
kernel_requirement_gates         1
kernel_constraint_report_gates   1
kernel_set_parity_checks         1
kernel_infeasible                0
kernel_limits                    0
kernel_backend_failures          0
kernel_repair_requests           0 (reserved; repair is not implemented)
```

The evaluator's existing fold/full-request counters also reconcile with the
authoritative report path. Legacy `evals_used()` remains partial and was not
repurposed as total work.

## Model-size discrepancy

The disposable prototype reported 8,842 variables (the earlier four-variable
typed-empty-OffHand comparison was expected to become 8,846). That comparison
is not a production parity identity. The production model uses all
authoritative player-usable `ItemDb` candidates, authoritative multi-set
membership, explicit zero-stat trailing set tiers where a set record omits a
threshold, and aggregated exact weapon/offhand compatibility rows. Its
resulting 10,659-variable model is the correct production fingerprint for the
current domain. The typed empty OffHand remains one explicit binary decision;
it is not silently represented by a missing domain.

The compatibility encoding was aggregated from pairwise rows. This preserves
the exact-one OffHand semantics while reducing the real-data row count from
millions of pair rows to 7,716 rows. It does not change the authoritative
validator boundary.

## Scope and disposition

This proves production Layer 1 explicit gear/resistance feasibility, not
quality or global search. Attributes, skills, and devotions are preserved as
fixed context and folded exactly where additive; they are not solver domains.
Components,
augments, affixes, DPS, rotation, survival, conversion, and Pareto scoring
remain outside the model. The restricted repair API is not implemented or
authorized by this evidence. ALNS global adequacy remains untested.
