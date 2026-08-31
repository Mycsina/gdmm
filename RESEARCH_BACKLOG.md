# Research backlog

Items parked by the M23 spec, section 14. They are fun research for
later. They do not block the optimizer.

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
| Solver backend selection | Deferred to the production design milestone. E2 used HiGHS `1.15.1` in an ephemeral environment and added no dependency. |
| Solver-backed restricted repair | Next milestone. Repair must return a complete canonical `Build` or a typed failure. |
| ALNS adequacy gate | Deferred. ALNS remains `UNPROVEN` until feasibility uses solver-backed repair. |
| Search Space Compiler | Deferred. Measure independent value after kernel presolve and propagation exist. |
| Feasibility beam fallback | Deferred. Require specific greedy or kernel failures that multiple partial states resolve. |
| Corpus seed discovery | Optional warm start only. It is never a discovery prerequisite. |
| Attribute, skill, and devotion kernel layers | Deferred. Expand only after the gear and defensive layer passes parity and cost review. |
