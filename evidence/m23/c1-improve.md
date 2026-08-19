# M23 C1 improve workflow

## Contract

`gdmm improve build.json` loads an existing build and starts ALNS from that
build. The command requires a resolved `main_skill`. The optional top-level
`policy` field uses `UserPolicy`. The default result count is three.

The command evaluates the pristine baseline once. `ImprovementFront` keeps the
baseline outside the archive and prints it once. It rejects baseline hashes,
baseline epsilon cells, and candidates dominated by the baseline cell. It
uses the current archive dimensions and epsilon values for all other checks.

The save path copies the input JSON. It changes only build fields. It keeps
source, target, policy, and valid roll metadata. A base, prefix, or suffix
change removes that slot's imported seed. The changed slot then uses nominal
values. The command prints a mixed-roll warning when the result uses both
imported and nominal slot values.

## Implementation map

- `crates/gd-cli/src/main.rs`: `Improve`, baseline setup, policy compilation,
  result display, and metadata-preserving save.
- `crates/gd-search/src/archive.rs`: `ImprovementFront` and JSON output.
- `crates/gd-search/src/search.rs`: one-build evaluation and imported-seed
  normalization for improve candidates.
- `crates/gd-evaluator/src/build.rs`: per-build imported roll maps.

## Checks

The following scoped checks passed:

```text
cargo check -p gd-search -p gd-evaluator -p gd-cli
cargo test -p gd-search archive::tests --lib --quiet
cargo fmt --all -- --check
cargo test -p gd-cli --bin gd-cli improve_ --quiet
cargo test -p gd-search --lib search::tests::imported_improve_candidates_are_normalized_before_scoring -- --exact
cargo nextest run --release --profile full -E 'test(init_build_seeds_alns_restart_zero_and_saves_a_valid_spec_live_data)' --no-capture
```

The focused CLI command used the binary target. The eight improve seam tests
and the one-test search roll-normalization command passed one test. These tests
use a tiny model fixture with an empty store, so they run the same strict post-load command
logic without duplicate improve behavior.
The end-to-end seam found one deterministic improvement. It changed the Head
item, removed its imported seed, and used nominal values for that changed slot.
It kept the unchanged Chest seed. The run printed one mixed-roll warning.
The baseline DPS was 1,541. The selected candidate DPS was 4,623. The test
wrote and reread both save and archive files. Both files selected the same
candidate hash, build, and dimension scores. The test also reported
`warm_start_identity: Some(true)`. Telemetry counted two baseline evaluation
requests: one explicit pristine report and one ALNS scoring request served by
the evaluator cache. This is why the contract claims one baseline report, not
one total baseline evaluation request.

The ordinary `--init-build` path keeps its legacy spend, legalize, and lock
steps. The new `preserve_initial_build` flag defaults to false. The release
warm-start test passed one test and reread the saved spec successfully.

The baseline `cargo test -p gd-search --lib --quiet` run passed 177 tests and
failed one known timing-sensitive coverage case:
`add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete`.

The final correction affected run selected 339 tests. Nextest ran 278
reachable tests: 277 passed and one failed with the same known feeder case.
Three tests were slow. The affected run took 144.174 seconds.

The exact ordinary-search parity command was:

```text
cargo test -p gd-search --lib bench::tests::policy_none_preserves_the_pre_wave2_search_path --quiet
```

It passed in both the untouched checkout and this C1 checkout with seed 42,
nominal roll mode, the pinned synthetic workload, and the same benchmark
fingerprint. The timed runs took 15.42 seconds and 10.05 seconds. These are
single local runs on the same machine, so they do not prove a speed gain.

The exact scoped clippy command was:

```text
cargo clippy -p gd-search -p gd-evaluator -p gd-cli --all-targets
```

It exited successfully. The current warning sites are the known baseline:
`gd-model/src/build_spec.rs:81` (`type_complexity`),
`gd-evaluator/src/build.rs:4317` (`too_many_arguments`),
`gd-rotation/src/lib.rs:1386` (`too_many_arguments`),
`gd-cli/src/main.rs:3865` (`too_many_arguments`), and
`gd-search/src/allocator.rs:2190` (`too_many_arguments`). No new warning
site was added by C1. The type-complexity warning is not a clippy failure.

## Risks

The owner build smoke was attempted with
`fixtures/acceptance/sorcerer_ZP4m7YGZ.json` and the local Grim Dawn install at
`$HOME/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn`.
It reached model loading but the debug build stopped at the existing strict
model audit: 30,062 unclassified record-field pairs across 335 fields. The
improve path did not run in that smoke. A release-mode owner smoke remains
blocked by this local audit condition.

The improve path uses the existing default archive dimensions. C2 subsystem
presets and C3 delta reports are not implemented.
