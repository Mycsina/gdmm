# M26-D data-drift preflight

Status: **WAITING FOR REVIEWED FIXTURE REFRESH** (evidence-only checkpoint).
This report freezes the installed game-data identity and the observed failure
inventory. It does not repin a fixture or alter evaluator, search, or study
semantics.

Date: 2026-09-03
Branch: `m26d-data-drift`
Source: `115c7a0fdb490260833def0ad25b037cc9f2e8aa` (`m23/integration`)

## Preflight contract

- Current behavior: the installed game is build `24825149`, but the strict
  live-data registry and all archetype/capture manifests accept only builds
  `24512838` and `24619876`. Tests therefore fail closed on identity before
  making a historical fixture claim.
- Relevant code: `gd-cli dev census`; `gd-data` live-data registry and ARZ/ARC
  loading; `gd-model` save/transfer and roll validation; `gd-search` live-data
  confidence/search acceptance tests.
- Invariants: `INV-EVAL-01`, `INV-EVAL-04`, `INV-EVAL-05`, `INV-EPI-01` through
  `INV-EPI-04`, `INV-ENG-03`, and `INV-ENG-05`.
- Evidence inputs: the installed Steam manifest and payload, `dev census`,
  `fixtures/registry.json`, archetype JSON, capture manifests, current saves
  and transfer files, M26-C close evidence, and focused live-data nextest
  runs listed below.
- Exact gap: there is no reviewed 24825149 registry/fingerprint fixture or
  fresh capture set. The current failures mix identity drift, mutable fixture
  drift, and inherited semantic output gaps.
- Planned files in this checkpoint: this report and the single current-state
  pointer in `STATE.md`.
- Impact class: `DATA` and `EVIDENCE` only. No `MODEL`, `EVALUATION`,
  `SEARCH_COVERAGE`, `SEARCH_PERF`, `RANKING`, or `PERSISTENCE` change is made.

## Installed identity (frozen)

