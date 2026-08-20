# M23 Wave 5 Pareto implementation

## Implementation map

The existing archive remains the owner of epsilon cells and dominance.
`FrontierSchema` adds a typed projection layer in `gd-search::archive`.
It validates two to four unique axes, canonical direction, positive finite
epsilon, and metric availability. `ArchivePoint` keeps its eight legacy
values and carries an optional projection. A point without a projection uses
the old path.

The projection reaches ordinary archive insertion, improvement fronts,
shared archives, cheap-cell checks, capacity eviction, repair cells, and
archive persistence through one archive-owned schema boundary. Mixed schemas
and unequal cells are rejected. The projection also carries optional schema
metadata in version-1 JSON files, with serde defaults for old files.

Ordinary search and diverse search pass their configuration through the same
validated `SearchEngine::try_new` boundary. Invalid practical execution and
change-cost requests return normal diagnostics. Empty archives retain the
configured schema. Archive tables and CSV output use the selected metric order
and values; schema-less output keeps the legacy columns. `--dimensions` uses a
typed query metric and filters or reorders only selected axes. Unknown or
missing selected metrics return an error. Non-legacy repair axes use typed ALNS
metric signals instead of a zero legacy direction.

Practical DPS uses the selected execution matrix result. The improve command
uses the practical profile by default. A practical axis cannot fall back to
static DPS: configuration validation requires an execution profile and
aggregation before search.

## Change cost

`ChangeCostWeights` and `WeightedChangeCost` are typed model APIs. Defaults
are gear 10, component 1, augment 0.5, skill point 0.1, devotion star 0.2,
new button 5, and zero for attributes and constellations. Mastery changes are
forbidden unless a finite explicit mastery weight is set.

Gear base, affix, and relic-bonus changes count once per changed slot.
Components and augments remain separate. The cost uses the immutable compiled
baseline and does not affect B3 budget validation.

The improve CLI accepts repeated `--frontier-axis metric:epsilon` and
`--change-cost name=value` options. Top-level JSON `change_cost` values are
accepted, and CLI values override them. Unknown, duplicate, negative, NaN,
and infinite weights fail before search.

## Verification

Focused checks passed:

```text
cargo check -p gd-model -p gd-search -p gd-cli
cargo test -p gd-model build_policy::tests -- --nocapture  # 66 passed
cargo test -p gd-search --lib -- --nocapture              # final run: 208 passed, 3 ignored
cargo test -p gd-search archive::tests::frontier -- --nocapture
cargo test -p gd-cli --bin gd-cli improve_runs_end_to_end_through_the_post_load_seam -- --nocapture
cargo test -p gd-cli --bin gd-cli improve_without_only_matches_c1_front_save_and_archive_output -- --nocapture
cargo test -p gd-cli --bin gd-cli improve_relaxed_search_keeps_relaxed_context_and_reports_practical_delta -- --nocapture
cargo test -p gd-search --lib search::tests::frontier_projection_keeps_static_and_practical_evaluations_distinct -- --nocapture
cargo test -p gd-cli --bin gd-cli improve_product_default_selects_practical_frontier -- --nocapture
cargo test -p gd-model --lib build_policy::tests::weighted_cost_covers_every_term_and_zero_overrides -- --nocapture
cargo test -p gd-search --lib frontier -- --nocapture              # 11 passed
cargo test -p gd-cli --bin gd-cli frontier -- --nocapture           # 3 passed
cargo fmt --all -- --check
git diff --check
```

Superseded pre-merge verification on 2026-08-20:

The following run predates the final owner gate on merged commit
`aad40102b734318c5165f5369e1a379987b33b36`. It remains as debug history and
does not describe the final gate result.

```text
cargo test -p gd-model --lib --no-fail-fast  # 273 passed, 1 failed, 1 ignored (before the final focused test)
cargo test -p gd-search --lib --no-fail-fast # 208 passed, 0 failed, 3 ignored
cargo test -p gd-cli --bin gd-cli --no-fail-fast # 57 passed, 6 failed, 1 ignored
cargo fmt --all -- --check                  # passed
git diff --check                             # passed
cargo check --workspace --all-targets       # passed
cargo clippy -p gd-model -p gd-search -p gd-cli --all-targets --all-features # passed with existing warnings
```

The six `gd-cli` failures and the one `gd-model` failure are live-data audit
tests. They stop at the same 30,062 unclassified model-visited record-field
pairs. Synthetic and in-repository Wave 5 tests pass. This pre-merge run is
superseded by the final owner gate below. Compaction now handles only
expected duplicate, cell-representative, and dominated replay results. It
returns all schema, non-finite, and other insertion errors.

Release benchmark spot checks recorded `weighted_best` at 42,000 ns in the
latest rerun for 4,096 entries and seven samples. The stored preflight median
was 45,583 ns. The latest exact hypervolume measured 0.081 ms for 2D,
0.609 ms for 3D, and 9.337 ms for 4D. The stored preflight values were 0.064,
0.606, and 8.959 ms. The values vary with host load; no weighted-selection or
hypervolume algorithm changed.

