# gdmm invariants

These invariants apply to feasibility, evaluation, and search changes.

## Build boundary

1. Private optimization states can be partial or infeasible.
2. The evaluator and archive consume complete canonical `Build` values only.
3. Every solver assignment must translate to an ordinary `Build` before the
   central validator, policy checks, evaluator, or archive.
4. The central validator remains authoritative. A solver model must record a
   mismatch instead of weakening or bypassing the validator.

## Feasibility and quality

5. Explicit structural legality does not require full evaluator calls when
   explicit model constraints already decide the rule.
6. Evaluator-dependent hard floors remain outside the constraint kernel until
   parity evidence supports a reviewed representation.
7. Constraint-kernel objectives establish feasibility or a bounded repair.
   They do not claim product quality.
8. Practical DPS, rotation behavior, proc renewal, conversion, target
   execution, and survival quality remain evaluator concerns.

## Policy and search

9. `CompiledBuildPolicy` defines the permitted subset after game legality.
10. ALNS is a replaceable search controller. It is not the feasibility
    mechanism and remains `UNPROVEN` until solver-backed repair is tested.
11. Constructive initializer experiments are closed negative. No beam fallback
    is implicit or unconditional.
12. Search operators preserve the ordinary boundary:

    ```text
    BuildSkeleton -> construction -> complete Build -> legality -> policy
    -> existing search and evaluator
    ```

## Measurement and evidence

13. Raw work categories remain separate. Wall time is a separate measure.
    Legacy `SearchEngine::evals_used()` is partial for fast allocator work
    until a later budget migration.
14. E1's 22/25 value is source-level model-family coverage only. It is not
    runtime coverage, solver readiness, or validator completeness.
15. Synthetic prototype contexts and policies do not establish full user or
    quality coverage.
16. Evidence keeps old claims and records supersession. It does not repin
    fixtures without a stated semantic reason.
