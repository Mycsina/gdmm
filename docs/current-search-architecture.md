# Current search architecture

## Purpose

This document is the source of truth for every agent that works on the
optimizer after this audit. It describes the search and evaluation machinery
as it exists in the code today. Planning documents are known to be stale.
This document is not. The descriptions below match the current M23 worktree
unless a section names a later or future milestone.

Every subsystem below gets one of four marks:

- READY: works and is maintained.
- PARTIAL: works with known gaps.
- STALE DOC ONLY: documented but not implemented as described.
- MISSING: does not exist.

Code references use stable file paths and symbol names. Test counts are
inventory snapshots, not permanent contracts; `TESTING.md` has the current
commands and checkout-specific count rules.

## 0. System pipeline and evaluator contract

The workspace has seven crates. `gd-data` parses the game's `.arz` databases
and `.arc` archives. `gd-model` builds the typed game model, build specs, save
imports, item rolls, skills, items, and devotions. `gd-evaluator` folds a build
into a character sheet and target results. `gd-rotation` schedules active
skills and binds proc streams. `gd-survival` evaluates incoming-damage
scenarios. `gd-search` runs the search and archive machinery. `gd-cli` exposes
the `gdmm` commands.

The evaluator keeps these layers separate:

- The sheet contains unconditional character, defense, resource, and speed
  terms. Conditional breakers, proc payloads, and local damage modifiers do
  not leak into the idle sheet.
- Static damage applies skill data, local modifiers, conversion, percentage
  bonuses, target resistance reduction, hit and crit rules, and target armor
  and absorption in their defined order.
- Life leech is source-aware. DoT and pet damage do not heal the player. WPS,
  skill-local, equipment, and scheduled rotation sources retain their own
  eligibility and weapon-damage scale.
- Rotation mode is a deterministic event simulation. It models active skills,
  cooldowns, charges, reset expectations, channel holds, energy, movement
  pauses, button burden, and scheduled devotion or item-granted proc streams.
- Survival uses deterministic scenario evaluation with time-to-death, sustain,
  burst, circuit-breaker, crowd-control, dodge, and shield-block terms. It is
  not a complete game simulator.

One active weapon set is supported. Secondary weapon swaps are rejected with
`WeaponSwapUnsupported`. Game-data and evaluator identity are printed through
the provenance and confidence paths; unsupported or approximate mechanisms
must remain visible in reports.

The default build model is level 100 with two mastery bars and a 109-point
attribute budget. Skill pins and allocator moves use hard invested points;
gear and granted skills raise effective levels only during evaluation. The
validator enforces prerequisites, hard caps, the one-exclusive rule, gear
requirements, and item rarity rules. The gear model has 14 slots, affix pools
by item family, tiered set bonuses, components, augments, and relic completion
bonuses. Only item classes that the game rolls may receive prefixes and
suffixes.

The devotion model uses final allocated stars, affinity requirements, and the
55-point budget. Crossroads color records are separate and multiple colors
may be allocated. The evaluator applies conversion before percentage bonuses,
the three resistance-reduction families in their defined order, target armor
and absorption to physical damage, and target-specific source-aware leech.
Ultimate and Ascendant resistance penalties are applied before feasibility
checks. These rules are implemented in the evaluator and validator; this
document does not define a second combat formula.

## 1. SearchConfig

### What it is

The configuration of one search run. It lives at
`crates/gd-search/src/search.rs`. The default value lives at
`crates/gd-search/src/search.rs`.

### Public interface

- `classes: [u8; 2]` — the two masteries.
- `main_skill: Option<String>` — the damage source.
- `objective: Objective` — the search objective. The enum lives at
  `crates/gd-search/src/search.rs`:
  - `Dps` — single-target DPS.
  - `Balanced` — weighted product of DPS and survival ratios against a
    baseline (`crates/gd-search/src/search.rs`).
  - `Ensemble` — the target-ensemble aggregate.
  - `Clear` — the aggregated clear score.
  - `Survival` — the scenario survival score.
  - `Diverse` — one diverse chain's scalarization.
- `baseline` — the values the `Balanced` objective normalizes against
  (`crates/gd-search/src/search.rs`).
- `constraints: BuildConstraints` — the viability requirements.
- `level`, `enemy_*` — the character and target setup.
- `beam_width`, `timeout`, `top_n`, `seed`.
- `roll_mode` — the stat roll mode for evaluation
  (`crates/gd-search/src/search.rs`).
- `skill_budget`, `attribute_budget`, `devotion_budget` — benchmark scoping.
- `rotation: Option<RotationConfig>` — rotation mode when set.
- `search_mode: SearchMode` — `Coordinate` (default), `Alns`, or `Optimize`
  (`crates/gd-search/src/alns.rs`).
- `archive: Option<ArchiveConfig>` — the Pareto archive when set.
- `diverse: Option<DiverseSink>` — the diverse-chain hook when set.
- `initial_build: Option<Build>` — the warm-start seed.
- `init_budget_seconds` — the warm-up budget cap.
- `locked_items: Vec<LockSpec>` — the gear locks.
- `item_pool: Option<HashSet<String>>` — the legacy owned-base restriction.
- `ascended_source` is orthogonal: hypothetical mode derives legal Ascended
  leaves from each candidate base, while owned mode carries exact inventory
  rows, source fingerprints, and instance IDs.
- `policy: Option<CompiledBuildPolicy>` — M23 B1: the compiled build
  policy (canonical IDs only, baseline-anchored). `None` (the default)
  means unrestricted: the search behaves exactly as pre-Wave-2. B1 defines
  the type and compile path (`gd_model::build_policy`). B2 consumes this
  field across optimizer mutation, acceptance, archive, and result paths.
  B3 stores the immutable structural baseline and optional change budgets in
  this compiled policy.
