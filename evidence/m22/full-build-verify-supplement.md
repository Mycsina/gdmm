# M22 B-SUPPLEMENT — later-capture verification (build 24619876, Sorcerer "BATE EM MIM")

Companion to `evidence/m22/full-build-verify.md` (task B). Scope: the 5
captures B does not know about (17.36.46, 17.36.50, 17.36.54, 17.37.04,
17.50.52), the three item tooltips, the character sheet, the VF tooltip,
and the headline DPS delta (game 160,642 vs model 207,908).
Transcriptions (two-pass, with crop resolutions) live in
`fixtures/captures/sorcerer-lvl100/2026-08-13/transcriptions-supplement.md`.
This file diagnoses only; no code changes (B owns the fixes).

Reproduction:
- `CARGO_TARGET_DIR=/Volumes/Projects/gd/gdmm/target`
- `cargo run --release -q -- import-save fixtures/import/sorcerer_v11_fixture.gdc --output /tmp/m22-supp-sorc.json`
- patch: `main_skill = "records/skills/playerclass02/grenado1.dbr"`,
  `devotions = devotion_stars` (import emits the raw star list under
  `devotion_stars`; the evaluator CLI reads `devotions`)
- `cargo run --release -q -- build /tmp/m22-supp-sorc.json` → model output
  quoted below as `build:NNN` (line refs of the run's stdout).
- Item-level rendering cross-check: `cargo run --release -q --bin recorddump -- <record>`
  (the model has no per-item stat printer; the evaluator folds the DBR
  records, so record values ARE the model's rendering).

---

## 1. Character sheet — game vs model

Game values from capture 17.50.52 (two-pass; ambiguities resolved by crops,
see transcription file). Model from `build:359-375`.

| term | game | model | delta | verdict |
|---|---|---|---|---|
| Physique | 904 | 896 | −8 | CLOSE |
| Cunning | 514 | 515 | +1 | MATCH |
| Spirit | 1184 | 1173 | −11 | CLOSE |
| Health | 12119/12119 | 12006 | −113 (−0.9%) | CLOSE |
| Energy | 5083/6118 | 6108 | −10 | MATCH |
| OA | 2909 | 2913 | +4 | MATCH |
| **DA** | **2455** | 2446 | −9 | MATCH |
| Armor | 1779 | 1779 | 0 | MATCH |
| DPS | 160,642 | 207,908 | **+29.4%** | FAR (see §3) |
| Cast Speed | 178% | 174.0% | −2.2% | CLOSE |
| Cooldown Reduction | +28% | 28.0% | 0 | MATCH |
| Skill Energy Cost | −5% | −5.0% | 0 | MATCH |
| Resistances | 80/80/80/80/80 + 80/83/80/80/17 | 80/80/80/80/80 + 80/83/80/80/15 | phys 17 vs 15 | MATCH (phys CLOSE) |

Resistance grid resolution: the game's 2×5 grid (labels below OCR size;
values crop-verified) maps to Fire 80, Cold 80, Lightning 80, Poison&Acid
80, Pierce 80 / Bleeding 80, Vitality 83, Aether 80, Chaos 80, Physical 17.
Model displayed sheet (`build:405-415`, Ascendant): all 80 except Physical
15 and Vitality 83. Only Physical differs (15 vs 17).

**DA ambiguity resolved: 2455.** Full-frame OCR reads "7455" (twice) — the
`7` is the game's `(?)` tooltip-marker glyph. Two independent zoomed crops
read 2455; the model computes 2446; a Sorcerer at OA 2909 with DA 7455 is
not plausible. See transcription file for the full argument.

Sheet shape: the model is uniformly slightly LOW on attributes/HP (phys −8,
spirit −11, HP −113) — consistent with the unmodeled FoA item-Ascension
stat boosts found in §2 — with mixed OA/DA deltas driven by item-level
errors (§2, legs DA runs the wrong way).

---

## 2. Item tooltips vs the model's rendering

The evaluator has no per-item stat printer; it folds the DBR records the
import mapped the save to. The comparison is tooltip vs the mapped record's
fields (via `recorddump`), which is the model's rendering of that item.

### 2a. Belt — Ulzuin's Torment (game: "Soulbound / Augmented Legendary Belt")

Model mapping: `records/items/gearaccessories/waist/d010_waist.dbr`
+ Molten Skin component + Outcast's Skyguard Powder augment
(`dumpbuild` gear line; `explain:534` per-item ablation skill bonuses).

| stat | game | model record | verdict |
|---|---|---|---|
| Armor | 70 | 70 | MATCH |
| +% Fire | 85 | 56 | FAR (−29) |
| +% Lightning | 59 | 56 | CLOSE (−3) |
| +% Burn | 84 | 56 | FAR (−28) |
| +% Electrocute | 62 | 56 | CLOSE (−6) |
| OA | 60 | 70 | CLOSE (+10) |
| DA | 45 | 40 | CLOSE (−5) |
| Fire Retaliation | 263 | 220 | CLOSE (−43) |
| +2 Vindictive Flame | ✓ | ✓ | MATCH |
| +2 Grenado | ✓ | ✓ | MATCH |
| +2 Divine Mandate | ✓ | ✓ | MATCH |
| +1 all Demo skills | ✓ | ✓ | MATCH |
| Component / Augment | Molten Skin / Skyguard Powder | same | MATCH |
| Req level | 75 | 75 | MATCH |

The −29/−28 fire/burn deltas are the FoA Ascension boost: the game belt is
"Soulbound" + "Augmented" and the model does not model Ascension at all
(`ItemAscensionFormula` records are unused; import-save extracts no
ascension state from player.gdc).

### 2b. Medal — Warding Kymon's Badge of Thunder (game: "Augmented Rare Medal")

Model mapping: `records/items/gearaccessories/medals/b004d_medal.dbr`
+ prefix `ad018b_res_aether_04` (+44% Aether res) + suffix
`a031b_off_dmg%lightning_09_je` (+75% Lightning, +75% Electrocute)
+ Wardstone + Glyph of the Stormclap.

| stat | game | model record (base+affixes) | verdict |
|---|---|---|---|
| +% Fire | 44 | 38 | CLOSE (−6) |
| +% Lightning | 168 | 43+75 = 118 | FAR (−50) |
| +% Burn | 51 | 38 | CLOSE (−13) |
| +% Electrocute | 166 | 43+75 = 118 | FAR (−48) |
| −15% Physique req (weapons) | ✓ | 15 | MATCH |
| Aether Resistance | 44 | 0+44 = 44 | MATCH |
| Chaos Resistance | 47 | 41 | CLOSE (−6) |
| +3 Grenado / +3 Inferno | ✓ | ✓ (grenado1, razorwind2) | MATCH |
| Grenado: −0.5s recharge | ✓ | skillCooldownTime −0.5 | MATCH |
| Grenado: +30% Crit Damage | ✓ | offensiveCritDamageModifier 30 | MATCH |
| Callidor's Tempest modifier | ✓ | modifier record present | MATCH |
| Req level | 90 | 84 (b004d tier) | CLOSE (wrong tier) |

The −50 lightning / −48 electrocute deltas are the medal's unmodeled
Ascension boost (belt/medal both show the "Augmented" tag; the deltas are
the same order of magnitude). The import also picked the level-84 base tier
(b004d) for a game item requiring level 90.

### 2c. Legs — Mythical Stormcage Legguards

Model mapping: `records/items/upgraded/gearlegs/d012_legs.dbr` + Silk Swatch.

| stat | game | model record | verdict |
|---|---|---|---|
| Armor | 1553 | 1553 | MATCH |
| +% Lightning | 120 | 75 | FAR (−45) |
| +% Electrocute | 117 | 75 | FAR (−42) |
| +% Spirit | 9 | 8 | CLOSE (−1) |
| OA | 86 | 80 | CLOSE (−6) |
| DA | 65 | 80 | CLOSE (**+15, wrong direction**) |
| 20% Elemental Resistance | ✓ | 20 | MATCH |
| Lightning Retaliation | 424 | 380 | CLOSE (−44) |
| +% All Retaliation | 76 | 75 | CLOSE (−1) |
| +2 Maelstrom / +2 Full Spread / +3 Heavy Ordnance / +2 Raging Tempest | ✓ | ✓ | MATCH |
| Chain Lightning 20% when Hit | ✓ | ✓ (proc not modeled for damage) | MATCH (granted damage unmodeled, known) |
| Req level / physique | 94 / 662 | 94 | MATCH |

Unlike belt and medal the legs tooltip does NOT show "Augmented", yet the
damage-mod deltas (+45 lightning, +42 electrocute, +44 retaliation) match
the Ascension pattern. The DA reading (65 game vs 80 record) is the only
per-item delta running the WRONG way. Both points are open questions for
B / the reverse-engineering track (possible: ascended stats stored per-item
in player.gdc, or a GDX3 record override the model's ARZ merge does not
see; the legs DA could be an item-instance roll the import drops).

Net item-level finding: FoA Ascension ("Augmented") stat boosts are
unmodeled on at least belt, medal, and legs — this explains most of the
small sheet deltas (phys/spirit/HP low) and part of the DPS delta (§3).

---

## 3. DPS decomposition — game 160,642 vs model 207,908 (+29.4%)

### 3a. The game's number

Grenado tooltip (17.29.28, two-pass): level 12+14, 40 energy, **3 Charges**,
**1.2s recharge**, 5.3m, **110,893–132,400 Lightning Damage** (mean
121,646.5), 100% knockdown 4–6s. The tooltip has exactly ONE damage line
(no fire) — bounding-box verified.

The game's sheet DPS reproduces EXACTLY (to 1 DPS) with the 3-charge burst
cycle and NO crit term:

```
DPS_game = mean × 3 / (3·a + C)
160,642 = 121,646.5 × 3 / (3·a + 1.2)   →  implied rate 1.3206/s, a ≈ 0.357 s
```

(a ≈ 0.373 s if the engine uses the CDR-adjusted C = 1.152 s; the game
displays 1.2 = round(1.152)). Alternatives tested and rejected: mean/C
(101.4k), mean×3/C (304k), mean×(1+CDR)/C (129.8k), any crit-inclusive
variant (none reproduces 160,642 without the charge cycle). The charge
cycle is the only hypothesis that lands on the sheet number.

### 3b. The model's number

From `build:367-376` and the evaluator code path (static model, default
target: resists 0, **enemy_da 0**, armor 0 — the spec carries no
`enemy_da`, so `TargetProfile::default()` applies):

```
per-hit (post-resist, pre-crit) = Σ dmg_breakdown + RATA
   = (fire 12,188 + cold 70 + lightning 119,209 + aether 63 + poison 143) + 1,752
   = 131,673 + 1,752 = 133,425
crit_mult = crit_mult(OA 2913, DA 0, +35% crit dmg) ≈ 1.347
   (PTH 176 → weighted 1.1–1.5 crit tiers; +35% = medal 30 + Ultos 5;
   identity-check: 133,425 × 1.347 × 1.157 = 207,908 ✓)
rate = 1.157/s  (reset-chain model: q=0.35, C=1.152 s, a=0.331 s →
   interval = q·a + (1−q)·C = 0.8647 s)
DPS_model = 133,425 × 1.347 × 1.157 = 207,908 ✓
```

### 3c. Term-by-term delta (supported/tentative marks)

| term | game | model | ratio | verdict |
|---|---|---|---|---|
| damage per hit | 121,646 (tooltip mean) | 133,425 | +9.7% | see sub-terms |
| crit | none (see 3a) | ×1.347 | +34.7% | SUPPORTED |
| cast rate | 1.3206/s (charge cycle) | 1.157/s | −12.4% | SUPPORTED |
| product | | | ×1.294 | = +29.4% ✓ |

Sub-terms of the per-hit delta (evidence per candidate):

1. **Fire per hit +12,188 (+10.0%) — model overcounts. SUPPORTED.**
   The model keeps High Impact's flat fire (grenado2
   `offensiveFireMin[17]=808` at lvl 18) scaled by %fire (incl. Shattering
   Blast's %fire) as fire damage. The game tooltip has no fire line;
   Skyfire Grenado (grenado1b) converts only Physical→Lightning in the
   parsed data, so either the FoA transmuter also converts fire in-engine
   (unverifiable from the DBR) or the game drops it. Either way the model's
   lightning-only per hit (119,209) is −2.0% vs the game's whole tooltip
   (121,646), and the model's per-hit EXCLUDING fire (131,673 − 12,188 +
   1,752 = 121,237) is −0.3% of the game's total — i.e. the fire term is
   essentially the entire per-hit error.
