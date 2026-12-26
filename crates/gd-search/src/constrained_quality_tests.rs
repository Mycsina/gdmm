//! Bounded quality evidence for ordinary search outputs, not a full-game optimum.
//! Each fixture has exactly two feasible allocations: required mastery + main,
//! with the third earned point either unspent or invested in one passive.

use std::collections::BTreeMap;
use std::time::Duration;

use gd_model::build_policy::{ChangeBudgets, CompiledBuildPolicy, LockSpec, Subsystem};
use gd_model::build_spec::{Build, CandidateBuild, PointBudgets};
use gd_model::charsheet::CharConfig;
use gd_model::devotions::DevotionRules;
use gd_model::inventory::{InventorySource, OwnedItemInstance};
use gd_model::items::Slot;
use gd_model::validation::BuildValidator;

use crate::alns::SearchMode;
use crate::bench;
use crate::search::{SearchEngine, SearchSource};

fn owned_row(path: &str) -> OwnedItemInstance {
    let source = InventorySource::Gdia {
        db_sha256: "quality-fixture".into(),
        gdia_id: 1,
    };
    OwnedItemInstance {
        instance_id: source.instance_id(),
        source,
        position: None,
        base_record: path.into(),
        prefix_record: String::new(),
        suffix_record: String::new(),
        modifier_record: String::new(),
        transmute_record: String::new(),
        component_record: String::new(),
        relic_completion_bonus_record: String::new(),
        augment_record: String::new(),
        ascended_affix_record: String::new(),
        ascended_affix_2h_record: String::new(),
        item_seed: 0,
        component_seed: 0,
        augment_seed: 0,
        seed_rerolls: 0,
        affix_rerolls: 0,
        stack_count: 1,
        is_hardcore: None,
        mod_name: None,
    }
}