- `optimize_replacements_only: bool` — in Optimize mode, require at least
  one existing component or augment to change from one `Some` value to a
  different `Some` value. Empty-slot fills may accompany that replacement;
  they cannot qualify by themselves. This mode also excludes the relic
  completion-bonus leaf.

### Optimize mode

`SearchMode::Optimize` is the fixed-spec scoped search used by the `optimize`
CLI command. The imported level-100 spec supplies the classes, mastery,
attributes, skills, devotions, gear, roll seeds, and main skill. Components
and augments are always mutable. The relic completion bonus stays fixed in
every CLI scope because the Relic slot is not part of the scoped gear domain.
The CLI scopes select the additional domains exactly:

- scope 1: components and augments;
- scope 2: scope 1 plus attributes;
- scope 3: scope 2 plus gear only in `Ring1`, `Ring2`, and `Medal`;
- scope 4: scope 2 plus devotions, with every gear base and affix frozen.

Skills, mastery, and rotation remain fixed in every scope. Scope 3 uses a
bounded coordinate-local gear scan: it evaluates complete candidates for the
two rings and medal, then scans their reachable affix pairs. Other gear slots
are not searched. Scope 4 does not include the scope 3 gear domain.

The Optimize CLI accepts `--objective dps` (the default) and
`--objective survival`. DPS uses the normal feasible `RankKey`. Survival first
requires feasibility, then compares the six no-heal time-to-wall values
exposed by the evaluator. Each value is capped at the 300-second model
horizon, so maximin remains informative while one or more scenarios are below
the cap. OptimizeRank then compares the worst sustain-per-second vector,
followed by the normal DPS/`RankKey` tie-break. The shared
`SurvivalScores.aggregate` uses the same horizon cap so generic reports and
floors stay bounded.

Optimize can write an `OptimizeTrace` JSON report with `--trace`. It contains
baseline and final observations, plus each accepted step's domain, round,
before/after observations, rank reason, and addon details when applicable.
Observations include DPS, life, defensive ability, armor, absorption, and each
scenario's no-heal time-to-wall, sustain time-to-wall, and sustain per second.
For addon steps, `candidates_possible` is the Cartesian candidate upper bound
before applicability and deadline pruning; it is not an evaluation count.
Non-addon phase steps currently emit `0` for this field.

`normalize_build_for_evaluation` keeps an imported roll seed only when the
slot's base item, prefix, and suffix still match the original imported build.
Changing one of those records removes that slot's seed before evaluation, so
the changed slot uses nominal values. Addon-only changes preserve its seed.
The normalized build is also the basis for the optimize report and saved spec.

The save importer exposes a dedicated `ascended` affix field on each equipped
item, and `Build` preserves it separately from ordinary prefix and suffix
choices. Central validation checks the leaf's installed-data tier, family,
level, and base compatibility. `build_affix_pools` excludes Ascended leaves
from ordinary loot-randomizer choices. Selecting `--only ascended` enables a
candidate-local legal pool for the current base, including all three tiers,
while preserving every other Build field. The transfer-stash-only second
two-handed field remains physical metadata and fails closed at evaluation.

OptimizeRank orders the evaluator's six deterministic no-heal scenarios and
the sustain-per-second vector before the normal `RankKey` tie-break. It is a
search ordering over model outputs, not a global-optimality or live-game
calibration claim. Unsupported and approximate evaluator mechanisms remain
confidence debt and must stay visible in the surrounding report paths.

### What it does NOT do

The policy type has per-skill and per-slot states. B2 enforces them across the
search. B3 also enforces eight baseline-relative change budgets. The distance
is always candidate versus the original structural baseline. It never uses an
incumbent or an operation count. Optimize does not claim exhaustive global
gear search or complete survival encounter simulation. Execution profiles
belong to a later M23 wave.

### M23 B3 change budgets

`CompiledBuildPolicy::change_budgets` stores optional maximum values for gear
base changes, component changes, augment changes, skill points moved,
attribute points moved, different devotion stars, different constellations,
and added buttons. `CompiledBuildPolicy::baseline` stores the original
structural `Build`; it is not `SearchConfig::baseline` and it does not change
when a warm start or incumbent changes.

Gear base, component, and augment distances count changed canonical slots.
Skill distance is one half of the L1 distance across mastery bars and hard
skill points, plus the implicit unspent pool. Attribute distance is one half
of the L1 distribution distance. Devotion star distance uses the canonical
final star union. Constellation distance uses the explicit completed-
constellation sets. A star-only encoding therefore has the same star distance
as an equivalent constellation encoding, but a different constellation
distance. This is the contract's strict explicit-set definition. Added
buttons use native button metrics and evaluator-resolved item, affix,
component, augment, and set grants when the search checks a candidate.

The fast policy gate rejects a candidate before acceptance or archive
insertion. The diagnostic gate reports the exceeded domain. A partial gear
beam counts only committed candidate slots. Omitted baseline slots are not
changes until the complete candidate exists. An unrestricted search with no
compiled policy does not clone a baseline or calculate a distance.

Bounded coordinate and ALNS searches seed their first restart from the
immutable structural baseline when no `initial_build` is supplied. Repair
operators make policy-aware proposals or roll back before they can replace a
legal incumbent. Parallel affix and addon phases validate their aggregate
candidate and roll back the whole phase when needed. Whole-slot freeze also
freezes its relic bonus. Frozen devotion checks and star distance use the same
canonical union of explicit stars and completed-constellation stars.

### Existing tests