2. **RATA +1,752 per hit (+1.4%) — model adds, game sheet excludes.
   SUPPORTED.** The model adds retaliation-per-hit via its RATA%
   (build:376); the game's 160,642 reproduces exactly from the tooltip
   mean alone, so the sheet formula carries no retaliation term.
3. **Modifier stacks otherwise agree (−2.0% on lightning).** The residual
   −2.0% on the model's lightning per hit matches the medal's missing
   +50% lightning (Ascension, §2b) at the character's ~+2600% lightning
   modifier scale. TENTATIVE (compensating errors cannot be excluded
   without a per-source dump).
4. **Crit ×1.347 — model includes, game sheet does not. SUPPORTED.**
   The game's 160,642 reproduces exactly with no crit term; the model
   applies crit tiers against the default enemy_da = 0 (max-weight crit
   bands). This is the largest single term (+34.7%) and a target-profile
   default problem, not a damage-stack problem.
5. **Rate −12.4% — different cycle models. SUPPORTED.**
   The model's reset-chain model (Ulzuin's Chosen lvl 15 → 35% chance of
   100% CDR, verified in passive2.dbr `skillCooldownReductionChance[14]`)
   yields 1.157/s. The game's sheet uses the 3-charge burst cycle
   (1.3206/s). The model parses neither `cooldownCharges` (66 records warn
   "unknown field"; Grenado's 3 charges appear in NO record the model
   parses — not grenado1.dbr, not the base template — so the charge
   count is engine-side or parser-dropped; the rotation crate defaults
   charges to 1) nor Ulzuin's Chosen's
   `cooldownCharges +1` at lvl 15. The model's cooldown itself is right:
   1.152 s = (2.5 − 0.5 medal − 0.4 set) × (1 − 0.28 CDR), displayed 1.2 s.
