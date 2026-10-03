# M49 B1 — selected-action admission implementation evidence

Status: implementation evidence; root review is pending. This records the
current branch behavior and focused code oracles. It does not establish
charged-replacer cadence (B2), complete mechanic support, pet-only improve
readiness, or game-visible role calibration.

## Implemented boundary

`Skill` now carries ephemeral `damage_payload_levels`, derived while parsing
the record and its existing `buffSkillName` implementation chain. The shared
`main_action_role` classifier distinguishes `DirectDamage`,
`DefaultWeaponStream`, `Summon`, and `NonAnchor(reason)`. It accepts actual
typed offensive damage stats and exact authored payload fields:
`weaponDamagePct`, `skillDamagePercentage`, `offensiveElemental`, exact
`offensive{DamageType}`, and `offensive*Min/Max`. Other modifier percentages
and generic buff fields do not imply damage. Array payloads remain rank
indexed; one-value fields apply at every parsed rank. When payload-array length
exceeds typed stat buckets, the ephemeral metadata preserves those authored
ranks rather than truncating at the stat-vector length.

The role remains separate from `skill_template_support`. The synthetic
`Skill_AttackPathCharge` fixture is recognized as a damage-bearing role while
its template stays `ParsedEvalUnsupported`; no mechanic support or confidence
gate was widened. A supported `Skill_AttackRadiusLeap` fixture proves that a
damaging Movement button can be a direct action, while `Skill_Move`,
`Skill_Evade`, and `Skill_PetAttack` remain command-only. Weapon-pool default
and charged-scaling templates map to the separate weapon-stream role. The
`Reactive` button-burden category does not by itself exclude a damaging,
player-activated attack; automatic proc templates remain excluded separately.

`Evaluator::main_action_role` is the single loaded typed admission gate. It
uses `effective_skill_level`, factored from the existing evaluator rank
resolution, including equipped gear bonuses, grants, and allocated-form
attacks. For a complete build, a tree action with no hard points must have an
equipped active grant or allocated form witness; the evaluator's `.max(1)`
fallback alone is not availability evidence. The inherent BasicAttack/Default
weapon stream is the exception to mastery investment and still needs a
compatible equipped main-hand weapon. Charged replacers remain allocatable
actions. With no
initial build, search construction checks whether the skill can serve at any
rank through its parsed maximum/ultimate rank, leaving equipment and actual
rank checks to the complete candidate gate.

Search `try_new` rejects structurally invalid configured actions. Candidate
admission occurs in `eval_raw`, after owned candidate rows have been attached,
roll seeds projected, and imported-roll normalization applied. The same gate
therefore covers owned and hypothetical candidates. This does prepare/resolve
candidate gear in addition to later scoring; no prepared-view cache or
interface was added. Skill bonuses are fixed authored item/layer fields and do
not vary with numeric physical rolls; physical row identity/seed integrity is
covered by existing candidate provenance tests, not claimed as a rank-changing
roll effect.

The application parser, import selection, product improve boundary, GUI
choices, CLI `SearchEngine::try_new` callers, and public direct search scoring
use the shared gate. The GUI lists invested/unlocked mastery actions and
equipped Pressable grants, computes effective rank through the evaluator, and
shows both hard and effective rank. Invalid invested actions remain in the
unavailable list with the shared rejection reason. `BuildValidator` remains
Store-independent. Arbitrary Store paths do not become admitted anchors just
because the parser can resolve their names. Item grants require a
player-castable Pressable grant; an equipped non-granting build is a negative
case. This does not change static pet reporting or existing readiness and
confidence decisions.

## Current installed action census

