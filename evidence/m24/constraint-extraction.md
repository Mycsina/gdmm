# M24-E1 constraint extraction audit

Status: complete, evidence only. This audit is based on the M24-E0 worktree at
`6b94ff7`, on top of `m23/integration` commit `73752db`. It does not add a
solver, change search, or change evaluator semantics.

## Finding

The feasibility problem is mixed. The model has a useful explicit kernel for
discrete build structure, budgets, policy restrictions, gear eligibility, and
additive defensive totals. It does not have a complete legality model for all
of those domains, and several floors are only authoritative after folding a
build through the evaluator. The correct first solver study is therefore
bounded and validator-led.

There is source-level model-family coverage for 22 of the 25 listed rows. This
is a count of rows with an identifiable explicit, linear, auxiliary-variable,
or cheap-derived model family in the current code. It is not a runtime
percentage, a solver-readiness percentage, or a claim that the current
validator is complete. The remaining three rows are evaluator-quality
semantics: damage conversion, practical DPS, and survival metrics.

The current validator is authoritative at the Build boundary, but its
coverage is not the same as model coverage. A prototype must emit an ordinary
`Build`, run `BuildValidator`, run `CompiledBuildPolicy` when present, and
record every mismatch. It must not weaken or bypass those checks.

## Stage and model terminology

The intended ordering is:

```text
structural completion -> game legality -> BuildPolicy -> hard floors -> quality
```

Here, “linear/discrete” means that a solver can express the rule with Boolean
or integer decisions and linear sums once source values are fixed. “Aux vars”
means that counts, effective totals, or derived state must be represented as
additional variables. “Needs evaluator” means that the current authoritative
answer is obtained from a folded `BuildResult`, a rotation, or a survival
calculation; it does not mean that every future exact model must call the full
evaluator.

## Required constraint table

