use super::policy::compose_selector_policy;
use super::*;
use crate::LoadedModel;
use gd_model::build_policy::{
    self, MutablePart, SlotBaseState, SlotPartState, Subsystem, UserPolicy,
};
use gd_model::build_spec::{Build, CandidateProvenance};
use gd_model::inventory::InventorySnapshot;
use gd_model::items::Slot;

#[test]
fn portfolio_budget_counts_candidate_evaluations_separately() {
    let chain = gd_search::diverse::ChainOutcome {
        name: "synthetic".into(),
        evals: 11_702,
        candidate_evals: 128,
        work: gd_evaluator::cache::WorkSnapshot {
            full_evaluator_requests: 174,
            ..Default::default()
        },
        iterations: 0,
        accepted: 0,
        initializations_started: 0,
        initializations_completed: 0,
        infeasible_initializations: 0,
        candidates_generated: 0,
        infeasible_candidates: 0,
        projection_skips: 0,
        initialization_runtime: Default::default(),
        search_runtime: Default::default(),
        inserts: 0,
        bias_events: 0,
        reseeds: 0,
        best_fitness: f32::NEG_INFINITY,
        report_alns: None,
    };

    assert_eq!(portfolio_candidate_evals(&[chain.clone()]), 128);
    assert_eq!(chain.work.full_evaluator_requests, 174);
    assert_eq!(
        chain.evals, 11_702,
        "outcome work remains distinct from candidate and evaluator counts"
    );
}

#[test]
fn product_returns_completed_result_when_atomic_search_overshoots_target() {
    let app = tiny_application();
    let mut request = tiny_request();
    request.budget_evals = Some(5);
    let result = app.improve_product(request).expect("soft candidate target");
    assert!(result.completed().is_some());
    assert!(result.work.search_evals > 5);
    let product = result.file().unwrap().product.as_ref().unwrap();
    assert_eq!(product["search_budget_evals"], 5);
    assert_eq!(
        product["budget_overrun_evals"].as_u64(),
        Some(result.work.search_evals - 5)
    );
}

fn tiny_application() -> Application {
    use gd_data::record::{Field, FieldValue, Record};
    use gd_model::devotions::DevotionDb;
    use gd_model::items::{Classification, Item, Slot};
    use gd_model::skills::ClassTree;

    let store = gd_model::store::Store {
        records: std::collections::HashMap::new(),
        tags: std::collections::HashMap::new(),
        anim_durations: std::collections::HashMap::new(),
        duplicate_paths: 0,
        parse_errors: 0,
        provenance: Default::default(),
    };
    let mut vocab = gd_model::vocab::StatVocab::new();
    let record = Record {
        path: "records/skills/test/main.dbr".into(),
        type_name: "Skill_AttackSpell".into(),
        fields: vec![
            Field {
                name: "skillMaxLevel".into(),
                values: vec![FieldValue::Float(16.0)],
            },
            Field {
                name: "skillUltimateLevel".into(),
                values: vec![FieldValue::Float(20.0)],
            },
            Field {
                name: "offensivePhysicalMin".into(),
                values: vec![FieldValue::Float(1_000.0)],
            },
            Field {
                name: "offensivePhysicalMax".into(),
                values: vec![FieldValue::Float(2_000.0)],
            },
        ],
    };
    let skill = gd_model::skills::parse_skill(&record, &store, &mut vocab);
    let trees = vec![
        ClassTree {
            id: 1,
            name: "Tiny One".into(),
            mastery: skill.clone(),
            skills: vec![skill.clone()],
        },
        ClassTree {
            id: 2,
            name: "Tiny Two".into(),
            mastery: skill,
            skills: Vec::new(),
        },
    ];
    let resist_stats = gd_model::charsheet::CONSTRAINT_RESISTS
        .into_iter()
        .map(|ty| {
            (
                vocab.intern(&format!("defensive{}", gd_model::damage::field_name(ty))),
                300.0,
            )
        })
        .collect();
    let item = Item {
        id: 0,
        path: "records/items/gearhead/tiny_head.dbr".into(),
        type_name: "ArmorProtective_Head".into(),
        name: "Tiny Head".into(),
        slot: Slot::Head,
        level: 1,
        attribute_scale: 0.0,
        classification: Classification::Common,
        stats: resist_stats,
        skill_bonuses: Vec::new(),
        mastery_bonuses: Vec::new(),
        skill_modifiers: Vec::new(),
        pet_bonus: Vec::new(),
        conversions: Vec::new(),
        pierce_ratio: 0.0,
        augment_slots: Vec::new(),
        links: Vec::new(),
        granted_skills: Vec::new(),
        base_attack_speed: 0.0,
        attack_speed_tag: None,
        jitter: 0.0,
        reqs: [0; 4],
        set: None,
        armor: 0.0,
        block: 0.0,
        block_chance: 0.0,
        block_recovery_seconds: 0.0,
        dual_wield_melee: false,
        dual_wield_ranged: false,
        two_hand: false,
    };
    let mut better = item.clone();
    better.id = 1;
    better.path = "records/items/gearhead/tiny_head_better.dbr".into();
    better.name = "Tiny Better Head".into();
    better
        .stats
        .push((vocab.intern("offensivePhysicalMin"), 10_000.0));
    better
        .stats
        .push((vocab.intern("offensivePhysicalMax"), 10_000.0));
    let mut items = gd_model::items::ItemDb::default();
    for (id, item) in [item, better].into_iter().enumerate() {
        items.by_path.insert(item.path.clone(), id as u32);
        items.by_slot[gd_model::items::slot_index(item.slot)].push(id as u32);
        items.items.push(item);
    }
    Application::new(LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions: DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        },
    })
}

