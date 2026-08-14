# M22 task H — tier audit: why the 2026-08-13 locked searches kept the lvl 65 Barrelsmith pistols

Branch: `m22/tier-audit`. Investigation only — no `src/` changes. Supporting
artifacts live next to this file (`records/`, `specs/`, `outputs/`).

## TL;DR

The optimizer did **not** prefer the lvl 65 pistols. It never evaluated the
lvl 94 pair at all. The M21g gear-lock init force-equips the first match of a
pool sorted **by record path**, and `records/items/gearweapons/...` sorts
before `records/items/upgraded/...`, so init pins the lvl 65s. Locked slots
are then untouchable by every gear mutation, and the model's dual-wield
legality check additionally makes any *mixed-tier* pair illegal, so a
single-slot swap could never transition to the 94s anyway. When the full
evaluator is actually allowed to see both tiers (same owner build, weapons
swapped), the lvl 94 pair wins by **+60% DPS** (207,908 vs 129,632). Every
scoring dimension the model sees favors the 94s. The choice is a
deterministic init artifact, not a preference.

## 1. Record paths

| Piece | lvl 94 (Mythical, "upgraded") | lvl 65 |
|---|---|---|
| Salvo (Main Hand) | `records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr` | `records/items/gearweapons/guns1h/d008_gun1h.dbr` |
| Crossfire (Off Hand) | `records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr` | `records/items/gearweapons/guns1h/d009_gun1h.dbr` |
| Set (2-piece) | `records/items/lootsets/itemset_d008b.dbr` ("Barrelsmith's Destroyers") | `records/items/lootsets/itemset_d008.dbr` ("Barrelsmith's Twins") |
| Granted skill (both tiers, shared record) | `records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr` / `item_barrelsmithcrossfire.dbr` | same paths |
| Weapon skill modifiers (94 only) | `.../upgradedgdx1/gun1h_d008_canisterbomb.dbr`, `.../upgradedgdx1/gun1h_d009_grenado.dbr` | none |
| Set skill modifiers (94 only) | `.../upgradedgdx1/set_d008_canisterbomb.dbr`, `.../upgradedgdx1/set_d008_grenado.dbr` | none |

Full model-parsed field dumps: `records/d008-{base,upgraded}.txt`,
`records/d009-{base,upgraded}.txt`, `records/set-{d008,d008b}.txt`,
`records/granted-crossfire.txt`, `records/mod-*.txt`.

## 2. Per-tier stat bundles (model data, non-zero fields)

### Salvo (d008)

| Field | lvl 94 | lvl 65 | delta |
|---|---|---|---|
| itemLevel / levelRequirement | 94 / 94 | 65 / 68 | — |
| attributeScalePercent | 40 | 30 | +10 |
| characterTotalSpeedModifier | 9 | 7 | +2 |
| conversionPercentage (Fire→Lightning) | 45 | 45 | 0 |
| offensiveFireModifier | 190 | 125 | +65 |
| offensiveLightningModifier | 190 | 125 | +65 |
| offensiveSlowFireModifier (burn) | 190 | 125 | +65 |
| offensiveSlowLightningModifier (electrocute) | 190 | 125 | +65 |
| offensiveSlowLightningDurationModifier | 50 | 30 | +20 |
| offensiveBaseLightningMin/Max | 52/92 | 42/70 | +10/+22 |
| offensiveLightningMin/Max | 18/22 | 14/16 | +4/+6 |
| +3 Canister Bomb, +2 High Impact | yes | yes | 0 |
| granted Salvo level (itemSkillLevelEq) | 2 | 1 | invisible (see §5.2) |
| modifierSkillName1 (Canister Bomb) | +80 flat lightning, +180 electrocute/5 s | none | 94 only |

### Crossfire (d009)