I reran the existing CLI `map-tags` exact-path lookup on 2026-10-03. Its
provenance matched the retained M48 installed Store: Steam build
`24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, cached
Store `b51a6871…`. Query and output SHA-256 values are recorded below; query
paths are exact and bounded to the selected actions plus their three class
tree records.

| Role evidence | Current Store record | Class-tree membership / fields |
|---|---|---|
| Native default stream | `records/skills/default/defaultweaponattack.dbr`, `Skill_WeaponPool_Default` | Not in the three class tree records queried; authored constant `weaponDamagePct=100`, max level 1. A concrete build still needs an equipped compatible main-hand weapon. |
| Charged replacer | `records/skills/playerclass06/savagery1.dbr`, `Skill_WeaponPool_ChargedScaling` | Class 06 tree `skillName2`; max 16, ultimate 26, authored 26-entry `weaponDamagePct` (100 at rank 1, 162 at rank 26). Template support remains `Partial`; this proves selector eligibility only, not charged cadence. |
| Charged replacer | `records/skills/playerclass09/righteousfervor1.dbr`, `Skill_WeaponPool_ChargedScaling` | Class 09 tree `skillName18`; max 16, ultimate 26, authored 26-entry `weaponDamagePct` (100 at rank 1, 158 at rank 26). Template support remains `Partial`. |
| Damaging Movement button | `records/skills/playerclass01/blitz1.dbr`, `Skill_AttackWeaponCharge` | Class 01 tree `skillName15`; max 16, ultimate 26, authored 26-entry `weaponDamagePct` (135 at rank 1, 440 at rank 26). Source classifies `AttackWeaponCharge` as `Supported`; `button_class` classifies it as Movement. |
| Equipped active grant | `records/items/enchants/runes/d211_rune.dbr` grants `records/skills/itemskillsgdx2/runes/teleport_d211.dbr` | Item-authored level 1, no `itemSkillAutoController`; skill record is `Skill_AttackRadiusTeleport`, max level 1. This is a native item/grant pair and template identity, separate from owner fixtures. Its effective availability in a character still requires the exact equipped Pressable witness. |

The exact-path queries were `defaultweaponattack.dbr`, `savagery1.dbr`,
`righteousfervor1.dbr`, `blitz1.dbr`, `d211_rune.dbr`,
`teleport_d211.dbr`, and `_classtree_class01/06/09.dbr` under their
`records/skills/playerclassNN` paths. The six-action query SHA-256 was
`b02931b4805f9763674a72323153d44837083d23b6d19eb3bd007adb3143f4a1`; its
map output SHA-256 was
`8d00b4c821f8fd290c116c0365fd0da94dc858915c8f5f5b629b4f0628c19358`. The
tree-query SHA-256 was
`4856d3b72dc0ee78a8422791f492c1075b3a6ba0a4ce3701f1399279f3f3fea3`; output
SHA-256 was
`1ef2fb4a3beb9b5199f5bf94010604e1d56180501ebee3fec053c28d60bef150`.
These map-tags results establish the installed authored records and tree
references. They do not calibrate in-game picker visibility, weapon
compatibility rules beyond the current typed gate, grant activation behavior
in every context, or charged-replacer combat cadence.

## Persistence and semantic impact

`Skill` derives `Debug, Clone` only and has no serde representation. Store
caching persists raw Store records; the typed skill and ephemeral payload
metadata are rebuilt from those records. No Build, BuildSpec, CandidateBuild,
checkpoint, cache-key, or schema field was added. `StatVocab: Clone` is used
only to validate imports against a matching typed model without mutating the
loaded application vocabulary.

Impact classes: `MODEL`, `INTERACTION`, `SEARCH_COVERAGE`, and `EVALUATION`.
Admission and the GUI-visible choice set change for invalid or previously
hidden actions. There is no change to the legal item universe, ranking
objective, confidence rule, or persisted schema. Removing parser-time mastery
insertion fixes item-granted main-action rank: selected grant actions now use
the grant registry's resolved authored level in both role validation and
evaluation. This can change numbers for previously parsed grant-main-skill
inputs that were scored at the synthetic tree fallback rank 1. Ordinary tree
skill level resolution keeps the existing sequence. Root accepted the
evaluation correction and reserved semantic identity version 13 for
integration; this branch does not edit hashes or claim the old and new grant
outputs share evaluator identity.

## Focused proof and limits

The focused code oracles cover: ordinary typed direct damage; damaging
Movement; a non-damaging active wrapper; rank-specific damage fields; an
unsupported attack whose coverage remains unsupported; weapon-stream role;
passive and command rejection; a damaging pressable attack categorized as
Reactive; generic search without an anchor; a late-rank
action during unseeded structural admission; a complete zero-point build;
effective rank crossing into a rank-specific payload through an equipped
`+skill` layer; an equipped Pressable grant and its removal; and compatible
main-hand weapon presence/removal. The default stream's compatible-weapon
case deliberately has no mastery allocation. A direct `evaluate_once` call
also proves that public candidate scoring rejects a configured passive
anchor, while unseeded generic search remains allowed.

Focused commands and observed counts (after the last code change):

- `cargo fmt --all -- --check`: passed.
- `cargo test -p gd-model main_action_`: 2 passed.
- `cargo test -p gd-search default_weapon_stream`: 1 passed.
- `cargo test -p gd-search configured_`: 4 passed, including one unrelated
  `diverse` test selected by the substring filter.
- `cargo test -p gd-search structural_action_admission`: 1 passed.
- `cargo test -p gd-search effective_skill_rank_controls`: 1 passed.
- `cargo test -p gd-gui main_skill_`: 2 passed.
- `cargo test -p gd-app import::tests::`: 1 passed.
- `cargo check -p gd-model -p gd-app -p gd-search -p gd-gui -p gd-cli`:
  passed with existing dead-code warnings in `gd-search` and `gd-gui`.
- `cargo check -p gd-model -p gd-evaluator -p gd-rotation -p gd-app
  -p gd-search -p gd-gui -p gd-cli`: passed with existing warnings.
- Normal focused `cargo clippy -p gd-model -p gd-evaluator -p gd-rotation
  -p gd-app -p gd-search -p gd-gui -p gd-cli`: passed with existing
  repository warnings. Adding `-D warnings` fails on pre-existing lint debt including
  `gd-model/src/build_spec.rs:380` (`type_complexity`); it does not pass as a
  warning-free gate.

These fixtures prove the typed decision and caller boundary, not a complete
current Store census. They do not establish every supported damaging movement
variant, every current pet template, live game selection behavior, charged
attack cadence, or trustworthiness of unsupported mechanic results. Those
remain separate evidence gates.

## Root integration and semantic identity

Commit `287ff672` was reviewed and integrated at `11d7c69`. Root bumps evaluator
identity to `gd-evaluator-semantics-2026-09-20-v13`: the fixed-level item-grant
correction can change numbers for the same imported inputs, and the shared
confidence report changes. This is an `EVALUATION` impact as well as the
reported model, policy, interaction, confidence, and search-coverage impacts.

The game-legal universe and valid-candidate ranking formulas are unchanged.
Unavailable selected actions are excluded from permitted scored outputs and
exact allocation; valid learned, granted, and native actions remain eligible.
The benchmark oracle excludes unlearned selected mains independently. There
is no score repin or persistence-schema change. Evaluator-dependent cache and
benchmark fingerprints change through the existing semantic-version salt.

The final worker search gate passed 324/324 after exact test-only telemetry
trims. Post-integration real-source acceptance and the final project gate are
still pending; this source gate does not prove game-side combat calibration.
