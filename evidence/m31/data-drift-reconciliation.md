# M31 installed-data drift reconciliation

## Status and decision

M31 is **COMPLETE**.

The current operational identity is Steam build `24825149`. The identity is
reproducible from the installed CrossOver game. The active registry and
archetype fixtures use this identity.

The old ten failures had identity, historical-fixture, or mutable-input
causes. None proved a parser, model, evaluator, or evaluator-number change.
No `ConfirmedDataDrift` was established.

The current 248 identity is supported as the current installed identity. The
evidence does not prove per-record data drift. Missing owner tooltip and roll
captures are an `OwnerEvidenceGap`, not a reason to change evaluator semantics.

## Current identity

The installed source is the CrossOver Steam installation. The following values
were recorded from the same installation.

| field | value |
| --- | --- |
| Steam build | `24825149` (`steam-manifest`) |
| executable SHA-256 | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| loaded-data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| merged model records | `82448` |
| direct ARZ records | `93545` |
| direct ARZ strings | `267714` |

The direct ARZ census is:

| archive | records | strings |
| --- | ---: | ---: |
| `database/database.arz` | `34182` | `82843` |
| `gdx1/database/GDX1.arz` | `18453` | `57250` |
| `gdx2/database/GDX2.arz` | `16454` | `56694` |
| `gdx3/database/GDX3.arz` | `24456` | `70927` |

The installed artifact hashes are:

| artifact | SHA-256 |
| --- | --- |
| `x64/Grim Dawn.exe` | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| `database/database.arz` | `68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` |
| `gdx1/database/GDX1.arz` | `a3d0917dbff0337af144ac8b89ed980a8956e72b1c81c434c7ad00098ad2d4f8` |
| `gdx2/database/GDX2.arz` | `e40df57744bf751c1876a9baa785d3e759cd7bbec4529b44598b458343545a81` |
| `gdx3/database/GDX3.arz` | `a5ae5024515272f2ba7158c13ebb9cd9920e5206e7f9a31535ca258ffd5ba9b2` |
| `resources/Text_EN.arc` | `422d93a7815fad6e9856f762236404d0e49741a21300fa42e491a96f9f503eca` |
| `gdx1/resources/Text_EN.arc` | `85baef4bd2a44eadadbb779c409cfa5238c4b4de2ce5182cb2ed9cf32797093a` |
| `gdx2/resources/Text_EN.arc` | `8aec9207b5dd0b33cb981455ec867d71ebc0d1646fa27e85b59b4556e8d814a1` |
| `gdx3/resources/Text_EN.arc` | `58383e464eeeae759b26b14e129fe73cd73bda5820e4860321aec2788cc8c180` |

The old comparison identities remain causal facts only:

| Steam build | data fingerprint |
| --- | --- |
| `24512838` | `1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1` |
| `24619876` | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` |

Compared with `24619876`, build `24825149` has `+11/+0/+0/+149` records and
`+27/+2/+4/+338` strings for root, GDX1, GDX2, and GDX3. Counts prove identity
drift. Counts do not identify a changed evaluator field.

## Fixture and format disposition

The active tree is latest-only.

- `fixtures/registry.json` contains only `steam-build-24825149`.
- All ten archetype fixtures use the 248 fingerprint. Their expected numeric
  rows remain unchanged from the prior comparison.
- The checked-in v11 import fixture remains at SHA-256
  `fb377dc91766d2129bc59e1372756cb338eb5c4f90f96ae8461e6e4845ad4e5d`.
  It is a parser/import fixture, not a live tooltip oracle.
- The obsolete 245/246 capture manifests, screenshots, event data, encounter
  capture, and old roll-validation tests were removed.
- The old `beronath-2026-08-12` scenario was removed.
- Current capture command tests create temporary synthetic manifests with the
  248 identity. They do not restore old captures or old formats.
- Archive hashes are report-only metadata. They are not part of the active
  registry schema or a compatibility path.

The full 248 skeleton artifact has SHA-256
`196fee9707a5db84aed5238905150d60914cd85fd8ae512ea2555e8ae0219a81`.
It is byte-identical to the M23 source skeleton artifact. The M27 and M30
artifacts use the same 248 fingerprint:

| artifact | SHA-256 |
| --- | --- |
| `evidence/m23/discovery-v5/discovered-skeletons.json` | `196fee9707a5db84aed5238905150d60914cd85fd8ae512ea2555e8ae0219a81` |
| `evidence/m27/discover-portfolio/provenance.json` | `215066df0829275f72a4f12cd3711bb5f4af4761fff65ead16689268c3d1081a` |
| `evidence/m27/discover-portfolio/starts.json` | `e569f5f442aa42baa4b5a8b16a28aa42a2caa18ce182a4c11030173e8c962b9a` |
| `evidence/m27/discover-portfolio/lns.json` | `4218f6f78c5ae92f5b1ca6ad39d6e1e1c0ff879d77a5f20ed0e59ac0fd028aa1` |
| M30 `portfolio/manifest.json` | `013726eb8b143e38a7d1aa475b9fb16116f1dc4a9171e043974dfc1e6ff52807` |
| M30 `portfolio/assumptions.json` | `597218dc8130c40b94a3c1fae9cbfbbd4164d30603a3e3ccfcd3c94c42b0de11` |
| M30 `portfolio/archive.json` | `e2fc0649c546f184eecbb180861628d1c36559e8744e6cec1333ed3e9103bb92` |

## The ten failures before reconciliation

The old failures were recorded before the latest-only refresh. The typed
dispositions below use the M31 list. No failure produced a comparable
evaluator number.

| test | disposition | causal result |
| --- | --- | --- |
| `gd-data::real_data::parses_all_databases_live_data` | `DataIdentityDrift` | The 248 census parsed. The old registry rejected the identity before value comparison. |
| `gd-cli::compare_capture::compare_capture_renders_the_protocol_table_with_pending_game_values_live_data` | `HistoricalFixtureIdentityMismatch` | The 246 capture manifest failed the identity gate. |
| `gd-cli::compare_capture::capture_rolls_ingests_observed_rolls_and_reports_insufficiency_live_data` | `HistoricalFixtureIdentityMismatch` | The 246 roll manifest failed the identity gate. |
| `gd-cli::compare_capture::capture_rolls_rejects_unmatched_observations_live_data` | `HistoricalFixtureIdentityMismatch` | The negative test reached the old identity gate first. |
| `gd-cli::archetypes::archetype_regression_table_is_locked_live_data` | `HistoricalFixtureIdentityMismatch` | The 246 archetype rows did not match the installed 248 identity. |
| `gd-model::transfer::tests::parses_local_crossover_transfer_files_when_present` | `MutableFixtureDrift` | The current transfer file changed. It parsed as version 11 with counts `[4,20,20,7,0,3]`, not the old expected counts. |
| `gd-model::rollcorpus::tests::corpus_predictions_over_the_installed_saves_live_data` | `MutableFixtureDrift` | The current save scan found nine saves, including a new `_CCarlos` save. |
| `gd-model::roll_validation::seed_engine_reproduces_ocr_tooltips_live_data` | `MutableFixtureDrift` | The current `_bate em mim` save lacks `c211_head.dbr`. The 248 database still resolves that record. |
| `gd-model::roll_validation::dump_target_records_and_engine_rolls_live_data` | `MutableFixtureDrift` | The same changed save failed before the target record dump. |
| `gd-cli::store_cache::cache_file_is_served_healed_and_bypassable_live_data` | `DataIdentityDrift` | The cache path reached the archetype identity gate before model comparison. |

The current mutable input identities were recorded during the audit:

| input | size | SHA-256 |
| --- | ---: | --- |
| `transfer.gst` | `8611` | `2afb65fd3ff42adcf572c926a98371a9a308191e8438be951b14614eb5c85dd7` |
| `transfer.dst` | `14675` | `d4ab31f3fe752ef25b34b583c8f4b83e6ab39624254d47dbdd146a941557dc0f` |
| `transfer.cst` | `61` | `dc282fa3e3cf29ad8fa41b30184533bfb9759ac8b7f8dda0555e5884b7b90f26` |
| `_CCarlos/player.gdc` | `19405` | `8161455b5cdd09bdc86c09feadb4738f32327ee2d69aa6ff13ca12f90b04cf56` |
| `_bate em mim/player.gdc` | `45726` | `d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548` |

The mutable tests now check structure and parseability. They do not pin local
save counts, transfer counts, or mutable hashes. Tests that only print old
inventory or old tooltip targets were removed or remain owner diagnostics.

## Production defect: Arcane Missile

The full and compact 248 model paths both generated the Arcane Missile row:

```text
records/skills/playerclass05/arcanemissile.dbr
```

The M30 cohort declaration expected the wrong path:

```text
records/skills/playerclass05/arcanemissile1.dbr
```

The exact production fix changed that one expected path. The focused test now
selects the current row. The current production run selects 10 canonical rows
from 513 generated rows, and the 3/3 Panetti start gates pass.

This was a stale production expected path. It was not a data-record removal,
parser regression, compact-store regression, model regression, or evaluator
change. Before the fix, the missing row was a `SemanticOutputDrift` with an
unresolved data cause. The path trace resolved the cause to the stale
declaration. No evaluator number existed for the omitted row.

The full and compact stores have the same 248 fingerprint, merged record
count, parsed skill type, display name, button class, links, effective level
stats, clear metadata, and generated skeleton count. The full and compact
skeleton files are equal.

## M30 applicability

M30 evidence is **PARTIALLY APPLICABLE**.

The nine-family M30 archive is valid for the same 248 identity and its
recorded evaluator and search identities. Panetti's row was not pooled because
the stale expected path dropped it before start materialization. The current
selection includes Panetti, and all 3/3 current Panetti start gates pass.

The old M30 archive is not rewritten. Its nine-family result remains valid for
the nine families that it contains. The current Panetti start evidence closes
the missing-row explanation without claiming that the old archive contained
that family.

## Semantic disposition

No parser, model, evaluator, ranking, legality, policy, confidence, or search
semantic regression was found.

The evaluator semantic identity and evaluator fingerprint are unchanged. No
evaluator version bump is required. The 248 archetype numeric rows did not
move. Identity changes and mutable-input changes did not produce a comparable
evaluator-number change.

The archive hash fields were removed from the registry. They remain in this
report as evidence only. They do not define runtime identity or compatibility.

## Gates

Focused gates passed:

| gate | result |
| --- | --- |
| registry identity | `6/6` |
| archetype | `1/1` |
| current capture commands | `3/3` |
| store cache | `1/1` |
| mutable live-data smokes | `3/3` |
| current Panetti focus | pass; `3/3` start gates |

Integration gates passed:

- Fast nextest: `1167/1167`, with `67` skipped.
- Full nextest: `1228/1228`, with `6` skipped.
- Documentation suites: `8` suites, zero tests, pass.
- Normal workspace clippy: pass with existing warnings.
- Strict clippy: the old `type_complexity` warning remains. No new warning
  was introduced.

Formatting and active-tree diff checks passed. No old operational fixture,
registry pin, compatibility format, or historical operational path was
restored.

## Remaining evidence and next product milestone

Owner tooltip and roll captures are still absent. This remains an
`OwnerEvidenceGap`. Do not infer those captures from the installed database,
synthetic capture commands, or evaluator output.

The next product milestone is narrow Bloody Pox finalization-path correctness.
The data drift did not cause the Bloody Pox result. Keep live-sheet capture and
improve-topology work as separate evidence lanes.

Recommendation: `MERGE`.