| Constraint | Semantic owner / current source | Stage and use | Structural | Linear/discrete | Aux vars | Needs evaluator | Prototype disposition |
| ---------- | ----------------------------- | ------------- | ---------: | --------------: | -------: | --------------: | --------------------- |
| Slot occupancy | `gd_model::items::{SLOTS, item_fills_slot}`; `BuildValidator::validate_gear` | structural completion; game legality | Yes | Exact discrete | No | No | Include every required slot from the fixed skeleton. The validator checks supplied slots but does not require a complete slot map, so completion must be explicit in the prototype. |
| Player-item eligibility | `ItemDb::is_player_usable`; `items::not_player_usable_paths`; `BuildValidator` | game legality | Yes | Exact discrete | No | No | Include as a hard candidate filter. This is eligibility, not ownership of a user's inventory. |
| Weapon/offhand compatibility | `items::item_fills_slot`; `items::loadout_legal` | game legality | Yes | Exact discrete | Yes | No | Include. Set-piece counts and weapon grants are auxiliary state. Preserve the known gap around the completeness of dual-wield grants. |
| Mastery selection | `BuildValidator::validate_classes`; `MasteryPolicy::Fixed` | structural completion and policy | Yes | Exact discrete | No | No | Keep classes fixed to the case skeleton. Do not use the kernel to select a global class pair in Layer 1. |
| Skill point budget | `BuildValidator::validate_skills`; `charsheet::skill_points_total` | structural completion; hard legality | Yes | Linear integer | No | No | Fixed skeleton skills satisfy the first prototype. Reserve a budget variable for Layer 4. |
| Skill prerequisites | `Skill::links` in `gd_model::skills`; only part of this graph is consumed by `BuildValidator` | game legality | Yes | Exact discrete with auxiliary graph state | Yes | No | Audit gap. The current validator enforces known skill, class, hard cap, and mastery requirement, but not the complete skill graph. Do not claim solver/validator parity for free skill construction yet. |
| Mastery-bar requirements | `Skill::mastery_req`; `BuildValidator::validate_skills`; `SkillAllocator` | structural completion; game legality | Yes | Exact linear/discrete | No | No | Include as a cheap prerequisite when Layer 4 is attempted. Keep distinct from the missing graph prerequisites. |
| Attribute point budget | `BuildValidator::validate_attributes`; `charsheet::attribute_points_total` | structural completion; hard legality | Yes | Linear integer | No | No | Fix the attribute allocation from the skeleton in the first prototype; retain the budget for Layer 3. |
| Item attribute requirements | `Item::reqs`; character folding in `gd_evaluator::build` | game legality; hard floor | Yes | Exact with auxiliary derived attributes | Yes | No* | Source values are explicit, but the central validator does not enforce level/physique/cunning/spirit requirements. With fixed attributes, a prototype can perform a conservative direct check; it must report this as an authoritative-validator gap rather than silently treating it as parity. |
| Component eligibility | `Item::augment_slots`; `items::addon_matches_item`; `BuildValidator::validate_addons` | game legality | Yes | Exact discrete | No | No | Include in the first gear model. Translate only the existing applicability predicates. |
| Augment eligibility | `Item::augment_slots`; `items::addon_matches_item`; `BuildValidator::validate_addons` | game legality | Yes | Exact discrete | No | No | Include in the first gear model, including base subtype and level checks where the source exposes them. |
| Ownership | `SearchConfig::item_pool`, `BuildPolicy` gear locks, `ItemDb::is_player_usable` | policy / candidate domain | Yes | Exact discrete | No | No | Apply an explicit owned-item set when a fixture supplies one. Do not infer user ownership from player usability; ownership identity is not currently a complete model. |
| Frozen BuildPolicy domains | `CompiledBuildPolicy::validate`; `validate_with_button_counts`; baseline/change-budget code | BuildPolicy gate | Yes | Exact discrete and linear counts | Yes | Sometimes | Include only if the prototype fixture has a compiled policy. Most policy domains are cheap; added-button distance can require evaluator-derived grants. Keep policy violations separate from game deficits. |
| Resistance floors | `BuildConstraints::evaluate_sheet`; `Difficulty::resistance_adjustment`; `charsheet::CONSTRAINT_RESISTS` | hard user floor | No (derived from complete state) | Linear after folding; caps/overcap are auxiliary | Yes | Yes for authoritative folded totals | Include all nine tracked floors: fire, cold, lightning, poison, pierce, aether, chaos, vitality, and bleeding. Model additive source contributions conservatively, then send the ordinary Build through validation/evaluation. |
| DA floor | `BuildConstraints::evaluate_sheet`; `Sheet::da` | hard user floor | No | Linear after character-sheet folding | Yes | Yes | Defer from the smallest model. Add only after the resistance model has passed parity. |
| Life floor | `BuildConstraints::evaluate_sheet`; `Sheet::life` | hard user floor | No | Linear after character-sheet folding | Yes | Yes | Defer from Layer 1. It is explicit in the sheet but depends on more source classes than the resistance-only case. |
| Armor floor | `BuildConstraints::evaluate_sheet`; `Sheet::armor`; `items::armor_slot_weight` | hard user floor | No | Linear-ish after folding; slot weighting is explicit | Yes | Yes | Defer from Layer 1. Validate after folded sheet production; do not assume raw item armor is the final value. |
| Energy/sustain floors | `BuildConstraints::evaluate_sheet`; rotation energy and burst/recovery fields | hard user floor | No | Nonlinear but cheap for a fixed rotation; auxiliary pool/deficit state | Yes | Yes | Defer. Sustained cost, reserved energy, burst, and recovery are rotation/evaluator outputs, not base-gear constraints. |
| Button/movement limits | `skills::count_button_metrics`; evaluator grants; `BuildConstraints` button/APM fields | hard user floor or policy budget | No | Exact discrete for a fully resolved build; auxiliary grant state | Yes | Yes for item/set grants and APM | Defer. Do not use native skill counts as a substitute for item/set granted buttons. |
| Devotion affinity | `DevotionRules::violations`; `DevotionDb::affinity`; `BuildValidator::validate_devotions` | game legality | Yes | Exact discrete with affinity-pool auxiliaries | Yes | No for complete constellations | Keep devotions fixed in the first prototype. There is an exact-star asymmetry: complete constellations run affinity checks, while exact selected stars do not. This is a validator/model gap to preserve and report. |
| Set thresholds | `ItemDb::sets`; `SetRecord`; `Evaluator::set_piece_counts` and `fold_sets` | structural gear coupling; game/evaluator effects | Yes | Exact discrete with piece-count auxiliaries | Yes | No for threshold identity; yes for resulting stats | Include exact piece-count tiers in the first gear model. Do not flatten tiers into cumulative bonuses: the evaluator selects the active tier. |
| +skill interactions | `Item::skill_bonuses`, `SetRecord::skill_bonuses`, `gearbonus`, evaluator skill folding | quality and conditional legality inputs | No | Nonlinear/conditional but cheap once resolved | Yes | Yes for authoritative effective levels | Do not include in the first feasibility objective. Preserve source metadata and let the ordinary evaluator resolve it after a feasible Build exists. |
| Damage conversion | `Item::conversions`, `Skill::conversions`, `SetRecord::conversions`; evaluator damage pipeline | quality only | No | Nonlinear/ordered arithmetic | Yes | Yes | Explicitly out of the constraint-kernel prototype. Do not encode DPS or conversion quality as a feasibility objective. |
| Practical DPS | `gd_rotation`, `gd_evaluator::ensemble`, practical execution profile | quality only | No | Black-box evaluator dependent | Yes | Yes | Out of scope. Confirm only that a solver-produced Build can cross the ordinary evaluator boundary if needed. |
| Survival metrics | `gd_survival`; `SearchEngine::survival_constraint_report` | quality or hard survival floor | No | Black-box scenario dependent | Yes | Yes | Out of scope for E2. Keep ALNS and survival adequacy unproven until feasibility is cheap. |

