# M50 test-pruning batch 1

Status: source edits complete; no compile, test, CLI, or search gate run yet.
This is a test-only `EVIDENCE` change. It does not change production semantics,
game data, evaluator identity, or persisted identity. The isolated worktree is
based on integrated M49 B1 `689ef8b`.

## Preflight and scope

Current test behavior in this batch was implementation parity, presentation or
operator-policy pins, or a synthetic backend exercise. Those checks do not
establish game behavior. The independent oracles retained elsewhere include
mathematical/exhaustive kernels, source-integrity validation, and live-data
workflow tests. Test source location is not used as the classification rule.

Affected modules: `gd-search::alns`, `gd-session`, `gd-evaluator::delta`, and
`gd-constraints::CompiledLayer1::assignment`. No production lines were changed.
No cross-cutting semantic invariant is changed; later real public-workflow
checks target `INV-INT-05` (owned improve intake/replay) and
`INV-EVAL-04/05` (unsupported headline confidence and registration).

## Exact batch manifest

Removed 10 ALNS implementation/presentation/operator tests from
`crates/gd-search/src/alns.rs`:

`direction_bias_shifts_operator_selection_weights`,
`operator_signatures_cover_the_full_pools`,
`typed_frontier_signals_bias_nonlegacy_metrics`,
`operator_availability_excludes_frozen_domains_from_roulette`,
`study_selectors_use_the_same_enabled_operator_set`,
`uniform_joint_selection_is_seed_deterministic_and_typed_on_empty`,
`adaptive_joint_weights_follow_segments_and_keep_a_floor`,
`ucb_cold_starts_in_action_id_order_and_uses_bounded_rewards`,
`joint_action_history_survives_temporary_inapplicability`, and
`all_joint_selectors_use_only_the_same_applicable_set`.

The lost proof is internal selection weights, operator roster/availability,
seeded selector parity, and controller policy. Root's accepted reason is that
these mirror the current ALNS implementation and do not prove candidate
quality or coverage. Production strategies, independent solver oracles, and
real workflow checks are retained. Removed test-only `joint_actions()` and
`joint_controller(seed)` helpers after their references disappeared.

Removed 5 session parity/delegation tests from `crates/gd-session/src/lib.rs`:

`complete_static_identity_and_build_delta_mutation_parity`,
`every_typed_mutation_matches_a_fresh_standalone_evaluator`,
`rotation_target_and_execution_configuration_have_standalone_parity`,
`complete_rotation_config_preserves_direct_rotation_identity`, and
`improve_delegation_matches_search_engine_on_deterministic_fixture`.

The lost proof is session-vs-direct evaluator/search equivalence on fixtures.
It is replaced in the pivot by real imported-save public session/action/CLI
checks that compare canonical role, effective skill levels, and output
provenance against source facts. No claim about numerical combat follows from
round-trip or exit status.

Removed 5 evaluator-delta self-parity/invalidation tests from
`crates/gd-evaluator/src/delta.rs`:

`boots_change_recomputes_only_the_gear_slice`,
`incremental_base_matches_a_full_fold`,
`gear_with_skill_bonus_marks_the_skill_slice_dirty`,
`metamorphic_incremental_equals_full_on_1000_random_mutations_live_data`, and
`incremental_fold_matches_fresh_fold_on_min_only_mutations`.

The lost proof is which internal slices are marked dirty and parity between
two paths sharing evaluator semantics. The 1,000-mutation case used live data
but had no independent game-mechanics oracle. Retain independent math,
integrity, exhaustive, and real-data checks; require a game sheet, tooltip, or
controlled capture before accepting combat output.

Removed 3 fake-backend tests from `crates/gd-constraints/src/lib.rs`:

`invalid_request_never_calls_backend_and_no_fallback`,
`solved_assignment_translates_only_to_gear_choices`, and
`typed_backend_statuses_are_preserved`.

They pinned no-call, fake solution, and synthetic status propagation through
the outer solve path. Those backend/event/status propagation proofs are now
uncovered by this batch; the synthetic `Layer1Request` is not native game
input and the rewrite below does not replace outer propagation coverage.

Rewrote `malformed_backend_assignments_fail_closed_with_typed_diagnostics`
as `malformed_assignment_vectors_return_typed_errors`. It directly calls the
existing `CompiledLayer1::assignment` validator with malformed typed outcomes
for length, non-binary value, multiple gear choices, and missing choice, and
asserts only the four stable error codes. This is one retained
integrity-kernel test without a fake backend; it pins neither diagnostic text
nor solve status or telemetry. No production helper was added.

**Net:** 23 test functions removed, one rewritten as a direct validator
integrity test, and two now-unused ALNS test helpers removed. Independent
algorithm/math/integrity kernels, actual public-boundary and real-data tests,
and production code remain outside this batch.

## Real-data input evidence and acceptance boundary

The preflight found nine current CrossOver Steam Cloud `player.gdc` files
under `userdata/182501360/219990/remote/save/main/`. Their hashes matched the
M48 copied-save index/A2 decoder artifacts at observation time. That proves
those copies matched the indexed source bytes then; it does not establish
current gameplay freshness. `database.arz` was present. The checked-in
`fixtures/import/owner_60420b38.gdc` and Sorcerer save fixtures are frozen
regressions, not current-source evidence. The checked-in
`fixtures/swap/owner-stash.json` labels its source as a synthetic fixture.
An existing transfer file's observed metadata does not make its contents a
current ownership oracle.

For a future live gate, first copy source saves read-only to a task-scoped
temporary directory, record SHA-256 for both original and copy, then invoke
the existing CLI import/build/session/improve commands using only the copy.
Require `database.arz`; fail closed if absent. Verify the copied input hash
again after the commands. Confirm CLI syntax from current `gd-cli --help`
before execution; this batch deliberately did not execute it or claim E2E
evidence.

Acceptance checks and independent proof needed:

- Import: level, skill records/ranks/enabled flags, UID and layers against the
  independent decoder or visible game data. A2 currently provides independent
  header/tag/level, Block8 skill record/rank/enabled, and Block3 equipped base
  path facts. UID, layer details, and seed accuracy still require independent
  owner/game evidence; do not claim the decoder covers them.
- Ownership: exact duplicate-instance and source provenance conservation,
  stale source rejection, hypothetical-vs-owned lock scope, then improve and
  replay on copied player plus transfer data. Require a row-by-row independent
  copied-source census before ownership success claims.
- Legality/confidence: use current installed data to check Ascended legal
  pool/tier metadata and ensure unsupported headline mechanics remain visible
  in product confidence. These facts do not prove damage accuracy.
- Public interaction: selected role and effective skill level survive CLI and
  session action flows. Require independent source facts at boundaries.
- Combat: compare diverse damage/survival claims to independent sheet,
  tooltip, or controlled in-game witnesses. Pet count/level/uptime,
  charged-replacer cadence, proc streams, and other unsupported mechanics
  remain unknown until their own game/source evidence exists.
- GUI persistence: wait for a real isolated settings directory and restart
  check; the fake `MemoryStorage` test is outside this approved batch.

## Files and checks

Implementation files in scope: the four Rust files above. Control/evidence
files: this task brief and this manifest. Current `git diff --check` is the
only allowed check so far. Focused Rust tests, full release nextest, fmt,
clippy, doc tests, CLI import, and search/model gates remain pending root's
serialized compute window. Do not treat the pre-trim M49 gate as final proof.

Stop if any production hunk appears, source hashes change during a live gate,
required game data is missing, independent source identity is ambiguous, an
owned row becomes stale/unresolved, or a new semantic mismatch appears. No
production abstraction/behavior changes, mock-backend replacement suite,
game/save writes, network access, publication, or fabricated game evidence are
part of this batch.

## Batch 2 — owner-approved source edits

Status: source edits complete; no format, compile, test, CLI, or search gate for
this batch has run yet. Root approved 23 further deletions, no production
changes, and one small black-box invalid-argument test. The handoff must report
the fake-solver rejection/status proof below as uncovered; ordinary Highs
legal-path tests do not replace it.

