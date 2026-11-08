# Testing — current correctness

A passing test is useful only if its expected result has a defensible source.
Test count is an inventory, not code coverage or evidence of game accuracy.

## What belongs in the core suite

1. **Game behavior:** compare a save, sheet, tooltip, or controlled combat
   observation from the supported game build against gdmm. Record the game,
   data, save, and evaluator identities. Old captures remain dated evidence;
   they do not establish current-build correctness without a compatibility
   check. See `docs/capture-protocol.md`.
2. **Algorithm behavior:** compare with an independently derived formula or an
   exhaustive answer on a small instance. For heuristic search, prove legality,
   archive correctness, and retention of a known solution under a stated budget;
   do not call a full-scale result optimal without an exhaustive proof.
3. **Integrity boundaries:** reject malformed data, preserve canonical build
   identity through serialization, and fail closed on unsupported headline
   mechanics. Internal incremental/full parity is useful for separate runtime
   paths, but both paths can share the same game-mechanic error.

Do not add tests that pin historical gdmm output, an unreleased strategy's
operator usage, or presentation wording. Do not auto-repin a changed expected
value. State the independent oracle or invariant and one plausible wrong
implementation that the test would reject.

## Commands

```sh
# Focused check while editing:
cargo nextest run --release -p <crate> -E 'test(<name>)'

# Default suite (excludes the heavy name markers in .config/nextest.toml):
cargo nextest run --release --workspace --all-targets

# Integration suite, including live-data and long-budget markers:
cargo nextest run --release --profile full --workspace --all-targets

cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --doc --workspace

# Import adapters used by the owned/public-build workflows:
uv run --offline --no-project python -B scripts/test-gdia-export.py
uv run --offline --no-project python -B scripts/test-gt-builds-convert.py
```

The default and full profiles select test cases; neither is a measured code
coverage percentage. `cargo nextest list --workspace --all-targets` shows the
current inventory. `#[ignore]` cases are not run merely by selecting the full
profile.

The full profile requires the CrossOver `database.arz` install and runs the
tests that otherwise require `GDMM_REAL_TEST=1`. The default profile excludes
tests marked `_live_data`. Some optional tests still depend on an owner save or
transfer file and can print `SKIP`; a claim about those paths needs an explicit
record that the branch ran. The Rust suite does not launch the game.

The Python checks are part of the integration gate. The GDIA fixture checks
physical-copy conservation, source immutability, and snapshot identity. Synthetic
adapter checks do not establish compatibility with every external database version.

The core suite protects algorithm and integrity contracts. It cannot replace
current owner sheet/tooltip captures, encounter calibration, or desktop GUI
acceptance. Track those evidence gaps in `STATE.md` and the active task brief.