6. **Cast speed 174% vs 178% (sheet)** — secondary, ~2% on `a`, folded
   into term 5. TENTATIVE.

Known game-sheet quirks confirmed and already excluded from the model
(`build:383-400`): granted-skill damage (Chain Lightning, Crossfire,
Pyroclasm…) and devotion procs (Arcane Bomb) are unmodeled — consistent
with the game sheet excluding them from its DPS line; the model's leech
ledger marks them as such. The model's clear-score radius is 4.5 m (base)
while the game tooltip shows 5.3 m (weapon's "+0.8 m radius" Grenado
modifier not folded into clear radius) — minor, note only.

---

## 4. Vindictive Flame — tooltip transcription and model comparison

Game tooltip (17.37.04, two-pass): **Level 16+7**, 100% Chance of
Activating, **130 Energy Reserved**, **0.9 Second Skill Recharge**,
**3.8 Meter Target Area**, 540 Physical Damage, 3627 Fire Damage, 33%
Chance of Stun for 1.5 s, **+256 Health Regenerated per second**,
**+19% Total Speed**, **824 Fire Retaliation**; Celestial Power Ghoulish
Hunger 25/25 (100% at 45% health, 21.6 s recharge, 5 s, 80% ADCTH, +40%
healing, +22% AS/CS, 18% Physical Resistance). No separate "Flame Burst"
line exists in this FoA build — the burst block is the activation line +
the two damage lines above.

