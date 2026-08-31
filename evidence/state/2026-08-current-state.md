# gdmm current state and architecture decision

Date: 2026-08-30  
gdmm commit: `7e17659a20ba4892bf2a55fd8c3755e3f80abee9`  
PoB reference: `v2.67.0`, commit `784225016257cf598be3f2d16e12543ec036de43`

## Decision

### M24 checkpoint — 2026-08-31

M24-A is complete on the integration tree: commit `beaa9699d0c621cc49e3a393df4346cf8cbd9da8`
adds opt-in search telemetry and preserves normal search behavior when telemetry
is disabled. M24-B is blocked. The generic bounded-initializer candidates
produced no feasible incumbent in the fixed 32-cell cohort or the three-seed,
30-second Grenado run, so their initializer settings, defaults, and ordering
changes were not retained. Evidence is in `evidence/m24/stage-a.md` and
`evidence/m24/stage-b.md`.

The current decision is STOP: do not start another M24 intervention or
milestone until a new evidence-backed proposal defines an acceptance path for
producing a feasible incumbent.

gdmm already has a broad evaluator and a complete command-line optimizer workflow.
Its largest current limit is not the raw unsupported-field count.

The main product limits are:

1. Full-scale search often spends its complete budget before it creates one feasible incumbent.
2. Some reachable headline mechanics remain unsupported or incompletely registered in confidence.
3. Each command rebuilds state that an interactive comparison workflow needs to retain.
4. The existing gear paths do not exhaustively search joint base, affix, and addon changes.
5. Survival output is useful, but several defensive mechanics remain absent or approximate.

The next search intervention must target feasible initialization.
Do not start with a general Search Space Compiler.
The evidence does not yet identify a broad compiler as the correct abstraction.

After the initialization slice, implement `EvaluationSession` as the next architecture milestone.
It has clear user value and fits the existing typed delta and cache work.

Mechanics work must stay demand-led.
Close Onslaught consumers, pure retaliation streams, cooldown refresh, DoT modifier chance, and player-scaling pets when they affect active product cases.

Do not rationalize the test suite by count alone.
The current inventory does not show test volume as a product blocker.

## Scope and method

This review used code as the primary source for gdmm capability claims.
It did not use `ROADMAP.md` as a capability source.

The review used:

- source inspection at the pinned gdmm commit.
- the installed-data coverage command.
- current release benchmark runs.
- the retained full discovery funnel.
- a fresh bounded Onslaught funnel run.
- current test listings.
- PoB source and official issue history.

No production code changed during this review.
No evaluator fixture was repinned.
No live owner evidence was invented.

The installed data cache fingerprint was:

```text
34936f79f93df501cdedb1fcfca6e366bc50d9984b485a88f5f69a60e0697fa2
```

The current owner sheet comparison still lacks fresh live evidence.
This limits sheet-parity claims, but it does not block this architecture review.

## What gdmm supports today

### Capability matrix

