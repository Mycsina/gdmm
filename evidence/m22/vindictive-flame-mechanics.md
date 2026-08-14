# Vindictive Flame — definitive mechanics (evidence-based)

Scope: answer Q1-Q6 on Vindictive Flame (VF) from the strongest evidence only:
DBR records (parsed with the repo's own parser) -> static executable disassembly
(Game.dll) -> owner statement. No game execution. This document is the input for
the later survival-calibration task; no evaluator code was changed.

## Fingerprints

| Artifact | Value |
|---|---|
| Game version | steam-build-24619876 (source: steam-manifest) |
| Data fingerprint (store) | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` |
| x64/Grim Dawn.exe sha256 | `219e5506875e49d00f3879bc8cd53bc87a65a0b6ecd81edaea42eebc465d641d` (4,686,920 bytes, PE32+ x64, compiled Fri Aug 7 2026, PDB `C:\Work\GD\GrimDawn\binaries\x64\SteamShip\Grim Dawn.pdb`) |
| Grim Dawn.exe (root, 32-bit launcher) sha256 | `29547aba72d9ca445be753f433328ac08beeeeb2a3c588f0ba29a0c848eee490` |
| Game.dll sha256 | `561227b4db56e4f6b58dfa23a2e86dd4bacbfd1fbe650be1f02d5791e19dc4a9` (8,866,304 bytes, exports 26,438 symbols) |
| Engine.dll sha256 | `e265f21795cc2a8b546277188900275808f53e6e0b95d6f868073c7e52618b5d` |
| Save analyzed | `fixtures/import/sorcerer_v11_fixture.gdc` (47,319 bytes; blocks: 3x v11 nested skills/items, others v1/v2/v5/v7/v8) |
| Capture | `fixtures/captures/sorcerer-lvl100/encounter-beronath-2026-08-12.json` (video-derived, lower-bound) |
| Tools | radare2/rabin2 6.2.0, rustc 1.96.1, repo at 89c51ae (branch m22/vf-mechanics) |

## The record chain

VF has **no separate toggle record**. `vindictiveflame1.dbr` is itself the toggle
*and* the proc — one record of type `Skill_OnHitAttackRadius` carrying the
reserve, the passive buff stats, and the on-hit attack.

| Record | Type | Role |
|---|---|---|
| `records/skills/playerclass02/vindictiveflame1.dbr` | `Skill_OnHitAttackRadius` | VF itself: toggle + passive stats + on-hit burst (class tree slot 30, `skillTier` 3, `skillMaxLevel` 16, `skillUltimateLevel` 26) |
| `records/skills/playerclass02/vindictiveflame2.dbr` | `SkillSecondary_ForkLightning` | Ulzuin's Wrath modifier (class tree slot 31, tier 5, max 12/ultimate 22) |
| `records/skills/playerclass02/_classtree_class02.dbr` | `SkillTree` | links the two above |

There is also a PVP-boss clone (`records/skills/nonplayerskillsgdx2/bossskills/pvp/vindictiveflame1.dbr`,
60-level, cooldown 3.0) — **not** the player skill.

## Q1. When does the health-regen bonus apply?

**Answer: continuously while the toggle is ON. The flame burst does not gate it.**

Engine evidence (Game.dll, all addresses are the linked image base 0x10000000):

1. `GAME::Skill_OnHitAttackRadius::CollectPassiveCharAttributes` @ `0x103d27e0`
   (the virtual that folds the record's character stats — characterLifeRegen,
   characterTotalSpeedModifier, ... — into the character) begins with:
   `cmp byte [ebx+0xac], 0; je <skip all stats>`. The single gate is the
   skill-active-state flag `[this+0xac]`.
2. The same flag gates the energy reserve: `Skill_OnHitAttackRadius::Update`
   @ `0x10414800` ends with `cmp byte [edi+0xac],0; je skip;
   call SkillActivatedBuffSelf::ApplyActiveCosts(Character&, delta)` @ `0x10414a16`
   — the reserved-energy cost is applied every frame only while `[0xac]!=0`.
   VF's reserve is drained continuously while toggled on in-game, so `[0xac]`
   is the toggle-on state.
3. Cross-check with a plain toggle-buff class:
   `GAME::Skill_BuffSelfToggled::CollectPassiveCharAttributes` @ `0x104068e0`
   uses the **identical** `cmp byte [ebx+0xac], 0` gate. BuffSelfToggled skills
   (e.g. Flame Touched) have their stats continuously while ON — the flag
   semantics are uniform across skill classes.
4. Flag lifecycle: `Skill_OnHitAttackRadius::ReceiveActiveUpdate`
   @ `0x10414d40` copies the 8-byte `SkillActiveState{int32, bool, bool}` into
   `[0xa8]`/`[0xac]`/`[0xad]` (the network `SkillActiveStateUpdateConfigCmd`
   handler). The activation branch plays `skillActivatedSound`
   (`spak_vindictiveflame_buff`) when `[0xac]!=0`; the deactivation branch calls
   `SkillActivatedBuffSelf::ApplyCost(<the updated [0xac] flag>)` (`movzx eax,
   byte [esi+0xac]; push eax; call ApplyCost` @ `0x10414e3e`).
   `Skill_OnHitAttackRadius::StopSkill` @ `0x104153e0` (toggle-off) clears the
   burst flag and sends active state {0,0}.
5. The *burst* state is a separate flag: `IsBuffActive`/`IsSkillOnHitActive`
   @ `0x104153d0` reads a single byte `[this+0x428]`, set by `AutoActivateNow`
   (@ `0x10414a5e`), cleared by `StopSkill` (@ `0x10415410`). `[0x428]` gates
   only the on-hit retaliation (Q2), never the stats.

Observation/interpretation/alternatives/falsifier:
- Observation: both stat-folders (OnHitAttackRadius, BuffSelfToggled) and the
  reserve application share the `[0xac]` gate.
- Interpretation: VF regen + % total speed apply 100% of the time while
  toggled on, independent of whether a burst just fired or enemies are near.
- Alternative rejected: "stats only while the burst is active" would require
  the stat gate to be `[0x428]`, and would make BuffSelfToggled auras pulse —
  both contradicted.
- Falsifying test (future live capture): stand far from enemies with VF on and
  observe the HP regen ticks continue at the full rate.
- Confidence: **confirmed** (two independent stat-fold anchors + reserve behavior).

## Q2. What produces the ~0.9 s cadence?

**Answer: the burst is an ON-HIT retaliation gated by the skill's cooldown —
not a periodic proximity timer, not an enemy-presence check, not a self-loop.
"Near an enemy" = "being hit" in a fight like Beronath's (constant attacks +
hazard ticks; the capture even records lingering hazard damage after the kill).**

Engine evidence:

1. Trigger source: `GAME::SkillManager::UnderAttack(ParametersCombat const&)`
   @ `0x1043fb70`, called from `GAME::CombatManager::TakeAttack` (xref
   @ `0x100e278e`) — the incoming-hit pipeline. It iterates the skill lists:
   per skill, if `IsSkillOnHitActive` (vtable+0xf8, i.e. `[0x428]!=0`) it calls
   `OnHitActivation` (vtable+0xd4). Every incoming hit (including DoT ticks)
   feeds this path.
2. `GAME::Skill_OnHitAttackRadius::OnHitActivation` @ `0x10414b70`:
   - requires the burst flag `[0x428]!=0`;
   - rolls `SkillProfile::GetActivationChance` (= `onHitActivationChance`, 100
     for VF) against a uniform random draw;
   - requires the cooldown countdown `[0x42c]==0`;
   - sets `[0x42c] = Skill::GetCooldownTime(...)` (the record's
     `skillCooldownTime` with gear cooldown reduction applied);
   - collects targets with `GameEngine::GetTargetsInRadius` around the character
     (radius = profile `skillTargetRadius` = 3.8 m) and spawns the burst
     (stun roll, per-target `TargetResult` @ `0x10414eb0`).
3. `Update` @ `0x10414800` ticks `[0x42c]` down by the frame delta every frame,
   accumulates `[0x430]`, and drains the reserve (Q1). It contains **no**
   proximity/radius check — the only radius logic in the whole class is inside
   `OnHitActivation` (who gets hit), never in the cadence.
4. Re-arm: `TargetResult` ends with `call [skill_vtable+0x30c]` =
   `AutoActivateNow` @ `0x10415012` (slot +0x30c of the OnHitAttackRadius vtable
   @ `0x105a5da0`, set in ctor @ `0x10414680`). `AutoActivateNow` (derived
   @ `0x10414a40`, base `SkillActivatedBuffSelf::AutoActivateNow`
   @ `0x1042bcf0` with gates: `IsSkillEnabled`, `Character::IsAlive`
   (vtable+0x230 = 0x10047260), `IsAutoToggle` (`[0x425]`), `[0x348]==0`,
   `[0xac]==0`, `ExclusiveSkillCheck`) sets `[0x428]=1`. Once armed the flag
   persists until `StopSkill` (toggle off).

Cadence arithmetic at the owner's allocation (true effective level 20, Q3):
`skillCooldownTime[19] = 1.3 s`; head `c211_head` carries
`skillCooldownReduction = 4` -> `1.3 * 0.96 = 1.248 s` between bursts while
hits keep arriving. The capture's `recovery_pulse_A` was measured at "~1 s in
several damaged windows"; the owner's "0.9 s" is consistent with a slightly
higher effective level (at ultimate 26: 1.0 s * 0.96 = 0.96 s) or with
estimation error. There is also a proc-based 70% cooldown reduction at 4%
chance on ring-2's suffix (`b_ar009_je_c`) — negligible for the steady rate.

Observation/interpretation/alternatives/falsifier:
- Alternatives rejected: (a) radius-gated periodic timer — no proximity check
  exists in `Update`; (b) pure periodic proc — the only trigger path is
  `UnderAttack` from `TakeAttack`; (c) the owner's "near an enemy" reading —
  during the Beronath fight proximity implies being hit.
- Falsifying test (future live capture): stand next to a non-attacking enemy
  with VF on — no bursts; count burst intervals while being hit constantly —
  interval = cooldown (1.248 s).
- Confidence: mechanism **confirmed** (five disassembly anchors); the exact
  0.9 s vs 1.248 s number **supported** (owner estimate vs computed cooldown).

## Q3. What the chain grants at the owner's allocation

Owner (from `fixtures/import/sorcerer_v11_fixture.gdc` import):
`vindictiveflame1 = 16` (hard cap), `vindictiveflame2 = 1`.

Gear that adds to VF (`augmentSkillNameN` fields, verified by scanning every
equipped item/component/augment/affix path for "vindictive"):

| Slot | Item | Field | Value |
|---|---|---|---|
| Waist | `records/items/gearaccessories/waist/d010_waist.dbr` — Ulzuin's Torment (`FileDescription`, tag `tagWaistD010`) | `augmentSkillName1 = vindictiveflame1`, `augmentSkillLevel1` | **+2** |
| Hands | `records/items/gearhands/d110_hands.dbr` — Cindertouch | `augmentSkillName1 = vindictiveflame1`, `augmentSkillLevel1` | **+2** |

**No equipped item carries a vindictiveflame `Skill_Modifier` record** (the
task's hypothesis about Ulzuin's Torment skill-modifier lines is false — the
belt has no `skillModifier`-style fields at all; its VF contribution is the
+2 skill level only).

True effective level = 16 + 2 + 2 = **20**. (The current model computes 23 —
see the bug note in the model table.)

Values at effective level 20 (0-based index 19 of each array) — every field
that is non-zero in `records/skills/playerclass02/vindictiveflame1.dbr`:

| Field | Full array (26 entries) | @ level 20 |
|---|---|---|
| `characterLifeRegen` | 10,20,30,...,110,122,134,146,158,170,182,194,206,**218**,230,243,256,274,292,330 | **218 flat regen** |
| `characterTotalSpeedModifier` | 3,4,...,13,13,14,15,15,16,16,17,17,**18**,18,19,19,20,20,22 | **18% total speed** |
| `characterManaLimitReserve` | 25..130 (22 entries) | **120 energy reserved** |
| `skillCooldownTime` | 2.5..1.0 | **1.3 s** |
| `offensiveFireMin` | 16..212 | **150 fire min** (no Max field) |
| `offensivePhysicalMin` | 8..116 | **80 physical min** (no Max field) |
| `retaliationFireMin` | 12..405 | **270** |
| `offensiveStunChance` / `offensiveStunMin` | 33 / 1.5 (single values) | 33% / 1.5 s |
| `onHitActivationChance` | 100 (single value) | 100% |
| `skillTargetRadius` | 3.8 (single value) | 3.8 m |
| `exclusiveSkill` | 0 | not exclusive |
| `charFxPakSelfNames` | `ulzuinflame_loop_chfxpak01` | looping self FX (no burst duration) |

`vindictiveflame2.dbr` (Ulzuin's Wrath) at 1 point (index 0):
`retaliationDamagePct` 6; `offensiveFireMin` 26; `offensiveLightningMin/Max`
22/42; `offensiveLifeLeechMin` **10** (flat leech); `offensiveKnockdownChance`
33% / `offensiveKnockdownMin` 1.2 s; `offensiveSlowLightningMin` 20 for 2 s;
`offensiveTotalDamageReductionPercentMin` 4% for 3 s (on targets);
fork: `sparkChance` 100, `sparkMaxNumber` 3, `sparkGap` 10.

Item cooldown reduction that affects the cadence: head
`records/items/gearhead/c211_head.dbr` `skillCooldownReduction = 4` (%).
Ring-2 suffix `records/items/lootaffixes/suffix/b_ar009_je_c.dbr`:
`skillCooldownReduction = 70` with `skillCooldownReductionChance = 4` (proc).

Localization (Text_EN.arc): `tagClass02SkillName13A=Vindictive Flame`,
`tagClass02SkillDescription13A=Ulzuin's eternal flame once brought life and
healing to the world...` (flavor only, no numbers).

## Q4. The flame burst

- **Damage type:** fire + physical, **fixed damage** — the record has *no*
  `weaponDamage*`/`weaponDamagePct` fields, so the burst carries 0% weapon
  damage. Fixed-damage, min-only rolls (no Max entries; the engine applies its
  standard min->max variation to Min-only rolls — multiplier not pinned here).
  Ulzuin's Wrath adds fire + lightning (with explicit Min/Max) on forking bolts.
- **Leech:** no % weapon damage => no ADCTH on the burst. The only leech in
  the chain is Ulzuin's Wrath's own `offensiveLifeLeechMin` (10 at 1 point).
- **Radius:** 3.8 m (`skillTargetRadius = 3.8`; engine `GetTargetsInRadius`
  with the profile radius around the character).
- **Target cap:** no cap field exists in the record; the engine collects all
  attackable targets in radius. The `max` argument passed to
  `GetTargetsInRadius` in `OnHitActivation` was not pinned — cap is at most
  engine-default (likely unbounded). Marked tentative.
- Confidence: type/radius/fixed-damage **confirmed**; target cap **tentative**.

## Q5. Engine confirmation (static, Game.dll)

The skill system lives in `Game.dll` (symbolicated; 26,438 exports) and
`Engine.dll`; the x64 game exe carries only UI/thin Game symbols. The
vindictiveflame chain is implemented by the `GAME::Skill_OnHitAttackRadius`
class (vtable `0x105a5da0`, installed by ctor `0x10414680`; ctor also sets
`[0x3fc]=1`, `[0x400]=0xe`):

| Function | Address | Key control-flow evidence |
|---|---|---|
| `CollectPassiveCharAttributes` | `0x103d27e0` | `cmp [this+0xac],0; je skip` — stats only while toggled on (Q1) |
| `Update` | `0x10414800` | cooldown tick `[0x42c]-=delta`; `[0x430]+=delta`; burst-target vector loop `[0x448..0x44c]`; `ApplyActiveCosts` while `[0xac]!=0`; no proximity logic |
| `AutoActivateNow` | `0x10414a40` | base `0x1042bcf0` gates: `IsSkillEnabled` (vt+0xf4), `Character::IsAlive` (vt+0x230), `IsAutoToggle` (`[0x425]`), `[0x348]==0`, `[0xac]==0`, `ExclusiveSkillCheck` (vt+0x294); derived sets `[0x428]=1` and hooks hit-callback (`vt+0x370`=GetHitCallbackPoint, `vt+0x2cc`) |
| `OnHitActivation` | `0x10414b70` | `[0x428]` check; `GetActivationChance` roll; `[0x42c]==0` check; `[0x42c]=GetCooldownTime()`; `GetCoords` stored `[0x438]`; `GetTargetsInRadius`; spawns burst; `[0x430]=0` |
| `TargetResult` | `0x10414eb0` | per-target `ParametersCombat` damage; ends `call [vt+0x30c]` = AutoActivateNow @ `0x10415012` (re-arm) |
| `StopSkill` | `0x104153e0` | `[0x428]=0` @ `0x10415410`; sends `SkillActiveState{0,0}` (toggle-off) |
| `ReceiveActiveUpdate` | `0x10414d40` | copies `SkillActiveState` -> `[0xa8]/[0xac]/[0xad]`; `PlayActivateSound` when `[0xac]!=0`; `ApplyCost(false)` on deactivate |
| `IsBuffActive`/`IsSkillOnHitActive` | `0x104153d0` | returns `[0x428]` (aliases of the same 7-byte function) |
| `SkillManager::UnderAttack` | `0x1043fb70` | xref from `CombatManager::TakeAttack` @ `0x100e278e`; per skill: gate vt+0xf8 (`IsSkillOnHitActive`) then vt+0xd4 (`OnHitActivation`); second list gate vt+0xe4 (`GetCurrentLevel`) |

Not pinned in the time box (partial): the *initial* call site of
`AutoActivateNow` on toggle-on (the arm before the first burst). The
consistent lifecycle — AutoActivateNow requires `[0xac]==0`, i.e. it runs in
the activation-command path *before* the active state is applied, and
`[0x428]` then persists until `StopSkill` — makes the re-arm at TargetResult a
no-op for VF. Q5 overall: **confirmed** for the toggle-buff processing and the
burst pipeline; the initial-arm call site **unknown** (reported, not guessed).

## Q6. Version drift

- `x64/Grim Dawn.exe` sha256 = `219e5506...` — **exact match** with the
  recorded capture provenance. The provenance collector
  (`crates/gd-data/src/provenance.rs`, `EXECUTABLES = ["x64/Grim Dawn.exe",
  "Grim Dawn.exe"]`) hashes the x64 binary first, so the recorded value has
  always referred to the 64-bit game binary.
- No other .exe in the game folder matches `219e5506...`. The root
  `Grim Dawn.exe` (`29547aba...`) is the 32-bit Steam launcher shell; no
  historical hash of it exists in the repo, so no drift claim can be made for
  it — and it does not matter: gameplay code ships in x64/Grim Dawn.exe +
  Game.dll/Engine.dll.
- **The game binary did not drift**; static-evidence confidence is high: the
  disassembled Game.dll belongs to the current install whose x64 exe matches
  the capture-time fingerprint, and the loaded data store matches the recorded
  data fingerprint `d53bac85...`.

## Current model vs truth

`crates/gd-evaluator/src/build.rs` + `crates/gd-survival/src/lib.rs`,
verified by running `gd-cli build/why` on the imported save.

| Aspect | Model today | Truth (evidence) |
|---|---|---|
| VF regen | Always-on flat regen whenever VF is allocated (`is_permanent_sheet_skill` includes `Skill_OnHit*`, build.rs:1005-1010; no toggle gating anywhere in gd-survival) | Continuous **while toggled on** — correct in kind, but must be gated on the toggle state, which the model does not even read |
| VF effective level | 23 (16 pts + "7 gear") -> regen 256, cooldown 1.2 s | **20** (16 + 2 belt + 2 hands) -> regen 218, cooldown 1.3 s |
| Why 23? | **Bug**: `gear_skill_bonus` -> `mastery_bonus` (build.rs:971-991) counts `augmentMasteryNameN` ("+N to <class> mastery": belt +1, head +1, relic Ulzuin's Pyroclasm +1) as +N to *every skill* of the class. In-game these raise the mastery bar only. This inflates every Demolitionist skill, not just VF | mastery bonuses are not skill bonuses |
| Burst | "on-hit 100% window 0.0s cooldown 1.2s", ~28% uptime via `retaliation_attacks` | Mechanism correct: on-hit, 100% chance, cooldown-gated, no duration window. Cooldown should be 1.3 s x 0.96 (4% head CDR) = 1.248 s at the true level 20 |
| Uptime % | ~15-33% scenario-driven | fine as a concept (hit-rate vs cooldown); recalibrate with corrected cooldown |
| Reserve | VF included via `toggle_reserved` (the model knows OnHitAttackRadius reserves; build.rs:845 comment) | correct |
| Toggle state source | none | save `SaveSkill.active` (save.rs:88-95; fixture: `active=0` — VF OFF at save time; only potion-modifier skills are saved active=1; toggles do not persist across sessions) and the capture manifest `toggles.vindictive_flame=false` for the fixture baseline. The owner's statement implies VF was toggled ON during the Beronath fights — toggle state must become a per-scenario input |
| Regen gap | model 1454.1/s vs observed ~372/s. VF's share at model's level 23 = 256/437 of the flat sum -> ~852/s of the 1454; at the true level 20 -> ~725/s | **Even zeroing VF entirely, the model would show ~600-730/s — roughly 2x the observed 372/s.** VF gating cannot reconcile the gap alone; the calibration task must also audit the other flat sources (devotions 166, mogdrogen 15) and the % regen modifier stack (1454/437 ~ 3.33x) |

## Model impact list (for the survival-calibration task)

1. Add a per-scenario toggle-state input and gate VF's `characterLifeRegen`
   (218 @ lvl 20), `characterTotalSpeedModifier` (18) and reserve (120) on it.
   Default: OFF from the save (`active=0`); ON for the Beronath scenarios per
   owner statement.
2. Fix `mastery_bonus`: `augmentMasteryNameN` adds to the mastery bar, not to
   skill levels. VF effective level 20, not 23 (and re-verify every other
   class skill's level in this build).
3. Use the corrected burst cooldown: `skillCooldownTime[19]=1.3` x
   `(1 - 0.04)` = 1.248 s; trigger = incoming hit rate, 100% chance, no
   duration window, radius 3.8 m, no target cap.
4. Burst damage: fixed fire+physical (Min-only rolls), 0% weapon damage,
   no ADCTH; Ulzuin's Wrath adds fire/lightning forks + flat leech 10.
5. Do not treat VF's regen as burst-gated; do not model the burst as
   periodic-proximity (the ~28%-uptime on-hit framing is the right shape).
6. VF is not an exclusive toggle (`exclusiveSkill=0`).
7. Flag for the calibration task: the 1454-vs-372 gap exceeds VF's total
   contribution; both "VF off" and "VF on" hypotheses leave a residual gap.

## Remaining unknowns

- The initial arm call site of `AutoActivateNow` at toggle-on (partial Q5).
- The exact engine min->max variation for Min-only fixed damage.
- The `GetTargetsInRadius` max-targets argument (burst target cap).
- Whether the game persists toggle-on state in `SaveSkill.active` at all
  (fixture evidence: OFF for VF; only potion modifiers saved ON).
- Owner's "0.9 s" vs computed 1.248 s: effective level during the actual fight
  unverified (fixture gear may differ from fight gear).
- Model's handling of Ulzuin's Wrath's fork-lightning damage/leech (not
  audited here).

## Reproduction commands

```sh
# record dumps (gd-cli recorddump, GD_GAME_DIR set to the bottle path)
recorddump "records/skills/playerclass02/vindictiveflame1.dbr"
recorddump "records/skills/playerclass02/vindictiveflame2.dbr"
recorddump "records/items/gearaccessories/waist/d010_waist.dbr"

# model behavior at head of this branch
gd-cli import-save fixtures/import/sorcerer_v11_fixture.gdc   # spec with skills/gear
gd-cli build <spec> --scenarios all                           # regen 1454.1/s; VF rows
gd-cli why <spec> characterLifeRegen                          # VF @23: 256 (bug evidence)
gd-cli v11-corpus <out> fixtures/import/sorcerer_v11_fixture.gdc  # save skill flags

# static analysis (no game execution)
rabin2 -s Game.dll | grep -E "Skill_OnHitAttackRadius|UnderAttack|SkillActiveState"
r2 -q -A -c 's 0x103d27e0; pD 60' Game.dll   # CollectPassiveCharAttributes gate
r2 -q -A -c 's 0x10414b70; pD 463' Game.dll  # OnHitActivation
r2 -q -A -c 's 0x1043fb70; pD 250' Game.dll  # UnderAttack loop
r2 -q -A -c 's 0x1042bcf0; pD 119' Game.dll  # AutoActivateNow base gates
```
