# M49 C2 — exact owned baseline identity

Status: bounded implementation complete; current-source CLI workflow and full
C2 acceptance remain pending a coordinated loader/search window.

## Change and result

`gd-app::product::resolve_owned_baseline_candidate` is now the shared
baseline resolver. It requires one unused physical row matching every
canonical layer and all five stored roll inputs for each occupied gear slot,
rejects zero or multiple matches, and returns `CandidateBuild::from_owned_complete`
(`crates/gd-app/src/product.rs`). The CLI delegates to that function and no
longer carries its separate `.find()` implementation
(`crates/gd-cli/src/main.rs`). Complete means every occupied gear slot has a
row; valid empty slots remain empty.

The focused identity test builds two occupied ring slots with the same base
and two physical rows whose item seeds differ. It verifies the slot seeds map
to the expected row IDs, IDs are distinct, omitting slot roll identity rejects
the now-ambiguous match, and a reroll mismatch yields no exact row. This is a
small deterministic identity oracle. The current CCarlos source independently
contains same-base/same-prefix rings with seeds `1868884265` and `330638325`
(`evidence/m49/C1-preflight.md:58-59`); the current-source envelope workflow
has not yet been run against this branch.

## Verification

Passing focused command:

```text
cargo nextest run --release -p gd-cli -p gd-search -p gd-session -E 'test(owned_baseline_resolver_requires_unique_complete_physical_rows) | test(archive_candidate_identity_and_provenance_round_trip) | test(candidate_session_evaluation_rejects_stale_source_fingerprint)'
```

Result: 3 selected tests passed; 570 skipped. This includes the new shared
resolver test, existing owned archive identity/provenance round-trip with
stale-source rejection, and existing session stale-fingerprint rejection.
`cargo fmt --all -- --check` and `git diff --check` passed. Build output had
only existing `gd-search` dead-code warnings. An initial malformed nextest
filter selected zero tests; it was corrected, and only the passing command
above is evidence of behavior.

## Scope and open proof

Impact: `INTERACTION` and exact-baseline `POLICY` admission. This does not
change evaluator formulas, legality rules, candidate search pools, archive
schema, evaluator identity, or benchmark identity. Previously ambiguous
baseline input now fails instead of inheriting an iteration-order choice;
seeded, uniquely identified owned baselines retain their physical row and
roll inputs. Stock attachment consumption remains deferred. Complete-row
selection does not authorize consuming a separately owned component or
augment. The CLI envelope remains a fingerprinted snapshot, not a live reread
of source files.

The remaining real-source check should rebuild the envelope from the copied
current CCarlos sources and compare each emitted row and source fingerprint to
the input hashes and the `C1-preflight.md` row ledger, then run the imported
baseline through owned CLI improve with that envelope. Inspect the selected
candidate/front sidecar for exact source IDs, full layers, seeds, and unique
IDs, then reconstruct the archive against current fingerprints and against a
changed/missing source. `inventory-build` accepts
`--player <player.gdc> --transfer <transfer.gst> --transfer <transfer.dst>
--transfer <transfer.cst> --output <envelope.json>`; `improve` accepts
`<spec.json> --item-pool <envelope.json> --front <front.json> --save
<selected.json>`. Do not infer source freshness from an old envelope or the
Build-only `--save` output.

The copied-source improve may still stop at baseline mechanic confidence or
unsupported admission. If so, preserve the exact CLI message and envelope
conservation result; do not substitute nominal rolls or claim C2 E2E passed.
The package acceptance still needs compatible row movement, a new distinct
row, unchanged-slot conservation, current-source replay, and missing/changed
source negatives across the real copied player-plus-transfer workflow.