fn tiny_request() -> ProductImproveRequest {
    let mut build = Build::default();
    build.level = 100;
    build.classes = [1, 2];
    build.main_skill = Some("records/skills/test/main.dbr".into());
    build
        .skills
        .points
        .insert("records/skills/test/main.dbr".into(), 1);
    build
        .gear
        .items
        .insert(Slot::Head, "records/items/gearhead/tiny_head.dbr".into());
    ProductImproveRequest {
        build,
        improve_subsystems: Some(vec![Subsystem::Gear]),
        budget_evals: Some(50),
        timeout: std::time::Duration::from_secs(1),
        top_n: 1,
        ..Default::default()
    }
}

fn selector_fixture() -> (Application, Build) {
    let mut app = tiny_application();
    // Keep mastery and ordinary skill paths distinct so validation can
    // detect a changed hard skill rank independently of mastery bars.
    for tree in &mut Arc::get_mut(&mut app.model).unwrap().trees {
        tree.mastery.path = format!("records/skills/test/mastery_{}.dbr", tree.id);
    }
    let mut baseline = tiny_request().build;
    baseline
        .skills
        .points
        .insert("records/skills/test/main.dbr".into(), 1);
    (app, baseline)
}

fn assert_policy_accepts(
    app: &Application,
    policy: &gd_model::build_policy::CompiledBuildPolicy,
    build: &Build,
    expected: bool,
    context: &str,
) {
    let report = policy.validate(
        build,
        &app.model.items,
        &app.model.trees,
        &app.model.devotions.constellations,
    );
    assert_eq!(
        report.violations.is_empty(),
        expected,
        "{context}: {report:?}"
    );
}

fn mutate_layer(build: &mut Build, part: MutablePart, slot: Slot) {
    let record = "records/test/changed.dbr".to_string();
    match part {
        MutablePart::Base => {
            build.gear.items.insert(slot, record);
        }
        MutablePart::Prefix => {
            build.gear.prefix.insert(slot, record);
        }
        MutablePart::Suffix => {
            build.gear.suffix.insert(slot, record);
        }
        MutablePart::Ascended => {
            build.gear.ascended.insert(slot, record);
        }
        MutablePart::Components => {
            build.gear.component.insert(slot, record);
        }
        MutablePart::Augments => {
            build.gear.augment.insert(slot, record);
        }
        MutablePart::RelicBonus => build.gear.relic_bonus = Some(record),
        _ => unreachable!(),
    }
}

const EQUIPMENT_PARTS: [MutablePart; 7] = [
    MutablePart::Base,
    MutablePart::Prefix,
    MutablePart::Suffix,
    MutablePart::Ascended,
    MutablePart::Components,
    MutablePart::Augments,
    MutablePart::RelicBonus,
];

#[test]
fn selector_policy_compiled_layers_are_independent() {
    let (app, baseline) = selector_fixture();
    for selected in EQUIPMENT_PARTS {
        let selected_slot = if selected == MutablePart::RelicBonus {
            Slot::Relic
        } else {
            Slot::Head
        };
        let selector = format!("{}:{}", selected.name(), selected_slot.name());
        let policy = compile_product_policy(
            &UserPolicy::default(),
            Some(&selector),
            &baseline,
            &app.model,
        )
        .unwrap();
        assert_policy_accepts(&app, &policy, &baseline, true, &selector);
        for slot in [Slot::Head, Slot::Chest, Slot::Relic] {
            for part in EQUIPMENT_PARTS {
                if part == MutablePart::RelicBonus && slot != Slot::Relic {
                    continue;
                }
                let mut candidate = baseline.clone();
                mutate_layer(&mut candidate, part, slot);
                assert_policy_accepts(
                    &app,
                    &policy,
                    &candidate,
                    part == selected && slot == selected_slot,
                    &format!("{selector}: change {part:?} in {slot:?}"),
                );
            }
        }
    }
}

