# M23 mechanics family #2 — uptime-weighted proc buff/debuff payloads

Status: IMPLEMENTED (branch `m23/mech-fold`, based on
integration@4f603c7).
Task: evidence/m23/mechanics-backlog.md row 2. `ProcSkill.buff_stats`
parsed fully but contributed zero to pools or RR; `fold_devotions`
blanket-skipped every `*_skill.dbr` star.

## 1. What changed

- **Payload classification** (`procstream::classify_payload`, decision
  documented inline): enemy debuffs (`SkillBuff_Debuf`,
  `SkillBuff_Contageous`, or any payload carrying `debufSkill`);
  player self-buffs (`Skill_Buff*`, `SkillBuff_Passive` — the authored
  `skillActiveDuration` is the buff window); everything else is an
  attack/pet template whose duration describes a projectile or pet
  lifetime, so nothing folds.
- **Uptime-weighted fold** (`procstream::fold_proc_payloads`): every
  modeled trigger stream contributes its payload weighted by the §8.1
  uptime of its authored window. Player-buff stats join the combat
  base; enemy `-X% defensive{Type}` values translate onto dedicated
  per-type synthetic slots (`__procRr*`, the `__petRr*` precedent) that
  `compute_rr` consumes through its existing negative-value branch as
  stack-family RR — zero changes to `compute_rr` itself, and the player
  resist sheet never mixes with enemy resists.
- **Dedupe by construction**: the per-trigger damage pipeline
  (`proc_payload`/`proc_dot_dps`) owns the damage-pool fields
  (per-type flats, elemental flats, `weaponDamagePct`, DoT min/max);
  attack-bearing payloads exclude exactly those fields from the fold;
  pure stat procs own their flats outright. Engine-mechanics fields
  (`skillMaxLevel`, `skillCooldownTime`, camera shake, contagion radii,
  ...) never fold. Pinned by unit tests.
- **Static mode** (`evaluate_targets_fold` + delta.rs mirror): first
  pass on the raw base yields the achieved isolated rate; uptimes ride
  on the wave-2 documented defaults (isolated rate / encounter rates).
  When any stat window folds, every DPS term recomputes on the
  buff-weighted combat base; the display sheet stays un-buffed.
- **Rotation mode** (`rotation_target_dps`): `bind_procs` moved above
  the per-skill DPS loop (no data dependency); ledger uptimes weight
  the fold, and skill hits, DoTs, pets, and RR all run on the combat
  base. Binding damage payloads stay evaluated on the raw base (their
  per-trigger terms are unchanged; the fold takes the complement).
- **Ledger parity** (`build_ledger`): identical two-pass structure; each
  folded window becomes its own attributed `SourceFold`
  ("proc payload <record> (player buff window, uptime u)") so pct/resist
  stages reconcile exactly. Verified: residual 0.000000 on the demo build.
- **fold_devotions**: still skips `_skill.dbr` in the unconditional pass
  — now documented as *delegated* to the weighted fold (folding there
  too would double count). Unmodeled triggers stay excluded everywhere
  and surface precise reasons on report rows. Verified: no `_skill.dbr`
  star reachable through any constellation lacks a parsed proc, so the
  skip never drops passive stats.
- **Confidence wiring**: `BuildResult.proc_buffs` carries one row per
  term (kind, uptime, formula, folded field names, provenance note,
  Modeled/Approximate). Rotation action-bound folds are Modeled;
  defensive side streams and all static folds are Approximate.
  `build_confidence_components` emits explicit components — no silent
  upgrades. `print_result` prints a "proc payload folds" section.

## 2. Assumptions register

| assumption | where | effect |
|---|---|---|
| buffed stats do not feed back onto trigger rates | one-shot fold, both modes | uptime slightly understated for attack/crit/speed buffs; linear in uptime below 1 |
| static uptimes ride on wave-2 defaults | `static_proc_uptimes` | same calibration as family #1: isolated main-skill rate, encounter assumptions vs the raw sheet |
| strongest-only RR families take max of weighted values | base scan via `compute_rr` | exact for single-source; multi-source corner cases documented |
| proc payloads evaluate on the raw base in rotation mode | `bind_procs` placement | proc hit terms unchanged from family #1; avoids self-feedback |
| enemy OA/DA shred, protection shred, debuff damage riders stay unmodeled | EnemyDebuff field filter | surfaced verbatim on term rows |

## 3. Before / after (devotion-proc-heavy carrier)

Spec: Demolitionist+Arcanist Grenado carrier, devotions Behemoth /
Crab / Harvestman's Scythe / Hydra / Turtle / Widow / Lotus / Tempest /
Ulzaad (51 pts), enemy fire/cold/lightning 80%, DA 900:

| path | before (4f603c7) | after (this branch) |
|---|---|---|
| static DPS | 4920 | 4990 (+1.4%) |
| rotation DPS | 7138 | 7251 (+1.6%) |
| ledger residual | — | 0.000000 |

Ulzaad's tier2_37d proc folds +40% physical/pierce at uptime 0.193
(static) / 0.212 (ledger) ≈ +8% physical pool while up; Behemoth's
tier2_28f folds +50 life regen at 0.212. Ledger lines:
`pct:0:proc payload records/skills/devotion/tier2_37d_skill.dbr
(player buff window, uptime 0.193) offensivePhysicalModifier`.

## 4. Gates

- cargo fmt clean; clippy (-p gd-model -p gd-evaluator -p gd-search
  -p gd-rotation -p gd-cli --all-targets --all-features): warning set
  identical to baseline@4f603c7 (9 locations, all pre-existing, none in
  new code paths beyond line drift).
- Fast profile (`cargo nextest run --release --profile fast`):
  899 passed / 0 failed / 69 skipped. No fixture row moved.
- Live-data suite (`--profile full -E 'test(/live_data/)'`,
  GDMM_REAL_TEST=1): 58/60 pass. Two failures are INHERITED from base:
  `owner_build_granted_skills_are_reported_not_silently_zero_live_data`
  and `owner_build_confidence_classification_live_data` fail
  identically (same panics) at pristine 4f603c7 — owner-build data
  drift, not family #2.
- No EVALUATOR_SEMANTIC_VERSION bump applied (orchestrator bumps at
  merge). Outputs change by design for builds whose procs carry stat
  windows; locked fixtures carry none, hence no pin movement.

## 5. Open risks

- The static second pass doubles `main_skill_dps` cost for builds
  carrying stat-window procs only (unaffected builds skip the fold
  entirely via `has_foldable_payloads`). Search score paths never
  schedule procs (pre-existing family #1 gap), so search throughput is
  unaffected.
- `skillLifePercent`/`skillLifeBonus` fold as unknown-but-inert indices;
  nothing reads them from base today. If the game applies them to max
  life while the buff is active, life-side outputs understate.
- Reduced/flat RR families remain unreachable from proc payloads in real
  data (the data only authors the DoT-style Min/Duration variants, which
  stay unmodeled with reasons — backlog family #11 territory).
