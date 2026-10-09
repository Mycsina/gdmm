# M50 final workspace checkpoint — 2026-10-09

Status: the latest current-main full release gate completed and failed. This
report preserves two consecutive checkpoint records and does not diagnose or
repair their failures. Full command output is in the log named in each record.

## First current-main checkpoint — source `7897477`

## Source and required inputs

The gate ran on source commit
`7897477137c41b4370f36ff1f9f6a4a22f70f81c`. The working tree had these
pre-existing untracked paths before and after the gate: `AGENTS.md`,
`docs/EPISTEMIC_PROTOCOL.md`, `owner-bakeoff-spec.json`,
`scripts/__pycache__/`, and `tasks/TEMPLATE.md`. No tracked source changed
during the gate.

`TESTING.md` requires the CrossOver `database.arz` for the full profile. The
required file was present at the installed CrossOver path recorded verbatim in
the run log; its SHA-256 before and after was
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6`.

Tracked owner-related inputs and current original saves were hashed before and
after. Every value matched:

| Input | SHA-256 |
| --- | --- |
| `fixtures/import/owner_60420b38.gdc` | `60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952` |
| `fixtures/optimizer/optimize-mode-owner-spec.json` | `30db3a3042eff239ada700a255413f7b15561e8635f38f3892be69b2d7b220a7` |
| `fixtures/swap/owner-stash.json` | `66d36f4ae5f12d39cf74f80a2fe17d8c231c9addec7be68e67072b0fdafad384` |
| Current `player.gdc` 01 of 09 | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` |
| Current `player.gdc` 02 of 09 | `8f883b63031544916f9e60dc8cb714e7736c489958ca901ef7212ec7ee11534b` |
| Current `player.gdc` 03 of 09 | `1bc373b6c4bb691bd51e78032cf32053556c6574fdb82133763b539a804aacb3` |
| Current `player.gdc` 04 of 09 | `49ca0db96a1e3f6ad3b9b3d14b5caadcb9593a18691df8baf816ec10d71debc1` |
| Current `player.gdc` 05 of 09 | `dd7980dc7d3fd3012a1d60d3a01857099cecf549dab9d7b2487df332c08995cf` |
| Current `player.gdc` 06 of 09 | `9fbd9da795d4502d8f31f28ef75134542f73574d9df8eca717a53e81db034750` |
| Current `player.gdc` 07 of 09 | `30bae4250906ba0f0ff8a18bdde81dea275b84b02ec9eff2e800fbd92dc920a3` |
| Current `player.gdc` 08 of 09 | `41bb93793f8d61d9e0f98eb6bf318eacca023f610ce408501775a15d8019b70a` |
| Current `player.gdc` 09 of 09 | `f004efdafb4f1b084e899521f95a2ef5575647388f4ba8c0a688d26c5042be34` |

The full absolute paths for the nine original saves, in table order, are in the
local run log. No game or save writes were performed by this gate.

## Commands and counts

Commands ran serially:

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 |
| `git diff --check` | exit 0 |
| `cargo clippy --workspace --all-targets` | exit 0; Clippy emitted warnings, including type complexity, empty lines after documentation/attributes, argument count, needless borrows/clones, and dead code |
| `cargo test --doc --workspace` | exit 0; 0 doctests in each of 10 crates |
| `GDMM_REAL_TEST=1 RUST_BACKTRACE=1 cargo nextest run --release --profile full --workspace --all-targets --no-fail-fast --success-output final --failure-output final` | exit 100 |

Nextest reported `1272 tests run: 1255 passed (11 slow), 17 failed, 2 skipped`.
The run count reconciles as 1,255 passed plus 17 failed; the two skipped tests
are outside the 1,272 run count. No explicit `SKIP` branch line or skipped-test
name appeared in the log. The log includes the success and failure output for
the selected tests.

## Failed tests and recorded errors