| Capability | CLI surface | Implementation entrypoint | Tests | Evidence and confidence | Known limit |
|---|---|---|---:|---|---|
| Data parsing and model import | `dev census`, `dev index`, `dev coverage`, `resolve`, `map-tags` | [`parse_arz`](../../crates/gd-data/src/arz.rs#L175), [`parse_arc`](../../crates/gd-data/src/arc.rs#L253), [`build_item_db`](../../crates/gd-model/src/items.rs#L1562) | 45 data and 318 model tests | ARZ, ARC, items, skills, devotions, and vocab are parsed. Current coverage has zero unclassified fields. | Release loads report field debt only when audit output is enabled. Mechanic support remains field-specific. |
| Save import and ownership | `import-save`, `inventory-build`, save and roll tools | [`parse_save`](../../crates/gd-model/src/save.rs#L186), [`InventorySnapshot::from_save`](../../crates/gd-model/src/inventory.rs#L406) | Model and CLI save tests | v4 and v11 saves are represented. v5 and v11 transfer stashes are represented. Physical identity and exact rolls are retained. | `import-save` imports one active build. `inventory-build` is required for all owned sources. |
| Static evaluator | `build`, `rerank`, `dev validate`, `dev ledger` | [`Evaluator::evaluate_target`](../../crates/gd-evaluator/src/build.rs#L3402) | 196 evaluator tests | This is the authoritative static scoring path. Confidence is mechanic-specific. | Current live sheet parity is unresolved. Several reachable mechanics remain unsupported. |
| Incremental fold and delta | No direct command | [`BuildDelta`](../../crates/gd-evaluator/src/delta.rs#L58) | Delta slice tests | Attributes, gear, skills, and devotions have typed mutations and partial refolds. | There is no session owner. Target and execution changes sit outside one dependency model. |
| Search | `search` | [`SearchEngine::run`](../../crates/gd-search/src/search.rs#L3058) | 242 search tests | Coordinate, ALNS, optimize, and subsystem modes share evaluator machinery. | Search is heuristic outside small exact fixtures. Shortlists can exclude useful combinations. |
| Existing-build improvement | `improve` | [`improve`](../../crates/gd-cli/src/main.rs#L4343), then `SearchEngine::run` | More than 40 CLI cases, plus search tests | Baseline-relative policy and change budgets are compiled and enforced. | Every invocation reconstructs the model, baseline, policy, and caches. |
| Addon-only optimization | `optimize` | [`SearchEngine::run_optimize`](../../crates/gd-search/src/search.rs#L3144) | CLI and search optimize tests | Components, augments, and relic completion bonuses can change while the build stays fixed. | It does not jointly change base gear or affixes. |
| Build discovery | `discover`, `dev skeletons`, `dev funnel` | [`generate_skeletons`](../../crates/gd-model/src/skeleton.rs#L129), [`discover::run`](../../crates/gd-cli/src/discover.rs#L113), [`funnel_over`](../../crates/gd-cli/src/funnel.rs#L408) | Skeleton and funnel tests | Attacker, caster, channel, and pet skeletons feed a staged funnel. | Weapon requirements stay unknown in generated skeletons. Most stage-one cells do not complete initialization. |
| Owned one-slot gear advice | `swap --stash`, `swap --general` | [`run_swap_with_repair_beam`](../../crates/gd-cli/src/gearswap.rs#L192) | 26 gear and oracle tests, plus CLI tests | Base-item replacement is exact inside the selected physical ownership pool and policy. | It does not synthesize a different affix instance that the player does not own. |
| Owned two-slot gear advice | `swap --pairs` | Same gear-swap path | Pair and oracle tests | Physical copies, rolls, source, set effects, and bounded repair are preserved. | The production pass is capped. The owner run skipped 2,801 pairs. The complete oracle is computationally unsuitable. |
| Affix and addon mutations | `improve --only ...`, `optimize` | [`BuildDelta` gear mutators](../../crates/gd-evaluator/src/delta.rs#L310) | Improve, affix, and addon tests | Existing legal records can be represented and evaluated. | Joint ring, medal, affix, component, and augment search is not exhaustive. |
| Target profiles | Target flags and ensemble options | [`TargetProfile`](../../crates/gd-model/src/damage.rs#L72) | Target and ensemble tests | Eight named presets plus explicit target statistics are available. | Presets are assumptions, not encounter simulations. Archived target JSON loses pack size and radius. |
| Execution profiles | `--execution-profile`, profile matrices | [`ExecutionProfile::preset`](../../crates/gd-model/src/execution.rs#L41) | 39 rotation tests plus CLI matrix tests | Perfect, practical, relaxed, burst, and sustained modes are available. | Profiles are fixed values. No live session retains several selected profiles. |
| Rotation | Rotation flags on build, explain, and search | [`evaluate_rotation_targets`](../../crates/gd-rotation/src/lib.rs#L1217) | 39 rotation tests | Cooldowns, channels, charges, movement, energy, filler, and modeled proc streams are deterministic. | Low-health, low-mana, on-equip, and unknown triggers remain unsupported. |
| Survival | Scenario and survival objective flags | [`evaluate_survival`](../../crates/gd-survival/src/lib.rs#L2226) | 27 survival tests | Six scenarios report time to withstand, sustain, burst, DoT pressure, dodge, block, and circuit breakers. | This is not an encounter simulator. CC, healing, and several defensive mechanics are absent or approximate. |
| Confidence | Printed in build, explain, improve, and funnel output | [`ConfidenceReport`](../../crates/gd-evaluator/src/confidence.rs#L156) | 23 evaluator cases plus CLI and funnel tests | Unsupported headline terms block trusted ranking. Approximate terms stay visible. Relative cancellation is supported. | Confidence is an ordinal status. It is not an error interval or proof of game parity. |
| Explanations | `why`, `explain`, `dev ledger`, `dev mutate` | [`why_stat`](../../crates/gd-cli/src/main.rs#L9239), [`build_report`](../../crates/gd-search/src/ablation.rs#L1445), [`fold_sources`](../../crates/gd-evaluator/src/ledger.rs#L88) | 11 ablation tests plus CLI tests | Folded sources, damage ledgers, ablations, and mutations are attributed and checked. | Explanation state is rebuilt after a run. It is not incrementally retained. |
| Pareto archive | `--front`, `front`, diverse search | [`Archive::insert_diagnosed`](../../crates/gd-search/src/archive.rs#L939), [`run_diverse_search`](../../crates/gd-search/src/diverse.rs#L1236) | Archive, diverse, and persistence tests | The archive uses eight dimensions. Typed views select two to four dimensions. | Ordinary search inserts restart-final candidates, not every evaluated candidate. |
| Persistence and cache | Front files, study checkpoints, journals, inventory envelopes | [`EvalCache`](../../crates/gd-evaluator/src/cache.rs#L1), [`durable_io`](../../crates/gd-search/src/durable_io.rs#L33) | Cache, durable I/O, and study tests | Fold, score, and ledger caches verify exact identity. Checkpoints and archives use atomic writes. | Evaluator caches are local and in memory. Diagnostic journals are write-only streams. |

Key acceptance records support the code matrix:

- [mechanics matrix](../../docs/mechanics-matrix.md) and [field audit](../m23/mech-fields.md).
- [damage fidelity](../m23/a2-dps-fidelity.md) and [confidence wiring](../m23/a3-confidence-wiring.md).
- [save and transfer parsing](../m23/transfer-stash-parser.md).
- [delta and cache evidence](../m23/p1p2-hashing-snapshots.md).
- [discovery acceptance](../m23/wave7-discovery.md).
- [owned gear validation](../m23/post-gear-validation-report.md).
- [execution profiles](../m23/wave4-execution-profiles.md).
- [survival evidence](../m23/survivalcorr.md).

### Product interpretation

The project is already an evaluator, existing-build optimizer, and new-build funnel.
It is not globally exact.

“Owned one-slot gear is exact” has a narrow meaning.
It means exact evaluation of every eligible physical replacement under the selected ownership policy.
It does not mean exact synthesis of all possible affix and addon combinations.

The current system can represent the user's known ring and medal changes.
It cannot guarantee discovery of that joint change through the current bounded paths.
Owned mode also needs the exact improved physical instances to exist in an ownership source.

## Actual unsupported mechanics

### Current installed-data census

The current `dev coverage` run reported:

```text
1,401 supported fields
2,758 ignored fields
228 unsupported fields
0 unclassified fields
```

This replaces the stale “335 unknown fields” summary.
The 228 fields are explicit debt, not unexplained input.

Field count still does not measure product risk.
One common editor field can be harmless.
One rare damage multiplier can change the frontier.

### Reachability and ranking risk

| Priority | Mechanic | Player reachable | Discovery reachable | Corpus evidence | Headline effect | Current boundary | Ranking risk |
|---:|---|---|---|---|---|---|---|
| 1 | Onslaught combo consumers | Yes | Yes | Nine generated Onslaught skeletons. Two reached the retained final stage. | About 15% damage per consumed stack in current evidence | Rotation models a generator-only subset. It covers generation, equal caps, expiry, successful-generation refresh, and a fingerprint-bound weapon gate. Static scoring and all consumer behavior remain unsupported. | Very high for Onslaught cooldown builds. Confidence blocks trusted ranking. |
| 2 | Pure retaliation attack streams | Yes | Yes | `retaliationGlobalChance` occurs on six records. A retaliation archetype exists. | Can be the main damage source | RATA is included in ordinary skill hits. The pure retaliation stream has no evaluator caller. Global chance is read but unused. | Very high. This gap is not registered as strongly as Onslaught. |
| 3 | Cooldown and duration refresh | Yes | Possible | Six `Skill_RefreshCooldown` records in the current template census | Can multiply cooldown-caster rate | Fields remain explicit unsupported debt. Rotation has no reset stream. | High for Grenado and other cooldown builds. |
| 4 | DoT modifier chance | Yes | Yes | Six named `offensiveSlow*ModifierChance` families are classified as debt | Can change a DoT headline | Direct modifier chance uses expected value. DoT modifier chance does not. | High for affected DoT builds. |
| 5 | Player-scaling pets | Yes | Yes | 1,243 `PetPlayerScaling` records in the current census | Can be the main damage source | Standard pet OA, crit, speed, and lifetime exist. Player-stat inheritance and some lifecycle rules do not. | High for mines, totems, and other player-scaling pets. |
| 6 | Repeated secondary effects | Yes | Yes when the node is allocated | 102 unsupported records across 16 secondary templates in retained evidence | Can be a large repeated damage source | Simple radius and chain riders fold once. Drop, orbit, tether, fork, and on-kill timing stay unsupported or approximate. | High, but limited to affected nodes. |
| 7 | Auto-cast trigger streams | Yes | Yes | 1,940 auto-cast grants in retained grant evidence | Often material | Several attack, crit, and defensive triggers exist. Defensive rates use encounter assumptions. Static buff streams remain incomplete. | Medium to high. Most uncertainty is visible. |
| 8 | Low-health and low-mana states | Yes | Possible | 29 `Skill_PassiveOnLifeBuffSelf` records in the current census | Can define a specialized build | Low-health proc triggers fail closed. Low-health passive buffs stay inactive at full life without an equivalent headline warning. | High for specialized builds. Low-health passive confidence needs review. |
| 9 | `augmentAllLevel` | Yes | Yes | Historical evidence contains 55 to 64 records | Skill levels can change a ranking | Per-skill maps cannot express “all skills.” | Medium to high. Counts need a fresh focused census. |
| 10 | CC and CC resistance | Yes | Yes | Broad field presence | Usually supporting | Most CC effects are explicit debt. Survival excludes CC by policy. | Low for current DPS goals. High only for a CC target. |
| 11 | Healing, reflection, contagion, and enemy-resource effects | Yes in narrow cases | Possible | Explicit unsupported groups | Usually supporting or scenario-specific | Parsed and classified, but not evaluated as complete systems. | Low to medium until a selected build depends on them. |
| 12 | Geometry, editor, animation, and level plumbing | Mostly no | Records appear | Large ignored population | No intended headline effect | Deliberately ignored | Low for current single-target optimization. |

The confidence reducer is not the main problem.
It correctly takes the worst registered component.
The remaining risk is missing component registration.

Pure retaliation attacks and inactive low-health passive buffs need a confidence audit.
They can under-rank a build without the same clear boundary as Onslaught.

## Where search spends work

### Telemetry boundary

Current telemetry measures:

- initialization and ALNS wall time.
- ALNS iterations and candidates.
- infeasible generated candidates.
- per-operator uses, evaluations, and time.
- archive projection skips.
- evaluator cache requests and hits.
- final archive size.

It does not measure:

- rejection reason for every proposal.
- hashing time as a separate category.
- mutation time as a separate category.
- proposal diversity before archive insertion.
- irrelevant evaluations.
- front improvement time for every evaluated candidate.

Any claim about those missing categories remains unproven.
The current run proves initialization starvation.
It does not measure proposal rejection, proposal diversity, or a complete CPU split.

### Reduced archetypes

The release benchmark used ALNS with two seeds and the built-in one-second and ten-second points.

| Archetype | Exact optimum by 1 s | Feasible runs | Unique front entries | 1 s eval/s | 10 s eval/s | Main observation |
|---|---:|---:|---:|---:|---:|---|
| Grenado | Yes | 100% | 1 | 576,611 | 627,167 | Exact-skill repair produced almost all nested evaluations. |
| WPS | Yes | 100% | 1 | 603,779 | 656,332 | Reduced search was complete before the first report point. |
| AAR channeler | Yes | 100% | 1 | 592,793 | 625,306 | Reduced search was complete before the first report point. |
| Pet | Yes | 100% | 1 | 817,587 | 874,199 | All repair classes reported no objective improvement after initialization. |
| DoT | Yes | 100% | 1 | 574,233 | 608,398 | Skill repairs contained the only material improvements. |
| Retaliation | Yes | 100% | 1 | 621,896 | 698,660 | The fixture tests RATA, not a complete pure-retaliation stream. |

These fixtures validate small exact spaces.
They do not represent current full-scale search difficulty.

Repair “failure” means no objective improvement.
It does not mean an invalid build.
The reduced runs reported failure rates from 95% to 100% after they had already reached the optimum.

In the pet run, `skills_exact` used 9,168,937 evaluator requests.
`skills_greedy` used 883,155.
All other repairs used about 14,000 requests or fewer.

This proves that nested skill repair can dominate evaluator request count.
It does not prove that skill repair is the full-scale bottleneck.

### Full-scale Grenado

The real-data benchmark used the installed data and the current ALNS path.
The harness ran its one-second, ten-second, and sixty-second points.

| Budget | Best reported score | Feasible | ALNS iterations | Eval/s |
|---:|---:|---:|---:|---:|
| 1 s | none | No | 0 | 18,397 |
| 10 s | 2,247 | No | 0 | 14,014 |
| 60 s | 17,393 | Yes | 0 | 7,013 |

The first feasible result arrived at 60 seconds.
The aggregate run contained 581,178 evaluator requests and one archive entry.
It entered no ALNS iteration.

Cache use was also weak at this scale:

```text
fold:   43,672 hits / 94,130 requests
score:  18,998 hits / 573,302 requests
ledger: 0 hits / 0 requests
evicted: 570,817 entries
```

The benchmark runs its time points in parallel on isolated single-thread search pools.
This is the harness contract, but it can add shared-cache and CPU pressure.
The result is decisive only at the architectural level.
Initialization consumed every budget before ALNS began.

### Broad discovery

The retained full funnel contains 513 generated skeletons.
Its first stage allowed 30,000 evaluations per skeleton.

| Stage | Cells | Non-empty | Main loss |
|---|---:|---:|---|
| Initial sweep | 513 | 33 | 480 budgets expired before one restart completed |
| Survivor pass | 24 | 23 | One structural-validator failure |
| Final pass | 12 | 11 | One structural-validator failure |

Every empty first-stage cell reported:

```text
0 candidates generated
0 constraint-infeasible candidates
evaluation budget expired before restart completion
```

This is not an ALNS rejection problem.
ALNS did not receive a candidate in those cells.

A fresh bounded run tested all nine Onslaught skeletons in its first two stages.
It used 300, 600, and 1,000 evaluation budgets with a two-second cell limit.
It finished in 39.49 seconds.

Six skeletons reached the final-stage input.
All 24 tested cells were empty.
Every cell expired before one restart completed and generated zero candidates.

The retained larger run shows that Onslaught is reachable:

| Masteries | Stage-one DPS | Final DPS | Confidence |
|---|---:|---:|---|
| `[1, 10]` | 13,765 | not retained | Approximate |
| `[2, 10]` | 36,147 | 82,717 | Approximate |
| `[5, 10]` | 42,743 | 117,179 | Approximate |

Those rankings are not trusted because consumer behavior remains unsupported.

### Search conclusion

Current evidence ranks search waste as follows:

1. Feasible initialization and restart completion.
2. Nested exact skill-repair work after initialization begins.
3. Evaluator cache churn in real-data search.
4. Unknown proposal ordering and neighborhood quality after a feasible incumbent exists.

Do not infer a general Search Space Compiler from this result.
First build the smallest bounded initializer that creates a feasible incumbent early.
Add proposal-level telemetry before changing candidate ordering or neighborhoods.

Required telemetry for the next search decision:

- one counter for each pre-evaluation rejection.
- wall time for mutation, legality repair, hashing, fold, score, and archive work.
- unique proposal hashes before evaluation.
- time and evaluation count for each front improvement.
- initializer phase and pool-size counters.
- reason and cost for each initializer failure.

## Path of Building comparison

### Study pin and sources

This review used the official PoB Community Fork at
[`v2.67.0`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/releases/tag/v2.67.0).
The release commit is
[`784225016257cf598be3f2d16e12543ec036de43`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/commit/784225016257cf598be3f2d16e12543ec036de43).

Primary code sources include:

- [`Build.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/Build.lua).
- [`CalcSetup.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/CalcSetup.lua).
- [`CalcPerform.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/CalcPerform.lua).
- [`Calcs.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/Calcs.lua).
- [`CalcDefence.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/CalcDefence.lua).
- [`CompareTab.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Classes/CompareTab.lua).
- [`ConfigOptions.lua`](https://github.com/PathOfBuildingCommunity/PathOfBuilding/blob/v2.67.0/src/Modules/ConfigOptions.lua).

### Calculation state and recomputation

PoB stores a build as mutable XML-backed application state.
It includes the passive tree, items, skills, conditions, and saved comparison sets.

The main calculation flow is:

```text
load or mutate build
-> initialize calculation environment
-> merge modifier databases
-> calculate defence
-> calculate offence
-> aggregate Full DPS
```

PoB reuses player, enemy, minion, skill, and modifier state.
It has explicit invalidation flags and output revisions.
It does not use a general dependency graph.

Many comparisons still run the full pipeline with selected state reused.
Temporary mutation and global caches make invalidation difficult to reason about.

### Comparison calculator and Power Report

PoB's comparison calculator evaluates controlled one-change overrides.
Examples include one item replacement, one passive node, one condition, or one skill group.

Power Report evaluates marginal passive-node and path effects.
It restricts candidates by eligibility, distance, and duplicate modifier keys.
It does not perform arbitrary multi-node or multi-item optimization.

Official issues report minute-scale scans and user-interface stalls:

- [#6074](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/6074) requests reachability and point filters.
- [#3006](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/3006) reports slow or failed Power Reports.
- [#5903](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/5903) reports related interface cost.

Power Report supports eligibility filters and duplicate-effect caching.
It does not validate a general search-space compiler for gdmm.

### Full DPS

PoB calculates skills separately and combines selected groups into Full DPS.
The aggregator applies category-specific sum and maximum rules.
It includes player, minion, mirage, direct, DoT, poison, impale, and culling terms.

This is not an encounter event simulation.
It is a configured aggregation policy.

gdmm must keep offence decomposed by source and assumption.
Do not replace the current ledger with one opaque Full DPS value.

### Defence

PoB calculates a broad static defence model.
It includes resistances, conversion, armor, avoidance, block, suppression, recovery, hits to die, and estimated survival time.

It does not simulate movement, boss decisions, encounter scripts, or player decisions.
Its result depends on configured enemy damage and condition assumptions.

Official issues expose common aggregate-metric risks:

- [#4124](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/4124) asks for damage-type EHP.
- [#1668](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/1668) reports armor and max-hit errors.
- [#2078](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/2078) reports hit-count rounding discontinuity.
- [#3089](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/3089) asks for real monster inputs.
- [#9756](https://github.com/PathOfBuildingCommunity/PathOfBuilding/issues/9756) reports a preset mismatch with observed damage.

gdmm can adopt broader named defence outputs.
It must retain target profiles, damage-type detail, and explicit assumptions.
Do not add one unexplained EHP objective.

### Architecture mapping

| PoB concept | gdmm equivalent | Stronger side | Disposition |
|---|---|---|---|
| Mutable XML build state | Typed `Build` and `BuildSkeleton` | gdmm typing, PoB editing workflow | Keep gdmm model. Add a session owner. |
| Modifier and skill caches | Fold, score, and ledger caches | PoB cache breadth, gdmm identity checks | Use session-owned caches with typed invalidation. |
| Misc comparison calculator | `BuildDelta` | PoB mature workflow, gdmm immutable deltas | Adopt the workflow through `EvaluationSession`. |
| Compare tab | Future live comparison view | PoB user experience | Adopt named before-and-after comparisons. |
| Power Report | Search and impact scans | PoB candidate filters | Adopt only measured filters. Do not copy the scanner. |
| Full DPS | `BuildResult` offence outputs | gdmm provenance potential | Keep decomposed contributions. |
| Configuration options | Target and execution profiles | gdmm typed profiles | Add visible assumption provenance. |
| `CalcDefence` | Survival report | PoB mechanic breadth, gdmm bounded semantics | Add named metrics. Avoid one opaque scalar. |
| Global mutable cache | Evaluator-local caches | gdmm safety | Do not copy PoB global mutation. |
| Output revisions | Future session revisions | Same need | Add typed revision domains. |

### PoB conclusion

The strongest transferable PoB pattern is:

```text
baseline build
-> explicit mutation
-> selective recalculation
-> named comparison
-> visible assumptions
```

This validates `EvaluationSession`.
It does not decide the current search initializer problem.

## Test inventory

The review ran test listing commands only.
It did not delete, merge, or repin tests.

| Package | Test functions |
|---|---:|
| `gd-data` | 45 |
| `gd-model` | 318 |
| `gd-evaluator` | 196 |
| `gd-rotation` | 39 |
| `gd-survival` | 27 |
| `gd-search` | 242 |
| `gd-cli` | 210 |
| Total | 1,077 |

Other counts:

```text
full nextest profile: 1,072 runnable tests
fast nextest profile: 1,003 tests
intentional ignores: 5
workspace documentation tests: 0
```

The 69-test fast/full difference contains live-data and long-budget cases.
Some name-pattern counts overlap.

The largest families are:

- model policy, items, validation, skills, and roll handling.
- evaluator build, confidence, quality, ensemble, and ledger behavior.
- search pipeline, archive, diverse search, benchmark, item pools, and ablation.
- CLI routing, gear swap, funnel, study, and integration behavior.

Related families test different boundaries.
Examples include physical pools, inventory envelopes, save round trips, and live-data acceptance.

The audit found no duplicate production evaluator or search path.
It also found no evidence that test runtime or maintenance is the current product bottleneck.

`TESTING.md` and older architecture text contain stale counts.
Refresh those counts during the next documentation change.
Do not delete tests only to reduce the number.

## What limits gdmm today

### Evidence-ranked bottlenecks

| Rank | Limit | Evidence | Product effect |
|---:|---|---|---|
| 1 | Feasible search initialization | Full-scale Grenado used 60 seconds before one feasible result. It entered zero ALNS iterations. The full funnel lost 480 of 513 cells before one restart completed. | Discovery and broad new-build search spend most budgets before the adaptive search begins. |
| 2 | Inner search-space quality after initialization | Known ring and medal changes can exist outside current bounded joint paths. Exact-skill repair dominates reduced evaluator requests. Proposal telemetry remains incomplete. | Existing-build advice can miss valuable coupled changes. Later search quality remains hard to diagnose. |
| 3 | Reachable headline mechanic gaps | Onslaught, pure retaliation, cooldown refresh, DoT modifier chance, and player-scaling pets affect selected builds. | Rankings can be blocked or distorted in narrow but important cohorts. |
| 4 | Interactive and incremental workflow | Each CLI command reconstructs state. `BuildDelta` and evaluator caches have no session owner. | Comparisons are slow to compose. A future UI has no mutation backbone. |
| 5 | Survival mechanic breadth | The current report has useful scenarios and decomposition. PoB supports more static defence terms. | Defensive advice is less complete than offensive advice. |
| 6 | Evaluator throughput and cache churn | Real search reported 7,013 to 18,397 evaluations per second with heavy eviction. Initialization, not one evaluation, consumed the budget. | Performance matters, but raw evaluator speed is not the first proven limit. |
| 7 | CLI and documentation coherence | Commands overlap in user purpose. Current test counts and some state text are stale. | Discoverability and maintenance suffer, but optimizer correctness does not. |
| 8 | Test-suite size | 1,077 functions are grouped by real seams. No duplicate implementation was found. | No measured current product effect. |

## Milestone disposition

| Candidate | Expected user value | Evidence of need | Cost | Risk and dependency | Disposition |
|---|---|---|---|---|---|
| Search Space Compiler | Earlier feasible builds and less irrelevant work | Initialization starvation is proven. A general compiler is not. | High | High risk of duplicating pool, policy, and legality logic. Needs proposal telemetry. | **Later.** First implement a narrow bounded initializer and measure it. |
| EvaluationSession | Fast repeated comparisons, a better CLI workflow, and a UI backbone | `BuildDelta`, caches, profiles, and archives exist but have no state owner. PoB validates this workflow. | Medium to high | Must define typed invalidation and preserve immutable baseline identity. Depends on no new evaluator semantics. | **Recommended after the initializer slice.** |
| Mechanics coverage | Trustworthy ranking for affected builds | Several reachable headline gaps are proven. Most ignored fields are irrelevant. | Variable | Broad work can consume time without product value. Needs build-led scope and evidence. | **Now only for active blockers.** No broad sweep. |
| PoB-inspired defence metrics | Better defensive comparison and clearer trade-offs | Current survival is useful but narrower than PoB. Aggregate EHP has known failure modes. | Medium to high | Requires target-specific semantics and provenance. Current mechanics gaps limit accuracy. | **Later.** Add named metrics, not one EHP scalar. |
| CLI cleanup | Easier use and less command overlap | Search, improve, optimize, swap, and explain form a complex surface. | Medium | Renaming can break scripts. `EvaluationSession` can provide a cleaner core first. | **Later with EvaluationSession.** |
| Test rationalization | Lower maintenance only if duplicate or slow families exist | Current inventory shows related seams, not obvious waste. | Low to medium | Deletion can remove acceptance evidence. Runtime data is missing. | **Do not start.** Refresh counts and measure runtime first. |

## Recommended sequence

1. Add proposal and initializer telemetry without changing evaluator semantics.
2. Build the smallest bounded initializer that returns a feasible incumbent early.
3. Re-run full-scale Grenado and a stratified discovery cohort.
4. Decide if a broader Search Space Compiler still has measured value.
5. Implement `EvaluationSession` with typed deltas and session-owned caches.
6. Add demand-led mechanics only when a selected build reaches them.
7. Expand named survival outputs after the current offence and session work is stable.

The bounded initializer is a search correction, not a new evaluator.
It must reuse the current policy, repair, validation, and scoring machinery.

`EvaluationSession` must own:

```text
current Build
compiled BuildPolicy
folded target-independent state
selected TargetProfile values
selected ExecutionProfile values
cached evaluations
current Pareto and comparison state
```

It must apply typed operations such as:

```text
change one skill rank
swap one devotion
equip one owned item
change one component
move attribute points
change an execution profile
change a target profile
```

Only affected dependency domains may be invalidated.
Do not use global mutable calculator state.

## Deferred work

- Current owner sheet reconciliation, pending minimum owner evidence.
- Complete Onslaught consumer semantics, pending engine or controlled evidence.
- Pure retaliation stream wiring and confidence registration.
- Cooldown and duration refresh semantics.
- DoT modifier chance semantics.
- Player-scaling pet inheritance.
- Full theoretical affix and addon search.
- Broad survival calibration.
- General constraint programming.
- A general Search Space Compiler.
- Test deletion or suite consolidation.

This review does not define the next implementation checkpoint in detail.
Use this decision as the input to that checkpoint.
