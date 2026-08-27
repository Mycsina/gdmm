# Onslaught evidence report

## Scope

This report records the evidence for Onslaught. It does not add an
implementation. It separates live data, game documentation, and inference.

The local game data was read from the CrossOver Grim Dawn install. The data
fingerprint was:

`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`

The main Onslaught record was dumped to `/tmp/onslaught1-record.txt` during
this investigation. The modifier record was dumped to
`/tmp/onslaught3-record.txt`.

## Discovery state

The historical discovery record lists these Onslaught finalists as
`unsupported`:

- `evidence/m23/discovery/funnel.md`
- `evidence/m23/wave7-discovery.md`

That record states that the finalists had unsupported item-granted procs.
It does not show that Onslaught itself caused the unsupported result. The
historical cause is therefore broader unsupported grant coverage, not a
proven Onslaught confidence component.

The current discovery record lists Onslaught results as `approximate`:

- `evidence/m23/discovery-v5/funnel.md`

The current final list contains Onslaught for mastery pairs `[5, 10]` and
`[2, 10]`. The survivor list also contains `[6, 10]` and `[1, 10]`.

## Exact data findings

The base record is a `Skill_WeaponPool_BasicAttack`:

- `/tmp/onslaught1-record.txt:3`
- `/tmp/onslaught1-record.txt:257`

It contains ordinary skill damage fields, including `weaponDamagePct` and
`offensiveColdMin`. The evaluator can use those fields as ordinary skill
damage.

The record also contains:

- `skillComboChargeDuration = [5]`
- `skillComboChargeLevel = [3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 6, 6]`

These are at `/tmp/onslaught1-record.txt:241-242`.

The Endless Rage modifier contains its own combo levels:

- `skillComboChargeLevel = [1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 5, 6, 6, 6, 7, 7, 7, 8]`
- `/tmp/onslaught3-record.txt:648`

The parser currently retains `skillComboChargeLevel` and
`skillComboChargeDuration` in level-indexed numeric stats because they are
not in `NON_STAT_FIELDS` in `crates/gd-model/src/skills.rs`. This is data
retention only. No evaluator applies the Onslaught stack rules.

The live model-store census (the same CrossOver database fingerprint) also
found the two metadata-only fields outside the Onslaught records:

- `skillComboChargeMultipliers`: one `Float` array on
  `records/game/gameengine.dbr`, values 15 through 600 in 15-point steps;
- `skillComboChargeSpendReduction`: four `Float` arrays on
  `records/items/lootsets/itemset_d108.dbr`,
  `records/skills/playerclass10/passive01.dbr`,
  `records/items/gearhands/d305_hands.dbr`, and
  `records/skills/itemskills/legendary/item_harbinger.dbr`.

Neither metadata-only field occurs on the active Onslaught skill or its
Endless Rage modifier. They remain explicit unsupported field classifications
without entering evaluated sparse stats. The confidence component therefore
reports the level/duration fields actually present on active records.

The parser explicitly excludes these combo metadata fields from ordinary
stats:

- `skillComboChargeMultipliers`
- `skillComboChargeSpendReduction`

They are listed in `crates/gd-model/src/skills.rs` under `NON_STAT_FIELDS`.

The following rules are not currently modeled:

- the shared character stack pool;
- one stack per generator cast;
- the stack maximum and its modifier changes;
- the five-second expiration timer;
- timer refresh after a new stack;
- the 15 percent absolute damage increase per stack;
- consumer eligibility and exclusions;
- auto-cast proc exclusions;
- stack consumption timing;
- whether the same action can generate and consume stacks;
- application of the bonus to duration damage.

## Confirmed rules

The official Grim Dawn combat guide says:

`https://www.grimdawn.com/guide/gameplay/combat/`

- Each stack adds 15 percent damage to the cooldown skill.
- A cooldown ability consumes the stacks.
- Debuffs and pet-scaling summons do not consume or benefit.
- Auto-cast cooldown item skills do not consume or benefit.

Zantai gives the more precise rule in the official forum:

`https://forums.crateentertainment.com/t/understanding-onslaught-onslaught-stacks-and-x-charges/155852`

- The generator adds a stack when it is cast, not once per target hit.
- A cooldown skill consumes the stacks when used, unless it is a debuff or a
  summon.
- The bonus is 15 percent per stack and is calculated after other bonuses.
- A modifier that adds Onslaught stacks increases the generator maximum. It
  can also enable generation for a skill that did not previously generate
  stacks.
- Brief cooldowns such as Albrecht's Aether Ray are treated as non-cooldown
  skills for this rule.

These sources confirm the stack amount, generator timing, the main consumer
rule, and the important exclusions.

## Inferred or unresolved rules

The wording “your character gains a stack” and “those stacks” supports a
shared character pool. It does not prove how the game combines different
generator maximums. That combination rule needs a capture or engine trace.

