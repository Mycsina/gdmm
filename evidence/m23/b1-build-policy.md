# B1 — BuildPolicy representation and compilation (m23/b1-build-policy)

Date: 2026-08-15. Branch: m23/b1-build-policy. Worktree: gdmm-wt-m23-b1.
Scope: representation + compilation only. No enforcement (B2), no change
budgets (B3), no CLI search-flow change.

## Preflight map (produced before any code)

See `evidence/m23/b1-preflight.md` (committed with this report). Summary:

- Existing types/functions: `SearchConfig` (`crates/gd-search/src/search.rs:202`)
  with `locked_items: Vec<LockSpec>`; `LockSpec { fragment, count }`
  (was `search.rs:306`); four enforcement sites (`force_equip_locks`,
  `clear_slot`, the gear beam's fragment-filtered pool, the
  constraint-report lock fold); `validate_locks` (fail-closed);
  `ItemDb::is_player_usable` (`gd-model/src/items.rs:1433`, the P0-E hook);
  `DevotionDb` (canonical constellation paths + display names);
  `ClassTree` (the allocatable skill universe); `Build`
  (`gd_model::build_spec.rs:57`: `skills.points` hard points,
  `mastery: [u16; 2]`, `attributes`, `DevotionSet`, `GearChoice`,
  `main_skill`).
- Existing lock semantics: name-fragment substring + count, global across
  slots, fail-closed pool validation, P0-E-gated matches.
- Existing tests: lock tests in `search.rs` (:9222, :6265, :9092, :9231,
  live-data :8026), bench regressions `bench_floors_at_60s_long_budget`
  and `bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget`
  (bench.rs :3735, :3792), `optima_table_covers_the_library` (:3774).
- Duplicate implementations to remove/absorb: `LockSpec` was the one
  gear-lock definition; it moved into `gd_model::build_policy` and is
  re-exported by `gd-search::search` (one definition, no second type).
  No second attribute-requirement mechanism (policy is free/frozen only;
  item requirement legality stays the existing `gear_requirements_met`).
  No second devotion representation (frozen final layout is the canonical
  star set derived from `DevotionDb`).

## The data model (`crates/gd-model/src/build_policy.rs`)

Two layers, separated by `compile()`:

**User layer — `UserPolicy`** (names/fragments, `serde` JSON-parseable;
every domain defaults to Free):

| domain | type | states |
|---|---|---|
| masteries | `MasteryPolicy` | `Free`, `Fixed([u8; 2])` (exact required pair; no mutation in Wave 2) |
| skills | `SkillPolicy { pins: Vec<SkillPin>, frozen_to_baseline }` | pin kinds: `Exact(u8)`, `Minimum(u8)`, `Maximum(u8)`, `Required` (>0), `Forbidden` (=0); pins are on HARD INVESTED ranks |
| devotions | `DevotionPolicy { required, forbidden, frozen_to_baseline }` | policy on the FINAL layout only |
| gear | `GearPolicy { slots: BTreeMap<slot_name, SlotGearPolicy>, legacy_locks: Vec<LockSpec> }` | per slot: `base: Free/Frozen/BaseFrozen` + optional `required` name |
| components / augments | `AddonPolicy { frozen: Vec<slot_name> }` | per-slot frozen/free |
| attributes | `AttributePolicy` | `Free`, `FrozenToBaseline` |
| rotation | `RotationPolicy` | `Free`, `FrozenToBaseline` (no DSL) |

**Compiled layer — `CompiledBuildPolicy`** (the optimizer contract;
canonical IDs only, baseline-anchored; deterministic BTree ordering):

- `masteries: MasteryPolicy` (verbatim).
- `skills: CompiledSkillPolicy { pins: BTreeMap<path, Vec<SkillPinKind>> }` —
  every consistent pin on a skill is kept (a min+max range is NOT
  collapsed into one bound); absent path = free. `FrozenToBaseline`
  pins every allocatable skill of the configured class trees to its
  baseline hard rank (absent = 0). Mastery bars read `build.mastery[i]`
  (the allocator's own bucket), never `skills.points`.
- `devotions: CompiledDevotionPolicy { required, forbidden:
  BTreeSet<path>, frozen_layout: Option<Vec<star path>> }` — the frozen
  final layout is the baseline's exact allocated star set (stars, or
  constellation stars mapped through `DevotionDb`). No respec-path
  mixing (`devpath.rs` is untouched and separate).
- `gear: CompiledGearPolicy { base: BTreeMap<Slot, CompiledSlotBase>,
  legacy_locks: Vec<LockSpec> }` with `CompiledSlotBase = Free |
  Frozen(Option<path>) | Required(path)` — `Frozen(None)` = the baseline
  had no item, the slot must stay empty. Whole-slot `Frozen` expands
  into base + component + augment pins (one semantic representation).
