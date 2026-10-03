# M49 B2 charged-scaling engine trace

## Identity and method

Static trace of the installed CrossOver Steam x64 `Game.dll`:

| Property | Value |
|---|---|
| Path | `/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn/x64/Game.dll` |
| Size / SHA-256 | 11,183,104 bytes / `07775a297050e84a846af1182731700614fb8b7bb41cca46b37fd24c90529387` |
| Build / paired data fingerprint | Steam build `24825149` / `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| PDB identity | `Game.pdb`, GUID `99825E3A689C4BDE9F190E9EA93722053` |
| Tool | radare2/rabin2 6.2.2, macOS arm64; targeted export/disassembly reads only; no game launched |

The identity matches the current-hash Onslaught trace in `/Volumes/Projects/gd/knowledge/04-combat-engine-damage.md:679-685`; its existing reproduction command and separately named limits are at lines 687-731. This trace reuses that DLL identity and does not promote the Onslaught consumer evidence to ChargedScaling evidence.

Reproduction used `rabin2 -E "$GAME_DLL"` and targeted `r2 -q -e scr.color=false -e bin.relocs.apply=true -c 's ADDRESS; pd COUNT' "$GAME_DLL"` reads at the VAs below. No `aa`, compile, or runtime probe was performed. The `0x1807770a0` scalar bytes decode as float `0.01`; `0x18077723c` decodes as float `1000.0`.

## Direct engine rules established

The `Skill_WeaponPool_ChargedScaling` exports are PDB-named and resolve in this DLL:

| VA | Export / finding |
|---|---|
| `0x1804fbb90` | `WPPreAttackCallback`: returns when attack-info vector is empty or the skill's `+0x640` delay is positive; otherwise calls `IncrementCharge`. It then publishes the current `+0x610` count. The callback signature has the vector of object IDs and an `AttackInfo`; that does not by itself prove what engine event makes the vector non-empty. |
| `0x1804fc820` | `WPPostAttackCallback`: calls `Skill::StartCooldown(false)` only when its `AttackInfo` object-ID vector is non-empty. It does not start cooldown for an empty vector. |
| `0x1804fbab0` | `IncrementCharge`: gets the effective skill rank (virtual slot `+0x1c8`), then reads a rank-indexed integer table in the skill-attribute store at `+0xae8`; its selected value caps current charge count (`this+0x610`). The index is one-based, clamped to the final loaded element. It reads a charge-indexed float table at store `+0xb18`, multiplies by `0.01`, and stores current scale at `this+0x614`. It also reads a charge-indexed table at store `+0xb00`, multiplies by `1000`, truncates to int milliseconds, and sets expiry countdown `this+0x61c`. Finally, store `+0xb30` is divided by `Character::GetAttackSpeed()` and truncated to int into `this+0x640`, which blocks subsequent increments until elapsed. |
| `0x1804fbc50` | `DecrementCharge`: removes one charge, then resets `+0x61c` from the `+0xb00` table at the remaining count. It recomputes `+0x614` from the `+0xb18` table, or sets scale to zero at count zero. |
| `0x1804fc5a0` | `Update`: subtracts frame delta from `+0x61c`; when the skill's active-state virtual check (`+0x1e8`) passes, an expired nonzero charge decrements by one; if that check fails, it resets all charge. It separately subtracts delta from `+0x640`. This is a decaying stack with refresh-to-remaining-count expiry, not proof of a named DBR field. |
| `0x1804fbd70` | `GetMaxChargeScale`: rank-indexes the `+0xae8` integer table, then charge-indexes the `+0xb18` float table; returns table value × `0.01`, or `1.0` if the multiplier table is empty. |
| `0x1804fc840` | `CollectLocalOffensiveDamageAttributes` passes the resolved charged scale to `Skill::AddModifierOffensiveDamageAttributes`. Thus charged scaling reaches this skill-local offensive-damage attribute collection path. |
| `0x1804fc930` | `CollectLocalOffensiveModifierAttributes` passes the resolved charged scale to `Skill::AddModifierOffensiveModifierAttributes`. Thus charged scaling also reaches this skill-local offensive-modifier collection path. |
| `0x1804fc9e0` | `CollectLocalWeaponDamage` multiplies the rank-selected `weaponDamage` percentage by current `+0x614` charge scale, then adds it to the output value. This is direct weapon-damage scaling in addition to the two collection paths above. |

These code paths establish engine use of current-rank and current-charge tables and the numerical `/100` and seconds-to-milliseconds conversions. They do **not** independently map private store offsets `+0xae8`, `+0xb00`, `+0xb18`, or `+0xb30` to the human-authored DBR keys `skillChargeLevel`, `skillChargeDuration`, `skillChargeMultipliers`, `skillChargeTime`, or `skillChargeTimeRanged`. Matching names in the binary and values in DBRs are not that mapping proof. Keep those field-to-offset correspondences unverified.

## Current gdmm boundary and gate

`crates/gd-model/src/skills.rs:8-29` excludes charge metadata from ordinary stats; lines 62-80 describe a charge/finale model and cast-time assumption. Lines 948-976 consume `skillChargeTime` only as cast duration; lines 1107-1110 retain `skillChargeLevel` and `PetSpawn`, but no charge multiplier/duration representation is constructed. `crates/gd-evaluator/src/build.rs:648-655` reads `skillChargeLevel` into combat refs; current DPS/cadence therefore does not implement the engine's charged-scaling state machine or resolve charged-stage multipliers. This is existing behavior, not a proposed implementation.

The earlier Onslaught report (`/Volumes/Projects/gd/knowledge/04-combat-engine-damage.md:722-731`) explicitly leaves damage-processor consumption and consumer eligibility/order unresolved for its separate combo pool. Do not transfer those Onslaught semantics to the `Skill_WeaponPool_ChargedScaling` path traced here.

### Remaining discriminators

- No trace here establishes which attack events produce a non-empty callback vector, which weapon-pool members/procs are eligible, or how successful damage correlates with that callback. Keep proc activation/rates and weapon compatibility unclaimed.
- No trace here measures per-stage cast/attack cadence or whether all current `skillChargeTime`/`skillChargeTimeRanged` variants map to `+0xb30`. The attack-speed division is proved; its exact source-field mapping and eligibility context are not.
- Store offsets are engine observations, not a stable model API. Exact DBR-name mapping needs a primary loader/attribute-identity trace or a controlled engine differential.
- The narrow acceptance oracle should select one real charged-scaling weapon-pool record and compare zero-charge vs one/multiple-charge results for its direct weapon damage and skill-local flat/modifier contribution, while recording callback count and post-hit charge state. Without that, preserve confidence gates and named unsupported rotation coverage.