Removed 12 parser/default/help tests from `crates/gd-cli/src/main.rs`:

`cli_help_smoke`,
`init_build_flag_parses_to_a_path`,
`init_build_rejects_unparsable_specs`,
`init_build_accepts_a_saved_spec_shape`,
`optimize_flag_defaults_and_parses`,
`parse_classes_accepts_two_ids_or_names`,
`parse_classes_requires_exactly_two_entries`,
`parse_classes_rejects_invalid_class_without_fallback`,
`parse_mastery_validates_shape_and_range`,
`parse_attributes_validates_shape_and_budget`,
`optional_target_number_is_strict_but_defaults_to_zero`, and
`archive_flags_parse_and_validate`.

Lost proof: internal helper parsing/default/error cases and help rendering.
No one-for-one subprocess copies replace these. The retained public command
flows cover accepted invocation behavior where they exercise it; a single new
generic binary integration checks that an invalid search option exits
nonzero and creates no requested front artifact. It pins no text, exit code,
or game semantics.

Removed 5 CLI/session parity tests from `crates/gd-cli/src/main.rs`:

`session_workflow_seam_preserves_static_and_rotation_results`,
`session_workflow_seam_preserves_imported_roll_identity`,
`optimize_session_baseline_matches_standalone_nominal_and_imported`,
`why_stat_session_runtime_matches_standalone_provenance`, and
`nominal_improve_uses_session_named_delta_and_preserves_policy_context`.

Lost proof: standalone-vs-session output, identity, provenance, and delta
parity on tiny synthetic models. Public session/action integration now owns
the boundary obligation; numerical combat still requires an independent
game witness. Keep owned tests `imported_improve_requires_exact_owned_source`
and `owned_improve_materializes_candidate_rolls_for_save_and_replay` until a
copied current-save public workflow proves the same source and replay claims.

Removed 6 fake-solver `ConstraintKernel` tests from
`crates/gd-search/src/constraint_kernel.rs`:

`fake_backend_assignment_reaches_authoritative_gates`,
`authoritative_gates_reject_backend_assignment_that_breaks_loadout_legality`,
`restricted_repair_statuses_are_typed_and_never_fallback`,
`absent_offhand_addon_pin_is_rejected_before_backend`,
`fake_backend_empty_offhand_translates_to_complete_build`, and
`backend_statuses_are_typed_and_never_fallback`.

Removed the test-only `BackendMode`/`FakeBackend` callback fixture and its
`Rc<Cell<_>>` call counters/imports. Lost proof is precisely the outer
translation/authoritative-gate rejection of a fabricated invalid solver
assignment, typed status propagation, malformed-solver no-fallback, and the
fake call-count proofs for pre-solve rejection/empty-offhand translation.
`highs_service_accepts_two_hand_with_no_offhand_candidates` and
`highs_service_honors_frozen_absent_offhand` exercise valid paths only and do
not replace any rejected/failed solver-output proof. Keep this gap named; no
nonmock current public workflow can force an external solver to return an
invalid assignment.

Three nearby kernel tests remain with source-only adjustments.
`selected_set_tier_must_match_selected_gear_count`
now directly calls the existing `CompiledLayer1::assignment` validator with
a complete typed gear vector but no selected set tier and checks only
`MALFORMED_ASSIGNMENT_SET_TIER`. This is an integrity input, not a fake
backend. `invalid_limits_are_rejected_and_emit_an_event` now constructs the
real `HighsBackend` and supplies invalid limits; it retains the rejection
event assertion without a spy implementation. In
In `restricted_repair_rejects_state_on_absent_offhand_before_backend`, the
invalid-baseline check now uses real `HighsBackend`; its old explicit fake
call-counter assertion is dropped while the typed `InvalidBaseline` result
remains.

Added `crates/gd-cli/tests/invalid_args.rs::invalid_public_search_argument_exits_without_writing_front`.
It invokes the actual built CLI with a valid search command shape plus an
unknown option and a unique temp output path. It asserts only nonzero exit and
no output artifact, without game data, mocks, message pins, or successful
combat claims.

**Batch 2 approved core net:** 23 test functions removed across `gd-cli` and
`constraint_kernel`; three retained constraint tests now use existing
validation/solver boundaries without test doubles; one integration test added.
Two further session cache/parity tests and two imported-improve unit tests were
removed on root review below. Across all approved cuts, 50 test functions have
been removed and two integrity tests were rewritten as direct validator cases
(the rewrites do not change test count).

Batch 2 files: `crates/gd-cli/src/main.rs`,
`crates/gd-search/src/constraint_kernel.rs`,
`crates/gd-constraints/src/lib.rs`, and new
`crates/gd-cli/tests/invalid_args.rs`, plus this existing task and manifest.
`MemoryStorage` in `crates/gd-gui/src/settings.rs` remains deferred pending
the real isolated-settings GUI restart check (F); it was not converted into
another fake persistence suite.

## Focused gate disposition and final approved removals

The first session run on base `689ef8b` ran 14 tests: 11 passed and 3 failed.
Two failures were tests that only pinned work counters/cache invalidation on
synthetic `archive_front_instance` models, with no independent value oracle:
`gear_plus_skill_changes_invalidate_the_skill_fold` and
`repeated_session_evaluation_reuses_existing_work_and_typed_changes_recompute`.
Both were removed with root approval. The third failure,
`restrictive_policy_is_projected_into_improve_without_operation_override`, had
a level-0 main action. Its only fixture change was investing one point in the
existing main action (mastery `[3,0]` already unlocks it); the frozen-attribute
policy and all original assertions remain. After those changes the full
remaining `gd-session` suite ran 12 tests: 12 passed.

Root approved removing the two CLI tests that asserted an imported-improve
negative case using the same invalid synthetic fixture and a display string:
`imported_improve_uses_candidate_aware_session_boundary` and
`imported_improve_requires_exact_owned_source`. The latter was tried with a
rank-1 main action. `tiny_loaded_model(false)` reuses the main skill record
as tree 1 mastery and skill and tree 2 mastery; `frozen_to_baseline` then
creates conflicting `Exact(1)` and `Exact(0)` pins for the same path, so the
actual chain was `invalid top-level policy: skill
records/skills/test/main.dbr: pin Exact(0) conflicts with another pin`.
No valid typed imported-owned rejection was observed from these cases. The
negative exact-owned public boundary remains uncovered until the later
real-data copied-save CLI gate (FlameStrike C2); the passing synthetic
`owned_improve_materializes_candidate_rolls_for_save_and_replay` proves its
positive materialization/replay fixture only and is not a replacement.

Actual post-edit focused results (zero-match attempts are excluded and are not
passes):

- `gd-constraints`: 7/7 passed, including direct malformed assignment and
  set-tier validation plus real Highs offhand/invalid-limit cases.
- `gd-search`: 7/7 passed, including retained ALNS applicability/repair and
  real Highs service/restricted-repair paths.
- `gd-session`: 12/12 passed after the two cache-test removals and learned
  main-action fixture correction.
- CLI binary invalid-argument integration: 1/1 passed. The owned
  candidate materialize/save/replay unit case: 1/1 passed.
- `cargo check --release -p gd-evaluator --all-targets`: passed; this is the
  compile proof after removing its entire implementation-parity `cfg(test)`
  module, not a behavioral evaluator gate.
- `cargo clippy --release -p gd-constraints -p gd-search -p gd-session -p
  gd-cli -p gd-evaluator --all-targets`: exit 0 with warnings. The output
  includes dead-code warnings for `Archive::compact_from_entries` and
  `SharedArchive::{submit, submit_with_admission_timing, submit_with_writer}`;
  no production code was changed in response.
- `cargo fmt --all -- --check` and `git diff --check`: pass after final source
  edits.

The post-edit source inventory is 1,307 `#[test]` annotations in 99 Rust
files, including the one new binary integration test. This is a static count,
not executed-test or coverage data.

One initial `gd-constraints` filter written with `or` and one CLI attempt using
`--lib` matched zero tests; corrected filters/target selection above produced
the reported counts. The imported-owned case had two failed diagnostic runs
before root approved removing the invalid fixture/string-pinning tests; neither
is counted as a passing gate. No complete workspace nextest or final project
gate ran. Do not treat the earlier pre-trim M49 gate as final proof.

