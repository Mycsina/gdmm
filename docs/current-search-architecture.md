# Current search architecture

## Purpose

This document is the source of truth for every agent that works on the
optimizer after this audit. It describes the search and evaluation machinery
as it exists in the code today. Planning documents are known to be stale.
This document is not.

Every subsystem below gets one of four marks:

- READY: works and is maintained.
- PARTIAL: works with known gaps.
- STALE DOC ONLY: documented but not implemented as described.
- MISSING: does not exist.

All line numbers refer to the worktree at the time of this audit.

## 1. SearchConfig

### What it is

The configuration of one search run. It lives at
`crates/gd-search/src/search.rs:202`. The default value lives at
`crates/gd-search/src/search.rs:350`.

### Public interface

- `classes: [u8; 2]` — the two masteries.
- `main_skill: Option<String>` — the damage source.
- `objective: Objective` — the search objective. The enum lives at
  `crates/gd-search/src/search.rs:54`:
  - `Dps` — single-target DPS.
  - `Balanced` — weighted product of DPS and survival ratios against a
    baseline (`crates/gd-search/src/search.rs:61`).
  - `Ensemble` — the target-ensemble aggregate.
  - `Clear` — the aggregated clear score.
  - `Survival` — the scenario survival score.
  - `Diverse` — one diverse chain's scalarization.
- `baseline` — the values the `Balanced` objective normalizes against
  (`crates/gd-search/src/search.rs:31`).
- `constraints: BuildConstraints` — the viability requirements.
- `level`, `enemy_*` — the character and target setup.
- `beam_width`, `timeout`, `top_n`, `seed`.
- `roll_mode` — the stat roll mode for evaluation
  (`crates/gd-search/src/search.rs:232`).
- `skill_budget`, `attribute_budget`, `devotion_budget` — benchmark scoping.
- `rotation: Option<RotationConfig>` — rotation mode when set.
- `search_mode: SearchMode` — `Coordinate` (default), `Alns`, or `Optimize`
  (`crates/gd-search/src/alns.rs:22`).
- `archive: Option<ArchiveConfig>` — the Pareto archive when set.
- `diverse: Option<DiverseSink>` — the diverse-chain hook when set.
- `initial_build: Option<Build>` — the warm-start seed.
- `init_budget_seconds` — the warm-up budget cap.
- `locked_items: Vec<LockSpec>` — the gear locks.
- `item_pool: Option<HashSet<String>>` — the owned-gear restriction.
- `policy: Option<CompiledBuildPolicy>` — M23 B1: the compiled build
  policy (canonical IDs only, baseline-anchored). `None` (the default)
  means unrestricted: the search behaves exactly as pre-Wave-2. B1
  defines the type and the compile path
  (`gd_model::build_policy`); nothing in the search reads the field yet.
  Enforcement is B2.

### What it does NOT do

There is no per-skill or per-slot policy (the type exists; enforcement is
B2). There is no change budget against a baseline. There is no execution
profile. These are future work.

### Existing tests

Search tests build `SearchConfig` directly
(`crates/gd-search/src/search.rs:5995` and later). The benchmark library
scopes budgets through it (`crates/gd-search/src/bench.rs:342`).

### Aliases

None. `SearchConfig` is the one configuration type for a search.

### Mark

READY.

## 2. Warm-start seeding

### What it is

A search can start from an injected build instead of a random init. The
field is `SearchConfig::initial_build` (`crates/gd-search/src/search.rs:278`).

### Semantics

In ALNS mode, restart 0 uses the injected build as its starting incumbent.
It skips the coordinate warm-up (`crates/gd-search/src/search.rs:2265`).
The injected build passes `spend_remaining`, skill legalization, devotion
legalization, and the gear-lock force-equip before it enters the loop
(`crates/gd-search/src/search.rs:2275`). Injection cannot bypass the chain's
constraints. The seed applies to restart 0 only.

In `Optimize` mode the same field carries the spec build, and the whole
search is fixed around it (`crates/gd-search/src/search.rs:1719`).

The study runner uses the same mechanism for warm-start lineages. Each
budget step injects the previous step's best build and caps the init at
`min(60 s, 20% of the incremental budget)`
(`crates/gd-cli/src/study/runner.rs:25`).

The CLI flag is `--init-build` (`crates/gd-cli/src/main.rs:2144`).

### What it does NOT do

Injection does not fix any state. Skill points, devotions, gear, and
attributes can still move. It is a starting point, not a constraint.

### Existing tests

