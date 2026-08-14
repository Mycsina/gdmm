# M23 P0-A — Grenado / Ulzuin charge semantics audit

Date: 2026-08-14. Branch `m23/p0-charge`. Worktree
`/Volumes/Projects/gd/gdmm-wt-m23-p0a`.

Game data: auto-discovered CrossOver bottle
`$HOME/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program
Files (x86)/Steam/steamapps/common/Grim Dawn` (Fangs of Asterkarn, v1.3.x,
Steam build 24512838 lineage; store fingerprint 34936f79… per the gdmm store
cache). All record dumps below come from `database.arz` + `GDX1/2/3.arz`
through the gdmm ARZ parser; the model tables come from
`gd_model::skills::class_trees`.

## 1. Pinned external evidence (owner observations)

```
Grenado, no Ulzuin:        total charges = 1
Ulzuin rank 1:             total charges = 2
Ulzuin ranks 1..14:        total charges = 2
Ulzuin rank 15:            total charges = 3
```

Do not infer ranks above 15.

## 2. Raw record fields

### records/skills/playerclass02/passive2.dbr — "Ulzuin's Chosen" (Skill_Modifier)

- `skillDisplayName = ["tagClass02SkillName07B"]` → "Ulzuin's Chosen"
- `skillBaseDescription = ["tagClass02SkillDescription07B"]` → "…^o[Affects
  Stun Jacks, Grenado and Canister Bomb and requires one to unlock]"
- `skillDependancy = ["records/skills/playerclass02/stunjacks1.dbr",
  "records/skills/playerclass02/grenado1.dbr",
  "records/skills/playerclass02/canisterbomb1.dbr"]`
- `cooldownCharges = [1,1,1,1,1,1,1,1,1,1,1,1,1,1, 2,2,2,2,2,2]` (20 entries;
  the per-rank charge grant, +1 at ranks 1..14, +2 at ranks 15..20)
- `skillCooldownReduction = [100]` (constant; the chance-paired reset)
- `skillCooldownReductionChance = [5,10,14,18,21,23,25,27,29,30,31,32,33,34,
  35,36,37,38,39,40]` (M22-verified anchor: rank 15 → array index 14 → 35%)
- `offensiveDamageMultModifier = [3,5,7,9,11,13,15,16,17,18,19,20,21,22,23,24,
  25,26,27,30]`
- `skillManaCostReduction = [8,12,15,18,21,24,27,30,33,35,36,37,38,39,40,41,42,
  43,44,45]`
- no `cooldownChargeRechargeTime`

### records/skills/playerclass02/grenado1.dbr — "Grenado" (Skill_AttackProjectile)

- NO `cooldownCharges` field anywhere in the record (raw dump inspected);
  the engine default of 1 charge applies (pinned: 1 charge without Ulzuin).
- `skillCooldownTime` (2.5 s base), `skillSpecialAnimationName = ["FastThrow"]`
  (the M22 cast-animation anchor), `skillUltimateLevel = [26]`.
- no `skillDependancy`, no charge flags. Grenado's charge classification is
  entirely dependency-driven (Ulzuin declares it).

### records/skills/playerclass09/aegis3.dbr — "Reprisal" (Skill_Modifier)