## Batch 3 — owner-approved low-signal core cuts

Status: owner-approved removals and simplifications are source-edited;
format/diff checks only, no Rust build or test gate run. This is test-only
`EVIDENCE`; production behavior, data, semantics, and fingerprints are
unchanged.

Removed two evaluator tests from `crates/gd-evaluator/src/build.rs`:

- `gear_bonus_cache_reuses_one_snapshot_for_concurrent_equal_builds` asserted
  only that eight concurrent equal-build requests returned pointer-identical
  `Arc`s. Lost proof: same-key concurrent cache coalescing.
- `resists_only_entry_points_delegate_to_zero_defense_target` compared the
  resist-array evaluate/score wrappers with calls using
  `TargetProfile::from_resists`. Lost proof: wrapper delegation parity for
  life and DPS.

Rewrote the nominal/imported fold cache case as
`fold_cache_separates_nominal_and_imported_roll_values`, asserting exact
fixture-derived totals 750, 800, then 750 (base 250 + affix 400 + Ascended
100; base 250 + imported affix 450 + Ascended 100; nominal again 750). Removed
the cache request/hit counters and self-equality comparison. The neighboring
`fold_cache_does_not_share_roll_dependent_results_between_imported_roll_sets`
only checks Imported 350→460→350 with expected life 700/810 and does not
exercise the Nominal↔Imported fold-mode distinction.

Simplified `gear_skill_bonus_includes_ascended_affixes_augments_and_components`
to `gear_skill_bonus_sums_its_equipped_layers`: it retains the explicit layer
sum 1+2+5+3+4+1=16 and drops cold/warm cache counters, prepared-query repeats,
parallel resolve parity, suffix invalidation counters, and seven other
cache-path checks. Simplified
`same_shard_prefix_collision_alternates_snapshots_exactly` to retain only
alternating independent expected outputs for two distinct builds (base=1,
prefix twin=2) forced into the same shard. Those expected values still detect
stale cross-build cache reuse. It also keeps a prepared base snapshot and
asserts its independently expected value remains 1 after cache-slot reuse;
removed get/resolve counters and held-vs-fresh same-context comparisons.

Removed three search tests from `crates/gd-search/src/search.rs`:

- `distant_deadline_leaves_phase_output_deterministic` ran the same fixture's
  gear beam twice with a distant deadline and asserted equal evaluation counts
  and gear output. Lost proof: seeded phase replay determinism.
- `builds_equal_detects_identical_and_distinct` passed identical builds and a
  one-class-different build to the helper. Lost proof: this direct two-case
  equality assertion; no exhaustive identity oracle was present.
- `ordinary_search_creates_no_reports_and_retained_delta_counts_one` checked
  a test-only report counter around one synthetic ordinary search and a later
  explicit `actionable_delta` call. Lost proof: private report-allocation
  counts (zero for ordinary search, one for the explicit report).

Removed `compiled_policy_is_deterministic_and_ordered` from
`crates/gd-model/src/build_policy.rs`. It compiled the same default fixture
twice and asserted equality. Despite the name, it did not independently
inspect ordering. Lost proof: repeated default-compile equality; no ordering
oracle was asserted.

**Net:** 6 test functions removed, one nominal/imported fold test rewritten to
preserve independently expected values, and two cache tests simplified. No
existing test is claimed to replace the specific concurrency, wrapper-parity,
nominal replay/cache-hit, phase-replay, helper equality, report-counter, or
repeated-compile assertions above. The same-shard expected 1/2 checks remain a
cross-build cache identity proof; no independent game-data claim follows from
that synthetic cache test. No production line changed. The evaluator/search/
policy tests still under inventory require individual assertion and oracle
review; no further cuts are included here.

### Current-source evidence disposition for evaluator assumption tests

The following fixture tests assert code/model rules, not verified game truth.
Their results are conditional on the authored synthetic records unless an
independent source or capture is added:

- `local_bonus_armor_is_region_weighted_and_belt_armor_is_global` expects 15
  armor from a 100 `defensiveBonusProtection` bonus in Head, with 100 in Waist
  and zero in Amulet. `docs/mechanics-matrix.md` marks equipped armor capture
  pending; the test does not cite the 15% head weight. Source-field presence
  does not independently establish slot weighting.
- `full_health_baseline_excludes_life_triggered_buffs_but_keeps_permanent_skills`
  excludes a `Skill_PassiveOnLifeBuffSelf` and its linked buff from the full-
  health sheet, while retaining passive/toggle stats. No current mechanics
  matrix entry or in-game capture was found for this fold rule. The similar
  `on_hit_regen_toggle_folds_and_lowlife_proc_stays_inactive` assumes the
  synthetic `Skill_OnHitAttackRadius` contributes at full health and the
  low-life passive does not; `gd-model/src/procs.rs` classification comments
  describe intended behavior but are not independent observations.
- `only_the_highest_level_exclusive_contributes_stats` assumes highest rank
  exclusivity and first-tree tie breaking. `docs/mechanics-matrix.md` calls
  this a rule-only row and marks toggle capture pending. No independent game
  source for the tie rule is cited.
- `skill_pool_terms_do_not_follow_conversions` and
  `converted_damage_gets_only_the_new_types_percentage_bonuses` assume
  conversion order and post-conversion percentage routing. The mechanics
  matrix marks both captures pending, and `docs/capture-protocol.md` calls
  for local/global conversion captures. The architecture description records
  implementation order, not independent evidence.

The active-count candidate in evaluator test 15,
`active_skill_count_matches_press_toggle_and_replacer_types`, asserts count 4
for a synthetic allocation with direct attacks, one weapon-pool replacer,
one toggle, and non-button passive/proc/modifier rows. It has overlapping model
coverage: `gd-model/src/skills.rs::button_metrics_count_per_class_and_legacy_equals_the_sum`
asserts the `count_active_skills` wrapper and per-class count sum for another
synthetic build; `every_old_active_family_maps_onto_exactly_one_legacy_class`
includes `Skill_AttackProjectileBurst`; and `old_inactive_families_are_proc_not_button_or_documented_new_buttons`
covers passive/proc categories. The evaluator case uniquely composes the
legacy count over a mixed allocation including burst and weapon-pool
replacement, but does not establish an independent game button classification.
It is a candidate for deletion once the public build/CLI acceptance reports
the count against a real allocated build. No test/helper was removed in this
inventory note.

These evidence gaps relate to `INV-EVAL-04/05`: unsupported material rules
must remain explicit and confidence must account for them. No source change,
confidence change, or game claim is made here.

### Current source-only reduction proposal approved by root

This batch removes five test functions and reduces two mixed-oracle tests.
No production source changed. Proof losses are explicit:

- Removed `gd-constraints/src/highs_backend.rs::repeated_solves_are_deterministic`:
  repeated tiny-model fingerprint and assignment equality had no independently
  expected assignment.
- Removed `gd-cli/src/study/checkpoint.rs::incremental_seconds_follow_the_locked_schedule`:
  this checked `incremental_seconds` against `WarmStartBudgetPlan` and rejected
  30 seconds. The separately authored locked-schedule test remains; no claim is
  made that it covers invalid-budget rejection.
- Reduced `gd-model/src/charsheet.rs::compute_sheet_matches_compute_sheet_refs`
  to independent outputs from the name-based path: absorption 78.4, attack,
  cast, and run speeds 140/128/145, and fire resistance 25. Lost same-input
  equality against the precomputed-index path across the other sheet fields.
- Changed `gd-constraints/src/lib.rs` ordering test to assert the full expected
  canonical variable-name sequence for normal and reversed Head domains.
  Removed only equality of two generated fingerprints; no fingerprint is
  claimed as an independent ordering oracle.
- Removed `gd-model/src/rolls.rs::mode_labels_round_trip_through_parse`:
  lost five label-to-parser round trips; parser accepted/rejected-token cases
  remain.
