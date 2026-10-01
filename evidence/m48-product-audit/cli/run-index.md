# M48 CLI observation index

## Runtime identity

The release CLI was built from source `cf66fb9c8018208b7ea533d5e9d744aa5082b9a5` (`main`) with `CARGO_BUILD_JOBS=1`. Its SHA-256 is `f119bf811576534ed598a17019fda9133deb4d22b2e904290f52c85f82281d98`. The evaluator semantic version for this audit source is `gd-evaluator-semantics-2026-09-20-v12`; the old v11 value came from a historical `STATE.md` line and was incorrect. CLI output reports data fingerprint `2866015982123520430`, evaluator identity `3706742198899839596`, and nominal-roll identity `7318110308922222839`.

The installed-data provenance emitted in raw logs is Grim Dawn Steam build `24825149`; executable SHA-256 `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e`; data fingerprint SHA-256 `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`. The data set has base + GDX1 + GDX2 + GDX3 (FoA), 82,448 records.

## Command and metric manifest

Every JSON command manifest below stores the full argument vector, exit code, elapsed seconds, raw log path, and front path where applicable. The paired TSV stores extracted case metrics and input hashes. Raw stdout/stderr and `/usr/bin/time -lp` observations are in `raw/`.

| Run group | Command and source artifacts | Metrics / extracted results | Rows or runs |
|---|---|---|---:|
| Nominal corpus, default static and rotation | Commands are `target/release/gd-cli build <fixture>` and `target/release/gd-cli build <fixture> --rotation`; each argv and log is in [`raw/`](raw/). | [`case-metrics.tsv`](case-metrics.tsv) | 10 fixtures × 2 = 20; all exit 0; total wall 53.33 s; median 2.66 s |
| Explicit target / static and practical contexts | [`target-context-metrics.tsv`](target-context-metrics.tsv) points to each exact raw command log and its context. | [`target-context-metrics.tsv`](target-context-metrics.tsv) | 20 |
| Authentic save imports, no selected main skill | [`import-summary.tsv`](import-summary.tsv), raw import logs listed in its last column. | [`save-import-outcomes.tsv`](save-import-outcomes.tsv) | 9 input copies; 7 imported, 2 decode errors |
| Explicit main-skill import selection | [`import-selected-main-commands.json`](import-selected-main-commands.json) | [`import-selected-main.tsv`](import-selected-main.tsv) | 7 selected-main runs |
| Authentic imported-save static/practical evaluation | [`save-evaluation-commands.json`](save-evaluation-commands.json) | [`save-evaluation-metrics.tsv`](save-evaluation-metrics.tsv) | 7 saves × 2 = 14 |
| Bounded nominal/hypothetical improve | The retained run evidence is [`nominal-search-source.tsv`](nominal-search-source.tsv), the three `ascendant-product-context-nominal/*.json` inputs, [`improve-search-summary.tsv`](improve-search-summary.tsv), the three `improve-hypothetical-nominal-*-practical-60s-512.txt` logs under [`raw/`](raw/), and the matching [`front/`](front/) JSON outputs. An exact `argv` manifest for these three successful runs is not present. | [`improve-search-summary.tsv`](improve-search-summary.tsv) | 3 runs, each requested 60 s / 512 candidate evaluations |
| Imported-roll improve requests | Full `argv` in [`improve-save-commands.json`](improve-save-commands.json); associated input specs, logs and any front paths are named in that manifest. | The three `improve-save-*-practical-60s-512.txt` logs under [`raw/`](raw/) | 3 requested runs; all exit 1 in about 2.6 s |
| Focused passive-head and `--only` conflict cases | Full `argv` in [`improve-diagnostic-commands.json`](improve-diagnostic-commands.json). | Raw logs [`improve-diagnostic-wpsdar-passive-1s.txt`](raw/improve-diagnostic-wpsdar-passive-1s.txt), [`improve-diagnostic-pet-only-conflict-1s.txt`](raw/improve-diagnostic-pet-only-conflict-1s.txt) | 2 runs; each exit 1, elapsed 4.248 s and 2.504 s |
| Controlled Master of Death passive pair | Full `argv` in [`pet-masterdeath-commands.json`](pet-masterdeath-commands.json). | [`pet-masterdeath-metrics.tsv`](pet-masterdeath-metrics.tsv) | 6 runs |
| Owned inventory build and improve | Exact inventory inputs and output envelopes: [`inventory-pools/`](inputs/inventory-pools/); raw command logs [`inventory-build-ccarlos.txt`](raw/inventory-build-ccarlos.txt), [`inventory-build-ccarlos-with-transfer.txt`](raw/inventory-build-ccarlos-with-transfer.txt), [`improve-owned-ccarlos-practical-60s-512.txt`](raw/improve-owned-ccarlos-practical-60s-512.txt), and [`improve-owned-ccarlos-transfer-practical-60s-512.txt`](raw/improve-owned-ccarlos-transfer-practical-60s-512.txt). | Raw logs and inventory envelopes | Save-only: 44 rows, 39 resolved, 5 dropped. Player + transfer: 210 rows, 67 resolved, 143 dropped. |