| Field | lvl 94 | lvl 65 | delta |
|---|---|---|---|
| same as Salvo for level/speed/conversion/%/base | 94 / 9 / 45 / 190s / 52-92 | 65 / 7 / 45 / 125s / 42-70 | same deltas |
| offensiveLightningMin/Max | 12/28 | 8/22 | +4/+6 |
| +3 Grenado, +2 Improved Casing | yes | yes | 0 |
| granted Crossfire level (itemSkillLevelEq) | 2 | 1 | invisible |
| modifierSkillName1 (Grenado) | +0.8 m radius, +240 flat lightning | none | 94 only |

### Set 2-piece tier (the only structural difference in the bundle)

| Bonus | d008b (Destroyers, 94) | d008 (Twins, 65) |
|---|---|---|
| +3 Canister Bomb, +3 Grenado | yes | yes |
| skillCooldownReduction | +14 | none |
| Canister Bomb modifier | −1.3 s recharge, −30% energy, 24 reduced resists 3 s, 100% pierce→lightning | none |
| Grenado modifier | −0.4 s recharge, −30% energy, 24% reduced target damage 3 s | none |
| granted Duelist level | 2 | 1 (only used for the dual-wield grant check) |

Tooltip verification (owner captures 2026-08-13, OCR via `scripts/ocr.swift`,
**two passes, all load-bearing numbers identical across passes**):
`Captura de ecrã 2026-08-13, às 17.26.26.png` = Mythical Crossfire (52-92 base,
15-29 flat, +222% fire / +289% lightning, 44% fire→lightning, +10% total
speed, +3 Grenado, +2 Improved Casing, "Grenado +0.8 m radius, 7999 lightning",
granted Crossfire); `... às 17.27.13.png` = Mythical Salvo (52-92 base, 25-28
flat, 40% conversion, +3 Canister Bomb, +2 High Impact, "Canister Bomb 2666
lightning, 27910 electrocute/5 s", granted Salvo). In-game conversions (44/40)
are slightly below the data's 45/45 and the flat damage reflects seed rolls —
expected roll behavior, not a parse miss.

## 3. The scored view: what the full evaluator actually sees

A/B: the owner's imported build (`fixtures/acceptance/sorcerer_ZP4m7YGZ.json`,
the 94s as captured) vs the same spec with only the weapon paths swapped to
the 65s (`specs/owner-94.json` / `specs/owner-65.json`, `outputs/build-*.txt`,
nominal rolls).

| Metric | lvl 94 pair | lvl 65 pair |
|---|---|---|
| **DPS** | **207,908** | **129,632** |
| lightning share | 119,209 | 105,508 |
| cooldown_reduction | 28.0% | 14.0% |
| atk / cast speed | 159% / 174% | 156% / 170% |
| Grenado raw cooldown @26 | 1.600 s | 2.000 s |
| Grenado post-CDR cooldown | 1.152 s | 1.720 s |
| sustained cast rate | 1.157/s | 0.809/s |
| life / DA / armor / OA | identical | identical |

