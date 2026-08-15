# B1 — BuildPolicy representation: preflight report

Date: 2026-08-15. Branch: m23/b1-build-policy (worktree gdmm-wt-m23-b1).

## Existing relevant types/functions

- `SearchConfig` (`crates/gd-search/src/search.rs:202`) — the one search
  configuration; `locked_items: Vec<LockSpec>` at :294.
- `LockSpec { fragment: String, count: u32 }` (`search.rs:306`) — legacy
  name-fragment gear locks. Enforced at four sites: `force_equip_locks`
  (:963), `clear_slot` destroy guard (:2943), the gear beam's
  fragment-filtered slot pool (:4009), and the constraint-report
  lock_violations fold (:1524). `validate_locks` (:5489) fails closed on
  zero matches; P0-E `ItemDb::is_player_usable` gates match sets and
  force-equip.
- `Build` (`gd_model::build_spec.rs:57`) — baseline shape: `classes`,
  `mastery`, `attributes: [u16; 3]`, `skills.points: HashMap<path, u8>`
  (hard points), `devotions` (`DevotionSet`: constellations XOR stars),
  `gear` (`GearChoice`: base/prefix/suffix/augment/component per slot),
  `main_skill`, `rolls`.
- Canonical IDs: skills = `Skill.path` (`gd-model/src/skills.rs:33`),
  constellations = `DevotionDb` key paths (`devotions.rs:212`), items =
  `Item.path` (`items.rs`; `ItemDb::by_path`, `by_slot`), addons =
  `components`/`augments` item paths, masteries = `classes: [u8; 2]`.
- `ItemDb::is_player_usable` (`items.rs:1433`) — the P0-E predicate the
  policy item resolution must call before admitting an item.
- `DevotionDb` (`devotions.rs:212`) — `constellations` (path -> stars),
  `names` (path -> display name), `star_stats`, `affinity`, `procs`.
- `ClassTree` (`skills.rs:568`) — `id`, `name`, `mastery`, `skills` —
  the allocatable skill universe.
- CLI `--lock-item` parsing: `parse_lock_item` (`gd-cli/main.rs:2720`),
  wired into `SearchConfig.locked_items` (:3863).
- Rotation state: `SearchConfig.rotation: Option<RotationConfig>` +
  `main_skill` + allocated buttons; no dedicated rotation-state type.

## Existing lock/constraint semantics

- Locks are name-fragment substring matches with a count, global (not
  per-slot). `BuildConstraints` (`gd-evaluator/src/quality.rs:120`) covers
  viability (resists, life, DA, buttons, energy) — orthogonal to policy.
- Frozen-state semantics exist only as optimize-mode exact-gear slots
  (`slot_gear_fixed`) and M22 exact-gear search; nothing expresses
  per-skill/devotion/attribute/rotation policy.

## Existing tests

- `lock_violations_gate_feasibility_and_name_the_fragment`
  (`search.rs:9222`), `item_pool_lock_validation_fails_closed_outside_the_pool`
  (:6265), lock survival through destroy/set repair (:9092, :9231),
  live-data locked search (:8026 area).
- Bench regressions: `bench_floors_at_60s_long_budget` and
  `bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget`
  (`gd-search/src/bench.rs:3735, :3792`) — the bounded known-optimum
  parity evidence; `optima_table_covers_the_library` (:3774) pins the
  fixture table + `BENCH_FINGERPRINT`.
- 5 tests in `devotions.rs`, 6 in `allocator.rs`, 18 in `archive.rs`,
  152 in gd-search total; workspace 653 tests per the coverage DB.

## Proposed representation

New module `crates/gd-model/src/build_policy.rs`:

- `UserPolicy` (serde JSON-parseable): user names/fragments. Domains:
  masteries (free | fixed pair), skills (pins: exact/min/max/required/
  forbidden + frozen-to-baseline flag), devotions (required/forbidden
  name lists + frozen-to-baseline flag), gear (per-slot base state:
  free | frozen | required-name, plus legacy fragment locks), components
  and augments (per-slot frozen/free), attributes (free | frozen),
  rotation (free | frozen).
- `CompiledBuildPolicy` (the optimizer contract, canonical IDs only):
  per-domain compiled states; every FrozenToBaseline resolved against the
  baseline's concrete canonical state at compile time; `legacy_locks:
  Vec<LockSpec>` absorbed from the old type (moved into gd-model,
  re-exported by gd-search so the CLI type path is unchanged).
- `compile(user, baseline, trees, items, devotions) -> Result<...>` —
  validation + canonical-ID resolution; ambiguous/unknown names fail;
  contradiction list below; FrozenToBaseline without a baseline fails
  closed. Item resolution consults `ItemDb::is_player_usable`.

## Contradictions rejected at compile time

1. skill pin min > max on the same skill; exact disagreeing with any
   other pin; required + forbidden on the same skill; duplicate pins.
2. same devotion required AND forbidden; required devotion absent from a
   frozen layout; forbidden devotion present in a frozen layout.
3. FrozenToBaseline state with no baseline supplied (every domain).
4. frozen gear slot (base frozen) plus a required base naming a different
   item than the baseline's in that slot.
5. ambiguous name/fragment (resolution yields > 1 candidate).
6. unknown name/ID (resolution yields 0 candidates); required item not
   player-usable (P0-E).

## Duplicate implementations to remove/absorb

- `LockSpec` is the one legacy gear-lock definition; it moves to
  `gd-model::build_policy` and `gd-search::search` re-exports it — one
  definition, no second lock type. `validate_locks`/`LockMatch`/the four
  enforcement sites stay in gd-search untouched (B2 consumes them).
- No second attribute-requirement mechanism: policy carries only
  free/frozen; item requirement legality stays the existing
  `gear_requirements_met` path.
- No second devotion representation: frozen final layout is the
  canonical constellation list from `DevotionDb`, derived from the
  baseline's `DevotionSet` (constellations, or stars mapped back through
  `DevotionDb.constellations`).

## Files expected to change

- `crates/gd-model/src/build_policy.rs` (new: types, compile, resolution,
  tests).
- `crates/gd-model/src/lib.rs` (module registration).
- `crates/gd-search/src/search.rs` (`pub use` LockSpec re-export,
  `policy: Option<CompiledBuildPolicy>` on SearchConfig, Default None).
- `crates/gd-search/src/bench.rs` (search_config literal gains
  `policy: None`).
- `crates/gd-cli/src/main.rs` (two full-literal SearchConfig sites gain
  `policy: None`).
- `evidence/m23/b1-build-policy.md` (final report).
