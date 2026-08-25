# M23 mechanics family 3 — pet model: attack speed, crit, uptime

Status: IMPLEMENTED (branch `m23/mech-pets`, commits 478aed6, e30991e,
1c9fb75 + docs). Backlog row 3 of `evidence/m23/mechanics-backlog.md`.
Game data basis: steam-build-24619876, fingerprint d53bac8537502b14.

## 1. Data findings (the evidence that shaped the model)

All findings were read from the installed records with the recorddump
probe; every claim below is reproducible with
`cargo run --release -p gd-cli --bin recorddump <path>`.

| Question | Finding |
|---|---|
| Pet attack speed from gear | 903 unique `petBonusName` records exist; 83 carry nonzero `characterAttackSpeedModifier`, 53 carry `characterTotalSpeedModifier`. These stats were already folded into the pet pool but never consumed. |
| Do pets crit | Pet monster records carry `criticalHitSound`; pet-bonus records carry 83x `offensiveCritDamageModifier` and 276x `characterOffensiveAbilityModifier`. The Briarthorn innate chain (`petskill_raven_innate1.dbr`) authors per-level crit damage (33 at level 16). |
| Where pet OA comes from | Every Pet/PetPlayerScaling bio equation record (2006 checked) authors `characterOffensiveAbility` as `(charLevel*A)+B`. Briarthorn rank-1 bio: `(charLevel*7)+40` -> OA 152 at pet level 16. |
| Summon lifespan | `spawnObjectsTimeToLive` on the summon skill is the authored lifespan. Temporary player summons author it (thermitemines 18s, stormtotem 14s, totem1 15s, mortartrap 24s, arcaneseal 24s, concussiverune 30s, icerune 30s, manticore 20s on a 45s cooldown, reapspirit 18s). Permanent ones omit it (briarthorn, hellhound, raven, skeletons, blightbeast). No Pet monster record uses `lifeTime` (762 checked, all zero/absent). |
| Player-scaling pets | Mines/totems/bladespirit/etc. spawn monsters of Class `PetPlayerScaling`; the chain resolver requires `Pet`, so only their debuff RR was extracted. Reap Spirit (`Skill_AttackSpellChaosSpawnPet`) spawns plain `Pet` wraiths with the identical skillName chain shape. |

## 2. Implementation

- `gd-model/skills.rs`: `PetSpawn.ttl_seconds` (spawnObjectsTimeToLive,
  fail-closed None), `PetSpawn.base_oa` ((A,B) from the linear bio
  equation, fail-closed None), chain resolver accepts
  `Skill_Attack*SpawnPet`, `UptimeSource` enum.
- `gd-evaluator/build.rs::pet_dps`: rate consumes the pet-pool speed stats
  under the shared cap; the crit roll uses `damage::crit_mult(pet_oa,
  target.da, pet_crit_dmg)` and scales direct hits and DoTs exactly like
  the player pipeline convention; `dps = (hit x rate + dot) x uptime`.
  A pet without derivable OA keeps multiplier 1.0 (no invented low-PTH
  band).
- Uptime: permanent -> 1.0 by data. Temporary ->
  `min(1, ttl / recast interval)`; recast interval = rotation ledger's
  achieved cast interval when a rotation ran (`pet_dps_with_cadence`),
  else static default `max(cooldown, cast time)` (raw cooldown, i.e.
  conservative; recast energy cost ignored).
- `gd-model/rotation_report.rs`: RotationReport.pet_uptime provenance;
  print_report says which source applied and keeps "approximate" only
  for static-default terms.
- `gd-evaluator/confidence.rs`: components for pet attack speed
  (RuleValidated), pet crit roll (Modeled), pet summon uptime
  (RuleValidated permanent-by-data / Modeled ledger / Approximate
  static-default).
- `gd-model/audit.rs`: Skill_AttackProjectileSpawnPet,
  Skill_AttackRadiusLightningSpawnPet, Skill_AttackSpellChaosSpawnPet
  move Partial -> Supported; Skill_TargetedSpawnPet stays Partial with a
  precise two-subfamily comment.

## 3. Assumptions register (documented inline at the sites too)

1. Pets share the player attack-speed percentage rule and the 200% cap.
   The engine speed pipeline is shared; no contradicting data.
2. The crit table (PTH tiers 1.1-1.5) applies to pet attacks. Supported by
   criticalHitSound + authored pet crit-damage stats; NOT capture-validated
   -> Modeled confidence, never silent.
3. Pet DoTs scale with the same crit roll as direct hits, mirroring the
   player DPS pipeline's existing convention.
4. Static default resummon cadence = max(authored cooldown, cast time).
   Conservative direction: CDR would shorten the interval and raise uptime;
   energy cost of recasting is ignored. Sensitivity: uptime scales linearly
   in TTL/interval below 1 (manticore: 20/45 = 0.444).
