# M23 A1 — Item-granted skills: shared evaluation + explicit unsupported

Status: IMPLEMENTED (branch `m23/a-grants`).
Owner evidence: none blocking; one optional capture request (see end).
Task: `tasks/m23.md` §5 A1.

## 1. Mandate and design decision

Any item-granted skill that materially contributes — damage, RR/debuff,
healing, buff uptime, defensive effect — must either:

- be evaluated through the same skill/proc/event machinery as native
  skills, or
- explicitly make the candidate confidence incomplete (print record,
  mechanic, expected relevance, reason unsupported).

Design decision: ONE common representation. The devotion-star proc model
(`StarProc`) became the shared `ProcSkill` type in
`crates/gd-model/src/procs.rs`, used by devotion stars AND item-granted
auto-cast skills. No second "item skill evaluator" was created. The
rotation binder, the WPS attack mix, the base fold, the energy reserve,
the button metrics, and the leech ledger each have one path for both
sources.

## 2. Implementation map (preflight)

Existing relevant machinery (before A1):

- `devotions::StarProc` + `ProcTrigger` + `level1_stats` + `has_damage_payload`
  (`crates/gd-model/src/devotions.rs`): devotion star proc model.
- Rotation proc binding `bind_procs` / `bind_proc`
  (`crates/gd-rotation/src/lib.rs:1330`): binds stars to the rotation
  skill maximizing trigger rate.
- WPS attack mix `compute_attack_mix`
  (`crates/gd-evaluator/src/build.rs:4022`): class-tree WPS pool.
- `toggle_reserved` (`crates/gd-evaluator/src/build.rs:905`): toggle energy.
- `fold_skills_scoped` permanent-sheet rule
  (`crates/gd-evaluator/src/build.rs:1081`).
- `add_unmodeled_item_skill_leech_exclusions`
  (`crates/gd-evaluator/src/build.rs`): the OLD behavior — every granted
  skill was one blanket "Unknown 0.0 DPS" exclusion, i.e. silently zero.
- Button metrics `count_button_metrics`
  (`crates/gd-model/src/skills.rs:488`).

Changes:

- NEW `crates/gd-model/src/procs.rs`: `ProcTrigger` (controller-authoritative
  parse), `ProcSkill` (shared star/grant proc model), `GrantClass`,
  `GrantDb`, `ResolvedGrant`, `GrantReport`, `grant_relevance`,
  `stats_at_level`, `level_value`, `skill_to_proc`, `family_label`.
- `crates/gd-model/src/devotions.rs`: `StarProc`/`ProcTrigger`/parsers
  MOVED to `procs.rs` (see §8 for the removal verdict). The devotion db now
  stores `ProcSkill`.
- `crates/gd-model/src/items.rs`: `Item.granted_skills`, `SetRecord`
  per-tier `granted_skills`, `ItemGrant` (`itemSkillName` +
  `itemSkillLevelEq` + `itemSkillAutoController`), `GrantLevel` (fixed /
  `itemLevel/4+k`), `ItemDb.grants` (`GrantDb` built by `build_grant_db`).
- `crates/gd-evaluator/src/build.rs`: `resolved_grants`,
  `grant_proc`, `grant_reports`, `grant_button_metrics`,
  `fold_granted_stats` (toggle/passive grants fold like native),
  granted toggles reserve energy, granted WPS join `compute_attack_mix`,
  `BuildResult.grants`, `print_result` grant section, granted-skill level
  resolution in `collect_skill_inputs`, min-side flat-pool fix (§7).
- `crates/gd-rotation/src/lib.rs`: granted pressables enter
  `rotation_castables`; granted auto-cast skills bind through `bind_procs`
  (shared with stars); rotation `grant_reports` with bound DPS.
- `crates/gd-evaluator/src/ledger.rs`: addon/relic sources fold through
  `fold_gear` so granted skills land in the right ledger source; flat-pool
  diagnostics.
- `crates/gd-cli/src/fuzz.rs`, `mutate.rs`: `ProcTrigger::Defensive` →
  `is_bindable()`.
- `crates/gd-search/src/ablation.rs`: trigger labels via `ProcTrigger::label`.

Potential duplicates checked: no second proc model, no second WPS pool,
no second button metrics. The `devpath.rs` module is unrelated (construction
sequences), not a duplicate.

## 3. Grant mechanics found in the owner's build ("bate em mim")