- Tree modifier of `aegis1.dbr` ("Aegis of Menhir", Skill_AttackProjectileChain;
  attachment by the model's stem rule `aegis3` → `aegis1`).
- `cooldownCharges = [1,1,1,1,1,1,1,1,1, 2,2,2,2,2,2,2,2,2,2,2]` — the only
  other player-class authored charge array: +1 at ranks 1..9, +2 at ranks
  10..20.
- no `skillDependancy` (the grant flows through the modifier fold, not the
  dependency machinery).

### Every other cooldownCharges author in the data (full enumeration)

- Item skill modifiers `cooldownCharges = [1]`: Grenado grants
  (`gun2h_b203_grenado`, `head_b313_grenado`, `focus_d306_grenado`, …
  GDX2/GDX3 MIs and legendaries), Canister Bomb
  (`head_d309_canisterbomb`, `set_d305_canisterbomb`), Sky Shard set
  (`set_d016_skyshard = [2]`), and one-row `[1]` grants on Blitz, Doom Bolt,
  Vire's Might, Shadow Strike, Ring of Steel, Forcewave, Leap, Rune of
  Hagarrad/Kalastor, Word of Renewal, Blackwater Cocktail, Sigil of
  Consumption, Siphon Souls, Reap Spirit, Amarasta's Blade Burst, Callidor's
  Tempest, Grasping Vines (full list in the enumeration dump).
- Potion containers `container_{health,energy}potion_flask = [1,1,2,2,2]`
  (Skill_PotionContainer; not class skills — out of the build model's scope,
  documented only) and the default potions/evade `[1]`.
- Monster skill `wraith_blacklodge_lethargicbolt = [3]` (non-player; uniform
  rule applies, unverified in-game).
- Sandbox records `records/sandbox/…` (dev records; excluded).
- NO record in the entire data set authors `cooldownChargeRechargeTime`
  (nonzero or otherwise): the per-charge recharge always falls back to the
  skill's cooldown.

## 3. Decoded per-rank model table (Ulzuin's Chosen)

Model level table (`level_stats[i] = raw array index i`; `skill_at(rank) =
index rank-1`, the M22-verified convention — array index 14 = rank 15):

| Rank | cooldownCharges | CDR chance % | damage mult % |
|---|---|---|---|
| 1..14 | 1 | 5..34 | 3..22 |
| 15..20 | 2 | 35..40 | 23..30 |

Grenado total charges = 1 (engine base) + 0 (Grenado own pool) + Ulzuin
per-rank value: **1 at rank 0, 2 at ranks 1..14, 3 at ranks 15+**. Matches
the pinned evidence exactly.

Reprisal (Aegis): total = 1 (base) + modifier value = **2 at ranks 1..9,
3 at ranks 10+**.

## 4. The engine rule (evidence)

Crate Entertainment forum thread "Understanding Onslaught, Onslaught Stacks
and +X charges" (forums.crateentertainment.com/t/155852, 2026-07-18, FoA-era
dev post):

> "Charges are additional uses of the ability. **By default, every skill has
> 1 charge.** When a charge is spent, the skill's cooldown begins. If the
> skill still has charges left, you can cast it again. Each time the cooldown
> finishes, a charge of a skill is regained. They are not regained all at
> once."
> "Modifiers that give +X Charges increase the maximum charges…" — with the
> +1 charge list including Grenado, Canister Bomb, Trozan's Sky Shard, etc.
> (matching the item-modifier records enumerated above).

Rule implemented by P0-A:

```
effective_charges = 1
                  + Σ cooldownCharges in the skill's stat pool
                    (own level stats + tree modifiers + equipped item skill
                     modifiers, read at their effective levels)
                  + Σ per-level cooldownCharges of every allocated or
                    gear-granted skill declaring the skill via
                    skillDependancy (read at pts + gear bonus, capped at
                    ultimate)
```

This is the ONLY rule consistent with: the pinned points, the existence of
"+1 Charge" item modifiers (a replacement reading would make them inert), and
the engine's additive skill-attribute model. The alternative readings
`max(1, own) + deps` and `max(1, own + deps)` are rejected: the first makes
every authored own-pool grant inert; the second is refuted by the pinned
Ulzuin-1 point (would give 1).

## 5. Model totals at the pinned points

Naked Grenado 16, no gear, nominal rolls (static evaluator):

| Ulzuin | charges | rate /s | energy /use | energy /s |
|---|---|---|---|---|
| 0 | 1 | 0.4000 | 28.00 | 11.20 |
| 1 | 2 | 0.5310 | 28.00 | 14.87 |
| 2 | 2 | 0.5310 | 28.00 | 14.87 |
| 13 | 2 | 0.5310 | 28.00 | 14.87 |
| 14 | 2 | 0.5310 | 28.00 | 14.87 |
| 15 | 3 | 0.6818 | 28.00 | 19.09 |

Rate identity: `charges/(charges·a + C)`, a = 19/30 s cast animation scaled
by cast speed, C = the post-CDR cooldown (M22 sheet identity). Energy per use
= base cost / base cooldown (charge-skill profile-load normalization),
charge-count independent; per-second = per-use × rate.

Rotation scheduler, same builds, 60 s window, single-button priority:

| Ulzuin | charges (reported) | casts/60 s | stream rate /s |
|---|---|---|---|
| 0 | 1 | 24 | 0.400 |
| 1 | 2 | 48 | 0.800 |
| 2 | 2 | 48 | 0.800 |
| 14 | 2 | 48 | 0.800 |
| 15 | 3 | 72 | 1.200 |

The scheduler recharges charges individually at the cooldown (engine rule:
"not regained all at once"), so its stream rate differs from the sheet's
pooled identity while sharing the same charge counts; large discrete jumps
appear exactly at rank 1 (24→48) and rank 15 (48→72).

Aegis of Menhir 16 + Reprisal (static): charges 1 / 2 / 2 / 3 at ranks
0 / 1 / 9 / 10; energy per use 21.6 flat (base cost / base cooldown, now
normalized because Reprisal classifies Aegis as a charge skill).

## 6. Implementation map (preflight, as delivered)

- Existing types/functions:
  - `crates/gd-model/src/skills.rs`: `Skill` (`links`, `level_stats`,
    `modifiers`, `is_charge_skill` at line 124); charge classification
    lines 1357-1411 (`carries_charges`, `targets`, `own_multi_charge`,
    `modifier_carries`).
  - `crates/gd-evaluator/src/build.rs`: `StatRefs::cooldown_charges` (89,
    resolved at 374), `skill_at` (555), `compute_rate` (3144; charge pool at
    3184-3193), `dependency_charge_bonus` (new, 3101), `charge_cycle_rate`
    (4615), `charge_skill_cost` (199), `collect_skill_inputs` (4003),
    `gear_skill_bonus` (931).
  - `crates/gd-rotation/src/lib.rs`: `sim_skill` (795; `max_charges`
    874-876), `skill_energy_cost` (991), charge pool state machine
    (220-245, 488-553), rotation result `charges` (1250).
  - `crates/gd-search/src/allocator.rs`: exact-rank allocator, no surrogate
    marginal model (module doc line 5); hard-point ceiling = `max_level`
    (10 for Ulzuin), so effective rank 15 is reached by gear bonus.
- Existing tests: `imported_sorc_fixture_shared_terms_match_the_game_anchors_live_data`
  (gd-cli main.rs), `charges_allow_back_to_back_casts_then_recharge`
  (gd-rotation, updated to additive semantics), the M22 ledger Grenado
  experiments, the acceptance allocator test.
- Existing semantics (before): static pool = `max(1, own) + dependencies`;
  scheduler pool = own only; dependency loop skipped unallocated skills.
- Proposed modifications (delivered): additive pool rule; extracted shared
  `dependency_charge_bonus` (effective level, gear-granted included); the
  scheduler consumes it; classification covers modifier-carried grants;
  rotation result reports the effective charge count.
- Potential duplicate implementation: none — the dependency loop existed once
  (in `compute_rate`); it is now a single shared method used by both the
  static and rotation paths. No second charge model was built.
- Files touched: `crates/gd-model/src/skills.rs`,
  `crates/gd-evaluator/src/build.rs`, `crates/gd-rotation/src/lib.rs`,
  `crates/gd-cli/src/main.rs` (test), `OPTIMIZER_PROGRESS.md`,
  `evidence/m23/ulzuin-charge-audit.md`.

## 7. Changes with locations

- `crates/gd-evaluator/src/build.rs`:
  - new `Evaluator::dependency_charge_bonus` (line 3101): per-level
    `skillDependancy` contributions of every declaring skill at its
    effective level (hard points + gear bonus, capped at ultimate);
    gear-granted contributors (0 hard points) now count.
  - `compute_rate` (3184-3193): pool = `1.0 + own + bonus` (was
    `max(1, own) + deps`); comment cites the engine rule.
- `crates/gd-rotation/src/lib.rs`:
  - `sim_skill` (874-876): `max_charges = 1 + own + dependency_charge_bonus`.
  - rotation result `charges` (1250): reports the main skill's pool (was 0).
- `crates/gd-model/src/skills.rs`:
  - classification (1357-1411): `is_charge_skill = carries || declared ||
    modifier_carries` (a tree modifier's charge grant classifies the skill;
    own threshold `v > 1` → `v > 0` per the additive base-1).
- `crates/gd-cli/src/main.rs`: allocator breakpoint test (see §9).

## 8. Before/after