- `alns_starts_from_the_injected_incumbent`
  (`crates/gd-search/src/bench.rs:4300`) — injects the exhaustive optimum and
  proves the chain seeded from it.
- `seeded_restarts` counting in the ALNS stats block
  (`crates/gd-search/src/search.rs:2271`).
- Study budget and checkpoint tests
  (`crates/gd-cli/src/study/budget.rs:138`,
  `crates/gd-cli/src/study/checkpoint.rs`).

### Aliases

`initial_build`, `init_build` (CLI flag), and the study's `seeded_from`
mechanism are the same concept.

### Mark

READY.

## 3. BuildConstraints

### What it is

The build viability requirements. It lives at
`crates/gd-evaluator/src/quality.rs:120`. The evaluation result is the
`ConstraintReport` in the same file.

### Semantics

The constraints cover:

- resistance floors, overcap requirements, and overcap ceilings.
- life, DA, armor, and absorption floors.
- button burden: rotation buttons, ground-targeted buttons, movement skill
  requirement, and APM.
- the legacy active-skill range, marked DEPRECATED and mapped onto the
  legacy count (`crates/gd-evaluator/src/quality.rs:133`).
- energy: sustained deficit allowance, burst window, recovery time.

The overcap ceiling is a soft penalty, not a violation
(`crates/gd-evaluator/src/quality.rs:243`).

The search enforces the constraints through the rank. Feasible builds always
outrank infeasible ones (`RankKey`, `crates/gd-search/src/search.rs:744`).
The constraint report is memoized per canonical build hash
(`crates/gd-search/src/search.rs:427`). Gear-lock violations fold into the
report as hard violations (`crates/gd-search/src/search.rs:1524`).

### What it does NOT do

It does not express per-skill or per-slot restrictions. It does not express
change budgets. It does not express required or forbidden skills. These are
future work.

### Existing tests

19 tests in `crates/gd-evaluator/src/quality.rs`. Search-side tests cover
the feasibility-first ranking (`crates/gd-search/src/search.rs:5995`).

### Aliases

None. `ConstraintReport` is the one report type.

### Mark

READY.

## 4. Gear locks

### What it is

Hard requirements on equipped base items. A lock is a name fragment plus a
count (`LockSpec`, defined at `crates/gd-model/src/build_policy.rs`,
re-exported as `gd-search::search::LockSpec` since M23 B1). A build
satisfies the lock when at least `count` equipped items' base names
contain the fragment. The list lives in `SearchConfig::locked_items`
(`crates/gd-search/src/search.rs:294`). B1 absorbed the type into the
policy module; B2 routes `locked_items` through `BuildPolicy` — the
compiled gear policy carries `legacy_locks` — so the CLI lock arguments
compile into the one policy.

### Semantics

The lock is enforced in four places:

1. Init force-equips matching items, highest item level first
   (`force_equip_locks`, `crates/gd-search/src/search.rs:963`).
2. Destroys skip locked slots (`clear_slot`,
   `crates/gd-search/src/search.rs:2942`).
3. The gear beam re-decides locked slots from a fragment-filtered pool.
   A locked item is replaced only by another item matching the same
   fragments (`crates/gd-search/src/search.rs:4009`).
4. The constraint report marks builds that lose a locked piece infeasible
   (`crates/gd-search/src/search.rs:1524`).

The oracle restores any locked slot it touches
(`crates/gd-search/src/search.rs:3471`). Set repair never overwrites a
locked slot (`crates/gd-search/src/search.rs:5206`).

A lock fragment that matches no base item is an error before the search
starts (`validate_locks`, `crates/gd-search/src/search.rs:5464`). Under an
item pool, the match set is the owned records only. A lock the stash cannot
satisfy fails closed. Since P0-E, non-player-usable records never count as
lock matches (a lock that only matches NPC gear fails closed too), and
force-equip never places one.

### What it does NOT do

Locks constrain base item names only. Affixes, components, augments,
attributes, skills, and devotions stay free.

### Existing tests

- `lock_violations_gate_feasibility_and_name_the_fragment`
  (`crates/gd-search/src/search.rs:8979`).
- `item_pool_lock_validation_fails_closed_outside_the_pool`
  (`crates/gd-search/src/search.rs:6232`).
- Lock survival through destroy and set repair
  (`crates/gd-search/src/search.rs:9092`, `:9231`).
- Live-data locked search tests
  (`crates/gd-search/src/search.rs:8026`).

### Aliases

`locked_items`, `LockSpec`, `lock_violations`, and the CLI flag
`--lock-item` are the same concept. Since B1, `LockSpec` lives in
`gd_model::build_policy` (re-exported by `gd-search::search`) and the
compiled gear policy carries `legacy_locks` — one definition, one
representation, no second lock type.