Ledger (`outputs/` via `gd-cli ledger`): 94 build `skillCooldownTime 1.600s
@26` = 2.5 s base − 0.5 s (Kymon's Badge Grenado modifier, shared) − 0.4 s
(mythical set's Grenado modifier). The 65 build shows 2.000 s — the set
modifier is genuinely modeled and scored. The mythical 2-piece is strictly
better in every model-visible dimension; survival-relevant stats are
identical. A search that ever evaluated the 94s would keep them.

The beam's cheap pre-score (`approx_stat_weight`, search.rs:433) also favors
the 94s: per gun, ≈19.1k (94) vs ≈12.8k (65) — mostly four 190-vs-125
`offensive*Modifier` terms at weight 20 each, speed 9-vs-7 at weight 300.
Both tiers are *exempt* from the top-K cut anyway: `slot_candidates`
(search.rs:4991) exempts items with conversions, and both tiers carry
`conversionPercentage 45` (the Crossfire additionally carries a main-skill
bonus). The "low base-item levels win" pre-filter artifact does not apply to
this pair.

## 4. Ranked causes

### Cause 1 — lock init pins the lvl 65s by path sort, then freezes the slots (ROOT CAUSE)

`force_equip_locks` (crates/gd-search/src/search.rs:876-915) builds the pool
of name-matching items, sorts it **by record path**, and force-equips
`pool.first()`:

- `records/items/gearweapons/guns1h/d008_gun1h.dbr` (65)
- `records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr` (94)

`'g' < 'u'`, so the lvl 65 record is chosen first, for both locks, in every
restart (`random_init` → `force_equip_locks`, search.rs:1643 and 1895 for the
warm-start path). The chance of `random_init` having already rolled a 94
Barrelsmith before force-equip is ~2 in ≈1000 per weapon slot — never
observed in the runs.

Then `slot_is_locked` (search.rs:816) makes any slot holding a lock-matching
item **untouchable**: `clear_slot` returns false (search.rs:2544),
`destroy_random_slots` excludes it (search.rs:2556), and every gear-mutation
candidate filter skips it (search.rs:2539, 2775, 3114, 3529, 3597, 3901,
4056). Once the 65s are equipped at init, the 94s are never evaluated for the
rest of the run. The search header prints both matches ("2 matching items,
e.g. ... (lvl 65 ...) ... (lvl 94 ...)") — both are in the pool; the search
is structurally prevented from trying the 94.

Evidence: all 17 archive entries of `03-diverse-archive.json` carry the base
tier paths (`d008_gun1h.dbr`/`d009_gun1h.dbr`, never `upgraded/`); the gear
lists of the balanced and survival-first logs match; the code path is
deterministic.

### Cause 2 — the model's dual-wield legality forbids mixed-tier pairs, so no single-slot mutation can ever swap a tier (compounding)

`loadout_legal` (crates/gd-model/src/items.rs:1226) requires the equipped
MH+OH pair to be backed by a set whose achieved tier has
`dual_wield_ranged`, derived from the set's granted `item_duelist` at 2
pieces (items.rs:1634-1643). A mixed pair (94 Crossfire + 65 Salvo) puts 1
piece in each set → no tier → illegal. Verified empirically: both mixed specs
(`mix-94crossfire-65salvo.json`, `mix-65crossfire-94salvo.json`) fail with
`TwoHandWithOffhand: ... lacks the matching dual-wield grant ...`. Even
without the lock freeze, a one-slot swap to the other tier is an illegal
intermediate state and there is no joint two-slot mutation operator. In-game
the grant comes from each gun's own granted skill ("Also enables the ability
to dual wield ranged weapons"), so mixed pairs are legal there — the model's
same-set derivation is stricter than the game.

### Cause 3 — granted-skill modeling gap (real loss, but tier-neutral: NOT the cause)

By design the evaluator ignores granted-skill damage and triggers
("item-granted skill trigger and damage are not modeled" — `outputs/build-94.txt`,
the life-leech section lists `item_barrelsmithcrossfire.dbr`,
`item_barrelsmithsalvo.dbr`, `item_duelist.dbr`). Both tiers lose, in full:

- the Crossfire/Salvo WPS: `weaponDamagePct [115,140]` per level,
  `offensiveLightningMin/Max [84,100]/[105,120]` per level
  (`records/granted-crossfire.txt`), i.e. at item level 2 vs 1 the barrage is
  +25 pp weapon damage and +16/+15 flat lightning per default attack;
- the cooldown-refresh engine: `refreshCooldownSkill = grenado1`,
  `refreshCooldownAmount 0.4`, `refreshCooldownChance 100`,
  `refreshCooldownTrigger AttackEnemy` — at the owner's 2.33 APS that is
  ≈0.93 s/s off the 2.1 s effective recharge, roughly the difference between
  the model's 1.157 casts/s and a realistic in-game cadence.

The model does not read `itemSkillLevelEq` into `Item` at all (it is only
used for the set dual-wield grant), so the **tier delta** of the granted
skills (level 2 vs 1) is exactly 0 in the model. This gap costs the 94-tier
nothing relative to the 65-tier — it cannot explain the preference. It does
mean the model under-rates the *owner's real build* versus the game, which is
a separate, already-known problem.

### Cause 4 — requirement gating (checked: the model ACCEPTS the 94s; NOT the cause)

`item_requirements_met` (search.rs:5236) checks `level >= reqs[0]` and
attribute reqs, but item parsing hardcodes `reqs: [levelRequirement, 0, 0, 0]`
(items.rs:1344, 1408, 1458). The 94s' `levelRequirement = 94 ≤ 100` passes,
and the in-game 662-physique gate (derived by the engine from
`attributeScalePercent` × base damage; the owner's captured physique is 904)
does not exist in the model at all — no record field carries it and the model
computes no attribute requirement. The model's blind spot makes the 94s
*easier* to equip (no attribute-point tax on found builds with ~319
physique), so it cannot explain the 65 choice.

## 5. Fix plan (no code changed here)

1. **Lock init tier selection** (the actual fix — `crates/gd-search/src/search.rs:889-895`): when force-equipping a lock, prefer the highest `itemLevel` among name matches (tie-break by path), or cycle the match index across restarts. One small behavioral change; the constraint report already accepts either tier because it matches on name, not path.
2. **Locked-slot mutations** (`search.rs:2539` and siblings): instead of freezing locked slots, allow a mutation whose replacement item also matches the lock (the lock is a name constraint, not a slot pin). Combined with (1), the search could then move 65→94 … but only if (3) is addressed, because a one-slot swap hits the mixed-pair wall.
3. **Dual-wield grant derivation** (`crates/gd-model/src/items.rs:1226-1280`, `1634-1643`): derive the dual-wield grant from the equipped items' granted skills (as the game does) or add a joint two-slot swap operator for dual-wield pairs, so tier transitions are reachable.
4. **Granted-skill modeling** (longer term, evaluator): fold granted WPS damage and `Skill_RefreshCooldown` mechanics (the class is already classified in `skills.rs`); read `itemSkillLevelEq` into `Item` so tier choice sees granted-skill level.
5. **Attribute requirements** (longer term, model): compute weapon attribute requirements from `attributeScalePercent` × base damage (in-game formula → 662 physique for the 94s) and enforce them in `item_requirements_met`, so the search pays the real attribute-point cost of the mythic tier.

## 6. Surprises

1. **Not a scoring artifact.** The model, when allowed, rates the 94 pair +60% DPS over the 65s. The symptom is produced entirely by deterministic path-sort in lock init plus the locked-slot freeze — a search-architecture bug, not a data or weighting bug.
2. **The model's dual-wield legality is stricter than the game.** Mixed-tier pairs are illegal in the model but legal in-game (each gun grants dual wield via its own granted skill). This second wall would keep the 65s in place even after fixing the lock init.
3. **The mythical set's modifiers are fully modeled** — including the −0.4 s Grenado recharge and +14% CDR (proven by the raw-cooldown and sheet deltas in the A/B). The set-tier gap is *not* a modeling hole.
4. **Attribute requirements do not exist in the model at all** — the 662-physique gate is invisible, which silently favors high-tier items everywhere, not just here.
5. OCR passes agree on all load-bearing numbers; the only data-vs-capture deltas are expected rolls (conversion 44/40 in-game vs 45 in data; flat damage seed rolls), consistent with the M20 roll engine rather than a parse miss.

## Commands used (reproducibility)

- `gd-cli resolve d008_gun1h.dbr --show`, `d009_gun1h.dbr`, `itemset_d008`, `item_barrelsmithcrossfire`, `set_d008_grenado`, `set_d008_canisterbomb`, `gun1h_d009_grenado`, `gun1h_d008_canisterbomb` (dumps in `records/`)
- `gd-cli build` and `gd-cli ledger` on `specs/owner-94.json` / `specs/owner-65.json` (`outputs/`)
- `gd-cli explain` on both specs (`outputs/explain-{94,65}.txt`)
- mixed-tier legality probes `specs/mix-*.json` → `TwoHandWithOffhand`
- OCR: `swift scripts/ocr.swift` on the two 2026-08-13 capture PNGs, twice