The existing eight-axis improve test keeps its legacy result when no product
frontier is requested. The product CLI path enables the practical schema. The
archive query tests cover selected-axis filter, reorder, duplicate, and
unknown-metric errors for both archive and improvement-front output.

The final acceptance-test additions were deterministic and passed:

* `ordinary_search_frontier_axes_change_the_retained_selection` proves that
  CLI-selected DPS and life axes change the retained archive points.
* `affix_phase_rolls_back_when_an_evaluator_grant_exceeds_the_button_budget`
  now also proves evaluator-granted buttons change resolved button count and
  weighted cost.
* `weighted_cost_covers_every_term_and_zero_overrides` covers every weighted
  term, all-zero overrides, and mastery handling.
* `selected_frontier_shared_archive_repair_views_checkpoint_and_json_round_trip`
  covers shared insertion, repair, discovered and compacted views,
  checkpoint projection, persistence, and B3 parity.
* `improvement_rendering_is_schema_driven_and_old_files_stay_compatible`
  covers stable projected table/CSV output, CSV escaping, and old JSON
  compatibility.
* `improve_product_default_selects_practical_frontier` and
  `improve_frontier_run_applies_spec_and_cli_change_cost_overrides` cover the
  real product wrapper, practical default, and spec/CLI weight precedence.

The added model test
`weighted_cost_covers_every_term_and_zero_overrides` passed separately after
the full model run.

No production defect was exposed by these tests. The six `gd-cli` failures and
the one `gd-model` failure in the full runs are the known live-data audit
blocker described below.

Superseded focused real-path acceptance pass (2026-08-20):

This focused pass predates the final owner gate on merged commit
`aad40102b734318c5165f5369e1a379987b33b36`. It remains as test-path history
and does not describe the final full-gate result.

```text
cargo test -p gd-search --lib ordinary_run_selected_frontier_changes_the_retained_result -- --nocapture  # 1 passed
cargo test -p gd-search --lib ordinary_alns_selected_frontier_changes_shared_retained_result -- --nocapture  # 1 passed
cargo test -p gd-search --lib resolved_item_component_affix_and_set_grants_change_frontier_cost -- --nocapture  # 1 passed
cargo test -p gd-search --lib ordinary_run_fails_closed_when_frontier_cost_forbids_mastery_changes -- --nocapture  # 1 passed
cargo test -p gd-search --lib selected_frontier -- --nocapture  # 5 passed
cargo test -p gd-search --lib improvement_rendering_is_schema_driven_and_old_files_stay_compatible -- --nocapture  # 1 passed
cargo test -p gd-search --lib cheap_archive_gate_uses_execution_aggregate_for_new_dps_cell -- --nocapture  # 1 passed
cargo test -p gd-search --lib archive_gate_rejects_non_player_candidate_before_insertion -- --nocapture  # 1 passed
cargo test -p gd-search --lib alns_diverse_candidate_rejects_non_player_build_before_insertion -- --nocapture  # 1 passed
cargo test -p gd-search --lib target_cell_reseed_keeps_compiled_policy_legal -- --nocapture  # 1 passed
cargo test -p gd-cli --bin gd-cli archive_command_route_renders_improvement_file_table_and_csv -- --nocapture  # 1 passed
cargo test -p gd-cli --bin gd-cli improve_frontier_run_applies_spec_and_cli_change_cost_overrides -- --nocapture  # 1 passed
cargo fmt --all && git diff --check  # passed
```

These tests execute `SearchEngine::run`, evaluator grant resolution across
base item/component/affix/set sources, `run_diverse_search` with a real
checkpoint file, the normal archive rendering seam, and a literal historical
ImprovementFile JSON fixture. The final owner gate below supersedes this
focused record.

## Final owner gate (2026-08-20, merged commit `aad40102`)

The final owner gates passed on merged commit
`aad40102b734318c5165f5369e1a379987b33b36`:

- Fast: 821 passed, 63 skipped.
- Full: 880 passed, 4 skipped.
- Affected: 304 passed, 519 skipped.
- `cargo fmt` and `git diff --check` were clean.
- Workspace Clippy reported only the known baseline warnings. The eight new
  needless-borrow test warnings were removed.
- Independent code and test reviews both returned MERGE.

Release benchmarks recorded weighted selection at 42,000 ns median. Exact
hypervolume measured 0.081 ms in 2D, 0.609 ms in 3D, and 9.337 ms in 4D.
The strict audit debt remains 30,062 unclassified record-field pairs across
335 fields. It did not prevent the final nextest full gate.

## Known debt

Hypervolume remains a diagnostic over the legacy dimensions. Real-data CLI
acceptance reached model loading, then failed because the current data set
contains 30,062 unclassified model-visited record fields. This is a data-model
fixture drift issue, not a frontier result. Do not relabel those fields as
part of Wave 5.

No known Wave 5 contract debt remains in the synthetic or in-repository paths.