- Removed `gd-data/src/registry.rs::unpinned_message_names_the_repin_command`:
  lost test assertions on guidance wording, build IDs, repin command token,
  and `--plan`.
- Removed `gd-search/src/portfolio.rs::one_branch_matches_direct_uniform_search_path`:
  lost same-seed wrapper/direct evaluation-count and archive-hash parity plus
  reconciliation of wrapper classifications/allocator diagnostics against
  their own telemetry. No independently expected candidate or score existed.

The ledger cache roll-mode case is unchanged. Its independent fixture oracle is
available for a possible later simplification: existing ledger tests establish
600 fire hit for `(100 converted physical + 50 item fire) x 4`; its imported
case supplies 60 fire min/max from the slot map, deriving 640. Expected
nominal/imported/nominal values are therefore 600/640/600, while requests and
hits are cache implementation counters. This numerical inference follows the
existing fixture rule and `slot_flat_stats` imported-source behavior; it has
not been run as a new assertion.

Focused compile/test gates were not run by this source-only step. Rustfmt and
`git diff --check` passed. No game-data or live-evidence claim follows from
these synthetic inputs.

### Approved continuation before focused gate

Root approved four additional simplifications in the same source batch:

- Rewrote `gd-evaluator/src/ledger.rs::ledger_cache_nominal_imported_nominal_reproduces_the_same_ledger`
  as `ledger_cache_uses_the_expected_imported_roll_values`. It now asserts
  `final_per_type[Fire]` is 600, 640, then 600 for nominal/imported/nominal.
  The independent fixture arithmetic is documented above and elsewhere pins
  the nominal 600; 640 follows from imported fire min/max 60 plus the fixture's
  100 converted physical and 300% fire modifier. Removed only the nominal
  self-equality and 3-request/1-hit cache-counter assertions. The assertion is
  a per-type hit value, not DPS. It remains synthetic model arithmetic.
- Removed `gd-evaluator/src/cache.rs::work_meter_is_opt_in_and_cache_hits_reconcile`,
  `evaluator_timing_is_opt_in_and_counts_computed_work`, and
  `evaluator_timing_accumulates_across_workers`. Lost proof: WorkSnapshot
  fold requests=2/hits=1 matching CacheStats, imported-roll requests=2/hits=1,
  disabled/default/reset timing behavior, one StaticFold call and positive ns,
  and eight-worker FastScore call accumulation with positive ns. These are
  diagnostic counters/timing contracts, not evaluation-number or cache-key
  correctness oracles. Cache hit/miss identity tests remain.
- Removed `gd-rotation/src/lib.rs::execution_profile_one_is_exact_legacy_schedule_parity`.
  Lost default-config versus `rotation-perfect` cast-time and target-DPS
  equality across the wrapper path; this was synthetic equivalent-entrypoint
  parity with no independent schedule expectation.

`energy_per_cast_mode_is_identical_when_energy_never_binds` and
`filler_disabled_reproduces_the_pre_change_schedule_bytes` remain untouched:
the former has no independent schedule oracle identified yet; the latter has
more than wrapper parity because filler enablement also tests its effect on
the schedule. No blanket characterization is made for either case.

### Final approved rotation parity cuts

Root approved and this source batch removes those two tests:

- `gd-rotation/src/lib.rs::energy_per_cast_mode_is_identical_when_energy_never_binds`
  compared PerCast and AverageRate action vectors at 5, 30, and 61 seconds,
  and asserted no dry-out. Lost cross-mode parity over those durations; no
  independent cast-time/count oracle was asserted. The neighboring
  hand-derived cooldown and energy tests remain.
- `gd-rotation/src/lib.rs::filler_disabled_reproduces_the_pre_change_schedule_bytes`
  used a fixed cooldown-reset RNG seed and asserted disabled mode emits no
  filler, enabled mode emits some filler, and both runs retain identical cast
  timestamps. Lost the specific fixed-seed stream-parity check, which did not
  pin independent cast/filler timestamps. The adjacent filler-window test
  remains and keeps its independently derived nine-swing timestamp math.

No replacement parity unit tests were added. No production line changed.
Rustfmt and `git diff --check` passed; focused tests remain pending the owner
gate window.

### CLI helper and wording trims approved by root

Five CLI-facing test functions were removed, with one scope test reduced to
keep domain assertions:

- Removed `gd-cli/src/guide.rs::unknown_topics_are_none`, the only test in its
  test module. It asserted only that an unknown/empty topic maps to `None`;
  no help output or public guide command was exercised.
- Removed `gd-cli/src/main.rs::discover_rejects_removed_staged_flags`, which
  passed two historical flags into the Clap helper and asserted both errors.
  It produced no discovery behavior or output artifact.
- Removed `improve_only_parses_and_dispatches_narrow_paths`, which compared
  eight selector strings parsed through Clap/model helpers with expected
  private dispatch enums. Lost selector-to-enum table parity; actual selected
  narrow solver checks remain.
- Removed `improve_timing_absent_when_nothing_beats_the_baseline`. Its
  `seconds: 1` fixture comment said zero seconds, and all output assertions
  were conditional on an empty candidate list, allowing a passing test with
  no timing assertion.
- Removed `improve_without_only_is_deterministic_and_keeps_the_c1_alns_path`,
  which ran the same tiny fixture twice, compared generated `(hash, build,
  point)` tuples, and pinned `dispatch_path == "alns"`. It had no independent
  candidate/result oracle; ALNS remains a replaceable strategy.
- Reduced `optimize_scopes_have_exact_domains_and_labels` to
  `optimize_scopes_have_exact_domains`, retaining the independent exact
  subsystem/free-slot domain assertions for scopes 1–4 and removing only four
  hard-coded display labels.

No user-facing workflow behavior was replaced by a same-fixture subprocess
test. Actual user-control default evidence remains separate; no help-rendering
test existed in the current gd-cli source/integration tree. The source
annotations dropped by this batch are not coverage totals. No Cargo or runtime
gate was run; rustfmt and diff-check passed.

### Focused verification on integrated source `24270a1`

The trim worktree was clean and fast-forwarded to the integrated main source
before these gates. The following command completed with exit 0 in 18.87 s:

```text
cargo check --all-targets -p gd-cli -p gd-constraints -p gd-data -p gd-evaluator -p gd-model -p gd-rotation -p gd-search
```

It emitted dead-code warnings for
`gd-search/archive.rs::compact_from_entries`,
`gd-search/diverse.rs::{submit, submit_with_admission_timing, submit_with_writer}`,
and `gd-search/delta.rs::test_report_count` in the CLI test target. These
warnings were recorded without claiming they predated the current source.

Each of the following exact substring filters selected one test and passed
`1 passed; 0 failed`; no zero-match filter is counted as a pass:

```text
cargo test -p gd-model compute_sheet_matches_independent_expectations
cargo test -p gd-model mode_parse_accepts_cli_names
cargo test -p gd-constraints input_domain_order_does_not_change_canonical_variable_order
cargo test -p gd-evaluator ledger_cache_uses_the_expected_imported_roll_values
cargo test -p gd-evaluator fold_cache_does_not_share_roll_dependent_results_between_imported_roll_sets
cargo test -p gd-evaluator fold_cache_separates_nominal_and_imported_roll_values
cargo test -p gd-evaluator gear_skill_bonus_sums_its_equipped_layers
cargo test -p gd-evaluator same_shard_prefix_collision_alternates_snapshots_exactly
cargo test -p gd-rotation two_skill_rotation_matches_hand_computed_schedule
cargo test -p gd-rotation energy_per_cast_mode_stutters_at_dry_out_and_resumes_on_recovery
cargo test -p gd-rotation filler_fills_idle_windows_without_delaying_casts
```

For the evaluator package filters, its two integration tests were also
invoked and filtered out (`0 passed; 0 failed; 2 filtered out`); the selected
one library test passed on each invocation. This checkpoint is focused
compile/test evidence, not the final post-GUI integration gate.

### GUI presentation and scheduling test cuts

On the integrated `7597b5b` source, removed ten GUI unit tests from
`crates/gd-gui/src/main.rs`:

