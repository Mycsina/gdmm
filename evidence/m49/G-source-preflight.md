# M49 G — current public-build lineage and conversion preflight

Status: read-only source research. The only intended write for this assignment is this file. No production converter or canonical BuildSpec was changed, and no evaluator/build/search was run.

## Preflight

- Current behavior: `scripts/gt-builds-convert.py` reads one GT `buildInfo` payload plus GT `itemdb.js` and `calc.js`; resolves IDs to tags, asks `gd-cli map-tags` to resolve tags against current installed records, matches item fields, then emits one `BuildSpec`. It extracts the single `quickbar.mouse1.left` action as a `main_skill` hint. Before conversion, `source_unsupported_features` rejects detected devotion-related skill rows and any `ascendedAffix` equipment fields. It does not currently emit a faithful BuildSpec for any of the four current full public payloads below.
- Relevant files/types: `scripts/gt-builds-convert.py` (`parse_maps`, `source_unsupported_features`, `build_spec_from_gt`); local M48 source snapshots `evidence/m48-product-audit/corpus/raw-gt/*.json`, `calc.js`, `itemdb.js`; canonical target `BuildSpec` in `crates/gd-model/src/build_spec.rs` plus parser in `crates/gd-app/src/parser.rs` (read only here).
- Invariants: `INV-SEM-01/05`, `INV-EPI-01/02/03`, `INV-INT-03`.
- Evidence: live GrimTools calculator pages fetched 2026-10-03; live Crate Entertainment author posts; current browser-served GT mapping assets; pure Python invocation of the existing converter’s map parser and `source_unsupported_features` function over the retained raw payloads.
- Exact gap: the current check blocks conversion before output, and the existing opaque quickbar IDs are button commands (`Skill_PetAttack` or `Skill_Move`), not direct damage heads. The payload retains skill rows and gear layers, including devotions/Ascended fields that the target/converter cannot currently prove preserved. The converter’s “55 devotion allocations” count uses display-name/autocast heuristics; it does not independently establish 55 point-spending stars.
- Planned files for this investigation: only `evidence/m49/G-source-preflight.md`. Any future conversion implementation belongs in `scripts/gt-builds-convert.py` and a separate evidence report `evidence/m49/G-intake.md`; any schema change must stop for root scope review first.
- Impact class: `EVIDENCE` now. Future converter intake is `DATA`/`INTERACTION`; declare `MODEL`/`PERSISTENCE` if BuildSpec representation changes.
- Independent proof required: compare every populated raw source field to the emitted BuildSpec with explicit “preserved / non-semantic / rejected” dispositions; resolve tag IDs using the exact captured GT mapping asset hash; compare mapped record types and item numeric fields; central `BuildValidator` check and BuildSpec serialize/reparse round-trip; negative case proving an unknown GT ID or mismatched map version is rejected. Public GT values are source representation evidence, never combat truth.
- Non-goals: no guessed opaque-ID remapping across game versions; no dropping devotions or Ascended data; no quickbar-command promotion to direct damage; no GD Stash combat use, game-save writing, downloader framework, or public-ecosystem adapter.
- Stop conditions: source payload and current lookup version do not match; any GT ID is ambiguous/unmapped; devotion star versus granted proc row cannot be distinguished; any populated field has no target representation; support would require a new gameplay role or model/schema decision.

## Current source lineage

The four current calculator pages were fetched over HTTPS on 2026-10-03. Each live `window['buildInfo']` object is structurally equal to its checked-in M48 JSON payload. `created_for_build` and `masteries` below are read from that payload, not inferred from the page title. SHA values distinguish the exact current HTML body and the exact embedded object bytes; the checked-in M48 JSON-file hash is also recorded because its pretty-printed file hash is a different byte representation. All calculator pages served the same current asset query stamp `1789115170` (2026-09-11 08:26:10 UTC). Downloaded `itemdb.js` and `calc.js` are byte-for-byte equal to the retained M48 copies, so their recorded SHA-256 values pin the mapping contents used here.

| Build | Current raw URL | `created_for_build`; masteries; level | Current HTML SHA-256 | Embedded `buildInfo` SHA-256 | Equal parsed M48 payload; M48 JSON-file SHA-256 |
|---|---|---|---|---|---|
| Cabalist | https://www.grimtools.com/calc/ZoXG4R9N | `1.3.0.8`; `03,08`; 100 | `32e046a4f493a6c0b4ea9841068c605366f533d1e0396163572c327e484784cd` | `c2cc6211c4a25c3c5c6df51d7becb8bde5e2cce64f8cd8e9b6fb7e69fc94ab68` | yes; `1390cd7fb20a0a515ce7a8985aacc20525d2da566f2c6c26670ae0621fa5135d` |
| Ice pet Conjurer | https://www.grimtools.com/calc/NnMYM8AZ | `1.3.0.8`; `03,06`; 100 | `c32bdec118642f677371a7cca8376483c96c02ced5d35c47e214f59f51d8ec1f` | `d172af760349940cf334801acacd3f29518a00900607538cad98f9857c1ea315` | yes; `c05726335ab5f6a1087913407dd21f3e305a5395590b759c1dbfbbf2af5c3d5c` |
| Physical pet Conjurer | https://www.grimtools.com/calc/2ELAo6PN | `1.3.0.8`; `03,06`; 100 | `437bb812508bc9120f6b866c712e96a5ee4a6ad584f1578414f826e4a685ea03` | `3fe77ec1ab85cdf27c1ea442b72c6ee42993358b8b3c9fed36b0d3a911312c0b` | yes; `97ab106fd945291f4e5497e06f7803b5e957b6293e7fb84ffbc741c58c5fb0ce` |
| Ghol Ritualist | https://www.grimtools.com/calc/N4DWQyxN | `1.3.0.8`; `06,08` (source object keys `1`, `0`); 100 | `18a2f4de241a535061060e19a68964562cf9a18a03c5d69b04184d40fde5b24b` | `de8ccd0ed13f712032cdc77a1288555831a199a90a9f57823ef0bacc692fecff` | yes; `2bc245ae6cccc4e3d2822628d16428edf3e105cdd7f484ef5f3a96d96ae677b1` |