### Mark

READY.

## 4b. Player-item eligibility (P0-E)

### What it is

The rule that decides which gear records are player-usable. It lives in
`gd-model` (`ItemDb::is_player_usable`, built by `build_item_db` in
`crates/gd-model/src/items.rs`), and the search consumes it through
`ItemDb::by_slot`: non-player-usable records stay in `by_path` (imports
resolve, validation diagnoses with `ViolationCode::NonPlayerItem`) but
never enter `by_slot`, so every consumer of the slot pools — the gear beam,
the ALNS gear repairs, the attrs+gear oracle, set repair, force-equip, and
lock resolution — inherits the boundary from one place.

### Semantics

A gear record is player-usable iff it lives in the game's item namespace
(`records/items/`, `records/endlessdungeon/items/`,
`records/storyelements/rewards/`) or some non-dev record references it
outside the actor-appearance fields (`default*Piece` on creature records).
This is evidence-backed: 16 of the 203 `records/creatures/npcs/npcgear/*`
records are legitimate enemy drops (faction shoulders, Kymon's nemesis
shield, the Black Legion captain's focus, joke weapons), and 414
`records/items/*` white bases have zero references yet drop legitimately —
so neither a path prefix nor a pure reference rule works; the boundary is
namespace plus loot-bearing reference. It is a direct-reference scan, not a
recursive loot-table resolution (the installed data contains no item
reachable only through a reference chain). Full evidence:
`evidence/m23/p0e-item-eligibility.md`.

### What it does NOT do

It does not resolve loot sources recursively, vendors, quest rewards, or
crafting graphs; it does not change evaluation semantics (a legal build
evaluates exactly as before).

### Existing tests

- `items::tests::player_eligibility_excludes_unreferenced_actor_gear_and_keeps_referenced_drops`
- `items::tests::player_eligibility_keeps_the_item_namespace_and_sandbox_references_do_not_count`
- `validation::tests::non_player_item_is_flagged_with_the_specific_code`
- `search::tests::locks_ignore_non_player_usable_items_and_fail_closed_when_only_npc_gear_matches`
- `search::tests::set_repair_never_equips_non_player_set_members`
- Live-data gates: `player_eligibility_pools_exclude_npc_only_records_live_data`
  (gd-search) and `spec_with_npc_only_item_fails_validation_with_the_specific_diagnostic_live_data`
  (gd-cli).

### Aliases

None. `is_player_usable` is the one predicate; the M22 `item_pool`
restriction is an orthogonal per-search owned-gear filter.

### Mark

READY.

## 5. Exact skill allocator

### What it is

The skill, mastery, and attribute allocator. It lives in
`crates/gd-search/src/allocator.rs`. The skill allocator is
`SkillAllocator` (`crates/gd-search/src/allocator.rs:101`). The attribute
allocator is `AttributeAllocator` (`crates/gd-search/src/allocator.rs:1198`).

### Semantics

For skills and mastery bars: a seeded beam of allocations, refined by greedy
local search. Every candidate move is evaluated exactly by the evaluator.
Move types: single-skill moves (+1, to breakpoint, to max, to zero), sibling
shifts on the main line, exclusive swaps, and mastery unlocks
(`crates/gd-search/src/allocator.rs:7`). Legality covers the point budget,
hard caps, mastery prerequisites, the one-exclusive rule, the active-skill
range, and gear requirements.

For attributes: exhaustive enumeration of every legal distribution of the
budget, each evaluated exactly. That is a global optimum by construction
(`crates/gd-search/src/allocator.rs:24`).

The allocator is deterministic given a seed. Refine mode narrows the scans
for later coordinate passes (`crates/gd-search/src/allocator.rs:122`).

The search calls it in every coordinate pass
(`crates/gd-search/src/search.rs:4681`). The ALNS repair pool uses it as a
repair operator.

### What it does NOT do

Skill allocation is a strong local search, not a proven global optimum.
Only attributes are enumerated exhaustively. The allocator does not choose
masteries (the classes are fixed by config). It does not allocate devotions.

### Existing tests

6 tests in `crates/gd-search/src/allocator.rs`. The benchmark harness
compares the allocator against exhaustive enumeration on small instances
(`crates/gd-search/src/bench.rs:2607`).

### Aliases

`SkillAllocator`, `skills_exact`, and `repair_skills_exact` are the same
machinery. `AttributeAllocator` and `attributes_exact` are the same
machinery.

### Mark

READY.

## 6. Devotion final-layout search

### What it is

The search over devotion star allocations. It runs on the search engine:
`devotions_beam` (`crates/gd-search/src/search.rs:4746`).

### Semantics

Two phases:

1. A growing beam that only adds constellations. Requirements must be met
   by the affinity pool of the already-allocated constellations
   (`crates/gd-search/src/search.rs:4756`).
2. A final-layout search with add, remove, and swap moves, seeded from the
   growing beam's result (`crates/gd-search/src/search.rs:4886`).

A remove is legal only when the remaining layout is legal as a final
layout. The completed-constellation self-support rule applies. A swap
removes a dependency-critical constellation and adds a replacement in one
move.

Candidates are deduplicated with a transposition table keyed by the
allocated star set. Dominance pruning drops a layout that grants a subset
of another layout's stats at equal or higher cost
(`crates/gd-search/src/search.rs:5077`).

Legality is shared with the validator through `DevotionRules`
(`crates/gd-model/src/devotions.rs`). The budget is 55 points by default.

The ALNS repair pool uses the same function as the `devotions` repair
operator.

### What it does NOT do

It does not co-search gear or skills. It does not choose proc bindings
(binding is a rotation-side decision). It can legally spend less than the
budget.

### Existing tests

- `crossroads_color_variants_can_be_picked_together`
  (`crates/gd-search/src/search.rs:6874`).
- `add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete`
  (`crates/gd-search/src/search.rs:6952`).
- `real_data_layout_search_smoke_live_data`
  (`crates/gd-search/src/search.rs:8026`).
- 5 tests in `crates/gd-model/src/devotions.rs`.

### Aliases

The `DevotionHasher` in `crates/gd-model/src/devotions.rs:158` is a distinct
Zobrist hasher, not a search. `devpath.rs` builds ordered construction and
respec sequences from a legal final layout
(`crates/gd-model/src/devpath.rs`). It is not the layout search and it is
not a duplicate.

### Mark

READY.

## 7. ALNS destroy and repair operators

### What it is

The whole-build destroy and repair loop. The operators live on the search
engine. The adaptive controller lives in `crates/gd-search/src/alns.rs`.

### Semantics

Six destroy operators (`crates/gd-search/src/search.rs:2175`):

- `random_slots` — 2-4 random gear slots.
- `resist_deficit` — slots contributing least to resistance deficits.
- `set_package` — one complete set package.
- `skill_branch` — one invested skill plus its modifiers, and sometimes the
  tree's mastery bar.
- `devotion_region` — 1-3 random constellations.
- `components_augments` — addon-bearing slots.

Eleven repair operators (`crates/gd-search/src/search.rs:2192`):

- `constraint_first` — re-pick affixes and addons on deficit slots.
- `set_completion` — complete sets present in the build.
- `skills_exact` — the exact skill allocator.
- `skills_greedy` — DPS-biased randomized reconstruction.
- `devotions` — the devotion final-layout search.
- `gear_beam` — the slot beam.
- `attributes` — the exact attribute allocator.
- `energy` — drop the most expensive skill on energy deficit.
- `button_burden` — zero excess button skills on burden deficit.
- `attrs_gear_joint` — the joint attribute and gear oracle.
- `farmability_repair` — re-pick affixes for low farm cost.

The controller owns weighted roulette selection, segment-based weight
updates, SA-style temperature acceptance, and per-operator measurement
(`crates/gd-search/src/alns.rs:554`). A direction bias modulates the
roulette at selection time (`crates/gd-search/src/alns.rs:622`).

After a destroy, the candidate is legalized before any repair runs
(`crates/gd-search/src/search.rs:2398`). Destroyed skill points and
devotions are re-invested legally.

### What it does NOT do

The loop never changes the class pair. It makes no global optimality claim.
The iteration cap is 20,000 per restart (`crates/gd-search/src/search.rs:2209`).

### Existing tests

2 tests in `crates/gd-search/src/alns.rs`. Search-side tests cover deadline
behavior and operator determinism (`crates/gd-search/src/search.rs:7067`,
`:7116`). The benchmark measures the loop on instances with known optima
(`crates/gd-search/src/bench.rs`).

### Aliases

None. The module header at `crates/gd-search/src/alns.rs:2` says "six
destroys, nine repairs". That count is stale. The code has eleven repairs.
See the inconsistencies section.

### Mark

READY.

## 8. BuildDelta

### What it is

The incremental build evaluation. It lives at
`crates/gd-evaluator/src/delta.rs:58`.

### Semantics

One `BuildDelta` folds a build as four slices: character, gear plus sets,
skills, and devotions. A mutation marks only the affected slices dirty.
`fold()` recomputes only the dirty slices and recombines them in the full
path's order (`crates/gd-evaluator/src/delta.rs:161`).

The mutators cover attributes, mastery, classes, skill points, every gear
layer, devotion constellations, stars, and the main skill
(`crates/gd-evaluator/src/delta.rs:240`).

The gear slice recomputes a gear-granted skill-level map. The skill slice
stays clean when that map is unchanged
(`crates/gd-evaluator/src/delta.rs:172`).

`evaluate_targets` mirrors the full evaluator path over the incremental
base (`crates/gd-evaluator/src/delta.rs:352`).

### What it does NOT do

It does not run the rotation scheduler. The result carries
`rotation: None` (`crates/gd-evaluator/src/delta.rs:476`). It does not run
the validator. It does not do proc binding.

### Existing tests

4 tests in `crates/gd-evaluator/src/delta.rs`. The fuzz harness checks the
incremental path against the full fold. The ablation report verifies every
delta against a full re-evaluation.

### Aliases

None. `BuildDelta` is the only incremental fold.

### Mark

READY.

## 9. EvalCache

### What it is

The evaluation memo caches. They live at `crates/gd-evaluator/src/cache.rs`.
The type is `EvalCache` (`crates/gd-evaluator/src/cache.rs:191`). The cache
lives inside the `Evaluator` and is shared by every worker of a search.

### Semantics

Three tiers:

- fold cache: whole-build evaluations, keyed by the canonical build hash,
  main skill hash, target list hash, and character config hash
  (`crates/gd-evaluator/src/cache.rs:124`).
- score cache: fast-path scores over a caller-pre-folded base
  (`crates/gd-evaluator/src/cache.rs:144`).
- ledger cache: damage ledgers (`crates/gd-evaluator/src/cache.rs:157`).

Every hit is verified against the exact build signature. A hash collision
can only cost a missed reuse, never a wrong result. The caches are bounded
with FIFO eviction. Default capacities are 4096, 8192, and 2048 entries.
The exhaustive solver uses a disabled cache.

### Known gap

The keys do not include the roll mode. The keys do not include the imported
slot rolls. Both change evaluation results. The evaluator carries both as
mutable state (`crates/gd-evaluator/src/build.rs:178`). A search sets the
roll mode on its evaluator (`crates/gd-search/src/search.rs:819`). A cache
shared across two roll modes can serve a stale result. The same gap exists
in the constraint-report memo, which is keyed by the build hash alone
(`crates/gd-search/src/search.rs:427`).

This is the cache identity problem the next audit task owns.

### Existing tests

5 tests in `crates/gd-evaluator/src/cache.rs`, including base verification
and FIFO eviction.

### Aliases

None. The constraint-report memo is a separate small cache, not a second
`EvalCache`.

### Mark

PARTIAL.

## 10. Canonical build hashes

### What it is

The deterministic build hashes and signatures. They live at
`crates/gd-evaluator/src/hashes.rs`.

### Semantics

The full hash covers attributes, skills, gear, devotions, and the main
skill path, in a fixed order (`crates/gd-evaluator/src/hashes.rs:308`).
Subsystem hashes cover the parts the evaluator can fold independently. The
gear hash is Zobrist-style and incrementally updatable per slot
(`crates/gd-evaluator/src/hashes.rs:237`). The devotion hash tags duplicate
selections so they never cancel (`crates/gd-evaluator/src/hashes.rs:253`).

Collisions are resolved by comparing the exact signature list
(`BuildSig`). The hashes back the eval caches, the archive dedup, and the
constraint-report memo.

Separate hashing exists for study files: canonical JSON SHA-256 hashing in
`crates/gd-cli/src/study/canonical.rs` and lineage fingerprints in
`crates/gd-cli/src/study/lineage.rs`.

### Known gap

The full hash does not include the imported slot rolls (`Build::rolls`) or
the roll mode. Both change evaluation results. Two structurally identical
builds with different imported rolls hash identically. This is the cache
identity problem the next audit task owns.

### Existing tests

7 tests in `crates/gd-evaluator/src/hashes.rs`, including order invariance
and Zobrist composability. 3 tests in
`crates/gd-cli/src/study/canonical.rs`.

### Aliases

`full_hash`, `build_signature`, and the archive's hash dedup are the same
concept. The study's canonical JSON hash is a different scheme for
different files.

### Mark

PARTIAL.

## 11. Pareto archive

### What it is

The epsilon-dominance archive over eight dimensions. It lives at
`crates/gd-search/src/archive.rs`. The type is `Archive`
(`crates/gd-search/src/archive.rs:310`).

### Semantics

The eight dimensions are dps, clear, survival, burst, energy, buttons, apm,
and farm (`crates/gd-search/src/archive.rs:74`). Buttons, apm, and farm are
minimized. The rest are maximized. Each dimension has a default epsilon.

Insertion maps a point to a grid cell. A point is rejected when an archive
member's cell dominates its cell. A point removes members whose cell it
dominates. One representative survives per cell, chosen by highest dps.
Semantic duplicates are rejected by the canonical build hash. Insertion is
order-independent.

The search inserts every restart-final feasible build. The hook is the same
in coordinate and ALNS mode (`crates/gd-search/src/search.rs:2066`,
`:2574`).

Selection presets (`crates/gd-search/src/archive.rs:636`):

- `dps` — the dps extremum.
- `balanced` — the weighted selection with min-max normalization. This is
  the knee point. `KNEE_SMOOTHING` bounds each dimension's influence
  (`crates/gd-search/src/archive.rs:157`).
- `celestial-killer` — max dps with survival at or above 30 s.
- `campaign-clear` — max clear with survival at or above 60 s.
- `survivalist` — max survival.

The CLI writes the front as JSON. The `gdmm archive` command renders it.

### What it does NOT do

It has no capacity bound. The bounded variant lives in the diverse shared
archive. It has no change-cost dimension and no baseline-relative
dimension. The dimension set is fixed at eight.

### Existing tests

18 tests in `crates/gd-search/src/archive.rs`, including order-independence
and rejection categories.

### Aliases

The "weighted best" and the "knee" are the same function (`weighted_best`,
`crates/gd-search/src/archive.rs:525`). "Front", "archive", and "Pareto
set" mean the same thing here.

### Mark

READY.

## 12. Diverse search

### What it is

The parallel multi-objective search. Several chains with different
scalarizations write into one shared archive. It lives at
`crates/gd-search/src/diverse.rs`.

### Semantics

Nine canonical chains run in parallel
(`crates/gd-search/src/diverse.rs:141`): pure dps, pure clear, pure
survival, dps with a survival floor, clear with a survival floor,
low-complexity, low-farm, a random Dirichlet draw, and an
epsilon-constrained combination. Extra chains draw random weight vectors.

Each chain's scalarization scores `(value - reference) / epsilon` per
dimension (`DiverseScalar`, `crates/gd-search/src/search.rs:97`).

The shared archive (`SharedArchive`, `crates/gd-search/src/diverse.rs:381`)
adds a hard entry cap with eviction, an evicted history, a recent-insert
window, periodic checkpoints, and an optional journal. The cap policy is
arrival-order dependent. The archive's own invariants are not.

The hypervolume is the exact Lebesgue measure over the configured dimension
subset against a reference declared before the run
(`crates/gd-search/src/diverse.rs:991`). The exact implementation is
limited to four dimensions (`crates/gd-search/src/diverse.rs:109`). The
default subset is dps, survival, clear.

The entry point is `run_diverse_search` (`crates/gd-search/src/diverse.rs:1112`).
The CLI wires it through `--objective diverse`
(`crates/gd-cli/src/main.rs:4556`).

### What it does NOT do

It does not change the inner search machinery. Each chain is a normal
search with a scalarized objective. It is not a separate optimizer.

### Existing tests

33 tests in `crates/gd-search/src/diverse.rs`. The fuzz harness checks the
scalarization direction on minimized dimensions
(`crates/gd-cli/src/fuzz.rs:1380`).

### Aliases

None. This is the only diverse driver.

### Mark

READY.

## 13. Target-cell repair

### What it is

The frontier repair of the diverse search. Every `repair_interval`
iterations, a chain looks for absent one-step neighbor cells and re-seeds
from a nearby archive build. The selection lives at
`crates/gd-search/src/diverse.rs:738`. The re-seed lives on the search
engine at `crates/gd-search/src/search.rs:2729`.

### Semantics

The selection considers the last `recent_window` accepted cells. It
generates only absent one-step improvement neighbors. It ranks them by
local density, then by distance to the nearest archive seed compatible with
the chain's hard floors (`RepairCompatibility`,
`crates/gd-search/src/diverse.rs:890`). A user bias restricts the eligible
axes (`DiverseSink::bias_dims`, `crates/gd-search/src/search.rs:326`).