Import: `fixtures/import/sorcerer_v11_fixture.gdc` → spec with real rolls,
`main_skill = records/skills/playerclass02/grenado1.dbr`. The build carries
THIRTEEN granted skills. The task's named items resolve as:

| Grant | Source | Level | Class | State |
|---|---|---|---|---|
| `item_barrelsmithcrossfire` | Main Hand `d009_gun1h` | 2 | WPS | explicitly unsupported (non-WPS main) |
| `item_barrelsmithsalvo` | Off Hand `d008_gun1h` | 2 | WPS | explicitly unsupported (non-WPS main) |
| `item_duelist` | set `itemset_d008b` (2 pcs) | 2 | WPS | explicitly unsupported (non-WPS main) |
| `item_lightningchain_01` | Legs `d012_legs` (Stormcage) | 2 | AutoProc when-hit | explicitly unsupported (no incoming-hit stream) |
| `item_lightningsphere` | Amulet suffix `b_ar040` | 24 | AutoProc on-attack | EVALUATED (rotation binds; 6,143 DPS imported) |
| `relic_pyroclasm` | Relic `d008_relic` | 1 | AutoProc on-crit | EVALUATED (rotation binds; 9,821 DPS imported) |
| `conjurecinderwind` | Hands `d110_hands` | 1 | AutoProc on-attack | EVALUATED (rotation binds; 1,914 DPS imported) |
| `stormfield` | Feet `d110_feet` | 1 | AutoProc when-hit | explicitly unsupported (no incoming-hit stream) |
| `ignaffarpresence` | Chest `d107_torso` | 2 | Toggle | EVALUATED (folds + reserves energy) |
| `compa_arcaneresonance_01` | Seal of Resonance | 1 | Toggle | EVALUATED (folds + reserves energy) |
| `compa_aethercorruption` | Seal of Corruption | 1 | Pressable | EVALUATED (rotation-scheduled) |
| `leap_c214` | Rune `c214` | 1 | Pressable | EVALUATED (rotation-scheduled) |
| `compb_diamond_prismaticrage` | Arcane Diamond | 1 | Low-health buff | EVALUATED (native-equivalent inactive at full health) |

"Ulzuin's Torment" (belt `d010_waist`) grants NO skill: it grants +2
Grenado / +2 Vindictive Flame / +2 Divine Mandate via `augmentSkillName`,
which the gear-skill-bonus machinery already modeled. The task's "Ulzuin's
Torment procs" phrasing therefore maps to the belt's skill-level bonuses
(already modeled) — no zeroed item skill behind it.

Every report prints record, source, level, mechanic, relevance, and state
(`gdmm build --rotation` → "granted skills (M23-A1)" section).

## 4. Evaluated vs explicitly unsupported (data-wide census)

Resolved classification of all 2,574 direct item/set grants in the
installed data (GD + GDX1-3, game version 24619876):

- auto-cast proc: 1,940 — evaluated in rotation mode (bindable attack/crit
  triggers), explicit reason in static mode.
- pressable active skill: 193 — evaluated (rotation-scheduled + button
  counted).
- permanent passive/buff: 78 — evaluated (folded like native).
- toggled buff: 78 — evaluated (folded + energy reserved).
- low-health trigger buff: 39 — evaluated (native-equivalent inactive at
  full health).
- weapon-pool attack: 84 — evaluated when the main skill is a WPS main;
  explicit reason otherwise.
- unclassified (Other): 36 — explicitly unsupported with a family label:
  - `Skill_PassiveOnHitBuffShield`/`Skill_PassiveOnHitBuffSelf` (18):
    self-triggering on-hit procs (`onHitActivationChance`), no auto-cast
    controller. Native skills of the same template (1 in the class trees)
    get the same no-fold/no-schedule treatment.
  - `Skill_PassiveDualWieldWeapon` (3): dual-wield capability passive; the
    item-side dual-wield flags are modeled; the skill's own stats are not.
  - `Skill_SpawnPet` (15): reclassified PRESSABLE (native summons are
    pressable button skills; granted summons now enter the rotation).

The `onanyhit` filename convention: pinned to "when the PLAYER is hit"
(`HitByEnemy`) by the controller records' `triggerType` field and the
game's "Chance when Hit" tooltips. The controller record is authoritative;
the filename is the fallback. The old `OnAnyHit` = "per hit of the bound
skill" interpretation was wrong and is removed (see OPTIMIZER_PROGRESS.md).

