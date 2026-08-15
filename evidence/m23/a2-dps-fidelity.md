# M23 A2 — DPS fidelity closure (dps discrepancy ledger)

Session 2026-08-15, worktree `m23/a-fidelity`. Scope: the A2 open items from
`knowledge/05` (B's remaining FARs), `knowledge/10` items 1-5, and the M23
carry-over registry. Every number below was produced against the installed
game data (steam-build-24619876, fingerprint
d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d) with
`--roll-mode imported` unless stated.

## Anchors (checked before and after every change)

- Game sheet DPS anchor: 160,642 (2026-08-03 and 2026-08-13 captures,
  identical; the build did not change).
- Model sheet line: 153,043 (-4.7%) — BEFORE this session and AFTER all
  changes of this session. No damage-semantics change landed, so the anchor
  discipline holds: 160,642 vs 153,043 unchanged.
- Engine roll validation: `roll_validation` 122/122 OCR tooltip values
  reproduced (passed, release).

## Per-item disposition

### 1. Conversion question (task E) — VERIFIED, no change

Crossfire's 44% fire-to-lightning (and Salvo's 40%) are applied to the main
hit: `gear_conversions` includes the off-hand weapon, affixes, augments,
components, sets (only the main hand is excluded — its conversions already
apply to the weapon pool). The ledger shows the effect:
`Lightning hit = (412.2 own + 3338.9 converted-in) x (1 + 2858/100)`.
The Grenado tooltip min/max residual (-11/-13.6% in the KB) is the same
sheet-line residual as item 2 — no separate conversion defect. The KB's
"tooltip min/max" numbers predate the current data state and the A1 merge.

### 2. Sheet/combat residual 153,043 vs 160,642 (-4.7%) — ATTRIBUTED, 2 capture requests

Current decomposition (exact arithmetic, all types):

| type | game sheet | model pct + global | model - (game) | note |
|---|---|---|---|---|
| fire | 1410 | 1329 + 82 = 1411 | +1 | match |
| cold | 664 | 583 + 82 = 665 | +1 | match |
| aether | 414 | 333 + 82 = 415 | +1 | match |
| vitality | 105 | 24 + 82 = 106 | +1 | match |
| acid | 81 | 0 + 82 = 82 | +1 | match |
| chaos | 81 | 0 + 82 = 82 | +1 | match |
| lightning | 2607 | 2776 + 82 = 2858 | +251 | the Tempest star |

The lightning delta is +250-251 = the Tempest constellation's tier2_13e star
(offensiveLightningModifier 250, total speed 4, stun 15). The game's sheet
excludes it (the KB's "Ultos star pool" label names this star; the
constellation record FileDescription is "Tempest"; tier3_14d is the one whose
FileDescription is "Ultos"). Every other type reconciles to +/-1 with the
global % damage (82) folded, so the model's per-source folds, the elemental
fold, and the imported rolls are exact on this build.

Residual ledger:
- Missing `|base| x bonus/100` skill-side pool term: the model evaluates
  `bonus = 0` (build.rs comment at collect_skill_inputs); the game's tooltip
  multiplier needs skill terms ~1,873.5 vs the model's 432. Source of the
  "Mod" entries unestablished — WAITING_FOR_OWNER_EVIDENCE (capture request 1).
- Tempest star over-fold: +251 lightning inflates the sheet line —
  WAITING_FOR_OWNER_EVIDENCE (capture request 2).
- Imported-roll inflation: CLOSED. With the real rolls the pools reconcile
  to +/-1 per type; the roll engine is pinned by 122/122 tooltip values.

### 3. FoA Ascension ("Augmented") boosts — CLOSED by imported rolls

The KB residuals (belt fire 85 vs 56, medal lightning 168 vs 118, legs
lightning 120 vs 75) describe the pre-rolls nominal fold. The game's
"Augmented" items are the SAME base records whose stats roll (the engine's
BASE_JITTER_PERCENT 20 + attributeScalePercent 40 — the tooltip ranges
[84-126] etc. are 105 +/- 20%). Under `--roll-mode imported` the model folds
exactly the captured values: Waist fire 85 / lightning 59, Medal lightning
168, Legs lightning 120 (roll_validation OBSERVED pins 122 values; new
live-data test asserts the per-slot folds).

### 4. Medal "imported at the wrong tier" — CLOSED (OCR artifact)

The save's medal record is b004d_medal (itemLevel 84). The game tooltip's
"Required Player Level: 90" is the SUFFIX's requirement
(records/items/lootaffixes/suffix/a031b_off_dmg%lightning_09_je.dbr:
levelRequirement 90); the game displays the max of base/affix/addon
requirements. The model validates each source's reqs[0] against the build
level (validation.rs). No tier error; the lvl-84 record is correct.