`build` runs the central `BuildValidator` error-severity checks. The command does not apply `BuildPolicy`. The full raw observations remain the source for exact printed DPS, confidence, warnings, and failure text.

## Save import and level fields

Nine Steam Cloud character saves were copied into `/private/tmp/gdmm-m48-cli.13szWD/` for CLI import. [`save-copies.tsv`](save-copies.tsv) records each copied file's size, SHA-256, and original path. The copies were used only as read inputs; the copied bytes are not included in this evidence tree.

For example, [`inputs/imported-saves/_eric-cantona.json`](inputs/imported-saves/_eric-cantona.json) retains `source.level: 33`. The corresponding selected-main JSON retains the same source field. `gd-app::parse_build_spec` currently initializes the canonical `Build` with `level: 100` (`crates/gd-app/src/parser.rs:224`). Thus the save source level and the level used by the parsed build differ in this sample. The nominal search source specs retain their source metadata in [`nominal-search-source.tsv`](nominal-search-source.tsv) and the linked JSON inputs; `save-evaluation-metrics.tsv` does not include a source-level column.

## Owned-pool dropped-row fields

`inventory-build` records its merged snapshot row counts and unresolved count. On the observed inputs it reports no unresolved rows. `improve` then resolves the same envelope's `base_record` paths against `ItemDb`; its raw output reports only aggregate entries/resolved/dropped counts. In `crates/gd-search/src/item_pool.rs`, a row with an empty `base_record` is assigned reason `item has no base_record`; a nonempty path absent from `items.by_path` is assigned reason `base record is absent from item database`. `ItemDb::build_item_db` stores `ItemEnchantment`, crafting-material `ItemRelic`, and `LootRandomizer` rows in augment/component/affix pools, while `by_path` is populated only from `parse_item` gear records. The shared-player-plus-transfer envelope contains 53 `records/items/materia/*` rows and 56 `records/items/crafting/*` rows; examples are `records/items/materia/compa_bristlyfur.dbr` and `records/items/crafting/consumables/xppotion_malmouth.dbr`. Other path groups present include 16 `faction`, 8 `misc`, 4 `enchants`, 4 story `signs`, 3 `loreobjects`, 2 `rewards`, and 1 `questitems` rows. Its first `items` row is source `Equipped`, slot `Head`, with `base_record: records/storyelements/signs/signh.dbr`. Existing improve output does not attach unresolved status/reason to individual rows, so those path-category counts are input counts, not asserted per-row drop counts.

## Scope notes

Nine nominal GrimTools specs in the corpus have attributed source URLs with their recorded source versions; `tanky-dps.json` is source-neutral. Input/source versions are listed in [`case-metrics.tsv`](case-metrics.tsv), while conversion fidelity and omitted fields are recorded separately in the corpus audit. These nominal BuildSpecs are not save imports or in-game reference captures. Search candidate evaluations count complete candidate builds; internal full evaluator requests are separately recorded in `improve-search-summary.tsv`.

## Scratch-copy cleanup

After CLI collection, the generated `/private/tmp/gdmm-m48-cli.13szWD/` directory was removed. Before removal, its 9 copied save files matched [`save-copies.tsv`](save-copies.tsv), and its 3 transfer copies matched the source fingerprints in `inputs/inventory-pools/ccarlos-with-transfer.json`; all corresponding originals still matched those hashes. The scratch directory is absent, and the original save files remain.