#[test]
fn selector_policy_compiled_omitted_domains_reject_mutation() {
    let (app, baseline) = selector_fixture();
    for selector in ["base:Head", "component:Head", "base:Head,augment:Chest"] {
        let policy = compile_product_policy(
            &UserPolicy::default(),
            Some(selector),
            &baseline,
            &app.model,
        )
        .unwrap();
        for domain in ["skills", "devotions", "attributes", "masteries", "rotation"] {
            let mut candidate = baseline.clone();
            match domain {
                "skills" => {
                    candidate
                        .skills
                        .points
                        .insert("records/skills/test/main.dbr".into(), 2);
                }
                "devotions" => candidate
                    .devotions
                    .stars
                    .push("records/test/star.dbr".into()),
                "attributes" => candidate.attributes[0] += 1,
                "masteries" => candidate.classes = [1, 3],
                "rotation" => candidate.main_skill = None,
                _ => unreachable!(),
            }
            let report = policy.validate(
                &candidate,
                &app.model.items,
                &app.model.trees,
                &app.model.devotions.constellations,
            );
            assert!(
                report.violations.iter().any(|v| v.domain == domain),
                "{selector}: {domain} was not frozen: {report:?}"
            );
        }
    }
}

#[test]
fn selector_policy_compiled_addons_and_mixed_scopes() {
    let (app, baseline) = selector_fixture();
    for selector in [
        "components,augments",
        "base:Head,component:Head,augment:Chest",
    ] {
        let policy = compile_product_policy(
            &UserPolicy::default(),
            Some(selector),
            &baseline,
            &app.model,
        )
        .unwrap();
        for slot in gd_model::items::SLOTS {
            for part in EQUIPMENT_PARTS {
                if part == MutablePart::RelicBonus && *slot != Slot::Relic {
                    continue;
                }
                let allowed = if selector == "components,augments" {
                    matches!(part, MutablePart::Components | MutablePart::Augments)
                } else {
                    (*slot == Slot::Head
                        && matches!(part, MutablePart::Base | MutablePart::Components))
                        || (*slot == Slot::Chest && part == MutablePart::Augments)
                };
                let mut candidate = baseline.clone();
                mutate_layer(&mut candidate, part, *slot);
                assert_policy_accepts(
                    &app,
                    &policy,
                    &candidate,
                    allowed,
                    &format!("{selector}: {part:?}:{slot:?}"),
                );
            }
        }
    }
}

