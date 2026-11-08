# M51 verification — 2026-11-08

The shared improvement restructuring is integrated on local `main` through
`a18a786`. The pre-existing owner ledger patch remains uncommitted and unchanged.
The full gate includes that working-tree patch. No evaluation formula, policy,
ranking rule, confidence level, or persisted schema changed in M51.

## Focused gates

| Check | Result |
| --- | --- |
| Application unit tests, serial | 33 passed |
| GUI unit tests, serial | 51 passed |
| CLI allowed-change behavior cases | 2 passed |
| Actual CLI empty-front save/archive case | 1 passed |
| GDIA physical-item export cases | 3 passed |
| GrimTools converter cases | 13 passed |
| CLI and GUI all-target check | Passed |
| Workspace Clippy | Passed with warnings |
| Formatting and diff checks | Passed |
| Workspace documentation tests | Passed, zero examples |

Synthetic real-worker and file-output cases prove workflow behavior under their
fixtures. They do not establish combat accuracy or native visual acceptance.

## Full release gate

The completed run used:

```sh
GDMM_REAL_TEST=1 RUST_BACKTRACE=1 RAYON_NUM_THREADS=1 CARGO_BUILD_JOBS=2 \
  cargo nextest run --release --profile full --workspace --all-targets \
  --no-fail-fast --test-threads 1 --success-output final --failure-output final
```

Result: **1,275 tests ran. 1,272 passed, 3 failed, and 2 were skipped.**
The run took 613.172 seconds and exited 100. Full output is retained at
`/private/tmp/gdmm-m51-full-serial-workspace.log`. No optional skipped-branch
coverage is claimed. Every new M51 workflow test passed in this release run.

An earlier two-test-worker attempt was interrupted to impose an explicit Rayon
limit and serial scheduling. Its incomplete result was 94 passed, one completed
failure, two interrupted tests, and 1,178 not run. Its log remains at
`/private/tmp/gdmm-m51-full-workspace.log`; it is not an accepted full gate.

### Failed checks

| Check | Observed failure | Disposition |
| --- | --- | --- |
| `gd-cli::capture_commands::capture_rolls_ingests_a_current_synthetic_observation_live_data` | The temporary manifest identifies build 24825149 and fingerprint `689bba...a90a`. The installed model identifies 25813250 and `6964bc...278b`. Ingestion rejects the mismatch. | Unchanged test setup is stale. Historical capture pins remain unchanged. |
| `gd-data::real_data::parses_all_databases_live_data` | The registry has no entry for the installed build 25813250. | Current data acceptance remains open. M51 does not apply the coupled global repin command. |
| `gd-search::search::tests::item_pool_search_keeps_saved_gear_owned_live_data` | The unseeded Coordinate search evaluated 166,284 outcomes in 45 seconds without a feasible result. The hash-sampled pool contained 1,135 of 7,980 bases. | The test assumes feasibility and discovery success before checking base-pool containment. A read-only witness review is recorded below. No production search changes or timeout increases were made. |

The third failure is a search/test premise failure, not an identity diagnostic.
The test uses hypothetical nominal evaluation with a base-path restriction;
it does not prove exact physical ownership despite its name.

## Installed data receipts

Steam reports build `25813250`. The loaded data fingerprint is
`6964bc22afcf098e165b7237b53c4635e4739f38e13abe54b21cdb6ed0ea278b`.

An [independent metadata reader](data-identity-25813250/arz_census.py) counted ARZ
headers and table entries without using the production parser or decompressing
record payloads. The existing parser's census agrees on all four archive counts
and reports no parse errors. The independent path union contains 82,744 records.
The [receipt](data-identity-25813250/receipt.json) and
[parser output](data-identity-25813250/production-census.txt) preserve both inputs.

This establishes metadata agreement and structural parsing evidence. It does
not validate game mechanics, old captures, or numerical outputs across builds.
The registry's global repin operation also regenerates archetype and capture
fixtures. Adding metadata evidence must not imply that those oracles migrated.

## Remaining scope

The full gate is not green. The two data-identity cases require a distinct
current-data acceptance decision. The sampled-pool test needs an independent
feasibility witness or a narrower behavioral responsibility. Existing evidence
of its failed discovery run remains preserved.

The M49 progression, activation, confidence-cancellation, pet, and calibration
questions remain open. M51 does not infer answers from successful unit tests.

## Pool-test witness review

Luna 6 High checked two existing inputs through the current CLI build path.
The Sorcerer acceptance fixture passes modeled legality and reports sufficient
resistances. The minimal M33 head-only fixture does not meet default resistance
constraints. Neither observation is a game-calibration claim.

The attempted test proposal stopped before edits: the Sorcerer fixture uses
human mastery aliases, while the search archive inverse requires canonical
numeric identifiers. The existing shared application parser resolves those
aliases, but the lower search crate must not depend upward on the application.
A follow-up test needs a verified canonical witness or an integration boundary
that uses the existing shared normalizer. No alias mapping was guessed, no
fixture was rewritten, and the failed search test remains intact.