Search tests build `SearchConfig` directly
(`crates/gd-search/src/search.rs` and later). The benchmark library
scopes budgets through it (`crates/gd-search/src/bench.rs`).

### Aliases

None. `SearchConfig` is the one configuration type for a search.

### Mark

READY.

### M23 policy status

B1 is complete at `f2c72f6`: `UserPolicy` compiles names and fragments into
the canonical-ID `CompiledBuildPolicy`, and unrestricted `SearchConfig`
retains pre-Wave-2 behavior. P0-E2 is complete at `34306e7`. B2 is complete at
`405a959`: operators, candidate acceptance, archive insertion, reseeding, and
final reporting use the same fail-closed policy validation. B3 is complete at
`5fc54f2` and merged at `23bb60b`. The Wave 2 implementation and branch gate
are complete at `23bb60b`.

C1, C2, and C3 are implemented in this worktree.

### M23 C3 actionable deltas

Each accepted `improve` candidate carries an `ActionableDelta` from
`crates/gd-search/src/delta.rs`. The report uses the already-scored archive
point for DPS, survival, burst, energy, buttons, APM, and farm burden.

The report compares skills, mastery bars, main skill, devotions, stars, gear
base items, relic bonus, affixes, components, augments, attributes, and
rotation button inputs. It accepts separate current and candidate rotation
configs for Wave 4. C1 and C2 pass the same static input, so rotation is
unchanged. Roll-only changes stay outside the structural diff.

Practical DPS is populated from separate post-search practical baseline and
candidate evaluations. Structural and confidence fields keep the actual
search results and rotation inputs. The report does not rename static DPS.
Minimized metrics use the raw candidate-minus-current sign and include a
direction field.

Change cost uses the B3 `ChangeCounts` vector. No weighted scalar is emitted.
Confidence uses the existing evaluator classifier and relative-confidence
pairing. Flags from both states stay visible, including unsupported terms.
The compact report links to `gdmm explain` for detailed DPS reasoning. It does
not run full ablation for every search result.

The text report, improvement-front JSON, and saved `improve.delta` metadata
use the same serialized delta object. The report is rebuilt after imported-roll
normalization so the build, point, hash, and delta agree.

### M23 C2 subsystem presets

`gdmm improve <spec> --only <list>` uses one compiled BuildPolicy. The preset
freezes every domain that the selector does not name. Masteries and rotation
always freeze because C2 has no selector for them.

The gear preset has two states. Existing `Frozen` fixes the base item,
component, augment, and relic completion bonus. It keeps prefix and suffix
free. The C2 base-and-affixes state also fixes prefix and suffix. This keeps
existing B2 and B3 behavior unchanged.

The internal dispatcher calls only the selected existing phase for a
skills-only, devotions-only, attributes-only, or ascended-only preset. The
Ascended phase changes only the dedicated Ascended map. Components and augments
use the existing addon scan. Gear and mixed selections use ALNS, with an
Ascended phase when selected. Phase counters
come from search execution. Only attribute enumeration has a global exactness
claim. The other paths keep their current bounded solver guarantees.

Addon results enter the C1 improvement front. Imported roll seeds remain on
unchanged records. Changed records use nominal values after normalization.
Save output keeps source fields and adds `improve.subsystems` for a selected preset.
Archive output keeps source, target, policy, roll metadata, and the selector.

The C2 correction pass used focused tests. It did not claim a full live CLI
suite while the strict audit gate remained red. See the C2 evidence file for
the exact commands and results.

### M36 composable improve selectors

`gdmm improve <spec> --only <selector>` accepts repeated or comma-separated
selectors. Legacy domains remain available. Gear parts can be selected
globally (`base`, `prefix`, `suffix`, `ascended`, `relic-bonus`) or narrowed
to one slot (`prefix:Head`). The bare `weapon` selector unlocks base, prefix,
suffix, and Ascended for both weapon slots; the bare `relic` selector also
unlocks the Relic completion bonus. `component:weapon` narrows components only.
Components and augments also accept singular or plural names. Each selector
unlocks only its named part or slots; omitted mutable parts are compiled as
baseline freezes in the same BuildPolicy used by hypothetical and owned
search. Slot qualifiers on skills, attributes, devotions, and mastery are
rejected. Canonical granular selectors are persisted in `improve.selectors`
and in the tradeoff archive product constraints, alongside legacy coarse
subsystem names. Masteries and rotation remain frozen because the current
model has no mastery or rotation mutation solver.

### M23 C1 improve workflow

`gdmm improve <spec>` uses one ALNS run with the imported build as its first
incumbent. The command requires `main_skill`. A top-level `policy` object is
optional and uses the B1 `UserPolicy` schema. The default output shows three
entries.

The command evaluates the pristine baseline once and keeps it outside the
candidate archive. `ImprovementFront` rejects exact baseline hashes, baseline
epsilon cells, and candidates dominated by the baseline cell. It then uses the
current `ArchiveConfig` cell and dominance rules for candidate insertion.

The save path copies the source spec and changes only build fields. It keeps
source, target, policy, and valid roll metadata. Imported seeds stay on slots
whose base, prefix, and suffix records stay unchanged. A changed slot uses
nominal values and prints a mixed-roll warning.

## 2. Warm-start seeding

### What it is

A search can start from an injected build instead of a random init. The
field is `SearchConfig::initial_build` (`crates/gd-search/src/search.rs`).

### Semantics

In ALNS mode, restart 0 uses the injected build as its starting incumbent.
It skips the coordinate warm-up (`crates/gd-search/src/search.rs`).
The injected build passes `spend_remaining`, skill legalization, devotion
legalization, and the gear-lock force-equip before it enters the loop
(`crates/gd-search/src/search.rs`). Injection cannot bypass the chain's
constraints. The seed applies to restart 0 only.

