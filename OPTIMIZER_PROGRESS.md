# Optimizer progression log

This file records changes that can alter the optimizer's feasible set, ranking,
or search coverage. Add a dated entry whenever one of those semantics changes;
performance-only work should also record the benchmark fixture and whether the
returned build stayed equivalent.

## 2026-08-15 — M23 P0-E: player-item eligibility (search feasible set shrinks; live-data pools only)

The search slot pools admitted 199 actor-equipment records the player can
never legitimately obtain (187 `records/creatures/npcs/npcgear/*` + 12
`records/creatures/pc/defaultgear/*`), e.g. `npc_f203b_head` ("Bysmiel
Stormshroud Headguard", armor 1510, lvl 90) sat in the head pool and could
win a level-100 search. Fix: a central `ItemDb::is_player_usable`
predicate, computed once by `build_item_db`, excludes these records from
`by_slot` (the pools) while keeping them in `by_path` (imports resolve,
validation diagnoses). Validation emits the new
`ViolationCode::NonPlayerItem` error; lock resolution, force-equip, and set
repair respect the predicate.

Why the old behavior was wrong: the model classified gear by record type
only. The game data separates player inventory (`records/items/`, quest
rewards, endless-dungeon items) from actor equipment (`records/creatures/`)
and gives drops through loot-bearing references. The old model treated
every gear-typed record as a player item, so NPC appearance pieces were
valid optimization candidates — a feasible-set correctness bug that could
report builds wearing unobtainable gear.

The rule is evidence-backed, not a path special case: 16 of the 203
npcgear records ARE legitimate drops (faction/nemesis shoulders, Kymon's
shield, Black Legion captain focus, two joke weapons — referenced by enemy
loot tables and creature `loot*` fields) and stay; the pc default body
meshes leave; the 414 zero-reference `records/items/*` white bases stay by
namespace (they drop through level tables/vendor stock). Full evidence
table: `evidence/m23/p0e-item-eligibility.md`.

Before: 9,980 slot-pool entries across 7,949 db items (all 203 npcgear +
12 defaultgear + 3 clothing torsos pooled). After: 9,781 slot-pool entries;
199 records excluded from pools, 16 npcgear drops kept. The 3 "Clothing"
npcgear torsos stay (referenced by the female player character record's
corpse-loot template fields; level-1 clothing, no competitive weight).

Benchmark/fingerprint decision: `BENCH_FINGERPRINT` is NOT bumped — every
known-optimum bench instance is synthetic (its ItemDb fixture leaves the
excluded set empty, so its feasible set is unchanged); the only live-data
bench instance has no known optimum. `EVALUATOR_SEMANTIC_VERSION` is NOT
bumped — evaluation of any given build is unchanged; only the search
feasible set moved. No fixture repins. Owner-build smokes unchanged (all
owner gear is legitimate player items): optimize-mode owner spec,
imported-save anchors (sheet 153,043), granted-skills smoke, acceptance
roll fixture — all green with identical numbers.

Regression tests (new): the two items.rs eligibility tests, the
validation.rs NonPlayerItem test, the two search.rs lock/set-repair tests,
and the two live-data gates
(`player_eligibility_pools_exclude_npc_only_records_live_data`,
`spec_with_npc_only_item_fails_validation_with_the_specific_diagnostic_live_data`).

## 2026-08-15 — M23 B1: BuildPolicy representation + compilation (no search semantics change)

M23 Wave 2 B1 (`tasks/m23-wave2.md` §B1) adds the typed BuildPolicy
representation and its compilation layer — representation only, by
directive. Nothing in the search reads the policy yet (B2 enforces), so the
feasible set, ranking, and search coverage are unchanged by construction.

- `UserPolicy` (names/fragments, JSON-parseable) -> compile -> 
  `CompiledBuildPolicy` (canonical IDs only, baseline-anchored), in the new
  `crates/gd-model/src/build_policy.rs`. Domains: masteries, skills (hard-
  rank pins: exact/min/max/required/forbidden/free, frozen-to-baseline),
  devotions (final layout: free, frozen layout, required/forbidden
  constellation), gear (whole-slot frozen, base frozen, required base,
  free), components/augments (per-slot frozen/free), attributes
  (free/frozen), rotation (free/frozen). Every FrozenToBaseline resolves
  to the baseline's concrete canonical state at compile time; without a
  baseline it fails closed. Contradictions fail: skill min > max, exact
  conflicts, required+forbidden, same devotion required and forbidden,
  devotion required/forbidden vs a frozen layout, frozen gear slot plus
  incompatible required base, ambiguous/unknown names, non-player-usable
  required items (P0-E hook `ItemDb::is_player_usable`).
- `LockSpec` moved from `gd-search::search` into
  `gd_model::build_policy` and is re-exported; `SearchConfig` gains
  `policy: Option<CompiledBuildPolicy>` (default `None` = unrestricted).
  Legacy `--lock-item` args still compile into `SearchConfig::locked_items`;
  B2 routes them into the compiled policy's `legacy_locks`.

Parity evidence (bounded known-optimum regressions, before/after on this
branch): `bench_floors_at_60s_long_budget` and
`bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget`
pass with identical results (60.02s/120.01s pre vs 60.03s/120.01s post);
`optima_table_covers_the_library` passes with the unchanged
`fixtures/bench/optima.json` (byte-identical, git diff empty);
`alns_reaches_the_plateau_optima_long_budget` passes. New parity test
`policy_none_preserves_the_pre_wave2_search_path` pins the default None
contract and exact agreement between two policy-less runs on
restricted-r1-skills.

`BENCH_FINGERPRINT` is NOT bumped (no optima changed), and
`EVALUATOR_SEMANTIC_VERSION` is NOT bumped (no evaluation change). The
architecture doc (docs/current-search-architecture.md §1, §4) is updated.
Enforcement, budgets, and the CLI search flow are deliberately untouched
(B2/B3/Wave 3).

## 2026-08-15 — M23 A2: rotation-mode sheet diagnostic, sheet display, fixture rolls (diagnostic output only; no ranking/search semantics)

M23 A2 (`tasks/m23.md` §5) closes the remaining DPS-fidelity ledger items.
One evaluator-output change and two display-only changes:

**1. Rotation-mode sheet line (diagnostic output change).** `gd-rotation`
zeroed `sheet_dps`/`sheet_per_hit`; the SHEET-MODE line (game-sheet
comparison, never ranked) silently vanished under `--rotation`. The
rotation result now carries the main skill's isolated sheet terms exactly
like the static path, and a new `BuildResult::sheet_rate` reports the
isolated sheet rate while `rate` keeps the achieved rotation rate.
Why the old behavior was wrong: rotation mode lost the one line that
answers "what does the game's in-game sheet show for this build".
Before: rotation SHEET-MODE line absent (0.0). After: identical to static —
153,043 (per-hit 115,671 x 1.323) on the owner's build, imported.
This is NOT a semantics bump: `sheet_dps`/`sheet_rate` enter no rank key,
cache key, or canonical hash (verified: gd-search constructs them as 0.0
constants; the EvalCache identity is unchanged), so
`EVALUATOR_SEMANTIC_VERSION` stays v2.

**2. Sheet display (print-only):** the sheet block now prints
`crit_damage +X%` and `life_leech X%` so the game-sheet comparisons are
visible (the acceptance build prints +7% — the game's +7%: Elemental
Infusion 2 + the Ultos 14d star's 5 — and 10.0%). No ranking impact.

**3. Acceptance fixture rolls (fixture fidelity):**
`fixtures/acceptance/sorcerer_ZP4m7YGZ.json` now carries the real
character's roll seeds (same character as
`fixtures/import/sorcerer_v11_fixture.gdc`, gear 1:1 verified slot-for-
slot). `gdmm build <fixture> --roll-mode imported` now reproduces the
capture (armor 1779 exact, OA/DA/life within the display unit, per-slot
Augmented values: Waist fire 85 / lightning 59, Medal lightning 168, Legs
lightning 120). Before, the fixture had `"rolls": {}` and imported mode
folded nominal values (belt 56 etc.), which is where the KB's "Augmented
boosts unmodeled" residuals came from.

**Regression tests (new):**

- `rotation_mode_sheet_line_matches_the_static_sheet_line` (gd-rotation)
- `devotion_star_crit_damage_folds_into_the_sheet` (gd-evaluator)
- `acceptance_fixture_with_imported_rolls_reproduces_the_captured_sheet_live_data`
  (gd-cli, live data; pins the SHEET-MODE 153,043 line, the +7% crit
  damage, and the per-slot imported folds)

No fixture repin, no benchmark fingerprint change: the fixture's
`expected_sheet` values were not modified, the sheet line value is
unchanged, and no evaluation/ranking/search/feasible-set semantics moved.
The remaining sheet residual (153,043 vs the 160,642 anchor, -4.7%) stays
attributed to the missing `|base| x bonus/100` term and the Tempest-star
over-fold — capture requests in evidence/m23/a2-dps-fidelity.md, never
fitted.

## 2026-08-14 — M23 A1: item-granted skills enter the shared machinery (evaluator output changes)

M23 A1 (`tasks/m23.md` §5) closes the granted-skills hole: item-granted
skills (auto-cast procs, WPS, toggles, passives, pressables) were reported
as blanket zero-DPS "Unknown" leech exclusions and never entered combat
evaluation. Now they enter the SAME skill/proc/event machinery as native
skills (one shared `ProcSkill` representation for devotion stars and item
grants in `crates/gd-model/src/procs.rs`), and every remaining unsupported
grant prints record, mechanic, expected relevance, and reason.

**Semantic changes and why the old behavior was wrong:**

1. Granted toggles/passives fold into the base exactly like native ones
   (e.g. Ulzuin's Presence, Seal of Resonance). The old code folded
   nothing, so a build with such gear was missing real always-on stats
   (the game sheet includes toggled buffs; the sheet-DPS anchor gap moved
   from −9.8% to −5.5%).
2. Granted auto-cast procs with attack/crit triggers bind through the
   rotation binder like devotion stars (Lightning Sphere level 24 from the
   amulet suffix: +6,143 DPS imported; Pyroclasm on-crit: +9,821; Cinder
   Wind: +1,914). Old behavior: zeroed.
3. Granted pressables (Seal of Corruption, runes) and granted WPS
   (Barrelsmith Crossfire/Salvo/Duelist) enter the rotation schedule and
   the WPS attack mix respectively. The old code never scheduled them.
4. `onanyhit` procs (e.g. Stormcage's Chain Lightning) were classified as
   "per hit of the bound skill" and BOUND with a hits-per-cast multiplier.
   The controller records' `triggerType` field and the game tooltips say
   "Chance when Hit" = HitByEnemy (when the PLAYER is hit). The old
   interpretation invented an outgoing-hit rate that does not exist; the
   new parse reads the controller record first (filename fallback) and
   leaves incoming-hit procs explicitly unsupported (no modeled stream)
   instead of fabricating DPS.
5. EXACT fixed/min-only flat pool in the fold (owner decision, this
   entry): a source whose stats carry `offensive{Type}Min` with NO
   `offensive{Type}Max` is a FIXED value (min = max; Ulzuin's Presence is
   authored this way — 102 fixed lightning). The fold tracks these
   contributions in a parallel pool (threaded through every fold site,
   BuildDelta's slices, and the pipeline), and the pipeline adds each
   type's pool back into the pooled max side. The pooled result now equals
   the source-aware ledger EXACTLY (previously the pooled max side fell
   short by the min-only pool — the ledger gate caught 406.2 vs 355.2 on
   the owner's build). The ledger gate stays exactly as strict.
6. Granted toggles reserve energy like native toggles (Seal of Resonance
   300); granted actives count in button metrics; granted low-health buffs
   follow the native Skill_PassiveOnLifeBuffSelf treatment (inactive at
   full health).

**Before/after (owner's real build "bate em mim", imported rolls; spec =
evidence/m22/optimize-mode-owner-spec.json; BEFORE = HEAD 1ab3e5c):**

```
config            BEFORE DPS   AFTER DPS   Δ
static nominal      235,128     245,678   +10,550 (+4.5%)
static imported     283,531     296,163   +12,632 (+4.5%)
rotation nominal    351,766     404,268   +52,502 (+14.9%)
rotation imported   432,831     490,425   +57,594 (+13.3%)
sheet line (imported, verification mode): 144,967 -> 153,043
```

No fixture repinned silently: the sheet-line move and every DPS move are
this entry; the regression tests below pin the semantics.

**Regression tests (new):**

- `granted_toggle_folds_into_base_and_reserves_energy`
- `granted_wps_join_the_attack_mix_of_a_wps_main`
- `resolved_grants_keep_the_highest_level_of_a_duplicate_skill`
- `granted_skill_levels_cap_at_the_skill_maximum`
- `flat_pool_keeps_the_authored_max_side_and_fills_min_only_sources`
- `fixed_min_only_sources_reproduce_the_source_aware_pool` (owner
  acceptance: mixed/fixed/ranged cases + ledger provenance equivalence)
- `fixed_min_only_sources_fold_from_set_bonuses_passives_and_stars`
  (every source family)
- `incremental_fold_matches_fresh_fold_on_min_only_mutations` (delta
  base + pool equivalence)
- `grant_reports_mark_unbindable_procs_unsupported_in_both_modes`
- `granted_auto_cast_procs_bind_like_devotion_stars` (gd-rotation)
- `granted_pressables_enter_the_rotation_schedule` (gd-rotation)
- `item_grants_parse_levels_controllers_and_formulas` (gd-model)
- `set_tier_grants_carry_control_levels_and_controllers` (gd-model)
- `owner_build_granted_skills_are_reported_not_silently_zero_live_data`
  (gd-search, GDMM_REAL_TEST-gated: the A1 acceptance on the owner build)
- `controller_record_fields_are_authoritative_over_filenames` +
  `filename_fallback_keeps_the_tooltip_semantics` (procs.rs, the onanyhit
  correction)

`EVALUATOR_SEMANTIC_VERSION` bumped v1 → v2: the changes above alter
evaluator output for identical inputs, so every cached evaluation must
invalidate (see evidence/m23/a1-granted-skills.md §6).

**Pinned fixture repin (not silent):** the retaliation archetype row moved
because its gear (Chest `d107_torso` = Ulzuin's Presence) grants a toggled
buff whose stats A1 now folds (the old pin zeroed the grant):
per_hit 424.7 -> 734.7, retal_dps 1148.1 -> 1250.4, dps 1850.1 -> 2465.1.
That fixture's lightning flat is a PURE min-only case (no other lightning
source), where the retained pooled fallback and the exact pool agree, so
the pin holds unchanged after the pool landed. The repin diff is the
commit review step (fixtures/repin-diff.md). The ledger/compare-capture/
store-cache live-data tests re-verified the flat pool against the
capture-validated residual gate (owner's build: Lightning ledger 406.2 ==
pipeline after the fix; the gate was 406.2 vs 355.2 before).

## 2026-08-14 — M23 P0-C: cache identity correctness (roll mode, imported rolls, data and semantics fingerprints in every eval-cache key)

M23 P0-C (`tasks/m23.md` §4) audited the in-process evaluation caches for
identity correctness. The previous audit's finding was confirmed: `roll_mode`
and the imported slot rolls were not part of every relevant cache key or
verification, so two evaluations of the *same structural build* under
different roll identities could share a cached result. The fold cache, the
score cache, and the ledger cache all had the gap. No evaluation numbers
changed for a given identity: this is a cache-identity fix, so no fixture was
repinned and no benchmark result moved.

**Identity inputs and their placement** (all three caches now agree):

| Input | Key component | Exact verification |
|---|---|---|
| build structure | full build hash (existing) | `BuildSig` (existing) |
| target profile / cfg / main skill / set flag / combat | existing key fields | existing (base/combat exact) |
| roll mode | new `roll` key field | exact `RollMode` equality |
| actual imported rolls | new (mixed into `roll`) | exact per-slot stat map equality |
| game-data fingerprint | new `semantics` key field | exact u64 equality |
| evaluator semantic fingerprint | new (mixed into `semantics`) | same-binary constant |

- New `crate::hashes::EVALUATOR_SEMANTIC_VERSION` string +
  `evaluator_semantics_fingerprint()`: bump the string whenever an evaluator
  rule change alters output for identical inputs; every cache key mixes it in,
  so a bump invalidates all in-process entries instead of serving stale
  results.
- Game data identity uses the existing M1 provenance fingerprint:
  `hash_str(0, &store.provenance.fingerprint())`, stored on
  `Evaluator::data_fingerprint` and set at every real-data CLI site.
- `Evaluator::imported_slot_rolls` is now `Arc`-shared so cache entries can
  keep the exact roll map without copying; sessions replace it wholesale.

**Why the old behavior was wrong.** The caches keyed and verified the build
structure only. The evaluator's roll mode and imported rolls change the fold
(`fold_gear`, `fold_slot_stats`) and the DPS pipeline's out-of-band reads
(the weapon pool via `slot_flat_stats`, the jittered leech terms). A session
that switches roll mode or imported rolls (the interactive G1 use case, and
the existing `optimize --roll-mode imported` flow that attaches rolls per
spec) could therefore be served a result computed under another identity.

**Before/after** (synthetic jittered-affix build, caching enabled, one
evaluator; identical structural build throughout):

```
fold cache   BEFORE: nominal 650 -> imported 650  (2 req, 1 hit; wrong)
             AFTER:  nominal 650 -> imported 700  (3 req, 1 hit; recomputed)
score cache  BEFORE: nominal 154.1 dps -> imported 154.1 dps (wrong)
             AFTER:  nominal 154.1 dps -> imported 215.7 dps (recomputed)
ledger cache BEFORE: nominal 308.2 dps -> imported 308.2 dps (wrong)
             AFTER:  nominal 308.2 dps -> imported 349.3 dps (recomputed)
```

Every nominal -> imported -> nominal round trip now reproduces the first
nominal result bit-identically, with the cache serving exactly the repeated
identity (3 requests, 1 hit).

**Regression tests** (all in `crates/gd-evaluator`):

- `hashes::roll_identity_distinguishes_modes_and_imported_rolls`
- `hashes::semantics_identity_is_stable_and_sensitive`
- `cache::fold_cache_does_not_share_results_across_roll_identities`
- `cache::score_cache_does_not_share_results_across_roll_identities`
- `build::fold_cache_nominal_imported_nominal_reproduces_the_same_nominal_results`
- `build::fold_cache_does_not_share_roll_dependent_results_between_imported_roll_sets`
- `build::score_cache_does_not_share_weapon_pool_results_across_roll_identity`
- `ledger::ledger_cache_nominal_imported_nominal_reproduces_the_same_ledger`

Gate results: fmt clean; clippy workspace all-targets all-features at the
pre-existing warning count (17); nextest fast suite 604 passed / 51 skipped;
full suite 651 passed / 4 skipped.

## 2026-08-14 — M23 P0-A: charge semantics — additive charge pools, dependency-aware rotation scheduler, gear-granted dependencies

`evidence/m23/ulzuin-charge-audit.md` records the full audit. The charge rule
is now the engine's: **every skill has 1 charge by default and authored
`cooldownCharges` values ADD** (Crate forum, FoA: "Charges are additional uses
of the ability. By default, every skill has 1 charge..."). The evaluator
output changes in three ways; all pinned/calibrated fixture rows are unchanged
(verified below).

**1. The rotation scheduler now sees dependency charges (correctness fix).**
The scheduler's charge pool read only the skill's own `cooldownCharges`;
Grenado (no own field) always had 1 charge, so Ulzuin's Chosen changed nothing
in the stream. It now uses the same generic `Evaluator::dependency_charge_bonus`
as the static rate: Grenado casts/60s 24 → 48 at Ulzuin rank 1 (second charge)
and 48 → 72 at rank 15 (third charge). Before/after, rotation surface
(casts/60s at Ulzuin ranks 0/1/2/14/15): 24/25/27/33/33 → 24/48/48/48/72.

**2. Authored charge values add to the base 1 (semantics correction).** The
static pool was `max(1, own) + dependencies`, which made every authored charge
grant on the skill's own pool inert (Aegis of Menhir + Reprisal's `[1 x9,
2 x11]`, the item "+1 Charge" Grenado modifiers, the Sky Shard set +2). The
rule is now `1 + own pool (incl. tree modifiers and item skill modifiers) +
dependency contributions`, all at their per-level values. The five pinned
points are unchanged (Grenado's own pool is 0: 1/2/2/2/3). Aegis+Reprisal:
charges 1/2/2/3 at ranks 0/1/9/10 (was 1/1/2/2). Reprisal also classifies Aegis
as a charge skill (energy normalization, `is_charge_skill` covers modifier
grants): Aegis energy 54/48.6/39.4/38.9 → 21.6 flat.

**3. Gear-granted dependencies contribute (correctness fix).** The dependency
loop skipped `pts == 0`, so a passive granted purely by gear (+5 Ulzuin's
Chosen on an item, 0 hard points) contributed nothing; effective level
(pts + gear bonus) now decides. Ulzuin 0 hard + 5 gear: charges 1 → 2.

Why the old behavior was wrong: it treated the skill's own `cooldownCharges`
as a replacement total (`max(1, pool)`), which contradicted (a) the pinned
base-1 observation, (b) the existence of item modifiers that grant "+1 Charge"
to Grenado (they would grant nothing), and (c) the engine's additive-attribute
modifier model. The scheduler ignored dependencies entirely (the old M7
reset-chain approximation), so its stream contradicted the pinned tooltip.

Fixture impact: the M22 imported Sorcerer fixture is unchanged (charges 3,
rate 1.32309, energy 40; its own pool is 0) — `imported_sorc_fixture_shared_terms_match_the_game_anchors_live_data` passes as before; the acceptance allocator test passes unchanged; the rotation archetype fixture has no Ulzuin and is unchanged. Search coverage: the exact allocator's marginal at Ulzuin rank 1 and effective rank 15 now shows the large discrete charge jumps (`allocator_sees_the_ulzuin_charge_breakpoints_live_data`); no fixture repin was required.

Tests: `charge_pool_pinned_points_and_authored_breakpoints_live_data`
(gd-evaluator), `scheduler_charge_pool_follows_the_dependency_breakpoints_live_data`
(gd-rotation), `charge_skill_classification_covers_dependencies_and_modifiers_live_data`
(gd-model), `allocator_sees_the_ulzuin_charge_breakpoints_live_data` (gd-cli);
the scheduler unit test `charges_allow_back_to_back_casts_then_recharge` was
updated to the additive semantics (+2 authored = 3 charges).

## 2026-08-13 — M22: locked searches see the real tiers (lock init tier pick + name-constrained locked-slot mutations + per-gun dual-wield grants)

The 2026-08-13 tier audit (`evidence/m22/tier-audit.md`) proved that locked
searches never evaluated the lvl 94 Barrelsmith pistols: the lock init sorted
its pool by record path (`records/items/gearweapons/...` before
`records/items/upgraded/...`) and force-equipped the lvl 65s, the locked slots
were then frozen against every gear mutation, and the model's dual-wield
legality additionally made any mixed-tier pair illegal (the same-set 2-piece
tier was the only accepted grant). The full evaluator scores the same owner
build 207,908 DPS with the 94s vs 129,632 with the 65s (+60%), so the pinned
tier was a search-architecture artifact. Three changes land together.

**1. Lock init tier pick (`force_equip_locks`).** The force-equip pool now
iterates highest `itemLevel` first (path ascending on ties) instead of path
order, so a locked search starts on the best tier of each match. Unit-pinned:
two tiers of one locked item equip the higher level.

**2. Name-constrained locked-slot mutations.** The gear lock is a name
constraint, not a slot pin. The gear beam re-decides lock-bound slots each
pass from a pool restricted to items matching the same lock fragments, so a
pinned tier can climb (65→94) without ever dropping the lock; the incumbent
is always in the pool and the empty-offhand candidate is suppressed for
lock-bound offhands. A deadline-cut scan can leave a lock-bound slot empty,
so the beam re-equips unsatisfied locks at pass end (a cut pass cannot leak
the lock into the next destroy/repair cycle). Destroys and other
replacement-less operators still protect locked base items (a removal has no
replacement to check against the lock), while affix/addon/relic-bonus scans
now include locked slots — addons never violate a base-item-name lock. The
constraint layer is unchanged: the beam's rank already caps lock-violating
candidates through `lock_violations_for`.

**3. Per-gun dual-wield grants.** `loadout_legal` now accepts a
main-hand/offhand one-hander pair when either weapon's own granted skill
(`itemSkillName` resolved through the skill record's `dualWieldOnly` /
`dualRangedOnly`) grants the pair's family, in addition to the existing
same-set exact-tier grant. Evidence: both Barrelsmith pistols' granted skills
(`item_barrelsmithsalvo.dbr`, `item_barrelsmithcrossfire.dbr`) carry
`dualRangedOnly = 1`, and the 2026-08-13 tooltip captures (OCR-verified)
read "Also enables the ability to dual wield ranged weapons" under each gun's
own granted skill. Mixed-tier pairs are therefore legal in-game, and the
audit's two mixed-tier probe specs now validate (previously
`TwoHandWithOffhand`). Pinned by a model test with the record evidence cited.

**Semantics change (locked searches only).** With no locks (the default) the
search trajectory is unchanged: the fragment snapshot and pool filter are
skipped, the pass-start clear now covers every slot exactly as before (all
slots were already cleared on lock-free builds), and the addon guards only
ever differed on lock-bound slots. Locked searches now see the real tiers.

Smoke: `search demolitionist arcanist --skill grenado --objective dps
--seconds 20 --init-budget 5 --search-mode alns --lock-item salvo
--lock-item crossfire --seed 1308` (enemy DA 3000, armor 4000, absorption
100, resists 60) saves a build equipping the upgraded tier — Main Hand
`records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr`, Off Hand
`records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr` (the 65s are the
`records/items/gearweapons/...` paths). Follow-ups (out of scope here):
granted-skill damage/trigger modeling and weapon attribute-requirement
modeling (the audit's items 4-5).
## 2026-08-13 — M22: dps calibration — charge-cycle rate, sheet-mode diagnostic, tooltip per-hit terms

The three supported causes of the headline-DPS overshoot (evidence/m22
full-build-verify-supplement §3) are implemented under the calibration-layer
framing (knowledge/11): the game's sheet DPS anchors the SHARED terms only;
the combat dps (crit vs target DA, mitigation) stays the product.

- **Charge cycle (rate semantics change).** `cooldownCharges` /
  `cooldownChargeRechargeTime` are now parsed (read-set + coverage; the
  ~66-record unknown-field warnings for these names are gone), and a
  cooldown-charge skill's sustained rate is the game's identity
  `charges / (charges·a + C)` with the DISPLAYED recharge and `a` = the
  default cast animation (19/30 s) scaled by cast speed (the engine's
  `GetSpellCastSpeed x fps/frames` math, decompiled). Charges = the skill's
  own value (absent = 1) plus every allocated skill declaring it via
  `skillDependancy` (Ulzuin's Chosen [1..1, 2..2]: Grenado = 1 + 2 = 3).
  The reset-chain approximation is gone for charge pools (it stays for
  single-charge skills); the hardcoded charge-skill table is replaced by
  the data-driven `Skill::is_charge_skill` (energy identity 40 = 100/2.5
  intact). Owner's build: rate 1.160 → 1.323/s (imported).
- **Tooltip per-hit terms (sheet-mode only).** The damage math keeps the
  fixture-verified per-type rule (skill-side % terms do NOT follow
  conversions); the game's `GetTotalSkillAttribute(0=Damage)` cross-type
  multiplier is reproduced in a new SHEET-MODE diagnostic line
  (`gdmm build`/`ledger`): per-hit x rate, no crit, no enemy mitigation,
  no RATA, and no tree-modifier flat in types no conversion covers (the
  game's transmuted tooltip is a single line). It is a verification mode;
  never ranked.
- **Shared-term anchors.** Imported build: sheet-mode per-hit 109,567 vs
  the game's tooltip mean 121,646.5 (−9.9%), sheet-mode dps 144,967 vs
  the game's 160,642 (−9.8%). The residual is the documented net of the
  missing `|base|·bonus/100` pool term (knowledge/04 open item; the game's
  multiplier 44.8 needs bonus ≈ 3.1x on the 428% skill base), the Ultos
  pool question, and the imported-roll pool inflation vs the game's
  base-record tooltip pools — all named, none tuned away. Combat headline
  (imported): 248,773 → 283,531.
- **Search/bench impact.** The bench instance (restricted-r1-skills,
  alns) has no charge skills and ranks only the combat dps, which keeps
  the pre-change per-type/RATA semantics — the pinned optimum holds
  (430.86, gap 0.00%), `fixtures/bench/optima.json` and the bench
  fingerprint are unchanged. The acceptance-fixture allocator test's
  landscape moved (the fixture's own allocation is no longer the raw-dps
  optimum under the charge cycle); its lock is now the allocator's
  objective rank plus an 0.8x dps floor.

## 2026-08-13 — M22: imported builds evaluate at their exact in-game stat rolls

The evaluator now folds an imported build's gear at the game's exact rolled
values instead of the record-nominal values, under `RollMode::Imported`
(`build`/`ledger`/`compare-capture --roll-mode imported`). The M20 seed
engine replays each slot's item seed over its base/prefix/suffix records
(`gd_model::build_spec::imported_slot_rolls`, fed by the spec's `rolls`
object) and `Evaluator::fold_gear` substitutes the merged per-field values;
unmodeled slots are refused fail-closed. Two supporting fixes ride along:
the engine now classifies `defensive*MaxResist` caps as fixed (zero draws),
and the weapon-pool extraction reads the same reconstructed values so the
global-flat subtraction stays consistent.

Capture-proven (2026-08-13 full-build session, see
`evidence/m22/full-build-verify.md`): the engine output equals the game's
tooltips exactly (34 pinned values), and the imported sheet lands within one
display unit of the captured sheet (HP 12120 vs 12119, energy/armor exact,
regen 1454.4 vs 1454.44). The owner's build DPS moves from 207,908
(nominal) to 248,773 (imported).

This is an **evaluation-semantics change for imported builds only**: search
evaluates at `RollMode::Nominal` and never carries roll seeds, so its
feasible set and ranking are untouched. The bench regression
(`bench restricted-r1-skills --seconds 10 --search-mode alns`) still reaches
the pinned optimum (430.86, gap 0.00%); the bench fingerprint
`gdmm-m21-block-recovery-source-leech-v1` and `fixtures/bench/optima.json`
are unchanged.

## 2026-08-13 — M21g: gear locks (search-side hard equipment requirements)

`gdmm search` gains `--lock-item <FRAGMENT[:COUNT]>` (repeatable): a candidate
build is feasible only while it equips at least `count` base items whose names
contain the fragment (case-insensitive substring; count defaults to 1).
Everything else about the build stays free. This is a **search-semantics
change**: a lock shrinks the feasible set to builds carrying the pinned gear.
With no locks (the default), the search is bit-identical to before — the
guards all test `locked_items.is_empty()` first, and the bench instances carry
no locks (bench fingerprint `gdmm-m21-block-recovery-source-leech-v1` unchanged,
`fixtures/bench/optima.json` untouched).

Enforcement layers:

- **Startup (fail-closed):** every fragment is resolved against the gear pool
  (`ItemDb::items`, 7949 base items on the installed data). A fragment matching
  zero items refuses the run with the fragment name and the pool size; each
  lock's matched items (name/level/slot) print in the search header.
- **Init force-equip:** after the starting build is constructed (both the
  random-init warm-up and the M21 warm-start injection), unsatisfied locks
  equip matching pool items into legal slots — native slot preferred, one-hand
  weapons may use the offhand, rings the second ring, never clobbering another
  locked slot, with the same legality the repair phase applies
  (`loadout_legal`, data-backed dual-wield grants included, plus item
  requirements against the character fold). Unplaceable locks stay
  unsatisfied; the constraint report keeps the build infeasible.
- **Mutation guards:** locked slots are untouchable. Every gear destroy skips
  them (and reports the skip through its existing removed-count no-op), the
  gear beam preserves them (their stats/set counts fold into the beam base),
  affix/addon/relic-bonus scans, set repair, constraint-first and farmability
  repairs skip them, and the M14 joint attrs+gear oracle's replacements on
  locked slots are restored (its attribute proposal stands).
- **Feasibility:** the constraint report folds one hard violation per violated
  fragment and names the fragment (`ConstraintReport::lock_violations`).

`gdmm build` and the study instance schema are untouched semantically; the
instance `search` block gained an optional `locked_items` field (default
empty) so the search-configuration hash covers it. Study/bench instances
declare no locks today.

Smoke: `search demolitionist arcanist --skill grenado --objective dps
--seconds 15 --init-budget 5 --search-mode alns --lock-item barrelsmith:2`
reported a viable Grenado build at 175,157 DPS equipping Barrelsmith's Salvo
(main hand) + Barrelsmith's Crossfire (off hand), the Barrelsmith's Twins
2-piece tier active, 0 constraint violations.

## 2026-08-12 — M22: ledger provenance fix (allocated modifiers fold at their full-build level)

Fix for the pinned M21f finding 1 (seed 20260811):
`gd_evaluator::ledger::fold_sources` folded each skill in isolation, so an
allocated modifier (e.g. blastshield2 of the blastshield1 toggle) folded at
level 0 inside its parent's source instead of its full-build level — the
documented provenance contract ("the per-source values sum exactly to the
full-build fold") was violated on every build with an allocated modifier
chain. `fold_sources` now mirrors the full-build modifier allocations of
permanent sheet skills into the isolated fold (the same level resolution
`fold_skills_scoped` uses in the main fold path: points + gear bonus, capped
at the modifier's ultimate), so the modifier folds at its full-build level
inside its parent's source.

On the pinned build, `characterDefensiveAbility` folded to 1651 but the
per-source sum was 1551 (deficit 100 = blastshield2's DA at its full-build
level 6, 120, minus its level-0 fold, 20); the per-source sum now equals the
full fold exactly (1651). The pinned xfail test is un-ignored as the
regression pin, a synthetic unit test pins the modifier-level fold directly
(`ledger::tests::fold_sources_folds_allocated_modifiers_at_their_full_level`),
and the M21f corpus gates on the allocated-modifier precondition are lifted:
invariant 8's provenance-sum arm and the explain-ablations provenance sums
now run on every corpus build (2506-build extended run clean, previously the
gate skipped 2435 builds of that scale).

This is a **provenance/attribution semantic change only**: `fold_sources` and
`stat_provenance` feed `why`/`explain` and mutation attribution, not the
optimizer objective (`fold_build_base` and the DPS pipeline are untouched, so
scores, ranking, and feasible sets are bit-identical). The bench suite
re-verified the optima table unchanged: 15/15 `gd-search` bench tests pass
against `fixtures/bench/optima.json` (fingerprint `gdmm-m21-block-recovery-source-leech-v1`
kept — no regeneration needed).

## 2026-08-12 — M21 warm-start injection + init budget cap (search-coverage change; decision D1)

**The two verified M21b/M21d problems, fixed.** (1) The study runner recorded
each stage's parent best build but the next stage's search started from
scratch — no seeding API existed. (2) On real instances the per-chain init
(coordinate-pipeline beam/gear search before the ALNS loop) consumed the whole
budget: the D acceptance runs showed `candidates 0 iters 0 search 0.00s` at
300 s (evidence/grenado-300.stdout.log), so the study's long rows were
init-only.

**Warm-start seeding API.** `SearchConfig.initial_build: Option<Build>` —
when set, ALNS restart 0 skips its own coordinate warm-up and enters the
destroy/repair loop from the injected build. The injected build still passes
spend/legalize and the full constraint report on entry (its `level` is pinned
to the engine's: the spec JSON carries none and the validator's
skill/attribute budgets derive from `build.level`), so injection cannot
bypass constraints. The study runner parses the parent stage's run report
(`read_run_report` + the new `build_from_spec_json` inverse of
`build_spec_json`) and injects the parent's best build; `AlnsStats` gains
`seeded_restarts` so the seeded path is observable.

**Init budget cap.** `SearchConfig.init_budget_seconds: Option<f64>` — the
per-restart coordinate warm-up bound. When the cap expires mid-init, the
partial build (leftover points spent) becomes the chain's starting incumbent
and the ALNS loop gets the remaining budget, instead of aborting the chain.
Applied in `run_alns`, the single place shared by the single-objective ALNS
path and every diverse chain (`DiverseConfig.init_budget_seconds` plus the
CLI `--init-budget <secs>` flag on `search`). The study runner caps init at
`min(60 s, 20% of the incremental budget)` per the review's starting point.

**Measurement surface.** `RunMetrics.init_seconds` / `search_seconds` and
`RunReport.seeded_from_budget_seconds` (all `#[serde(default)]` — the
`gdmm-run-report-v1` schema stays readable both ways); the per-step console
line prints `seeded from <budget>s best`.

**Smoke (branch m21/study-warmstart; evidence/warmstart-smoke.md).**
`study grenado-real --budgets 1,5 --seeds 1`: stage 1 init 0.2 s -> search
0.8 s, 10 iterations (was 0); stage 2 `seeded from 1s best`, 15 iterations,
best 910.80 -> 1457.39 (was 0 iterations). Diverse D smoke at 20 s with
`--init-budget 5`: every chain `iters > 0`, `search ~15 s` (was 0/0.00s at
300 s). Unit tests: the injected incumbent is restart 0's seed (inject the
exhaustive optimum of restricted-r1-skills; the chain holds it); a zero init
cap still reaches the search loop with `initializations_completed == 0` and
search-phase archive inserts; the spec JSON round-trips.

**Bench regression.** `bench restricted-r1-skills --seconds 10 --search-mode
alns`: best 430.86 = exhaustive optimum at 1 s and 10 s (0.00% gap) — the
ALNS floors hold; the suite's ALNS floor tests stay green. The new options
default to `None`, so the unset path is the unchanged search trajectory.
`fixtures/bench/optima.json` (fingerprint `gdmm-m21-block-recovery-source-leech-v1`)
is untouched — no feasible-set/ranking semantics moved; the bench re-measures
the same values.

**Known boundary.** A short stage whose capped warm-up is cut mid-skills may
report a partial-allocation build (structurally valid, constraint-report
infeasible) as its best — pre-existing reporting behavior (infeasible finals
rank below feasible ones); the warm-start chain seeds from it and the ALNS
repairs climb out, exactly as they did for random-init incumbents.

## 2026-08-12 — M21 pet-base-damage: pet basic attack = innate record, not the weapon-pool skill

The 2026-08-12 in-game capture (fixtures/captures/sorcerer-lvl100/
pet-briarthorn-16.json, build 24619876, Crucible/Ascendant, summon level 16)
records the Summon Briarthorn tooltip's "Thorned Claws" as 310-392 physical,
591 bleeding over 3 s, 445 physical retaliation. The model's locked pet row
computed 253-299 physical / 183 bleed/s from the weapon-pool
`petskill_thornedhorror_slash01.dbr` — a different record than the tooltip's.

Root cause (confirmed): the tooltip's attack section is the pet's INNATE
attack `petskill_thornedhorror_innate1.dbr` (display tag tagClass06SkillName06E
= "Thorned Claws"; the slash record shows in-game as "Ground Slam",
tagClass06SkillName06C). At summon level 16 the innate reads 176-223 physical,
123 bleed/s (3 s), 445 retaliation — the tooltip's retaliation matches this
base EXACTLY, and its physical/bleed are the same base scaled by the
Crucible+ascendant-difficulty modifiers (+76% / +60%; the +538% health scaling
also seen on the pet HP). GrimTools' petdb independently confirms: pet sheet
damage = innate attack x pet bonuses only (493-624 = 176-223 x 2.8 at level
16), with the slash record listed separately as the special attack. A
full-data scan of all 762 Pet records shows the pattern is universal: 486
pets carry the innate-attack passive + stat passive (the briarthorn shape),
104 have only the stat passive (raven family: basic attack 0), 21 item pets
have only the innate, 4 item pets only a weapon-pool skill, 147 have none.

Change: `pet_spawn_chain` now resolves the pet's basic attack as the
`Skill_Passive` with `isPetDisplayable` that carries flat offensive stats
(`offensive*Min/Max`, `retaliation*Min/Max`), falling back to the
`Skill_AttackWeapon` only when no innate attack exists. The innate growth
passive is the displayable passive without flats (this also corrects the
devotion hounds, whose attack passive precedes the stat passive in field
order). Pet evaluation semantics change: the pet fixture's locked pet_dps
moves 1862.6 → 1317.4 (innate 199.5 avg x 3.12 x 1.5 + 123 x 3.12 bleed =
622.44 x 1.5 + 383.76). The bench optima (fixtures/bench/optima.json,
fingerprint `gdmm-m21-block-recovery-source-leech-v1`) are unaffected: every
bench instance uses a synthetic model with manually constructed PetSpawn
records, so no instance's objective or optimum changes. The capture's
remaining +76% physical / +60% bleeding / +538% health multipliers are a
bounded unknown (Crucible challenge-mode + ascendant-difficulty +
champion-classification adjustments; the pet's own tooltip lines — +180% all
damage, +33% crit, +90% health — match the data exactly).

## 2026-08-12 — M21b+M21d: study CLI wiring + predeclared instance files (measurement surface only)

The M21b convergence-study contracts (budgets, checkpoints, lineage
fingerprints, durable writes, concurrency, reports) and the M21d oracle
telemetry are now wired into `gdmm study <instance> --budgets 1,5,15,60,300,900
--seeds <n> --out <dir> [--workers <n>] [--cold-seeds <n>] [--report-oracle]
[--resume]`, plus `gdmm study hash <file>` (pins a definition hash) and the
eight predeclared instances in `data/instances/*.json` (grenado-real, aar-real,
dar-real, dot-real, pet-real, retal-real, shapeshift-real, rotation-real) with
confidence manifests and pinned definition hashes verified at load time.

No evaluator, search, survival, or archive semantics changed: the runner maps
each instance's declared target/search block onto the existing `SearchEngine`
call, executes the locked cumulative budget schedule with atomic checkpoints +
run reports + study summary (`gdmm-run-report-v1`, `gdmm-study-summary-v1`),
validates every lineage fingerprint on `--resume` (fail-closed supersession
verified: a rebuilt binary invalidates the old lineage), publishes the 30 s
heartbeat status file, and runs the ALNS search with the M21d oracle telemetry
enabled under `--report-oracle` (per-seed + aggregate blocks, carried in each
report's `metrics.oracle` slot). The v1 runner's known boundary: the search
engine has no seeding API, so warm-start chains re-run each stage from scratch
under the same seed — per-chain init consumes the whole incremental budget on
real data (0 ALNS iterations), which is surfaced per step and reported
normally. The feasible set, ranking, and search coverage of every fixture the
suite evaluates are unchanged (smoke run on grenado-real reproduced the
fixture's per-hit scale; no search-path code was touched).

## 2026-08-12 — M21-g: pet extraction on 24619876 + build-pinned live-data fixtures

The installed game updated from steam-build-24512838 (data fingerprint
`1e81a1e4…`, records 82222) to steam-build-24619876 (fingerprint `d53bac85…`,
records 82297). Two changes land with it.

**1. Pet extraction fix (evaluator-relevant, evaluation semantics of pet
builds on the new data).** The update converted the player summons
(Briarthorn, Raven, Manticore, totems) from `Skill_SpawnPet` to
`Skill_TargetedSpawnPet` (the summon records' `Class` field changed; the
per-level `spawnObjects` pet records and every linked pet skill record are
byte-identical to the old build, verified against the old build's store
cache). `pet_spawn_chain` only accepted `Skill_SpawnPet`, so the converted
summons lost their pet contribution entirely (pet_dps 0.0 — a model gap, not
a value). The extractor now accepts both spawn types; all Pet-type targeted
spawns have link-identical per-level records in the current data, so the
level-1 canonical chain resolves exactly as before. The pet fixture's locked
pet_dps stays 1862.6 — the pet data itself did not change, only the record
type that gates its extraction.

**2. Build-pinned live-data fixtures (update robustness).** Every locked
live-data row (archetype regression rows, ARZ census counts, capture-manifest
fingerprint/version pins) is now governed by a machine-readable build registry
(`fixtures/registry.json`, build id → data fingerprint + census). A live-data
test against an unpinned build fails with the actionable
`gdmm fixtures repin` message instead of an assertion diff, and re-pinning is
deliberate: `gdmm fixtures repin --plan` writes the old-pinned vs new-value
diff to `fixtures/repin-diff.md`, `--yes` applies it, and the commit of the
diff is the human review step. Rows marked
`"status": "unresolved-on-<build>"` are a known model gap, not a value: the
harness reports them distinctly and the re-pin refuses them loudly.
Archetype fixtures keep their per-build locked rows in `expected_by_build`.

**Re-pin diff (24512838 → 24619876).** Census: root 34117/82700 →
34171/82816 records/strings, gdx1 18449/57206 → 18453/57248, gdx2 unchanged
16454/56690, gdx3 24283/70543 → 24307/70589; total records 82222 → 82297.
Capture manifests re-pinned to `d53bac85…` / steam-build-24619876. All ten
archetype rows re-evaluated and unchanged (pet 1862.6 included). The
optimizer's feasible set, ranking, and search coverage are unchanged on the
new data for every fixture the suite evaluates.

## 2026-08-11 — M21f: differential mutation harness + build-level fuzz corpus

Two measurement surfaces, no optimizer semantics changed.

`gdmm mutate <spec> --mutations <n> --out <json>` runs the eight mutation
classes from the M21f review (replace item, remove component, change augment,
move skill point, remove devotion, change proc binding, toggle buff, change
target profile) and writes a prediction report: per mutation the predicted
DPS/survival deltas, the direction, the prediction category (Strict /
Conditional / Numerical / Unknown) with its declared preconditions, and the
source attribution (per-source folds + damage-ledger diff). Strict claims are
verified against the model's own delta; a contradiction is a hard failure in
the report.

The fuzz corpus (fixed seeds in the suite, `GDMM_FUZZ_ITERS`-gated extended
run) asserts the nine review invariants plus the M21c metamorphic checks. It
pinned three pre-existing findings (each an ignored regression test with its
seed):

1. `gd_evaluator::ledger::fold_sources` folds each skill in isolation, so an
   allocated modifier folds at level 0 inside its parent's source instead of
   its full-build level — the documented provenance-sum contract is violated
   on builds with allocated modifiers (seed 20260811, spec in the pinned
   test).
2. The rotation simulator consumes the attack-speed-display-adjusted sheet
   while the static pipeline deliberately consumes the unadjusted value, so
   weapon-APS-driven mains diverge between the arms (seed
   18172140278299338069).
3. The static plain rate is 1/cooldown and ignores the cast/animation gate
   when cooldown > 0, while the simulator gates by max(C, cast time) (seed
   5464936303824224913).

Invariant 9 (static vs one-skill rotation) is asserted under the documented
preconditions excluding these classes plus buff-window mains, offensive
procs, channeled mains, and cooldown-reset passives.

## 2026-08-11 — M21-D D8: durable fail-closed archive checkpoints

Periodic diverse-search checkpoints and final M18/M21 archive outputs now use
one durable atomic replacement path. It serializes before touching the
destination, creates a unique same-directory temporary file with `create_new`,
writes and flushes it, syncs the file, atomically renames it over the prior
archive, and syncs the parent directory on Unix. Every error is returned. A
failed serialization never produces a valid-looking error JSON, and failures
through rename preserve the exact previous archive. Parent-sync failure is
post-commit: it returns an error while the destination remains the complete new
file. Stable Rust cannot portably sync a Windows directory, so Windows performs
the same file sync and same-directory rename but does not claim power-loss
durability for the directory entry.

`SharedArchive` now clones a consistent discovered-archive snapshot under its
mutex, then builds JSON and performs all durable I/O after releasing the lock.
Checkpoint failures are sticky, set a shared stop flag, and make the diverse
run return an error at the current archive boundary. On a deterministic
1,024-entry, 954,829-byte checkpoint, two pre-change release runs blocked a
competing archive lock for 43.041-44.667 ms; two post-change runs held it for
40.739-40.817 ms (the deep snapshot clone), a 5.2-8.8% reduction. JSON
construction and the now-stronger flush/fsync/rename/parent-sync sequence no
longer extend that mutex hold.

This changes persistence and failure behavior only. The feasible set, ranking,
archive membership rules, and search coverage are unchanged on successful
runs. A run that cannot persist a due checkpoint now stops instead of silently
continuing.

## 2026-08-11 — M21-D D2+D7a+D7b: target-frontier reseed repair

An accepted ALNS candidate now updates the incumbent and chain best before a
scheduled target-cell repair. A successful archive reseed is therefore the
iteration's final incumbent transition and cannot be overwritten by the
candidate it followed. The reseed counter increments only when the searchable
build semantics actually change; deterministic tests pin the final incumbent
and best with canonical build hashes.

Automatic target repair now uses exactly the last `recent_window` accepted
cells (`0` selects no target). It considers only absent, nondominated frontier
neighbors reached by adding one on one sign-folded epsilon-grid axis; it does
not enumerate multi-axis combinations. Candidates rank by low local density,
then Manhattan distance to the nearest viable archive seed, then deterministic
user-weight, cell, axis, and hash tie breaks. Positive user weights select
eligible oriented axes. The selected step becomes a one-hot direction bias;
on buttons, APM, and farm, an oriented `+1` means one raw epsilon lower.

The target request carries typed archive-visible hard floors: minimum survival
and clear, and maximum buttons, APM, and farm cost. Shared base constraints are
already required for insertion; incompatible target cells and seeds are
excluded, and the chain rechecks the complete constraint report before
installing a seed. Feasible-set and evaluator semantics are unchanged. Search
coverage changes because scheduled repairs now persist and steer only toward
absent, compatible one-step frontier cells.

## 2026-08-11 — WS-1d: source-aware life leech (evaluation and survival-ranking semantics change)

Life leech is now one target-specific evaluator contract shared by static
skills, WPS rows, rotation skills, modeled devotion damage procs, scenario
survival, and the allocator/diverse fast ranks. Skill-local ADCTH applies to
that skill's eligible direct damage. Equipment/global ADCTH applies only
through the skill's weapon-damage effect and caps at 100% WD. The damage basis
is the damage actually dealt after target resistance, physical armor, and
crit. DoT and player-owned pet damage return zero player health. Static or
unbound damage procs remain explicit zero-healing terms until a trigger rate is
modeled; no path estimates healing from aggregate DPS.

The installed Steam build 24512838 / data fingerprint
`1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1`
establishes the field units: 514 nonzero production records author fixed ADCTH
in `offensiveLifeLeechMin`; the sole nonzero `offensiveLifeLeechMax` record is
`records/sandbox/jakub/test_sword.dbr`; and chance-gated sources pair
`offensiveLifeLeechChance` with the authored Min value (for example,
`records/items/lootaffixes/completion/b34_weapon_chanceleech.dbr` is 33%
ADCTH at 5% chance). The previous
Min/Max sheet average therefore halved ordinary fixed values, and the survival
path then applied that scalar to all DPS, including DoT and pets.

**Ranking impact**: survival objectives, survival floors, diverse ranks that
consume survival, and their selected builds can change. The structural
feasible set is unchanged except where a survival floor is enabled. The
final combined shield-block-recovery and source-leech semantic benchmark
fingerprint is `gdmm-m21-block-recovery-source-leech-v1`.
Adversarial tests pin pure WD healing, the >100% WD cap, skill-local versus
global eligibility, chance/source pairing, DoT and pet exclusion, target
mitigation, WPS attribution, proc eligibility/exclusion, static/rotation
parity, and allocator/full survival parity.

## 2026-08-11 — WS-1e: shield block recovery renewal model (evaluation-semantics change)

Shield items now retain `blockRecoveryTime` as seconds, while additive
`characterDefensiveBlockRecoveryReduction` sources from gear, devotions, and
skills remain a raw percentage total until the final 0-100% clamp. The
installed Steam build 24512838 data (fingerprint
`1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1`)
contains 361 nonzero shield recovery records with representative values
0.50-1.20 and 44 nonzero recovery-reduction records with values up to 100.
The English data tags render the latter as a percent reduction to shield
recovery time, which establishes the field units and multiplicative
combination used here.

For base block probability `p`, the scenario's landed-hit rate `lambda`, and
post-reduction recovery time `c`, successful blocks now occur at
`p*lambda/(1+p*lambda*c)`. Mean incoming damage therefore uses the effective
per-landed-hit probability `p/(1+p*lambda*c)`. Zero recovery preserves the
previous expected-block result; missing block amount or chance disables the
effect. Temporary defensive-buff reductions are subtracted from the baseline
and reapplied only in their scheduled windows. The deterministic burst second
moment still squares expected post-block damage, so block-event variance is a
documented approximation rather than a Monte Carlo simulation.

This lowers survival and burst scores for shield builds when landed hits can
arrive during recovery. Structural legality is unchanged, but scenario floors,
balanced/Pareto ranking, and shield-build optima can change. Non-shield builds
and zero-recovery synthetic fixtures are unchanged. The block-only branch's
exhaustive synthetic table was regenerated with identical optimum values.
After source-aware leech integration, the combined table uses
`gdmm-m21-block-recovery-source-leech-v1`.
## 2026-08-11 — M21-D D1+D5+D6: diverse scalarization and reporting repair

Objective-diverse runs now carry the configured unique `--hv-dims` subset into
both discovered-front and compacted-front exact hypervolume calculations and
the run report. The default remains `dps,survival,clear`. Exact hypervolume
fails closed above four dimensions; a 64-point recursion baseline measured
about 0.77 ms at 3D, 11.34 ms at 4D, 165.22 ms at 5D, and 2.75 s at 6D, so the
CLI no longer accepts dimensional growth that the current recursive algorithm
cannot safely support.

Random scalarization chains now sample Dirichlet(1) weights from normalized
exponential variates `-ln(U)` for `U` in `(0,1]`. The old `-ln(1+U)` transform
was not a Dirichlet draw and compressed the sampled chain directions.

Diverse scalar scoring, hard-target deficits, exact-HV coordinates, and
target-cell user bias now share one epsilon-scaled, direction-aware transform. Lower
buttons, APM, and farm burden therefore steer toward lower raw values, and raw
DPS units no longer swamp equally weighted small-unit targets. The feasible
set and archive dominance semantics are unchanged. Search coverage can change
because random-chain weights, infeasible-state ordering, and target-cell
reseeding now follow their declared distributions and directions.

## 2026-08-11 — M21-D D3+D4: transactional archive insertion and cap handling

Archive insertion now validates a candidate without mutation, then returns an
exact accepted delta: inserted cell, replaced same-cell representative,
dominance removals, and net length change. A rejected same-cell challenger can
no longer delete the old representative before a later dominance check.

The shared archive applies this transaction before enforcing its hard cap. It
capacity-evicts the weakest resulting entry only when the accepted delta leaves
the archive over capacity. Same-cell replacements and new cells that remove
dominated entries therefore do not evict unrelated cells. Only capacity
evictions enter the bounded history used by the offline-compacted view;
replacement and dominance removals are semantic archive decisions. A zero
history cap retains nothing without panicking. Rejection counters and the
compressed journal now report rejection reasons and accepted deltas separately
from capacity eviction.

Feasible-set and evaluator semantics are unchanged. Uncapped archive membership
is unchanged for valid inputs; capped diverse-search coverage changes because
spurious evictions no longer discard unrelated nondominated cells.

## 2026-08-11 — WS-1c: channeled DoT application rate (rotation-evaluation semantics change)

Rotation mode now applies a channeled skill's DoT at `hold_fraction ×
ticks_per_second`. The application frequency no longer depends on the skill's
direct-damage magnitude or multiplies the tick rate twice. The same application
rate now scales the rotation result's direct per-type breakdown. Rotation DoT
also receives the same outgoing crit multiplier as the static evaluator. A
fully held single channel and a single non-channel DoT skill therefore
reproduce static DPS.

**Ranking impact**: rotation-mode builds with DoT can move in rank; for
channeled sources, same-source saturation now follows actual channel occupancy
and authored tick frequency. Static evaluation, legality, and the feasible set
are unchanged. `fixtures/bench/optima.json` and `gdmm-ma-eval-v1` are
unchanged by WS-1c: the stored exhaustive table is static-only, and its
documented two rotation floor fixtures are non-channeled single-skill
instances. The later fingerprint/table regeneration recorded under WS-1b is
solely attributable to the physical armor correction. Adversarial tests pin
direct-damage magnitude independence, a 50%-hold × 4-ticks/s saturation case,
per-type direct-rate units, and static/single-skill equivalence.

## 2026-08-11 — WS-1b: physical resistance before armor (evaluation-semantics change)

Physical damage now applies effective target resistance before armor at every
outgoing evaluator path (ordinary main skill, weapon-pool attack mix, pets,
damage ledger, and rotation procs) and at the survival model's incoming-hit
mixtures. The armor helper is named `armor_factor_post_resist` and requires a
post-resistance physical hit, making the call contract explicit. The damage
ledger attribution now reports the post-resistance hit before its armor factor.

This removes an optimistic physical-damage bias whenever resistance and armor
are both nonzero. The adversarial fixture is 1,000 pre-resistance physical
damage, 50% resistance, 400 armor, and 100% absorption: 500 reaches armor,
which absorbs 400, leaving 100 (the old order left 300). Structural legality
is unchanged, but DPS, survival scores, survival-floor feasibility, rankings,
and real-data optima can change. The known-optimum synthetic library uses
zero-resistance, zero-armor targets, so its optimum values remain unchanged
after regeneration; its evaluator fingerprint is advanced to identify the
corrected semantics.

## 2026-08-11 — WS-1a: direction-aware balanced archive selection

The `balanced` archive preset now converts every dimension to desirability
before applying weights: maximized dimensions use `(v - lo) / (hi - lo)`,
minimized dimensions (`buttons`, `apm`, and `farm`) use
`(hi - v) / (hi - lo)`, and degenerate dimensions remain 1.0. Previously the
minimized dimensions used the maximize formula, so a build with more buttons,
more actions per minute, or higher farming burden gained balanced score.

This changes only balanced archive ranking; archive membership and the feasible
set are unchanged. An adversarial test pins that a higher-DPS build with higher
button burden loses when the configured button weight outweighs its DPS gain.
The selector benchmark and performance result are recorded in
`docs/OPTIMIZATION_LOG.md`; the selected build is identical before and after
the bounds-scan optimization.

## 2026-08-06 — M21a (Track A): capture-ingestion tooling — compare-capture, capture-rolls, mechanics matrix (no evaluation semantics changed)

**Tooling shipped** (all fail-closed, no values ever inferred):
- `gdmm compare-capture <manifest.json>`: validates the `gdmm-capture-set-v1`
  manifest (schema version, fingerprint match vs the loaded data, level
  match, state-discipline fields `toggles`/`form`/`notes`/`screenshots`
  present, roll-observation integrity), imports each state's save (v11
  capable), runs the ledger, and renders the protocol's per-term table —
  raw skill damage, flat modifier pool, converted-in, % pool,
  total-damage multiplier, final tooltip min/max (the pipeline's min/max
  sides carried through conversions and the % pool, averaging to the ledger
  hit exactly) — plus every ledger line. `game-derived` fills ONLY from the
  manifest's recorded `game_derived` map; unsupplied fields render
  "pending". JSON + rendered table; nonzero exit on any validation failure.
- `gdmm capture-rolls <manifest.json>`: attaches `rolls_observed` to the
  matching corpus triple (canonical slot/stat, range within half a unit of
  the data range) as `roll: Some(v)`; unmatched or ambiguous observations
  fail the run. At >= 100 observed rolls the four-question analysis
  (KS uniformity via the M20 machinery, quantization, same-item cross-stat
  correlation, seed-dependence via Spearman) runs and writes
  `docs/roll-analysis-verdict.md`; below that: "insufficient — need N more",
  no inference.
- `gdmm mechanics-matrix`: regenerates `docs/mechanics-matrix.md` from the
  M1 coverage audit (data-rule cells), the repo's unit-test names, the M5
  archetype fixture tags, and the 11 capture states (all cells "pending
  capture").

**Model surface added** (no evaluation semantics moved): `compute_hit` now
carries `hit_min`/`hit_max` (per-type tooltip-range sides; in the unclamped
case they average to `hit` exactly); `ledger::capture_terms` extracts the
protocol terms and verifies the ledger reconciles before emitting anything.
Feasible set / ranking / DPS numbers unchanged. **First live numbers from
the REAL v11 Sorcerer save** (Grenado, 12 pts + 14 gear): model lightning
% pool 2374, converted phys→lightning 2827 + fire→lightning 466, final
tooltip lightning range 82426.7–95563.6 — the comparison the campaign's
screenshots will resolve; the review's 354-pt gap and ~44.8× multiplier
remain open until the owner records game values.

**Open items**: no observed rolls yet (0 < 100 → verdict document not yet
written, correctly); block-2 health formula still open (energy solved);
the debug-only `dev_mode_rejects_unknown_fields_on_installed_data` test
fails against the installed data (NPC-gear fields `armorClassification`,
`characterEnergyAbsorptionPercent` unconsumed — pre-existing, excluded from
release gates).

## 2026-08-06 — M21a: save-format delta ("v11 crack") — current-format saves import (importer-coverage change)

The level-100 Sorcerer's save and every other current-format bottle save now
import (previously: "inventory block version 11, only 4 is supported"). The
"v11" was never an archive version: **all saves, old and new, are archive
version 8 with header version 2**. The current-format saves carry inventory
block (kind 3) version **11**, stash (kind 4) version 11, skills (kind 8)
version **8**, and play summary (kind 16) version **12**; the v4-era saves
carry kind-3 v4 / kind-4 v6 / kind-8 v5-6 / kind-16 v11. Both generations
coexist in the same bottle (the game does not upgrade old saves). Every block
version found is documented by the public GDCX reference
(codeberg.org/alex-ilchukov/gdcx v2.0.0): the format delta was porting the
documented layouts, not reverse engineering.

**What changed for the importer** (`gd_model::save`): the item record comes in
two pseudo-versions; v2 (inventory/stash block 11) adds the ascended affix
record, an unknown string, and the seed/affix reroll counters after the amount
— and still stores **no resolved stat values** (see the verdict below). Skills
block v8 adds a per-skill "locked" flag; the import drops locked skills and
item-granted skills (`records/skills/itemskills*`, e.g. the v8 potion
modifiers) from the spec, since the evaluator sources item skills from gear.
Play summary v12 adds ascendant champion kills + hidden chests opened. The
per-item seeds, the reroll counters, and the ascended affix ride along in the
imported spec (`rolls.*_rerolls`, `gear.*.ascended`). New commands:
`gdmm dump-save` (version/block dump: header/archive version, per-block
kind/version/size/offsets/decryption-state checksum) and `gdmm v11-corpus`
(preserve original current-format saves + decoded per-save summaries +
README under `results/v11-corpus/`).

**Prioritized verdict — saves store ONLY seeds, never resolved rolls.** Both
item pseudo-versions (documented by GDCX `Item`, cross-checked by Odie's
gd-edit for the v4 layout) contain record paths, the three roll seeds
(`item_seed`/`component_seed`/`augment_seed`), and counters only. The v11
delta adds the ascended affix + reroll counters (the game's re-roll feature),
not values. The M20 verdict stands with stronger grounding: the roll corpus
grows from 166 to 301 triples (all 8 saves parse) with 0 observed rolls.

**Character-sheet data in the save**: block 2 stores final physique/cunning/
spirit plus health/energy, but the stored health/energy are **base (naked,
pre-gear) quantities, not the final sheet**: energy = 250 + 2×(spirit−50)
exactly on all 8 real saves, and the stored values are ~2.5-6× below the
model's full-gear life/energy. The checked-in `sorcerer_fixture.gdc` stores
12119/6118 — matching the model's computed 12006/6108 — which makes that
fixture an EDITED/synthetic save, not a raw game output (flagged: the M11-era
block-2 "health/energy are final values" assumption only ever held against the
fixture). The save has no resists/OA/DA at all; the M21a naked-state tooltip
captures are the arbiter for the base-vs-final question.

**Decryption verification**: a straight-line GDCX-faithful reference
implementation (seed → state → translation table → block framing, written
independently of the Reader) agrees with gdmm's stream at every outer block of
every real save; the block-end zero markers (the game's raw end-of-block
state) verify on all 15 blocks of all 8 saves.

Feasible set / ranking / DPS numbers are unchanged by this milestone: the
importer gains coverage (all bottle saves import) but no evaluation semantics
moved. **Open items**: the block-2 health formula (energy is solved, health is
not linear in the stored attributes alone); the corpus summaries have no
independent GDCX decode to cross-check against (Go unavailable on this host —
the GDCX source was read as executable documentation); save writing/byte-exact
round-trip (levels 3-4 of the brief's criteria) remains out of scope.

## 2026-08-06 — M14: joint attrs+gear repair oracle (search-coverage change; the brief's "(b) built" path)

**Measurement first (the M14 progression rule).** The failure table
(`bench --search-mode alns --report-failures`) over the restricted library
finds exactly ONE demonstrated repair-class bottleneck: the brief's
`requirements` class on `restricted-r8-requirements`. Every other candidate
class (resistance completion, slot compatibility, set counts, skill budgets,
component/augment legality) shows zero requirements traps across the library
and holds its optimum at 0.00% in ALNS mode (R3's 2.12% and grenado's 3.16%
coordinate plateaus were already closed by M13's skill repairs; the M14 sweep
re-measures them at 0.00%). R8: 2,849 trapped iterations across 12 seeds
(the attribute allocator's DPS-tie returns the first distribution and the
gear beam cannot equip the strength-required amulet at those attributes);
the beam-only repairs close ZERO traps; the M13 gap 194.92 vs 196.28 (0.69%)
persists deterministically.

**Tool decision: no OR-Tools.** The brief's ref [5] itself notes integer
constraints cannot represent the exact nonlinear DPS model, and its
integration rule makes the oracle result a candidate that the exact evaluator
re-scores — a linear surrogate would add approximation with zero fidelity.
The demonstrated joint space is tiny (R8: 6 attribute distributions x 20
candidates), so the smallest exact solver is a hand-rolled enumeration over
the joint attrs x slot space (`gd_model::oracle::JointAttrGearOracle`): every
candidate's own fully folded base and the evaluator's exact rank decide
(identical to the exhaustive solver's legality), 69 exact evaluations close
the gap, and no new dependency enters the workspace.

**Oracle design.** New repair operator `attrs_gear_joint` (the ALNS repair
pool grows from 9 to 10): when a candidate-pool item's requirements are unmet
at the build's current attributes (the "requirements trap", measured by a
cheap character+gear fold), enumerate the affected slots' pools (the gear
beam's prefiltered candidates plus every requirement-bearing item the
prefilter dropped) x attribute distributions, and apply the exact-rank winner
when it strictly improves the state. Small attribute budgets (<= 20 points)
enumerate the FULL distribution set (R8 exact); the level-100 budget (109
points -> 6105 distributions) uses the requirements frontier (the minimal
distributions satisfying each interesting item's requirements) because the
full product is not an inner-loop cost — the exact attribute allocator then
refines the distribution on the new gear, so the joint move is exact at the
point of coupling. A slot swap clears the slot's affixes/addons (they belong
to the old base item); candidates are checked against their own folded base
with the exhaustive solver's `gear_requirements_met` rule; the oracle never
ranks against the incumbent (the loop's exact evaluation and SA acceptance
decide) and its reported builds pass the full validator (tested).

**Measurement surface.** `AlnsStats`/`OperatorStat` gain the requirements-trap
counters (trap iterations/closures per chain and per operator) and
`render_failures()` prints the per-class failure table; `bench
--report-failures` exposes it. The measurement overhead is two char+gear
folds per ALNS iteration.

**Search-coverage impact.** The ALNS chain can now reach states the
coordinate phase order cannot: joint attrs+gear moves that are unreachable
by any beam-only destroy+repair combination. Headline: R8 ALNS gap closes
0.69% -> 0.00% (best 196.28 = exhaustive optimum at 1 s and 10 s, 12/12
seeds; coordinate mode unchanged at 0.69%, as the oracle is ALNS-scoped).
The already-solved instances hold their optima in ALNS mode; feasible-set
semantics are unchanged (the oracle enforces the same legality the solver
does; no constraint changes).

**Open items**: the frontier mode's leftover-point placement is a 3-variant
sample of the full simplex (bounded for the level-100 budget; the exact
attribute allocator refines afterwards) and the trap base excludes
skill/devotion-granted attributes (over-reports on real data only — the
per-candidate checks are exact); both are documented in `oracle.rs`.

## 2026-08-06 — M18: Pareto archive + user-facing presets (output/objective surface change)

**The scalar-objective surface is replaced by an epsilon-dominance Pareto
archive over eight dimensions.** Every restart-final constraint-feasible build
is inserted into the archive (the search result pipeline's per-iteration hook);
the archive keeps the epsilon-nondominated set, at most one representative per
grid cell, never two entries with the same M12 canonical build hash (semantic
dedup, exact structural check on hash match). Insertion is order-independent
(pinned by tests). Dimensions and their documented default epsilons:

| dim | direction | source | default epsilon |
|---|---|---|---|
| `dps` | max | the objective's primary DPS (per-profile primary for ensemble/clear) | 500 |
| `clear` | max | M15 aggregated clear score (default ensemble, clear profiles) | 0.05 |
| `survival` | max | M17 worst-scenario TTW-with-sustain (300 s cap) | 3 s |
| `burst` | max | M17 worst-scenario 99th-percentile burst-window survival margin (life / burst damage) | 0.25 |
| `energy` | max | sustained surplus ratio `(regen − cost)/max(regen, cost, 1)` | 0.1 |
| `buttons` | min | A rotation-button count | 1 |
| `apm` | min | A estimated presses per minute | 10 |
| `farm` | min | M11 attainability proxy: 1.0 per ascended affix + 0.25 + jitter/100 per other affix | 0.25 |

`--archive-eps dim=value` overrides any epsilon. The archive is disabled by
default (zero overhead); `--archive <path>`, `--preset <name>`, or
`--objective balanced` enable it. When enabled, each restart-final build costs
one extra default-ensemble evaluation (8 DPS passes) + one default-scenario
survival evaluation (6 DPS passes) — the M15 clear and M17 survival/burst
dimensions are always computed, independent of the configured objective, so
the front is comparable across objectives. Rotation mode archives the
rotation-mode evaluations.

**`--objective balanced` is redefined (the M17-deprecated scalar compat mode
is removed by this milestone).** It now runs the dps search and reports the
archive's balanced selection: the entry maximizing the sum of the
min-max-normalized archive dimensions (equal weights, overridable via
`--balanced-weight dim=weight`). `--dps-weight`/`--survival-weight`/
`--baseline-*` are still parsed but ignored (warning printed). `--objective
dps` reports the archive extremum on `dps`; `--preset` adds documented
selection rules: `celestial-killer` (max dps with worst-scenario survival ≥
30 s), `campaign-clear` (max clear with worst-scenario survival ≥ 60 s),
`survivalist` (max survival, tie-breaks burst / complexity / dps). Every rule
is pinned by a unit test on a fixture front.

**Output**: `search --archive front.json` writes the full front (JSON: the
epsilon grid, the scored target, and per build a canonical-hash hex, a
re-evaluable spec-shaped build, and the per-dimension scores); `gdmm archive
front.json [--dimensions dps,survival,clear] [--format csv]` renders it (no
game data needed — the file is self-contained). The archive JSON round-trips
(serialize → parse → render, tested).

**Search/ranking impact**: the search's ranking is unchanged (the archive is
passive bookkeeping plus output); the M9 bench metric "unique nondominated
solutions" is now the archive's distinct-hash count (previously a
dps/life/da/armor dominance count over the reported builds) — the bench
enables the archive on every instance run. Feasible-set semantics: unchanged
(the archive keeps feasible builds only; infeasible finals are excluded, as
before).

**Open items**: under a single-objective search the restart-finals converge
into one epsilon cell on real data (observed: a 60 s grenado dps run archives
1 entry), so preset selections commonly fall back to the extremum — the
diversity the presets can select from is bounded by what the search explores
(M13/ALNS territory, out of scope here); the bench instances use the
user-facing default epsilons (calibrated for real data), so their archive
counts collapse along `dps` but still vary along survival/burst/energy/
buttons/apm; `farm` is a documented proxy (affix + jitter burden), not a
drop-rate model.

## 2026-08-06 — M17: scenario-based survival + circuit breakers (evaluation-semantics change)

**The survival scalar is replaced by a scenario ensemble.** The old
`balanced` objective (geometric mean of life/DA/armor×absorption vs a
baseline) was not physically meaningful for endgame builds and is now a
DEPRECATED compat mode: `--objective balanced` still computes the old scalar
exactly (all old flags work, a deprecation note points to the replacement),
but survival semantics now live in `--objective robust` (alias `survival`).

**Scenarios** (six presets, calibration documented in
`gd_model::survival::Scenario`): `trash-aoe`, `fast-small-hits`,
`large-burst`, `spell-burst`, `sustained-boss`, `celestial`. Each defines
the attacker's OA/crit vs the player's DA (hit chance), attack rate,
expected incoming DPS by type, a normalized hit-size mixture, the
99th-percentile burst window, the CC it applies, and the enemy's defensive
profile (the leech source).

**Outcome metrics** per scenario: hit chance vs DA, landed hits/s, expected
incoming DPS (base and with breaker coverage), effective sustain (life regen
+ life leech at the M16 rotation's per-scenario DPS, reduced while CC'd),
time to death with no healing, time to death with sustain (capped at the
300 s horizon), the mitigated burst-window percentile damage, burst
survival with and without breaker coverage, CC exposure (seconds
CC-vulnerable per second after `defensiveCrowdControl`, capped at its max),
and per-breaker coverage (triggers/min, window uptime, counterfactual
damage reduced).

**Determinism**: the model is a deterministic event simulation (never Monte
Carlo) — the OA/DA roll, dodge, and block enter as expected values per hit,
health is piecewise linear between breaker events, and burst percentiles
use a compound-Poisson normal approximation with Acklam's inverse-normal
quantile.

**Circuit breakers** (stateful, not averages): `Skill_PassiveOnLifeBuffSelf`
records (Blast Shield, Arcane Will) trigger when expected health drops to
`lifeMonitorPercent`, apply their payload (flat/percent absorb, DA, resists,
deflect, dodge) for `skillActiveDuration`, and re-arm after
`skillCooldownTime` — the cadence emerges from the scenario's hit process
exactly like the M16 stream. On-hit defensive procs (Vindictive Flame)
deliver attacker CC (stun/slow/fumble) at the §8.1 renewal rate `pλ/(1+pλc)`
on the landed-hit stream (gated on the scenario enemy being CC-eligible).
Pressed defensive buffs (Arcane Shield) apply their payload during the M16
action stream's windows (static isolated cadence in static mode). The
sheet's full-health baseline leaks pressed-buff stats (the `Skill_Buff*`
classifier folds them as permanent), so the survival evaluator subtracts
each active-buff breaker's payload from the sheet-derived defense and
re-applies it during the windows — nothing is double counted.

**New player defense inputs** (folded into the sheet, previously ignored by
the M1 coverage): life leech (`offensiveLifeLeechMin/Max`), flat/percent
damage absorbed (`damageAbsorption`/`damageAbsorptionPercent`), dodge
(`characterDodgePercent`), CC resistance (`defensiveCrowdControl` +
`defensiveCrowdControlMaxResist`), shield block
(`defensiveBlock`/`defensiveBlockChance`). Block, fumble, and the
attacker-CC payload fields are documented approximations of the M1 coverage
reference (the data carries no player-side fumble stat). The circuit-breaker
trigger fields (`lifeMonitorPercent`, `lifeMonitorCooldown`,
`thresholdDuration`) and attacker-CC stats move from "unsupported" to
"supported" in the coverage report.

**Wiring**: `--objective robust|survival` aggregates the per-scenario scores
(`min(TTW-with-sustain, 300 s)`) with the M15 modes (weighted/geometric/
worst/cvar20/primary-with-floor), and the per-scenario floors
(`--min-survival <scenario>=<seconds>`, or `--floor` under this objective)
are hard constraints folded into the constraint report like the M15 floors.
`build <spec> --scenarios <list|all>` prints the per-scenario outcome table.
The allocator's fast path evaluates survival with the static cadence
(rotation mode is a whole-build concern, matching the existing
rotation-in-allocator behavior); the whole-build path uses the M16 stream.

**Ranking/feasible-set impact**: builds now rank by scenario survival (the
ensemble objective) or satisfy the per-scenario TTW floors instead of the
life/DA/armor scalar; the `balanced` objective's numbers are unchanged when
requested (compat mode). The M1 coverage report's supported/unsupported
counts change (new defense and breaker fields consumed). The acceptance
fixture's sheet now carries the new defense fields; its life/DA/resists
values are unchanged (the acceptance sheet never carried absorb/dodge/leech).

**Performance note**: the per-candidate survival evaluation adds six
per-scenario DPS passes (the leech source) plus the breaker extraction; the
extraction now uses per-call vocab-index tables and a one-pass gear bonus
map instead of per-skill `gear_skill_bonus` scans, and the affix/augment/
component lookups are indexed (`ItemDb` path indexes with a linear fallback
for synthetic databases).

**Open items**: percent-life heals (`skillLifePercent`) are not modeled as
sustain; the burst percentile ignores the crit roll's own variance; the
percentile event is realized as a uniform rate multiplier over the window;
on-hit CC uptime is capped at 100% (no diminishing returns); the scenario
presets' magnitudes are qualitative calibrations pending in-game
measurements; the Pareto archive (M18) will consume these per-scenario
outcomes.

## 2026-08-06 — B: explainability / ablation reports (new output; no evaluator or search-semantics change)

New `gdmm explain <spec>` command produces the three-section first-class
ablation report: per-item ablation (DPS/survival delta of removing the piece
and each sub-piece, constraints repaired, set bonuses enabled, skill bonuses/
modifiers contributed, best alternative from the slot's searched candidate
pool with the score difference), per-skill per-point marginals with
breakpoints and mastery unlock notes, and per-constellation devotion ablation
(granted stats, affinity dependency chain incl. temporary-feeder detection,
proc binding with expected trigger rate — stream-derived under `--rotation`,
static estimate otherwise). The search result header now links to an explain
run for the saved spec, and the search prints the retained per-slot
runner-ups of the final gear pass.

**No evaluator or ranking semantics changed.** No feasible-set change. The
only search-side change is additive retention: the gear beam keeps the
top-`RUNNER_UP_CAP` (8) rejected candidates per slot from the final gear
pass's scan scores (pure bookkeeping — the beam's decisions never read it;
`SearchOutcome.slot_runner_ups` is aligned with the reported builds). Bench
equivalence proven: `bench restricted-r2-gear --seconds 10` reproduces the
optima table row (364.05, gap 0.00%), and the M9 floor tests pass unchanged.

**Round-trip honesty** (the milestone's deliverable): every reported delta is
computed through the M12 exact incremental path (`BuildDelta`) and every
reported state is ALSO evaluated through the full fold; any disagreement
fails the command. The acceptance fixture verifies 231 states; every M5
archetype fixture's inner spec and both devotion-layout fixtures verify
cleanly (35-36 states each). The honest fixture's M4 ledger residual stays
0.000000.

**Evaluator-bug hunt result**: the sweep found NO incremental-vs-full
inconsistency (the M12 metamorphic equivalence holds on every fixture state).
One report-orchestration bug was found and fixed by the sweep itself (the
per-slot "best alternative" could return the equipped item; the winner
selection now excludes it). A pre-existing test-module compile break in
`ledger.rs` (missing `ItemSkillModifier` import, present on main) was fixed
to make the suite build.

**Data observations for the owner (not fixed — outside B's scope)**: the
installed player-skill records all carry `skillMasteryLevelRequired = 0`, so
`mastery_req` is 0 for every player skill, the allocator's mastery-unlock
moves never fire on real data, and the explain mastery section reports no
unlock steps (the unlock mechanism is unit-tested with a synthetic
requirement). The mastery requirement the game enforces in-game is not
represented in this data version's skill records. The archetype fixture
files under `fixtures/archetypes/` are wrapper documents ({name, spec,
evaluations, ...}); `gdmm explain` (like `gdmm build`) consumes a spec —
the honesty sweep extracts the inner `spec`.

## 2026-08-06 — M16: rotation scheduler + rotation-aware proc/devotion binding (evaluation-semantics change)

A new rotation engine (`gd_model::rotation`) simulates a player following a
priority list of the build's active skills and produces the DPS the rotation
actually achieves. In rotation mode (`--rotation` on `build`, `search`, and
`bench`, plus a spec `"rotation"` block and the `--rotation-seconds`,
`--max-actions-per-minute`, `--movement-uptime-loss` flags), **the rotation DPS
replaces the static per-skill rate DPS in the objective**: `BuildResult::dps`
is the rotation's sustained DPS on the action stream, `energy_cost_per_sec` is
the stream's average cost (so the M6 energy verdicts are rotation-aware), and
`BuildResult.rotation` carries the action log, energy trace, per-skill ledger,
and the proc binding table. Static mode is untouched (all M4/M5/M7/M9/M15
numbers unchanged; the M9 bench table reproduces exactly under `--rotation`).

**Scheduler** (deterministic event simulation, never Monte Carlo; all times
exact, no tick quantization):

- Per skill: post-CDR cooldown from cast initiation, cast/animation time
  (the M7 `a`, cast-speed scaled; weapon skills use the attack interval,
  channeled skills occupy the actor for their hold), per-cast reset chance
  (M7's q, build-wide from `skillCooldownReduction >= 100` passives), charges
  (`cooldownCharges`/`cooldownChargeRechargeTime` when the data carries them;
  multi-charge skills chain back to back through the pool), per-use energy
  cost (local + global mana-cost reduction, charge-skill normalization), and
  the buff window (`skillActiveDuration` — duration buffs re-press exactly
  when the window expires).
- Resets are resolved at expectation: each cast schedules the next at
  `q·a + (1-q)·max(C, a)`, so a single-skill rotation reproduces the M7
  isolated rate exactly (verified tick for tick on the fixture). The reported
  rate is casts/window — the opening sequence is part of the DPS.
- Priority scan at every event; the actor is a single resource, so skill
  occupancy (B's long animation pushing A's next cast) is the scheduler's
  core content. Movement interruption (configurable uptime loss, default 0)
  interleaves no-cast pauses; `max_actions_per_minute` caps press starts at
  60/MAPM (milestone A's constraint, derived locally — A is not merged).
- Energy is the M6 integral model evaluated on the stream (cost charged at
  the stream's average rate); the dry-out time equals M6's `burst_seconds`
  verdict exactly (unit-tested on the same BuildResult through
  `BuildConstraints::evaluate`).

**Rotation-aware proc binding (7C)** — the 7B offline approximation did not
exist, so binding is defined directly by the stream: every allocated proc
star (`*_skill.dbr`, parsed from `templateAutoCast` controllers such as
`cast_@enemyonattack_20%.dbr` into `DevotionDb::procs`) is bound to the
rotation skill maximizing its expected trigger rate — on-attack per attack,
on-crit per crit (rate × crit chance, target-dependent), on-any-hit per hit
(rate × expected targets). With a proc ICD the trigger rate is the renewal
rate `pλ/(1 + pλc)`; the §8.1 uptime formulas (`1 - e^(-pλd)` refreshable,
`min(1, d/(c + 1/(pλ)))` cooldown) are evaluated on the stream values. Damage
procs contribute `trigger_rate × per-trigger damage` through the evaluator's
own hit pipeline; buff procs report uptime (their payload never folds into
the sheet). Every binding decision prints its ledger (all candidates and
their trigger rates). Defensive triggers (on block, on melee hit, health
thresholds) are reported unbound (M17).

**Ranking/feasible-set impact**: with `--rotation` the objective ranks by
rotation DPS (filler skills' damage and occupancy losses now count), and the
M6 energy verdicts are computed from the rotation's cost — a build whose
static single-skill cost is sustainable can be energy-infeasible once its
full rotation is counted. Fixture evidence: the honest celestial build
(Grenado + Ulzuin's Chosen) evaluates statically at 7,312 DPS (reset approx,
0.5346/s) vs 11,382 rotation DPS over all 12 castable actives (30 s window,
auto priority; dry-out none); a scripted 2-skill spec (grenado + stunjacks,
MAPM 40, 10% movement loss) yields 6,954 DPS with a clean 1.5 s press
cadence. Hand-computed two-skill fixture (A: CD 2.0/cast 0.5/200 per hit; B:
CD 1.5/cast 0.9/100 per hit; window 12 s): 6 casts each, 150 × crit DPS,
below the static isolated-rate sum — the occupancy loss is exact. The M9
bench under `--rotation` reproduces the static table row for row (r1 0.00%,
r3 2.12%, r8 0.69%, grenado 3.16%, spam 4.53%, aar 3.41% gaps identical).

**Open items**: the shared actives classifier (M5) is extended by the
scheduler with `Skill_BuffSelfDuration` (pressed duration buffs); the
classifier itself is untouched so actives counting is unchanged. On-any-hit
trigger rates use the M15 clear model's expected targets per cast (1 on
single-target profiles). Pet DPS keeps the M5 model (summon uptime is M17).
Movement pauses are deterministic fixed-length blocks (the uptime-loss
fraction is the contract; the block shape is documented). The finite-window
rate includes the opening sequence (0.25% edge effect on the honest
fixture's reset interval).

## 2026-08-05 — M-A: button-burden complexity model (replaces `--actives`)

**Constraint surface change.** The coarse `is_active_skill` classifier is
replaced by a `ButtonClass` model (Toggle, HeldMain, Rotation, Debuff,
Movement, Reactive, Transformation, Potion, Proc, NotButton) derived from the
skill template + record fields (cooldown, mana cost, duration, movement
templates, debuff/defensive stat fields, ground-aim marker). Every build now
carries a metrics block: rotation buttons, setup toggles, reactive, movement,
transformation, debuff, ground-targeted counts, estimated APM (presses/min at
the rate model — base cooldown/cast time per button, the main skill's model
rate; approximate until M16), buff maintenance (min duration/cooldown), and
the deprecated `--actives` count.

**New hard constraints** (`BuildConstraints` + `--max-rotation-buttons N`,
`--max-ground-targeted N`, `--require-movement-skill`, `--max-apm N`):
enforced in the constraint report and respected by the search's init/fill and
the allocator's move generation (ceiling-style, exactly like the actives
range); `--require-movement-skill` is floor-style (report-only, with the
allocator keeping invested movement skills at >= 1 point, mirroring the
actives floor).

**Soft complexity term** (`complexity_waste`, the overcap-waste pattern):
for every dimension whose hard constraint is UNSET, excess over the soft
ceilings (4 rotation buttons, 90 APM, 1 ground-targeted button) discounts the
objective at 50% of the normalized excess, each dimension capped at 0.25 so
the term is a gentle preference that moves rankings without changing
feasibility. When a hard constraint is set, that dimension contributes no
soft term. The M8 allocator acceptance test (`allocator >= 1.1x fixture`)
still passes under this term (the fixture's own 4-rotation/4-ground/250-APM
build scores waste 0.5 — a 25% soft discount — and the allocator's best
build remains above the fixture's raw DPS).

**`--actives` is deprecated** but still parsed and enforced: its count is
the sum over `LEGACY_ACTIVE_CLASSES` = {Toggle, HeldMain, Rotation, Debuff,
Movement, Reactive, Transformation}. Every previously-active family maps into
these classes (mapping-table test on the installed data: old-active =>
legacy class; the only old-inactive skills that classify into a legacy class
are the documented new-button families the old type list missed: charged
DARs (Cadence/Savagery/Righteous Fervor), timed press-to-cast buffs
(`Skill_BuffSelfDuration`/`Skill_BuffRadius`/`Skill_BuffSelfImmobilize`),
pet summons (`Skill_SpawnPet`), `Skill_Targeted`, `Skill_MeleeAttack`).
Builds using those skills now count one more "active" than before — the
deprecated flag's feasible set widens by exactly those allocations. A
deprecation warning is printed when the flag is used.

**Search-visible ranking changes**: (1) builds now rank by the
complexity-aware objective in unconstrained modes (heavy rotations score
lower); (2) `--max-rotation-buttons`/`--max-ground-targeted`/`--max-apm`/
`--require-movement-skill` restrict the feasible set when set; (3) the
metrics block is printed by `build`/`search`/`check`/`validate`/`tooltip`.

**Bench (M9 contract table)**: `fixtures/bench/optima.json` regenerated
under fingerprint `gdmm-ma-eval-v1` — the 17 prior optima are unchanged
(no synthetic instance has complexity above the soft ceilings), and a new
row `restricted-r9-button-burden` (R1 + four rotation buttons + one
movement skill, `--max-rotation-buttons 2` variant, exhaustive optimum
410.52) is added; `bench_floors_at_60s` and the table-coverage test pin it.

**Open items**: APM uses base cooldowns (no per-skill CDR; the main skill's
model rate applies) until M16's rotation scheduler; movement buttons with no
cooldown/cast data count as held channels (0 presses/min); timed-buff
uptime ignores CDR; Vindictive Flame/Counterstrike (on-hit family with
toggle reserve) classify as Proc for button counting while the energy model
keeps reading their reserve records directly.


## 2026-08-05 — M12: incremental evaluation, caching, contribution provenance (performance)

Performance-only milestone: no evaluator, feasible-set, or ranking semantics
changed. Equivalence is proven three ways: (1) the metamorphic test — 1000
random single-slot mutations evaluated incrementally equal the full-path
evaluation within f32 tolerance on the installed data; (2) every bench
instance's known optimum and gap is byte-identical to the M9 table; (3) the
acceptance fixture still evaluates with ledger residual 0.000000.

**Cache architecture.** `gd_model::hashes` provides the canonical build
identity: a full `BuildId` over ordered fields, subsystem hashes
(attributes/skills/gear/devotions), and a Zobrist-style gear hash (XOR of
per-slot tagged path values, incrementally updatable per slot — M10's
`DevotionHasher` scheme; gear search in M13 can reuse it). Every hash carries
an exact canonical signature that is compared on hash match (the M10
transposition-table pattern): a collision can only cost a missed reuse, never
a wrong result.

`gd_model::cache::EvalCache` (inside the `Evaluator`, shared by every rayon
worker) holds three bounded caches with FIFO eviction (fold 4096, score 8192,
ledger 2048):

- **fold cache**: whole-build evaluations (`evaluate_targets`) keyed by
  (build hash, main skill, target list, character config), signature-verified.
  A hit skips the entire stat fold and DPS pipeline.
- **score cache**: fast-path scores over caller-pre-folded bases (the
  allocator's `base_const + skill fold`, the gear beam's per-slot scratch)
  keyed by build hash, with the exact base stored and compared on match —
  so a same-build/different-base request (the gear beam trim vs scan) misses
  correctly.
- **ledger cache**: M4 damage ledgers keyed by (build, main skill, target,
  set-conversion flag), signature- and combat-verified
  (`ledger::build_ledger_cached`).
- The search's constraint reports (quality.rs) are memoized per build hash.

The harness counters keep M9's semantics (every request counted) and add
`cache_hits` (requests served without recomputation). The exhaustive solver
uses a disabled cache (its candidates never repeat).

**Dirty-flag evaluation.** `gd_model::delta::BuildDelta` decomposes the fold
into character / gear+sets / skills / devotions slices with per-slice dirty
flags and recompute counters (`ticks`). Changing boots recomputes the gear
slice only: the skill-bonus map (every gear-granted +skill level incl. set
tiers) is re-derived per gear change and the skill slice stays clean when it
is unchanged — skill legality, devotion affinity, and the base skill-rank
arrays are never re-derived. `fold()` recombines the slices in the full
path's order, agreeing with `fold_build_base` within a few ULPs per index.

**Provenance.** `ledger::stat_provenance` folds every build input in
isolation (`fold_sources`) and collects each contributing source per stat;
`gdmm why <spec> <stat>` renders `why is offensiveFireModifier = 971?` with
per-source values summing to the folded total (the B milestone consumes
this).

**Benchmark (30 seeds x {1,10}s; 2026-08-05, this machine; before = M9 at the
same commit, after = M12):**

| instance | evals/s before 1s | after 1s | before 10s | after 10s | cache hits (10s jobs) | gap unchanged |
|---|---|---|---|---|---|---|
| restricted-r1-skills | 322,916 | 1,077,258 | 615,829 | 1,226,852 | 36.1M | 0.00% |
| restricted-r2-gear | 123,299 | 563,395 | 173,244 | 605,466 | 47.5M | 0.00% |
| restricted-r3-devotions | 291,539 | 704,352 | 454,605 | 799,348 | 23.5M | 2.12% |
| restricted-r4-full | 125,747 | 418,501 | 169,988 | 539,844 | 34.5M | 0.00% |
| restricted-r5-exclusive | 295,748 | 1,056,460 | 530,840 | 1,235,298 | 36.5M | 0.00% |
| restricted-r6-castspeed | 315,009 | 994,554 | 557,971 | 1,219,500 | 35.3M | 0.00% |
| restricted-r7-conversion | 112,336 | 546,430 | 152,817 | 635,768 | 41.0M | 0.00% |
| restricted-r8-requirements | 183,665 | 752,742 | 255,988 | 892,522 | 38.6M | 0.69% |
| archetype-aar | 329,026 | 777,964 | 665,888 | 962,685 | 24.0M | 3.41% |
| archetype-wps | 304,095 | 673,909 | 471,080 | 841,749 | 21.7M | 0.00% |
| archetype-dot | 323,889 | 855,354 | 549,568 | 1,008,193 | 27.8M | 0.00% |
| archetype-retaliation | 323,493 | 999,587 | 570,348 | 1,193,466 | 35.6M | 0.00% |
| archetype-shapeshift | 324,041 | 1,041,608 | 626,507 | 1,200,122 | 34.3M | 0.00% |

evals/s is the M9 request-throughput metric (requests per second of wall
time): the same deadline now completes 1.5-4.4x the restarts. Hit sources:
the allocator re-ranks the move it just applied (and `sort_and_trim`
re-scores every beam state), the devotion growing beam evaluates each
candidate twice, and the gear beam re-scores its survivors with exact set
tiers (the trim). The per-eval overhead is the canonical hash (~1-2% of a
real-data eval; the synthetic instances' tiny evals still net +90-360%).

**Open items**: the gear beam's trim uses the cache as-is (its scan adjusts
main-line skill ranks but its trim does not — pre-existing behavior, now
exactly verified rather than silently equal); ALNS (M13) can consume the
score cache and the incremental gear hash directly; the full-scale instance's
60s time-quality curve was not re-measured (short smoke runs only).

## 2026-08-05 — M9: search benchmark harness + exact small-instance solver (measurement baseline)

New `gdmm bench` command (M9) measures the current pipeline on a library of
instances whose optima are established by brute-force enumeration. The
benchmark table below is the contract M13 (ALNS) must beat. No evaluator,
ranking, or feasible-set semantics changed; the only search-side changes are
additive instance-scoping knobs (`SearchConfig::skill_budget` /
`attribute_budget` / `devotion_budget`, all `None` by default = level-100
behavior) and two outcome counters (`SearchOutcome::first_feasible`,
`cache_hits` = 0 until M12).

**Instance library** (deterministic, code-defined in `gd_model::bench`; 17
instances with known optima + 1 full-scale):

- Restricted (one mastery + ten skills; no procs/conversion): R1 skills only;
  R2 + gear (4 slots x 20 candidates); R3 + one devotion region; R4 the full
  joint space; interactions one at a time: R5 exclusive toggles + energy
  reserve, R6 cast-time-limited spam x cast speed, R7 phys->fire conversion
  gear, R8 gear strength requirements (attribute budget 2).
- Archetype-derived (M5 mechanics at reduced scale): grenado cooldown caster,
  spam caster, channeled AAR, WPS pool (renormalization), default-attack
  replacer, DoT, pet, retaliation RATA, shapeshift form. The static two-skill
  rotation fixture is excluded: the pipeline scores one main skill (M16).
- `full-scale-grenado`: real data, full budgets, honest celestial target —
  time-quality curves only (no known optimum).

**Exhaustive solver**: brute-force enumeration of the instance's own space —
every legal (mastery, skills) allocation x attribute distribution x gear
combination x devotion layout, each evaluated exactly by the evaluator
(rayon-parallel, deterministic winner in enumeration order; optima + solver
runtimes stored in `fixtures/bench/optima.json`, fingerprint
`gdmm-m9-eval-v1`). Sizes: 41k-14.6M candidates per instance (12 s worst-case
solve).

**Metrics** (the review's eight): best objective at 1/10/60 s; optimality gap
where known; feasible-solution time; feasibility rate; 30-seed variance;
unique nondominated solutions; evaluations per second; cache hit rate (0,
counter wired for M12).

**The benchmark table (30 seeds x {1,10,60}s, 12 parallel searches each on a
dedicated core; 2026-08-05, this machine)**:

| instance | optimum | best@1s | best@60s | gap@60s | 60s mean +/- sd |
|---|---|---|---|---|---|
| restricted-r1-skills | 430.86 | 430.86 | 430.86 | 0.00% | 430.86 ± 0.00 |
| restricted-r2-gear | 364.05 | 364.05 | 364.05 | 0.00% | 364.05 ± 0.00 |
| restricted-r3-devotions | 709.39 | 694.35 | 694.35 | **2.12%** | 694.35 ± 0.00 |
| restricted-r4-full | 442.86 | 442.86 | 442.86 | 0.00% | 442.86 ± 0.00 |
| restricted-r5-exclusive | 244.09 | 244.09 | 244.09 | 0.00% | 244.09 ± 0.00 |
| restricted-r6-castspeed | 946.79 | 946.79 | 946.79 | 0.00% | 946.79 ± 0.00 |
| restricted-r7-conversion | 353.81 | 353.81 | 353.81 | 0.00% | 353.81 ± 0.00 |
| restricted-r8-requirements | 196.28 | 194.92 | 194.92 | **0.69%** | 194.92 ± 0.00 |
| archetype-grenado | 156.15 | 151.22 | 151.22 | **3.16%** | 151.22 ± 0.00 |
| archetype-spam | 1006.55 | 960.99 | 960.99 | **4.53%** | 960.99 ± 0.00 |
| archetype-aar | 2021.79 | 1952.75 | 1952.75 | **3.41%** | 1952.75 ± 0.00 |
| archetype-wps | 390.64 | 390.64 | 390.64 | 0.00% | 390.64 ± 0.00 |
| archetype-dar | 390.64 | 390.64 | 390.64 | 0.00% | 390.64 ± 0.00 |
| archetype-dot | 437.64 | 437.64 | 437.64 | 0.00% | 437.64 ± 0.00 |
| archetype-pet | 960.00 | 0.00 | 0.00 | **100.00%** | 0.00 ± 0.00 |
| archetype-retaliation | 1401.28 | 1401.28 | 1401.28 | 0.00% | 1401.28 ± 0.00 |
| archetype-shapeshift | 495.58 | 495.58 | 495.58 | 0.00% | 495.58 ± 0.00 |

(The values are best-over-seeds; the mean/sd columns are the 30-seed stats.
R4's row in the earlier unstable run (sd 18.5-47.9) was a measurement
artifact of concurrent searches oversubscribing the machine; the harness now
runs each search on a dedicated core and every seed converges.)

**Gap findings (the M13 contract):**

1. **The coordinate search plateaus on 6 of 17 instances** (0.69-4.53%
   below the exhaustive optimum; deterministic across seeds). Root cause on
   the largest gap: the skill allocator's beam stalls at a local optimum
   that differs from the global one by a restructure (R3: mastery 2 + mod1
   vs the optimum's mastery 1 + spread) — the exact plateau the review
   predicted from coordinate descent over nonseparable interactions.
2. **The search's objective cannot see pet DPS (archetype-pet, 100%
   gap)**: `BuildResult::dps` excludes the `pets` term (the M5 harness adds
   it manually). The exhaustive solver scores main + pet dps; the search
   never allocates the summon. Any ALNS/objective work must include pet dps
   in the search-visible objective before this instance is beatable.
3. Feasible-solution time is < 0.15 s and feasibility rate 100% on all
   known-optimum instances (loose constraints by design); the full-scale
   honest-celestial instance finds its first feasible build at ~10-60 s and
   reaches ~20.7k DPS at 60 s (vs the 19.5k M8 fixture at 30 s).

**Regression guard**: `bench_floors_at_60s` pins each instance's 60 s best
(seed 42) at 90% of the stored optimum (pet: 0) — the search converges to
the optimum within 1-10 s on every gap-0 instance, so the floor is tight
against regressions and cannot flake on slower machines. The suite runs it
in parallel (~1 min).

**Feasible-set semantics**: unchanged (the scoping knobs default to the
level-100 behavior; the harness only re-scopes the search onto the
instances' own spaces so the search and the solver agree on the optimum).

**Open items**: the pet-gap root cause (`result.dps` excluding pets) is a
search-coverage defect to fix before/with M13; the R3/R8/archetype plateaus
are ALNS's entry contract; the archetype instances are the evaluator-path
probes M12's cache should preserve (their evals/s are the cache-free
baseline); the full-scale time-quality curve shows the pipeline still
improves at 60 s (no plateau on the real instance).

## 2026-08-05 — M10: devotion final-layout add/remove search

The devotion search can now respec. `devotions_beam` runs the growing beam
(add-only, unchanged semantics) and then an **add/remove/swap beam over final
layouts** seeded from the growing beam's result. Moves: add any legal
constellation, remove a constellation, and swap a dependency-critical
constellation for a replacement in one move. The final star set is scored by
the evaluator exactly as before; the reported layout may legally spend less
than the 55-point budget (it is a ceiling, not a floor).

- **Legality (official rules, shared by search and validator via
  `devotions::DevotionRules`)**: a layout is legal in isolation iff it fits
  the point budget; every allocated constellation's requirement is met by the
  affinity granted by the allocated constellations **including its own** (the
  completed-constellation self-support rule — feeders can be dropped when the
  constellation they enabled self-supports); and at most one Crossroads
  variant per granted color (different colors may coexist). A removed feeder's
  granted affinity may no longer support dependent stars.
- **Search structure**: the add/remove pass is a beam (width capped at 16)
  seeded with the growing beam's top result. Each round generates add,
  remove, and swap moves, legality-filters them, deduplicates via a
  **transposition table keyed by the allocated star set** (Zobrist XOR hash,
  deterministic across runs, collision-resolved by exact layout comparison),
  dominance-prunes (a layout granting a subset of another's stats at equal or
  higher cost is dominated), and evaluates the survivors. Rounds stop after
  two consecutive rounds without improvement, capped at 8; every round is
  deadline-bounded. The Zobrist scheme is public (`DevotionHasher`) for M12's
  incremental-evaluation cache to reuse.
- **`spend_remaining` no longer fills devotions**: the layout search's result
  is the final layout; the greedy budget-fill (`fill_devotions`) is removed.
- **Validator**: complete-constellation layouts are now checked for isolated
  legality — missing feeder support (`DevotionAffinityUnmet`) and duplicate
  Crossroads colors (`DevotionCrossroadsConflict`) are errors.
- **Proof of value (synthetic fixture)**: one-point Crossroads-shaped feeder
  grants Eldritch for an 8-star strong constellation that then self-supports.
  With 51 one-point fillers the 55-point budget binds: growing beam
  {feeder + strong + 50 fillers} scores 1625 DPS; add/remove drops the feeder
  and spends the freed point on the 51st filler: **1626 DPS, strictly better,
  no feeder**. Real-data smoke (grenado, naked build): growing beam 460.95 DPS
  / 12 constellations vs add/remove **464.86 DPS / 11 constellations**, same
  55 points. 30s search run vs the M10 base: same-seed build 159232 → 220907
  objective with a different devotion region.
- Feasible set semantics: previously unreachable layouts (feeder-less,
  self-supported) are now in the search's reachable set; the reported layout
  may spend < 55 points.

## 2026-08-05 — M8: exact mastery/skill/attribute allocator (search-semantics change)

The skill simulated annealer (4000 random-walk steps) and the attribute
annealer (800 steps) are RETIRED. Both are replaced by deterministic,
evaluator-exact allocation in the new `gd_model::allocator` module, exposed
standalone so M9 can benchmark them against exhaustive enumeration.

**Skill + mastery allocator** (a seeded beam of allocations, each refined by
greedy local search; every candidate move is evaluated exactly by the
evaluator — the applied move's rank delta IS its marginal, no surrogate):

- Multi-point moves: +1, to breakpoint (levels where the per-level stat delta
  changes shape), to max, to zero; sibling shifts on the main line (move one
  point between the main skill and a modifier in one move); exclusive swaps
  (zero the invested exclusive, plant the other); mastery unlocks (raise the
  bar to the next unlock level and plant a newly unlocked skill in the same
  move); a final redistribution polish (zero-and-shift moves, incl. the
  keep-the-button variant and the exact-shift "pour into one target" move)
  that lets a full-budget state restructure instead of stalling.
- Legality enforced at move generation: point budget, per-skill hard caps
  (`max_level`; gear pushes the effective level toward `ultimate`), mastery
  prerequisites, the one-exclusive rule, the active-skill range, gear
  requirements (checked against the candidate's own folded base).
- Pass structure: the first coordinate pass runs a wide beam; later passes
  refine with a narrow scan once gear +skill bonuses are known.
- **Attributes**: exhaustive enumeration of every legal distribution of the
  attribute budget (6105 at level 100), each evaluated exactly, with gear
  requirements checked per distribution — a global optimum by construction.
- **Weapon swap**: stance decided and enforced — the 14-slot model is ONE
  active weapon set; the game's secondary set is NOT modeled. The spec
  format gains an explicit marker (`"weapon_swap": "single"`; any other
  value or a `"secondary_gear"` block declares a secondary set) and the
  validator emits `WeaponSwapUnsupported` (warning) for such specs, which
  are still evaluated with the primary set.

**Ranking/feasible-set impact**: the feasible set is unchanged (same
constraints, same evaluator; the one-exclusive and active-range rules are
now enforced at move generation instead of by rejection sampling, so the
search spends fewer evals on illegal states). Ranking changes because the
search now finds the evaluator's true skill optima instead of the
annealer's local dips:

| Fixture (30 s wall clock, `search 2 5 --skill grenado --top 1`) | old SA | exact allocator |
|---|---|---|
| default target (verification command) | 177,068 DPS | **294,217 DPS** (+66%) |
| honest celestial params (resists 60s, DA 3000, armor 4000, abs 100, min-life 15k, min-DA 2.8k, min-armor 1.8k, overcap 30-90, actives 1-3) | 1,224 DPS (INFEASIBLE: 1 violation) | **19,477 DPS, all constraints met** |
| acceptance fixture build (same gear/devotions) | 207,908 DPS (its own allocation) | **245,850 DPS** (+18%) |

The allocator is deterministic given a seed: two identical 30 s runs produce
byte-identical builds. Verdict tests: the allocator matches exhaustive
brute-force enumeration on reduced point budgets (≤ 30) on Grenado-shaped
and spam-caster-shaped instances, the attribute enumeration dominates a
faithful reimplementation of the old attribute SA across seeds, and no
feasible build regresses on constraints (the honest-params run is
constraint-feasible with 0 violations).

**Open items**: the devotion beam and gear beam are unchanged (M9/M10/M13
territory); the allocator's per-move exact evaluation will get the M12 cache
when speed requires; gear +skill bonuses are still only visible to the
later refine passes, not the first wide pass.


## 2026-08-05 — M20: roll corpus + distribution fit (verdict (b), observational)

No evaluator or search semantics changed: the M20 outcome is the early-stop
verdict **(b) "not enough evidence; staying on M11 modes"**, delivered with the
corpus report and fit numbers the brief requires. New `gdmm roll-corpus`
command (with `--report` for the per-triple listing) collects the corpus over
the auto-discovered bottle saves or explicit `player.gdc` paths.

- **Corpus**: 166 triples — every jittered stat on every equipped item of the
  3 saves that parse today (`_DamWin`, `_asd`, and the single-mastery `__asd`
  whose M11 spec import is rejected but whose items parse), all pinned by the
  M1 fingerprint `1e81a1e4…` (steam-build-24512838). By family: damage 61,
  defense 56, resist 34, skill 10, energy 4, speed 1. The other 5 bottle saves
  are v11-layout and reported as import-rejected, never silently dropped.
  The checked-in fixture save contributes 24 more triples (its 4 real
  acceptance items: Amulet + prefix, Main Hand, Relic + completion bonus).
- **Observation status: 0 observed rolls.** The v4 save layout stores only the
  roll seeds (`item_seed`/`component_seed`/`augment_seed`), never rolled
  values; the v11 layout is still uncracked; no in-game per-item tooltip
  captures exist in this repo. Every corpus triple therefore has `roll: None`,
  and the KS-style fit (implemented against Uniform(0,1) over `[min, max]`,
  with a deterministic fit/held-out split) cannot run — its numbers are
  reported as such rather than fabricated.
- **Jitter census (data-defined ranges, not fitted)**: the installed
  `LootRandomizer` records carry 22 distinct `lootRandomizerJitter` values from
  5% to 55% (mode 15% on 1,563 records; the community "~±20%" figure is a
  rough center, not a constant). The model's roll ranges equal
  `nominal * (1 ± jitter/100)` by construction — a range-equivalence result,
  not a distribution result.
- **Seed reconstruction**: not verifiable — documents exactly what is missing:
  observed values, the seed-PRNG/hash constants, the per-stat draw order, and
  the value quantization. The community uniform-draw formula cannot be
  validated without observations.
- **Seed optimization**: confirmed and documented out of scope per the brief.
- Feasible set, ranking, and DPS numbers are unchanged by this milestone.

**Open items**: (1) in-game v1.3 tooltip captures of the acceptance character's
items would supply observed per-item rolls and potentially flip M20 to (a);
(2) the v11 inventory-block crack (M11's open item) is the only save-side
candidate source of per-item values; (3) the pre-existing
`ItemSkillModifier` unused-import warning in `ledger.rs`'s test module
(confirmed present at the M11 baseline) remains untouched.

## 2026-08-05 — M5: archetype evaluator matrix (evaluator-coverage change)

The evaluator now models the mechanics the archetype matrix locks in
`gdmm archetypes` (10 fixtures, one regression row each, all ledger-attributable
with zero residual): channeling, cast-time-limited spam, default-attack
replacers + WPS pool renormalization, per-source DoT stacking, pet-scaling pets
with player/pet stat separation, retaliation + RATA, shapeshift form states,
and a static two-skill cooldown rotation.

**New mechanics (each gated and tested in isolation):**

1. **Channeling** (AAR fixture): channeled templates (`Skill_AttackSpellBeam`,
   `Skill_AttackSpellDrain`, `SkillChanneled`, `Skill_Channeler`) deal their
   hit once per `duration` tick (AAR 0.25 s -> 4 ticks/s; `timeBetweenAttacks`
   as the fallback) and drain their mana cost per second (a tick costs
   cost x tick). DPS = per-tick hit x ticks/s x crit.
2. **Cast-time-limited spam** (Panetti's fixture): a no-cooldown, non-weapon
   skill's rate is now the cast animation time scaled by cast speed
   (rate = cast_speed / (100 x cast_time), the same data-driven animation the
   M7 reset model uses for `a`), replacing the sheet-conventional
   cast_speed/100 assumption. Grenado and every cooldown skill are unaffected;
   no-cooldown casters rank by their true animation-bound rate now.
3. **Default-attack replacers + WPS pool** (Fire Strike/Cadence and WPS
   fixtures): weapon-pool mains distribute their attacks across the allocated
   WPS (`skillChanceWeight`, the displayed %) at the official renormalized
   chances (total > 100% -> each scaled by 100/total; the basic attack fills
   the remainder), the DAR (`Skill_WeaponPool_BasicAttack`) replacing the basic
   attack when it is the main skill, and charged finales (Cadence) hitting
   every `skillChargeLevel + 1` attacks with the charge-up hits being plain
   default attacks. Acceptance: 3 WPS at 50% each -> 33.3% each.
4. **DoT** (Devouring Swarm fixture): `offensiveSlow{Type}Min/Max` damage per
   second, `DurationMin` (+ global `DurationModifier`) duration, per-source
   stacks that saturate at `min(1, rate x duration)` per source (same-source
   re-applications refresh rather than stack; different sources always deal
   full damage — official rule). DoT % bonuses come from
   `offensiveSlow{Type}Modifier`. DoT now counts in DPS, the sheet DPS of
   builds with DoT (e.g. the acceptance Sorcerer's internal-trauma on
   Grenado) rises accordingly.
5. **Flat elemental damage**: `offensiveElemental(Min/Max)` splits 1/3 into
   fire/cold/lightning (official rule) in the skill, global, and weapon pools
   (Panetti's elemental is a fixture case).
6. **Pets** (Thorned Horror fixture): pet-scaling pets (`Pet` spawns) are
   resolved from the summon chain (spawnObjects -> monster -> attack +
   innate skills, level-indexed by summon level) and evaluated in a separate
   pet base that folds only `petBonusName` stats from equipped gear. Player
   stats never enter the pet base and pet-bonus stats never enter the player
   sheet or damage pools (acceptance-tested both directions). Player-scaling
   pets (Thermite Mines, totems) keep their debuff-RR modeling only.
7. **Retaliation + RATA** (Counterstrike fixture): `retaliation{Type}Min/Max`
   pools scale with `retaliation{Type}Modifier` +
   `retaliationTotalDamageModifier` + `retaliationDamageMultModifier` only
   (never regular % damage — official rule). Skills with
   `retaliationDamagePct` add that share of the pools to their hit (RATA);
   on-hit retaliation attacks (Counterstrike) proc at
   `onHitActivationChance` per incoming hit. Retaliation DPS is scored at the
   fixture's assumed incoming-attack rate (scenario calibration is M17).
8. **Shapeshift forms** (Werewolf fixture): the allocated form's stats fold
   into the sheet exactly per the form record (verified per stat field), its
   granted attack replaces the basic attack (levels with the form, modified
   via `subSkillName` and transmuted by the form's transmuter), and uptime is
   `min(1, duration/cooldown)` when the data carries both (werewolf = toggle,
   100%).
9. **Static two-skill rotation** (Grenado + Canister fixture): each cooldown
   skill fires at its isolated post-CDR rate; rotation DPS is the sum.
   Animation occupancy between skills is deferred to M16.

**Coverage**: 11 skill templates moved to supported (4 channeled, 5
`Skill_WPAttack_*`, `Skill_SpawnPet`, `Skill_Shapeshift`): 153 templates now
88 supported / 31 parsed-eval-unsupported / 14 partial / 20 unsupported. 67
stat fields moved to supported (DoT family, retaliation family, elemental
flat, WPS/channel/form metadata): 1326 supported / 2669 ignored / 391
unsupported.

**Ranking impact**: builds with DoT, pets, WPS, retaliation, channeled, or
attack-speed mains score differently than before (previously missing terms);
the Grenado regression anchor, the honest celestial fixture (6,553 -> 7,293
DPS: recovered internal-trauma DoT), and all 16 ledger experiments are
unchanged in their attributable terms. The acceptance fixture still has
residual 0.000000.

**Partial mechanics (documented):** pets crit at mult 1.0 (pet OA/bio
equations not evaluated); pet attack WD% not applied (pets have no equipped
weapon); item-modifier target debuffs (negative resists on Skill_Modifier
records) not consumed; shapeshift per-second upkeep (`skillActiveManaCost`,
item-skill forms only) not consumed; AoE target counts (Panetti's fragments,
claw multi-target) not modeled; WPS can only trigger on the main skill's own
pool. All await in-game captures listed in the fixture references.

## 2026-08-04 — M4: damage ledger + controlled tooltip audit (evaluator-attribution change)

New `gdmm ledger <spec>` command prints every damage term of the main skill with
its source chain (record path + field + level/stack count) in the official order
(base -> modifiers -> conversion -> % bonuses), then per-type hit, resist (with
RR sources), crit, rate (cooldown + reset passives), and DPS. The ledger is
built from the same extracted pipeline helpers the evaluator hot path uses and
must reconcile with `Evaluator::evaluate_target` exactly — a nonzero residual is
an error, never a fudge factor. The acceptance fixture now evaluates with
**residual 0.000000** (was: unexplained terms; the old "+254.8% pool formula"
fudge was already removed by M3).

The controlled-diff harness (`gdmm ledger --diff A B`, and the 12 Grenado
experiments via `gdmm ledger --experiments`) changes one input and verifies
every ledger-line delta is attributable to the declared record+field; 16/16
experiments pass on the installed data (naked rank sweep 1-16, +100% phys/fire,
local + global conversion, item +2 Grenado, % total damage, crit damage,
cunning, cooldown, direct-vs-DoT, weapon on a 0%-WD skill, life leech, two item
modifiers). The naked Grenado per-hit at level 26 (2715) matches the in-game
tooltip capture 2,475-2,955.

**Evaluator bug fixes (all exposed by the ledger residuals):**
1. **Global-flat double-subtraction clamp**: `global_flat` subtracted the
   skill's own flat (`flat_min[t]` from the skill/modifier stats) from the
   folded base — but the skill's flat is never in the base, so real global flat
   was driven negative and clamped to zero (the fixture silently lost
   Blast Shield 42 + Vindictive Flame 176 fire flat; any build whose skill flat
   exceeded its global flat lost the whole global pool for that type). The
   pipeline now subtracts only the item-modifier flat (the only skill-side flat
   that actually sits in the folded base).
2. **Off-hand weapon flat leaked into global flat**: a weapon in the off hand
   contributed its flat damage to every skill (a 0%-WD caster inherited the
   off-hand gun's 70-114 lightning). Weapon flat now enters only through the
   weapon pool; off-hand weapon flat is excluded from global (dual-wield flat
   on WD skills remains a documented approximation).
3. **Min-only (fixed-damage) sources mis-pooled**: a Min-only source beside a
   ranged source had its min counted once (min pool) but never in the max pool,
   dragging the average down. Flat pools are now accumulated per source with
   fixed damage counting in both pools.
4. Weapon single-value flat now belongs to the weapon pool and is excluded from
   global flat (previously a weapon with only a single-value flat leaked into a
   zero-WD skill via the global pool).

**Ranking impact**: builds whose gear flat exceeded the main skill's own flat
for a type previously under-scored (the global pool was clamped to zero); they
now rank higher. The honest celestial fixture (Grenado + Ulzuin's Chosen) went
from 6,001 to **6,553 DPS (+9.2%)** at the same rate/cast-time/reset terms
(0.535/s, q 0.27) — the delta is entirely the recovered global flat. Feasible
set unchanged; DPS of all builds rises by the recovered flat x their % pools.

**Open items (need live-game verification):** the in-game tooltip multiplier for
the fixture (44.8x on Grenado lightning) still exceeds the model's sheet-derived
multiplier (24.3x effective) by ~40% — the decompiled `SkillAttributeAccumulator`
"bonus" entries still have no identified record source (the old +254.8% fudge was
a two-parameter fit to a single capture, not a rule). The in-game sheet's
lightning % (2,607) vs the model's pool (2,253) also differs by 354 points;
both need a fresh in-game capture to decompose. The pre-existing dev-mode audit
test (`dev_mode_rejects_unknown_fields_on_installed_data`) fails on this data
version for NPC-gear records unrelated to M4 (fails identically at the M7 base).

## 2026-08-04 — correct isolated cooldown-reset rate (M7)

Replaced the sustained-rate term of cooldown-reset passives (Ulzuin's Chosen)
with the review's isolated model. Before: rate = (1/C)·1/(1-q), which
overstated sustained throughput because it ignored cast animation time. Now:
`a` = minimum time between consecutive casts (the skill's cast/animation time,
scaled by cast speed), `C` = post-CDR cooldown from cast initiation,
`q` = per-cast reset chance (capped 0.95), expected interval =
`q·a + (1-q)·max(C, a)`, rate = 1/interval. The reset-chain count 1/(1-q)
stays as a separately named ledger term (extra casts consume energy);
energy/sec = per-use cost × the sustained rate.

Cast/animation time is data-derived: `skillChargeTime` when the skill charges,
else the skill's `skillSpecialAnimationName` resolved through the player
animation table (`records/creatures/pc/anm_malepc.dbr` → `.anm` header
frames/fps in `Creatures.arc`), else the default spell-cast animation. When no
animation data is available the model falls back to `a = 0` (the old 1/(1-q)
behavior). Residual approximations (documented in SYSTEM.md §8): other skills
consuming animation time are ignored, and the unarmed animation set is the
canonical player cast-animation set.

Honest-build fixture (`/tmp/gdmm-celestial-honest.json`, Grenado + Ulzuin's
Chosen, q = 0.27, C = 2.4 s, cast speed 131%): rate dropped from 0.571/s
(0.5707763) to **0.5346/s** (sustained rate, reset approx; a = 0.4395 s from
the FastThrow animation 19 frames @ 30 fps / speed 1.1, cast-speed scaled).
DPS 6408 → 6001 (−6.4%), energy 22.8 → 21.4/s. Feasible-set semantics:
reset builds rank lower than before when their cast time is non-negligible vs
the cooldown; with `a = 0` (no animation data) results are unchanged.

## 2026-08-04 — M6: toggle reservation + sustained/burst/recovery energy verdicts

- **Reserve model.** Toggles (always-on buffs, auras, stances, exclusive
  toggles) now reserve energy. The model sums each allocated class skill's
  per-level `characterManaLimitReserve` at its effective level (points + gear
  skill bonuses), which is the game's own toggle marker in the data: Vindictive
  Flame and Counterstrike are `Skill_OnHitAttackRadius` yet carry reserve
  arrays; modifier nodes attached to a toggle (e.g. Iskandra's Elemental
  Exchange) add their own reserve; press-to-cast skills, passives, and procs
  reserve nothing. Global `% reserve` modifier/reduction stats fold in
  multiplicatively (no data source carries them yet, so they contribute zero).
  Available energy = max − reserved; **a build whose toggles reserve more than
  the pool is infeasible** — it could never toggle everything on. This closes
  the SYSTEM.md §8.8 "energy reserve / toggles" known limitation.
- **Three verdicts** replace the single sustain check, computed for every
  evaluated build:
  - `sustained`: rotation cost/s ≤ regen + allowance. `--max-energy-deficit`
    now gates exactly this verdict (semantics unchanged).
  - `burst_seconds`: available / max(net burn, 0); infinite when sustainable.
  - `recovery_seconds`: time to refill the available pool from dry to the
    configured floor at regen; infinite when regen is zero.
- **New flags** (search): `--burst-window` (default 14 s), `--max-burst-deficit`
  (unset = burst verdict computed but not enforced), `--max-recovery-time`
  (unset = not enforced), `--recovery-floor` (default 50%). With no flags, the
  feasible set is unchanged for builds without toggles; only the
  toggles-exceed-pool rule is unconditional.
- **ConstraintReport** gains `energy: EnergyVerdicts`
  (max/reserved/available, sustained cost + verdict, burst/recovery seconds),
  `burst_deficit`, `recovery_deficit`, `reserved_deficit`. The energy block is
  printed per evaluated build (build/search/check/validate/tooltip), including
  under GDMM_DEBUG.
- **Caveats.** No per-second toggle upkeep exists in the data — toggles use
  reservation, not drain, so sustained cost is the rotation cost. The brief's
  example toggles (Flame Touched, Star Pact) are absent from this data version
  (FoA-era trees; Mind Over Matter is the Arcanist exclusive); the reserve
  mechanism is verified on Vindictive Flame, Blast Shield, and Elemental
  Infusion instead. Counterstrike reserves 25–130 per its record (it carries
  activate/deactivate sounds and a reserve array); if in-game validation shows
  it is a pure proc, add a type-based exclusion.

## 2026-08-04 — M1: data provenance + schema coverage

Observational milestone: no evaluator or parse semantics changed. Data loads
are now identified by hash instead of a displayed version string, and the
parser's field/template gaps are enumerated instead of silent.

1. Provenance block (new `gd-data::provenance`): SHA-256 of every loaded
   `.arz`/`.arc` and of the game executable, the detected expansion set
   (base/GDX1/GDX2/GDX3-FoA), record counts by template, and a stable data
   fingerprint (SHA-256 of the sorted `tag:hash` lines). The version string
   is the executable's PE resource version when present, else the Steam
   appmanifest buildid of app 219990 (`steam-build-24512838` on this
   install; the installed binaries carry only a stub version resource), else
   "unknown". Emitted by `census`, `index`, `coverage`, and every command
   that loads the model; the search result header prints it.
2. New `coverage` subcommand: per skill-template support (supported /
   parsed, evaluation unsupported / partial / unsupported — 153 templates in
   the installed data: 77/42/14/20), per stat-field support (1259 supported,
   2674 ignored, 453 unsupported), per-template field summaries, and the
   failed-normalization records with reasons.
3. Field-tracking instrumentation (`gd-data::coverage` + `gd-model::audit`):
   every field on a model-visited record is classified as consumed
   (evaluation read, metadata read, or retained record link), deliberately
   ignored (listed in `KNOWN_IRRELEVANT`/patterns), or unsupported. Unknown
   fields are a warning per field in release mode and a hard failure in
   development builds (CLI bail + dev-gated test).
4. The v1.3-era gaps are now enumerated, not silent: `defensiveCrowdControl`
   / `defensiveCrowdControlMaxResist` (GDX2/GDX3), the full retaliation
   family, slow/CC/proc-chance and duration fields, pet stat fields,
   `numProjectiles` (Sky Shard), `cooldownCharges`, toggle upkeep costs,
   `absorbShieldPercentHealth`, blocking/dodge/absorption stats, and ~440
   more — all listed by `gdmm coverage`. `Skill_WPAttack_Radius` (4 records
   in the merged store) is classified parsed, evaluation unsupported. A
   parser that encounters a new field now fails development tests instead of
   producing plausible-but-wrong builds; closing each gap means either
   consuming the field in the evaluator or listing it as deliberately
   ignored.
5. `census`/`coverage` output is byte-stable across runs (ties in the
   census top-prefix list are now ordered deterministically).

Feasible set, ranking, and DPS numbers are unchanged by this milestone.

## 2026-08-02 — viability-first objective

Primary goal: find a legal, playable Grim Dawn build, then maximize damage
within the requested defensive envelope. DPS alone is not build quality.

Correctness progression in this working checkpoint:

1. Added centralized structural build validation (classes, point budgets,
   skills, devotions, gear slots, handedness, addon existence/applicability,
   and addon level requirements).
2. Added explicit build constraints for effective resistance, resistance
   overcap, life, DA, armor, armor absorption, and energy sustain.
3. Made Ultimate the default search difficulty. Resistance feasibility now
   uses the type-specific penalties from the installed player difficulty
   adjustment record instead of testing raw resistance against 80.
4. Made gear-beam scoring aware of exact set tiers, including the current set
   conversion tier.
5. Audited components and augments against real base + expansion data. Search
   now matches them to the actual equipped item subtype, retains their level
   requirements, and includes their stat and conversion effects.
6. Replaced the old weighted resistance/DPS shortcut with lexicographic
   constraint ranking: feasible always beats infeasible; an infeasible build
   must close violations before extra DPS can help it.
7. Corrected the level-100 progression model from the installed
   `playerlevels.dbr`: 237 level-granted + 13 quest skill points, and 99
   level-granted + 10 quest attribute points. Each allocated attribute point
   grants 8 stat, and all three base attributes are 50 in 1.3.0.0.
8. Moved attribute-derived life, energy, OA, and DA calculation after the full
   stat fold. Mastery, item, devotion, and percentage attribute bonuses now
   contribute instead of only the raw allocation vector contributing.
9. Applied `defensiveAbsorptionModifier` multiplicatively to the base 70%
   armor absorption; components such as Sacred Plating can now satisfy an
   absorption constraint instead of being ignored.
10. Matched the installed combat equations for OA and DA. The final +53 is
    added after the percentage modifier, and final cunning/physique is used;
    the old approximation incorrectly multiplied the +53 term.
11. Added the attribute-derived health/energy regeneration rules used by Grim
    Tools: Physique contributes base health regen, while final Spirit adds base
    energy regen and scales bonus energy regeneration.
12. Corrected displayed armor from a sum of every armor piece to the game's
    hit-region average (15/15/26/12/20/12 percent), with belt armor applied to
    every region. Slot-local `defensiveBonusProtection` from affixes and
    components now receives the same weighting in full and fast search paths.
13. Retained skill-level bonuses and level requirements on affixes, components,
    and augments. Their skill bonuses now participate in effective skill level,
    and affix conversions are included alongside base-item and socketed-addon
    conversions during evaluation.
14. Corrected sheet attack/cast speed representation to include the displayed
    100% baseline while preserving the same effective attack/cast rates in the
    damage pipeline. This makes a +55% attack-speed build report 155%, matching
    the in-game panel, rather than the internal bonus-only 55%.
15. Made augment/component selection use full evaluation and the same
    feasibility-first lexicographic rank as gear and final results. Addon-granted
    skill levels and conversions now affect selection, and a feasible defensive
    addon always outranks a higher-DPS addon that violates constraints.
16. Applied gear-granted levels to main-skill modifier nodes in the explicit
    damage path. Previously the general stat fold used the effective modifier
    level while main-skill DPS reread the hard-point level, producing internally
    inconsistent modifier damage.
17. Removed inferred per-level flat health, energy, health-regeneration, and
    energy-regeneration injections after the acceptance build showed that they
    double-count progression already represented by attributes and mastery
    records. The character base is 250 health and 250 energy; final attributes
    still supply health, energy, OA, DA, and their derived regeneration terms.
18. Applied the installed sheet speed caps: attack and cast speed cap at 200%,
    run speed caps at 135%, and the corresponding `*MaxModifier` stats raise
    those limits. This lets selected devotion stars raise the acceptance
    character's run-speed cap to its observed 145% instead of reporting raw
    uncapped movement speed.

First real acceptance character:

- Level 100 Demolitionist + Arcanist (Sorcerer)
- Grim Tools: <https://www.grimtools.com/calc/ZP4m7YGZ>
- The shared page embeds a `window.buildInfo` JSON object containing the build
  selections. The eight-character share token is a server lookup key, not a
  self-contained encoding of the full character: eight Base64 characters can
  carry at most 48 bits, while this build's embedded JSON is 4,591 bytes.
- Its reported 450 physique / 170 cunning / 402 spirit decodes exactly to
  50 / 15 / 44 allocated points from the 50-stat base at 8 stat per point;
  those allocations consume all 109 available points.
- It spends 247 of the available 250 skill points and reports 3 unspent,
  independently confirming the corrected skill budget.
- The in-game acceptance capture was taken in **Ascendant** difficulty. The
  player reports that Ascendant uses the same player resistance penalty as
  Ultimate; until a distinct installed Ascendant adjustment record is found,
  the optimizer models Ascendant with the Ultimate resistance adjustment and
  labels that equivalence explicitly. This does not imply that enemy health,
  damage, DA, armor, or encounter behavior are equivalent.
- Captured sheet targets (permanent/toggled build state, no armor tooltip):
  physique 904, cunning 514, spirit 1184, life 12119, energy 6118, OA 2909,
  DA 2455, displayed armor 1779, attack speed 155%, cast speed 178%, critical
  damage +7%, run speed 145%, health regeneration 1454.44, energy regeneration
  113.41, cooldown reduction 28%, skill energy cost -5%, and sheet DPS 160642.
  Primary effective resistances are 80/80/80/80/80/80/83/80/80 for
  fire/cold/lightning/poison/pierce/bleeding/vitality/aether/chaos; physical
  resistance is 17%.
- Armor validation is currently **assumption-backed, not acceptance-validated**:
  the armor tooltip could not be captured. The model continues to use the
  installed/default 70% base absorption, multiplicative absorption modifiers,
  and the documented hit-region weights 15/15/26/12/20/12 with belt armor
  applied globally. The displayed total 1779 can be compared, but absorption
  and individual regions must not be reported as exact parity until measured.
- Next validation step: import/map the Grim Tools IDs to local record paths,
  evaluate the build, and compare the resulting sheet with Grim Tools and the
  in-game character panel. Record every mismatch and its resolved game rule.

Remaining correctness stages:

1. Grim Tools/build-save import and a checked-in normalized acceptance fixture.
   Grim Tools aliases must be mapped using record identity tags plus icon,
   level, and type disambiguation; name-only mapping is not sufficient.
2. Boss/threat profiles so life, DA, armor, absorption, healing, and incoming
   damage can be constrained from a named encounter rather than manual generic
   thresholds.
3. Exact prefix/suffix reachability through the game's randomizer-table graph,
   plus search over legal affix pairs. The evaluator folds affixes, but the
   optimizer must not invent impossible item/affix combinations.
4. Exact selected-star devotion representation/import, affinity/path legality,
   and remaining equipment unicity/dual-wield rules. The acceptance build has
   55 selected devotion stars; treating every touched constellation as complete
   would add stats the character did not select.
5. Proc, buff uptime, sustain, crowd-control resistance, circuit breaker,
   healing, and other mechanics needed for encounter-grade scoring.
   Deterministic cooldown and energy-cost evaluation now applies global
   sheet reduction separately from skill-targeted flat/percent modifiers.
   Chance-based cooldown resets/reduction and multi-charge recharge behavior
   remain explicitly unsupported; they are not approximated as guaranteed
   cooldown reduction.
6. Deterministic regression comparisons against the acceptance character and
   additional archetypes before throughput optimization.
7. Relic completion bonuses. The acceptance relic links through a completion
   bonus table with ten legal randomizer leaves, but `GearChoice` does not yet
   represent the selected leaf. Correct support must retain those leaves,
   resolve the relic's reachable table graph, validate membership, and fold the
   selected leaf's stats/skill bonuses/conversions. The Grim Tools `bta195`
   alias must be identity/stat-matched rather than guessed by table position.

The performance progression and required benchmark measurements are documented
in the README's **Optimization progression** section.

### Search benchmark

Fixture: release build, Demolitionist + Arcanist, Grenado, seed 7, beam 16,
requested search budget 5 seconds, top 1, installed base + GDX1-3 data.

- Before inner-loop deadline checks: 147,495 evaluations; search-reported
  elapsed time 12.0 seconds; process wall time 13.67 seconds; maximum resident
  set size 2,803,220,480 bytes. The direct cause of the budget overrun was that
  the deadline was checked only between whole optimization phases.
- After deadline enforcement and the character-sheet corrections: 143,395
  evaluations; search-reported elapsed time 5.1 seconds; process wall time
  6.71 seconds (including model load); maximum resident set size 2,802,958,336
  bytes; peak memory footprint 2,468,006,408 bytes. The wall-clock search
  budget is now honored to one in-flight work chunk rather than overrunning by
  an entire phase.
- After correctness-complete addon evaluation and Ascendant defaulting:
  136,693 evaluations; search-reported elapsed time 5.0 seconds; process wall
  time 6.76 seconds (including model load); maximum resident set size
  2,799,452,160 bytes; peak memory footprint 2,545,895,944 bytes. Full addon
  evaluation costs about 4.7% of evaluations in this fixture, while preserving
  the requested deadline and essentially unchanged peak RSS.
- Result was constraint-feasible under the default Ascendant resistance profile,
  but this short run is a runtime smoke test rather than a build-quality
  baseline. Repeat after deadline enforcement and after acceptance-fixture
  import before treating evaluations/second as comparable.

## 2026-08-15 — M23 P0-D: dev-audit investigation and disposition (no evaluation semantics changed)

P0-D (m23/p0d-dev-audit) investigated the dev-mode strict-audit failure.
No feasible-set, evaluator-output, ranking, or archive semantics changed:
no fingerprint bump.

Findings (evidence/m23/p0d-dev-audit.md):
- The 2026-08-11 update (24512838 -> 24619876) added only 29 audit pairs:
  27x armorClassification on regular player gear + 2x selfTarget on two
  playerclass summons. Zero npcgear pairs. The 32,865-pair failure
  predates the update (32,839 pairs on the previous build) and spans 337
  distinct fields across the whole player surface; npcgear is 67 pairs
  (0.2%). The wave-1 diagnosis was misled by the sorted first-50-pair
  listing.
- npcgear records ARE structurally reachable in player builds: 203 enter
  the item db (type-based parse, no path exclusion), pass gear
  validation, and sit in the search slot pools. The model has no
  NPC-only exclusion.
- armorClassification: display metadata (armor appearance class) —
  classified deliberately ignored (KNOWN_IRRELEVANT).
- characterEnergyAbsorptionPercent: player-relevant unknown (playerclass
  skills, gear, affixes, components) — stays unsupported, audit keeps
  reporting it.
- reject_unknown now summarizes by field (counts + examples), so a
  failure self-diagnoses.

The strict dev audit remains red (30,164 pairs, 336 distinct fields)
until the owner decides the disposition campaign scope.