#[test]
fn selector_policy_compiled_stricter_locks_survive() {
    let (app, baseline) = selector_fixture();
    let mut inline = UserPolicy::default();
    for slot in [Slot::Head, Slot::Relic] {
        inline.gear.slots.insert(
            slot.name().into(),
            gd_model::build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
    }
    for selector in [
        "component:Head",
        "augment:Head",
        "base:Head,component:Head",
        "relic-bonus:Relic",
    ] {
        let policy =
            compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
        for (part, slot) in [
            (MutablePart::Base, Slot::Head),
            (MutablePart::Components, Slot::Head),
            (MutablePart::Augments, Slot::Head),
            (MutablePart::RelicBonus, Slot::Relic),
        ] {
            let mut candidate = baseline.clone();
            mutate_layer(&mut candidate, part, slot);
            assert_policy_accepts(&app, &policy, &candidate, false, selector);
        }
    }
    let mut inline = UserPolicy::default();
    inline.components.frozen.push("Head".into());
    inline.augments.frozen.push("Chest".into());
    inline.skills.frozen_to_baseline = true;
    inline.devotions.frozen_to_baseline = true;
    inline.attributes = build_policy::AttributePolicy::FrozenToBaseline;
    inline.change_budgets.max_gear_base_changes = Some(0);
    let selector = "component:Head,augment:Chest,skills,devotions,attributes";
    let policy = compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
    let frozen = compile_product_policy(
        &UserPolicy::default(),
        Some("base:Head"),
        &baseline,
        &app.model,
    )
    .unwrap();
    assert_eq!(policy.skills, frozen.skills);
    assert_eq!(policy.devotions, frozen.devotions);
    assert_eq!(policy.attributes, frozen.attributes);
    assert_eq!(policy.change_budgets, inline.change_budgets);
    for (part, slot) in [
        (MutablePart::Components, Slot::Head),
        (MutablePart::Augments, Slot::Chest),
    ] {
        let mut candidate = baseline.clone();
        mutate_layer(&mut candidate, part, slot);
        assert_policy_accepts(&app, &policy, &candidate, false, selector);
    }
}

#[test]
fn selector_policy_compiled_broad_and_expanded_addons_are_equivalent() {
    let (app, baseline) = selector_fixture();
    for broad in [
        "components",
        "augments",
        "components,augments",
        "ascended",
        "components,augments,ascended",
    ] {
        let expanded = broad
            .split(',')
            .flat_map(|part| {
                gd_model::items::SLOTS
                    .iter()
                    .map(move |slot| format!("{part}:{}", slot.name()))
            })
            .collect::<Vec<_>>()
            .join(",");
        let broad_policy =
            compile_product_policy(&UserPolicy::default(), Some(broad), &baseline, &app.model)
                .unwrap();
        let expanded_policy = compile_product_policy(
            &UserPolicy::default(),
            Some(&expanded),
            &baseline,
            &app.model,
        )
        .unwrap();
        assert_eq!(broad_policy, expanded_policy, "{broad}");
    }
}

#[test]
fn selector_policy_case_insensitive_whole_slot_locks() {
    let (app, baseline) = selector_fixture();
    for (name, slot, selectors) in [
        (
            "head",
            Slot::Head,
            vec!["component:Head", "augment:Head", "components", "augments"],
        ),
        ("hEaD", Slot::Head, vec!["component:Head", "augment:Head"]),
        ("rElIc", Slot::Relic, vec!["relic-bonus:Relic"]),
    ] {
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            name.into(),
            build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
        for selector in selectors {
            let policy =
                compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
            for part in [
                MutablePart::Components,
                MutablePart::Augments,
                MutablePart::RelicBonus,
            ] {
                if part == MutablePart::RelicBonus && slot != Slot::Relic {
                    continue;
                }
                let mut candidate = baseline.clone();
                mutate_layer(&mut candidate, part, slot);
                assert_policy_accepts(&app, &policy, &candidate, false, selector);
            }
        }
    }
}

#[test]
fn selector_policy_broad_preserves_canonical_whole_slot_lock() {
    let (app, baseline) = selector_fixture();
    let mut inline = UserPolicy::default();
    inline.gear.slots.insert(
        "Head".into(),
        build_policy::SlotGearPolicy {
            base: SlotBaseState::Frozen,
            ..Default::default()
        },
    );
    for selector in ["components", "augments"] {
        let policy =
            compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
        let mut candidate = baseline.clone();
        mutate_layer(
            &mut candidate,
            if selector == "components" {
                MutablePart::Components
            } else {
                MutablePart::Augments
            },
            Slot::Head,
        );
        assert_policy_accepts(&app, &policy, &candidate, false, selector);
    }
}

#[test]
fn selector_policy_reversed_classes_preserve_mastery_ranks() {
    let (app, mut baseline) = selector_fixture();
    baseline.classes = [2, 1];
    baseline.mastery = [12, 32];
    let policy = compile_product_policy(
        &UserPolicy::default(),
        Some("component:Head"),
        &baseline,
        &app.model,
    )
    .unwrap();
    assert_policy_accepts(&app, &policy, &baseline, true, "reversed classes");
    for i in 0..2 {
        let mut candidate = baseline.clone();
        candidate.mastery[i] += 1;
        assert_policy_accepts(&app, &policy, &candidate, false, "changed mastery");
    }
}

#[test]
fn selector_policy_slot_names_fail_closed_and_identical_aliases_coalesce() {
    let (app, baseline) = selector_fixture();
    for selector in ["components", "component:Head"] {
        let mut inline = UserPolicy::default();
        inline
            .gear
            .slots
            .insert("unknown".into(), Default::default());
        assert!(
            compile_product_policy(&inline, Some(selector), &baseline, &app.model)
                .unwrap_err()
                .to_string()
                .contains("unknown policy gear slot")
        );
        inline.gear.slots.clear();
        inline.gear.slots.insert(
            "Head".into(),
            build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
        inline.gear.slots.insert("head".into(), Default::default());
        assert!(
            compile_product_policy(&inline, Some(selector), &baseline, &app.model)
                .unwrap_err()
                .to_string()
                .contains("conflicting policy aliases")
        );
        inline
            .gear
            .slots
            .insert("head".into(), inline.gear.slots["Head"].clone());
        let policy =
            compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
        let mut candidate = baseline.clone();
        mutate_layer(&mut candidate, MutablePart::Components, Slot::Head);
        assert_policy_accepts(&app, &policy, &candidate, false, "identical aliases");
    }
}

#[test]
fn selector_policy_mixed_case_parts_and_required_item_survive() {
    let (app, baseline) = selector_fixture();
    for part in [
        MutablePart::Prefix,
        MutablePart::Suffix,
        MutablePart::Ascended,
        MutablePart::RelicBonus,
    ] {
        let slot = if part == MutablePart::RelicBonus {
            Slot::Relic
        } else {
            Slot::Head
        };
        let mut requested = build_policy::SlotGearPolicy::default();
        match part {
            MutablePart::Prefix => requested.prefix = SlotPartState::Frozen,
            MutablePart::Suffix => requested.suffix = SlotPartState::Frozen,
            MutablePart::Ascended => requested.ascended = SlotPartState::Frozen,
            MutablePart::RelicBonus => requested.relic_bonus = SlotPartState::Frozen,
            _ => unreachable!(),
        }
        let mut inline = UserPolicy::default();
        inline
            .gear
            .slots
            .insert(slot.name().to_ascii_lowercase(), requested);
        let selector = format!("{}:{}", part.name(), slot.name());
        let policy =
            compile_product_policy(&inline, Some(&selector), &baseline, &app.model).unwrap();
        let mut candidate = baseline.clone();
        mutate_layer(&mut candidate, part, slot);
        assert_policy_accepts(&app, &policy, &candidate, false, &selector);
    }
    let mut inline = UserPolicy::default();
    inline.gear.slots.insert(
        "hEaD".into(),
        build_policy::SlotGearPolicy {
            required: baseline.gear.items.get(&Slot::Head).cloned(),
            ..Default::default()
        },
    );
    for selector in ["base:Head", "gear"] {
        let policy =
            compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
        assert_policy_accepts(&app, &policy, &baseline, true, selector);
        let mut candidate = baseline.clone();
        mutate_layer(&mut candidate, MutablePart::Base, Slot::Head);
        assert_policy_accepts(&app, &policy, &candidate, false, selector);
    }
}

#[test]
fn selector_policy_restricted_broad_expansion_and_dto_round_trip() {
    let (app, baseline) = selector_fixture();
    for base in [
        SlotBaseState::Frozen,
        SlotBaseState::BaseFrozen,
        SlotBaseState::BaseAndOrdinaryAffixesFrozen,
    ] {
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            "hEaD".into(),
            build_policy::SlotGearPolicy {
                base,
                required: baseline.gear.items.get(&Slot::Head).cloned(),
                ..Default::default()
            },
        );
        inline.components.frozen.push("Chest".into());
        inline.augments.frozen.push("Feet".into());
        for broad in [
            "components",
            "augments",
            "components,augments",
            "ascended",
            "components,augments,ascended",
        ] {
            let expanded = broad
                .split(',')
                .flat_map(|part| {
                    gd_model::items::SLOTS
                        .iter()
                        .map(move |slot| format!("{part}:{}", slot.name()))
                })
                .collect::<Vec<_>>()
                .join(",");
            let expected =
                compile_product_policy(&inline, Some(broad), &baseline, &app.model).unwrap();
            let expanded_policy =
                compile_product_policy(&inline, Some(&expanded), &baseline, &app.model).unwrap();
            assert_eq!(expected, expanded_policy, "{broad}, {base:?}");
            let selection = build_policy::parse_only_selectors(broad).unwrap();
            let dto = compose_selector_policy(&inline, &selection, &baseline).unwrap();
            let decoded: UserPolicy =
                serde_json::from_str(&serde_json::to_string(&dto).unwrap()).unwrap();
            let round_trip = compile_product_policy(&decoded, None, &baseline, &app.model).unwrap();
            assert_eq!(expected, round_trip, "DTO round trip: {broad}");
            assert_policy_accepts(&app, &expected, &baseline, true, broad);
            for part in [MutablePart::Base, MutablePart::Prefix, MutablePart::Suffix] {
                let mut candidate = baseline.clone();
                mutate_layer(&mut candidate, part, Slot::Head);
                assert_policy_accepts(&app, &expected, &candidate, false, broad);
            }
        }
    }
}

#[test]
fn selector_policy_freezes_every_unselected_slot() {
    let selection = build_policy::parse_only_selectors("base:head").unwrap();
    let policy =
        compose_selector_policy(&UserPolicy::default(), &selection, &Build::default()).unwrap();
    assert_eq!(policy.gear.slots["Head"].base, SlotBaseState::Free);
    assert_eq!(policy.gear.slots["Chest"].base, SlotBaseState::BaseFrozen);
    assert!(policy.components.frozen.iter().any(|slot| slot == "Chest"));
}

#[test]
fn selector_policy_preserves_whole_slot_freeze_for_each_selected_layer() {
    let mut inline = UserPolicy::default();
    inline.gear.slots.insert(
        "Head".to_string(),
        gd_model::build_policy::SlotGearPolicy {
            base: SlotBaseState::Frozen,
            ..Default::default()
        },
    );

    for selector in ["base:Head", "component:Head", "ascended:Head"] {
        let selection = build_policy::parse_only_selectors(selector).unwrap();
        let policy = compose_selector_policy(&inline, &selection, &Build::default()).unwrap();
        let head = &policy.gear.slots["Head"];
        assert_eq!(head.base, SlotBaseState::Frozen, "selector {selector}");
        assert!(
            policy.components.frozen.iter().any(|slot| slot == "Head"),
            "selector {selector}"
        );
        assert!(
            policy.augments.frozen.iter().any(|slot| slot == "Head"),
            "selector {selector}"
        );
    }
}

#[test]
fn selector_policy_preserves_granular_layer_freezes() {
    let mut inline = UserPolicy::default();
    inline.gear.slots.insert(
        "Head".to_string(),
        gd_model::build_policy::SlotGearPolicy {
            prefix: SlotPartState::Frozen,
            ascended: SlotPartState::Frozen,
            ..Default::default()
        },
    );
    let selection =
        build_policy::parse_only_selectors("base:Head,prefix:Head,ascended:Head").unwrap();
    let policy = compose_selector_policy(&inline, &selection, &Build::default()).unwrap();
    let head = &policy.gear.slots["Head"];
    assert_eq!(head.base, SlotBaseState::Free);
    assert_eq!(head.prefix, SlotPartState::Frozen);
    assert_eq!(head.ascended, SlotPartState::Frozen);
    assert_eq!(head.suffix, SlotPartState::Frozen);
    assert_eq!(head.relic_bonus, SlotPartState::Frozen);
}

#[test]
fn completed_search_without_improvements_still_exports_its_verified_baseline() {
    let (app, baseline) = selector_fixture();
    let mut request = tiny_request();
    request.build = baseline.clone();
    request.only = Some("components".into());
    request.improve_subsystems = Some(vec![Subsystem::Components]);
    request.timeout = std::time::Duration::from_secs(10);
    let result = app
        .improve_product(request)
        .expect("completed components search");
    let completed = result.completed().expect("empty search completed");
    assert!(completed.alternatives.is_empty());
    assert!(completed.named_recommendations.is_empty());
    assert_eq!(result.baseline.build, baseline);
    assert_eq!(completed.front.baseline.build, baseline);
    let restored: gd_search::archive::ImprovementFile =
        serde_json::from_str(&serde_json::to_string(&completed.file).unwrap()).unwrap();
    assert_eq!(
        restored.baseline.hash,
        format!("{:016x}", completed.front.baseline.hash)
    );
    assert!(restored.improvements.is_empty());
}

#[test]
fn global_budget_split_preserves_every_evaluation() {
    let split = gd_search::diverse::allocate_chain_budget(101, 5);
    assert_eq!(split, vec![21, 20, 20, 20, 20]);
    assert_eq!(split.iter().sum::<u64>(), 101);
}

#[test]
fn candidate_provenance_round_trips_for_product_selection() {
    let candidate = CandidateBuild::new(Build::default());
    let encoded = serde_json::to_string(&candidate.provenance()).unwrap();
    let decoded: CandidateProvenance = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, candidate.provenance());
}