In `Optimize` mode the same field carries the spec build. The search applies
the CLI's compiled scope policy: components and augments are always searched,
scope 2 adds attributes, scope 3 adds only Ring1/Ring2/Medal gear, and scope 4
adds devotions while keeping all gear fixed (`crates/gd-search/src/search.rs`).

The study runner uses the same mechanism for warm-start lineages. Each
budget step injects the previous step's best build and caps the init at
`min(60 s, 20% of the incremental budget)`
(`crates/gd-cli/src/study/runner.rs`).

The CLI flag is `--init-build` (`crates/gd-cli/src/main.rs`).

### What it does NOT do

Injection does not fix any state. Skill points, devotions, gear, and
attributes can still move. It is a starting point, not a constraint.

### Existing tests

- `alns_starts_from_the_injected_incumbent`
  (`crates/gd-search/src/bench.rs`) — injects the exhaustive optimum and
  proves the chain seeded from it.
- `seeded_restarts` counting in the ALNS stats block
  (`crates/gd-search/src/search.rs`).
- Study budget and checkpoint tests
  (`crates/gd-cli/src/study/budget.rs`,
  `crates/gd-cli/src/study/checkpoint.rs`).

### Aliases

`initial_build`, `init_build` (CLI flag), and the study's `seeded_from`
mechanism are the same concept.

### Mark

READY.

## 3. BuildConstraints

### What it is

The build viability requirements. It lives at
`crates/gd-evaluator/src/quality.rs`. The evaluation result is the
`ConstraintReport` in the same file.

### Semantics

The constraints cover:

- resistance floors, overcap requirements, and overcap ceilings.
- life, DA, armor, and absorption floors.
- button burden: rotation buttons, ground-targeted buttons, movement skill
  requirement, and APM.
- the legacy active-skill range, marked DEPRECATED and mapped onto the
  legacy count (`crates/gd-evaluator/src/quality.rs`).
- energy: sustained deficit allowance, burst window, recovery time.

The overcap ceiling is a soft penalty, not a violation
(`crates/gd-evaluator/src/quality.rs`).

The search enforces the constraints through the rank. Feasible builds always
outrank infeasible ones (`RankKey`, `crates/gd-search/src/search.rs`).
The constraint report is memoized per canonical build hash
(`crates/gd-search/src/search.rs`). Gear-lock violations fold into the
report as hard violations (`crates/gd-search/src/search.rs`). The
constraint-report memo remains separate from the evaluator caches and is not
part of the P0-C identity fix.

### What it does NOT do

It does not express per-skill or per-slot restrictions. It does not express
change budgets. It does not express required or forbidden skills. These are
future work.

### Existing tests

Tests in `crates/gd-evaluator/src/quality.rs` cover
the feasibility-first ranking (`crates/gd-search/src/search.rs`).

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
(`crates/gd-search/src/search.rs`). B1 absorbed the type into the
policy module and added `CompiledGearPolicy::legacy_locks`. B2 routes CLI lock
arguments through the compiled policy. Search and rendering use one effective
lock source.

### Semantics

The lock is enforced in four places:

1. Init force-equips matching items, highest item level first
   (`force_equip_locks`, `crates/gd-search/src/search.rs`).
2. Destroys skip locked slots (`clear_slot`,
   `crates/gd-search/src/search.rs`).
3. The gear beam re-decides locked slots from a fragment-filtered pool.
   A locked item is replaced only by another item matching the same
   fragments (`crates/gd-search/src/search.rs`).
4. The constraint report marks builds that lose a locked piece infeasible
   (`crates/gd-search/src/search.rs`).

The oracle restores any locked slot it touches
(`crates/gd-search/src/search.rs`). Set repair never overwrites a
locked slot (`crates/gd-search/src/search.rs`).

A lock fragment that matches no base item is an error before the search
starts (`validate_locks`, `crates/gd-search/src/search.rs`). Under an
item pool, the match set is the owned records only. A lock the stash cannot
satisfy fails closed. Since P0-E, non-player-usable records never count as
lock matches (a lock that only matches NPC gear fails closed too), and
force-equip never places one.

### What it does NOT do

Locks constrain base item names only. Affixes, components, augments,
attributes, skills, and devotions stay free.

### Existing tests

- `lock_violations_gate_feasibility_and_name_the_fragment`
  (`crates/gd-search/src/search.rs`).
- `item_pool_lock_validation_fails_closed_outside_the_pool`
  (`crates/gd-search/src/search.rs`).
- Lock survival through destroy and set repair
  (`crates/gd-search/src/search.rs`).
- Live-data locked search tests
  (`crates/gd-search/src/search.rs`).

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
reachable only through a reference chain). The focused tests below enforce this boundary.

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
`SkillAllocator` (`crates/gd-search/src/allocator.rs`). The attribute
allocator is `AttributeAllocator` (`crates/gd-search/src/allocator.rs`).

### Semantics

For skills and mastery bars: a seeded beam of allocations, refined by greedy
local search. Every candidate move is evaluated exactly by the evaluator.
Move types: single-skill moves (+1, to breakpoint, to max, to zero), sibling
shifts on the main line, exclusive swaps, and mastery unlocks
(`crates/gd-search/src/allocator.rs`). Legality covers the point budget,
hard caps, mastery prerequisites, the one-exclusive rule, the active-skill
range, and gear requirements.

For attributes: exhaustive enumeration of every legal distribution of the
budget, each evaluated exactly. That is a global optimum by construction
(`crates/gd-search/src/allocator.rs`).

The allocator is deterministic given a seed. Refine mode narrows the scans
for later coordinate passes (`crates/gd-search/src/allocator.rs`).

