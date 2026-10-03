# M49 A+C1 focused integration gate

Date: 2026-10-03

This is partial integration verification, not the final M49 gate.

Integrated tree checked: commit `2928e86c338ae2e1e81c20d35ece3668a28828a9`, tree `6f2bd8ef992bbac43e0005b817e074ece9b846bf`.

## Commands and results

All Rust commands ran serially from the root checkout, using its `target/` directory.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed. |
| `cargo check --workspace --all-targets` | Passed; emitted existing-looking dead-code warnings in `gd-search` and `gd-gui`. |
| `cargo test -p gd-app level` | Passed: 3 passed, 0 failed. This ran parser source-neutral default/budget, imported-save canonical level, and parsed-build/config shared level tests. |
| `cargo test -p gd-cli search_config_preserves_seed_level_and_uses_that_level_for_budgets` | Passed: 1 passed, 0 failed. |
| `cargo test -p gd-cli gearswap::tests` | Passed: 28 passed, 0 failed. Includes valid-plus-stale owned-pool rejection before recommendations and legacy-row rejection. |
| `cargo test -p gd-search item_pool` | Passed: 23 passed, 0 failed. Includes malformed, unknown, legacy, physical-row preservation/classification, and owned-pool search cases. |
| `cargo clippy --workspace --all-targets` | Passed with warnings; no denied lint or compilation error. The run reported existing lint classes including type complexity, empty documentation spacing, argument counts, and needless clones/borrows. |
| `cargo doc --workspace --no-deps` | Passed with warnings, including unresolved/private intra-doc links and invalid HTML tags. |

No full `nextest` or checkpoint gate was run here.

## Semantic scope observations

The current evaluator semantic version remains `gd-evaluator-semantics-2026-09-20-v12` (`crates/gd-evaluator/src/hashes.rs`). Relative to `4ea3cc0`, evaluator/search changes in this integration add the typed `known_non_gear_by_path` field to test fixtures; the diff inspected showed no evaluator formula changes. A preserves the canonical imported level as search context and the CLI seed/config budget propagation; C1 preserves typed known non-gear classification and fails closed on unresolved owned rows. These focused checks do not establish broader live-data or final M49 acceptance claims.

The working tree had owner-provided untracked files before this evidence file was added (`AGENTS.md`, `docs/EPISTEMIC_PROTOCOL.md`, `evidence/m49/E-preflight.md`, `evidence/m49/__pycache__/`, `owner-bakeoff-spec.json`, and `tasks/TEMPLATE.md`). They were preserved.