5. One modeled instance per summon skill (unchanged M5 scope); petLimit
   concurrency beyond one copy stays out of scope; pet death is not modeled.
6. `PetPlayerScaling` spawns stay unevaluated (player-stat inheritance has
   no evidence); classification left as before.

## 4. Validation

Unit tests (all green):
- gd-model skills: pet_spawn_chain_parses_lifespan_and_base_oa
  (TTL parse, linear equation shapes incl. negative/fail-closed,
  AttackSpellChaosSpawnPet resolution, permanent chain still resolves).
- gd-evaluator build: pet_attack_speed_modifiers_scale_the_pet_rate,
  pet_crit_uses_the_bio_oa_and_pet_crit_damage,
  temporary_pet_uptime_derives_from_ttl_and_cadence; the pre-existing
  captured-summon anchor (1317.42 uncritted decomposition) still passes
  with crit = 1.0 because the synthetic pet has no derivable OA.
- gd-search ablation: pet_terms_get_explicit_confidence_components,
  temporary_pet_uptime_is_classified_approximate.

Archetype regression (live): every row unchanged except
pet [thorned-horror] pet_dps/dps 1317.4 -> 1450.5. Decomposition:
OA 152 (bio 7x16+40), pth vs DA 0 = 113.458, innate +33% crit damage ->
crit x1.10103; 1317.42 x 1.10103 = 1450.52. The movement is exactly the
newly derived crit roll; rate (0.056), per-hit and DoT components are
unchanged.

## 5. Pending pins (wave bump required, NOT applied here)

EVALUATOR_SEMANTIC_VERSION must be bumped by the wave owner; this branch
did not touch hashes.rs. Until then:

- fixtures/archetypes/pet.json row thorned-horror:
  pet_dps/dps 1317.4 -> 1450.5 (+10.1%). Justification: the newly derived
  pet crit roll (see decomposition above). The archetype regression test
  fails on exactly this row until re-pinned after the bump.
- All other archetype rows (aar, dar, dot, grenado, retaliation,
  rotation, shapeshift, spam, wps) verified unchanged against their pins.
- Full-profile tests failing on exactly that pin (both resolve with the
  bump + re-pin): gd-cli::archetypes
  archetype_regression_table_is_locked_live_data, and gd-cli::store_cache
  cache_file_is_served_healed_and_bypassable_live_data (it runs
  `dev archetypes` as its probe). Every other live-data test passes:
  56 of 57 in the full profile's live-data set.
- `gdmm dev repin` refuses to run while the installed build matches its
  registry pin, so the fixture patch belongs to the wave-bump commit that
  also lands the semantic-version change.

## 6. pet-300 campaign before/after

Command (m21c acceptance equivalent, adapted to current flags):
search 6 5 --skill records/skills/playerclass06/summon_briarthorn1.dbr
--objective diverse --chains 8 --workers 8 --seconds 300 --front ...
--front-journal ... --front-checkpoint-secs 30

Run-to-run comparison (stochastic searches, no hash overlap):

| metric | before | after |
|---|---|---|
| archive attempts / successes | 23 / 10 | 45 / 22 |
| entries / cells | 10 / 10 | 18 / 18 |
| top DPS cell | 22740.7 | 27846.0 (+22.5%) |
| top survival cell | 133.5 | 300.0 (+124.8%) |

Exact evaluator-level delta on identical structures: every build from the
BEFORE archive re-evaluated under the new binary:

| recorded dps | re-evaluated | delta | driver |
|---|---|---|---|
| 22740.7 | 19721.0 | -13.3% | manticore uptime 1.0 -> 0.44 |
| 20882.6 | 18962.0 | -9.2% | same |
| 18546.6 | 16897.0 | -8.9% | same |
| 18451.6 | 16803.0 | -8.9% | same |
| 16397.0 | 14130.0 | -13.8% | same |
| 4134.0 | 3298.0 | -20.2% | manticore-dominated build |
| 1608.7 | 1762.0 | +9.5% | briarthorn crit only |
| 1272.8 | 1392.0 | +9.4% | briarthorn crit only |
| 165.9 | 166.0 | +0.1% | pet term negligible |
| 90.5 | 91.0 | +0.5% | pet term negligible |

Median -8.91%, range [-20.22%, +9.53%]. Two corrections are visible:
permanent pets gain their crit roll (~+10%), while temporary summons on
long cooldowns lose the old always-on overclaim (manticore: authored
20 s lifespan on a 45 s cooldown = uptime 0.44 under the static default;
the rotation ledger derives 0.67 when cast once per 30 s window). The
after-campaign's higher top cell and larger front show the search
exploiting the honest uptime signal instead of the overclaim.