The search calls it in every coordinate pass
(`crates/gd-search/src/search.rs`). The ALNS repair pool uses it as a
repair operator.

### What it does NOT do

Skill allocation is a strong local search, not a proven global optimum.
Only attributes are enumerated exhaustively. The allocator does not choose
masteries (the classes are fixed by config). It does not allocate devotions.

### Existing tests

Tests in `crates/gd-search/src/allocator.rs` cover allocator behavior. The benchmark harness
compares the allocator against exhaustive enumeration on small instances
(`crates/gd-search/src/bench.rs`).

### Aliases

`SkillAllocator`, `skills_exact`, and `repair_skills_exact` are the same
machinery. `AttributeAllocator` and `attributes_exact` are the same
machinery.

### Mark

READY.

## 6. Devotion final-layout search

### What it is

The search over devotion star allocations. It runs on the search engine:
`devotions_beam` (`crates/gd-search/src/search.rs`).

### Semantics

Two phases:

1. A growing beam that only adds constellations. Requirements must be met
   by the affinity pool of the already-allocated constellations
   (`crates/gd-search/src/search.rs`).
2. A final-layout search with add, remove, and swap moves, seeded from the
   growing beam's result (`crates/gd-search/src/search.rs`).

A remove is legal only when the remaining layout is legal as a final
layout. The completed-constellation self-support rule applies. A swap
removes a dependency-critical constellation and adds a replacement in one
move.

Candidates are deduplicated with a transposition table keyed by the
allocated star set. Dominance pruning drops a layout that grants a subset
of another layout's stats at equal or higher cost
(`crates/gd-search/src/search.rs`).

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
  (`crates/gd-search/src/search.rs`).
- `add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete`
  (`crates/gd-search/src/search.rs`).
- `real_data_layout_search_smoke_live_data`
  (`crates/gd-search/src/search.rs`).
- Tests in `crates/gd-model/src/devotions.rs` cover devotion rules.

### Aliases

The `DevotionHasher` in `crates/gd-model/src/devotions.rs` is a distinct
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

Six destroy operators (`crates/gd-search/src/search.rs`):

- `random_slots` — 2-4 random gear slots.
- `resist_deficit` — slots contributing least to resistance deficits.
- `set_package` — one complete set package.
- `skill_branch` — one invested skill plus its modifiers, and sometimes the
  tree's mastery bar.
- `devotion_region` — 1-3 random constellations.
- `components_augments` — addon-bearing slots.

Eleven repair operators (`crates/gd-search/src/search.rs`):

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
(`crates/gd-search/src/alns.rs`). A direction bias modulates the
roulette at selection time (`crates/gd-search/src/alns.rs`).

After a destroy, the candidate is legalized before any repair runs
(`crates/gd-search/src/search.rs`). Destroyed skill points and
devotions are re-invested legally.

### What it does NOT do

The loop never changes the class pair. It makes no global optimality claim.
The iteration cap is 20,000 per restart (`crates/gd-search/src/search.rs`).

### Existing tests

Tests in `crates/gd-search/src/alns.rs` cover controller behavior. Search-side tests cover deadline
behavior and operator determinism (`crates/gd-search/src/search.rs`). The benchmark measures the loop on known-optimum
(`crates/gd-search/src/bench.rs`).

### Aliases

None. The module header at `crates/gd-search/src/alns.rs` says "six
destroys, nine repairs". That count is stale. The code has eleven repairs.
See the inconsistencies section.

### Mark

READY.

## 8. BuildDelta

### What it is

The incremental build evaluation. It lives at
`crates/gd-evaluator/src/delta.rs`.

### Semantics

One `BuildDelta` folds a build as four slices: character, gear plus sets,
skills, and devotions. A mutation marks only the affected slices dirty.
`fold()` recomputes only the dirty slices and recombines them in the full
path's order (`crates/gd-evaluator/src/delta.rs`).

The mutators cover attributes, mastery, classes, skill points, every gear
layer, devotion constellations, stars, and the main skill
(`crates/gd-evaluator/src/delta.rs`).

The gear slice recomputes a gear-granted skill-level map. The skill slice
stays clean when that map is unchanged
(`crates/gd-evaluator/src/delta.rs`).

`evaluate_targets` mirrors the full evaluator path over the incremental
base (`crates/gd-evaluator/src/delta.rs`).

### What it does NOT do

It does not run the rotation scheduler. The result carries
`rotation: None` (`crates/gd-evaluator/src/delta.rs`). It does not run
the validator. It does not do proc binding.

### Existing tests

Tests in `crates/gd-evaluator/src/delta.rs` cover incremental evaluation. The fuzz harness checks the
incremental path against the full fold. The ablation report verifies every
delta against a full re-evaluation.

### Aliases

None. `BuildDelta` is the only incremental fold.

### Mark

READY.

## 9. EvalCache

### What it is

The evaluation memo caches. They live at `crates/gd-evaluator/src/cache.rs`.
The type is `EvalCache` (`crates/gd-evaluator/src/cache.rs`). The cache
lives inside the `Evaluator` and is shared by every worker of a search.

### Semantics

Three tiers:

- fold cache: whole-build evaluations, keyed by the canonical build hash,
  main skill hash, target list hash, character config hash, roll identity, and
  semantics identity (`crates/gd-evaluator/src/cache.rs`).
- score cache: fast-path scores over a caller-pre-folded base, with roll and
  semantics identity (`crates/gd-evaluator/src/cache.rs`).
- ledger cache: damage ledgers, also carrying roll and semantics identity
  (`crates/gd-evaluator/src/cache.rs`).

