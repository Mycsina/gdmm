# M23 C2 subsystem presets

## Result

`gdmm improve` accepts `--only` with one or more subsystem names.

The accepted names are:

`skills`, `devotions`, `attributes`, `components`, `augments`, and `gear`.

The parser rejects an empty value, a duplicate name, and an unknown name.

The preset freezes every unselected domain to the input build. It also freezes
masteries and rotation because C2 does not select those domains.

Existing `Frozen` semantics include the base item, component, augment, and
relic completion bonus. They do not freeze prefix or suffix. The C2 preset uses
a separate base-and-affixes freeze. This keeps selected component or augment
layers free.

Inline policy domains that are not selected fail closed. This prevents an
inline policy from weakening the preset. Budgets remain part of the composed
policy.

## Dispatch

The improve command records its dispatch path in telemetry and output.

| Selection | Path | Guarantee |
| --- | --- | --- |
| `skills` | `skill-allocator` | Uses the existing coordinate skill allocator. |
| `devotions` | `devotion-final-layout` | Uses the existing coordinate devotion phase. |
| `attributes` | `attribute-allocator` | Uses the existing attribute allocator. |
| `components`, `augments`, or both | `addon-scan` | Uses the existing addon scan. |
| `gear` or another mixed selection | `alns` | Uses ALNS with the compiled preset. |
| no `--only` | `alns` | Keeps the C1 ordinary improve path. |

The dispatcher calls only the selected narrow phase. Search telemetry counts
the phase calls from inside search execution. Skills and devotions do not claim
a global exactness proof. The attribute allocator keeps its existing exact
enumeration guarantee where that guarantee applies.

The addon path returns its final build through the C1 improvement front. This
keeps baseline filtering, roll normalization, and archive selection in one
place.

The no-selector path has a pinned C1 reference. The reference used the
`tiny_rolled_spec` fixture on C1 commit `8b7df62`, with a two-second budget,
`top=1`, seed `42`, and the same save and archive paths. It captured ordered
build JSON, hashes, point vectors, saved JSON, and archive JSON without the
generated date. `gd_evaluator::hashes::hash_str` gives the canonical
fingerprint `e82ec411ad1a7546`.

The gear-only and `skills,gear` tests use a real better head item. They prove
that ALNS runs, the gear changes, and frozen domains remain unchanged. The
all-selector test proves that ALNS runs and that the selected phase counters
come from search execution.

Archive output records the selected preset. It also preserves source metadata,
the inline policy, the target, and imported roll seeds.

## Verification

The following focused commands passed in the C2 worktree:

```text
cargo fmt
cargo check --workspace
cargo test -p gd-model whole_slot_freeze_keeps_legacy_affix_semantics --lib
  1 passed
cargo test -p gd-cli improve_only_narrow_paths_run_through_the_selected_solver --no-default-features
  1 passed
cargo test -p gd-cli improve_no_improvement_save_keeps_the_baseline_and_source_metadata --no-default-features
  1 passed
cargo test -p gd-cli improve_without_only_matches_c1_front_save_and_archive_output --no-default-features
  1 passed
cargo test -p gd-cli improve_gear_and_mixed_presets_use_alns_and_change_only_allowed_domains --no-default-features
  1 passed
cargo test -p gd-cli improve_all_selector_preset_uses_alns_and_reports_real_phase_calls --no-default-features
  1 passed
cargo test -p gd-cli improve_components_only_changes_only_the_component_layer --no-default-features
  passed
cargo test -p gd-cli improve_augments_only_changes_only_the_augment_layer --no-default-features
  passed
cargo test -p gd-cli improve_components_and_augments_changes_an_allowed_addon_layer --no-default-features
  passed
```

The affected-test collector was run with `--allow-dirty`. It reached the
known coverage-only feeder timing failure and stopped before the affected run.
The full live CLI suite was not run in this correction pass because the strict
audit gate remains red. The focused tests passed after the collector result.
