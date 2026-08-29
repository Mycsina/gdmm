# Onslaught combo-charge blocker

Date: 2026-08-29

## Scope

This change covers the smallest generic weapon-pool generator needed for the
discovered Onslaught builds. It does not implement combo-charge consumers,
consumer damage scaling, unrelated Berserker mechanics, or static combo
uptime.

## Evidence boundary

The loaded game data identifies Onslaught as a
`Skill_WeaponPool_BasicAttack`. Its record has an authored five-second combo
duration and a level-indexed combo cap. The allocated Endless Rage modifier
adds its own cap contribution.

The engine trace in `evidence/onslaught-evidence-report.md` is for the
installed `Game.dll` with SHA-256
`d91c184b65ace035672403a00eb7ba4f67dc506e635b6090d77c1d54b91e48d7`. It
establishes a shared character pool, a cap, an expiry timer, and the
weapon-pool increment path. It also establishes the gate-time fields in the
installed engine: `GameEngine +0x1080` is
`skillComboChargeTime = 0.35`, `GameEngine +0x1084` is
`skillComboChargeTimeRanged = 0.25`, and `AttackInfo +0x94` selects the
melee or ranged value. These values are bound to that executable and data
fingerprint. They are not fitted constants.

Reference data fingerprint:
`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.
Reference root database SHA-256:
`2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd`.

The engine trace does not establish the complete consumer predicate, the
damage event that receives a combo scale, same-action ordering, spend
reduction aggregation, or the cap operator for unequal active generators.

## Implemented behavior

- A weapon-pool skill with non-zero combo fields generates one stack per
  scheduled activation when its weapon gate is resolved.
- The shared pool uses one cap only when every active generator cap agrees.
  The cap includes the allocated attached modifier contribution through one
  evaluator helper shared by confidence and rotation.
- The authored duration expires the shared pool. A successful generator
  activation refreshes the expiry time.
- The supported weapon gate uses the fingerprint-bound authored melee/ranged
  combo times and the evaluated main-hand attack speed. An unknown weapon mode
  cannot enter this path.
- Every scheduled action must be a supported generator cast for the combo
  component to receive `RuleValidated` confidence. Toggles, filler attacks,
  movement, channels, dry-out events, and other casts keep the component
  `Unsupported`.
- Combo stacks do not change damage, duration damage, energy, cast costs, or
  static scores in this change. The authored multiplier table remains an
  evidence-only data reference.

## Explicit limits

Static scoring has no action timeline and remains unsupported for active combo
fields. A possible consuming action, unequal generator caps, an unknown weapon
mode, spend reduction, and same-action generation or consumption keep the
confidence component unsupported. Pet, retaliation, debuff, auto-cast, and
brief-cooldown consumer behavior remain unresolved.

No live capture was supplied for this change. The supported generator subset
is `RuleValidated`, not capture-validated. The prior discovery cohort must be
rerun before any ranking or frontier claim is made.

## Tests and semantic disposition

Focused tests cover generator gating, expiry, cap handling, non-generator
action rejection, and allocated modifier cap resolution. The existing fixture
values were not repinned. The evaluator semantic identity was bumped because
rotation and confidence
behavior changed.

The minimum live capture remains a character with an Onslaught generator and
controlled direct, duration, debuff, pet, auto-cast, brief-cooldown, and
unequal-cap cases. It must record the shared stack count, expiry, gate, damage
events, and consumer decision before consumer support is considered.
