//! Allowed changes and search configuration for Grim Dawn improvement.

use super::{ProductImproveRequest, ProductObjective};
use crate::LoadedModel;
use anyhow::{Result, bail};
use gd_model::build_policy::{
    self, MutablePart, OnlySelection, PolicyCompile, SlotBaseState, SlotPartState, Subsystem,
    UserPolicy,
};
use gd_model::build_spec::{Build, CandidateBuild};
use gd_model::damage::TargetProfile;
use gd_model::items::Slot;
use gd_search::alns::SearchMode;
use gd_search::archive::{ArchiveConfig, FrontierSchema};
use gd_search::search::{SearchConfig, SearchSource};
use std::collections::BTreeMap;

pub(super) fn compile_product_policy(
    inline: &UserPolicy,
    only: Option<&str>,
    baseline: &Build,
    model: &LoadedModel,
) -> Result<gd_model::build_policy::CompiledBuildPolicy> {
    let user = if let Some(raw) = only {
        let selection = build_policy::parse_only_selectors(raw).map_err(anyhow::Error::msg)?;
        compose_selector_policy(inline, &selection, baseline)?
    } else {
        inline.clone()
    };
    // Policy compilation indexes mastery ranks by configured class position.
    let policy_trees = baseline
        .classes
        .iter()
        .filter_map(|class| model.trees.iter().find(|tree| tree.id == *class))
        .cloned()
        .collect::<Vec<_>>();
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: Some(baseline),
            trees: &policy_trees,
            items: &model.items,
            devotions: &model.devotions,
        },
    )
    .map_err(|error| anyhow::Error::msg(error.to_string()))
}

fn canonical_slot_policies(
    inline: &UserPolicy,
) -> Result<BTreeMap<String, gd_model::build_policy::SlotGearPolicy>> {
    let mut slots = BTreeMap::new();
    for (name, policy) in &inline.gear.slots {
        let slot = gd_model::items::SLOTS
            .iter()
            .find(|slot| slot.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow::anyhow!("unknown policy gear slot {name:?}"))?;
        // The compiler's base map can overwrite duplicate aliases. Reject
        // differing DTOs here rather than discard either restriction.
        if let Some(previous) = slots.insert(slot.name().to_string(), policy.clone())
            && previous != *policy
        {
            bail!("conflicting policy aliases for slot {}", slot.name());
        }
    }
    Ok(slots)
}

fn restrict_slot_policy(
    target: &mut gd_model::build_policy::SlotGearPolicy,
    requested: &gd_model::build_policy::SlotGearPolicy,
    slot: gd_model::items::Slot,
) {
    // Materialize preset affix restrictions before replacing its base state.
    // In particular, an explicit Frozen must not erase a preset affix freeze.
    if matches!(
        target.base,
        SlotBaseState::BaseAndAffixesFrozen | SlotBaseState::BaseAndOrdinaryAffixesFrozen
    ) {
        target.prefix = SlotPartState::Frozen;
        target.suffix = SlotPartState::Frozen;
        if target.base == SlotBaseState::BaseAndAffixesFrozen {
            target.ascended = SlotPartState::Frozen;
        }
        if slot == gd_model::items::Slot::Relic {
            target.relic_bonus = SlotPartState::Frozen;
        }
    }
    if requested.base != SlotBaseState::Free {
        target.base = requested.base;
    }
    for (target, requested) in [
        (&mut target.prefix, requested.prefix),
        (&mut target.suffix, requested.suffix),
        (&mut target.ascended, requested.ascended),
        (&mut target.relic_bonus, requested.relic_bonus),
    ] {
        if requested == SlotPartState::Frozen {
            *target = SlotPartState::Frozen;
        }
    }
    target.required = requested.required.clone();
}