Every hit is verified against the exact build signature. A hash collision
can only cost a missed reuse, never a wrong result. The caches are bounded
with FIFO eviction. Default capacities are 4096, 8192, and 2048 entries.
The exhaustive solver uses a disabled cache.

### P0-C identity status

P0-C fixed the evaluator cache identity problem. `EvalIdentity` includes the
roll mode, actual imported slot rolls, and game-data fingerprint
(`crates/gd-evaluator/src/cache.rs`). Every evaluator cache key also mixes
the evaluator semantic fingerprint, currently
`gd-evaluator-semantics-2026-09-09-v11`
(`crates/gd-evaluator/src/hashes.rs`). Cache hits compare the full
identity and exact signatures, so a different roll, data fingerprint, or
semantic version produces a miss rather than a stale result. The separate
search constraint-report memo still uses the canonical build hash only.

### Existing tests

Tests in `crates/gd-evaluator/src/cache.rs` cover base verification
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
skill path, in a fixed order (`crates/gd-evaluator/src/hashes.rs`).
Subsystem hashes cover the parts the evaluator can fold independently. The
gear hash is Zobrist-style and incrementally updatable per slot
(`crates/gd-evaluator/src/hashes.rs`). The devotion hash tags duplicate
selections so they never cancel (`crates/gd-evaluator/src/hashes.rs`).

Collisions are resolved by comparing the exact signature list
(`BuildSig`). The hashes back the eval caches, the archive dedup, and the
constraint-report memo.

Separate hashing exists for study files: canonical JSON SHA-256 hashing in
`crates/gd-cli/src/study/canonical.rs` and lineage fingerprints in
`crates/gd-cli/src/study/lineage.rs`.

### P0-C identity status

The canonical build hash remains structural. Roll mode and imported slot rolls
are carried by the separate roll identity used by evaluator cache keys; they
are not folded into the structural build hash. This keeps archive and build
identity structural while preventing evaluator cache reuse across different
roll inputs. See `crates/gd-evaluator/src/hashes.rs`.

### Existing tests

Tests in `crates/gd-evaluator/src/hashes.rs` cover order invariance and
Zobrist composability. Tests also cover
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
(`crates/gd-search/src/archive.rs`).

### Semantics

The eight dimensions are dps, clear, survival, burst, energy, buttons, apm,
and farm (`crates/gd-search/src/archive.rs`). Buttons, apm, and farm are
minimized. The rest are maximized. Each dimension has a default epsilon.

Insertion maps a point to a grid cell. A point is rejected when an archive
member's cell dominates its cell. A point removes members whose cell it
dominates. One representative survives per cell, chosen by highest dps.
Semantic duplicates are rejected by the canonical build hash. Insertion is
order-independent.

The search inserts every restart-final feasible build. The hook is the same
in coordinate and ALNS mode (`crates/gd-search/src/search.rs`).

Selection presets (`crates/gd-search/src/archive.rs`):

- `dps` — the dps extremum.
- `balanced` — the weighted selection with min-max normalization. This is
  the knee point. `KNEE_SMOOTHING` bounds each dimension's influence
  (`crates/gd-search/src/archive.rs`).
- `celestial-killer` — max dps with survival at or above 30 s.
- `campaign-clear` — max clear with survival at or above 60 s.
- `survivalist` — max survival.

The CLI writes the front as JSON. The `gdmm front` command renders it.

### What it does NOT do

It has no capacity bound. The bounded variant lives in the diverse shared
archive. It has no change-cost dimension and no baseline-relative
dimension. The dimension set is fixed at eight.

### Existing tests

Tests in `crates/gd-search/src/archive.rs` cover order-independence
and rejection categories.

### Aliases

The "weighted best" and the "knee" are the same function (`weighted_best`,
`crates/gd-search/src/archive.rs`). "Front", "archive", and "Pareto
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
(`crates/gd-search/src/diverse.rs`): pure dps, pure clear, pure
survival, dps with a survival floor, clear with a survival floor,
low-complexity, low-farm, a random Dirichlet draw, and an
epsilon-constrained combination. Extra chains draw random weight vectors.

Each chain's scalarization scores `(value - reference) / epsilon` per
dimension (`DiverseScalar`, `crates/gd-search/src/search.rs`).

The shared archive (`SharedArchive`, `crates/gd-search/src/diverse.rs`)
adds a hard entry cap with eviction, an evicted history, a recent-insert
window, periodic checkpoints, and an optional journal. The cap policy is
arrival-order dependent. The archive's own invariants are not.

The hypervolume is the exact Lebesgue measure over the configured dimension
subset against a reference declared before the run
(`crates/gd-search/src/diverse.rs`). The exact implementation is
limited to four dimensions (`crates/gd-search/src/diverse.rs`). The
default subset is dps, survival, clear.

The entry point is `run_diverse_search` (`crates/gd-search/src/diverse.rs`).
The CLI wires it through `--objective diverse`
(`crates/gd-cli/src/main.rs`).

### What it does NOT do

It does not change the inner search machinery. Each chain is a normal
search with a scalarized objective. It is not a separate optimizer.

### Existing tests

Tests in `crates/gd-search/src/diverse.rs` cover diverse search. The fuzz harness checks the
scalarization direction on minimized dimensions
(`crates/gd-cli/src/fuzz.rs`).

### Aliases

None. This is the only diverse driver.

### Mark

READY.

## 13. Target-cell repair

### What it is

The frontier repair of the diverse search. Every `repair_interval`
iterations, a chain looks for absent one-step neighbor cells and re-seeds
from a nearby archive build. The selection lives at
`crates/gd-search/src/diverse.rs`. The re-seed lives on the search
engine at `crates/gd-search/src/search.rs`.

### Semantics