fn owned_envelope() -> String {
    use gd_model::inventory::{InventorySource, OwnedItemInstance};
    let mut snapshot = InventorySnapshot::default();
    snapshot.add_source("player.gdc", "resolved-save");
    for (index, path) in [
        "records/items/gearhead/tiny_head.dbr",
        "records/items/gearhead/tiny_head_better.dbr",
    ]
    .into_iter()
    .enumerate()
    {
        snapshot.items.push(OwnedItemInstance::from_save(
            &gd_model::save::SaveItem {
                base_name: path.into(),
                stack_size: 1,
                ..Default::default()
            },
            InventorySource::SaveInventory {
                save_sha256: "resolved-save".into(),
                bag: 0,
                index,
            },
        ));
    }
    serde_json::to_string(&snapshot.to_envelope()).unwrap()
}

#[test]
fn owned_worker_uses_one_snapshot_for_result_metadata_and_provenance() {
    let app = tiny_application();
    let raw = owned_envelope();
    let hash = gd_data::provenance::sha256_hex(raw.as_bytes());
    let mut request = tiny_request();
    request.timeout = std::time::Duration::from_secs(10);
    request.roll_mode = RollMode::Imported;
    request.owned = Some(OwnedSources {
        envelope_path: Some("inventory.json".into()),
        // The same input supplied twice still has only one byte read.
        gdia: Some("inventory.json".into()),
        ..Default::default()
    });
    let imported = serde_json::json!({
        "source_fingerprints": {"player.gdc": "stale-import"},
        "owned_sources": {"source_fingerprints": {"player.gdc": "stale-caller"}},
        "save_path": "historical/player.gdc",
    });
    request.source_metadata = Some(imported.clone());
    let mut reads = 0;
    let result = app
        .run_product_with_reader(
            request,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |path| {
                assert_eq!(path, std::path::Path::new("inventory.json"));
                reads += 1;
                // A second read would observe changed/invalid content.
                Ok(if reads == 1 {
                    raw.as_bytes().to_vec()
                } else {
                    b"changed".to_vec()
                })
            },
        )
        .unwrap();
    assert_eq!(reads, 1);
    assert!(result.completed().is_some());
    let fingerprints = &result.product_assumptions.source_fingerprints;
    assert_eq!(fingerprints["player.gdc"], "resolved-save");
    assert_eq!(fingerprints["gdia-export.json"], hash);
    assert_eq!(
        &result.baseline.provenance.source_fingerprints,
        fingerprints
    );
    for alternative in result.alternatives() {
        assert_eq!(
            &alternative.inspection.provenance.source_fingerprints,
            fingerprints
        );
    }
    let file = result.file().unwrap();
    let metadata = file.source.as_ref().unwrap();
    assert_eq!(metadata["character"], imported);
    assert_eq!(
        metadata["owned_sources"]["inventory_report"]["input_sources"],
        2
    );
    assert_eq!(metadata["owned_sources"]["inventory_report"]["items"], 2);
    assert_eq!(
        metadata["owned_sources"]["inventory_report"]["deduplicated"],
        2
    );
    assert_eq!(
        metadata["owned_sources"]["inventory_report"]["source_fingerprints"],
        fingerprints.len()
    );
    assert_eq!(
        metadata["owned_sources"]["source_fingerprints"],
        serde_json::to_value(fingerprints).unwrap()
    );
    assert_eq!(
        metadata["owned_sources"]["envelope"]["content_sha256"],
        hash
    );
    assert_eq!(file.product.as_ref().unwrap()["source"], *metadata);
    let decoded: gd_search::archive::ImprovementFile =
        serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    assert_eq!(decoded.source, file.source);
}