- `components` / `augments: CompiledAddonPolicy { frozen:
  BTreeMap<Slot, Option<path>> }` — frozen to the baseline's addon
  (None = frozen empty).
- `attributes: CompiledAttributePolicy = Free |
  FrozenToBaseline([u16; 3])`.
- `rotation: CompiledRotationPolicy = Free | FrozenToBaseline {
  main_skill: Option<String>, buttons: Vec<String> }` (sorted allocated
  button-class skills).

## The compilation pipeline

`compile(user: &UserPolicy, ctx: &PolicyCompile) -> Result<CompiledBuildPolicy, PolicyError>`
where `PolicyCompile { baseline: Option<&Build>, trees: &[ClassTree],
items: &ItemDb, devotions: &DevotionDb }`.

Resolution (all at compile time; the compiled policy never string-matches
again):

- skills: exact path, else case-insensitive exact name, else
  case-insensitive name substring, over the configured trees' skills and
  mastery bars; 0 matches = unknown, >1 = ambiguous (both fail).
- devotions: exact constellation path, else exact display name, else name
  substring (`DevotionDb.names`); Crossroads-shared names fail as
  ambiguous, which is the honest behavior.
- items: exact path, else exact name, else name substring over base gear;
  the resolved item must pass `ItemDb::is_player_usable` (P0-E) — the
  hook B2's enforcement consumes.
- slot names: `Slot::name()` case-insensitive; unknown slot fails.
- FrozenToBaseline states resolve to the baseline's concrete canonical
  state; `baseline: None` fails closed.

## Contradictions rejected at compile time

1. skill min > max on the same skill (`SkillMinExceedsMax`);
2. exact pin disagreeing with any other pin, or two disagreeing exacts
   (`SkillPinConflict`);
3. required AND forbidden on the same skill (`SkillRequiredAndForbidden`);
4. the same devotion required AND forbidden
   (`DevotionRequiredAndForbidden`);
5. required devotion whose stars are missing from a frozen layout
   (`DevotionRequiredAbsentFromFrozenLayout`);
6. forbidden devotion whose stars are present in a frozen layout
   (`DevotionForbiddenPresentInFrozenLayout`);
7. FrozenToBaseline with no baseline, in every domain that uses it
   (`FrozenToBaselineWithoutBaseline`);
8. frozen gear slot plus a required base naming a different item than the
   baseline's (`GearFrozenSlotConflictsWithRequired`; same item is
   consistent);
9. ambiguous names/fragments (0 or >1 candidates — `UnknownName`,
   `AmbiguousName`);
10. required base item not player-usable (`NotPlayerUsableItem`);
11. unknown slot names (`UnknownSlot`); baseline mastery rank that does
    not fit the u8 pin (`MasteryRankOutOfRange`).

## Legacy gear-lock absorption

`LockSpec` moved verbatim into `gd_model::build_policy` and is
re-exported as `gd_search::search::LockSpec` — every existing call site
(`gd-cli/src/main.rs` `parse_lock_item`, the study runner, the search
tests) keeps compiling. `UserPolicy.gear.legacy_locks` carries into
`CompiledGearPolicy.legacy_locks`, so B2 can route `--lock-item` args
into the one policy (the actual wiring is B2's migration; the compiled
shape is defined). The search-side `validate_locks`/`LockMatch`/four
enforcement sites are untouched and remain the fail-closed pool
validation owner.

## Files changed

- `crates/gd-model/src/build_policy.rs` (new; ~2,300 lines incl. tests)
- `crates/gd-model/src/lib.rs` (module registration)
- `crates/gd-search/src/search.rs` (`pub use` LockSpec re-export;
  `SearchConfig::policy: Option<CompiledBuildPolicy>`, default None)
- `crates/gd-search/src/bench.rs` (search_config literal + parity test)
- `crates/gd-search/src/diverse.rs` (config copy carries policy)
- `crates/gd-cli/src/main.rs` (two SearchConfig literals gain `policy: None`)
- `crates/gd-cli/src/study/runner.rs` (SearchConfig literal gains `policy: None`)
- `docs/current-search-architecture.md` (§1 SearchConfig, §4 gear locks)
- `OPTIMIZER_PROGRESS.md` (B1 entry)
- `evidence/m23/b1-preflight.md` (the preflight report)

## Parity evidence

`SearchConfig.policy` is `None` by default, and no search code reads the
field — the policy-less path is the pre-Wave-2 path by construction.
Bounded known-optimum regressions run by name (full profile), before and
after B1 on this branch:

| test | pre-B1 | post-B1 |
|---|---|---|
| `bench_floors_at_60s_long_budget` | PASS (60.02 s) | PASS (60.03 s) |
| `bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget` | PASS (120.01 s) | PASS (120.01 s) |
| `optima_table_covers_the_library` | — | PASS (fingerprint match) |
| `alns_reaches_the_plateau_optima_long_budget` | — | PASS (100.01 s) |