The live record gives a five-second duration. A community guide reports that
the pool expires when no stack is gained for five seconds and that a new
generator cast refreshes the timer:

`https://forums.crateentertainment.com/t/guide-onslaught-stacks-what-skills-it-works-with-and-not/156963`

This is useful supporting evidence, but it is not primary engine evidence.

The official sources say “damage,” but do not state whether duration damage
uses the same multiplier. The community guide says that DoT benefits. This
still needs a controlled capture.

The official sources do not define the order when one action could both
generate and consume stacks. They also do not state whether consumption is
at cast start, at the first hit, or at another event. The discovered
Onslaught record is a weapon-pool skill and has no cooldown, so this ambiguity
does not apply to Onslaught as the consumer.

The phrase “offensive stat” is not an eligibility rule. It cannot identify a
valid consumer. The implementation must use authored skill properties and
trigger mode, not a broad `cooldown > 0` and offensive-field test.

## Why rotation-only code cannot change standard discovery

The rotation evaluator is called by `evaluate_rotation_targets`. Standard
discovery evaluates build skeletons through its static search path. A change
inside rotation scoring therefore cannot change standard discovery rank,
confidence, or frontier membership.

The confidence report consumes explicit grant statuses in
`crates/gd-evaluator/src/confidence.rs`. It now includes the generic
combo-charge confidence component described below.
Adding rotation DPS does not change those statuses.

## Smallest discriminating capture

Use one live build with an Onslaught generator, one normal cooldown damaging
skill, one debuff, one pet-scaling summon, one auto-cast cooldown proc, and
one brief-cooldown skill. Capture the following events with timestamps:

1. Cast the generator once, then use the consumer.
2. Cast the generator while hitting one target, then while hitting several
   targets. Compare the stack count.
3. Cast the generator twice. Test the consumer after one and two stacks.
4. Wait just under and just over five seconds before the consumer.
5. Cast the generator again before expiry. Test whether the timer refreshes.
6. Record direct-hit and duration-damage values from the same consumer.
7. Test the debuff, summon, auto-cast proc, and brief-cooldown skill.

The smallest useful engine trace should log stack add, stack expiry, stack
consume, skill record path, cooldown, debuff/summon classification, trigger
mode, and direct versus duration damage events. This distinguishes every
remaining rule without exploring unrelated mechanics.

## Conservative confidence correction

The evaluator now reports an explicit `Unsupported` confidence component when
an allocated button skill or one of its allocated modifiers carries a
non-zero `skillComboChargeLevel` or `skillComboChargeDuration` value at its
effective level. Each component names the exact record path and fields. Its
reason states that shared stacks, expiry, consumption, eligibility, and damage
scope are not modeled. Ordinary offensive skills without combo fields are not
classified, and the ordinary Onslaught weapon damage remains unchanged.

The four combo fields are explicit Unsupported audit classifications. Level
and duration remain in level-indexed sparse metadata so the confidence scan
can resolve the effective rank. Multipliers and spend reduction remain
metadata-only and do not enter evaluated sparse stats.

## Expected affected-cohort result

The historical Onslaught finalists already remain `unsupported` because of
their recorded item-granted proc causes. The correction adds an explicit
Onslaught reason when its active combo fields are present; it does not treat
old rank values as acceptance targets.

Onslaught results with active combo fields are reported as `unsupported`.
Their DPS values do not change from this confidence-only correction.
The confidence gate may demote those results from the final frontier, so the
cohort must be rerun before reporting rank or frontier membership.

## Bounded cohort rerun

The affected class-pair cohort was rerun against the same live data with:

```text
gdmm --game-dir <CrossOver Grim Dawn> discover \
  --class-pair 5,10 --style attacker \
  --sweep-evals 3000 --survivor-evals 6000 --final-evals 12000 \
  --top-survivors 2 --top-finalists 1 --seconds 90
```

The filter matched three of 513 generated skeletons. The bounded budgets
produced no feasible candidate in stage 1, stage 3, or stage 4. Onslaught was
one of the two stage-3 rows, but its row had zero DPS and no confidence label;
there was therefore no current rank, confidence transition, or frontier
membership effect to report from this run. Historical values in the earlier
discovery funnels are retained as context only, not as acceptance targets.

The negative control is the confidence unit test for a sparse record carrying
`weaponDamagePct` but no combo fields: it produces no combo-charge component.

## Engine trace: shared pool, timer, multiplier, and spending

This section is a static trace of the installed `Game.dll`, SHA-256
`d91c184b65ace035672403a00eb7ba4f67dc506e635b6090d77c1d54b91e48d7`.
Addresses below are image addresses for that exact binary. The trace was
read from exported/decorated functions and their call sites; no game code was
changed.

### Proven state and call chain

