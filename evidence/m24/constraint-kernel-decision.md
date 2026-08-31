# M24-E3 constraint-kernel decision

Status: complete. This report closes the bounded architecture study. It does
not integrate a production solver or add a dependency.

## Decision

Adopt Outcome B: a hybrid feasibility architecture.

The study supports an exact kernel for gear and defensive totals. The next
production scope adds restricted resource repair. The study does not support
one mathematical model for every build domain. Existing specialized skill and
devotion solvers remain in use.

The central validator and `CompiledBuildPolicy` remain authoritative. The
evaluator remains the source of numerical quality. A solver assignment must
become an ordinary complete canonical `Build` before it reaches those
boundaries.

The constructive initializer experiments are closed negative. Do not reopen
their tuning. Do not add a beam fallback. Do not use corpus seeding as a
discovery prerequisite. ALNS remains an unproven, replaceable search
controller, and it moves behind solver-backed repair.

## Required final fields

1. **Base and integration commit.** The integration base is `73752db`
   (`m23/integration`). The accepted E2 prototype tip is `c93f9fa`, with
   E0/E1 evidence based on the earlier commits recorded in their reports.
2. **Solver and version.** The prototype used HiGHS `1.15.1` through
   `highspy` `1.15.1`. The recorded environment reports the HiGHS core as MIT
   licensed, with separate notices for bundled third-party code. No solver
   dependency is added by this decision.
3. **Domain scope.** E2 modeled complete base gear, exact set tiers, nine
   resistance floors, item eligibility, weapon and offhand compatibility, and
   conditional components and augments. It kept classes, skills, attributes,
   and devotions fixed per context. It did not model affixes, attributes as
   variables, skill legality, devotion allocation, or product quality.
4. **Model sizes.** Layer 1 used 8,846 variables, 2,270 constraints, and
   96,494 nonzeros. Layer 2 used 9,834 variables, 3,282 constraints, and
   588,823 nonzeros. These are the corrected model counts in
   `cohort-summary-corrected.json`.
5. **Grenado time to first validator-feasible build.** Layer 1 took 1.78 s
   of HiGHS solve wall time and 1.67 s of authoritative translation and
   validation. Its total measured context path was 3.82 s. Layer 2 took 1.87
   s, 1.67 s, and 4.59 s respectively. The solver time, validation time, and
   total path are separate measurements. The total path includes context and
   model work. The full cohort elapsed sum was 145.84 s for the 38 Layer 1
   rows and 176.71 s for the 38 Layer 2 rows, or 322.55 s across 76 measured
   rows. This is a sum of per-case timings, not one parallel batch wall time.
6. **Fixed 32-cell feasibility rate.** The rate was 32/32 at Layer 1 and
   32/32 at Layer 2. The full cohort had 38 contexts at each layer, with
   38/38 feasible assignments at both layers.
7. **Solver and validator mismatches.** The corrected run recorded 0 of 76
   mismatches across structural validation, policy validation, requirement
   checks, hard-constraint reports, and set-tier parity. The first model had a
   field-name defect. It searched only for names ending in `Resistance` and
   missed direct fields such as `defensiveFire` and `defensiveLife`. The defect
   was corrected before the accepted result.
8. **Incremental layer complexity.** Layer 1 covers base gear, set tiers, and
   resistance floors. Layer 2 adds conditional component and augment choices.
   Layer 2 adds 988 variables, 1,012 constraints, and 492,329 nonzeros over
   Layer 1. Its mean solve time rises from 1.79 s to 1.90 s, while its mean
   total path rises from 3.84 s to 4.65 s. Layer 3 attributes, Layer 4 skill
   legality, and Layer 5 devotion feasibility were not tested.
9. **Production dependency recommendation.** Do not add HiGHS or another
   solver dependency yet. The next milestone must define a reviewed backend
   boundary, compare integration options, and specify fallback behavior. The
   prototype used an ephemeral `uv` environment, not production linkage.
10. **ALNS disposition.** ALNS remains `UNPROVEN`. Do not run its global
    adequacy gate with the old feasibility path. A future test must destroy a
    restricted subset, ask the kernel or a specialized solver to repair it,
    validate the resulting complete `Build`, and then evaluate it.
11. **Search Space Compiler disposition.** Keep it deferred. Presolve,
    propagation, and variable fixing from a future kernel can show whether a
    separate compiler has independent value.
12. **Next milestone.** Design and integrate a narrow production gear and
    defensive kernel with a reviewed backend boundary, solver-backed
    restricted repair, solver-to-`Build` parity tests, and typed fallback
    behavior. Do not start that milestone in M24-E3.

## Evidence limits

The E2 cohort uses synthetic bounded policies and contexts. It tests the
translation and validator boundary, but it does not represent the full user
policy space or style-quality space. Layer 2 selected no addons in the broad
cohort. Necessity fixtures show that a real set tier and a legal component can
be required, but they do not prove that every production case needs Layer 2.

The E1 count of 22/25 is source-level model-family coverage only. It is not a
runtime coverage percentage, a solver-readiness percentage, or validator
completeness. Damage conversion, practical DPS, and survival metrics remain
outside the kernel study. The prototype has no attribute, skill, devotion, or
quality model.

The E0 meter makes raw work visible, but legacy `SearchEngine::evals_used()`
budgets remain partial for fast allocator work. Wall time is a separate
performance measure. The E2 times do not claim a comparison with the old
initializer under identical process isolation.

## Architecture boundary

The long-term boundary is:

```text
SearchProblem -> Constraint Kernel -> feasible complete Build
SearchProblem -> gdmm Evaluator -> quality result
                         \            /
                          Search Controller
```

Private `PartialState` values can be incomplete or infeasible. The evaluator
and archive accept only ordinary complete canonical `Build` values.
Explicit structural legality does not require full evaluator calls when the
rule is already expressible by explicit model constraints. Evaluator-dependent
hard floors remain outside the kernel until parity evidence supports a narrow
representation.

The production search boundary remains:

```text
BuildSkeleton
    -> existing specialized construction and repair
    -> ordinary complete Build
    -> central legality
    -> BuildPolicy
    -> existing search and evaluator
```

The kernel is a feasibility and restricted-repair component. It does not
encode practical DPS, rotation scheduling, proc renewal, crit math, nonlinear
resistance reduction, full conversion behavior, target-by-execution quality,
survival objectives, or archive objectives.

## Reproducibility

Primary E0 evidence is `work-accounting.md`. Primary E1 evidence is
`constraint-extraction.md`. Primary E2 evidence is
`constraint-solver-prototype.md`. Raw commands, environment data, corrected
model counts, case rows, generated specs, validation results, and necessity
fixtures remain under `constraint-solver-prototype/`.

M24-E3 stops here. No production `ConstraintKernel` integration is authorized
by this report.
