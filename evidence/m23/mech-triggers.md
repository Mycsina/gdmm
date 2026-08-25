# M23 mechanics family #1 — non-attack auto-cast trigger streams

Status: IMPLEMENTED (branch `m23/mech-triggers`, based on
integration@4a8d55e).
Task: evidence/m23/mechanics-backlog.md family #1, the biggest single
unlock in the backlog.

## 1. What changed

`procs.rs::is_bindable` accepted only OnAttack/OnCrit; rotation bound
nothing else; static mode zeroed every auto-cast proc; grant reports
printed one blanket "no modeled stream" reason. All four legs are gone:

- **Rotation mode** schedules every modeled family. Attack/crit bind to
  the rotation skill maximizing the renewal rate (unchanged); CastBuff
  binds to the scheduled buff casts (a buff recast every 4 s over a 30 s
  window gives lambda = 8/30); HitTaken / HitByMelee / HitByProjectile /
  HitByCrit / Block / OnKill schedule as expected-frequency side streams
  with no skill binding (`bound_to: None`, full numbers reported).
- **Static mode** schedules the same families through
  `Evaluator::static_trigger_stream`: attack triggers read the main
  skill's isolated rate; defensive families the documented encounter
  assumptions rolled against the sheet.
- **Unmodeled stays unmodeled with precise reasons**: LowHealth ("needs
  time-below-threshold grounding; a health-trajectory distribution would
  be required"), LowMana (no threshold-crossing frequency grounding),
  OnEquip (one-shot, no combat stream), Other (unparsed pattern). The
  old blanket "no modeled stream" text no longer exists anywhere.

## 2. DBR trigger support table

| ProcTrigger | triggerType | example controller | example grant | state |
|---|---|---|---|---|
| OnAttack | `AttackEnemy` | `cast_@enemyonattack_20%.dbr` | item_lightningsphere | modeled both modes |
| OnCrit | `AttackEnemyCrit` | `cast_@enemyonattackcrit_50%.dbr` | relic_pyroclasm | modeled both modes |
| HitTaken | `HitByEnemy` | `cast_@enemyonanyhit_20%.dbr` | Stormcage Legguards -> item_lightningchain_01 | modeled, APPROXIMATE |
| HitTakenMelee | `HitByMelee` | `base_atenemy_onmeleehit.dbr` | (base template) | modeled, APPROXIMATE |
| HitTakenProjectile | `HitByProjectile` | `base_atenemy_onrangedhit.dbr` | (base template) | modeled, APPROXIMATE |
| HitTakenCrit | `HitByCrit` | `cast_@enemyonhitcritical_10%.dbr` | (controller set) | modeled, APPROXIMATE |
| OnBlock | `Block` | `cast_@enemyonblock_10%.dbr` | (controller set) | modeled, APPROXIMATE |
| OnKill | `OnKill` | `cast_@enemylocationonkill_25%.dbr` | (controller set) | modeled, APPROXIMATE |
| OnCastBuff | `CastBuff` | `base_atally_oncastbuff.dbr` | (base template) | rotation: modeled; static: unsupported (no scheduled buff casts) |
| LowHealth | `LowHealth` | `base_atenemy_lowhealth.dbr` | tier1_25e star | unsupported with precise reason |
| LowMana | `LowMana` | `base_atally_lowmana.dbr` | — | unsupported with precise reason |
| OnEquip | `OnEquip` | `base_atally_onequip.dbr` | — | unsupported with precise reason |

Owner fixture rows (fixtures/acceptance/sorcerer_ZP4m7YGZ.json, rolls
from fixtures/import/sorcerer_v11_fixture.gdc):

- stormfield: `records/items/gearfeet/d110_feet.dbr` ->
  `records/skills/itemskillsgdx1/legendary/stormfield.dbr` via
  `cast_@enemyonanyhit_33%.dbr` (HitByEnemy, chanceToRun 33,
  skillCooldownTime 3 s), lightning 80-155.
- Stormcage Chain Lightning:
  `records/items/upgraded/gearlegs/d012_legs.dbr` ->
  `records/skills/itemskills/legendary/item_lightningchain_01.dbr` via
  `cast_@enemyonanyhit_20%.dbr` (HitByEnemy, chanceToRun 20,
  skillCooldownTime 2.5 s), lightning 115-380, chain x5.

Both printed blanket unsupported reasons before; after:

```
stormfield:   approximate: trigger-stream DPS 5332.0
              (rate assumption: when hit at 1.614/s from the documented
               default encounter (attacker OA 1850, 2.25 attacks/s,
               30% projectiles))
lightningchain: approximate: trigger-stream DPS 3712.2 (same assumption)
```

Totals on that fixture: static DPS 245678 -> 262830 (+7.0%), rotation
DPS 404268 -> 413312 (+2.2%).

## 3. Rate-assumption register

Every assumption-driven number cites these inline (see
`EncounterAssumptions::default` and `trigger_rates`):

| quantity | value | derivation |
|---|---|---|
| attacker OA | 1850 | midpoint of the M17 ensemble sustained-band endpoints trash-aoe (1500) and sustained-boss (2200) |
| attacker attacks/s | 2.25 | midpoint of trash-aoe 3.0 and sustained-boss 1.5 |
| projectile hit share | 0.30 | authored value of both endpoint presets |
| hits taken/s | rate x pth(1850, DA) x (1 - dodge) | same structure as gd-survival `incoming_process` (attacker CC discount not applied: DPS paths have no CC timeline) |
| melee/projectile split | 1 - proj share / proj share | the encounter splits projectiles from the rest; spells fold into the melee band |
| crit-taken fraction | crit_chance(1850, DA) | same OA-vs-DA table as outgoing rolls |
| blocks/s | p/(1 + p*landed*recovery) x landed | algebraically identical to gd-survival `effective_block_probability`; identity pinned by tests on both sides |
| kills/s | pack_size / engagement window | uniform-clear assumption; window 30 s (the default execution profile) |
| attacks/s (static only) | main skill's isolated rate | documented per-row as "static approximation" |
| buff casts/s (static) | none | CastBuff stays unsupported in static mode |

Evaluator-only calibration, never capture-validated: everything riding
on these rates reports Approximate (confidence component + report row),
never Modeled. Rotation-mode ledger-bound attack procs stay Modeled;
devotion-star defensive streams get their own aggregate Approximate
component.

## 4. Ledger reconciliation

`build_ledger` schedules identical terms (one `trigger-stream:<record>`
line per term) so `verify_against_evaluator` keeps its M4 exactness
contract; the twelve-grenado attribution gate passes with streams
included.

## 5. Gates

- cargo fmt clean; clippy (-p gd-model -p gd-evaluator -p gd-search
  -p gd-rotation -p gd-cli, --all-targets --all-features): only the nine
  pre-existing warning locations, all outside this branch's files.
- Fast-profile emulation (workspace tests minus live_data/bench/
  full_scale/long_budget markers, release): green except gd-search's
  known load-flaky quartus (addon_search_scores_granted_skill_levels,
  addon_search_uses_constraint_first_rank_not_damage_alone,
  component_and_augment_freezes_are_independent_in_destroy_and_scan,
  budget_evals_stops_the_search_early) which fail identically under
  parallel load on pristine integration@4a8d55e and pass individually.
- Live-data gates run under release (debug builds fail the strict dev
  audit by contract): confidence suite 4/4 including the new
  owner-fixture acceptance gate, search owner-grant acceptance,
  ablation owner-build confidence, explain round-trip honesty (3/3),
  import-save (6/6), `gdmm dev archetypes` green (no pin moved).

## 6. Open risks

- The default encounter is deliberately conservative mid-band. Builds
  whose real incoming-hit rate differs (e.g., melee glass cannons)
  scale their defensive-proc DPS proportionally; sensitivity is linear
  in lambda below the icd cap.
- On-kill uses uniform-clear; burst-clear play patterns front-load
  those triggers.
- Static-mode attack-trigger numbers assume the isolated main-skill
  rate; multi-skill rotations can differ (rotation mode has the true
  ledger).
