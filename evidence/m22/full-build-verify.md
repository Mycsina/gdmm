# M22 full-build verification — BATE EM MIM capture anchor (2026-08-13)

Date: 2026-08-13. Branch: `m22/full-build-verify`. Baseline: 89c51ae.

The owner captured the full level-100 Sorcerer (Grenado build, Mythical
Barrelsmith's pistols) in Ultimate: 26 screenshots covering all three
character-sheet pages, the detailed stat pages, the Grenado tooltip with
gear, and **all 14 equipped item tooltips** (the task briefing expected
legs/waist/medal missing; the capture set contains them — verified against
the DBR records, never inferred). Transcriptions and the capture manifest
live in `fixtures/captures/sorcerer-lvl100/2026-08-13/`.

Model runs: the v11 fixture save (`fixtures/import/sorcerer_v11_fixture.gdc`)
imported, `main_skill` pinned to `records/skills/playerclass02/grenado1.dbr`,
evaluated with `build --scenarios all` (nominal: `/tmp/m22-baseline.txt`) and
`build --roll-mode imported --scenarios all` (`/tmp/m22-imported.txt`),
ledger via `ledger --roll-mode imported` (`/tmp/m22-ledger-imported.txt`).

## 1. Root-cause fixes (capture-proven, no coefficient tuning)

### 1.1 M20 seed-roll reconstruction wired into the evaluator (Imported mode)

The single largest discrepancy class: the evaluator folded item stats at
their record-nominal values, while the game jitters every base-record stat
(the engine's default ±20% draw, `rollengine::BASE_JITTER_PERCENT`) and
scales scale-eligible offensive stats by `attributeScalePercent +
lootRandomizerScale`. The M20 seed engine (`gd_model::rollengine`) already
reconstructed the exact values for the roll corpus; it was not consulted by
the evaluator (`RollMode::Imported` fell back to nominal:
"imported values await seed reconstruction").

Evidence that the records were misread, not that the coefficients were off:
the seed engine over the saved item seeds reproduces every captured tooltip
value exactly — chest fire 52→**85**, lightning 52→**82**, life 780→**808**,
DA 104→**122**; hands 62→**100**/62→**100**/OA 76→**88**; legs 75→**120**/
75→**117**; relic 78→**69**/78→**70**/retal 424-505→**477-553** — all pinned
by the new oracle test (see §4).

Changes:
- `gd_model::build_spec`: `Build.rolls` (per-slot seeds, parsed from the
  spec's `rolls` object) + `imported_slot_rolls()` — replays each seeded
  slot's item seed over its base/prefix/suffix records and returns the
  merged per-field values keyed by vocab index. Unmodeled slots are refused
  (fail-closed, never silent nominal).
- `gd_evaluator::Evaluator`: `imported_slot_rolls` map; `fold_gear` folds
  the reconstructed merged values instead of the nominal per-source stats
  under `RollMode::Imported` (augments/components/relic-bonus stay fixed);
  the weapon-pool extraction reads the same reconstructed values so the
  global-flat subtraction stays consistent.
- `gd_cli`: `build`/`ledger`/`compare-capture` honor `--roll-mode imported`
  via `attach_imported_rolls` (`ledger` and `compare-capture` gained the
  flag).

### 1.2 Roll engine: resistance caps are fixed (zero draws)

`defensive*MaxResist` fields (e.g. Ring 2's `defensiveLifeMaxResist`)
triggered an `Unmodeled` refusal on the live build; the engine's own
documentation says the caps "draw no RNG and are fixed" but `is_fixed` did
not classify them. One-line fix; the engine now echoes them at base value.

## 2. Per-term comparison (captured vs model, `--roll-mode imported`)

Verdicts: MATCH ≤1%, CLOSE ≤10%, FAR >10%. "Captured" values are
OCR-verified twice plus high-zoom crops (see the manifest's provenance).

### Character sheet (page 1)

| Term | Captured | Model | Δ | Verdict |
|---|---|---|---|---|
| Physique | 904 | 905 | +0.1% | MATCH |
| Cunning | 514 | 515 | +0.2% | MATCH |
| Spirit | 1184 | 1184 | 0 | MATCH |
| Health | 12119 | 12120 | +0.008% | MATCH |
| Energy max | 6118 | 6118 | 0 | MATCH |
| OA | 2909 | 2910 | +0.03% | MATCH |
| DA | 2455 | 2456 | +0.04% | MATCH |
| Armor | 1779 | 1779 | 0 | MATCH |
| Health regen | 1454.44/s | 1454.4/s | -0.003% | MATCH |
| Energy regen | 113.41/s | 113.4/s | -0.009% | MATCH |
| Physical resist | 17% | 17.0% | 0 | MATCH |
| Vitality resist (cap) | 83% | 83% | 0 | MATCH |
| 8 remaining resists | 80% (capped) | 80% (capped) | 0 | MATCH |
| Dodge | 0% | 0.0% | 0 | MATCH |
| Block | 0% | 0% | 0 | MATCH |
| Run speed | 145% | 145.0% | 0 | MATCH |
| Attack speed | 155% | 162.0% | -4.3% | CLOSE |

Attack-speed residual (see §5.3): the model's total-speed fold includes
Ultos' +4% (tier2_13e) multiplicatively; without it the model reads
~156-157%. The game's 155% sits between; attribution not proven.

### Resistances (10 rows) — all MATCH (see above).

### Damage-per-hit page (default attack; the model does not evaluate the
default attack — pools only)

| Term | Captured | Model pool | Δ | Verdict |
|---|---|---|---|---|
| Fire modifier | +1410% | 1411% | +0.07% | MATCH |
| Cold modifier | +664% | 665% | +0.15% | MATCH |
| Vitality modifier | +105% | 106% | +0.9% | MATCH |
| Acid modifier | +81% | 82% | +1.2% | CLOSE (rounding) |
| Chaos modifier | +81% | 82% | +1.2% | CLOSE (rounding) |
| Physical modifier | +264% | 231% | +33 pp | FAR — open question (§5.1) |
| Pierce modifier | +115% | 82% | +33 pp | FAR — open question (§5.1) |
| Trauma modifier | +256% | 173% | +83 pp | FAR — open question (§5.1) |
| Lightning modifier | +2607% | 2858% | -251 pp | FAR — open question (§5.2) |
| Burn modifier | +1424% | 1446% | +1.5% | CLOSE |
| Electrocute modifier | +2409% | 2445% | +1.5% | CLOSE |

### Grenado tooltip (with gear)

| Term | Captured | Model | Δ | Verdict |
|---|---|---|---|---|
| Level | 12 + 14 | 26 (12 pts + 14 gear) | 0 | MATCH |
| Energy cost | 40 | 40.0/use | 0 | MATCH |
| Charges | 3 | 3 | 0 | MATCH |
| Recharge | 1.2 s | 1.152 s (displays 1.2) | 0 | MATCH |
| Radius | 5.3 m | 4.5 m | -15% | FAR — provable (§5.4) |
| Lightning min | 110893 | 98700 | -11% | FAR — §5.5 (conversion, E's task) |
| Lightning max | 132400 | 114466 | -13.6% | FAR — §5.5 |
| Knockdown | 100%, 4-6 s | — (not modeled) | — | open question |

With the known conversion delta added back (§5.5), the model's minimum
reaches ~110.2k vs the captured 110.9k (+0.7% residual).

### Item tooltips: 14/14 slots — every stat line matches the engine output
exactly (regression-pinned for chest/hands/legs/relic; the amulet's
60/38/23 was already the M20 acceptance oracle). Before this session the
model was off by up to ±63% on individual item stats (e.g. chest fire 52
vs the game's 85).

## 3. Fix effects (captured vs before vs after)

| Term | Captured | Before (nominal) | After (imported) | Verdict |
|---|---|---|---|---|
| Health | 12119 | 12006 (-0.93%) | 12120 (+0.008%) | MATCH |
| Physique | 904 | 896 (-0.9%) | 905 (+0.1%) | MATCH |
| Spirit | 1184 | 1173 (-0.9%) | 1184 (0) | MATCH |
| OA | 2909 | 2913 (+0.14%) | 2910 (+0.03%) | MATCH |
| DA | 2455 | 2446 (-0.37%) | 2456 (+0.04%) | MATCH |
| Energy regen | 113.41 | 112.6 (-0.7%) | 113.4 (0) | MATCH |
| Health regen | 1454.44 | 1454.1 | 1454.4 | MATCH |
| Physical resist | 17% | 15% | 17% | MATCH |
| Grenado lightning min | 110893 | 82427 (-25.7%) | 98700 (-11.0%) | FAR (§5.5) |
| DPS (model) | — | 207908 | 248773 | — |

The model's headline DPS moved from 207,908 to 248,773 (+19.7%) purely by
reading the game's actual item rolls — the previous figure understated the
build because the records were folded at nominal values.

## 4. Regression tests

- `gd_model::rollcorpus::m22_experiment::experiment_roll_legendary_base_stats_against_2026_08_13_tooltips`
  — the seed engine reproduces 34 captured tooltip values across chest/
  hands/legs/relic exactly (seed-per-item from the fixture save).
- `gd-cli tests/import_save.rs::imported_build_reproduces_the_2026_08_13_capture_sheet_live_data`
  — the imported fixture evaluated with `--roll-mode imported` must land
  within one display unit of every captured sheet term (physique/cunning/
  spirit/life/OA/DA/regen within ±1; energy and armor exact).

## 5. Remaining FAR items as open questions

### 5.1 Physical/Pierce/Trauma pools: +33/+33/+83 pp
The game's default-attack page shows Physical 264%, Pierce 115%, Trauma
256%; the model folds 231/82/173. Fire/cold/vitality/acid/chaos agree
within rounding, so the pools themselves are proven correct — the physical
family alone diverges by ~+33 pp (phys, pierce) and +83 (trauma). The
attribute-derived bonuses (Cunning grants ~+0.41%/pt physical & pierce,
+0.46%/pt duration = only ~+2 pp at 514 cunning) cannot explain it.
Hypothesis: the default-attack page folds the weapon's own implicit
contribution (armor-piercing / weapon-damage structure) or an
`offensivePhysicalModifier` source the model buckets differently. Needs
the default-attack evaluation; not proven, not fixed.

### 5.2 Lightning pool: the model counts Ultos' +250%, the sheet does not
Captured lightning modifier 2607% vs model 2858%; the delta is exactly the
devotion star `records/skills/devotion/tier2_13e.dbr`
(`offensiveLightningModifier 250`, Ultos — tagDevotion_B13). The game's
Grenado tooltip minimum is internally consistent with the 2607% pool (see
§5.5), so the game really excludes that star's 250 from the sheet's
lightning pool while including the star's +4% total speed (run speed
matches). No record-level explanation found (the star is a plain passive);
left unfixed.

### 5.3 Attack speed 155% vs 162%
Model: (100 + 10 gloves + 6 relic) × (1 + 20% VF + 10% + 10% pistols + 4%
Ultos total speed) ≈ 162%. Without Ultos' total speed the model reads
~156%, straddling the captured 155. The VF total-speed level (20% at
effective level 23 per `vindictiveflame1.dbr`) is data-verified. Not
proven; CLOSE, left unfixed.

### 5.4 Grenado radius 4.5 m vs 5.3 m
The Crossfire's skill modifier `records/skills/itemskillsgdx1/skillmodifiers/upgradedgdx1/gun1h_d009_grenado.dbr`
carries `explosionRadius = [0.8]` (+0.8 m) — the model's clear metadata
parses only the skill chain, not item skill modifiers, so 4.5 m instead of
5.3 m. Provable in the records, but the clear-metadata plumbing
(`clear_metadata` over `parse_skill` chains) is not wired for item
modifiers; the fix is mechanical and only touches the clear score. Left
unfixed to keep this session's blast radius on the evaluator core (no
search-side churn); recorded here for the owner.

### 5.5 Conversion delta (task E's domain — reported, not fixed)
Captured: Crossfire "44% Fire → Lightning", Salvo "40% Fire → Lightning";
both records read `conversionPercentage = [45]`. The game scales the
conversion with the item level (attribute scaling), the model applies the
raw 45% once instead of the scaled sum (~84-89%). Adding the missing fire
conversion to the model's flat pool brings the Grenado minimum to ~110.2k
vs the captured 110.9k. Task E owns conversion semantics.

### 5.6 Crit damage +7% vs model +2%; healing increase +36% (unmodeled)
The damage-per-hit right column pairs "+7%" with Critical Damage (band-
verified); the model's sheet crit_mult is 1.02 (+2%). No record-level
source for the remaining 5 pp identified. Healing Increase is not modeled
at all. Both are display-side terms; recorded as open questions.

### 5.7 CC resists (stun 79%, disruption 34%, freeze 74%, life-leech -25%)
The survival line prints `CC resist 0/0`; the captured defense page lists
full CC resist values. CC-resist folding for survival is task C's domain
(along with the Beronath burst/sustain calibration). The -25% life-leech
value is the game's own display (OCR'd twice).

## 6. Vindictive Flame state

The model counts VF regen for the imported save: the folded total regen is
1454.4/s and the in-game sheet's "Health Regeneration" row reads
**1454.44** — the model and the sheet agree to the display unit, i.e. the
sheet value includes VF's `characterLifeRegen` (256/s at effective level
23 per `vindictiveflame1.dbr`) and the model reproduces it. The Beronath
event-log observation of ~372/s + ~770/s pulses does NOT contradict the
sheet: the sheet is the out-of-combat potential, the event log is combat-
observed regen. The survival-model question (model sustain 1454/s vs
observed ~372/s) remains open and belongs to the M22-C survival
calibration, not to the sheet anchor.

## 7. Verification

- `cargo fmt --check` — clean.
- `cargo clippy --workspace --all-targets --all-features` — 0 errors
  (pre-existing warnings only).
- `cargo nextest run --release` — 554 passed, 47 skipped (was 553; the new
  import-save capture test added), 0 failed.
- `cargo nextest run --release --profile full` — 597 passed (7 slow),
  4 skipped, 0 failed (was 595; the two new tests added).
- `cargo test --doc --workspace` — all ok.
- Bench regression `bench restricted-r1-skills --seconds 10 --search-mode
  alns`: still reaches the pinned optimum (430.86, gap 0.00%, 1.68M
  evals/s). The optima table fingerprint `gdmm-m21-block-recovery-source-leech-v1`
  and `fixtures/bench/optima.json` are untouched — search evaluates at
  nominal rolls and the evaluator changes are no-ops on that path (the
  nominal `build --scenarios all` output is identical except for
  pre-existing per-run circuit-breaker HashMap ordering).
- The nominal baseline run (`/tmp/m22-baseline.txt`, pre-change) vs a
  post-change rerun: identical values everywhere.
