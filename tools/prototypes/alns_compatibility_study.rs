//! M26 compatibility-control study over the current real Grenado fixture.
//!
//! This binary is evidence-only. It loads the owner spec produced by the
//! normal `import-save` command, creates the accepted two-slot composed
//! repair through the production API, then runs the existing ALNS portfolio
//! with selector controls. No production default is changed.

use anyhow::{Context, Result, bail};
use gd_evaluator::build::Evaluator;
use gd_evaluator::quality::BuildConstraints;
use gd_model::build_spec::{Build, DevotionSet, GearChoice, SkillPoints};
use gd_model::devotions;
use gd_model::items::{ItemDb, SLOTS, Slot};
use gd_model::skills;
use gd_model::store;
use gd_model::vocab::StatVocab;
use gd_search::alns::{KernelRepairConfig, KernelSelector};
use gd_search::bench::run_kernel_alns_case;
use gd_search::constraint_kernel::{CompositionStages, Layer1Candidates};
use gd_search::search::{
    ComposedGearRepairOutcome, ComposedGearRepairRequest, SearchConfig, SearchEngine,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn parse_slot(name: &str) -> Option<Slot> {
    SLOTS.iter().copied().find(|slot| slot.name() == name)
}

fn parse_build(value: &Value) -> Result<Build> {
    let array = |key: &str| -> Result<Vec<Value>> {
        value
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .with_context(|| format!("missing array {key}"))
    };
    let classes = array("classes")?;
    let mastery = array("mastery")?;
    let attributes = array("attributes")?;
    if classes.len() != 2 || mastery.len() != 2 || attributes.len() != 3 {
        bail!("owner spec has invalid class/mastery/attribute dimensions");
    }
    let mut build = Build {
        level: value.get("level").and_then(Value::as_u64).unwrap_or(100) as u32,
        classes: [classes[0].as_u64().context("classes[0]")? as u8, classes[1].as_u64().context("classes[1]")? as u8],
        mastery: [mastery[0].as_u64().context("mastery[0]")? as u16, mastery[1].as_u64().context("mastery[1]")? as u16],
        attributes: [attributes[0].as_u64().context("attributes[0]")? as u16, attributes[1].as_u64().context("attributes[1]")? as u16, attributes[2].as_u64().context("attributes[2]")? as u16],
        skills: SkillPoints::default(),
        devotions: DevotionSet::default(),
        gear: GearChoice::default(),
        main_skill: value.get("main_skill").and_then(Value::as_str).map(str::to_owned),
        ..Build::default()
    };
    if let Some(skills) = value.get("skills").and_then(Value::as_object) {
        for (path, rank) in skills {
            build.skills.points.insert(path.clone(), rank.as_u64().context("skill rank")? as u8);
        }
    }
    if let Some(stars) = value.get("devotion_stars").and_then(Value::as_array) {
        build.devotions.stars = stars.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        build.devotions.points_spent = value.get("devotion_points_spent").and_then(Value::as_u64).unwrap_or(0) as u32;
    }
    let gear = value.get("gear").and_then(Value::as_object).context("missing gear")?;
    for (name, raw) in gear {
        let Some(slot) = parse_slot(name) else { continue; };
        let choice = raw.as_object().context("gear choice must be an object")?;
        if let Some(path) = choice.get("item").and_then(Value::as_str) {
            build.gear.items.insert(slot, path.to_owned());
        }
        for (key, target) in [
            ("prefix", &mut build.gear.prefix),
            ("suffix", &mut build.gear.suffix),
            ("component", &mut build.gear.component),
            ("augment", &mut build.gear.augment),
        ] {
            if let Some(path) = choice.get(key).and_then(Value::as_str) {
                target.insert(slot, path.to_owned());
            }
        }
        if slot == Slot::Relic {
            build.gear.relic_bonus = choice.get("relic_bonus").and_then(Value::as_str).map(str::to_owned);
        }
    }
    Ok(build)
}

fn evaluator<'a>(
    trees: &'a [skills::ClassTree],
    items: &'a ItemDb,
    vocab: &'a StatVocab,
    db: &'a devotions::DevotionDb,
) -> Evaluator<'a> {
    let mut ev = Evaluator {
        trees,
        items,
        vocab,
        constellations: &db.constellations,
        star_stats: &db.star_stats,
        affinity: &db.affinity,
        devotion_names: &db.names,
        procs: &db.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: 0,
        hash_values: HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

fn all_domains(db: &ItemDb, slots: &BTreeSet<Slot>) -> BTreeMap<Slot, Layer1Candidates> {
    slots
        .iter()
        .map(|slot| {
            let paths = db.by_slot[*slot as usize]
                .iter()
                .filter_map(|id| db.items.get(*id as usize))
                .filter(|item| db.is_player_usable(&item.path))
                .map(|item| item.path.clone())
                .collect();
            (*slot, Layer1Candidates(paths))
        })
        .collect()
}

fn constraints() -> BuildConstraints {
    let mut c = BuildConstraints::ascendant();
    c.difficulty = gd_evaluator::quality::Difficulty::Ultimate;
    c.min_resists = [0.0; gd_model::damage::N_TYPES];
    c.min_overcap = [0.0; gd_model::damage::N_TYPES];
    c.max_overcap = [0.0; gd_model::damage::N_TYPES];
    for &t in &gd_model::charsheet::CONSTRAINT_RESISTS {
        c.min_resists[t as usize] = 80.0;
        c.min_overcap[t as usize] = 30.0;
        c.max_overcap[t as usize] = 90.0;
    }
    c.min_life = 15_000.0;
    c.min_da = 2_800.0;
    c.min_armor = 1_800.0;
    c.min_absorption = 0.0;
    c.actives_range = Some((1, 3));
    c
}

fn study_config(
    seed: u64,
    _selector: KernelSelector,
    baseline: &Build,
    item_pool: std::collections::HashSet<String>,
) -> SearchConfig {
    let inst = gd_search::bench::full_scale_grenado_definition();
    SearchConfig {
        classes: baseline.classes,
        main_skill: baseline.main_skill.clone(),
        budget_evals: Some(120),
        objective: gd_search::search::Objective::Dps,
        constraints: constraints(),
        level: baseline.level,
        enemy_resist: inst.target.resists,
        enemy_da: inst.target.da,
        enemy_armor: inst.target.armor,
        enemy_absorption: inst.target.absorption,
        enemy_freeze_eligible: inst.target.freeze_eligible,
        timeout: Duration::from_secs(4),
        top_n: 3,
        seed,
        search_mode: gd_search::alns::SearchMode::Alns,
        archive: None,
        item_pool: Some(item_pool),
        ..SearchConfig::default()
    }
}

fn selector_name(selector: KernelSelector) -> &'static str {
    match selector {
        KernelSelector::Adaptive => "adaptive",
        KernelSelector::Uniform => "uniform",
        KernelSelector::CompatibilityUniform => "compatibility_uniform",
        KernelSelector::RoundRobin => "round_robin",
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let game_dir = PathBuf::from(args.next().context("game directory")?);
    let owner_path = PathBuf::from(args.next().context("owner spec")?);
    let out_path = PathBuf::from(args.next().unwrap_or_else(|| "evidence/m26/alns-compatibility-control/results.json".into()));
    let game = store::load_model_store(&game_dir)?;
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&game, &mut vocab);
    let items = gd_model::items::build_item_db(&game, &mut vocab);
    let devdb = devotions::build_devotion_db(&game, &mut vocab);
    let owner_json: Value = serde_json::from_str(&fs::read_to_string(&owner_path)?)?;
    let owner = parse_build(&owner_json)?;
    let free_slots = BTreeSet::from([Slot::MainHand, Slot::OffHand]);
    let candidates = all_domains(&items, &free_slots);
    let repair_engine = SearchEngine::new(
        evaluator(&trees, &items, &vocab, &devdb),
        SearchConfig {
            classes: owner.classes,
            main_skill: owner.main_skill.clone(),
            constraints: BuildConstraints::ultimate(),
            level: owner.level,
            ..SearchConfig::default()
        },
    );
    let repair = repair_engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
        baseline: &owner,
        free_slots: free_slots.clone(),
        candidates: candidates.clone(),
        stages: CompositionStages { addons: true, attributes: true, skills: true },
        limits: gd_constraints::SolveLimits::default(),
        min_base_changes: Some(2),
        max_base_changes: Some(2),
        deadline: Some(Instant::now() + Duration::from_secs(180)),
        evaluator_limit: Some(100_000),
    });
    let repaired = match repair {
        ComposedGearRepairOutcome::Repaired(value) => value.build,
        other => bail!("owner two-slot composed seed failed: {other:?}"),
    };
    let mut item_pool = std::collections::HashSet::new();
    for path in owner
        .gear
        .items
        .values()
        .chain(repaired.gear.items.values())
    {
        item_pool.insert(path.clone());
    }
    // Keep this a real-data candidate cohort while bounding the existing
    // broad operators enough that the controller comparison reaches the
    // kernel operator within a small study budget. The cohort consists of
    // the two ordinary production starts, plus no synthetic records.
    // The first two seeds did not reach the kernel operator before the
    // evaluator cap; the two additional seeds resolve whether that is only
    // a random short-run miss.
    let seeds = [17_u64, 29, 41, 73];
    let selectors = [KernelSelector::Adaptive, KernelSelector::Uniform, KernelSelector::CompatibilityUniform];
    let kernel = |selector| KernelRepairConfig {
        min_free_slots: 2,
        max_free_slots: 4,
        min_base_changes: 2,
        max_base_changes: 4,
        limits: gd_constraints::SolveLimits::default(),
        selector,
        max_iterations: 12,
        max_evaluator_requests: 120,
        max_restarts: 1,
        witness: None,
        study_free_slots: None,
        study_kernel_only: false,
    };
    let mut records = Vec::new();
    let starts = [("owner", owner.clone()), ("composed_mainhand_offhand", repaired.clone())];
    for (start_name, start) in starts.iter() {
        for &seed in &seeds {
            for &selector in &selectors {
                let ev = evaluator(&trees, &items, &vocab, &devdb);
                ev.cache.enable_work_meter();
                let (outcome, telemetry) = run_kernel_alns_case(
                    ev,
                    &items,
                    study_config(seed, selector, &start, item_pool.clone()),
                    start.clone(),
                    kernel(selector),
                )
                .map_err(|error| anyhow::anyhow!(error))?;
                let stats = outcome.alns_stats.as_ref().context("missing ALNS stats")?;
                let k = stats.kernel_repairs.as_ref().context("missing kernel stats")?;
                let operators: Vec<_> = stats.operators.iter().map(|op| serde_json::json!({
                    "name": op.name,
                    "kind": op.kind.name(),
                    "uses": op.uses,
                    "accepted": op.accepted,
                    "improved": op.improved,
                    "new_best": op.new_best,
                    "evaluated": op.evals,
                    "runtime_ms": op.runtime.as_secs_f64() * 1000.0,
                })).collect();
                let record = serde_json::json!({
                    "problem": "full-scale-grenado",
                    "data_fingerprint": game.provenance.fingerprint(),
                    "owner_spec": owner_path,
                    "start": start_name,
                    "selector": selector_name(selector),
                    "seed": seed,
                    "iterations": stats.iterations,
                    "accepted": stats.accepted,
                    "rejected": stats.rejected,
                    "initial": {"hash": k.initial_hash, "score": k.initial_score},
                    "final": {"hash": k.final_hash, "score": k.final_score},
                    "best": {"hash": k.best_hash, "score": k.best_score},
                    "frontier_hashes": k.frontier_hashes,
                    "frontier_cells": k.frontier_cells,
                    "kernel": {
                        "attempts": k.attempts,
                        "repaired": k.repaired,
                        "distinct": k.unique_repaired,
                        "duplicates": k.duplicate_repaired,
                        "accepted": k.accepted,
                        "improving": k.improving,
                        "new_best": k.new_best,
                    "statuses": k.statuses.iter().map(|(status, count)| (format!("{status:?}"), *count)).collect::<BTreeMap<_, _>>(),
                        "requested_scopes": k.requested_free_slot_signatures,
                        "changed_scopes": k.changed_slot_signatures,
                        "stage_traces": k.stage_traces,
                    },
                    "operators": operators,
                    "timing_ms": {
                        "total": outcome.elapsed.as_secs_f64() * 1000.0,
                        "mutation": k.mutation_wall_time.as_secs_f64() * 1000.0,
                        "composed_repair": k.kernel_wall_time.as_secs_f64() * 1000.0,
                        "backend_nested": k.backend_wall_time.as_secs_f64() * 1000.0,
                        "specialized_nested": k.specialized_wall_time.as_secs_f64() * 1000.0,
                        "finalization": k.finalization_wall_time.as_secs_f64() * 1000.0,
                        "cheap_gates": k.cheap_gate_wall_time.as_secs_f64() * 1000.0,
                        "evaluator": k.evaluator_wall_time.as_secs_f64() * 1000.0,
                        "archive": k.archive_wall_time.as_secs_f64() * 1000.0,
                        "controller": k.controller_wall_time.as_secs_f64() * 1000.0,
                    },
                    "work": k.work,
                    "outcome_work": outcome.work,
                    "telemetry": telemetry,
                });
                println!("M26_ALNS_COMPAT {}", serde_json::to_string(&record)?);
                records.push(record);
            }
        }
    }
    let parent = out_path.parent().context("output parent")?;
    fs::create_dir_all(parent)?;
    fs::write(&out_path, serde_json::to_vec_pretty(&records)?)?;
    Ok(())
}