#[test]
fn owned_envelope_conflict_fails_before_any_io() {
    let app = tiny_application();
    let sources = OwnedSources {
        envelope: Some(owned_envelope()),
        envelope_path: Some("inventory.json".into()),
        ..Default::default()
    };
    let error = sources
        .resolve_with_reader(&app.model, &mut |_| {
            panic!("conflicting input must not read")
        })
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("both envelope JSON and envelope_path")
    );
    let serialized = serde_json::to_value(sources).unwrap();
    assert!(
        serialized.get("envelope_path").is_none(),
        "application-only path must not alter serialized source DTO"
    );
}

#[test]
fn owned_inline_envelope_has_no_file_reads_and_retains_fingerprint() {
    let app = tiny_application();
    let sources = OwnedSources {
        envelope: Some(owned_envelope()),
        ..Default::default()
    };
    let resolved = sources
        .resolve_with_reader(&app.model, &mut |_| panic!("inline input must not read"))
        .unwrap();
    assert_eq!(
        resolved.snapshot.source_fingerprints["player.gdc"],
        "resolved-save"
    );
    assert!(resolved.metadata["envelope"]["path"].is_null());
}

#[test]
fn owned_source_errors_fail_closed_with_source_context() {
    let app = tiny_application();
    for sources in [
        OwnedSources {
            envelope_path: Some("missing.json".into()),
            ..Default::default()
        },
        OwnedSources {
            player: Some("missing.gdc".into()),
            ..Default::default()
        },
        OwnedSources {
            transfers: vec!["missing.gst".into()],
            ..Default::default()
        },
        OwnedSources {
            gdia: Some("missing-gdia.json".into()),
            ..Default::default()
        },
    ] {
        let mut reads = 0;
        let error = sources
            .resolve_with_reader(&app.model, &mut |_| {
                reads += 1;
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            })
            .err()
            .unwrap();
        assert_eq!(reads, 1);
        assert!(error.to_string().contains("missing"));
        let mut reads = 0;
        assert!(
            sources
                .resolve_with_reader(&app.model, &mut |_| {
                    reads += 1;
                    Ok(b"invalid content".to_vec())
                })
                .is_err()
        );
        assert_eq!(reads, 1);
    }
}