- `freshness_requests_coalesce_and_run_on_a_worker_thread` and
  `coalesced_results_check_upgrades_a_pending_search_check` pinned scheduling,
  thread placement, and coalesced-action bookkeeping. Source freshness,
  stale-state, and typed provenance checks remain; no real public GUI flow was
  proven by these synthetic task closures.
- `unchanged_owned_source_check_keeps_catalog_without_reloading_it` asserted
  that one prepared source stamp preserves one catalog fixture. The independent
  source-stamp/content-change, stale-source, and lock-scope checks remain. It did
  not prove a full public refresh flow.
- `plot_point_tolerance_rejects_distant_clicks` pinned hit-tolerance geometry.
- `required_item_preview_uses_the_existing_name_match_rule` pinned three
  strings against the same name matcher used by the control.
- `skill_icon_lookup_uses_the_raw_dbr_reference_and_normalizes_the_arc_entry`
  and `item_icon_paths_match_items_archive_entries` pinned path normalization
  helpers, not rendering from an installed archive.
- `paperdoll_positions_cover_each_equipment_slot_once` pinned static layout
  geometry; `whole_slot_lock_accessible_names_are_unique_and_nonempty` pinned
  labels. The manual GUI workflow remains required for layout and accessibility
  acceptance.
- `selector_suggestions_are_valid_canonical_grammar_entries` compared the
  catalog and suggestion helpers against the same private parser/formatter.
  Independent selector grammar and domain checks remain.

Also removed the now-unreferenced cfg(test) getter
`gd-search::delta::test_report_count`. The report counter static and
`note_report_created` hook were left intact. No production behavior changed.
This adds ten test-function removals to the reviewed unit-test trim; it does not
turn the remaining GUI checks into public-workflow evidence. Source-freshness,
save integrity, tex decode bounds, and typed lock/provenance checks remain.
Manual GUI workflow acceptance remains a separate proof obligation.

Focused post-cut checks on the integrated `7597b5b` source:

```text
cargo fmt --all -- --check                         PASS
git diff --check                                   PASS
cargo nextest run --release -p gd-gui --all-targets PASS: 49/49, 0 skipped
cargo clippy -p gd-gui --all-targets               PASS with warnings
```

The GUI release run selected one test binary and 49 tests after these ten
removals; it does not exercise the desktop workflow. Clippy reports
`skill_icon_archive_entry` and `item_icon_archive_entry` dead after their
normalization tests were removed, plus `layer_selector_part` and existing
complexity/argument/test-fixture style warnings. Those functions were left in
place because production cleanup is outside this batch. The `gd-search` dead
code warnings from the prior focused check also remain outside this change.


## Final post-trim workspace gate — failed/incomplete

The final gate ran from the main checkout against Rust source `18e0117`; the
current integrated documentation head is `55e745d`, with no intervening Rust
source changes. This distinction matters: the result is for the same 83-cut
source now integrated, but is not a clean final-green checkpoint.

Required live-data preflight found the CrossOver installation database and it
was unchanged by the run. `database.arz` SHA-256 before and after:
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6`; size
58,546,766 bytes; mtime `2026-09-02 17:54:11 WEST`. Test provenance reported
build `steam-build-24825149`, executable SHA-256
`5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e`, and data
fingerprint `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.

Gate results:

- `cargo fmt --all -- --check` — passed, exit 0.
- `git diff --check` — passed, exit 0.
- `cargo clippy --workspace --all-targets` — exit 0 with warnings; not a
  warning-free or strict-Clippy pass. Raw log: `/tmp/gdmm-m50-final-clippy.log`.
  Warnings included evaluator 20 library/20 test-target, search 22/33, CLI
  9/11, session 3/4, app 2/4, GUI 6/12, plus model 1 and constraints 1.
- `cargo test --doc --workspace` — exit 0 across ten doc-test binaries, but
  zero doctests executed (`0 passed; 0 failed; 0 ignored` in each binary).
  Raw log: `/tmp/gdmm-m50-final-doctest.log`.
- `cargo nextest run --release --profile full --workspace --all-targets` —
  failed. Nextest discovered 1,272 tests across 27 binaries; summary was 121
  passed, six failed, two skipped, with 1,145 not run after fail-fast. Raw log:
  `/tmp/gdmm-m50-final-nextest.log`. This is not a full passing suite.

The six failures and their current source-level disposition are:

1. `gd-cli::explain_honesty::explain_round_trip_honesty_on_the_devotion_layout_fixtures_live_data`
   (`crates/gd-cli/tests/explain_honesty.rs:99`) failed on the first fixture,
   `fixtures/devotion-layout-A.json`, with `round-trip honesty failed`. Fixture
   B was not reached; the retained CLI output clipped the underlying detail.
2. `gd-cli::gear_swap::gear_swap_sweeps_the_owner_sorcerer_against_imported_inventory_live_data`
   (`crates/gd-cli/tests/gear_swap.rs:69`) failed after `inventory-build`
   succeeded; the `swap` command returned failure, but nextest's captured
   output clipped the underlying message. Inputs were
   `fixtures/acceptance/sorcerer_ZP4m7YGZ.json` and
   `fixtures/import/owner_60420b38.gdc`. The checked-in save is frozen fixture
   evidence, not a current owner-source claim.
3. `gd-cli::warmstart::init_build_seeds_alns_restart_zero_and_saves_a_valid_spec_live_data`
   (`crates/gd-cli/tests/warmstart.rs:91`) passed its status, warm-start, and
   seeded-restart assertions, then failed to read the expected `--save` file
   (`No such file or directory`). Production only writes that file when the
   result has a first build; the exact failing condition remains for a
   standalone reproduction.
4. `gd-cli::bin::gd_cli::fuzz::tests::fuzz_invariants_game_data_live_data`
   (`crates/gd-cli/src/fuzz.rs`, around line 2045) panicked at
   `crates/gd-model/src/vocab.rs:31:20`: index 3 into an empty vocabulary.
   The randomized live-data corpus covers multiple invariants and self-parity
   paths; no seed or caller input was captured, so the precise triggering stat
   remains unresolved. `StatVocab::name` is unchecked. No production fix or
   fixture change is included here.
5. `gd-cli::bin::gd_cli::fuzz::tests::fuzz_pinned_ledger_provenance_modifier_level`
   (`crates/gd-cli/src/fuzz.rs`, around line 2020) unwraps an invalid test
   fixture whose main skill is passive `records/skills/playerclass02/blastshield1.dbr`
   at rank 10. Current typed role validation rejects passives as main actions
   before the intended ledger source-sum assertion. Preserve the integrity
   proof goal, but do not weaken the validator or repin the expected output to
   make this fixture pass.
6. `gd-cli::explain_honesty::explain_round_trip_honesty_on_every_archetype_fixture_live_data`
   (`crates/gd-cli/tests/explain_honesty.rs:83`) failed on
   `fixtures/archetypes/retaliation.json`; later archetypes were not reached.
   The helper retains stdout but discards stderr, so the underlying failure
   detail is absent from the nextest log. These round-trip tests check report
   and incremental-vs-full behavior, not independent numerical game truth.

The source scan found two `#[ignore]` tests, consistent with nextest's two
skips: `gd-cli::funnel::funnel_full_matrix_live_data` (long-running full-matrix
coverage) and `gd-evaluator::devotion_signature` (manual release
microbenchmark). The profile does not run ignored tests. Optional owner-save
and transfer test paths that can print `SKIP` then return cannot be classified
as executed or skipped from this captured nextest output: output is captured on
pass. Those paths remain unproven; do not count them as passing live-data
coverage.

Raw logs are retained at the paths above. This record summarizes observed
results; no failure was repaired, suppressed, or repinned in this checkpoint.

## Mechanics-matrix generator scope inspection

`crates/gd-cli/src/main.rs::mechanics_matrix` builds rows from `MECHANICS`, the
current field-coverage audit, repository test names, fixture tags, and capture
states. It has no row-level source/caveat metadata for conversion provenance
or engine-only references, and no mechanism that preserves the authored
`combo-charge pool` row. Regenerating the document therefore broadens several
accepted caveats and loses the charge row. The root rejected that generated
matrix; the accepted `docs/mechanics-matrix.md` remains unchanged.