| Surface | Before | After |
|---|---|---|
| Static, pinned points (charges) | 1/2/2/2/3 — already correct | unchanged |
| Static rate, pinned points | 0.4/0.5310/0.5310/0.5310/0.6818 | unchanged |
| M22 imported fixture (charges/rate/energy) | 3 / 1.32309 / 40 | unchanged (own pool 0) |
| Rotation casts/60 s (ranks 0/1/2/14/15) | 24/25/27/33/33 | 24/48/48/48/72 |
| Rotation result `charges` | 0.0 | the pool (1/2/2/2/3) |
| Aegis+Reprisal charges (ranks 0/1/9/10) | 1/1/2/2 | 1/2/2/3 |
| Aegis energy /use (Reprisal 0/1/9/10/20) | 54/48.6/39.4/38.9/33.5 (raw, reduced) | 21.6 flat (normalized) |
| +1-charge item modifier on Grenado | inert (1 charge) | +1 (2 charges; 4 with Ulzuin 15) |
| Ulzuin 0 hard + 5 gear (gear-granted) | 1 charge | 2 charges |

No fixture repin was required: the M22 calibration test, the acceptance
allocator test, the archetype rotation row, and the ledger Grenado
experiments all pass unchanged (their builds have own pool 0 and/or no Ulzuin).

## 9. Tests (new)

- `gd-evaluator build::tests::charge_pool_pinned_points_and_authored_breakpoints_live_data`
  — the five pinned points (charges, rate, charge-cycle identity), energy
  per-use constancy and per-sec = per-use × rate, breakpoint marginal
  dominance, Aegis/Reprisal table, classification flag, +1 item-modifier
  grant and its Ulzuin-15 stack (1+1+2 = 4).
- `gd-rotation tests::scheduler_charge_pool_follows_the_dependency_breakpoints_live_data`
  — pinned points on the scheduler (charges + casts/60 s: 24/48/48/48/72),
  band flatness, 3-charge stream identity, Aegis/Reprisal on the scheduler.
- `gd-model skills::tests::charge_skill_classification_covers_dependencies_and_modifiers_live_data`
  — Grenado/Canister/Stun Jacks declared, Aegis via Reprisal, Fire Strike
  unclassified.
- `gd-cli tests::allocator_sees_the_ulzuin_charge_breakpoints_live_data` —
  rate fingerprints (rank-1 jump +33%, effective rank-15 jump +28%, flat
  band), dps marginal dominance ≥ 1.5× mid-band, end-to-end allocator run
  spending its single point on the rank-1 breakpoint.
- updated `gd-rotation tests::charges_allow_back_to_back_casts_then_recharge`
  (+2 authored → 3 charges: 0, 0.1, 0.2, then 5.0/5.1/5.2, 10.0/10.1/10.2).

Gates (this worktree, release): `cargo fmt --check` clean; clippy
`--workspace --all-targets --all-features` warning-identical to the baseline;
`cargo nextest run --release` 596 passed / 55 skipped; live-data layer
(`--profile full -E 'test(/live_data/)'`) 47 passed.

## 10. WAITING_FOR_OWNER_EVIDENCE — exact capture requests

These points are model-derived; nothing was invented, and the data-driven
work does not depend on them:

1. **Grenado + a "+1 Charge" item, no Ulzuin** (e.g. the FoA MI head
   `b313a_head.dbr` / `head_b313_grenado` modifier, or the legendary focus
   `d306_focus.dbr` / `focus_d306_grenado`): record the Grenado tooltip
   "Charges" line. Expected per the implemented rule: 2. This settles the
   add-vs-replace reading of the item grants directly.
2. **Aegis of Menhir + Reprisal 1 and Reprisal 10** (Oathkeeper, shield
   equipped): record the Aegis tooltip (Charges line + Energy line).
   Expected: 2 Charges / 3 Charges; energy per use = base cost / base
   cooldown (normalized) if the game's profile-load normalization covers
   modifier-granted charges.
3. **Grenado, no Ulzuin** energy line: expected 40 (100 / 2.5 normalized
   even at 1 charge) — verifies the classification-based normalization
   trigger at the 1-charge boundary.
4. (Optional) **Canister Bomb and Stun Jacks without Ulzuin**: expected
   1 charge each (neither record authors charges; Ulzuin is their only
   source).
