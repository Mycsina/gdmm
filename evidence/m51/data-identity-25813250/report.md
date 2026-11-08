# Installed Grim Dawn data identity census (preliminary evidence)

Prepared read-only for a future registry review. This is not a repin and does not authorize one.

## Installed identity receipts

- Steam app ID: `219990`; appmanifest `buildid` and `TargetBuildID`: `25813250` (`.../steamapps/appmanifest_219990.acf:13,21`). The manifest has `StateFlags=4`, `UpdateResult=0`, and `BytesDownloaded == BytesToDownload` (lines 7, 16–18), supporting that the manifest reports the installed depot state.
- Game directory: `/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn`.
- `Grim Dawn.exe`: 3,812,360 bytes; SHA-256 `4141df36bac1fdce38d1a53f7b010260d4315354b1adefee2f7f8ea3589b4ef2`.
- `Game.dll`: 9,035,264 bytes; SHA-256 `580ad41cc1c3e4cab6d29e71cb60d3a638079582eb3b5da6eec5ffea54627b7d`.
- Archive and manifest SHA-256, byte sizes, and mtimes are recorded in [`receipt.json`](receipt.json). In particular installed `database.arz` SHA-256 is `9e3532250cdb611a4cc989997c8f97fcec2d6c422063a845e6c43cd538c30603`, matching the M51 restructuring audit.

## Independent ARZ table census

| Archive | Records | Strings | Distinct indexed record paths |
|---|---:|---:|---:|
| base `database/database.arz` | 34,180 | 82,999 | 34,180 |
| `GDX1.arz` | 18,455 | 57,274 | 18,455 |
| `GDX2.arz` | 16,453 | 56,700 | 16,453 |
| `GDX3.arz` | 24,775 | 71,565 | 24,775 |
| Merged exact-byte path union | — | — | **82,744** |

Total table entries across these four files: 93,863; total table strings: 268,538. The expansion locations are the ones tested by `gd-data`'s `expansion_set` (`crates/gd-data/src/provenance.rs:349–361`). `survivalmode*` and `mods` archives were excluded; no claim is made that these are part of the supported base-plus-expansion data set. Exact-byte path equality was used. Pairwise overlaps are in the JSON receipt; they do not encode load precedence.

## Method and source anchors

The independent script is [`arz_census.py`](arz_census.py). It uses only Python standard-library `mmap`, `struct`, streaming `hashlib`, and file metadata. It reads 24-byte headers, string-table blocks, and record-table metadata. It checks table bounds, string indices, and declared payload ranges, but it never reads or decompresses record payloads and never calls `gd-data::parse_arz`, `Store`, model parsers, or fixture repin code.

Format-shape cross-reference only (not execution): `crates/gd-data/src/arz.rs:4–17` defines the 24-byte ARZ v3 header and 28-byte minimum record entry; `:38–67` documents length-prefixed string-table blocks; `:78–125` shows record entries as string path index, type name, three size/offset integers, and 8 trailing metadata bytes; `:175–205` identifies header offsets (unknown/version at 0/2, record-table start at 4, count at 12, string-table start/size at 16/20). Offset 8 is reported only as an opaque `u32`; this census does not assign it meaning. The record-table cursor landed exactly at each declared string-table start for all four archives.

## Registry and interpretation boundary

The existing registry row remains pinned to `steam-build-24825149`, fingerprint `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` (`fixtures/registry.json:4–9`). The capture protocol likewise states 24825149 and retains its old Game.dll pin (`docs/capture-protocol.md:3–7`). Neither was changed. The M51 note already identifies the installed/fixture mismatch (`evidence/m51/restructuring-audit.md:130–135`); this census adds metadata evidence without changing that state.

This is a file/build/table census only. It does **not** establish record decompression success, record/model validity, actual game load order or override behavior, mechanics correctness, or capture validity on build 25813250. No gameplay, UI, save, compilation, test, network, or model parsing was performed. Thus it cannot justify updating registry fixtures, capture oracles, evaluator semantics, or confidence labels by itself.
