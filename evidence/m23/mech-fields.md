# M23 mechanics family #11 — pragmatic triage of the remaining unclassified field pairs

Status: IMPLEMENTED (branch `m23/fields`, based on
integration@d92e6a6).
Task: evidence/m23/mechanics-backlog.md row 11. Owner ruling of record:
"support enough to make a good approximation of what matters: finding a
good build that balances DPS and survivability. We don't need to support
EVERYTHING."

## 1. Census

Live audit over the installed build (compact store, model-visited
records): **20199 unclassified pairs across 329 distinct fields** before
this family; **0 explicitly-unsupported debt fields** (the list had been
empty since family 10).

Method: full dump via `gd_model::audit::audit_fields`, per-field value
and template sampling from the store, and cross-referencing every
unclassified name against the consumption sites in gd-model /
gd-evaluator / gd-survival / gd-rotation (build refs, charsheet,
skills metadata, procstream engine-field exclusions, rollengine draw
tables, survival cb_refs).

## 2. Triage table (all 329 fields accounted for)

Verified against the post-change live audit:

| disposition | fields | pairs | content |
|--------|-------:|------:|-------------|
| Supported — audit truth fixes | 4 | 643 | `characterDeflectProjectile` (255), `instantCast` (237), `characterManaLimitReserve` (80), `spawnObjectsTimeToLive` (71); the three sibling reserve variants are consumed but absent from visited records |
| Supported — bonus flat damage | 3 | 427 | `offensiveBonusPhysical{Min,Max}` folded onto the physical pool; `{Chance}` gate keeps gated payloads out of the baseline |
| Supported — retaliation slow rider | 3 | 66 | `retaliationSlowAttackSpeed{Min,DurationMin,Chance}` |
| Unsupported — explicit debt | 212 | 10955 | CC by owner ruling (55), pet-domain bases (5), refresh procs (8), shred/slow/fumble riders (50 incl. retaliation-slow Global), chance companions (49), defensive DoT-duration resists (14), racial (4), reflection/dispel/mana pressure (9), heal/life-restore (11), contagion (4), block modifier (1), `augmentAllLevel` (+1 all-skills); see the commented blocks in coverage.rs |
| Ignored — deliberate, out of scope | 94 | 8043 | level axes min/max/charLevel (6009), AoE/beam/wave geometry (47), skill-system plumbing (26), equip QoL/cosmetics/progression metadata (~15) |
| Unclassified — designed residual | 13 | 65 | conversion (`defensiveConvert`, `offensiveConvertMin`), nine `*DamageQualifier` shield-type markers, `modifierPotency`, `negativeDamageMult`, `purity` |
| **total** | **329** | **20199** | |

One-line reasons for every debt/ignored cluster live as comments on the
lists in `crates/gd-data/src/coverage.rs`.

## 3. What was actually wrong (the truth fixes)

Seven "unclassified" fields were consumed all along; only the audit's
hand-mirrored read set lagged:

- `characterDeflectProjectile` — survival `cb_refs` folds it into the
  avoidance fraction beside dodge
  (`avoid = dodge + projectile_share * deflect`).
- `characterManaLimitReserve{,Modifier,Reduction,ReductionModifier}` —
  evaluator toggle budget (`toggle_reserved`), rotation mana model,
  charsheet.
- `spawnObjectsTimeToLive` — pet TTL uptime (family 3 wave 1c).
- `instantCast` — skills.rs cast-time flag (metadata read).

## 4. Implemented mechanics

### 4.1 Bonus flat damage (`offensiveBonus{Type}{Min,Max}`) — 399 pairs

MI weapons, faction gear, upgraded items, and loot affixes carry
"+X Physical Damage" as `offensiveBonusPhysicalMin/Max`; before this
family those values never reached the DPS pipeline. Evidence for pool
parity: the engine's flat-damage draw order (GDIA FLAT list in
rollengine.rs) draws Physical and BonusPhysical identically — jittered
min→max rolls with item scaling — so the extractor now translates them
onto `offensivePhysical{Min,Max}`.

