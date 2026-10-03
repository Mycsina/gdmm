# M49 B1 preflight — selected-action admission

Status: read-only preflight/proposal; no production edits. Expected bounded
implementation impact: MODEL and INTERACTION. EVALUATION/CONFIDENCE only if
the established accepted-anchor universe or its confidence gate changes. No
legal rule, canonical Build field, persisted schema, or evaluator formula is
proposed to change.

## Current path and exact gap

Build.main_skill is a single canonical record path. The shared app parser
resolves class-tree skills, then accepts any Store record path/name fallback by
parsing it and appending it to mastery 1's tree
(crates/gd-app/src/parser.rs:534–564). BuildValidator checks whether the path
is known under a selected class and returns only a warning on failure; it does
not know Store records or test anchor role/payload
(crates/gd-model/src/validation.rs:867–890). Keep that validator
Store-independent.

The existing model already has two partial pieces:
- ButtonClass describes player button burden and classifies commands,
  movement, summon, and charged-replacer types. It does not mean “valid
  direct-damage anchor” (crates/gd-model/src/skills.rs:129–160,307–390).
- skill_template_support describes mechanic evaluation coverage, not whether a
  particular instance is a usable anchor; it is an ordered template map
  (crates/gd-model/src/audit.rs:386–402,414–597).

The GUI has a different admission rule. Its save picker first allows only
Skill_Attack* and Skill_WeaponPool_BasicAttack, then filters button classes,
then walks Store buffSkillName links to find damage payload
(crates/gd-gui/src/main.rs:4896–4930,4954–4981). Therefore it excludes
ChargedScaling (Savagery/Fervor), Skill_WeaponPool_Default, and summon
families before checking the actual record. CLI import --main-skill and search
selection resolve from class trees only (crates/gd-app/src/import.rs:226–244;
crates/gd-cli/src/main.rs:6945–6970). By contrast, CLI spec parsing accepts
non-tree record paths through its Store fallback, and build/evaluate treats
unresolvable main_skill as a warning. Product improve only requires Some(path)
at its initial gate (crates/gd-app/src/product.rs:597–600).

There is no evaluator formula change needed for these paths. The evaluator
already:
- handles the default weapon stream and replacer mix explicitly
  (crates/gd-evaluator/src/build.rs:5635–5796);
- resolves grants from equipped bases, affixes, augments, components, relic
  bonus, and set tiers, and classifies/schedules granted pressables
  (build.rs:2482–2625; crates/gd-rotation/src/lib.rs:1496–1530);
- parses supported Pet-class summon damage separately from a main direct hit,
  while Partial PetPlayerScaling records stay incomplete
  (crates/gd-model/src/audit.rs:441–460; M48 report lines 144–174).

M48's charged-replacer practical zero rates and unsupported headline rows remain
the B2/D/E evidence gates; surfacing an action in a picker must not mark its
stream trusted.

## Typed role proposal without a Build/schema change

Keep Build.main_skill as the record-path anchor. Add/reuse a typed ephemeral
eligibility classification at the shared loaded-model/action gate, separate
from mechanic coverage:

- DirectDamageCandidate: active damage-bearing skill through its evaluated
  record chain. This can remain selectable for inspection/manual tinkering
  even when its mechanic coverage is Unsupported or ParsedEvalUnsupported;
  the existing readiness/confidence gate must withhold trusted recommendations
  for unsupported coverage.
- DefaultWeaponStream: default attack/replacer whose evaluated payload derives
  from the equipped weapon/weapon-pool path; flat skill damage is not required.
- Summon: invested, eligible summon that creates the existing modeled pet
  contribution. Carry this role into static diagnostics and GUI choices; never
  label its pet DPS as a direct hit.
- NonAnchor(reason): command, passive, modifier, pet attack command, or a
  resolved active skill with no damage payload. Do not infer that a skill is
  non-damaging only because its evaluator coverage is unsupported.

A role is not trust. Before search readiness, continue using the existing
relevant confidence and unsupported-baseline gate. In particular, a
PetPlayerScaling summon remains named unsupported; do not manufacture a role
or contribution for it. Keep pet-only improve/search readiness behind the
existing confidence gate and root product disposition; no second Build field,
new serialization, or alternate optimizer strategy is proposed.

For item-granted active skills, require a real grant witness from the selected
equipped build, not merely a Store record that can be synthetically added to
a tree. Evaluator.resolved_grants already provides the exact equipped-grant
view; reuse it. Preserve a legitimate grant's existing direct/pressable role.
This guard changes which unsupported inputs are admitted, not the numerical
evaluation of an already valid build/context.

