# M43 — Waist Armor and Jewelry affix families

Status: `IMPLEMENTED / FOCUSED-GATES-PASSED`; evidence confidence: `SUPPORTED`.

## Observation

The ignored `target/belt-affix-rule/findings.md` was the preliminary
Woven-only report. Its conclusion that generic belt applicability remained
unknown was correct for that limited evidence and is preserved unchanged. The
later `target/belt-affix-rule/report.json` supersedes it for slot-wide
inference: the fingerprinted corpus audit contains four affixed copies across
three Waist base paths, with exact table-leaf joins beyond Woven Cord. The
installation is Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`; the user
confirmed the save is unmodded. The report shows:

- `a02_waist001.dbr` has prefix `b_ar019_je.dbr`, a leaf of accessory prefix
  tables classified as Jewelry only.
- `a05_waist001.dbr` has suffix `a040b_off_dmg%pierce_03_je.dbr`, a leaf of
  Jewelry-only accessory suffix tables. This independently confirms
  Jewelry-table use on a second base path.
- `a05_waist001.dbr` also has `b_ar027_ar.dbr`, linked from Armor and Jewelry
  tables. `a06_waist001.dbr` has `ad014b_res_coldpoison_03.dbr` and
  `b_ar104_ar_b.dbr`, each reachable from Armor and Jewelry tables.

All 309 installed Waist records use `ArmorProtective_Waist` and
`database/templates/armor_waist.tpl`. The audit found no per-record ordinary
affix-family selectors beyond the shared template, classification, and cost
formula fields. Direct ARZ table leaves, rather than affix filenames alone,
establish these family links.

## Interpretation

The later multi-base evidence supersedes the preliminary Woven-only UNKNOWN
disposition for slot-wide applicability. Jewelry-only leaves occur on two
distinct Waist base paths; Armor and Armor+Jewelry leaves occur on the same
corpus. Together with the shared type/template and lack of per-record
selectors, this supports one ordinary Waist family set: `Armor` + `Jewelry`,
with confidence `SUPPORTED`. `JewelryRing` remains excluded because the
evidence identifies no ring-only Waist link and the game data distinguishes
those tables from general accessory tables.

The exact `Game.dll` table-dispatch control flow was not established. Static
symbols locate item randomization and prefix/suffix table APIs, but do not prove
the branch selecting these tables. This finding is supported by multiple
unmodded item observations and the fingerprinted table graph, not engine-level
confirmation. One other corpus affix (`a060b_off_dmg%firecold_01_je`) had no
matching table leaf in the retained query and is not used as evidence.

## Decision and implementation

`affix_families_for_item` now returns `Armor` + `Jewelry` for Waist, without
`JewelryRing`. Central legality and ordinary search already consume this shared
family rule. The change affects `MODEL`, `LEGALITY`, and `SEARCH_COVERAGE`; it
does not change evaluation numbers, Build or persistence schemas, evaluator
semantic identity, or benchmark identity. It does not classify
`/prefixunique/`; that import blocker remains separate.

## Verification

- `cargo test -p gd-model affix`: 13 passed, 0 failed.
- `cargo test -p gd-search affix`: 7 passed, 0 failed.
- `cargo fmt --all -- --check`: passed.
- Strict focused Clippy (`cargo clippy -p gd-model -p gd-search --all-targets
  -- -D warnings`) remains blocked by existing `clippy::type_complexity`
  findings in `gd-model/src/build_spec.rs:380` and
  `gd-model/src/rollcorpus.rs:1852`; neither file is changed by M43.
- Non-strict focused Clippy (`cargo clippy -p gd-model -p gd-search
  --all-targets`) passed with existing warnings across the workspace packages.

The model tests cover Armor-only, the exact Woven Jewelry prefix, a Jewelry-only
suffix on a second Waist base, an Armor+Jewelry shared leaf, and negative
JewelryRing-only, Shield-only, weapon-only, and wrong-polarity cases. A
central-validator test accepts the Woven prefix on Waist. The search test
selects Jewelry prefix and suffix affixes for Waist while retaining the Armor
controls for Head and Jewelry controls for Amulet.

## Remaining limits

The evidence establishes observed legal outputs on multiple bases in the
supported installation, not a complete engine dispatch trace or an exhaustive
statement about modded data. Prefixunique import classification is still
unresolved. Exact-save acceptance remains blocked by that separate import
issue.
