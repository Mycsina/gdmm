# M23 mechanics family #12 — secondary/pet-fired attack templates

Implemented 2026-08-25 on `m23/secondary` (base integration@d92e6a6),
game data steam-build-24619876, fingerprint d53bac8537502b14.

## Census and reachability (before)

486 records across 21 templates classified
`parsed, evaluation unsupported`. Reverse cross-referencing every record
shows most templates are boss/nonplayer skills; the player-facing members
are class-tree nodes that receive build points:

| template | records | player-facing member(s) |
|---|---|---|
| SkillSecondary_PetModifier | 337 | tree nodes per summon + item link nodes |
| SkillSecondary_BuffSelfDuration | 23 | cadence3, eviscerate2, soulscythe3 |
| SkillSecondary_AttackProjectileAreaEffect | 18 | viremight2 "Volcanic Stride" |
| SkillSecondary_Tether | 14 | lightningnet2 "Lightning Tether" |
| SkillSecondary_AttackRadius | 13 | flamestrike2 "Explosive Strike", shadowstrike_mod2 "Nightfall" |
| SkillSecondary_AttackProjectileRing | 12 | leap2 "Fault Line" |
| SkillSecondary_ChainLightning | 4 | savagestrike2 "Torrent" |
| SkillSecondary_AttackProjectileDrop | 4 | windsofasterkarn2 "Hailstorm" |
| SkillSecondary_ForkLightning | 2 | vindictiveflame2 "Ulzuin's Wrath" |
| OnHitBuffRadius / OnKillAttackRadius / BuffAttackRadiusDuration / Orbiting | 3/3/3/3 | spectralarmor2, ravenousearth3 "Foul Eruption", judgment3 "Heart of Wrath", eyeofreckoning2 "Soulfire" |
| RadiusLightning / ChainBonus / TargetedSpawnPet | 11/10/20 | none — nonplayer only |
| Bonus / BuffRadius / BuffAttackRadiusDrop / PetSpawn / PetAttack | 1/1/1/2/1 | none — base/engine-default shapes |

`Skill_Secondary*`/`SkillPetAttack_*` have zero records; `Skill_PetAttack`
is the unreferenced engine default (`defaultpetattack.dbr`).

## What evaluates now

1. **PetModifier resolution** (`secondary: resolve ... pet skill`): nodes
   are pure links; parse resolves one hop via `petSkillName`, fixing item
   pet bonuses which previously read the bare node and evaluated to zero.
2. **Per-activation riders** (`secondary: evaluate per-activation attack
   riders`): AttackRadius, ChainLightning, AttackProjectileAreaEffect,
   AttackProjectileRing attach to their main like tree modifiers
   (explicit `skillDependancy`, else stem with `_mod<digits>` strip) and
   their pools join the parent's once-per-activation hit. Confidence:
   Modeled (radius/chain), Approximate (trail/ring geometry).
3. **Tree pet-modifier nodes**: assigned to the summon whose monster lists
   their target; allocated arrays fold into the pet pool (family #3
   conventions). Approximate (authored weapon-scaling unmodeled).

Coverage after: **5 supported templates / 384 records**, 16 templates /
102 records parsed-eval-unsupported with reasons (drop/orbit/tether repeat
timers would be understated ~20x by a once-per-activation fold; fork rides
the default-attack stream = family #1; on-kill needs kill cadence; buff
families need #8 uptime semantics).

## Deliberately not mapped

Hailstorm (rain every 0.1 s), Soulfire (orbital contact every 0.2 s),
Lightning Tether (beam ticks every 0.33 s for 8 s), Ulzuin's Wrath,
Foul Eruption, Heart of Wrath, Amarasta's Armlet-style trigger buffs,
all nonplayer-only families. Forcing these onto per-activation primitives
would invent or understate DPS; each keeps its reason in
`audit.rs::SKILL_RULES`.

## Output changes by design

Builds allocating any of Volcanic Stride / Explosive Strike / Nightfall /
Torrent / Fault Line gain their rider damage; pet builds gain tree-node
and item-granted pet bonuses. No archetype fixture allocates any of these;
the acceptance sorcerer's vindictiveflame2 stays unevaluated by design.
EVALUATOR_SEMANTIC_VERSION bump intentionally left to the wave merge;
moved pins are recorded in fixtures/repin-diff.md.