The selected target's axis becomes the operator-roulette direction bias
(`crates/gd-search/src/alns.rs:622`). The re-seeded build passes spend,
legalization, and the full constraint report before it replaces the
incumbent.

Defaults: interval 32 iterations, window 64, bias strength 4.0.

### What it does NOT do

The repair only proposes a re-seed. It does not guarantee the target cell
is reached. It does not run when no sink is configured.

### Existing tests

Diverse tests cover target selection, density, and compatibility. The
search test `accepted_candidate_precedes_reseed_and_reseed_hash_survives_iteration`
(`crates/gd-search/src/search.rs:6555`) covers the re-seed ordering.

### Aliases

"Target-cell repair", "frontier repair", and "reseed repair" are the same
mechanism.

### Mark

READY.

## 14. Explain and ablation

### What it is

The per-build explanation reports. They live at
`crates/gd-search/src/ablation.rs`. The entry point is `build_report`
(`crates/gd-search/src/ablation.rs:1435`).

### Semantics

A report answers three questions for a fixed build spec:

1. per-slot ablation: the effect of removing the piece and each of its
   affixes, components, and augments. The constraints the piece repairs,
   the set bonuses it enables, the skill bonuses it contributes, and the
   best alternative from the slot's candidate pool.
2. per-skill marginals: every allocated skill's per-point DPS marginal and
   the mastery-bar steps.