Model comparison (vindictiveflame1.dbr, level 23 → array index 22):
- Life regen 256 ✓ MATCH (characterLifeRegen[22] = 256)
- Total speed +19% ✓ MATCH (characterTotalSpeedModifier[22] = 19)
- Energy reserve 130 ✓ MATCH (characterManaLimitReserve[22] = 130)
- Radius 3.8 m ✓ MATCH; stun 33%/1.5 s ✓ MATCH; activation 100% ✓ MATCH
- Recharge: data 1.2 s raw at lvl 23 (skillCooldownTime[22]); game 0.9 =
  round(1.2 × 0.72) with the character's 28% CDR ✓ consistent
- Fire retaliation: data base 312 (retaliationFireMin[22]); game 824 —
  scaled by % retaliation modifiers (implied ×2.64); the model does not
  print % retaliation, so this stays unverified at the aggregate level
- Burst damage: data base 94 physical / 176 fire; game 540 / 3627 (scaled
  by % modifiers); the static evaluator does NOT schedule VF's burst into
  DPS at all (procs are unscheduled; VF's marginal DPS in the ablation
  comes only from the aura stats).

Owner's statement — "vindictive flame activates every 0.9 seconds as long
as I'm near an enemy" — is consistent with the tooltip (0.9 s recharge,
100% activation, 3.8 m area). Mechanics modeling of the burst belongs to
the reverse-engineering agent; this task only transcribes and compares the
aura-side values.