#[test]
fn owned_save_is_read_once_and_metadata_hashes_parsed_bytes() {
    let app = tiny_application();
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/import/owner_60420b38.gdc"
    ));
    let sources = OwnedSources {
        player: Some("player.gdc".into()),
        ..Default::default()
    };
    let mut reads = 0;
    let resolved = sources
        .resolve_with_reader(&app.model, &mut |_| {
            reads += 1;
            assert_eq!(reads, 1);
            Ok(bytes.to_vec())
        })
        .unwrap();
    assert_eq!(reads, 1);
    assert_eq!(
        resolved.snapshot.source_fingerprints["player.gdc"],
        gd_data::provenance::sha256_hex(bytes)
    );
    assert_eq!(
        resolved.metadata["source_fingerprints"],
        serde_json::to_value(&resolved.snapshot.source_fingerprints).unwrap()
    );
    assert_eq!(
        resolved.metadata["inventory_report"]["items"],
        resolved.snapshot.items.len()
    );
}

#[test]
fn owned_worker_surfaces_read_failure_through_operation_handle() {
    let app = tiny_application();
    let mut request = tiny_request();
    request.roll_mode = RollMode::Imported;
    request.owned = Some(OwnedSources {
        envelope_path: Some("/nonexistent-gdmm-owned-source/inventory.json".into()),
        ..Default::default()
    });
    let operation = app.start_product_improve(request).unwrap();
    let error = operation.join().err().unwrap();
    assert!(error.to_string().contains("reading inventory envelope"));
    let next = app
        .improve_product(tiny_request())
        .expect("search after source read error");
    assert!(next.completed().is_some());
}

