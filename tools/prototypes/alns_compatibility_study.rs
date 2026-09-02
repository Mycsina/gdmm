//! Compatibility-control study over the real Grenado fixture.
//!
//! This binary loads an owner spec produced by the normal `import-save`
//! command, creates composed repairs through the production API, and runs the
//! existing ALNS portfolio with selector controls. It does not change
//! production defaults.

use anyhow::{Context, Result, bail};
use gd_evaluator::build::Evaluator;
use gd_evaluator::quality::BuildConstraints;
use gd_model::build_policy::{self, ChangeBudgets, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SlotBaseState, SlotGearPolicy, UserPolicy};
use gd_model::build_spec::{Build, DevotionSet, GearChoice, SkillPoints};
use gd_model::devotions;
use gd_model::items::{self, ItemDb, SLOTS, Slot};
use gd_model::skills;
use gd_model::store;
use gd_model::charsheet::CharConfig;
use gd_model::vocab::StatVocab;
use gd_search::alns::{KernelRepairConfig, KernelRepairStats, KernelSelector};
use gd_search::bench::run_kernel_alns_case;
use gd_search::constraint_kernel::{CompositionStages, Layer1Candidates};
use gd_search::search::{
    ComposedGearRepairOutcome, ComposedGearRepairRequest, SearchConfig, SearchEngine,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn parse_slot(name: &str) -> Option<Slot> {
    SLOTS.iter().copied().find(|slot| slot.name() == name)
}

fn normalized_scope(slots: &[Slot]) -> String {
    slots
        .iter()
        .map(|slot| slot.name().replace(' ', ""))
        .collect::<Vec<_>>()
        .join("+")
}

fn pre_finalization_work(stats: &KernelRepairStats) -> gd_evaluator::cache::WorkSnapshot {
    let mut work = stats.kernel_work;
    work.add_assign(stats.specialized_repair_work);
    work
}

fn accounting_record(stats: &KernelRepairStats) -> Value {
    let work = pre_finalization_work(stats);
    json!({
        "kernel_pre_finalization_full_evaluator_requests": work.full_evaluator_requests,
        "kernel_evaluation_reuses": stats.evaluation_reuses,
        "definition": "kernel operator evaluated count before finalization; not KernelRepairStats.evaluated",
    })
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

fn accepted_constraints() -> BuildConstraints {
    // Use ultimate difficulty and the nine resistance floors. Life, DA,
    // armour, rotation, and DPS are outside this kernel boundary.
    BuildConstraints::ultimate()
}

fn accepted_policy(
    baseline: &Build,
    trees: &[skills::ClassTree],
    db: &ItemDb,
    devdb: &devotions::DevotionDb,
) -> Result<CompiledBuildPolicy> {
    let mut user = UserPolicy {
        masteries: MasteryPolicy::Fixed(baseline.classes),
        ..Default::default()
    };
    user.gear.slots.insert(
        "Relic".into(),
        SlotGearPolicy {
            base: SlotBaseState::BaseAndAffixesFrozen,
            required: None,
        },
    );
    user.change_budgets = ChangeBudgets {
        max_gear_base_changes: Some(4),
        ..Default::default()
    };
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: Some(baseline),
            trees,
            items: db,
            devotions: devdb,
        },
    )
    .map_err(|error| anyhow::anyhow!("policy compile: {error:?}"))
}

fn study_config(
    seed: u64,
    baseline: &Build,
    policy: CompiledBuildPolicy,
    budget_evals: Option<u64>,
) -> SearchConfig {
    let inst = gd_search::bench::full_scale_grenado_definition();
    SearchConfig {
        classes: baseline.classes,
        main_skill: baseline.main_skill.clone(),
        budget_evals,
        objective: gd_search::search::Objective::Dps,
        constraints: accepted_constraints(),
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
        policy: Some(policy),
        ..SearchConfig::default()
    }
}

