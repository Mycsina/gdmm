# gdmm research backlog

Backlog items are intentionally **not active tasks**.

| Item | Note |
|---|---|
| Exact absolute celestial TTW | The survival model stays a generic battle model. One fight never defines scores. |
| Perfect boss attack reconstruction | Requires capture evidence beyond product need. |
| Full strict-audit disposition | P0-D found many unclassified fields on the player-build surface. Keep them visible until each field has an evidence-based disposition. |
| Full-build DPS calibration | The remaining capture residual needs owner evidence. Do not fit an unexplained multiplier. |
| Survival calibration | Scenario magnitudes need real encounter captures. Relative ranking is the first useful gate. |
| Observed roll corpus | Current saves do not prove the complete roll distribution. More live observations are required. |
| Inverse item seed search | Searching for an exact PRNG seed is out of scope. |
| General CP-SAT solver | Not a goal. Existing subsystem solvers stay fast paths. |
| 5D+ hypervolume optimization | Hypervolume stays a benchmarking diagnostic. Product fronts stay 2-4D. |
| Perfect save byte reconstruction | Beyond product need. gd-save targets the recommendation loop, not byte-perfect rewrites. |
| Full weapon-swap optimization | Weapon-swap state stays out of the inner optimizer. |
| Full GrimTools differential campaign | Requires owner-provided builds and in-game direction checks. |
| Every unsupported obscure skill mechanic | Handle each one when the product meets it. Do not pre-build. |

## M24 deferred architecture work

| Item | Current disposition |
|---|---|
| Monolithic full-build constraint model | Rejected for now. Use a hybrid kernel with specialized skill and devotion solvers. |
| Solver backend selection | M25 uses maintained `highs` `2.4.0` / `highs-sys` `1.15.0` behind the backend trait. Revisit only with a measured replacement need. |
| Solver-backed restricted repair | Implemented for Layer-1 base gear. Repair returns a complete canonical `Build` or a typed failure. |
| ALNS global adequacy | The bounded gate found `CONTROLLER-FAIL` for independent destroy/repair selection. Compatible scheduling is selected for constrained `improve`, but global quality and real cross-start sensitivity remain unproven. The M27 improve study stopped before LNS because the corpus lacks a third honest feasible start. |
| Search Space Compiler | Deferred. Measure independent value after kernel presolve and propagation exist. |
| Feasibility beam fallback | Deferred. Require specific greedy or kernel failures that multiple partial states resolve. |
| Corpus seed discovery | Optional warm start only. It is never a discovery prerequisite. |
| Attribute, skill, and devotion kernel layers | Deferred. Expand only after the gear and defensive layer passes parity and cost review. |

## M27 topology dispositions

| Item | Current disposition |
|---|---|
| Real-start sensitivity for constrained `improve` | Waiting for a third genuine fixed-policy feasible real start, or owner approval to repair Family C. Do not call LNS broad or local-only from the stopped study. |
| Multi-start portfolio for `discover` | Supported at the tested objective and archive level. The study retained 11 pooled members from 57 entries after normal Pareto replay. Keep the portfolio independent from controller research. |
| Macro or hierarchical search | Deferred. M27 did not establish a need; revisit only after the blocked improve study or a specific discover structural gap. |
| EvaluationSession | Blocked until real-start sensitivity is resolved. |
## Existing research backlog

Each item has a promotion trigger. Agents must not pull an item into milestone scope merely because it is interesting.

| Item | Why parked | Promotion trigger |
|---|---|---|
| General Search Space Compiler | Initialization is the proven current search failure; broad candidate irrelevance is not yet proven dominant. | M24-D/post-init telemetry shows irrelevant pools dominate proposals/runtime or block traversal. |
| Alternative global search algorithm | ALNS global adequacy is unproven, not disproven. | M24-D shows persistent basin separation or accepted-move starvation after reliable feasible starts. |
| General CP-SAT | Full objective is highly nonlinear and existing exact subsystem solvers already cover useful bounded domains. | A clearly isolated constraint-heavy subproblem has a measurable exact-solver advantage. |
| Full survival calibration | Scenario model is useful for relative ranking; encounter-perfect calibration has high owner-evidence cost. | Product decisions are repeatedly wrong because scenario magnitude, not missing mechanic support, is the cause. |
| Perfect boss attack reconstruction | Beyond current product need. | Named encounter mode becomes a product goal. |
| PoB-style broad defence metrics | Valuable, but search/session have higher current leverage. | EvaluationSession exists and current defensive mechanic gaps are sufficiently bounded. |
| Full theoretical affix/addon search | Existing owned/local gear paths are bounded and exhaustive global pair search is computationally unsuitable. | A user workflow requires theoretical crafting/farming advice and candidate generation can be bounded safely. |
| Exact item seed inversion | High effort, low product leverage. | Exact seed synthesis becomes a supported save/crafting workflow. |
| Perfect save byte reconstruction | Recommendation loop does not need byte-identical rewriting. | Save-writing interoperability requires it. |
| Full weapon-swap optimization | Secondary set greatly enlarges state/action space. | Real target builds routinely depend on weapon swaps and single-set advice is materially wrong. |
| Full GrimTools differential campaign | Owner/community build corpus and game-direction checks are expensive. | A release-candidate evaluator needs broader external validation. |
| Every unsupported obscure mechanic | Raw field count is not product risk. | Mechanic appears in a real/corpus/discovery candidate with headline relevance. |
| Test-suite consolidation | 1k+ tests are not currently a measured product/runtime blocker. | CI/runtime/maintenance profiling shows material duplicate cost or unstable families. |
| 5D+ hypervolume product optimization | Product fronts are intentionally query-selected 2-4D. | A concrete workflow cannot be expressed with 2-4 selected axes + constraints. |
| Exact absolute celestial TTW | One fight does not define the generic survival score. | A named-encounter simulator becomes a product requirement. |
