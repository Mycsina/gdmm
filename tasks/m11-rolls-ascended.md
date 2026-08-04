# M11 — Ascended-affix legality + imported/min/max rolls (do-now roll work)

- **Phase**: 1
- **Status**: not started
- **Depends on**: M1 (hashing/provenance; coverage of affix fields)
- **Blocks**: M13 (search-space legality), M20 (validation data)
- **Gate**: no (but the legality half must land before M13)

## Context

From the review (revised step 11): the combined "rolls + Ascended + hashing"
milestone splits into do-now vs do-later. Do now (this milestone):

1. Hash and version provenance — already M1; link it here.
2. Ascended-affix eligibility — a legality layer: which items can take
   Ascended affixes (FoA, non-MI items in Ascendant Mode), distinct from
   the existing Magical/Rare-only rule.
3. Import actual rolled values from a save file — the save crack already
   exists; add save → spec import that reads the rolled stat values.
4. Parse min/max ranges when exposed in data or tooltips — the v1.3 UI
   exposes detailed roll ranges (ref [4]), a validation source that does
   not require the complete seed-generation algorithm.

Do later (M20): exact seed-to-roll reproduction, roll probability
distributions, seed optimization. For search, support evaluation modes:
`nominal`, `actual imported roll`, `minimum`, `maximum`, `conservative
percentile`; roll robustness is a second-stage rerank, not search topology.

## Scope

1. **RolledStat model** in `gd-model`/`gd-data`: a stat value carries
   `{nominal, min, max, imported, roll_seed?}` where present; item records
   gain roll ranges where the parser can expose them (else nominal=min=max).
2. **Evaluation modes**: sheet/DPS folding takes a `RollMode`
   (nominal/min/max/conservative-percentile/imported). Search runs on one
   mode; a `rerank` subcommand re-scores a result set under another mode.
3. **Ascended legality**: `AffixOnFixedItem` extended (or a sibling
   violation) — Ascended affixes only on eligible items per the FoA/Ascendant
   rules; the search's `pick_affix_best` respects it.
4. **Save import**: `gdmm import-save <save>` produces a build spec with
   rolled values attached (per-item); used as validation source and to
   answer "does my sheet match the game for this exact item" (ties into
   `validate`).
5. Wire the version provenance (M1) into roll interpretation: ranges are
   meaningless without knowing which data version produced them.

## Non-goals

- No seed-to-roll reconstruction (M20).
- No probability distributions (M20).
- No search changes beyond legality + mode selection.
- No rotation/survival interplay.

## Read first

- `crates/gd-model/src/items.rs` (affixes, rareness gate),
  `validation.rs` (`AffixOnFixedItem`), `search.rs` (`pick_affix_best`),
  `crates/gd-cli/src/main.rs` (`validate`, `resolve`)
- `ROADMAP.md` milestone 11 + refs [4]; `SYSTEM.md` §2 (rarity), §8 item 6,
  §9 (save crack)
- M1 provenance output

## Acceptance criteria

- Save import produces a spec whose rolled values feed folding; a
  validate-mode test compares an imported build's sheet to the known
  reference fixture within jitter tolerance (or fails loudly).
- Ascended legality: a spec with an Ascended affix on an ineligible item
  fails validation; search never emits it.
- Evaluation modes produce the expected ordering (min ≤ nominal ≤ max) on
  a fixture with known ranges; conservative percentile is monotone in the
  percentile.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- import-save <sample-save>
cargo run --release -- validate <imported-spec> --roll-mode imported
cargo clippy --release
```

## Report back

What the save import needed (save-format gaps), the roll ranges found in
data/tooltips, the Ascended rule set implemented, and an
`OPTIMIZER_PROGRESS.md` entry (feasible-set change: Ascended legality;
evaluation semantics change: roll modes).