The selection considers the last `recent_window` accepted cells. It
generates only absent one-step improvement neighbors. It ranks them by
local density, then by distance to the nearest archive seed compatible with
the chain's hard floors (`RepairCompatibility`,
`crates/gd-search/src/diverse.rs`). A user bias restricts the eligible
axes (`DiverseSink::bias_dims`, `crates/gd-search/src/search.rs`).

The selected target's axis becomes the operator-roulette direction bias
(`crates/gd-search/src/alns.rs`). The re-seeded build passes spend,
legalization, and the full constraint report before it replaces the
incumbent.

Defaults: interval 32 iterations, window 64, bias strength 4.0.

### What it does NOT do

The repair only proposes a re-seed. It does not guarantee the target cell
is reached. It does not run when no sink is configured.

### Existing tests

Diverse tests cover target selection, density, and compatibility. The
search test `accepted_candidate_precedes_reseed_and_reseed_hash_survives_iteration`
(`crates/gd-search/src/search.rs`) covers the re-seed ordering.

### Aliases

"Target-cell repair", "frontier repair", and "reseed repair" are the same
mechanism.

### Mark

READY.

## 14. Explain and ablation

### What it is

The per-build explanation reports. They live at
`crates/gd-search/src/ablation.rs`. The entry point is `build_report`
(`crates/gd-search/src/ablation.rs`).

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
(`crates/gd-search/src/ablation.rs`).

The CLI command is `gdmm explain` (`crates/gd-cli/src/main.rs`).

### What it does NOT do

It explains one fixed build. It does not search for a candidate relative to a
baseline, but its report carries M23-A3 confidence metadata: absolute
confidence is the weakest component, relative confidence excludes components
that cancel against the baseline, and approximate or unsupported dependencies
produce visible `FLAGGED` or `BLOCKED` lines.

### Existing tests

Tests in `crates/gd-search/src/ablation.rs` cover ablation. The fuzz harness checks the
provenance sums against the full fold.

### Aliases

The `gdmm why` command and `gdmm dev ledger --diff` give narrower attribution
views. They are not duplicates of the ablation report.

### Mark

READY.

## 15. Rotation scheduler

### What it is

The deterministic rotation simulation. It lives at
`crates/gd-rotation/src/lib.rs`. The configuration is `RotationConfig`
(`crates/gd-rotation/src/lib.rs`). The entry point is
`evaluate_rotation_targets` (`crates/gd-rotation/src/lib.rs`).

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

Item-granted skills use the same proc and rotation machinery. Granted toggles
and passives fold into the sheet, granted pressables enter the action schedule,
granted WPS join the WPS mix, and bindable auto-cast procs use the same stream
binding as devotion stars. Incoming-hit grants and other unsupported cases
remain explicit confidence debt with their record, mechanic, relevance, and
reason; they are not silently treated as zero.

### What it does NOT do

Per-cast instant charge stutter is not modeled. The execution profiles do not
add dimensions to the archive point.

### Existing tests

Tests in `crates/gd-rotation/src/lib.rs` include hand-computed
schedules, energy dry-out against the verdicts, and proc binding.

### Aliases

None. This is the one rotation engine.

### Mark

READY.

## 16. Target ensembles

### What it is

The per-profile aggregation objective. It lives at
`crates/gd-evaluator/src/ensemble.rs`. The configuration is
`EnsembleConfig` (`crates/gd-evaluator/src/ensemble.rs`).

### Semantics

The default ensemble is the eight named target presets. The aggregation
modes are weighted average, geometric mean, worst profile, CVaR over the
worst 20% of profiles, and primary-with-floor
(`crates/gd-evaluator/src/ensemble.rs`).

The robustness floor, the per-profile minimums, and the clear floor are
hard constraints. Their deficits feed the rank. They are not ranking terms
on a free objective.

The `Ensemble` and `Clear` objectives carry one config each. The clear
score is the separate AoE model, never collapsed into single-target DPS.

### What it does NOT do

The matrix is an objective input only. It does not add dimensions to the
archive point.

### Existing tests

Tests in `crates/gd-evaluator/src/ensemble.rs` cover the aggregation modes.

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

The harness (`gdmm dev mutate`) applies the eight mutation classes to a build:
replace one item, remove one component, change one augment, move one skill
point, remove one devotion, change one proc binding, toggle one buff, and
change one target profile. For each mutation it reports the predicted
delta, the predicted direction, the prediction category, and the source
attribution. Every strict claim is verified against the model's own delta
(`crates/gd-cli/src/main.rs`).

The fuzz harness generates random legal builds and random mutation
sequences. It asserts nine invariants and five metamorphic checks
(`crates/gd-cli/src/fuzz.rs`). The checks cover incremental-versus-full
parity, spec serialization round-trips, hash stability, equip-order
invariance, explain reconciliation, validator-clean search output, archive
order invariance, provenance sums, and static-versus-one-skill-rotation
agreement. The corpus is fixed-seed in the suite and
`GDMM_FUZZ_ITERS`-gated outside.

The study runner (`gdmm dev study`) runs convergence studies on declared
instance files. Warm-start lineages follow the locked budget schedule
1, 5, 15, 60, 300, 900 seconds. Every step checkpoints atomically with a
lineage fingerprint. The definition hash of each instance file is verified
fail-closed (`crates/gd-cli/src/study/runner.rs`).

### What it does NOT do

The fuzz corpus uses the nominal roll mode only. It does not fuzz roll
modes or imported rolls.

### Existing tests

Tests in `crates/gd-cli/src/fuzz.rs` include the in-suite corpus run.
The study modules hold tests across budget, checkpoint, lineage,
instance, concurrency, io, path, report, and canonical hashing.