A paired `offensiveBonusPhysicalChance` (28 records, values 10 = 10%)
marks a chance-gated proc payload; those stay out of the deterministic
baseline entirely, mirroring the existing chance-gated
`skillCooldownReduction` policy.

### 4.2 Gear retaliation slow-attack-speed rider — 66 pairs

`retaliationSlowAttackSpeedMin/DurationMin(/Chance)` on armor,
jewelry, offhands, MI affixes, and sheet-folded passives synthesize an
OnHit attacker-CC breaker (`gear-retaliation-slow`): no cooldown, empty
payload, chance defaulting to 100% when no gate is authored (GD affix
text states a plain "Retaliation: X% reduction to enemy attack speed"
when no chance is given). The uptime math reuses the existing onhit slow
channel, so the incoming model sees exactly the same attacker-slow
uptime shape the skill-carried procs produce.

`retaliationSlowAttackSpeedGlobal` (6 records) keeps unverified modifier
semantics and stays explicit debt rather than being guessed into the fold.

## 5. Notable non-implementations (one-line reasons live in coverage.rs)

- **Pet bases are not player gaps**: `characterRunSpeed`,
  `characterSpellCastSpeed`, `healSkillDelay` appear ONLY on Pet /
  PetPlayerScaling records among visited records (1768 + 2003 + 1182).
  The player base values are engine constants absent from DBR. Under the
  family-3 static-rate/continuous-uptime pet model none of these change
  ranked outputs; consuming them means re-opening family 3, so they are
  explicit debt, not silent ignores.
- **Refresh procs** (~2300 pairs on Skill_Modifier records): semantics
  clear from names/values ("X% chance on <trigger> to refresh
  cooldowns/durations by Y s"), but consumption needs rotation-scheduler
  reset streams (adjacent to families #6/#7), not a pipeline fold.
- **CC families** (833 pairs): excluded by owner ruling; kept visible as
  debt rather than silently ignored, including the defensive resists and
  max-resists outside family 9's six consumed fields.
- **Shred riders** (`offensiveSlowOffensiveAbility*` = OA shred,
  `offensiveSlowDefensiveAbility*` = DA shred, total-speed slows): need
  an enemy-OA/DA/speed model — the family #2 leftover surfaced verbatim.
- **Chance companions** of already-folded damage terms (49 fields): the
  base terms fold unconditionally today; weighting requires per-term
  chance pairing across the pipeline and moves pins broadly.
- **`augmentAllLevel`** ("+1 to All Skills" epics, 64 records):
  build-relevant but needs wildcard plumbing in effective-level
  resolution; left visible as debt instead of a half-fold.
- **`defensiveBlockModifier`** (146): rollengine draws it like a flat
  defense stat, but its combat mapping (+% block damage vs recovery) is
  not pinned against a capture; folding blind risks overcounting block.

## 6. Residual unknowns (red-by-contract, 13 fields / 65 pairs)

`defensiveConvert`, `offensiveConvertMin`, nine `*DamageQualifier`
fields (typed shield qualification?), `modifierPotency`,
`negativeDamageMult`, `purity`. Semantics cannot be pinned from
names/values alone; they need a capture or binary evidence. The strict
dev audit stays red on exactly these by design; the opt-in live test
(`dev_mode_rejects_unknown_fields_on_installed_data_live_data`) now
asserts the residual equals this documented set.

## 7. Gates

- fmt clean; clippy `-p gd-model -p gd-data -p gd-evaluator -p gd-cli
  --all-targets --all-features` identical warning set to baseline.
- fast profile 907/907 green after each unit; no fixture pin moved (the
  locked archetype/bench/acceptance builds carry none of the newly
  consumed stats — see fixtures/repin-diff.md).
- New tests: read-set membership, classify_field dispositions, bonus-
  damage translation + chance gate, retaliation breaker synthesis,
  updated contract-state test.