3. per-constellation devotion ablation: granted stats, the affinity
   dependency chain, and the proc binding.

Every delta is computed through `BuildDelta` and verified against a full
re-evaluation. A disagreement fails the report as an honesty violation
(`crates/gd-search/src/ablation.rs:20`).

The CLI command is `gdmm explain` (`crates/gd-cli/src/main.rs:265`).

### What it does NOT do

It explains one fixed build. It does not explain a candidate relative to a
baseline. It carries no confidence metadata yet.

### Existing tests

4 tests in `crates/gd-search/src/ablation.rs`. The fuzz harness checks the
provenance sums against the full fold.

### Aliases

The `gdmm why` command and `gdmm ledger --diff` give narrower attribution
views. They are not duplicates of the ablation report.

### Mark

READY.

## 15. Rotation scheduler

### What it is

The deterministic rotation simulation. It lives at
`crates/gd-rotation/src/lib.rs`. The configuration is `RotationConfig`
(`crates/gd-rotation/src/lib.rs:86`). The entry point is
`evaluate_rotation_targets` (`crates/gd-rotation/src/lib.rs:628`).

### Semantics

The scheduler simulates a player following a priority list of active
skills. It is a deterministic event simulation, never Monte Carlo. The
priority list is explicit or auto-generated (main skill first, then the
rest by isolated DPS).