### Aliases

The mutation engine and the fuzz generator share the same legality helpers.
They are two users of one harness family, not two implementations.

### Mark

READY.

## 18. Current validation and reproduction

Every real-data load records the SHA-256 of each loaded `.arz` and `.arc`,
the executable identity when available, the detected expansion set, and a
stable data fingerprint. `gdmm dev coverage` reports supported, parsed,
partially-supported, ignored, unsupported, and unclassified fields. Explicitly
unsupported fields remain visible debt; unclassified fields fail the
development audit.

The acceptance surface includes the owner's imported Sorcerer fixture, the
archetype matrix, known-optimum bounded searches, live-data roll validation,
rotation charge breakpoints, and the M23 confidence report. These artifacts
are evidence for the pinned data and commit; they are not claims of complete
Grim Dawn fidelity.

```sh
# full search, celestial target, playable rotation, soft overcap ceiling
cargo run --release -- search 2 5 --skill grenado --seconds 120 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 --enemy-da 3000 \
  --enemy-armor 4000 --enemy-absorption 100 --min-overcap 30 \
  --max-overcap 90 --min-life 15000 --min-da 2800 --min-armor 1800 \
  --max-rotation-buttons 3 --save build.json

# evaluate a spec (resistance sheet, actives, RR debug, reset debug)
GDMM_DEBUG=1 cargo run --release -- build build.json
```

## Documented vs implemented

### Wave 4 execution evaluation

`gd_rotation::Simulator` remains the only rotation evaluator. A typed
`gd_model::execution::ExecutionProfile` supplies duration, movement loss, APM,
ready delay, cooldown utilization, starting state, and isolated-main-skill
selection. Legacy `RotationConfig` values convert to a perfect rotation
profile, so old callers keep their schedule.

Cooldown utilization gates each skill's use opportunity before actor
contention. It does not multiply final DPS. A zero-utilization profile makes
no active casts, but toggles still activate at time zero. Ready delay applies
to the first cast and each later ready opportunity. The stream continues after
energy dry-out for diagnostic reporting.

The target-by-execution matrix expands in target-major, execution-minor order.
Each cell weight is the product of its target and execution weights. The
primary target and execution pair identifies the primary cell. A configured
floor checks every other cell, including cells with zero DPS. Matrix
aggregation does not add dimensions to `ArchivePoint`.

Wave 5 keeps this fixed archive point and adds `FrontierSchema` projections.
Each query selects two to four unique metrics with canonical directions and
positive finite epsilons. A missing schema keeps the legacy eight-axis cells.
Improve defaults to practical DPS, survival, and weighted baseline change
cost. Change cost is a preference and does not alter B3 feasibility.

The CLI accepts `--execution-profile` on `build`, `explain`, `improve`, and
`search`. Rotation commands print a text matrix and a JSON matrix report.
Search objectives can use a selected execution profile or a comma-separated
execution matrix with `--execution-aggregation`. The matrix uses the same
scheduler results. Static DPS is not labelled as practical DPS. C3 evaluates
the practical metric after search, even when search uses another profile.

These are the remaining differences between local module comments or older
planning text and what the code does. This list is intentionally short; the
sections above describe the current contract.

1. The ALNS module header says "six destroys, nine repairs"
   (`crates/gd-search/src/alns.rs`). The code has six destroys and eleven
   repairs (`crates/gd-search/src/search.rs`). The header is stale.
2. The allocator module is titled "Exact mastery/skill/attribute allocator"
   (`crates/gd-search/src/allocator.rs`). Only attributes are exact by
   exhaustive enumeration. Skill allocation is a seeded beam plus greedy
   local search with exact evaluation of every move. The benchmark harness
   verifies the search against exhaustive enumeration on small instances,
   but no code claims skill optimality.
3. The `Balanced` scalar objective still exists in code
   (`crates/gd-search/src/search.rs`) with its baseline weights. The CLI
   no longer exposes it. `--objective balanced` now selects the archive's
   balanced preset and runs the search on plain dps
   (`crates/gd-cli/src/main.rs`). The old flags are accepted and
   ignored.
4. The archive module doc says every final feasible build is inserted
   (`crates/gd-search/src/archive.rs`). The code inserts restart-final
   feasible builds. The doc matches the hook.
5. P0-C added roll identity and evaluator-semantic identity to the fold,
   score, and ledger cache keys. The structural build hash stays independent
   of roll mode and imported rolls. The separate constraint-report memo still
   uses the canonical build hash only, so it remains a distinct known boundary.
6. The diverse archive's discovered view is arrival-order dependent under
   the entry cap. The module doc states this explicitly
   (`crates/gd-search/src/diverse.rs`). The compacted view is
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
  other caches evaluations. The evaluator caches include roll and semantics
  identity; the constraint-report memo remains keyed by the build hash.

## Test inventory observed

At commit `f2c72f6`, `cargo nextest list --workspace --all-targets` listed 761
tests in the full profile and 700 in the fast profile. The workspace also
listed 765 tests with `cargo test --workspace --all-targets -- --list`.
These are checkout-specific inventory counts, not pass counts. See
`TESTING.md` for the commands and gate rules.

Integration test targets exist in `gd-data`, `gd-cli`, and `gd-model`.
Selected frontier requests use `SearchEngine::try_new` at product boundaries.
Invalid execution requirements return a diagnostic before search starts.
Archive files preserve the selected schema even when the front is empty, and
table/CSV rendering uses the selected axis names and values. The archive
`--dimensions` query is typed: projected files filter and reorder selected
frontier axes, while unknown, duplicate, or non-selected names fail clearly.
Diverse repair uses typed metric signals for selected axes that have no legacy
dimension.
