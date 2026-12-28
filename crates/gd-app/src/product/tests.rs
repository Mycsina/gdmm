use super::*;
use crate::LoadedModel;
use gd_model::build_policy::{
    self, MutablePart, SlotBaseState, SlotPartState, Subsystem, UserPolicy,
};
use gd_model::build_spec::Build;
use gd_model::items::Slot;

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
            star_links: Default::default(),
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
    for domain in ["skills", "devotions", "attributes"] {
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
            _ => unreachable!(),
        }
        assert_policy_accepts(&app, &policy, &candidate, false, domain);
    }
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
        assert!(compile_product_policy(&inline, Some(selector), &baseline, &app.model).is_err());
        inline.gear.slots.clear();
        inline.gear.slots.insert(
            "Head".into(),
            build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
        inline.gear.slots.insert("head".into(), Default::default());
        assert!(compile_product_policy(&inline, Some(selector), &baseline, &app.model).is_err());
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
fn owned_sources_filter_hardcore_and_mod_mismatch_for_character_scope() {
    let app = tiny_application();
    let pool_json = serde_json::json!({
        "schema": "gdmm-item-pool-v2",
        "source_db_sha256": "dbhash",
        "snapshot_sha256": "snaphash",
        "items": [
            {
                "gdia_id": 1,
                "base_record": "records/items/gearhead/tiny_head.dbr",
                "item_seed": 10,
                "is_hardcore": false,
                "mod": ""
            },
            {
                "gdia_id": 2,
                "base_record": "records/items/gearhead/tiny_head_better.dbr",
                "item_seed": -5,
                "is_hardcore": true,
                "mod": ""
            },
            {
                "gdia_id": 3,
                "base_record": "records/items/gearhead/tiny_head_better.dbr",
                "item_seed": 20,
                "is_hardcore": false,
                "mod": "Grimarillion"
            }
        ],
        "unresolved": []
    })
    .to_string();
    let sources = OwnedSources {
        envelope: Some(pool_json),
        ..Default::default()
    };
    let resolved = sources
        .resolve_with_reader(&app.model, Some(false), Some(""), &mut |_| {
            unreachable!("inline envelope needs no file reads")
        })
        .unwrap();
    assert_eq!(resolved.snapshot.items.len(), 1);
    assert_eq!(
        resolved.snapshot.items[0].base_record,
        "records/items/gearhead/tiny_head.dbr"
    );
    assert_eq!(
        resolved.metadata["inventory_report"]["excluded_scope_mismatch"],
        2
    );

    let hc_resolved = sources
        .resolve_with_reader(&app.model, Some(true), Some(""), &mut |_| {
            unreachable!("inline envelope needs no file reads")
        })
        .unwrap();
    assert_eq!(hc_resolved.snapshot.items.len(), 1);
    assert_eq!(hc_resolved.snapshot.items[0].item_seed, (-5i32) as u32);
}

#[test]
fn equipped_relic_metadata_preserves_exact_owned_baseline() {
    use gd_model::inventory::{InventorySource, OwnedItemInstance};
    let row = OwnedItemInstance::from_save(
        &gd_model::save::SaveItem {
            base_name: "relic".into(),
            modifier_name: "legacy-modifier".into(),
            transmute_name: "cosmetic-record".into(),
            relic_bonus: "completion".into(),
            seed: 33,
            stack_size: 1,
            ..Default::default()
        },
        InventorySource::Equipped {
            save_sha256: "save-proof".into(),
            slot: "Relic".into(),
        },
    );
    let mut baseline = Build::default();
    baseline.gear.items.insert(Slot::Relic, "relic".into());
    baseline.gear.relic_bonus = Some("completion".into());
    let fingerprints =
        std::collections::BTreeMap::from([("player.gdc".into(), "save-proof".into())]);
    let candidate =
        resolve_owned_baseline_candidate(&baseline, std::slice::from_ref(&row), &fingerprints)
            .unwrap();
    assert_eq!(candidate.owned_items[&Slot::Relic], row);
    assert_eq!(candidate.roll_seeds()["Relic"].item_seed, 33);
    baseline.gear.relic_bonus = None;
    assert!(resolve_owned_baseline_candidate(&baseline, &[row], &fingerprints).is_err());
}

#[test]
fn inspect_build_returns_baseline_inspection_without_running_search() {
    let app = tiny_application();
    let request = tiny_request();
    let inspection = app.inspect_build(&request).unwrap();
    assert_eq!(inspection.build, request.build);
    assert!(inspection.metrics.practical_dps > 0.0);
    assert!(inspection.metrics.ehp_reference.is_finite());
}

#[test]
fn named_recommendations_picks_interior_pareto_knee_on_concave_front() {
    let app = tiny_application();
    let req = tiny_request();
    let base_inspection = app.inspect_build(&req).unwrap();
    let runtime = gd_session::EvaluationRuntime::from_model(
        &app.model.trees,
        &app.model.items,
        &app.model.devotions,
        &app.model.vocab,
        app.model.data_fingerprint(),
        req.roll_mode,
        &req.build,
    )
    .unwrap();
    let pt = gd_search::archive::ArchivePoint::new([0.0; 8]);
    let base_delta = gd_search::delta::ActionableDelta::from_evaluated(
        runtime.evaluator(),
        &base_inspection.build,
        &base_inspection.result,
        pt,
        &base_inspection.build,
        &base_inspection.result,
        pt,
        None,
        None,
        base_inspection.build.main_skill.as_deref(),
        base_inspection.build.main_skill.as_deref(),
    );
    let make_alt = |tag: &str, dps: f32, defense: f32| {
        let mut inspection = base_inspection.clone();
        inspection.build.main_skill = Some(tag.into());
        inspection.metrics.practical_dps = dps;
        inspection.metrics.selected_encounter_survival = defense;
        inspection.metrics.ehp_reference = defense * 1000.0;
        ProductAlternative {
            identity_hash: gd_data::provenance::sha256_hex(tag.as_bytes())
                .bytes()
                .fold(0u64, |acc, b| {
                    acc.wrapping_mul(31).wrapping_add(u64::from(b))
                }),
            objective: dps,
            inspection,
            delta: base_delta.clone(),
        }
    };
    // Concave front where raw ratio sum (dps/max + surv/max) would favor an
    // endpoint (1.0 + 0.5 = 1.50) over the interior balanced knee
    // (0.72 + 0.72 = 1.44), whereas normalized max-min knee selects `knee`.
    let alternatives = vec![
        make_alt("damage_end", 1000.0, 50.0),
        make_alt("knee", 720.0, 72.0),
        make_alt("surv_end", 500.0, 100.0),
    ];
    let recs = inspection::named_recommendations(&alternatives);
    let names: Vec<(&str, Option<&str>)> = recs
        .iter()
        .map(|(k, v)| (k.as_str(), v.inspection.build.main_skill.as_deref()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("damage", Some("damage_end")),
            ("survival", Some("surv_end")),
            ("balanced", Some("knee")),
        ]
    );
}
