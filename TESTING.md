# TESTING — suites, categories, and measurement

This file documents how the gdmm test suite is split, how to run each part,
and the one-week measurement protocol that decides whether the split pays
for itself. It is Phase 1 of the test-suite optimization; see
`tasks/README.md` for the delegation protocol this replaces parts of.

## Suites

Two nextest profiles live in `.config/nextest.toml`:

| Profile | Command | Contents | Gate |
|---|---|---|---|
| `default` (fast) | `cargo nextest run --release` | everything except the heavy markers | inner loop / before commit |
| `full` | `cargo nextest run --release --profile full` | all tests | before merge |

Doc tests are not run by nextest; the merge gate also runs
`cargo test --doc --workspace` (currently 0 doc tests).

Counts (release profile, macOS + installed game data): **401 tests total**
(18 gd-cli unit + 12 gd-cli integration + 36 gd-data unit + 5 gd-data
integration + 330 gd-model unit). Dev builds add 2 tests behind
`#[cfg(debug_assertions)]` (`audit::dev_mode_rejects_unknown_fields_on_installed_data`,
`ledger::twelve_grenado_experiments_are_attributable_on_installed_data`),
both live-data. The fast suite selects **373 tests** after Phase 1 (28
heavy tests excluded: 26 live-data + 2 non-live long-budget benches, minus
the 2 dev-only live-data tests that do not exist in release).

## The four inner-loop commands

1. While editing: `cargo affected run` — experimental affected-only
   selection (see below). Not yet trusted: full suites still gate.
2. Before commit: `cargo nextest run --release` (fast suite).
3. Before merge: `cargo nextest run --release --profile full` (all 401).
4. Before merge: `cargo test --doc --workspace`.

`cargo test --release` (libtest) still works unchanged and still runs every
test; the markers below are inert name suffixes.

## Categories → markers

Markers are name suffixes/prefixes on `#[test]` functions. Tests in the
fast suite need no marker; the marker-bearing tests are:

| Category | Marker | Tests | Select with |
|---|---|---|---|
| unit | — | inline `#[test]` modules across the crates | part of fast suite |
| fixture | — | tests reading `fixtures/` (build specs, archetypes, bench table) | part of fast suite |
| acceptance | — | locked regression assertions (archetype rows, bench optima table, allocator floors) | part of fast suite |
| search-short | — | synthetic search tests with < 30 s per-search budget | part of fast suite |
| benchmark-contract | `bench_floors_at_60s` in name | `bench_floors_at_60s_long_budget`, `bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget` (both 60 s-budget M9/M16 bench regression guards) | `cargo nextest run --release --profile full -E 'test(/bench_floors_at_60s/)'` |
| long-budget | `_long_budget` | the two 60 s benches above, plus `alns_reaches_the_plateau_optima_long_budget` (5×20 s ≈ 100 s wall) and `alns_holds_the_already_solved_instances_long_budget` (3×10 s ≈ 30 s wall) | `-E 'test(/long_budget/)'` |
| full-scale | `_full_scale` | none today: the full-scale-grenado real-data instance runs only via `gdmm bench` (CLI), no test invokes it | — |
| live-data | `_live_data` | 26 tests: `gd-data/tests/real_data.rs` (5), the 5 gd-cli integration suites (12), `gd-model` search/delta/audit/ledger (4), gd-cli main.rs unit tests incl. the `real_devpath` module (5) | `-E 'test(/live_data/)'` |

Renames were prefix/suffix-only; no test logic changed. Because the fast
profile's `default-filter` excludes `test(/bench_floors_at_60s/)`,
`test(/full_scale/)`, `test(/long_budget/)`, and `test(/live_data/)`, the
fast suite is exactly unit + fixture + acceptance + search-short.

## cargo-affected (EXPERIMENTAL)

