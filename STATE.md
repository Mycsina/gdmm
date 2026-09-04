# gdmm current state

This is the short current-state cockpit.

Do not put historical narrative here. Historical semantic changes belong in `OPTIMIZER_PROGRESS.md`; detailed acceptance belongs in evidence.

## Identity

- Integration branch: `m23/integration`
- Last architecture snapshot: `evidence/state/2026-08-current-state.md` (source snapshot dated 2026-08-30)
- M24-A telemetry: accepted
- M24-B initializer attempt: closed negative
- M24-C constructive initializer: closed negative
- M24-E constraint-kernel study: accepted hybrid architecture
- M25 production hybrid constraint kernel: Layer 1 and restricted repair accepted
- M26 repair composition boundary: accepted
- M26 ALNS adequacy gate: `CONTROLLER-FAIL` for independent destroy/repair
  selection; global ALNS quality and cross-start seed sensitivity remain
  unproven
- M26-C controller decision: constrained `improve` uses compatible joint
  actions with uniform scheduling. Adaptive ALNS and UCB are not retained as
  product controllers.
- M27 improve real-start study: `RESOURCE-LIMITED`; the retained 12-cell run
  was censored by work caps and used protocol-invalid old A/B inputs. Its raw
  `LOCAL-ONLY` label is superseded. No topology conclusion is valid.
- M27 discover portfolio study: `PORTFOLIO-SUFFICIENT` at the tested
  objective/archive level. The fixed matrix has 30/30 feasible distinct
  starts and 60/60 completed cells. See `evidence/m27/`.
- M26-D data identity/drift preflight: waiting for reviewed fixture refresh;
  installed `steam-build-24825149` / fingerprint `689b...` differs from the
  `24512838` and `24619876` pins. No repin or search study started. See
  `evidence/m26d/data-drift-preflight.md`.
- Current owner live sheet reconciliation: waiting for the exact three-state capture
- Current test-suite size is not a measured product blocker

The active agent must refresh commit/test-count facts from the working tree rather than trusting this file for volatile numbers.

## Product state

gdmm already provides:

- direct game/save/ownership ingestion;
- typed build/game model;
- static and rotation-aware evaluation;
- execution and target profiles;
- confidence/provenance/ledger;
- BuildPolicy and baseline-relative budgets;
- `improve` and subsystem-restricted optimization;
- Pareto projections/change cost;
- owned one-slot and bounded two-slot gear advice;
- discovery funnel;
- explanation/ablation;
- durable search/front artifacts.

The system is useful but not globally exact.

## Current primary problem

Full-scale search has historically failed to obtain a feasible incumbent early enough.

M24-A established that initialization, not ALNS iterations, dominated the failing full-scale path.

M24-B did not solve this.

M24-C did not solve that question. Do not reopen greedy, beam, or corpus
initializer tuning. M24-E moves feasibility into an explicit optimization
plane, while keeping evaluator-dependent quality in the evaluator.

## M24-E evidence

The bounded HiGHS prototype produced validator-feasible assignments for 38/38
contexts at Layers 1 and 2, including 32/32 on the fixed cohort. Grenado
reached a validator-feasible build in 3.82 seconds at Layer 1 and 4.59 seconds
at Layer 2 on the recorded host. The contexts and policies were synthetic and
bounded; Layer 2 selected no addons in the broad cohort. E1's 22/25 value is
source-level model-family coverage, not a runtime or solver-readiness claim.

The production boundary is gear, defensive totals, and restricted resource
repair behind a replaceable backend. The Layer-1 service uses `highs` 2.4.0
(`highs-sys` 1.15.0) and central validation plus `CompiledBuildPolicy` remain
authoritative. Skills, devotions, DPS, rotation, survival, conversion quality,
and archive scoring remain outside the kernel. Layer-1 acceptance passed 38/38
contexts and the Grenado restricted repair changed only Head while passing all
authoritative gates.

## Search architecture status

- Exact/local subsystem solvers: high confidence within their declared scopes.
- Feasible initializer: constructive experiments closed negative; replacement
  feasibility architecture is the production Layer-1 hybrid kernel.
- Hybrid constraint kernel: Layer-1 gear, defensive/resource floors, and
  restricted repair implemented behind a replaceable backend.
- ALNS as local/portfolio search: supported by reduced fixtures.
- ALNS as global full-build search: **unproven** and deferred until
  solver-backed repair exists.
- Constrained `improve`: a feasible incumbent enters compatible LNS
  neighborhoods. The controller samples the currently applicable actions
  uniformly. Real start sensitivity is still unmeasured.
- `discover`: remains a separate raw-search problem. The expected next design
  is a multi-start skeleton portfolio with local improvement underneath.
- General Search Space Compiler: not currently justified.
- Macro/hierarchical search: plausible if M24-D shows basin sensitivity.
- General CP-SAT: non-goal unless a future bounded subproblem clearly benefits.

## M26-C controller closure

Compatible joint actions are valid and useful. Their real costs are
heterogeneous, about 0.3 to 60 seconds. The owner action profile completed
275/276 actions; 91/275 produced distinct builds and 35/275 improved an
incumbent. The controller comparison found no reason to retain adaptive
selection: its median gain versus uniform was -24.89% with 2/4 wins. UCB's
median gain was -11.87% with 1/4 wins. Neither met the predeclared improvement
threshold.

The selected constrained `improve` architecture is:

`feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling`.