| Test | Recorded failure |
| --- | --- |
| `gd-cli tests::explain_imported_rolls_keep_the_nominal_ablation_contract` | Main action `records/skills/test/main.dbr` has no effective rank; error asks to invest in it or provide an equipped grant or allocated form. |
| `gd-cli tests::execution_matrix_json_contains_all_profiles_and_metrics` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::hypothetical_tradeoff_allows_mutable_gear_without_item_pool` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_augments_only_changes_only_the_augment_layer` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_components_and_augments_changes_an_allowed_addon_layer` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_components_only_changes_only_the_component_layer` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_no_improvement_save_keeps_the_baseline_and_source_metadata` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_only_addon_path_reports_a_baseline_when_no_addon_candidate_exists` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_only_narrow_paths_run_through_the_selected_solver` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::improve_seam_rejects_missing_invalid_skill_rolls_npc_and_policy` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::mixed_qualified_ascended_and_component_search_keeps_phase_and_locks` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-cli tests::owned_ascended_selector_requires_complete_source_metadata` | Assertion failed because the error string did not contain `complete source fingerprints`; the actual error string was not printed. |
| `gd-cli tests::tradeoff_rejects_baseline_that_misses_an_explicit_survival_floor` | Assertion failed because the error string did not contain `baseline violates --survival-floor`; the actual error string was not printed. |
| `gd-cli tests::tradeoff_save_and_archive_keep_canonical_granular_selectors` | Same no-effective-rank error for `records/skills/test/main.dbr`. |
| `gd-evaluator build::tests::class_pet_bonus_rank_and_oa_percent_share_the_pet_pool_only` | Equality assertion reported left `24.0`, right `12.0`. |
| `gd-cli tests::cached_store_load_matches_fresh_parse_on_real_data_live_data` | Archetype row `wps [default-attack]` failed: main skill `records/skills/default/defaultweaponattack.dbr` was not indexed. |
| `gd-search search::tests::real_data_layout_search_smoke_live_data` | Assertion `result.dps > 0.0` failed. The test output reported dps `0` for the growing-beam and devotion-beam searches. |

The full stdout, stderr, backtraces, slow-test reports, and exact command
status are in the run log. No gate failure was repaired or repinned here.
Because the checkpoint did not pass, no native GUI package build was started.

## Second current-main checkpoint — source `2941fae`

The follow-up full release gate completed on source
`2941fae430f716e4e067bfaa5fe954f1b405fc11`. The earlier source-`7897477`
checkpoint and its 17 failures above remain historical evidence; this run
does not erase or reinterpret them. The source-`2941fae` checkpoint also did
not pass.

Commands ran serially: `cargo fmt --all -- --check` (exit 0),
`git diff --check` (exit 0), `cargo clippy --workspace --all-targets` (exit 0
with warnings), `cargo test --doc --workspace` (exit 0; zero doctests across
10 crates), then:

```text
GDMM_REAL_TEST=1 RUST_BACKTRACE=1 cargo nextest run --release --profile full --workspace --all-targets --no-fail-fast --success-output final --failure-output final
```

Nextest exited 100. Its summary was `1269 tests run: 1268 passed (11 slow,
1 leaky), 1 failed, 2 skipped`. The run count reconciles as 1,268 passed plus
one failed; the two skipped are outside that count. No per-test skip names or
`SKIP:` branch lines appeared, so this run makes no optional-branch coverage
claim. There were no not-run tests. The selected suite therefore has one
remaining failure:

| Test | Recorded failure |
| --- | --- |
| `gd-session tests::discover_operation_runs_through_identity_preserving_boundary` | Panic at `crates/gd-session/src/lib.rs:3323`: equality assertion left `6`, right `7`. |

The updated class-pet bonus fixture test passed in this run. The installed
data cache comparison and every-archetype explain honesty checks also passed.
These results do not diagnose the remaining session assertion or turn the
checkpoint green.

The required installed `database.arz` remained present with SHA-256
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` before
and after. The three tracked owner fixture/spec/stash inputs and all nine
current original `player.gdc` hashes matched the values in the table above
before and after. No game or save writes were performed. The first inventory
attempt stopped before any gate because macOS Bash did not provide `mapfile`;
the portable retry completed and recorded all nine inputs before the gates.

Full output, including Clippy warnings and the raw failure stack, is in
`/private/tmp/gdmm-m50-oct9-final-after-fixes-HEAD.log` (SHA-256
`f9b8fab595446482e608f6e359dc87f287a950235e8deaeaec401498b66c31f8`). The
gate ran on source `2941fae`; HEAD remained unchanged during execution. Since
the release gate failed, no native GUI package was built.