\* “No” for item requirements means no full evaluator call is mathematically
required once all derived attributes are fixed. It is marked with an asterisk
because the current central validator does not yet enforce the rule; the
prototype must not turn that omission into a claim of authoritative parity.

## Explicit gaps and their effect on a solver study

The following gaps are material. They are not reasons to weaken the validator
or to duplicate a large part of game semantics in an experimental model.

* **Incomplete slot requirement:** `BuildValidator` validates entries present
  in `Build.gear.items`, but a partial build can omit a slot. A solver model
  may require all slots for its selected domain; conversion back to `Build`
  must make completeness explicit.
* **Item requirements outside the central validator:** `Item::reqs` contains
  level, physique, cunning, and spirit requirements, while the validator's
  documented structural checks do not enforce them. This is an acceptance
  mismatch to record and, if needed, fix narrowly before claiming full
  legality parity.
* **Skill graph prerequisites:** `Skill::links` is parsed, but validation
  currently relies on mastery requirements and does not establish every graph
  edge. Layer 4 must begin with the known cheap rules and measure the missing
  edges before expanding.
* **Exact-star devotion asymmetry:** complete-constellation layouts use the
  shared affinity rule; exact selected stars are checked for identity, cost,
  and duplicates but do not run the constellation affinity rule. Treat these
  as different representations, not interchangeable solver rows.
* **Ownership identity:** player-usability excludes internal actor equipment;
  it does not prove that an item is owned by the user. An owned-item pool or
  policy must be an explicit input.
* **Dual-wield grants:** weapon family, two-hand state, per-item grants, and
  set-tier grants interact. `loadout_legal` covers the modeled rules, but the
  model is still data-sensitive and must be tested with mixed-tier and grant
  fixtures.
* **Set tier semantics:** the evaluator chooses the bonus at the active piece
  count and replaces lower tiers. A kernel may use piece-count auxiliaries,
  but it must not sum all tiers or present set bonuses as independent items.
* **+skill effects:** base items, affixes, addons, and set tiers can change
  effective levels and granted skills. These are evaluator inputs, not a
  reason to optimize practical damage in the feasibility model.
* **Evaluator-dependent floors:** resistance, DA, life, armor, and energy
  floors are reported by `BuildConstraints` from folded sheet/rotation values.
  Their source contributions can be modeled only with explicit assumptions;
  the evaluator remains authoritative until solver/validator parity is shown.

## Smallest first prototype recommendation

Use a fixed complete skeleton for classes, hard skills, devotions, and
attributes. Let the prototype choose base gear, exact set piece tiers,
components, and augments, subject to:

1. slot and player-item legality;
2. modeled weapon/offhand compatibility;
3. explicit component and augment applicability;
4. exact set piece-count state; and
5. the nine resistance floors in `charsheet::CONSTRAINT_RESISTS` after the
   configured difficulty adjustment.

Affixes are conditional Layer 2. They are not part of the smallest model
unless the base/addon model leaves a reproducible, documented failure that
affixes can resolve. The first M24-C failures do not prove that base-only gear
is sufficient: they prove that resistance deficits can require sources across
gear and addons, while set and grant interactions can change legality. Base
only is therefore a useful controlled probe, not an accepted feasibility
architecture.

For each solver assignment, translate directly to the ordinary complete
`Build` boundary and record:

```text
BuildValidator -> CompiledBuildPolicy -> hard-constraint report
```

The kernel may use private partial or infeasible states. The evaluator and
archive must continue to consume canonical complete `Build` values.

## Out of scope

This audit does not encode or optimize practical DPS, rotation scheduling,
proc renewal, crit or resistance-reduction nonlinearities, full conversion
behavior, target-ensemble quality, survival objectives, or Pareto archive
objectives. It does not reopen constructive-greedy tuning, add beam fallback,
promote corpus seeding, or test ALNS global adequacy.

## E1 STOP result

E1 is complete as an evidence-only audit. The explicit-kernel boundary is
credible for a narrow gear/defensive study, but the audit does not authorize
production `ConstraintKernel` integration. Proceed to a disposable E2
prototype only within the bounded scope above. After E2, stop and return the
architecture decision to the owner; do not automatically begin production
integration.
