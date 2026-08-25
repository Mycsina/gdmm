# M23 mechanics family #8 — timed-buff uptime weighting in static mode

Status: IMPLEMENTED (branch `m23/buff-uptime`, based on
integration@d92e6a6).
Task: evidence/m23/mechanics-backlog.md row 8. Owner ruling 2026-08-25:
"timed buffs cant be assumed as always on, that unfairly makes them look
better."

## 1. What changed

- **Scope**: the `Skill_BuffSelfDuration` template — the family every
  existing special case (button classing, grant reports, rotation
  castables) already keys on. Toggled buffs stay always-on (a toggle is
  genuinely on); shapeshift forms keep folding through `fold_form_stats`;
  proc-carried buff windows stay owned by the family #2 machinery.
- **Uptime math** (`gd_model::skills::timed_buff_uptime`, beside the
  button-metric cadence math): `min(1, duration / (cooldown + cast_time))`
  from authored record values. A zero interval means instant recast and
  stays at uptime 1 (always-on). CDR and cast speed are ignored — the
  default understates real upkeep, conservative against the overclaim the
  family corrects. The rotation scheduler realizes exactly this duty cycle
  deterministically (re-press when the window expires and the skill is
  ready), so static mode, delta mode, ledger mode, and rotation mode weight
  identical records with identical factors.
- **Fold sites skip timed records** (`fold_skills_scoped` native loop,
  its `buffSkillName` linked-record fold, `fold_granted_stats` for
  Passive-class grants). The raw base and the character sheet become
  genuinely unbuffed for timed buffs — the display convention families #2
  and LowHealthBuff already follow. Points spent still count; a
  hypothetical zero-duration record keeps its historical always-on
  treatment instead of folding at uptime 0.
- **Dedicated collector** (`Evaluator::timed_buff_fold` /
  `apply_timed_buff_fold`, gated by `has_timed_buffs`): re-derives exactly
  the skipped records — allocated sheet skills with the exclusivity rule
  and gear-bonus level resolution, their linked timed records, deduped
  grants — and merges each once, weighted, into a combat-base copy,
  including the min-only mirror via the shared `accumulate_min_only`.
  Native/linked terms exclude the record's own cooldown/mana bookkeeping
  exactly like the fold sites; grant terms fold raw like theirs.
- **Merge sites** (next to the existing family #2 `combat_vectors`
  plumbing): `evaluate_targets_fold`, the search hot path
  `score_target_inner`, delta.rs (M4 parity), ledger.rs (`build_ledger`
  mirror — probe stays unbuffed, then timed fold, then payload fold),
  rotation `rotation_target_dps`. Display sheet, resist constraints, and
  toggle reservation stay on the raw base. Provenance rows stay empty on
  the search hot path (same convention as `proc_buffs`) while the numeric
  correction applies — without it the hot path would score timed buffs as
  *zero* once the sheet fold skips them.
- **Rotation path**: scheduler untouched. It inherits the same factor its
  own schedule realizes; the buff's press cadence keeps gating action
  economy as before. No double count: the scheduler never added stat terms;
  the wave-3 machinery folds only `modeled_procs` (devotion stars +
  AutoProc grants) which is disjoint from the timed-fold population
  (tree skills + Passive-class grants) by construction. Pinned by unit
  tests.
- **Confidence wiring** (`BuildResult.timed_buffs`,
  confidence.rs): one row per folded record (source, uptime, duration,
  interval, weighted field names) and an explicit Approximate component
  ("timed buff folds") citing the interval assumption. Headline relevance
  iff the weighted stats touch offensive/OA/attack-speed names — the
  family #2 rule. Grant-report prose no longer claims "folded like the
  permanent-sheet treatment".
- **Report**: `print_result` gained a "== timed buff folds ==" section
  listing every record with its cadence assumption.

## 2. Assumptions register

- Reapplication interval = authored `skillCooldownTime` +
  authored cast animation (`cast_time_seconds`). No CDR, no cast speed:
  deterministic, data-only, conservative in the direction the owner asked
  for (never overclaims the buff). A capture can replace this default.
- `Skill.duration_seconds` is parse-time max over level records; the fold
  weights level-resolved stats but the window uses that max (the same
  convention `press_interval`/`buff_uptime_min` already use).
- Perfect-play cadence: the player re-presses as soon as ready after
  expiry. This is the same premise the rotation scheduler makes.
- Zero-duration `Skill_BuffSelfDuration` records are not timed (always-on,
  unchanged); zero-interval records are uptime 1 (unchanged values).
- Scope is exactly `Skill_BuffSelfDuration`. Other pressable templates with
  windows (`Skill_BuffRadius`, `Skill_BuffAttackRadiusDrop`) remain
  always-on pending an owner ruling; they are rare and mostly AoE-field
  effects rather than self-windows.

## 3. Before / after (installed build steam-build-24619876)

Demo spec: Arcanist Panetti's Replicating Missile 16/50 mastery + Oathkeeper
Ascension 12/40 mastery, no gear, default target.

- Static: **973 -> 622 DPS** (-36%). Ascension's authored
  `offensiveTotalDamageModifier` +160 de-weights to +66.7 at uptime
  0.417 = min(1, 10 s / 24 s). Base DPS without the buff (spam archetype,
  same main) pins 373.9: 374 x 2.60 = 973 before, 374 x 1.667 = 623 after —
  arithmetic exact.
- Rotation mode (`--rotation`): **986 -> 630 DPS**, same factor; the
  scheduler's own buff-expiry re-press realizes the same duty cycle.
- Full-uptime control (Nightblade's Enchant 12: 60 s window / 8 s cooldown):
  static **428 = 428** byte-identical, with the report honestly showing
  `uptime 1.000`.

## 4. Tests

- gd-model: predicate scope; formula at partial/full/cooldown-only/
  zero-interval uptimes.
- gd-evaluator: partial/full/near-zero folds against the raw base
  (permanents byte-identical beside them); linked timed record weighted not
  always-on; granted duration buff counted exactly once (sheet 0,
  `modeled_procs` empty, single merge = expected value, one report row);
  Approximate confidence component exists citing the assumption.
- Fast profile: 908/908 green — see fixtures/repin-diff.md.

## 5. Open risks

- EVALUATOR_SEMANTIC_VERSION bump intentionally pending (orchestrator
  applies at merge); until then cached nominal scores across the change are
  stale for builds carrying timed buffs.
- Search ranking now sees de-weighted timed buffs; discovery outcomes can
  shift toward permanent/toggle stat lines. That is the intended correction.
- `Skill_BuffRadius` / `Skill_BuffAttackRadiusDrop` windows remain
  unmodeled (always-on) — flagged for a follow-up owner ruling.