`SkillManager::GetComboCharge` (`0x180080390`) returns the dword at
`SkillManager + 0x428`. This is manager state associated with the character,
not state stored on the generator skill. `Character` reaches the manager via
its skill-manager member at `Character + 0x850`.

`Skill::IncrementComboCharge` (`0x18046c4a0`) forwards to the manager. The
weapon-pool override `Skill_WPAttack_BasicAttack::IncrementComboCharge`
(`0x180501190`) first resolves its linked skill and forwards only when that
object is a `SkillActivatedWeaponPool` by RTTI. This is the proven
generator-specific gate for the Onslaught weapon-pool path.

`SkillManager::IncrementComboCharge` (`0x180529770`) has this relevant
behavior:

```text
if input-vector-size < 4 or manager + 0x430 > 0: return
modifier = skill.GetSkillModifierData(...)
if modifier.combo-level <= 0: return
manager + 0x430 = truncate(combo-time / character-attack-speed)
manager + 0x428 = min(manager + 0x428 + 1, modifier.combo-level)
manager + 0x42c = truncate(modifier.combo-duration)
```

The combo-level and duration are obtained through the skill modifier-data
path, which merges the skill profile and attached modifier data. The trace
proves that the resolved level is the cap used by each increment. It does not
prove an independent per-generator pool or the exact arithmetic used when
different generators contribute different caps.

`SkillManager::Update` (`0x18051bc70`) subtracts the update delta from
`+0x42c`. If the result is zero or negative while `+0x428` is nonzero, it
sets `+0x428` to zero and calls the skill-service update with a zero count.
The same function independently subtracts the update delta from `+0x430`.
Thus expiry is a shared pool reset driven by the stored duration; the trace
does not establish a refresh operation beyond the fact that a successful
increment overwrites `+0x42c`.

`GameEngine::GetComboChargeMultiplier` (`0x1802c4880`) treats its argument as
one-based: zero returns zero; otherwise it reads the table at
`GameEngine + 0x10a0`, indexes `level - 1`, and clamps to the last entry.
The installed `gameengine.dbr` table is 15, 30, ... 600. The collector
`Skill::CollectComboMultiplier` (`0x1804839f0`) writes
`100.0 + table-value` to `DamageScaleInfo + 4`. The damage processors multiply
that scale by `0.01`, so the proven factor is `1 + 0.15 * stack-count` for
the first table entries.

`CombatAttributeAbsDamage::Process` (`0x180100250`) and
`CombatAttributeDurDamage::Process` (`0x180100d30`) both consume
`DamageScaleInfo + 4`. Therefore the combo scale reaches both direct and
duration damage payloads that pass through these processors. This trace does
not prove that retaliation uses this same `DamageScaleInfo`, nor does it
classify every pet payload.

### Proven spending path and ordering

`Character::SpendComboCharges` (`0x180060240`) reads
`ParametersCombat + 0xa8`, computes a deterministic LCG roll, and compares
it with `100.0 - ParametersCombat + 0xa8`. On the spend branch it calls the
character skill service's combo update with a zero count. That update reaches
`SkillManager::SkillComboChargeUpdateCommand` (`0x18051bab0`), which writes
`SkillManager + 0x428 = 0`. On the other branch it calls
`Character::PlayComboChargeRemainFX`; no zero-count update is made.

The same `ParametersCombat` object carries the combo-present gates at
`+0xa4` and `+0xac`. `Character::AttackTarget` (`0x180067240`) calls
`SpendComboCharges` only after its target attack-processing virtual call has
returned. This proves spending is after that hit-processing call. It does not
identify the first internal damage substep within the target callback.

The spend-reduction attribute is loaded by the skill-attribute store as
`skillComboChargeSpendReduction` and its chance companion. The trace proves
that the resolved value reaches `ParametersCombat + 0xa8` and changes the
spend-roll threshold. It does not prove the full aggregation operator for
multiple sources.

### Exact remaining unknowns

Static artifacts do not safely settle the complete consumer predicate:

- the exact cooldown threshold and the virtual predicates surrounding
  `CollectComboMultiplier`;
- the precise debuff, pet-scaling summon, auto-cast, and brief-cooldown
  branches;
- the cap-combination operator for multiple generators/modifiers;
- whether one action can generate and consume in the same event;
- whether retaliation and every pet payload receive the same scale;
- the exact source aggregation semantics of spend reduction.

The minimum discriminating live capture is one character with an Onslaught
generator, a normal cooldown damaging skill, a debuff, a pet-scaling summon,
an auto-cast cooldown proc, and a brief-cooldown skill. Log
`+0x428/+0x42c/+0x430`, increment, multiplier collection, spending, and the
target damage callback while testing unequal generator caps, refresh just
before and after expiry, direct/DoT/retaliation payloads, each exclusion, and
one spend-reduction value.
