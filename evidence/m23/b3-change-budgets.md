# M23 B3 baseline-relative change budgets

Status: implemented on `m23/b3-change-budgets`. The worktree has no commit for
this task.

## Contract

The compiled policy stores an immutable structural `Build` as its baseline.
The baseline is separate from `SearchConfig::baseline` and from a warm-start
or an ALNS incumbent.

Every candidate is compared with that original baseline. The search does not
use operation count or accumulated mutation cost.

The eight domains are:

- gear base changes: changed canonical equipment slots;
- component changes: changed canonical component slots;
- augment changes: changed canonical augment slots;
- skill points moved: one half of the hard-point L1 distance, including the
  mastery bars and the implicit unspent pool;
- attribute points moved: one half of the attribute-distribution L1 distance;
- devotion stars different: the symmetric difference of canonical final star
  sets;
- constellations different: the symmetric difference of explicit completed
  constellation sets. This is intentionally not inferred from stars. A
  star-only and a constellation representation can have equal star distance
  but different constellation distance.
- added buttons: candidate button count above the baseline button count.

The policy counts native button metrics and evaluator-resolved item, affix,
component, augment, and set grants when the search checks added buttons.

## Enforcement

`CompiledBuildPolicy::is_valid` rejects a full candidate before acceptance.
The same gate protects coordinate results, ALNS acceptance, normal archive
insertion, shared archive insertion, target-cell reseeding, and final output.
Evaluator-granted buttons are resolved before the gate. The optimize path
checks the gate before it accepts an addon or relic pick.

The partial policy gate counts only committed gear-map entries. An omitted
baseline slot is not a change while a gear beam is still building a prefix.
The complete candidate always uses the full baseline distance.

Frozen policy domains remain authoritative when a budget is nonzero. A frozen
slot or domain cannot consume a budget by changing. Whole-slot freeze includes
the base item, component, augment, and relic bonus. Bounded coordinate and
ALNS runs seed from the immutable baseline when no initial build exists.
Repair allocators use candidate checks or rollback before replacing a legal
incumbent. A budget without a baseline fails closed during policy compilation.

No-policy searches keep the existing hot path. They do not clone a baseline
or calculate a distance.

## Tests

The model tests cover exact within-limit and one-over-limit distances for all
eight domains. They cover the implicit unspent skill bucket, mastery movement,
a baseline-to-far-to-close path, mixed star and constellation normalization,
strict explicit constellation distance, evaluator button accept/reject, and
relic freezing. A frozen domain rejects a changed candidate with a nonzero
budget.

The search tests use a real fixture with two mutable gear slots, alternative
items, a set repair, and a strength-gated item. The fixture covers set repair,
joint attribute-plus-gear repair, coordinate search, ALNS search, warm-start
fallback, and diverse target reseed. It checks nonempty results, archives, and
both shared archive views. With `max_gear_base_changes = 1`, a two-slot
proposal is rejected and a one-slot repair remains legal.

The ALNS test runs iterations and generates candidates without an initial
build. It records rejected proposals and keeps the legal incumbent unchanged.
The controlled ALNS sequence then rejects a real two-slot proposal and accepts
a later one-slot proposal through the same policy gate and controller
acceptance path. The real-fixture ALNS run records use of both set completion
and joint attribute-plus-gear repair operators. The affix test applies
parallel picks plus a relic pick, then rejects the complete candidate when an
evaluator-granted button exceeds its budget and rolls back the whole phase.

Focused checks completed after the correction pass:

```text
cargo test -p gd-model build_policy::tests -- --nocapture       # 60 passed
cargo test -p gd-search alns_change_budget_rejects_out_of_budget_proposals_without_state_leak -- --nocapture
cargo test -p gd-search controlled_alns_rejects_two_slot_then_accepts_one_slot_proposal -- --nocapture
cargo test -p gd-search coordinate_repairs_keep_results_and_archive_within_one_gear_change -- --nocapture
cargo test -p gd-search over_budget_warm_start_falls_back_to_the_structural_baseline -- --nocapture
cargo test -p gd-search real_two_slot_budget_fixture_covers_set_joint_coordinate_alns_and_reseed -- --nocapture
cargo test -p gd-search affix_phase_rolls_back_when_an_evaluator_grant_exceeds_the_button_budget -- --nocapture
cargo test -p gd-search freeze_all_policy_runs_coordinate_and_alns_without_bypass -- --nocapture
cargo test -p gd-search component_and_augment_freezes_are_independent_in_destroy_and_scan -- --nocapture
cargo test -p gd-search target_cell_reseed_keeps_compiled_policy_legal -- --nocapture
cargo fmt --all -- --check
```

`cargo affected status` selected 330 tests from the stored coverage database
(254 affected and 76 new). The nextest profile ran 269 tests. It passed 268
tests and failed only the known coverage timing case
`add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete` after 120.888
seconds.

## Final Wave 2 branch gate

The final branch gate completed with these results:

- formatting passed;
- clippy passed with the same eight known warning locations; no B3 warning
  remains;
- fast tests: 733 passed, 63 skipped;
- full tests: 792 passed, 14 slow, 4 skipped;
- workspace doc tests: 0 passed, 0 failed;
- strict installed-data audit: failed with the documented P0-D2 contract
  debt, which is expected for this branch.

The strict audit found 30,062 unclassified record-field pairs across 335
distinct fields. It also found one explicitly unsupported debt field on 102
records. This debt was not hidden or mass relabeled. It remains documented
P0-D2 contract debt and is outside the B3 task scope.

The full Wave 2 branch gate is complete. The known coverage timing failure
above remains a separate affected-run timing issue.

## Risks

The policy compiler stores a cloned baseline only when a compiled policy is
used. Direct policy literals with a non-empty budget must provide `baseline`.

The model distance API has no evaluator context. The search adds
evaluator-resolved grants for the added-button domain at the central gate. A
partial gear beam uses committed slots; complete candidates use the full
baseline distance.