This does not establish globally adequate LNS. The only remaining `improve`
question is real start sensitivity: whether materially different feasible real
starts reach comparable strong fronts or remain in separate basins. Do not
answer that in this checkpoint. Stop adaptive-controller research and do not
rerun the comparison. Keep `discover` separate and do not make it depend on
future controller research.

## M27 search-topology checkpoint

The bounded `improve` real-start study ran all 12 requested cells, but it is
`RESOURCE-LIMITED`. Eleven cells reached the 2,000 full-evaluator cap and
Family A seed 73 reached the 20,000 allocator-probe cap. The raw report called
these cells `completed` because it checked only the wall limit; the corrected
runner gives work caps precedence.

The run also used old `[50,0]` source-derived or materialized A/B fixtures, not
the requested genuine `[50,50]` real-save inputs. Its provisional
`LOCAL-ONLY` result is superseded and cannot support a basin or global-search
conclusion. Family C is now retained separately as
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`: one Main Hand augment change
raises Pierce from 77 to 85, with source identity and rolls preserved. See
`evidence/m27/improve-start-sensitivity-correction.md`.

The next evidence, if authorized, is action-family cost profiling or a revised
realistic raw-work budget with correct inputs. Do not rerun the matrix in this
checkpoint. EvaluationSession remains blocked under the current milestone
order.

The bounded `discover` portfolio study completed 60/60 matched cells from
30/30 feasible distinct starts across five structural families. Fifty-four
cells improved. The pooled archive replay processed 57 entries, accepted 12,
and retained 11 final members after normal Pareto domination. The corrected
decision is `PORTFOLIO-SUFFICIENT` at the tested objective and archive level.
Channel and Devouring Swarm entries were dominated in the pooled archive. The
Bloody Pox result has a specific finalization or harness defect and a local
search failure signal. It is not evidence that the family is absent.

This checkpoint does not claim globally adequate LNS. It does not reopen
controller research. `discover` uses a multi-start skeleton portfolio with
the proven local improvement engine below it. No production discover default
changed. No GA, macro search, larger MILP domain, Search Space Compiler, or
EvaluationSession was added.

The separate M26-D drift preflight records installed build `24825149` and
fingerprint `689b...` against older live-data pins. It preserves old fixture
provenance and waits for a reviewed refresh. It does not repin fixtures or
change evaluator or search semantics.

## M26 repair composition boundary

The first bounded solver-backed repair preflight found a composition gap. The
kernel requirements gate runs before the existing attribute repair. A Head
replacement that needs 100 strength is therefore rejected before attribute
repair can make it legal. This is a repair representation problem, not
evidence about ALNS quality.

The two-slot and four-slot synthetic transitions passed. Two full Grenado
scopes also passed all authoritative gates. The +skill specialized path passed
independently, but it did not exercise a kernel-produced base candidate.

The strict kernel repair path remains unchanged. A separate composition path
allows a solver-produced base assignment to enter the existing addon,
attribute, and skill stages when the request and compiled policy permit them.
Only strength, dexterity, and intelligence deficits can defer. Level
requirements remain kernel failures. The final path runs complete canonical
validation, policy, requirements, constraint-report, and set-parity gates.

Focused M26-B tests cover the requirement trap, frozen attributes, level
requirements, and stage authorization. The corrected ALNS study found five
`NonGearDestroyScope` failures and no repaired kernel candidate in the natural
real-Grenado cells. A fixed-scope control repaired all 32 scheduled attempts
and accepted two improving four-slot candidates. This identifies independent
destroy/repair selection as a controller failure, not a global ALNS verdict:
the limits differed, the four-slot result repeated a deterministic repair, and
cross-start seed sensitivity remains unmeasured. See
`evidence/m26/alns-controller-final.md`.

The eventual gate must answer:

1. Does ALNS make legal, distinct, accepted moves?
2. Are results strongly dependent on the initial feasible basin?
3. Can the operator portfolio cross known coupled valleys?
4. Is proposal waste dominated by invalid repair, duplicate proposals, or irrelevant candidate pools?

Outcomes:

- **PASS** -> keep ALNS as outer coordinator; proceed to EvaluationSession.
- **LOCAL-ONLY** -> design macro/hierarchical neighborhoods; retain ALNS inside basins.
- **CONTROLLER-FAIL** -> independent destroy/repair selection does not expose
  the healthy kernel neighborhood; global ALNS quality remains unproven.
- **IRRELEVANT-POOL BOTTLENECK** -> only then reconsider a Search Space Compiler.

## Demand-led mechanics lane

Current architecture snapshot ranks these headline gaps highly:

- Onslaught consumers;
- pure retaliation streams;
- cooldown/duration refresh;
- DoT modifier chance;
- player-scaling pets;
- selected repeated secondary effects;
- low-health/low-mana confidence registration;
- `augmentAllLevel`.

Do not sweep them all.

Implement only when an active product case needs them or a confidence hole can mis-rank a build.

## Owner-evidence lane

Owner evidence is non-blocking for unrelated work.

Current known blocker:

- three-state live capture for current sheet reconciliation.

If owner evidence exposes a headline evaluator bug, pause only the affected product work and perform the smallest evidence-backed correction.

## Documentation truth

- `SYSTEM.md`: stable architecture.
- `STATE.md`: current intent/checkpoint.
- `ROADMAP.md`: near-future decisions.
- `docs/INVARIANTS.md`: contracts.
- `docs/EPISTEMIC_PROTOCOL.md`: evidence/supersession.
- `OPTIMIZER_PROGRESS.md`: history, not current-state orientation.
- historical ROADMAP/task files are archival and must not drive current work.