| Lookup asset | Served URL/query | SHA-256 | Byte-equal to retained M48 asset |
|---|---|---|---|
| GT `itemdb.js` | `https://www.grimtools.com/db/itemdb/itemdb.js?1789115170` | `a2b5f1f3e2c8ca08e5bfc2933dd890a5313a06dba7b7036770c72a133e051842` | yes |
| GT `calc.js` | `https://www.grimtools.com/calc/calc.js?1789115170` | `263c223b5efcd8aaf57dcf4b46913dac844f3521f969de3863756c4419ae0964` | yes |

This establishes current payload/lookup snapshots and their content hashes. It does not establish an official GT semantic-version contract for the opaque skill IDs. The current `sk1349` and `sk1348` map in the captured `eSkills` object to `Skill_PetAttack` (`tagSkillDefaultPetAttack`) and `Skill_Move` (`tagSkillDefaultMoveTo`), respectively. They are command bindings, not direct-damage evidence. Current-payload equality with the current lookup snapshot is sufficient to investigate these current 1.3.0.8 sources; it does not authorize applying this lookup to older 1.2.1.6/1.3.0.5/1.3.0.6 fixture payloads. Those remain version-lineage blocked unless their lookup version is recovered.

Primary author sources corroborate the source build identity and context: [Cabalist 1.3.0.8 post](https://forums.crateentertainment.com/t/cold-pets-cabalist-hc-build-guide-1-3-0-8-hc/159619), [Ice Pet Conjurer 1.3.0.8 post](https://forums.crateentertainment.com/t/1-3-0-8-hc-ice-pet-conjurer/159604), [Physical Pet Conjurer 1.3.0.8 post](https://forums.crateentertainment.com/t/1-3-0-8-hc-primal-beastcaller-physical-pet-conjurer/159808), and [Ghol Ritualist post](https://forums.crateentertainment.com/t/1-3-0-1-1-3-0-8-hc-new-ghol-acid-pet-ritualist/153370). These posts establish authors’ shared calculator links and the stated variants; their DPS/time descriptions remain community claims, not evaluator or combat oracles. The Cabalist post says its video used no Ascended bonuses and describes Ascended as optional, while the currently linked calculator payload contains two Ascended fields. Preserve the actual current calculator fields; do not infer the video’s exact source state from prose.

## Current converter loss report

Ran the existing parser against the byte-pinned mapping assets, then called `source_unsupported_features` on the four exact current payloads. No map-tag CLI load or conversion/output generation was performed.

| Build | Raw skill rows | Devotion heuristic rejects | Ascended fields rejects | Converter result |
|---|---:|---:|---:|---|
| Cabalist | 85 | 55 | 2 | rejected before BuildSpec emission |
| Ice Pet Conjurer | 80 | 55 | 0 | rejected before BuildSpec emission |
| Physical Pet Conjurer | 80 | 55 | 13 | rejected before BuildSpec emission |
| Ghol Ritualist | 77 | 55 | 13 | rejected before BuildSpec emission |

The 55-row check is computed by `source_unsupported_features`: rows whose mapped `skillDisplayName` contains “Devotion”, plus some `autoCastSkill` target rows once a devotion name has been seen. `devotionsProgression` and `skillsProgression` are empty in these payloads, so the converter does not have a separate progression list to validate this count. Treat 55 as the exact current rejection count, not the number of allocated constellation stars. The source itself contains all allocated skill rows; parsing and classifying them still needs an independent row-by-row mapping to skill definition, star allocation, and generated trigger effect.

Known source fields that remain outside a conversion proof include populated potions (1 Cabalist, 2 each Conjurer/Ritualist), item skill rows (0 Cabalist/Ice Conjurer, 1 Physical Conjurer/Ritualist), quickbar bindings beyond the single mouse-left hint, and the unsupported Ascended/devotion fields above. Current item/equipment sources contain 14 nonempty equipment slots each; exact equipment layer counts across item, prefix, suffix, modifier, transmute, component, completion bonus, augment and Ascended fields are 42/45/62/58 respectively as read from the live payloads. These counts are inventory checks only. No source/canonical conservation report exists yet, so no “faithful conversion” claim is made.

## Independent conservation oracle and limits

For an accepted G conversion, derive an expected ledger from the raw current source object before conversion: masteries and level; each equipment slot’s base and every populated layer; every skill ID and level, separated into mastery skill, devotion star, generated proc skill, and command; potion/item-skill metadata; all quickbar bindings; source URL, payload hash, `created_for_build`, and lookup asset URLs/hashes. Resolve each GT ID through the pinned matching `itemdb.js`/`calc.js`, then use local typed record class/fields and exact numeric item values to resolve it to one unambiguous record. Compare every raw field with canonical BuildSpec fields and round-trip the canonical spec. A validator pass checks central legality only; it does not prove a GT field was preserved. Unknown IDs and version mismatch must be rejected with exact source paths.

Current blocked questions: the converter does not yet distinguish allocated devotion stars from generated/proc skill rows independently; `BuildSpec` has one main skill while these quickbars select commands; potions and some item-granted action metadata lack an explicit conservation disposition in the current converter; item numeric field equivalence must be included in a future report. Do not drop these fields to make the public builds convert. Full Cabalist/Conjurer/Ritualist pet evaluation also remains behind A/B/D/E support and independent pet oracles.