It models cooldowns, charges, reset passives at their expectation, channel
holds, energy at the stream's average rate, movement pauses, and a maximum
actions-per-minute cap. A single-skill rotation reproduces the static
isolated rate exactly.

Every allocated devotion proc star is bound to the rotation skill that
maximizes its expected trigger rate. Buff procs report uptime. Damage procs
contribute trigger rate times per-trigger damage.

### What it does NOT do

There is no execution profile. There is no cooldown-utilization knob. There
is no burst-versus-sustained preset set. The duration is one window.
Per-cast instant charge stutter is not modeled.

### Existing tests

15 tests in `crates/gd-rotation/src/lib.rs`, including hand-computed
schedules, energy dry-out against the verdicts, and proc binding.

### Aliases

None. This is the one rotation engine.

### Mark

READY.

## 16. Target ensembles

### What it is

The per-profile aggregation objective. It lives at
`crates/gd-evaluator/src/ensemble.rs`. The configuration is
`EnsembleConfig` (`crates/gd-evaluator/src/ensemble.rs:89`).

### Semantics

The default ensemble is the eight named target presets. The aggregation
modes are weighted average, geometric mean, worst profile, CVaR over the
worst 20% of profiles, and primary-with-floor
(`crates/gd-evaluator/src/ensemble.rs:29`).