## 5. Owner-build verification (before / after)

Evaluated with the exact owner spec (real rolls). BEFORE = HEAD `1ab3e5c`
(pre-A1), AFTER = this branch. Same binary path, same data.

| Config | BEFORE DPS | AFTER DPS | Δ | Grant contribution |
|---|---|---|---|---|
| static nominal | 235,128 | 245,678 | +10,550 (+4.5%) | granted toggles folded incl. the fixed/min-only pool |
| static imported | 283,531 | 296,163 | +12,632 (+4.5%) | same |
| rotation nominal | 351,766 | 404,268 | +52,502 (+14.9%) | bound procs 14,546 + pressables + toggles |
| rotation imported | 432,831 | 490,425 | +57,594 (+13.3%) | bound procs 17,878 + pressables + toggles |

Sheet line (verification mode): 144,967 → 153,043 imported (game anchor
160,642; the residual was −9.8%, now −4.7%). The fixed/min-only pool adds
the exact Ulzuin's-Presence 102 flat to the max side (mean +51 per hit
lightning). No fixture was repinned silently: the PROGRESS entry documents
the move and why the old behavior was wrong.

Acceptance check (live-data regression test
`owner_build_granted_skills_are_reported_not_silently_zero_live_data`,
GDMM_REAL_TEST-gated): every resolved grant has a reason OR a bound-proc
DPS OR an evaluated class; the three task-named skills are present with
the expected states. PASSED.

## 6. EVALUATOR_SEMANTIC_VERSION v2 — decision: KEEP

`crates/gd-evaluator/src/hashes.rs` was already bumped v1 → v2 by the
previous agent. Verified justified: the semantics change for identical
inputs includes (a) granted toggle/passive stats in the base fold (sheet
and DPS), (b) granted WPS in the attack mix, (c) granted pressables in
rotation scheduling, (d) granted toggles in the energy reserve, (e) button
metrics +1..N for granted actives, (f) the flat-pool min-side fix, (g)
`OnAnyHit` → `HitTaken` proc classification. All change evaluator output,
so the fingerprint bump is REQUIRED, not cosmetic. No fixture was repinned
without the PROGRESS entry.

## 7. Fixed/min-only flat pool: exact per-source tracking in the fold