Proposed docs-only alignment for review, with no generator edit yet: either
(a) keep generation limited to mechanically sourced columns and append the
four accepted conversion explanations plus the combo-charge row as a clearly
marked authored supplement after generation, or (b) add explicit typed row
metadata for curated source references/caveats and the engine-data reference,
then render those fields verbatim. Option (a) is smaller and avoids pretending
that inferred audit/test/tag columns establish conversion mechanics. In either
case preserve the accepted distinctions: direct main-skill-record conversion
is the only tested local path; linked tree/item modifiers and transmuters are
separate, untested sources; targeted item-skill modifiers follow the local
path; converted percentage routing for linked modifiers remains an open
implementation gap; and combo-charge consumer damage/static scoring remain
unsupported. Do not regenerate or commit until root approves a specific
scope.

## Focused live-data fuzz backtrace and test-fixture correction (verified)

On clean source `b73c09e`, the single-test command
`GDMM_REAL_TEST=1 RUST_BACKTRACE=1 cargo nextest run --release --profile full -p gd-cli --bin gd-cli fuzz_invariants_game_data_live_data --no-capture`
selected exactly one test (135 filtered/skipped) and failed in 8.50 seconds.
The raw trace is `/tmp/gdmm-m50-fuzz-invariants-backtrace.log`. The panic was
`index out of bounds: the len is 0 but the index is 3` at
`crates/gd-model/src/vocab.rs:31`, with this caller chain:

```text
gd_model::skills::main_action_role
gd_evaluator::build::Evaluator::main_action_role
gd_app::validate_main_action
gd_app::parser::parse_build_spec
gd_cli::fuzz::tests::fuzz_invariants_game_data_live_data
```

Source inspection traced this path through `check_spec_round_trip`: it passed a
fresh empty vocabulary with cloned class trees whose stat indices were built
from the live model vocabulary. Main-action validation dereferences those
indices. The test emitted no seed or generated spec; this is a test-fixture
vocabulary mismatch, not evidence of a game-data numeric mismatch. No
`StatVocab` fallback or production behavior was changed.

The source-only correction is in `a3dca96`: `check_spec_round_trip` clones
`ctx.model.vocab` to keep the vocabulary and cloned trees in the same index
domain. The historical DA test was renamed to
`ledger_provenance_conserves_full_build_da_with_allocated_modifier`; its fixture
selects the already-invested `canisterbomb1.dbr` (rank 3) as main action and
retains its Blast Shield passive/modifier allocations. It uses a model
vocabulary clone and the assertion describes the current conservation
contract. Historical regression narrative and old numeric totals were removed;
no current exact DA value was pinned. The per-source sum-versus-full-build
integrity assertion remains.

On the synced trim branch `28a0c2e` (fuzz correction `a3dca96`; CLI guard
`8531dc9`), both approved full-release focused filters passed with installed
game data:

- `GDMM_REAL_TEST=1 RUST_BACKTRACE=1 cargo nextest run --release --profile full -p gd-cli --bin gd-cli fuzz_invariants_game_data_live_data --no-capture` — 1 selected, 1 passed, 0 failed, 135 filtered out; 40.083 s. The corpus reported incremental/roundtrip/hash/equip/source=31, mutation-sequence-parity=25, static-vs-rotation=25, explain-ablations=1, search-output-validates=1. Log: `/tmp/gdmm-m50-fuzz-invariants-after-vocabfix.log`.
- `GDMM_REAL_TEST=1 RUST_BACKTRACE=1 cargo nextest run --release --profile full -p gd-cli --bin gd-cli ledger_provenance_conserves_full_build_da_with_allocated_modifier --no-capture` — 1 selected, 1 passed, 0 failed, 135 filtered out; 7.915 s. Log: `/tmp/gdmm-m50-ledger-da-conservation-after-fixture-fix.log`.

These focused results verify the vocabulary alignment and current fixture's DA
sum-conservation assertion. They do not establish an independently correct
absolute DA number or turn the test into an independent combat oracle. No new
fuzz failure or invalid generated main action was observed in this corpus run.

## Standalone CLI failure reproduction and save-boundary repair

The four CLI failures were reproduced with the fullgate release binary
`target/release/gd-cli` (SHA-256
`2bf6c59e30d61b09ddc5fd301b2757ba03fc9b0d19a374bdf4e644e51bcd3254`) against
Steam build `24825149` and data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`. Complete
stdout and stderr are retained under
`/tmp/gdmm-m50-cli-triage.20BZnT`.

`explain devotion-layout-A.json` exits 1 because its Grenado main action has no
effective rank; the fixture specifies that main action but has no skill
allocation. The retaliation archetype exits 1 because Cadence has no equipped
compatible main-hand weapon; it allocates Cadence and Counterstrike but has no
Main Hand gear. Both failures occur at main-action validation before the
incremental/full ablation comparison. Their checked-in fixtures remain
unchanged here.

`inventory-build` for the copied owner save exits 0. `swap` exits 1 because
save bag 1, index 11 contains unresolved base record
`records/items/crafting/blueprints/relic/craft_relic_d021.dbr`, reported absent
from the item database. The original and copied save both retained SHA-256
`60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952`. This
reproduction establishes the resolver refusal; it does not establish whether
that source row should resolve as an item.

The warm-start command exits 0 after its 3-second budget, 24,763 evaluator
requests, two ALNS iterations, and zero accepted moves. It reports one seeded
restart, returns no build heading, and leaves the requested output absent. The
scalar CLI prints its saved-build hint before checking for a result, then only
writes under `outcome.builds.first()`. Thus an empty outcome currently reports
success without a requested artifact. The INTERACTION repair handles an empty
result before any write: with `--save`, it returns an error and preserves an
existing file; without `--save`, it reports that this bounded run returned no
build and exits normally. The warm-start integration check no longer treats
restart counters as correctness; it checks a saved spec through the inverse
parser and public build validator when a result exists, or checks nonzero
no-result status and sentinel preservation otherwise. It does not require a
particular result under the short search budget and does not change search
behavior.

Focused verification on the changed source passed:

- `cargo nextest run --release -p gd-cli --test warmstart --profile full` —
  1 passed, 0 skipped. The passing test validates either a saved centrally
  valid build or the explicit no-result/sentinel-preservation branch. Nextest
  suppressed stdout from this passing run, so the selected branch is not
  recorded separately.
- `cargo fmt --all -- --check` and `git diff --check` — passed.
- `cargo clippy --release -p gd-cli --all-targets` — exit 0 with warnings,
  including 9 warnings on the CLI binary target; this is not a strict or
  warning-free Clippy pass.

The full post-trim workspace gate is still a separate pending checkpoint; it
was not rerun for this focused INTERACTION change. This evidence does not claim
that the previous full-workspace failures are resolved.

## Selected-action fixture legality and output-gold disposition

The live `explain` loop uses internal fixture inputs, not source captures, for
the two Devotion layouts and most archetypes. The Devotion layouts originated
in M19 and now allocate one hard point to Grenado because both name it as the
selected action. The WPS archetype uses the installed Store's canonical native
default action path in both its spec and evaluation row. The previous
`defaultwpbasicattack.dbr` path was not the native record identity registered
by the model. The valid equipped sword and the authored WPS rule remain the
same: at these allocations 26% + 26% = 52%, leaving 48% for the basic attack.
This is a rule-level statement; the attack-dump capture remains outstanding.

The Retaliation archetype now includes a compatible Main Hand record because
Cadence's selected weapon-pool action requires one. A bounded current Store
`map-tags` lookup resolved the exact path
`records/items/gearweapons/swords1h/a10_sword001.dbr`, with no missing path.
Store provenance was Steam build `24825149`, fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, and root
`database.arz` SHA-256
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` before
and after the read. The item is `WeaponMelee_Sword` using
`database/templates/weapon_sword.tpl`, Common, level 59, with base physical
damage 54-89 and base attack speed -2%. The exact Store response had SHA-256
`d0678a99129478b01e4a4f739f5f6b98325b02b490a79ca70712596ca3778769`; the
request SHA-256 was
`e3599d7d91571c404859ad2349f10c74fdfb9d439c4e53fe0030979589db0277`. The
typed gear parser maps that class to Main Hand, and `records/items/` is the
player item namespace. This lookup is primary Store evidence, not a captured
game character or an in-memory `ItemDb` assertion. The record has no nonzero
retaliation fields.

