# M23 C3 actionable deltas

## Contract

`gdmm improve` now reports each accepted candidate as `Current -> Candidate`.
The report includes structural changes, metric deltas, the B3 count vector,
confidence, and an explain link.

Practical DPS is not available before Wave 4 adds execution profiles. The
report uses `null` for that metric and states the reason. It does not rename
static DPS as practical DPS.

## Implementation map

- `crates/gd-search/src/delta.rs` contains the reusable report type.
- `crates/gd-search/src/search.rs` builds reports from two scored states.
- `crates/gd-search/src/archive.rs` stores deltas in improvement JSON.
- `crates/gd-cli/src/main.rs` prints deltas and stores selected metadata.
- `crates/gd-model/src/build_policy.rs` exposes the existing B3 count vector.

The report compares mastery bars, main skill, skill points, constellations,
stars, gear base items, relic bonus, affixes, components, augments,
attributes, and rotation button inputs. It accepts separate rotation configs.
C1 and C2 pass the same static input. Roll-only changes are not structural.

The report uses archive-point values for DPS, survival, burst, energy, buttons,
APM, and farm burden. It keeps raw candidate-minus-current signs. It labels
minimized metrics as lower-is-better. It does not create a weighted cost total.

Confidence uses the existing evaluator classifier. Flags from both states stay
visible. Unsupported terms remain visible as blockers. Full ablation does not
run in the search loop. The report links to `gdmm explain` for causal DPS
details. Survival, energy, and farm values remain metric comparisons only.

## Commands

```text
cargo check -p gd-search -p gd-cli
cargo test -p gd-search --lib delta::tests -- --nocapture
cargo test -p gd-cli --bin gd-cli improve_runs_end_to_end_through_the_post_load_seam -- --nocapture
cargo fmt --check
cargo clippy -p gd-search -p gd-cli --all-targets --all-features
cargo affected collect --allow-dirty
```

The focused delta tests cover subsystem changes, metric signs, zero deltas,
rotation input, no weighted cost total, unsupported confidence flags, JSON
round-trip, and simple text output. The CLI seam checks that save and archive
carry the same candidate build, hash, scores, and delta metadata.

The affected collector ran 768 tests. It reported 767 passed, 1 failed, and
65 skipped. It stored 69,273 coverage ranges. The separate `cargo affected run`
command was not started after this collector because the collector already ran
the full affected set and exposed the known feeder failure.

## Limits

The practical-DPS field is now populated by the Wave 4 post-search practical
profile evaluation. C1 and C2 keep their static search path unless a profile
is selected. The compact report does not explain survival, energy, or farm
causes. Use the existing explain command for detailed DPS reasoning.

The normal coverage feeder timing failure remains a known coverage-only issue:
`gd-search::tests::add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete`.
The full owner smoke still depends on the local game installation and the
strict audit state.

## Correction pass

The correction pass added focused checks. Confidence now uses the existing
`ConfidenceReport` policy path. It prints `BLOCKED` or `FLAGGED` with a reason.
Devotion point spending is a separate structural field. Saved reports use the
real saved path in `gdmm explain <saved-path>`. Unsaved reports use the stable
candidate hash and a save-first message. `docs/README.md` and the main README
now describe the current Wave 3 state. Report-count instrumentation is
test-only, so ordinary search has no production telemetry cost.

Focused commands and results:

```text
cargo fmt --check                         PASS
git diff --check                          PASS
cargo test -p gd-search --lib delta::tests -- --nocapture
  11 passed, 0 failed
cargo test -p gd-cli --bin gd-cli improve_runs_end_to_end_through_the_post_load_seam -- --nocapture
  1 passed, 0 failed
cargo test -p gd-cli --bin gd-cli improve_no_improvement_save_keeps_the_baseline_and_source_metadata -- --nocapture
  1 passed, 0 failed
cargo test -p gd-cli --bin gd-cli improve_without_only_matches_c1_front_save_and_archive_output -- --nocapture
  1 passed, 0 failed; C3 fingerprint is 0x2b83c5ef4fe8484b
cargo test -p gd-search --lib ordinary_search_creates_no_reports_and_retained_delta_counts_one -- --nocapture
  1 passed, 0 failed; ordinary search stayed at zero, one retained report counted one
cargo test -p gd-cli --bin gd-cli improve_runs_end_to_end_through_the_post_load_seam -- --nocapture
  1 passed, 0 failed; retained candidate count matched delta count and reread hash
cargo clippy -p gd-search -p gd-cli --all-targets --all-features
  PASS; existing non-C3 warnings remain in gd-model, gd-evaluator, gd-rotation, gd-search, and gd-cli
```

The affected collector was run before this correction pass. It reported 767
passed, 1 failed, and 65 skipped over 768 tests. The known feeder failure was
`search::tests::add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete`.
No duplicate affected collector or affected run was started after that result.