#[test]
fn constrained_improvement_matches_enumerated_allocations() {
    for (passive, owned) in [
        ("support0", false),
        ("support2", false),
        ("support0", true),
        ("support2", true),
    ] {
        let mut inst = bench::library()
            .into_iter()
            .find(|i| i.name == "restricted-r2-gear")
            .unwrap();
        let model = inst.synthetic.as_mut().unwrap();
        let tree = &mut model.trees[0];
        tree.mastery.max_level = 1;
        tree.skills
            .retain(|skill| skill.path == "main" || skill.path == passive);
        tree.skills
            .iter_mut()
            .find(|skill| skill.path == "main")
            .unwrap()
            .modifiers
            .clear();
        inst.skill_budget = 3;
        inst.attribute_budget = 0;
        inst.devotion_budget = 0;
        let model = inst.synthetic.as_ref().unwrap();
        let ring = model
            .items
            .items
            .iter()
            .find(|item| item.slot == Slot::Ring1)
            .unwrap()
            .path
            .clone();
        let caps = PointBudgets {
            skills: 3,
            attributes: 0,
            devotions: 0,
        };
        let mut baseline = Build {
            level: inst.level,
            classes: inst.classes,
            mastery: [1, 0],
            point_budgets: Some(caps),
            main_skill: Some(inst.main_skill.clone()),
            ..Build::default()
        };
        baseline.skills.points.insert(inst.main_skill.clone(), 1);
        baseline.gear.items.insert(Slot::Ring1, ring.clone());
        let policy = CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_skill_points_moved: Some(1),
                max_gear_base_changes: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        let lock = LockSpec {
            fragment: ring.clone(),
            count: 1,
        };
        let rules = DevotionRules {
            constellations: &model.constellations,
            affinity: &model.affinity,
            names: &model.devotion_names,
            budget: 0,
        };
        let validator = BuildValidator::new(&model.trees, &model.items, rules);
        let mut ev = inst.evaluator();
        if owned {
            ev.roll_mode = gd_model::rolls::RollMode::Imported;
        }
        let score = |b: &Build| {
            let mut scored = b.clone();
            if owned {
                scored
                    .rolls
                    .insert(Slot::Ring1.name().into(), Default::default());
            }
            ev.evaluate_target(
                &scored,
                Some(&inst.main_skill),
                &inst.target,
                &CharConfig::from_allocations(inst.level, b.attributes, b.mastery),
            )
            .dps_total()
        };
        assert!(validator.is_valid(&baseline));
        assert!(policy.is_valid(&baseline, &model.items, &model.trees, &model.constellations));
        let baseline_score = score(&baseline);
        // Enumerate this fixture independently of the search allocator. The
        // model requires one mastery and main rank, leaving at most one point.
        let mut expected = baseline.clone();
        expected.skills.points.insert(passive.into(), 1);
        assert!(validator.is_valid(&expected));
        assert!(policy.is_valid(&expected, &model.items, &model.trees, &model.constellations));
        let expected_score = [score(&baseline), score(&expected)]
            .into_iter()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            expected_score > baseline_score,
            "fixture must contain a real improvement"
        );

        let mut cfg = inst.search_config(Duration::from_secs(60), 42, false);
        cfg.search_mode = SearchMode::Subsystem;
        cfg.improve_subsystems = Some(vec![Subsystem::Skills]);
        cfg.initial_build = Some(baseline.clone());
        cfg.preserve_initial_build = true;
        cfg.budget_evals = Some(10_000);
        cfg.locked_items = vec![lock];
        cfg.policy = Some(policy.clone());
        if owned {
            let row = owned_row(&ring);
            let fingerprints = BTreeMap::from([("gdia".into(), "quality-fixture".into())]);
            cfg.initial_candidate = Some(
                CandidateBuild::from_owned(
                    baseline.clone(),
                    BTreeMap::from([(Slot::Ring1, row.clone())]),
                    fingerprints.clone(),
                )
                .unwrap(),
            );
            cfg.search_source = SearchSource::Owned {
                items: vec![row],
                source_fingerprints: fingerprints,
            };
        }
        let mut engine = SearchEngine::try_new(inst.evaluator(), cfg).unwrap();
        let out = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| engine.run(&model.items));
        assert_eq!(
            out.builds.len(),
            1,
            "{passive}, owned={owned}: {:?}",
            out.rejection
        );
        let (_, build, result) = &out.builds[0];
        assert!(validator.is_valid(build), "{:?}", validator.validate(build));
        assert!(policy.is_valid(build, &model.items, &model.trees, &model.constellations));
        assert_eq!(build.point_budgets, Some(caps));
        assert_eq!(build.gear.items.get(&Slot::Ring1), Some(&ring));
        assert!(inst.constraints.evaluate(result).feasible);
        assert!(
            (result.dps_total() - expected_score).abs() < 0.001,
            "{passive}, owned={owned}: got {}, expected {expected_score}",
            result.dps_total()
        );
        assert!(result.dps_total() > baseline_score);
        if owned {
            let candidate = out.candidate_builds_aligned[0]
                .as_ref()
                .expect("owned candidate sidecar");
            assert_eq!(
                candidate.owned_items[&Slot::Ring1].instance_id,
                owned_row(&ring).instance_id
            );
            assert_eq!(candidate.source_fingerprints["gdia"], "quality-fixture");
        }
    }
}