The old WPS and Retaliation numeric rows were evaluator predictions, not
independent numerical oracles or captures. Their original fixture SHA-256
values were `61b878f38be64b63ccc73f46552baae3ad593a4f150d1e1a8c3d4e524e2c591c`
(WPS) and
`6ba2dded712d8d7eb5ad9e662306e09551e8c6fdfcfe01d8675a5896708261a9`
(Retaliation). The old WPS prediction was per-hit 137.9, rate 1.47, and DPS
223.4; its only independently stated rule is the 52%/48% WPS distribution.
The old Retaliation prediction was per-hit 734.7, rate 1.5, retaliation DPS
1250.4, and total DPS 2465.1 under the fixture's assumed 1.0 incoming
attacks/second. Adding the sword changes Cadence's weapon input, so its old
per-hit, rate, and total DPS values cannot stand as expectations for the new
fixture. The rule-level scenario assumption remains; the retaliation sheet and
Counterstrike tooltip capture remain outstanding. No output was re-pinned.

Both rows use the existing
`{"status":"unresolved-on-steam-build-24825149"}` marker under `expected` and
`expected_by_build`. The archetype harness reports unresolved rows as
unverified problems; this is an explicit remaining oracle gap, not a passing
numeric regression result. The `run_archetypes` comparison remains separate
from `explain` incremental/full-fold honesty.

The `retal-real` and `dar-real` confidence manifests no longer label these
unit-output rows `capture-calibrated`. The same demotion applies to the DAR and
attack-speed rows whose fixture says the in-game tooltips await capture.
Capture-calibrated conversion entries with no evidence in these two manifests
were also demoted to `evaluator-only`. The Grenado manifest also claimed a
verified skill-damage capture and capture-calibrated cooldown/conversion rows,
but its cited M4 capture artifact is absent; its locked rank-16 row is an
evaluator prediction. Those rows are now `evaluator-only`. The pet manifest's
pet-stats row already had that level, but cited its own locked fixture row as
evidence; that self-reference is removed. The Grenado fixture records a claimed
rank-26 tooltip range of 2,475-2,955 physical and a model average of 2,715;
the current internal rank-16 fixture row predicts 1,552.5 per hit. The cited
M4 capture artifact is absent, so neither statement is current capture proof.
The pet fixture cites `fixtures/captures/sorcerer-lvl100/pet-briarthorn-16.json`
and build 24619876, but that path and the `fixtures/captures/` directory are
absent. It records an innate tooltip of 176-223 physical, 123 bleed/s, and 445
retaliation, plus a model scaling explanation; these remain historical authored
observations/hypotheses, not verified capture facts. No pet formula or fixture
primitive values were changed.

The `rotation-real` manifest had the same unsupported basis: its
`multi-skill-rate` level cited the locked `rotation.json` output, its
`cooldown-casting` level cited the absent M4 tooltip capture and a locked
Grenado row, and its `conversion` entry had no evidence. These three mechanics
are now `evaluator-only`; the rotation fixture's expected values remain
historical evaluator output and were not changed or promoted to game evidence.

The underlying model outputs and confidence gates were not changed. The
instance definition hashes cover each instance JSON, including its confidence
declaration; they do not transitively hash the referenced fixture file. The
post-edit hashes are `005ac130506a3b921ed7ed6c377a6549225a8331bc8239d8ac3b816270739261`
for `retal-real`, `c6a33b79022698c364bc795e8b80d74e20a92b668fabb2a3a06a56766a24abd5`
for `dar-real`, `97c805916bab4f62bad832396fb22f90b1347244a0eee55d46aff7731da65250`
for `grenado-real`, and `ebc395753cf5fae8e7624fcf8a8101f294549a6c7c9b73e74b9d6522d789960a`
for `pet-real`, and `c3bca0c00fc35b8fc613ec80284f5885fd9214e2711bd80b3555edbb39d266dc`
for `rotation-real`. The corresponding post-edit fixture hashes are
`12bba91986a0aeeaeaa87aa0908ec0bbfbd1aaca5f62ff3a2773b991484a851e` (WPS),
`971890a5a50ddc1db69461c24d7466ea2c6d9d549be1f5dd430b94179aaff451`
(Retaliation), `5711fa589534df61041a458f56ce96d73e1ccee74005c8399d6be503c2995f7e`
(Devotion A), and
`8a3c0e8fe4398ed8b4c24c34a0da2b1fccf7e6ad65cb306c0f13f421612186d4`
(Devotion B). These are definition/input identities, not combat-oracle
upgrades.

## Mechanics-matrix generator alignment and current-data regeneration

Source commit `daa3d3e` narrows the four conversion descriptions to the
accepted direct-main-record test scope and linked-modifier unknowns, links the
official Crate Combat Guide, and adds the modeled combo-charge row. The row
lists only `skillComboChargeLevel` and `skillComboChargeDuration` as DBR fields;
`skillComboChargeMultipliers` is identified as an engine reference. Combo
charge has no capture state because the existing protocol has no directly
arbitrating state for this mechanic. No generation logic, classification
status, evaluator behavior, or numeric rule changed.

`cargo fmt --all -- --check` and `git diff --check` passed.
`cargo check --release -p gd-cli --all-targets` passed with two existing
gd-search dead-code warnings. `cargo clippy --release -p gd-cli --all-targets`
exited 0 with warnings (including 9 on the CLI binary and 11 on its test
binary); it was not a strict or warning-free Clippy pass.

The generated document was refreshed with:

```text
cargo run --release -p gd-cli -- dev mechanics-matrix --output docs/mechanics-matrix.md
```

The game-data provenance was Steam build `24825149`, executable SHA-256
`5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e`, and data
fingerprint `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
The root `database.arz` SHA-256 before and after was
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` (58,546,766
bytes; unchanged mtime `2026-09-02 17:54:11 WEST`). No save or game file was
written.

The regenerated matrix has 40 rows and 35 pending capture states. It reports
`skillComboChargeLevel` as unsupported in 37 records and
`skillComboChargeDuration` as unsupported in 32; the multiplier reference is
not emitted as a DBR field. The conversion rows retain the agreed guide link,
source distinctions, and test limits. The fresh coverage audit also changes
several counts from the prior checked-in matrix; `retaliationGlobalChance` is
now reported as not in data by this audit rather than the old six-record count.
These are current audit outputs, not semantic/evaluator repins. The output
retains the linked tree/item percentage-routing gap explicitly.

A second render using the just-built `target/release/gd-cli` to
`/tmp/gdmm-m50-mechanics-matrix-recheck.md` compared byte-for-byte equal to the
checked-in matrix. Both document SHA-256 values are
`6c0a4cbf310dba28004f1dc3666e451b31022b1dc245f035bb4f1c67d2421118`; the CLI
binary SHA-256 is
`64d8b11ea8046a51645fc0defe8ddd37dbc322307fa843de0f0b5deea735c41c`. Logs:
`/tmp/gdmm-m50-mechanics-matrix-scoped-generation.log` and
`/tmp/gdmm-m50-mechanics-matrix-recheck.log`.

This scoped CLI gate and matrix regeneration do not resolve the failed
full-workspace gate recorded above; no full suite was run here.

## Owned artifact-formula classification review

Commit `9b3348795f7d6c33869ef1601d193a88ed850bf3` adds the Store-derived
`KnownNonGearKind::ArtifactFormula` classification for exact
`ItemArtifactFormula` records. This is a `MODEL` change. It also changes
physical-pool admission for inventories containing those rows: the recipe is
excluded as a known non-candidate while the remaining resolved gear can enter
the candidate pool. Record this as `SEARCH_COVERAGE` admission behavior; the
change does not add the crafted target to ownership. The test confirms that
the target relic remains a gear record but is absent from the owner snapshot.
Evaluator values, ranking, gear legality/policy, persistence schema, and Store
fingerprint are unchanged.