The robustness floor, the per-profile minimums, and the clear floor are
hard constraints. Their deficits feed the rank. They are not ranking terms
on a free objective.

The `Ensemble` and `Clear` objectives carry one config each. The clear
score is the separate AoE model, never collapsed into single-target DPS.

### What it does NOT do

There is no execution dimension in an ensemble. There is no target times
execution matrix yet.

### Existing tests

9 tests in `crates/gd-evaluator/src/ensemble.rs`.

### Aliases

None.

### Mark

READY.

## 17. Change mutation harness

### What it is

The differential mutation harness and the fuzz corpus. The harness lives at
`crates/gd-cli/src/mutate.rs`. The fuzz corpus lives at
`crates/gd-cli/src/fuzz.rs`. The study runner lives at
`crates/gd-cli/src/study/runner.rs`.

### Semantics

The harness (`gdmm mutate`) applies the eight mutation classes to a build:
replace one item, remove one component, change one augment, move one skill
point, remove one devotion, change one proc binding, toggle one buff, and
change one target profile. For each mutation it reports the predicted
delta, the predicted direction, the prediction category, and the source
attribution. Every strict claim is verified against the model's own delta
(`crates/gd-cli/src/main.rs:687`).

The fuzz harness generates random legal builds and random mutation
sequences. It asserts nine invariants and five metamorphic checks
(`crates/gd-cli/src/fuzz.rs:1`). The checks cover incremental-versus-full
parity, spec serialization round-trips, hash stability, equip-order
invariance, explain reconciliation, validator-clean search output, archive
order invariance, provenance sums, and static-versus-one-skill-rotation
agreement. The corpus is fixed-seed in the suite and
`GDMM_FUZZ_ITERS`-gated outside.