fn validate_start(
    name: &str,
    build: &Build,
    policy: &CompiledBuildPolicy,
    trees: &[skills::ClassTree],
    items: &ItemDb,
    devdb: &devotions::DevotionDb,
    vocab: &StatVocab,
) -> Result<Value> {
    let validator = gd_model::validation::BuildValidator::new(
        trees,
        items,
        devotions::DevotionRules::new(&devdb.constellations, &devdb.affinity, &devdb.names),
    );
    let violations = validator.validate(build);
    let structural_errors = violations
        .iter()
        .filter(|violation| violation.severity == gd_model::validation::Severity::Error)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let policy_report = policy.validate(build, items, trees, &devdb.constellations);
    let loadout_ok = items::loadout_legal(items, &build.gear.items);
    let ev = evaluator(trees, items, vocab, devdb);
    let definition = gd_search::bench::full_scale_grenado_definition();
    let character = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let result = ev.evaluate_target(build, build.main_skill.as_deref(), &definition.target, &character);
    let report = accepted_constraints().evaluate(&result);
    if !structural_errors.is_empty() || !policy_report.feasible() || !loadout_ok || !report.feasible {
        bail!(
            "{name} failed accepted authoritative start gates: structural={structural_errors:?} policy={:?} loadout={loadout_ok} constraints={:?}",
            policy_report.violations,
            report
        );
    }
    Ok(json!({
        "name": name,
        "structural_errors": structural_errors,
        "policy": policy_report.feasible(),
        "loadout": loadout_ok,
        "constraints": report.feasible,
        "constraint_violation_count": report.violation_count,
        "build_hash": ev.build_hash(build),
    }))
}