The focused installed-data integration check uses the immutable owner save
fixture. It asserts the recipe row's source identity (save SHA-256
`60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952`, bag
1/index 11) and seed `1307993131`; verifies the recipe is
classified outside `ItemDb::by_path`, the target relic remains gear, and no
target row is introduced; then resolves the serialized snapshot and checks
that ordinary gear remains candidate-eligible, the recipe is a typed known
non-candidate, unresolved rows remain empty, and all physical rows and source
fingerprints survive snapshot reconstruction. The public `swap` command then
consumes that envelope and reports zero unresolved rows. The source-level
unknown/missing-record branch remains fail-closed. This is fixture evidence,
not current owner-save evidence; the test checks the recipe and target paths
separately and does not verify their recipe metadata link. Its CLI assertion
does not independently inspect detailed candidate output; those checks use
the production collection and physical-pool resolver APIs.

The focused physical-pool test and this installed-data test were reported as
1/1 passed; the latter took 19.04 seconds. Focused Clippy was reported exit 0
with warnings. These counts are prior-reported here; raw logs were not
available during the read-only review. No test or compile gate was run for
this review. The integrated devotion fixture check was worker-reported from the
debug profile as 1 passed, 0 failed, 0 ignored, and 2 filtered in 156.58
seconds. No raw log file was retained; the worker transcript is the only
record. A debug archetype sweep was stopped before its final summary, so no
pass count or numeric calibration claim is made. The full release-profile
workspace gate on the integrated current source remains pending; the earlier
fail-fast counts above are not a current failure inventory.

## Current checkpoint index — 2026-10-09

The pending-state note above records what was known when it was written. The
current-main full release-profile gate has since completed on source
`7897477137c41b4370f36ff1f9f6a4a22f70f81c`: 1,272 tests ran, 1,255 passed,
17 failed, and 2 were skipped; nextest exited 100. Use
[`final-workspace-gate-2026-10-09.md`](final-workspace-gate-2026-10-09.md)
for the current failure names/errors, before/after input hashes, optional skip
disposition, and exact command/output log path. No native GUI package was
built after this failed gate.

## Current CLI fixture repair and selected-action ledger coverage

The integrated CLI source changes are commits `01fa1e9`, `e1cf693`, and
`584fbf6`. Two low-signal tests were removed:
`explain_imported_rolls_keep_the_nominal_ablation_contract` only echoed the
`Nominal` mode passed directly to a session helper, and
`execution_matrix_json_contains_all_profiles_and_metrics` checked
presentation shape/types without an independent metric oracle. The
hypothetical no-pool test remains under the name
`hypothetical_tradeoff_accepts_no_item_pool`; its assertion now proves only
that the operation accepts a missing physical item pool. It does not claim
that a mutable gear candidate was found.

The shared tiny CLI baseline now allocates rank 1 in its fake attack skill.
The synthetic model gives its two mastery records distinct paths from that
attack skill. Before the latter correction, policy compilation correctly saw
two different baseline pins on one fabricated path: `Exact(0)` for the class
mastery bar and `Exact(1)` for the allocated skill. This was a test-model
identity collision, not a production policy change. The fixture remains level
100, has mastery bars `[0, 0]`, and the fake skill's absent
`skillMasteryLevelRequired` metadata defaults to zero. No policy pins or
production validators were changed.

The first focused release attempt, against the rank-1 fixture before mastery
paths were separated, is retained at
`/tmp/m50-blueprint-cli-focused-01fa1e9.log`: 12 selected, 2 passed, 10
failed, and 198 filtered. Nine failures reported the `Exact(0)`/`Exact(1)`
collision. The survival-floor test failed its expected-message assertion;
its actual earlier error was not printed, so that cause is not independently
verified. This failed attempt is not counted as proof.

After correcting the synthetic mastery identities, the focused release CLI
selection passed 12/12, with 198 filtered, in 0.299 seconds after the release
binary build. The exact output is retained at
`/tmp/m50-blueprint-cli-focused-rank1-distinct-mastery.log`. It covers addon
layer isolation, no-op/source metadata, selector dispatch and locks,
no-item-pool acceptance, owned-source fail-closed behavior, and the survival
floor diagnostic. `cargo fmt --all -- --check` and `git diff --check` passed.

The ledger change uses the existing selected-action resolver for the two
main-action lookups in ledger construction and capture. Allocated skills and
modifier lookups remain tree-only. The existing ledger decomposition,
reconciliation comparison, and tolerance are unchanged. This extends ledger
diagnostic coverage to already-supported native default and item-grant actions;
it does not change evaluator values or combat mechanics. Relevant contracts
are `INV-SEM-01` and `INV-EVAL-02`. Its impact is `INTERACTION`/`EVIDENCE`
diagnostic coverage only: evaluator semantic version, benchmark identity,
ranking, search coverage, and persistence/cache identity are unchanged.

The installed fresh/cache test
`cached_store_load_matches_fresh_parse_on_real_data_live_data` passed 1/1 in
10.328 seconds under the release `full` profile; 209 tests were filtered. The
raw log is `/tmp/m50-blueprint-cache-ledger-release.log`. It recorded Steam
build `24825149` and data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`. The test
ran a cache-miss fresh parse and a cache-hit load, then compared Store and
provenance, acceptance evaluation, audit fields, and archetype rows. The WPS
default-attack ledger check now completes on both paths. This is ledger
consistency and cache-parity evidence, not a combat calibration or owner
capture.

These two removals, together with the separate pet-search smoke-test cut in
`5dc3eb4`, bring the integrated approved cut count to 86. That pet cut's full
gate disposition remains pending; no standalone pass is claimed here. No full
workspace gate has been rerun after these changes; the integrated full release
gate remains pending the other source work and final checkpoint.

## Session boundary focused repair — 2026-10-09

The release-profile test
`gd-session::tests::discover_operation_runs_through_identity_preserving_boundary`
was changed to remove comparison against a second one-second run of the same
diverse-search implementation. That comparator produced different shared
insert counts (6 versus 7) under wall-clock stopping, while asserting parity
between two runs of the same algorithm supplied no independent oracle. The
test now exercises one real `EvaluationSession::discover` call and retains an
explicit nonempty archive witness, the literal runtime fingerprint
`0x12345678`, frozen attributes and imported-roll conservation for each returned
build, and mismatched roll, target, and policy rejection checks. A redundant
`attempts > 0` counter assertion was then removed because the nonempty witness
already establishes useful output. No production code or timeout changed.

The focused release-profile selection passed 1/1, with 11 filtered, in 1.00
seconds; the captured output is `/tmp/gdmm-m50-session-discover-focused-0cc6177.log`.
This ran on source commit `0cc6177`; the subsequent removal of the redundant
counter assertion is commit `3b44803` and was not rerun independently. The
test uses a synthetic archive-front fixture and the actual session/search
path. It proves session-boundary identity, policy, and imported-roll
preservation for the fixture, not installed-game behavior or combat
calibration. The earlier full-gate mismatch remains preserved in
`final-workspace-gate-2026-10-09.md`; the full release workspace gate has not
yet run on the corrected source.

The same fixture sets `SearchConfig::budget_evals` to 100, but this ordinary
`session.discover` route does not supply custom chains. In
`crates/gd-search/src/diverse.rs:1583-1588`, `base.budget_evals` is forwarded to
each chain only when `custom_budget` is true; otherwise each chain receives
`None`. The one-second `base.timeout` remains active for this route. This is a
path-specific evaluation-budget forwarding gap in ordinary diverse search,
not evidence that every search mode ignores evaluation caps. It needs a
separate production preflight; no budget behavior was changed here. The
session test repair is `INTERACTION`/`EVIDENCE`; evaluator numbers, legality,
policy, ranking, persistence identity, and search coverage are unchanged.