### 5. Attack speed / crit damage / leech displays

- Crit damage: game +7% — the model folds 2 (Elemental Infusion) + 5 (the
  Ultos 14d star) = 7. The KB "+7% vs +2%" residual is stale (the star fold
  was already in place; the display simply never printed the pool). The
  sheet display now prints `crit_damage +X%`; new tests pin 7 (synthetic
  star fold + live capture line).
- Attack speed: model 162 vs game 155. Sources verified: AS 26 (hands 10 +
  relic 6 + stars 22c/22f 10), TS 43 (VF 19 + guns 10+10 + Tempest 13e 4),
  display factor 0.96 (dual-ranged). Excluding the Tempest star (-4) gives
  158; the remaining -3 vs game is part of capture request 2. Display-only.
- Life leech: the sheet displays the folded pool 10.0% (source: folded
  offensiveLifeLeechMin). The KB's "-25% display" residual has no current
  counterpart (no negative leech folds). The game's "Life Steal" sheet row
  was not OCR'd in either capture session — capture request 3.

### 6. Rotation-mode sheet line 0.0 — FIXED

`gd-rotation` set sheet_dps/sheet_per_hit to 0.0. The rotation result now
carries the main skill's isolated sheet-mode terms (per-hit x isolated rate)
exactly like the static path; `BuildResult::sheet_rate` reports the isolated
rate while `rate` keeps the achieved rotation rate; the SHEET-MODE print
uses the isolated identity. Why the old behavior was wrong: rotation mode
silently lost the game-sheet comparison the diagnostic exists for.
Before: rotation SHEET-MODE line absent (0.0). After: 153,043 (per-hit
115,671 x 1.323) — identical to static, verified on the acceptance build.
Regression test: `rotation_mode_sheet_line_matches_the_static_sheet_line`.
Diagnostic only: sheet_dps/sheet_rate are not part of any rank key, cache
key, or canonical hash, so no EVALUATOR_SEMANTIC_VERSION bump applies.

### 7. Legs DA "runs opposite" — CLOSED by imported rolls

The upgraded d012_legs record nominal DA is 80; the game's rolled 65 (in
[64-96], 80 +/- 20%). Under imported mode the model folds 65. The
roll_validation OBSERVED table pins 65.

## Changes in this session

- crates/gd-rotation/src/lib.rs: rotation sheet line (fix + test).
- crates/gd-evaluator/src/build.rs: BuildResult::sheet_rate; sheet display
  (crit_damage + life_leech); SHEET-MODE print uses sheet_rate; star-crit
  fold test.
- crates/gd-evaluator/src/delta.rs, quality.rs; crates/gd-search/src/
  search.rs: BuildResult construction sites (new field).
- fixtures/acceptance/sorcerer_ZP4m7YGZ.json: attached the real character's
  roll seeds (from fixtures/import/sorcerer_v11_fixture.gdc, gear 1:1
  verified slot-for-slot); updated the assumptions note.
- crates/gd-cli/tests/import_save.rs: live-data regression test
  (acceptance fixture with imported rolls reproduces the capture: sheet
  stats, crit_damage +7%, SHEET-MODE 153,043, per-slot 85/59/168/120).

## Capture requests (WAITING_FOR_OWNER_EVIDENCE)

1. RE: the skill-attribute "Mod" entries. Decompile `SkillAttributeStore`
   load / `SkillAttributeAccumulator` fill to identify the record field(s)
   feeding the `bonus` slot of `base + |base| x bonus/100` (pool formula,
   KB 04). Needed: a named record field, not a fitted value. This is the
   only remaining sheet-line term.
2. RE or capture: why the game's sheet pool excludes the Tempest
   tier2_13e star (+250% lightning, +4% total speed, +15% stun). Capture
   option: respec Tempest out of the devotion layout in town and re-read
   the sheet's Lightning Modifier row (expect 2607 unchanged if the game
   excludes the star; 2357 if it counts it). Also resolves the remaining
   attack-speed display delta (-3 after the star's 4 is removed).
3. Capture: the game sheet's "Life Steal" row for this character (the
   model displays 10.0%; neither capture session OCR'd the value).

## Anchor re-check result

160,642 (game) / 153,043 (model, imported) — unchanged before and after;
no fixture re-pin, no EVALUATOR_SEMANTIC_VERSION bump (no evaluation
semantics changed; sheet_dps/sheet_rate are diagnostic-only and absent from
every cache key and rank term).