/// Enumerates a small cross-product instead of using the allocator as an
/// oracle. The passive can reach rank 3, but the earned cap permits rank 2
/// and the separate respec budget permits only rank 1 from this baseline.
#[test]
fn binding_caps_change_budget_lock_and_owned_source_bound_quality() {
    for owned in [false, true] {
        let mut inst = bench::library()
            .into_iter()
            .find(|i| i.name == "restricted-r2-gear")
            .unwrap();
        let model = inst.synthetic.as_mut().unwrap();
        let tree = &mut model.trees[0];
        tree.mastery.max_level = 1;
        tree.skills
            .retain(|s| s.path == "main" || s.path == "support0");
        tree.skills
            .iter_mut()
            .find(|s| s.path == "main")
            .unwrap()
            .modifiers
            .clear();
        let passive = tree
            .skills
            .iter_mut()
            .find(|s| s.path == "support0")
            .unwrap();
        passive.max_level = 3;
        passive.ultimate = 3;
        let stat = passive.level_stats[0][0].0;
        passive.level_stats = vec![vec![(stat, 10.0)], vec![(stat, 20.0)], vec![(stat, 30.0)]];
        inst.skill_budget = 4;
        inst.attribute_budget = 0;
        inst.devotion_budget = 0;
        let model = inst.synthetic.as_ref().unwrap();
        let caps = PointBudgets {
            skills: 4,
            attributes: 0,
            devotions: 0,
        };
        let mut baseline = Build {
            level: inst.level,
            classes: inst.classes,
            mastery: [1, 0],
            point_budgets: Some(caps),
            main_skill: Some(inst.main_skill.clone()),
            ..Build::default()
        };
        baseline.skills.points.insert("main".into(), 1);
        let mut ev = inst.evaluator();
        if owned {
            ev.roll_mode = gd_model::rolls::RollMode::Imported;
        }
        let score = |b: &Build| {
            let mut scored = b.clone();
            if owned {
                scored
                    .rolls
                    .insert(Slot::Ring1.name().into(), Default::default());
            }
            ev.evaluate_target(
                &scored,
                Some(&inst.main_skill),
                &inst.target,
                &CharConfig::from_allocations(inst.level, b.attributes, b.mastery),
            )
            .dps_total()
        };
        let rings: Vec<_> = model
            .items
            .items
            .iter()
            .filter(|i| i.slot == Slot::Ring1)
            .map(|i| i.path.clone())
            .collect();
        let mut scored_rings: Vec<_> = rings
            .into_iter()
            .map(|ring| {
                let mut b = baseline.clone();
                b.gear.items.insert(Slot::Ring1, ring.clone());
                b.skills.points.insert("support0".into(), 1);
                (score(&b), ring)
            })
            .collect();
        scored_rings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let ring = scored_rings.first().unwrap().1.clone();
        let better_ring = scored_rings.last().unwrap().1.clone();
        baseline.gear.items.insert(Slot::Ring1, ring.clone());
        let lock = LockSpec {
            fragment: ring.clone(),
            count: 1,
        };
        let mut policy = CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_skill_points_moved: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        if !owned {
            policy.gear.legacy_locks.push(lock.clone());
        }
        let rules = DevotionRules {
            constellations: &model.constellations,
            affinity: &model.affinity,
            names: &model.devotion_names,
            budget: caps.devotions,
        };
        let validator = BuildValidator::new(&model.trees, &model.items, rules);
        let candidate = |rank: u8, path: &str| {
            let mut b = baseline.clone();
            if rank > 0 {
                b.skills.points.insert("support0".into(), rank);
            }
            b.gear.items.insert(Slot::Ring1, path.into());
            b
        };
        let allowed = candidate(1, &ring);
        let rank2 = candidate(2, &ring);
        let rank3 = candidate(3, &ring);
        let superior_gear = candidate(1, &better_ring);
        assert!(validator.is_valid(&baseline));
        assert!(validator.is_valid(&allowed));
        assert!(validator.is_valid(&rank2), "earned cap must permit rank 2");
        assert!(
            !validator.is_valid(&rank3),
            "earned cap must exclude rank 3"
        );
        let mut raised_cap = rank3.clone();
        raised_cap.point_budgets.as_mut().unwrap().skills = 5;
        assert!(validator.is_valid(&raised_cap));
        assert!(score(&raised_cap) > score(&rank2));
        assert!(policy.is_valid(&allowed, &model.items, &model.trees, &model.constellations));
        assert!(!policy.is_valid(&rank2, &model.items, &model.trees, &model.constellations));
        assert!(validator.is_valid(&superior_gear));
        if !owned {
            assert!(!policy.is_valid(
                &superior_gear,
                &model.items,
                &model.trees,
                &model.constellations
            ));
        }
        assert!(
            score(&superior_gear) > score(&allowed),
            "excluded ring must be strictly better"
        );
        let baseline_score = score(&baseline);
        let allowed_optimum = (0..=1)
            .map(|rank| score(&candidate(rank, &ring)))
            .fold(f32::NEG_INFINITY, f32::max);
        let unrestricted_optimum = (0..=2)
            .flat_map(|rank| scored_rings.iter().map(move |(_, path)| (rank, path)))
            .map(|(rank, path)| score(&candidate(rank, path)))
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(allowed_optimum > baseline_score);
        assert!(
            score(&rank2) > allowed_optimum,
            "change budget excludes a better legal allocation"
        );
        assert!(unrestricted_optimum > allowed_optimum);
        let mut cfg = inst.search_config(Duration::from_secs(60), 42, false);
        cfg.search_mode = SearchMode::Subsystem;
        cfg.improve_subsystems = Some(vec![Subsystem::Skills]);
        cfg.initial_build = Some(baseline.clone());
        cfg.preserve_initial_build = true;
        cfg.budget_evals = Some(10_000);
        cfg.policy = Some(policy.clone());
        if !owned {
            cfg.locked_items = vec![lock];
        }
        if owned {
            let row = owned_row(&ring);
            let fingerprints = BTreeMap::from([("gdia".into(), "quality-fixture".into())]);
            cfg.initial_candidate = Some(
                CandidateBuild::from_owned(
                    baseline.clone(),
                    BTreeMap::from([(Slot::Ring1, row.clone())]),
                    fingerprints.clone(),
                )
                .unwrap(),
            );
            cfg.search_source = SearchSource::Owned {
                items: vec![row],
                source_fingerprints: fingerprints,
            };
        }
        // With the same earned ceiling and source, removing only the skill
        // change budget must make the independently scored rank 2 reachable.
        let mut unrestricted_cfg = cfg.fork_without_live_sink().unwrap();
        unrestricted_cfg
            .policy
            .as_mut()
            .unwrap()
            .change_budgets
            .max_skill_points_moved = None;
        let mut unrestricted_engine =
            SearchEngine::try_new(inst.evaluator(), unrestricted_cfg).unwrap();
        let unrestricted_out = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| unrestricted_engine.run(&model.items));
        assert_eq!(unrestricted_out.builds.len(), 1);
        assert!(
            (unrestricted_out.builds[0].2.dps_total() - score(&rank2)).abs() < 0.001,
            "without a respec budget rank 2 must remain reachable"
        );
        let mut engine = SearchEngine::try_new(inst.evaluator(), cfg).unwrap();
        let out = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| engine.run(&model.items));
        assert_eq!(out.builds.len(), 1, "owned={owned}: {:?}", out.rejection);
        let (_, build, result) = &out.builds[0];
        assert!(validator.is_valid(build));
        assert!(policy.is_valid(build, &model.items, &model.trees, &model.constellations));
        assert_eq!(build.gear.items.get(&Slot::Ring1), Some(&ring));
        assert!(inst.constraints.evaluate(result).feasible);
        assert!(
            (result.dps_total() - allowed_optimum).abs() < 0.001,
            "owned={owned}: got {}, allowed optimum {allowed_optimum}, baseline {baseline_score}",
            result.dps_total()
        );
        if owned {
            let row = &out.candidate_builds_aligned[0]
                .as_ref()
                .expect("owned sidecar")
                .owned_items[&Slot::Ring1];
            assert_eq!(row.instance_id, owned_row(&ring).instance_id);
            assert_ne!(row.base_record, better_ring);
        }
    }
}