Source directory:
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn`

| Item | Value |
| --- | --- |
| Steam appmanifest build | `24825149` |
| gdmm version source | `steam-manifest` |
| executable SHA-256 | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| loaded-data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |

The direct ARZ census from `gd-cli dev census` is:

| Archive | SHA-256 | Records | Strings |
| --- | --- | ---: | ---: |
| root | `68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6` | 34,182 | 82,843 |
| gdx1 | `a3d0917dbff0337af144ac8b89ed980a8956e72b1c81c434c7ad00098ad2d4f8` | 18,453 | 57,250 |
| gdx2 | `e40df57744bf751c1876a9baa785d3e759cd7bbec4529b44598b458343545a81` | 16,454 | 56,694 |
| gdx3 | `a5ae5024515272f2ba7158c13ebb9cd9920e5206e7f9a31535ca258ffd5ba9b2` | 24,456 | 70,927 |
| **direct total** | — | **93,545** | **267,714** |

The corresponding ARC hashes are root `422d93a7815fad6e9856f762236404d0e49741a21300fa42e491a96f9f503eca`,
gdx1 `85baef4bd2a44eadadbb779c409cfa5238c4b4de2ce5182cb2ed9cf32797093a`,
gdx2 `8aec9207b5dd0b33cb981455ec867d71ebc0d1646fa27e85b59b4556e8d814a1`,
and gdx3 `58383e464eeeae759b26b14e129fe73cd73bda5820e4860321aec2788cc8c180`.

## Repository pins and provenance

| Pin | Fingerprint | Direct ARZ census (root/gdx1/gdx2/gdx3 records) |
| --- | --- | --- |
| `24512838` | `1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1` | 34,117 / 18,449 / 16,454 / 24,283 |
| `24619876` | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` | 34,171 / 18,453 / 16,454 / 24,307 |
| installed `24825149` | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` | 34,182 / 18,453 / 16,454 / 24,456 |

Relative to the latest pin, installed data is `+11/+0/+0/+149` records and
`+27/+2/+4/+338` strings for root/gdx1/gdx2/gdx3. This is confirmed `DATA`
drift, not a reason to repin historical evidence.

Every `fixtures/archetypes/*.json` fixture and both
`fixtures/captures/sorcerer-lvl100/manifest*.json` files remain explicitly
pinned to `steam-build-24619876` / fingerprint `d53bac...`. The old capture
provenance is retained. `fixtures/repin-diff.md` is a historical 246 capture
artifact and is not current 248 evidence.

## Mutable save and transfer inputs (frozen)

Current saves under the live CrossOver user-data directory:

| Save | Size | SHA-256 |
| --- | ---: | --- |
| `_bate em mim/player.gdc` | 45,213 | `ea635ff0c8fb11f197ed1cac8ef9c831a3f27763567cd6d88c69c0a8be665b3f` |
| `__asd/player.gdc` | — | `1bc373b6c4bb691bd51e78032cf32053556c6574fdb82133763b539a804aacb3` |
| `_asd/player.gdc` | — | `49ca0db96a1e3f6ad3b9b3d14b5caadcb9593a18691df8baf816ec10d71debc1` |
| `_eric cantona/player.gdc` | — | `9fbd9da795d4502d8f31f28ef75134542f73574d9df8eca717a53e81db034750` |
| `_sabrina carpenter/player.gdc` | — | `f004efdafb4f1b084e899521f95a2ef5575647388f4ba8c0a688d26c5042be34` |
| `_messi/player.gdc` | — | `41bb93793f8d61d9e0f98eb6bf318eacca023f610ce408501775a15d8019b70a` |
| `_ggg/player.gdc` | — | `30bae4250906ba0f0ff8a18bdde81dea275b84b02ec9eff2e800fbd92dc920a3` |
| `_DamWin/player.gdc` | — | `8f883b63031544916f9e60dc8cb714e7736c489958ca901ef7212ec7ee11534b` |

Transfer files:

| File | Size | SHA-256 |
| --- | ---: | --- |
| `transfer.gst` | 8,106 | `49f3c58fe2b86a7284e6b00635d29364f473edf2b583c6071e054b4700721d54` |
| `transfer.dst` | 14,675 | `d4ab31f3fe752ef25b34b583c8f4b83e6ab39624254d47dbdd146a941557dc0f` |
| `transfer.cst` | 61 | `dc282fa3e3cf29ad8fa41b30184533bfb9759ac8b7f8dda0555e5884b7b90f26` |

The current `_bate em mim` save was modified on 2026-09-02. Historical
`evidence/m23/gear-neighborhood-profile.md` recorded an older `transfer.gst`
(7,840 bytes, SHA `d1eec867db0b015a0ef4bba58c6c8e27a0b6e94b0805bf06544d133e40856e98`),
while `transfer.dst` and `transfer.cst` retained their current hashes. These
inputs are mutable and must be re-captured before attributing their failures
to game-data build drift.

## M26-C and focused failure inventory

The M26-C full run reported 1,170 tests: 1,160 passed, 6 skipped, and 10
live-data/fixture failures. The focused `gd-data` registry run below adds one
current identity-gate failure that was not part of that M26-C ten-case total.
Classification below is the disposition for this checkpoint; it does not alter
M26-C’s accepted controller decision.

| Test or failure | Class | Basis |
| --- | --- | --- |
| `gd-data::real_data::parses_all_databases_live_data` (focused additional gate) | identity drift | installed `24825149`/`689b...` is not a registry pin |
| `gd-cli` compare/capture protocol-table test | identity drift | capture comparison is pinned to 246; current identity is rejected |
| `gd-cli` capture-rolls ingest test | identity drift | same 246 capture identity gate |
| `gd-cli` capture-rolls unmatched-observation test | identity drift | same 246 capture identity gate |
| `gd-cli::archetypes::archetype_regression_table_is_locked_live_data` | identity drift | archetype registry has no 248 entry |
| `gd-model::rollcorpus::corpus_predictions_over_the_installed_saves_live_data` | unknown / mutable fixture drift | 277 triples vs 301 expected; current `_bate em mim` save changed |
| `gd-model::roll_validation::dump_target_records_and_engine_rolls_live_data` | unknown / mutable fixture drift | expected c211 head in imported save is absent; installed DB still resolves the record |
| `gd-model::roll_validation::seed_engine_reproduces_ocr_tooltips_live_data` | unknown / mutable fixture drift | same save-target mismatch; not evidence that the DB record was removed |
| `gd-model::transfer::parses_local_crossover_transfer_files_when_present` | unknown / mutable fixture drift | current `transfer.gst` has 19 gdx2 entries vs expected 17; historical hash differs |
| `gd-search::ablation::owner_build_confidence_classification_live_data` | semantic output drift | expected mechanic wording differs from current `chance-gated additive percent pool` output; inherited owner evidence gap |
| `gd-search::search::owner_build_granted_skills_are_reported_not_silently_zero_live_data` | semantic output drift | current when-hit proc is `Unsupported(... no scheduled stream)`; inherited owner-build model limitation |

The table contains 11 named observations: ten M26-C failing cases plus the
focused `gd-data` identity gate. The three compare/capture cases share one
identity cause but remain separate test cases. No failing case currently
demonstrates a changed evaluator number caused solely by build 248.

## Focused verification

| Gate | Result |
| --- | --- |
| `gd-data` live-data nextest | 5 passed, 1 identity failure |
| `gd-cli` import-save live-data nextest | 6 passed |
| `gd-cli` gear-swap live-data nextest | 1 passed |
| `gd-model` live-data/roll-validation focus | 5 passed, 3 failures (the three mutable/unknown cases above) |
| `gd-model` live-game-data focus | 1 passed |
| `gd-model` transfer focus | 1 mutable/unknown failure |
| `gd-search` live-data focus | 3 passed, 2 inherited semantic-output failures |
| `gd-evaluator` and `gd-rotation` live-data focus | passed |

## Bounded follow-up and stop conditions

A separate data-drift checkpoint may proceed only after review accepts a fresh
248 capture plan. It must:

1. copy the frozen identity and mutable-input hashes into a prospective,
   isolated evidence workspace;
2. generate a prospective 248 registry/archetype diff without rewriting the
   245/246 fixtures or capture provenance;
3. obtain fresh, attributable save/transfer and tooltip/roll captures;
4. rerun identity, parser, import, transfer, and semantic smoke gates, and
   record each changed fixture and fingerprint disposition.

Stop and return to review if any input changes during capture, if a fixture
cannot identify its build/fingerprint, if a failure remains after refreshed
inputs, or if the work would require repinning old evidence, changing
evaluator/search semantics, or modifying search-study artifacts. Recommendation:
**WAITING_FOR_EVIDENCE**.