Damaging movement-button skills are determined from their action/payload
evidence, not ButtonClass or mechanic coverage alone. Existing typed coverage
supports generic AttackRadiusLeap and AttackWeaponCharge, while AttackPathCharge
is explicitly ParsedEvalUnsupported; Skill_Move and Skill_Evade are Unsupported
(audit.rs:462–486,580–596,650–666). An active damaging movement skill can remain
selectable while readiness withholds trusted results for unsupported coverage.
Do not widen every Skill_Attack family.

## Gate placement and public/direct search callers

Proposed smallest gate:
1. A pure typed eligibility classifier on parsed Skill data, computed from the
   same Store record-chain traversal already used by the GUI picker, while
   leaving Build.main_skill unchanged. Keep coverage status as a separate field
   in diagnostics and readiness.
2. A LoadedModel/Application admission function that checks class membership,
   typed role, and actual equipped-grant witness. It returns the role and a
   player-actionable rejection. Keep BuildValidator independent of Store.
3. Route parser/import/GUI/product and CLI search entry points through that
   function. A parser fallback must not turn an arbitrary Store record into an
   admitted anchor without the typed role check.
4. Guard the public SearchEngine direct-call path using typed Skill role and
   the existing Build/evaluator grant view, so direct library clients cannot
   score a passive/modifier as their configured main anchor. Retain
   SearchEngine::new compatibility if possible; candidate evaluation should
   reject with an explicit typed outcome rather than panic. try_new currently
   validates frontier configuration only (crates/gd-search/src/search.rs:1661–
   1670). Search candidate archive admission currently checks BuildValidator
   and policy, not main-action role (search.rs:3287–3295).

SearchEngine constructor callers found by source search:
- Application product: crates/gd-app/src/product.rs.
- CLI product/improve/search/ablation: crates/gd-cli/src/main.rs.
- Other CLI workflows: mutate.rs, funnel.rs, gearswap.rs, study/runner.rs,
  fuzz.rs.
- Shared session operation: crates/gd-session/src/lib.rs.
- Search library portfolio/diverse/bench/oracle and many unit tests/examples:
  crates/gd-search/src/{portfolio,diverse,bench,oracle,search}.rs and examples.
The last group means validating only gd-cli would leave public direct callers
unguarded. SearchConfig allows a missing main skill for generic search, so the
gate should validate a configured anchor, not impose a new global “must have
anchor” rule on every library search.

## Minimum later implementation write set

A owns the parser/GUI/CLI hot files until integration. After A releases them,
the likely minimum is:
- crates/gd-model/src/skills.rs: typed role enum/field or pure classifier if
  existing typed fields cannot encode the distinction;
- crates/gd-app/src/lib.rs: shared LoadedModel action admission and
  actionable error;
- crates/gd-app/src/parser.rs and import.rs: route text/save selections through
  the gate;
- crates/gd-app/src/product.rs: enforce readiness before search;
- crates/gd-search/src/search.rs: public constructor/candidate boundary guard;
- crates/gd-gui/src/main.rs and crates/gd-cli/src/main.rs: render/use the
  shared role for choices and non-parser selection paths.

Do not expand to evaluator formula files unless a supported path is proven to
omit its existing stream. That would be B2, with its own proof.

## Proof obligation and stop

Independent role cases: ordinary attack, default attack, charged replacer,
equipped item grant present/absent, Pet-class summon, PetPlayerScaling summon,
passive, modifier, Skill_Move/Skill_Evade command, and supported damaging
Movement button. Use current installed record/template census plus typed
payload/chain evidence. For each DirectDamage result, show actual nonzero
damage payload and Supported template. For DefaultWeaponStream, show the
existing weapon-stream ledger path. For Summon, show the existing pet row,
distinct from main hit, and retain confidence relevance. For grant, removing
the granting equipment must remove grant eligibility. A plausible incorrect
prefix-only gate must be rejected because it admits passive/modifier/command
records; a ButtonClass-only gate must be rejected because it excludes valid
damaging movement and replacer roles.

No evaluator numeric changes are expected for a candidate that was already
admitted and whose Build/context are identical. Admission/readiness and GUI
selection coverage change. Stop for root review if the typed role requires a
new canonical Build anchor field, a new pet-only search contract, guessing
whether a summon is a direct hit, or confidence bypass.
