# M34 — Product trim preflight

## Status

COMPLETE — safe deletion pass integrated and published on `main`.

## Preflight

- Current behavior: the player CLI is `gdmm`; several tracked root artifacts,
  prototype workspace files, and helper binaries are not reachable from the
  product build. `full-db-pool.json` is the old v1 pool format; current
  ownership inputs use `gdmm-item-pool-v2`.
- Relevant modules: root Cargo workspace, `crates/gd-cli/src/main.rs`,
  `crates/gd-cli/src/fuzz.rs`, `crates/gd-cli/src/bin/`, `scripts/`,
  `tools/prototypes/`.
- Invariants: INV-INT-02 (CLI is a preset/view), INV-ENG-03 (smallest
  sufficient gate), and evidence immutability for retained evidence.
- Evidence inputs: current `main` source, `Cargo.toml` manifests, `rg` reachability
  searches, and the current v2 GDIA exporter/parser paths.
- Exact gap: obsolete unreferenced artifacts increase the repository surface.
  The fuzz corpus is already behind `cfg(test)` in the current tree, so it
  requires no production edit.
- Planned files: delete verified-unreferenced artifacts; retain the existing
  `cfg(test)` fuzz module declaration unchanged. No production evaluator/search
  behavior changes.
- Impact class: INTERACTION, EVIDENCE, SEARCH_PERF (build surface only).
- Required gates: `rg` proof, `cargo fmt --all -- --check`, `cargo check --workspace`,
  focused `gd-cli` tests, and final status/diff review.
- Non-goals: no dev harness extraction, no semantic changes, no branch cleanup,
  no evidence-history deletion, no Cargo dependency changes unless required.
- Stop conditions: any deleted path is referenced by a tracked product path,
  any test depends on normal-build fuzz linkage, or the diff expands beyond the
  listed paths.

## Review record

- The fuzz module was already declared `#[cfg(test)]`; no fuzz source or
  production code edit was required.
- The reviewed deletion removes 10,602 lines across the obsolete pool,
  prototype package, helper binaries, and helper script.
- Actual gates passed: no external references from `rg`; root `cargo metadata`
  excludes the prototype package; `cargo fmt --all -- --check`; `cargo check
  --workspace`; `cargo test -p gd-cli --lib` (61 passed); `cargo test -p gd-cli
  --bin gd-cli --no-run`; focused CLI binary tests (2 passed); and
  `git diff --check`.

## Handoff

- Impact classes: INTERACTION, EVIDENCE, SEARCH_PERF (build surface only).
- Production semantics and evaluator identity are unchanged.
- The isolated branch is integrated into `main`; the published remote matches
  the integrated tree.
- Recommendation: MERGE completed; no further M34 work remains.