`fixtures/bench/optima.json` is byte-identical (`git diff` empty): no
benchmark optimum changed because B1 exists. `BENCH_FINGERPRINT` and
`EVALUATOR_SEMANTIC_VERSION` are NOT bumped (no evaluator or feasible-set
change). No search-path change was observed, so no investigation was
needed.

## Tests (names and counts)

New, run by name:

- gd-model `build_policy::tests` — 46 tests, all pass:
  `default_user_policy_compiles_to_unrestricted`,
  `every_skill_pin_kind_resolves_to_canonical_ids`,
  `skill_min_greater_than_max_is_rejected`,
  `exact_pin_disagreeing_with_minimum_is_rejected`,
  `exact_pin_disagreeing_with_maximum_is_rejected`,
  `required_and_forbidden_on_the_same_skill_is_rejected`,
  `exact_zero_with_required_is_rejected`,
  `consistent_pins_coexist_on_one_skill`,
  `min_max_range_coexists_on_one_skill`,
  `ambiguous_skill_fragment_fails`, `unknown_skill_name_fails`,
  `skills_frozen_to_baseline_pins_every_allocatable_skill`,
  `skills_frozen_to_baseline_without_baseline_fails_closed`,
  `skills_frozen_to_baseline_conflicting_user_pin_is_rejected`,
  `devotion_required_and_forbidden_is_rejected`,
  `devotion_required_and_forbidden_resolve_by_name_and_path`,
  `ambiguous_devotion_name_fails`, `unknown_devotion_name_fails`,
  `devotion_frozen_layout_uses_the_baseline_final_layout`,
  `devotion_frozen_layout_without_baseline_fails_closed`,
  `devotion_required_absent_from_frozen_layout_is_rejected`,
  `devotion_forbidden_present_in_frozen_layout_is_rejected`,
  `devotion_required_in_frozen_layout_is_consistent`,
  `gear_required_base_resolves_by_name_and_path`,
  `gear_required_base_that_is_not_player_usable_fails_closed`,
  `ambiguous_item_fragment_fails`, `unknown_item_fragment_fails`,
  `unknown_slot_name_fails`,
  `gear_base_frozen_anchors_to_the_baseline_item`,
  `gear_frozen_without_baseline_fails_closed`,
  `whole_slot_frozen_expands_into_component_and_augment_pins`,
  `frozen_gear_slot_plus_incompatible_required_base_is_rejected`,
  `frozen_gear_slot_plus_same_required_base_is_consistent`,
  `components_and_augments_frozen_anchor_to_the_baseline_addons`,
  `addons_frozen_without_baseline_fails_closed`,
  `attributes_frozen_compiles_to_the_baseline_distribution`,
  `attributes_frozen_without_baseline_fails_closed`,
  `rotation_frozen_compiles_the_baseline_rotation_state`,
  `rotation_frozen_without_baseline_fails_closed`,
  `mastery_fixed_pair_compiles_verbatim`,
  `legacy_locks_are_absorbed_into_the_compiled_gear_policy`,
  `user_policy_json_round_trips`, `mastery_json_forms`,
  `default_user_policy_serializes_and_parses`,
  `compiled_policy_is_deterministic_and_ordered`,
  `skill_pins_refer_to_hard_ranks_not_effective_levels`.
- gd-search `bench::tests::policy_none_preserves_the_pre_wave2_search_path`
  — the parity test: default policy is None; two policy-less full-pipeline
  runs on the bounded `restricted-r1-skills` fixture agree exactly and
  still meet the pre-B1 optima-table floor. PASS (10.02 s).

Affected suite (`cargo affected run`, coverage DB): 661 tests run,
661 passed, 65 skipped (live-gated). Live-data tests run by name with
`GDMM_REAL_TEST=1 --release --profile full`: gd-search 5/5 pass,
gd-cli 37/37 pass.

Gates: `cargo check --workspace --all-targets` clean; `cargo fmt --check`
clean; `cargo clippy -p gd-model -p gd-search -p gd-cli --all-targets` —
no new warnings (the remaining warnings are pre-existing in untouched
files: build_spec.rs:81, rollcorpus.rs:1858, allocator.rs:2190,
main.rs:3501, build.rs:4284, lib.rs:1386, roll_validation.rs).

## Duplicate implementations removed/absorbed

- `LockSpec`: one definition (moved to `gd_model::build_policy`,
  re-exported) instead of a search-local type plus a policy copy.
- Whole-slot frozen: expanded into the existing base/component/augment
  pins — no second "slot lock" representation.
- No second devotion final-layout representation and no second
  attribute-requirement mechanism were introduced.

## Deliberately deferred

- Policy enforcement (B2): `SearchConfig::policy` is defined and unused.
- `--lock-item` -> policy routing and the search-side consumption of
  `legacy_locks` (B2).
- Change budgets (B3). CLI/JSON product commands (Wave 3).