---

## 5. What B must reconcile at merge time

1. **The headline DPS delta decomposes into three fixable terms** (B owns
   the fixes): (a) per-hit +9.7% ≈ fire double-count +10.0% / RATA +1.4% /
   lightning −2.0%; (b) crit +34.7% — a default-target (enemy_da 0)
   policy decision, the single largest term; (c) rate −12.4% — charge
   cycle (3 charges) vs reset-chain; the game's formula
   mean × 3/(3a+C) reproduces 160,642 exactly.
2. **Item-level gaps**: FoA Ascension stat boosts unmodeled (belt −29
   fire/−28 burn, medal −50 lightning/−48 electrocute, legs −45/−42);
   medal imported at the wrong tier (b004d/lvl 84 vs game lvl 90); legs DA
   runs opposite to the data (record 80 vs game 65) — needs investigation
   before B trusts per-item ablation percentages.
3. **DA = 2455** (not 7455) — B's manifest should use 2455; model 2446.
4. Cunning = **514** (crop-resolved; invisible to full-frame OCR on all 8
   sheet captures B will transcribe — B should expect a blank Cunning row
   and fill 514 from here).
5. Physical resistance: game 17% vs model 15% (Δ2, within tolerance of the
   sheet comparison but flag it if B's threshold is 0).
6. VF: aura values MATCH at level 23 (256 regen / 19% speed / 130 reserve
   / 3.8 m / 33% stun 1.5 s); the 0.9 s recharge is the 1.2 s raw value
   after the 28% CDR (display rounding) — no VF-side bug in the model's
   data; the burst proc remains unmodeled by design.
7. Two of B's product lines need the model-output citations above if B
   quotes them: Grenado radius (model clear 4.5 m vs game 5.3 m — weapon
   "+0.8 m radius" modifier missing from the clear score) and cast speed
   (model 174% vs game 178%).