The study runner (`gdmm study`) runs convergence studies on declared
instance files. Warm-start lineages follow the locked budget schedule
1, 5, 15, 60, 300, 900 seconds. Every step checkpoints atomically with a
lineage fingerprint. The definition hash of each instance file is verified
fail-closed (`crates/gd-cli/src/study/runner.rs:1`).

### What it does NOT do

The fuzz corpus uses the nominal roll mode only. It does not fuzz roll
modes or imported rolls.

### Existing tests

5 tests in `crates/gd-cli/src/fuzz.rs`, including the in-suite corpus run.
The study modules hold 48 tests across budget, checkpoint, lineage,
instance, concurrency, io, path, report, and canonical hashing.

### Aliases

The mutation engine and the fuzz generator share the same legality helpers.
They are two users of one harness family, not two implementations.

### Mark

READY.

## Documented vs implemented

These are the differences between what documents claim and what the code
does.

1. The ALNS module header says "six destroys, nine repairs"
   (`crates/gd-search/src/alns.rs:2`). The code has six destroys and eleven
   repairs (`crates/gd-search/src/search.rs:2192`). The header is stale.
2. The allocator module is titled "Exact mastery/skill/attribute allocator"
   (`crates/gd-search/src/allocator.rs:1`). Only attributes are exact by
   exhaustive enumeration. Skill allocation is a seeded beam plus greedy
   local search with exact evaluation of every move. The benchmark harness
   verifies the search against exhaustive enumeration on small instances,
   but no code claims skill optimality.
3. The `Balanced` scalar objective still exists in code
   (`crates/gd-search/src/search.rs:61`) with its baseline weights. The CLI
   no longer exposes it. `--objective balanced` now selects the archive's
   balanced preset and runs the search on plain dps
   (`crates/gd-cli/src/main.rs:3699`). The old flags are accepted and
   ignored.
4. The archive module doc says every final feasible build is inserted
   (`crates/gd-search/src/archive.rs:6`). The code inserts restart-final
   feasible builds. The doc matches the hook.
5. The eval caches and canonical hashes do not include the roll mode or the
   imported slot rolls. Nothing in the code claims they do. The planning
   document treats the omission as a correctness gap. The code marks are
   PARTIAL for both subsystems.
6. The diverse archive's discovered view is arrival-order dependent under
   the entry cap. The module doc states this explicitly
   (`crates/gd-search/src/diverse.rs:37`). The compacted view is
   deterministic.
7. The study runner's warm-start budget cap is `min(60 s, 20% of the
   incremental budget)`. The planning documents describe it as a simple
   cap. The code's formula is the truth.

## Duplicate implementations

No second versions of any audited subsystem were found. These pairs look
alike but are distinct and intentional:

- `devpath.rs` (construction and respec sequences) versus the devotion
  layout search in `search.rs`. One orders moves. The other searches
  layouts.
- The study's canonical JSON SHA-256 hashing versus the evaluator's
  canonical build hashes. One covers instance files. The other covers
  builds.
- The constraint-report memo versus `EvalCache`. One caches reports. The
  other caches evaluations. They share the build-hash key and share the
  same roll-mode gap.

## Test counts observed

The workspace carries 649 `#[test]` markers:

- gd-cli: 124
- gd-data: 44
- gd-evaluator: 103
- gd-model: 195
- gd-rotation: 15
- gd-search: 152
- gd-survival: 16

Integration test directories exist in gd-data, gd-cli, and gd-model.