[cargo-affected](https://crates.io/crates/cargo-affected) maps each test to
the source line ranges it executes (LLVM coverage) and reruns only the
tests whose ranges overlap `git diff` against the sha recorded at collect
time. Installed: `cargo install cargo-affected`, `cargo install --locked
cargo-nextest`, `rustup component add llvm-tools`.

Workflow:

```
cargo affected collect                 # after each commit; clean tree or --allow-dirty
cargo affected run -- --no-fail-fast   # inner loop
cargo affected status                  # dry run: what would run
cargo affected clean                   # wipe the coverage DB
```

Known behavior observed in Phase 1 (v0.4.0):

- A one-comment-line test-only change selects **1 test** (the edited test)
  out of 401; an empty Rust diff selects 0.
- `collect` runs the dev profile with `-C instrument-coverage`. The gd-cli
  integration suites are release-only — the dev-mode audit fails them in
  dev builds (SYSTEM.md §9) — so use `cargo affected collect --allow-dirty
  -- --no-fail-fast` so every test still produces coverage data.
- Tests excluded from the fast profile at collect time (the heavy markers,
  e.g. `bench_floors_at_60s`) are recorded as "new" on later runs and get
  run once; recollect after commits keeps this quiet.
- Selection is an approximation (function-level ranges, structural-edit
  backstops, crate-root reselection). When in doubt, recollect or run the
  full suite. CI/merge still runs the full gate.

Decision criterion after the measurement week: **if `cargo affected run`
reliably selects ~20-50 tests rather than ~400** for typical edits, it has
paid for itself; otherwise drop it from the protocol.

## Measurement

`scripts/measure-suite.sh` appends one CSV row per measurement to
`.metrics/suite.csv` (gitignored): `date,git_rev,mode,wall_time_s,
tests_selected,tests_passed,notes`. Modes:

| Mode | Measures |
|---|---|
| `nextest-fast` | `cargo nextest run --release` |
| `nextest-full` | `cargo nextest run --release --profile full` |
| `affected-selection` | `cargo affected run` over a probe change (3 runs, median count + time) |
| `coverage-collection` | `cargo llvm-cov` if installed, else `cargo affected collect` (timed) |

```
scripts/measure-suite.sh --all     # full week-style run
scripts/measure-suite.sh nextest-fast   # single mode
scripts/measure-suite.sh --last    # latest row
```

Record at least one `--all` row per working day during the measurement
week, and note any failures in the row's notes.

## One-week decision criteria

1. **cargo-affected**: keep if its median selected count stays well below
   the full suite (20-50 vs ~400) without full-suite failures leaking into
   the inner loop; drop if it misses failures the full suite catches.
2. **Fast suite**: if the fast suite (371 tests) misses a failure that the
   full suite catches, move the responsible test into a heavy category
   (rename with the marker) rather than slowing the inner loop.
3. **Categories**: if a marker category is never selected in a week (e.g.
   `long_budget`), fold its tests into the fast suite and drop the marker.

## Notes and adaptations

- nextest test-groups (`[test-groups]`, 0.9.90+) are **concurrency
  semaphores only** — there is no `-G <group>` selection in nextest.
  Category selection therefore uses filtersets (`-E 'test(/marker/)'`),
  the documented fallback. The benchmarks in this file are the
  "name-marker + filter" approach.
- CLI filtersets are intersected with the profile `default-filter`, so a
  category is selected with `--profile full -E '...'` or
  `--ignore-default-filter -E '...'`.
- `default-filter` requires nextest ≥ 0.9.80 (pinned via
  `nextest-version` in `.config/nextest.toml`).
- The fast-suite wall time is dominated by the 20 s-budget bench search
  tests (`search_reaches_optimum_on_small_requirements_instance`,
  `search_reaches_pet_optimum_and_allocates_the_summon`,
  `r9_optimum_respects_the_rotation_button_ceiling`), which nextest runs
  concurrently, capping the fast run near one budget. If the fast suite
  still feels too slow, revisit the long-budget cutoff.