pub(super) fn compose_selector_policy(
    inline: &UserPolicy,
    selection: &OnlySelection,
    baseline: &Build,
) -> Result<UserPolicy> {
    let slots = canonical_slot_policies(inline)?;
    if selection.parts.is_empty() {
        let mut p = build_policy::subsystem_preset(&selection.subsystems, baseline);
        if selection.subsystems.contains(&Subsystem::Skills) {
            p.skills = inline.skills.clone();
        }
        if selection.subsystems.contains(&Subsystem::Devotions) {
            p.devotions = inline.devotions.clone();
        }
        if selection.subsystems.contains(&Subsystem::Attributes) {
            p.attributes = inline.attributes;
        }
        if selection.subsystems.contains(&Subsystem::Components) {
            p.components = inline.components.clone();
        }
        if selection.subsystems.contains(&Subsystem::Augments) {
            p.augments = inline.augments.clone();
        }
        for slot in gd_model::items::SLOTS {
            if let Some(requested) = slots.get(slot.name()) {
                let target = p.gear.slots.entry(slot.name().to_string()).or_default();
                restrict_slot_policy(target, requested, *slot);
            }
        }
        p.gear.legacy_locks = inline.gear.legacy_locks.clone();
        p.change_budgets = inline.change_budgets.clone();
        return Ok(p);
    }
    let mut p = build_policy::subsystem_preset(&selection.subsystems, baseline);
    p.change_budgets = inline.change_budgets.clone();
    if selection.has_global_part(MutablePart::Skills) {
        p.skills = inline.skills.clone();
    }
    if selection.has_global_part(MutablePart::Devotions) {
        p.devotions = inline.devotions.clone();
    }
    if selection.has_global_part(MutablePart::Attributes) {
        p.attributes = inline.attributes;
    }
    if selection.subsystems.contains(&Subsystem::Components) {
        p.components = inline.components.clone();
    }
    if selection.subsystems.contains(&Subsystem::Augments) {
        p.augments = inline.augments.clone();
    }
    for slot in gd_model::items::SLOTS {
        let mut target = gd_model::build_policy::SlotGearPolicy {
            // An omitted base layer is not an explicit whole-slot lock.
            // Other omitted layers are frozen independently below.
            base: SlotBaseState::BaseFrozen,
            prefix: SlotPartState::Frozen,
            suffix: SlotPartState::Frozen,
            ascended: SlotPartState::Frozen,
            relic_bonus: SlotPartState::Frozen,
            required: None,
        };
        for (part, selected) in [
            (
                MutablePart::Base,
                selection.has_global_part(MutablePart::Base)
                    || selection.has_part(MutablePart::Base, Some(*slot)),
            ),
            (
                MutablePart::Prefix,
                selection.has_global_part(MutablePart::Prefix)
                    || selection.has_part(MutablePart::Prefix, Some(*slot)),
            ),
            (
                MutablePart::Suffix,
                selection.has_global_part(MutablePart::Suffix)
                    || selection.has_part(MutablePart::Suffix, Some(*slot)),
            ),
            (
                MutablePart::Ascended,
                selection.has_global_part(MutablePart::Ascended)
                    || selection.has_part(MutablePart::Ascended, Some(*slot)),
            ),
            (
                MutablePart::RelicBonus,
                selection.has_global_part(MutablePart::RelicBonus)
                    || selection.has_part(MutablePart::RelicBonus, Some(*slot)),
            ),
        ] {
            if selected {
                match part {
                    MutablePart::Base => target.base = SlotBaseState::Free,
                    MutablePart::Prefix => target.prefix = SlotPartState::Free,
                    MutablePart::Suffix => target.suffix = SlotPartState::Free,
                    MutablePart::Ascended => target.ascended = SlotPartState::Free,
                    MutablePart::RelicBonus => target.relic_bonus = SlotPartState::Free,
                    _ => {}
                }
            }
        }
        if let Some(requested) = slots.get(slot.name()) {
            restrict_slot_policy(&mut target, requested, *slot);
        }
        p.gear.slots.insert(slot.name().to_string(), target);
    }
    for slot in gd_model::items::SLOTS {
        let whole_slot_frozen = slots
            .get(slot.name())
            .is_some_and(|requested| requested.base == SlotBaseState::Frozen);
        if whole_slot_frozen
            || !(selection.has_global_part(MutablePart::Components)
                || selection.has_part(MutablePart::Components, Some(*slot)))
        {
            p.components.frozen.push(slot.name().to_string());
        }
        if whole_slot_frozen
            || !(selection.has_global_part(MutablePart::Augments)
                || selection.has_part(MutablePart::Augments, Some(*slot)))
        {
            p.augments.frozen.push(slot.name().to_string());
        }
    }
    p.gear.legacy_locks = inline.gear.legacy_locks.clone();
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn product_config(
    request: &ProductImproveRequest,
    survival: &gd_survival::SurvivalConfig,
    main_skill: &str,
    rotation: Option<gd_rotation::RotationConfig>,
    execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    schema: FrontierSchema,
    policy: gd_model::build_policy::CompiledBuildPolicy,
    candidate: Option<CandidateBuild>,
    source: SearchSource,
    target: TargetProfile,
    objective: ProductObjective,
) -> Result<SearchConfig> {
    let objective = match objective {
        ProductObjective::Dps => gd_search::search::Objective::Dps,
        ProductObjective::Projection => {
            gd_search::search::Objective::Diverse(gd_search::search::DiverseScalar {
                weights: [0.0; 8],
                epsilons: ArchiveConfig::default().epsilons,
                reference: gd_search::diverse::default_reference(),
                survival_floor: None,
                clear_floor: None,
                max_buttons: None,
                max_apm: None,
                max_farm: None,
                survival_config: Some(survival.clone()),
            })
        }
    };
    let complete = gd_model::items::SLOTS
        .iter()
        .all(|slot| *slot == Slot::OffHand || request.build.gear.items.contains_key(slot));
    let item_pool = match &source {
        SearchSource::Owned { items, .. } => {
            Some(items.iter().map(|item| item.base_record.clone()).collect())
        }
        SearchSource::Hypothetical => None,
    };
    Ok(SearchConfig {
        point_budgets: request.build.point_budgets,
        classes: request.build.classes,
        main_skill: Some(main_skill.to_string()),
        budget_evals: request.budget_evals,
        objective,
        baseline: Default::default(),
        constraints: gd_evaluator::quality::BuildConstraints {
            difficulty: survival.difficulty,
            ..Default::default()
        },
        level: request.build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: request.timeout,
        top_n: request.top_n,
        seed: request.seed,
        roll_mode: request.roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation,
        execution_profiles,
        execution_aggregation,
        execution_primary_target: request.context.execution_primary_target.clone(),
        execution_primary: request.context.execution_primary.clone(),
        execution_floor: request.context.execution_floor,
        search_mode: SearchMode::Alns,
        kernel_repair: complete.then_some(gd_search::alns::KernelRepairConfig {
            joint_actions: true,
            joint_selector: Some(gd_search::alns::JointActionSelector::Uniform),
            ..Default::default()
        }),
        archive: None,
        frontier_schema: Some(schema),
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: Some(request.build.clone()),
        initial_candidate: candidate,
        preserve_initial_build: true,
        init_budget_seconds: Some((request.timeout.as_secs_f64() * 0.2).min(60.0)),
        locked_items: Vec::new(),
        item_pool,
        search_source: source,
        policy: Some(policy),
        improve_subsystems: request.improve_subsystems.clone(),
        optimize_replacements_only: false,
    })
}
