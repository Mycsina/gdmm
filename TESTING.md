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
3. **Constrained improvement:** enforce physical ownership, frozen domains,
   change budgets, feasible builds, and recommendation admission. Reject
   unsupported headline mechanics instead of giving them a trusted score.

The owner restricted the suite to business logic on 2026-11-08. A test belongs
here when its assertions establish one of these rules. Its entrypoint can be a
domain function, the application, or the CLI. The entrypoint alone does not
make a test a business test.

Remove tests of serialization round trips, parser mechanics, cache keys,
internal ordering, counters, strategy dispatch, GUI wiring, settings, and output
formatting. Do not retain such assertions inside an otherwise useful business
test. Game-produced inputs used to check a business rule belong in `fixtures/`.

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
physical-copy conservation and unresolved-item accounting. The GrimTools check
rejects source mechanics that conversion cannot represent. These synthetic
checks do not establish external-format compatibility.

The core suite protects game and constrained-improvement rules. It cannot replace
current owner sheet/tooltip captures, encounter calibration, or desktop GUI
acceptance. Keep durable findings and unresolved questions in the
[existing GD wiki](../knowledge/README.md). `STATE.md` and the active task brief
index the current work. Technical tests removed by the owner's scope decision
do not count as repaired compatibility, cache, or persistence coverage.