fn selector_name(selector: KernelSelector) -> &'static str {
    match selector {
        KernelSelector::Adaptive => "adaptive",
        KernelSelector::Uniform => "uniform",
        KernelSelector::RoundRobin => "round_robin",
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let game_dir = PathBuf::from(args.next().context("game directory")?);
    let owner_path = PathBuf::from(args.next().context("owner spec")?);
    let out_path = PathBuf::from(args.next().unwrap_or_else(|| "evidence/m26/alns-compatibility-control/results.json".into()));
    let phase = args
        .next()
        .and_then(|value| value.into_string().ok())
        .unwrap_or_else(|| "all".to_owned());
    let game = store::load_model_store(&game_dir)?;
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&game, &mut vocab);
    let items = gd_model::items::build_item_db(&game, &mut vocab);
    let devdb = devotions::build_devotion_db(&game, &mut vocab);
    let owner_json: Value = serde_json::from_str(&fs::read_to_string(&owner_path)?)?;
    let owner = parse_build(&owner_json)?;
    let free_slots = BTreeSet::from([Slot::MainHand, Slot::OffHand]);
    let candidates = all_domains(&items, &free_slots);
    let policy = accepted_policy(&owner, &trees, &items, &devdb)?;
    let repair_engine = SearchEngine::new(
        evaluator(&trees, &items, &vocab, &devdb),
        SearchConfig {
            classes: owner.classes,
            main_skill: owner.main_skill.clone(),
            constraints: accepted_constraints(),
            policy: Some(policy.clone()),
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
    let four_slots = BTreeSet::from([Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands]);
    let four_candidates = all_domains(&items, &four_slots);
    let four_repair = repair_engine.repair_gear_slots_composed(&ComposedGearRepairRequest {
        baseline: &owner,
        free_slots: four_slots.clone(),
        candidates: four_candidates,
        stages: CompositionStages { addons: true, attributes: true, skills: true },
        limits: gd_constraints::SolveLimits::default(),
        min_base_changes: Some(4),
        max_base_changes: Some(4),
        deadline: Some(Instant::now() + Duration::from_secs(180)),
        evaluator_limit: Some(100_000),
    });
    let four_repaired = match four_repair {
        ComposedGearRepairOutcome::Repaired(value) => value.build,
        other => bail!("owner four-slot composed seed failed: {other:?}"),
    };
    // Every ALNS cell uses the full player-usable ItemDb domain. Record these
    // counts with each result.
    let all_slots = SLOTS.iter().copied().collect::<BTreeSet<_>>();
    let domain_sizes = all_domains(&items, &all_slots)
        .iter()
        .map(|(slot, candidates)| (slot.name().to_owned(), candidates.0.len()))
        .collect::<BTreeMap<_, _>>();
    let starts = [
        ("owner", owner.clone()),
        ("composed_mainhand_offhand", repaired.clone()),
        ("composed_head_shoulders_chest_hands", four_repaired.clone()),
    ];
    let start_gates = starts
        .iter()
        .map(|(name, build)| validate_start(name, build, &policy, &trees, &items, &devdb, &vocab))
        .collect::<Result<Vec<_>>>()?;
    let seeds = [17_u64, 41];
    let selectors = [KernelSelector::Adaptive, KernelSelector::Uniform];
    let kernel = |selector, min_slots, max_slots, study_slots, kernel_only| KernelRepairConfig {
        min_free_slots: min_slots,
        max_free_slots: max_slots,
        min_base_changes: min_slots as u32,
        max_base_changes: max_slots as u32,
        limits: gd_constraints::SolveLimits::default(),
        selector,
        max_iterations: if kernel_only { 8 } else { 24 },
        max_evaluator_requests: if kernel_only { 100_000 } else { 1_000 },
        max_restarts: 1,
        witness: None,
        study_free_slots: study_slots,
        study_kernel_only: kernel_only,
    };
    let mut records = if out_path.exists() {
        serde_json::from_slice(&fs::read(&out_path)?)?
    } else {
        Vec::new()
    };
    let mut run_case = |mode: &str,
                        start_name: &str,
                        start: &Build,
                        seed: u64,
                        selector: KernelSelector,
                        min_slots: usize,
                        max_slots: usize,
                        study_slots: Option<&'static [Slot]>,
                        kernel_only: bool,
                        timeout_seconds: u64| -> Result<()> {
                let ev = evaluator(&trees, &items, &vocab, &devdb);
                ev.cache.enable_work_meter();
                let (outcome, telemetry) = run_kernel_alns_case(
                    ev,
                    &items,
                    {
                        let mut config = study_config(
                            seed,
                            start,
                            policy.clone(),
                            (!kernel_only).then_some(2_000),
                        );
                        config.timeout = Duration::from_secs(timeout_seconds);
                        config
                    },
                    start.clone(),
                    kernel(selector, min_slots, max_slots, study_slots, kernel_only),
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
                let mut record = serde_json::json!({
                    "problem": "full-scale-grenado",
                    "mode": mode,
                    "data_fingerprint": game.provenance.fingerprint(),
                    "owner_spec": owner_path,
                    "domain_sizes": domain_sizes,
                    "start_gates": start_gates,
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
                record["accounting"] = accounting_record(k);
                if kernel_only {
                    let slots = study_slots.context("kernel-only run has no scheduled scope")?;
                    record["schedule"] = serde_json::json!({
                        "kind": "fixed_compatible_gear_scope",
                        "scope": normalized_scope(slots),
                        "selector": "RoundRobin",
                        "kernel_only": true,
                        "required_kernel_attempts": 8,
                        "observed_kernel_attempts": k.attempts,
                        "quota_met": k.attempts >= 8,
                        "deadline_seconds": timeout_seconds,
                        "legacy_evaluator_budget": null,
                    });
                }
                println!("M26_ALNS_COMPAT {}", serde_json::to_string(&record)?);
                records.push(record);
                Ok(())
            };
    // Run the full operator set with adaptive and uniform independent
    // selectors.
    for (start_name, start) in starts.iter() {
        if !(phase == "all" || phase == "natural" || phase == format!("natural_{start_name}")) {
            continue;
        }
        for &seed in &seeds {
            for &selector in &selectors {
                run_case("natural", start_name, start, seed, selector, 2, 4, None, false, 60)?;
            }
        }
    }
    // Run fixed compatible gear scopes through the kernel-only path. Each
    // included cell must complete eight kernel iterations.
    for (start_name, start) in starts.iter() {
        for &seed in &seeds {
            for (label, slots) in [
                ("scheduled_compatible_2slot", &[Slot::MainHand, Slot::OffHand][..]),
                ("scheduled_compatible_4slot", &[Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands][..]),
            ] {
                if !(phase == "all"
                    || phase == "scheduled"
                    || phase == label
                    || phase == format!("{label}_{start_name}")
                    || phase == format!("{label}_{start_name}_{seed}"))
                {
                    continue;
                }
                run_case(label, start_name, start, seed, KernelSelector::RoundRobin,
                    slots.len(), slots.len(), Some(slots), true, 120)?;
            }
        }
    }
    let parent = out_path.parent().context("output parent")?;
    fs::create_dir_all(parent)?;
    fs::write(&out_path, serde_json::to_vec_pretty(&records)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounting_sums_pre_finalization_work_and_excludes_later_stages() {
        let mut stats = KernelRepairStats::default();
        stats.evaluated = 0;
        stats.evaluation_reuses = 3;
        stats.kernel_work.full_evaluator_requests = 12_000;
        stats.specialized_repair_work.full_evaluator_requests = 11_456;
        stats.finalization_work.full_evaluator_requests = 100;
        stats.final_evaluation_work.full_evaluator_requests = 200;

        let mut total = stats.kernel_work;
        total.add_assign(stats.specialized_repair_work);
        total.add_assign(stats.finalization_work);
        total.add_assign(stats.final_evaluation_work);
        assert_eq!(total.full_evaluator_requests, 23_756);

        assert_eq!(
            accounting_record(&stats),
            json!({
                "kernel_pre_finalization_full_evaluator_requests": 23_456,
                "kernel_evaluation_reuses": 3,
                "definition": "kernel operator evaluated count before finalization; not KernelRepairStats.evaluated",
            })
        );
    }
}
