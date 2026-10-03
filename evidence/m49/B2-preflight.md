# B2 charged attack stream preflight

Status: source-only diagnosis. No production code, tests, or game files changed.

## Current typed and evaluator behavior

Savagery and Righteous Fervor use the installed `Skill_WeaponPool_ChargedScaling`
template. The current coverage table classifies that family as `Partial`; its
generic `Skill_WeaponPool` prefix catches it before WPS classification
([`audit.rs:480-486, 654-656`](../../crates/gd-model/src/audit.rs)). The coverage
label documents partial mechanic representation; it is not a direct-hit role
test.

The parser keeps `skillChargeTime`, `skillChargeLevel`, and
`skillChargeMultipliers` out of ordinary stat vectors
([`skills.rs:9-28`](../../crates/gd-model/src/skills.rs)). It reads authored
`skillChargeTime` as `cast_time_seconds` and `skillChargeLevel` as
`Skill.charge_level` ([`skills.rs:957-976, 1107-1109`](../../crates/gd-model/src/skills.rs)).
The `charge_level` field comment defines this as charge-building hits before a
charged finale, using Cadence as its example ([`skills.rs:62-64`](../../crates/gd-model/src/skills.rs)).
The current installed record census has Savagery and Righteous Fervor
`skillChargeDuration = 2`, `skillChargeLevel` rank arrays, nine
`skillChargeMultipliers` values from 30 to 120, and `skillChargeTime = 0.5`
([`pet-and-gt-map-map.json:10808-10851, 21636-21679`](../m48-product-audit/cli/raw/pet-and-gt-map-map.json)).
These are authored-data facts, not independent proof of the engine's charging
schedule or multiplier semantics.

At effective rank, the evaluator selects rank-indexed `level_stats` through
`skill_at` ([`build.rs:866-872`](../../crates/gd-evaluator/src/build.rs)). Thus
ordinary authored per-rank stats such as `weaponDamagePct` can be evaluated.
However, the charged multipliers are not ordinary stats and a repository-wide
source search found no consumer for the `skillChargeMultipliers` field. The
charge-level index is used as a periodic finale divisor only for
`Skill_WeaponPool_ChargedFinale` (Cadence); the attack-mix entry point excludes
ChargedScaling, and its finale branch explicitly checks ChargedFinale
([`build.rs:4167-4177, 5766-5784`](../../crates/gd-evaluator/src/build.rs)).
Current static evaluation therefore does not model Savagery/Righteous Fervor
charge-stage progression or multiplier scaling.

## Rate and rotation boundary

`compute_hit` classifies all `Skill_WeaponPool*` records as weapon skills, so
the ordinary no-cooldown static rate is main-hand base APS times sheet attack
speed ([`build.rs:4533-4542, 5243-5245`](../../crates/gd-evaluator/src/build.rs)).
The parser's `skillChargeTime` can otherwise become cast-time metadata, but the
rotation scheduler gives weapon-APS timing precedence for `Skill_WeaponPool*`
([`lib.rs:1565-1573, 1737-1754`](../../crates/gd-rotation/src/lib.rs)). It
admits invested active skills into `rotation_castables`
([`lib.rs:1500-1510`](../../crates/gd-rotation/src/lib.rs)). This establishes
current APS scheduling capability, not a validated charged-hit cadence.

The scheduler's charge-pool and combo paths concern `cooldownCharges` and
`skillComboChargeLevel`/`skillComboChargeDuration`, respectively
([`lib.rs:1575-1600, 1642-1666, 1668-1728`](../../crates/gd-rotation/src/lib.rs)).
They do not consume `skillChargeLevel`, `skillChargeDuration`, or
`skillChargeMultipliers` for ChargedScaling. Current code also uses main-hand
APS for every weapon skill; `main_hand_base_aps` documents the same input
([`build.rs:5832-5854`](../../crates/gd-evaluator/src/build.rs)). A rule for
weapon-class compatibility is not established by these lines.

## Confidence and unresolved oracle

Confidence code has explicit cooldown-charge components and unsupported
combo-charge field-family handling ([`confidence.rs:663-781, 783-815`](../../crates/gd-evaluator/src/confidence.rs)). It does not inspect the base
`skillCharge*` fields or gate charged-scaling evaluation on them. Existing
`Partial` template support does not itself ensure these specific active fields
block a trusted headline.

Current code and the Store census establish the omission and authored values,
but do not establish (a) the exact stage-up action count/time, (b) whether the
multiplier applies to weapon damage, total damage, or another scope, (c) decay,
reset, expiry, or persistence rules, (d) stage distribution under rotation
contention, (e) WPS interaction during buildup, or (f) weapon compatibility.
No independent engine source or controlled game observation has yet resolved
those points. Do not convert the DBR arrays into a hand-derived expected DPS or
schedule. Keep B2 waiting on a targeted engine/game oracle for these mechanics;
the current ranking/readiness gate must retain the named uncertainty.

## Minimal next oracle

For Savagery and Righteous Fervor separately, compare a controlled character
with fixed weapon and attack speed at (1) no prior stacks, (2) one intermediate
stack count, and (3) the authored maximum. Capture action timestamps, hit
damage, displayed/current stack state, and behavior after a short pause; repeat
with one WPS invested to establish interaction. The observation must identify
rank, weapon type, target resistance, and whether the source is an in-game
capture or independently verified engine implementation. This would distinguish
the unresolved cadence and multiplier models without generalizing Cadence's
finale rule.