The owner's build has Lightning base flat min 566 / max 374 — the pooled
min side exceeds the pooled max side. Root cause (found while closing
A1): `ignaffarpresence` (Ulzuin's Presence, Chest) authors FLAT DAMAGE AS
MIN-ONLY FIELDS — `offensiveFireMin = [50, 102]`, `offensiveLightningMin
= [50, 102]`, NO Max fields. The engine treats a Min entry without a Max
as a FIXED value (min = max): 102 fixed lightning means 102/102. The
A1 fold correctly added 102 to the pooled min side; the pooled max side
could not know it must also receive 102 (pooled base entries cannot
reconstruct per-source authorship), and the pipeline's max side fell
102 short — the capture-validated ledger gate caught it (406.2 vs 355.2).

**Fix (exact, per the owner's decision):** the fold now tracks a parallel
fixed/min-only pool (`Evaluator::accumulate_min_only`): at every fold
site, a source whose stats list carries a flat-min (or elemental-min)
entry with NO corresponding max entry contributes its value to the pool,
keyed by the min entry's vocab index. The pipeline adds the per-type pool
back into the pooled max side (minus the weapon/offhand/item-modifier
portions, which are pooled skill-side or weapon-side exactly). The pooled
result now EQUALS the source-aware ledger reference (Sigma source ranges
== folded range, min AND max); the ledger gate stays exactly as strict as
before. The pool threads through `fold_gear`/`fold_sets`/
`fold_skills_scoped`/`fold_devotions`/`fold_slot_stats`/`fold_granted_stats`,
`fold_build_base`, `BuildDelta` (per-slice pools + `min_only()`),
`compute_hit`/`main_skill_dps`/`score*`/`compute_attack_mix`/
`retaliation_attacks`, the rotation pipeline, the survival path, and the
ledger itself.

**Owner acceptance tests (all green):**

- Ulzuin's Presence exactness: fixed 50/102 folds as min = max (the
  per-hit mean equals the fixed value exactly).
- Mixed-source adversarial: 100-200 + fixed 50 -> 150-250 (mean 200).
- Multiple fixed: 50 + 20 -> 70-70.
- Ranged sources unchanged: 50-100 + 20-40 -> 70-140 (no overcount).
- Every source family exercised: gear, granted toggle, set bonus,
  ordinary passive skill, devotion star, component (augments fold through
  the same path) — each with the ledger provenance-equivalence assertion.
- Incremental equivalence: `BuildDelta` mutations adding/removing a
  min-only source equal a complete fresh fold on BOTH base and pool, and
  the incremental evaluation equals the full evaluation.
- `flat_pool_keeps_the_authored_max_side_and_fills_min_only_sources`
  pins the authored-max-kept and pure-min-only cases.

## 8. Min-without-Max data audit (owner request)

Scan of the installed production data (game 24619876, 82,297 records) for
every field family where a "Min" entry exists with NO corresponding "Max"
entry (or a zero Max — fixed-value semantics, like Ulzuin's Presence).
"Min-only records" = records with a nonzero min entry and no nonzero max
in the same family; "range-safe" = the model's consumer handles the
fixed/min-only convention exactly.

| field family | min-only records (nonzero / total) | model consumer | range-safe? |
|---|---|---|---|
| offensive flat damage (Fire/Cold/Lightning/Physical/Aether/Chaos/Vitality/Poison/Bleeding/Elemental) | ~1,200–2,100 per type (Physical 1,956; Fire 1,161; Lightning 510; ...) | global flat pool + skill-side pools | YES — NOW EXACT (this A1 fold pool + the per-source skill-side min-fill) |
| DoT damage (`offensiveSlow{Type}Min` without Max) | hundreds per type (e.g. Life 943, Bleeding 927) | ledger/skill-side DoT pools with the `mx > 0 ? mx : mn` per-source rule | YES (per-source exact) |
| DoT duration (`offensiveSlow{Type}DurationMin` without DurationMax) | hundreds (FireDuration 539, LightningDuration 261, ...) | duration reads use the first/level value; duration has no max convention | YES (single duration value) |
| life leech (`offensiveLifeLeechMin` without Max) | 740/748 | `leech_rate_from_stats`: `min != 0 && max != 0 ? avg : min + max` | YES (min-only = fixed rate) |
| retaliation (`retaliation{Type}Min` without Max) | 0 found (all records author both sides) | pooled retal min/max | YES TODAY (pooled; a min-only source would need the same side-channel — audit note) |
| CC/defensive stats (`defensive{Stun,Freeze,...}Min` without Max) | hundreds (Stun/Fear/Fumble/Confusion families) | survival/CC model consumes the value directly | YES (single-value semantics; no range convention) |
| `defensiveBase*` shield flats (BaseFire/BaseCold/... 19–45 per family) | 19–45 per family | block/armor model reads the value directly | YES (single-value) |
| RR families (`offensive{Type}ReductionPercent`, `ResistanceReduction{Percent,Absolute}` Min/Duration variants) | 1–6 per family | RR pipeline consumes the value directly | YES (single-value) |

The audit's lesson (matching the ADCTH precedent the owner cited): "Min/Max"
naming does not imply a range convention. Min-only fields are FIXED scalar
storage almost everywhere; the one place a RANGE convention exists — flat
damage — now carries the exact per-source treatment through the fold pool.

## 9. Verdict on the devotions.rs −205-line removal

INTENTIONAL and CORRECT. The removed code (StarProc, ProcTrigger,
level1_stats, has_damage_payload, float_level1) moved verbatim into the
shared `crates/gd-model/src/procs.rs` module — that move is the "one
common representation" the task mandates. Functionality was extended
(controller-record-authoritative trigger parse, level-indexed stats), not
deleted. The devotion proc machinery (`build_devotion_db`) is unchanged
in behavior except the intentional OnAnyHit→HitTaken correction. All
devotion tests pass.

## 10. Capture requests

Nothing blocks: every unmodeled mechanic is explicitly reported, never
approximated with invented values.

- WAITING_FOR_OWNER_EVIDENCE (optional, for future validation): a combat
  capture of Stormcage's Chain Lightning / stormfield procs (when-hit
  triggers) to calibrate an incoming-hit model later — exact request:
  equip the owner's build, fight a single mob pack that hits you
  continuously, log 60 s of combat, note the count and total damage of
  "Chain Lightning" and "Stormfield" procs from the floating combat text
  (screenshot at 60 fps or an OBS capture). Marked optional; A1 does not
  depend on it.