#[test]
fn product_operation_preserves_identity_metadata_and_cancel_status() {
    let app = tiny_application();
    let mut initial_request = tiny_request();
    initial_request.source_metadata = Some(serde_json::json!({"kind": "typed-source"}));
    initial_request.policy_metadata = Some(serde_json::json!({
        "gear": {"legacy_locks": ["Head"]}
    }));
    let result = app
        .improve_product(initial_request)
        .expect("tiny product improve");
    assert!(result.completed().is_some());
    assert_eq!(
        result.completed().unwrap().front.baseline.hash,
        result.baseline.canonical_build_hash
    );
    assert!(
        !result.alternatives().is_empty(),
        "tiny model must retain an alternative"
    );
    let projection = result
        .completed()
        .unwrap()
        .front
        .baseline
        .point
        .frontier
        .expect("selected projection");
    assert_eq!(projection.schema.axes().len(), 2);
    assert!(result.baseline.survival.outcomes.len() >= 6);
    assert!(result.baseline.constraint.energy.sustained_cost_per_sec >= 0.0);
    assert!(result.baseline.constraint.burst_deficit >= 0.0);
    assert!(result.baseline.constraint.recovery_deficit >= 0.0);
    assert_eq!(
        result.work.search_evals,
        result
            .chains
            .iter()
            .map(|chain| chain.candidate_evals)
            .sum::<u64>()
    );
    assert_eq!(
        result.work.search.full_evaluator_requests,
        result
            .chains
            .iter()
            .map(|chain| chain.work.full_evaluator_requests)
            .sum::<u64>()
    );
    assert_eq!(result.work.baseline_evals, 2);
    assert_eq!(
        result.work.total_evaluator_requests,
        result.work.total.full_evaluator_requests
    );
    for alternative in result.alternatives() {
        let entry = result
            .completed()
            .unwrap()
            .front
            .ordered_candidates()
            .into_iter()
            .find(|entry| entry.hash == alternative.identity_hash)
            .expect("alternative retained in front");
        let survival_axis = entry
            .point
            .frontier
            .as_ref()
            .and_then(|projection| {
                projection
                    .schema
                    .axes()
                    .iter()
                    .position(|axis| axis.metric == FrontierMetric::Survival)
                    .map(|index| projection.values[index])
            })
            .expect("survival plot coordinate");
        assert_eq!(
            survival_axis,
            alternative.inspection.metrics.selected_encounter_survival
        );
    }
    let file = result.file().expect("serialized product front");
    let product = file.product.as_ref().expect("product metadata");
    assert_eq!(product["accounting_version"], 2);
    assert_eq!(product["assumptions"]["encounter"], "sustained-boss");
    assert!(product["named_recommendations"].is_array());
    assert_eq!(product["requested_evals"], 50);
    assert_eq!(product["search_budget_evals"], 50);
    assert_eq!(
        product["search_actual_evals"].as_u64(),
        Some(result.work.search_evals)
    );
    assert_eq!(
        product["total_evaluator_requests"].as_u64(),
        Some(result.work.total_evaluator_requests)
    );
    let first_chain = &result.chains[0];
    assert_eq!(product["chains"][0]["evals"], first_chain.evals);
    assert_eq!(
        product["chains"][0]["candidate_evals"],
        first_chain.candidate_evals
    );
    assert_eq!(
        product["chains"][0]["full_evaluator_requests"],
        first_chain.work.full_evaluator_requests
    );
    assert_eq!(product["work"]["baseline_evals"], 2);
    assert_eq!(
        file.source,
        Some(serde_json::json!({"kind": "typed-source"}))
    );
    assert_eq!(
        file.policy,
        Some(serde_json::json!({"gear": {"legacy_locks": ["Head"]}}))
    );
    assert_eq!(
        product["alternatives"].as_array().unwrap().len(),
        result.alternatives().len()
    );
    assert!(product["work"]["total_evals"].as_u64().is_some());
    let round_trip: gd_search::archive::ImprovementFile =
        serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    assert_eq!(round_trip.product, file.product);

    let mut request = tiny_request();
    request.timeout = std::time::Duration::from_secs(5);
    request.budget_evals = Some(100);
    let operation = app
        .start_product_improve(request)
        .expect("start tiny product improve");
    operation.cancel();
    let canceled = operation.join().expect("canceled product improve");
    assert!(matches!(canceled.outcome, ProductOutcome::Canceled));
    assert!(canceled.file().is_none());
    assert!(canceled.alternatives().is_empty());
    assert!(canceled.named_recommendations().is_empty());
    assert_eq!(canceled.baseline.build, tiny_request().build);
    let next = app
        .improve_product(tiny_request())
        .expect("search after cancellation");
    assert!(next.completed().is_some());
}

#[test]
fn explicit_execution_profile_is_normalized_to_one_session_context() {
    let app = tiny_application();
    let mut request = tiny_request();
    request.context.execution =
        Some(gd_model::execution::ExecutionProfile::preset("practical").unwrap());
    app.improve_product(request)
        .expect("explicit execution profile remains session-valid");
}
