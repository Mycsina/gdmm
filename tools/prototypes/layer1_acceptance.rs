//! Production Layer-1 acceptance harness for M25.
//!
//! This binary uses the maintained Rust model, the production
//! `ConstraintKernel<HighsBackend>`, and the ordinary authoritative gates.
//! It does not call search, ALNS, or a DPS objective.

use anyhow::{Context, Result, bail};
use gd_model::{
    build_policy::{self, ChangeBudgets, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SlotBaseState, SlotGearPolicy, UserPolicy},
    build_spec::{Build, DevotionSet, GearChoice, SkillPoints},
    charsheet::CharConfig,
    devotions,
    items::{self, ItemDb, Slot, SLOTS},
    skills,
    store,
    validation::BuildValidator,
    vocab::StatVocab,
};
use gd_evaluator::{build::Evaluator, quality::BuildConstraints};
use gd_search::constraint_kernel::{
    ConstraintKernel, Layer1Candidates, Layer1Outcome, RepairOutcome, RestrictedRepairRequest,
};
use gd_search::search::{
    ComposedGearRepairFailure, ComposedGearRepairOutcome, ComposedGearRepairRequest,
    SearchConfig, SearchEngine,
};
use gd_constraints::{HighsBackend, SolveLimits};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, env, fs, path::PathBuf, time::Instant};

fn slot(name: &str) -> Result<Slot> {
    match name {
        "Head" => Ok(Slot::Head), "Shoulders" => Ok(Slot::Shoulders),
        "Chest" => Ok(Slot::Chest), "Hands" => Ok(Slot::Hands),
        "Legs" => Ok(Slot::Legs), "Waist" => Ok(Slot::Waist),
        "Feet" => Ok(Slot::Feet), "Amulet" => Ok(Slot::Amulet),
        "Medal" => Ok(Slot::Medal), "Ring 1" => Ok(Slot::Ring1),
        "Ring 2" => Ok(Slot::Ring2), "Main Hand" => Ok(Slot::MainHand),
        "Off Hand" => Ok(Slot::OffHand), "Relic" => Ok(Slot::Relic),
        other => bail!("unknown slot {other:?}"),
    }
}

fn ints<const N: usize>(v: Option<&Value>, key: &str) -> Result<[u16; N]> {
    let Some(v) = v else { return Ok([0; N]); };
    let a = v.as_array().with_context(|| format!("{key} must be an array"))?;
    if a.len() != N { bail!("{key} must have {N} entries"); }
    let mut out = [0; N];
    for (i, x) in a.iter().enumerate() {
        out[i] = x.as_u64().with_context(|| format!("{key}[{i}"))? as u16;
    }
    Ok(out)
}

fn class_id(value: &Value, key: &str) -> Result<u8> {
    if let Some(id) = value.as_u64() {
        return Ok(id as u8);
    }
    let name = value.as_str().with_context(|| format!("{key} class id"))?;
    // The compact acceptance fixture uses the canonical class display names.
    // Keep this carrier conversion local; the production model still receives
    // the ordinary numeric class ids.
    let id = match name.to_ascii_lowercase().as_str() {
        "demo" => 2,
        "arcanist" => 5,
        "soldier" => 1,
        "nightblade" => 4,
        "occultist" => 3,
        "necromancer" => 8,
        "inquisitor" => 7,
        "oathkeeper" => 9,
        "shaman" => 6,
        "vindicator" => 10,
        _ => bail!("unknown {key} class {name:?}"),
    };
    Ok(id)
}

fn class_pair(v: Option<&Value>, key: &str) -> Result<[u8; 2]> {
    let a = v.with_context(|| format!("missing {key}"))?.as_array().with_context(|| format!("{key} must be an array"))?;
    if a.len() != 2 { bail!("{key} must have 2 entries"); }
    Ok([class_id(&a[0], key)?, class_id(&a[1], key)?])
}

fn parse_build(spec: &Value) -> Result<Build> {
    let classes = class_pair(spec.get("classes"), "classes")?;
    let mastery = ints::<2>(spec.get("mastery"), "mastery")?;
    let attributes = ints::<3>(spec.get("attributes"), "attributes")?;
    let mut build = Build {
        level: spec.get("level").and_then(Value::as_u64).unwrap_or(100) as u32,
        classes, mastery, attributes,
        skills: SkillPoints::default(), devotions: DevotionSet::default(),
        gear: GearChoice::default(),
        main_skill: spec.get("main_skill").and_then(Value::as_str).map(str::to_owned),
        ..Build::default()
    };
    if let Some(skills) = spec.get("skills").and_then(Value::as_object) {
        for (path, rank) in skills {
            build.skills.points.insert(path.clone(), rank.as_u64().context("skill rank")? as u8);
        }
    }
    if let Some(dev) = spec.get("devotions").and_then(Value::as_object) {
        if let Some(xs) = dev.get("constellations").and_then(Value::as_array) {
            build.devotions.constellations = xs.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        }
        if let Some(xs) = dev.get("stars").and_then(Value::as_array) {
            build.devotions.stars = xs.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        }
        build.devotions.points_spent = dev.get("points_spent").and_then(Value::as_u64).unwrap_or(0) as u32;
    }
    // Imported acceptance fixtures carry exact stars in the archive spelling.
    if let Some(xs) = spec.get("devotion_stars").and_then(Value::as_array) {
        build.devotions.stars = xs.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        build.devotions.points_spent = spec.get("devotion_points_spent").and_then(Value::as_u64).unwrap_or(0) as u32;
    }
    let gear = spec.get("gear").and_then(Value::as_object).context("gear must be an object")?;
    for (name, raw) in gear {
        let s = slot(name)?;
        let obj = raw.as_object();
        let item = obj.and_then(|x| x.get("item")).or(Some(raw));
        let item = item.and_then(Value::as_str).context("gear item path")?;
        build.gear.items.insert(s, item.to_owned());
    }
    Ok(build)
}

fn evaluator<'a>(trees: &'a [skills::ClassTree], items: &'a ItemDb, vocab: &'a StatVocab, db: &'a devotions::DevotionDb) -> Evaluator<'a> {
    let mut ev = Evaluator {
        trees, items, vocab,
        constellations: &db.constellations, star_stats: &db.star_stats,
        affinity: &db.affinity, devotion_names: &db.names, procs: &db.procs,
        sets: &items.sets, skill_index: Default::default(), item_sets: Default::default(),
        refs: Default::default(), sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(), data_fingerprint: 0,
        hash_values: HashMap::new(), cache: Default::default(), bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

fn fresh_evaluator<'a>(trees: &'a [skills::ClassTree], items: &'a ItemDb, vocab: &'a StatVocab, db: &'a devotions::DevotionDb) -> Evaluator<'a> {
    evaluator(trees, items, vocab, db)
}

fn domains(db: &ItemDb) -> BTreeMap<Slot, Layer1Candidates> {
    SLOTS.iter().map(|slot| {
        let paths = db.by_slot[*slot as usize].iter()
            .filter_map(|id| db.items.get(*id as usize))
            .filter(|item| db.is_player_usable(&item.path))
            .map(|item| item.path.clone())
            .collect();
        (*slot, Layer1Candidates(paths))
    }).collect()
}

fn categories(id: &str) -> (&'static str, &'static str) {
    match id {
        "grenado-real" => ("full-scale", "Grenado;caster"),
        "pet-real" => ("style-control", "pet"),
        "dar-real" => ("style-control", "WPS/DAR"),
        "rotation-real" => ("style-control", "channeler"),
        "dot-real" => ("style-control", "DoT"),
        "retal-real" => ("style-control", "retaliation/RATA"),
        id if id.starts_with("skeleton-") => ("fixed-32", "generated fixed-masteries coverage"),
        _ => ("fixture", "nonzero preservation/policy control"),
    }
}

fn policy_for<'a>(build: &Build, restricted: bool, trees: &'a [skills::ClassTree], db: &'a ItemDb, devdb: &'a devotions::DevotionDb) -> Result<CompiledBuildPolicy> {
    let mut user = UserPolicy { masteries: MasteryPolicy::Fixed(build.classes), ..Default::default() };
    if restricted {
        // Independent production control: the relic base and its affix state
        // are frozen to the source, with no other base changes permitted.
        user.gear.slots.insert("Relic".into(), SlotGearPolicy {
            base: SlotBaseState::BaseAndAffixesFrozen,
            required: None,
        });
        user.change_budgets = ChangeBudgets { max_gear_base_changes: Some(0), ..Default::default() };
    }
    build_policy::compile(&user, &PolicyCompile { baseline: restricted.then_some(build), trees, items: db, devotions: devdb })
        .map_err(|e| anyhow::anyhow!("policy compile: {e:?}"))
}

fn non_modeled_state(build: &Build) -> Value {
    let skills: BTreeMap<&str, u8> = build.skills.points.iter().map(|(path, rank)| (path.as_str(), *rank)).collect();
    json!({
        "level": build.level,
        "classes": build.classes,
        "mastery": build.mastery,
        "attributes": build.attributes,
        "skills": skills,
        "devotions": {
            "constellations": build.devotions.constellations,
            "stars": build.devotions.stars,
            "points_spent": build.devotions.points_spent,
        },
        "main_skill": build.main_skill,
    })
}

fn non_modeled_hash(build: &Build) -> String {
    let bytes = serde_json::to_vec(&non_modeled_state(build)).expect("state is serializable");
    format!("{:x}", Sha256::digest(bytes))
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n']) { format!("\"{}\"", value.replace('"', "\"\"")) } else { value.to_owned() }
}

fn main() -> Result<()> {
    let game_dir = PathBuf::from(env::args().nth(1).context("game directory")?);
    let specs_dir = PathBuf::from(env::args().nth(2).unwrap_or_else(|| "evidence/m24/constraint-solver-prototype/generated-specs".into()));
    let out_dir = PathBuf::from(env::args().nth(3).unwrap_or_else(|| "evidence/m25/constraint-kernel-layer1".into()));
    let only = env::args().nth(4);
    let extra_spec = env::args().nth(5);
    let repair_only = env::var_os("M25_REPAIR").is_some();
    let composed_only = env::var_os("M26_COMPOSED").is_some();
    fs::create_dir_all(&out_dir)?;
    let store = store::load_model_store(&game_dir)?;
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&store, &mut vocab);
    let db = items::build_item_db(&store, &mut vocab);
    let devdb = devotions::build_devotion_db(&store, &mut vocab);
    let mut evaluator = evaluator(&trees, &db, &vocab, &devdb);
    evaluator.cache.enable_work_meter();
    let domains = domains(&db);
    let validator = BuildValidator::new(&trees, &db, devotions::DevotionRules::new(&devdb.constellations, &devdb.affinity, &devdb.names));
    let constraints = BuildConstraints::ultimate();
    let mut specs: Vec<_> = fs::read_dir(&specs_dir)?.filter_map(Result::ok).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter(|p| p.file_name().and_then(|x| x.to_str()).is_some_and(|x| x.ends_with("-L1.json")))
        .collect();
    if let Some(path) = extra_spec.as_deref() {
        specs.push(PathBuf::from(path));
    }
    if let Some(only) = &only {
        specs.retain(|p| p.file_name().and_then(|x| x.to_str()).is_some_and(|x| x.starts_with(only)));
    }
    if repair_only {
        specs.retain(|p| p.file_name().and_then(|x| x.to_str()).is_some_and(|x| x == "grenado-real-L1.json"));
    }
    specs.sort();
    let mut rows = Vec::new();
    for path in specs {
        let id = path.file_name().and_then(|x| x.to_str()).unwrap_or_default().strip_suffix("-L1.json")
            .map(str::to_owned).or_else(|| path.file_stem().and_then(|x| x.to_str()).map(str::to_owned)).unwrap_or_default();
        let spec: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        let template = parse_build(&spec)?;
        let source_non_modeled_sha256 = non_modeled_hash(&template);
        let character = CharConfig::from_allocations(template.level, template.attributes, template.mastery);
        // Grenado is also run with a non-trivial frozen-relic/change-budget
        // policy. This is an independent production policy control; the
        // synthetic 32-cell cases remain fixed-masteries-only coverage.
        let restricted = id == "grenado-real";
        let policy = policy_for(&template, restricted, &trees, &db, &devdb)?;
        let baseline = restricted.then_some(&template);
        if composed_only {
            if id != "grenado-real" {
                continue;
            }
            for (label, selected) in [
                (
                    "grenado-mainhand-offhand",
                    BTreeSet::from([Slot::MainHand, Slot::OffHand]),
                ),
                (
                    "grenado-head-shoulders-chest-hands",
                    BTreeSet::from([Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Hands]),
                ),
            ] {
                let mut composed_policy = policy.clone();
                composed_policy.change_budgets.max_gear_base_changes =
                    Some(selected.len() as u32);
                let candidates = selected
                    .iter()
                    .filter_map(|slot| domains.get(slot).cloned().map(|c| (*slot, c)))
                    .collect::<BTreeMap<_, _>>();
                if candidates.len() != selected.len() {
                    bail!("{label}: missing candidate domain");
                }
                let config = SearchConfig {
                    classes: template.classes,
                    main_skill: template.main_skill.clone(),
                    level: template.level,
                    constraints: constraints.clone(),
                    attribute_budget: Some(109),
                    policy: Some(composed_policy),
                    ..Default::default()
                };
                let engine = SearchEngine::new(fresh_evaluator(&trees, &db, &vocab, &devdb), config);
                let request = ComposedGearRepairRequest {
                    baseline: &template,
                    free_slots: selected.clone(),
                    candidates,
                    stages: gd_search::constraint_kernel::CompositionStages {
                        addons: true,
                        attributes: true,
                        skills: true,
                    },
                    limits: SolveLimits::default(),
                    min_base_changes: Some(selected.len() as u32),
                    max_base_changes: Some(selected.len() as u32),
                };
                let started = Instant::now();
                let outcome = engine.repair_gear_slots_composed(&request);
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                let work = engine.work_snapshot();
                match outcome {
                    ComposedGearRepairOutcome::Repaired(repaired) => {
                        let changed = repaired
                            .changed_slots
                            .iter()
                            .map(|slot| slot.name())
                            .collect::<Vec<_>>();
                        println!(
                            "composition={label} status=repaired total_ms={elapsed_ms:.3} changed_slots={changed:?} stages_run={:?} gates=all-authoritative-pass model=kernel-telemetry-not-exposed work={work:?}",
                            repaired.stages_run
                        );
                    }
                    ComposedGearRepairOutcome::Failed(failure) => {
                        let kind = match &failure {
                            ComposedGearRepairFailure::Kernel { .. } => "kernel",
                            ComposedGearRepairFailure::StageNotPermitted { .. } => "stage_not_permitted",
                            ComposedGearRepairFailure::StageFailure { .. } => "stage_failure",
                            ComposedGearRepairFailure::FinalAuthoritativeRejection { .. } => {
                                "final_authoritative_rejection"
                            }
                        };
                        bail!(
                            "composition={label} status={kind} total_ms={elapsed_ms:.3} failure={failure:?} work={work:?}"
                        );
                    }
                }
            }
            return Ok(());
        }
        if repair_only {
            let mut repair_policy = policy.clone();
            repair_policy.change_budgets.max_gear_base_changes = Some(1);
            let head_domain = domains
                .get(&Slot::Head)
                .cloned()
                .context("real Grenado has no Head candidate domain")?;
            println!("repair=grenado-real candidate_census slot=Head player_usable_paths={}", head_domain.0.len());
            evaluator.cache.clear();
            evaluator.cache.reset_work_meter().map_err(|error| anyhow::anyhow!(error))?;
            let request = RestrictedRepairRequest {
                baseline: &template,
                free_slots: BTreeSet::from([Slot::Head]),
                candidates: BTreeMap::from([(Slot::Head, head_domain)]),
                policy: Some(&repair_policy),
                constraints: &constraints,
                evaluator: &evaluator,
                character: &character,
                validator: &validator,
                limits: SolveLimits::default(),
                min_base_changes: None,
                max_base_changes: Some(1),
            };
            let started = Instant::now();
            let mut kernel = ConstraintKernel::new(HighsBackend::new());
            let outcome = kernel.repair(&request);
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            let work = evaluator.cache.work_snapshot();
            match outcome {
                RepairOutcome::Repaired(value) => {
                    let changed = value.changed_slots.iter().map(|slot| slot.slot.name()).collect::<Vec<_>>();
                    println!("repair=grenado-real status=repaired total_ms={elapsed_ms:.3} backend_ms={} changed_slots={changed:?} model={:?} gates={{complete:{},validator:{},policy:{},requirements:{},constraint_report:{},set_parity:{}}} work={{repair_requests:{},model_builds:{},solve_requests:{},translations:{},infeasible:{},limits:{},backend_failures:{},completeness:{},validator:{},policy:{},requirements:{},constraint_report:{},set_parity:{}}}",
                        value.telemetry.backend_telemetry.wall_time_ms,
                        value.telemetry.model,
                        value.gates.complete, value.gates.validator, value.gates.policy,
                        value.gates.requirements, value.gates.constraint_report, value.gates.set_parity,
                        work.kernel_repair_requests, work.kernel_model_builds, work.kernel_solve_requests,
                        work.kernel_translations, work.kernel_infeasible, work.kernel_limits,
                        work.kernel_backend_failures, work.kernel_completeness_gates,
                        work.kernel_validator_gates, work.kernel_policy_gates,
                        work.kernel_requirement_gates, work.kernel_constraint_report_gates,
                        work.kernel_set_parity_checks);
                }
                RepairOutcome::Infeasible { diagnostics, telemetry } => println!("repair=grenado-real status=infeasible total_ms={elapsed_ms:.3} backend_ms={} diagnostics={}:{} work={work:?}", telemetry.backend_telemetry.wall_time_ms, diagnostics.code, diagnostics.message),
                RepairOutcome::Limit { diagnostics, telemetry } => println!("repair=grenado-real status=limit total_ms={elapsed_ms:.3} backend_ms={} diagnostics={}:{} work={work:?}", telemetry.backend_telemetry.wall_time_ms, diagnostics.code, diagnostics.message),
                RepairOutcome::BackendFailure { diagnostics, telemetry } => println!("repair=grenado-real status=backend_failure total_ms={elapsed_ms:.3} backend_ms={} diagnostics={}:{} work={work:?}", telemetry.backend_telemetry.wall_time_ms, diagnostics.code, diagnostics.message),
                other => bail!("real Grenado restricted repair did not produce a backend outcome: {other:?}"),
            }
            return Ok(());
        }
        eprintln!("layer1 acceptance: starting {id}");
        // The authoritative constraint report populates evaluator caches.
        // Clear them between independent acceptance cases so the cohort
        // measures each case independently and does not grow unboundedly.
        evaluator.cache.clear();
        evaluator
            .cache
            .reset_work_meter()
            .map_err(|error| anyhow::anyhow!(error))?;
        let started = Instant::now();
        let request = gd_search::constraint_kernel::Layer1ServiceRequest {
            template: template.clone(),
            candidates: domains.clone(), fixed: BTreeMap::new(), preserve_all: BTreeSet::new(), policy: Some(&policy),
            baseline, constraints: &constraints, evaluator: &evaluator, character: &character,
            validator: &validator, limits: SolveLimits::default(),
        };
        let mut kernel = ConstraintKernel::new(HighsBackend::new());
        let outcome = kernel.solve(&request);
        eprintln!("layer1 acceptance: finished {id}");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let work = evaluator.cache.work_snapshot();
        let (status, model, backend_ms, gates, mut mismatch, translated_non_modeled_sha256) = match outcome {
            Layer1Outcome::Validated(v) => ("solved", Some(v.telemetry.model), v.telemetry.backend_telemetry.wall_time_ms, json!({
                "complete": v.gates.complete, "validator": v.gates.validator, "policy": v.gates.policy,
                "requirements": v.gates.requirements, "constraint_report": v.gates.constraint_report,
                "set_parity": v.gates.set_parity
            }), Value::String("none".into()), Some(non_modeled_hash(&v.build))),
            Layer1Outcome::Infeasible { diagnostics, telemetry } => ("infeasible", Some(telemetry.model), telemetry.backend_telemetry.wall_time_ms, Value::Null, Value::String(format!("{}: {}", diagnostics.code, diagnostics.message)), None),
            Layer1Outcome::Limit { diagnostics, telemetry } => ("limit", Some(telemetry.model), telemetry.backend_telemetry.wall_time_ms, Value::Null, Value::String(format!("{}: {}", diagnostics.code, diagnostics.message)), None),
            Layer1Outcome::BackendFailure { diagnostics, telemetry } => ("backend_failure", Some(telemetry.model), telemetry.backend_telemetry.wall_time_ms, Value::Null, Value::String(format!("{}: {}", diagnostics.code, diagnostics.message)), None),
            Layer1Outcome::AuthoritativeRejection { error, gates, build, .. } => ("authoritative_rejection", None, 0, json!({
                "complete": gates.complete, "validator": gates.validator, "policy": gates.policy,
                "requirements": gates.requirements, "constraint_report": gates.constraint_report,
                "set_parity": gates.set_parity
            }), Value::String(error.to_string()), Some(non_modeled_hash(&build))),
            Layer1Outcome::TranslationFailure { error, .. } => ("translation_failure", None, 0, Value::Null, Value::String(error.to_string()), None),
            Layer1Outcome::InvalidRequest { error } => ("invalid_request", None, 0, Value::Null, Value::String(error.to_string()), None),
        };
        let unchanged = translated_non_modeled_sha256.as_deref() == Some(source_non_modeled_sha256.as_str());
        if translated_non_modeled_sha256.is_some() && !unchanged {
            mismatch = Value::String("NON_MODELED_STATE_CHANGED".into());
            assert!(unchanged, "{id}: solver translation changed a non-modeled domain");
        }
        let (kind, category) = categories(&id);
        rows.push(json!({
            "case": id, "kind": kind, "category": category, "status": status,
            "model": model.map(|m| json!({"variables": m.variables, "rows": m.rows, "nonzeros": m.nonzeros})),
            "backend_wall_ms": backend_ms, "total_wall_ms": elapsed_ms, "gates": gates,
            "source_non_modeled_sha256": source_non_modeled_sha256,
            "translated_non_modeled_sha256": translated_non_modeled_sha256,
            "non_modeled_state_unchanged": unchanged,
            "policy_restriction": restricted.then_some("relic_base_and_affixes_frozen;max_gear_base_changes=0"),
            "mismatch": mismatch, "work": work
        }));
    }
    fs::write(out_dir.join("cases.json"), serde_json::to_vec_pretty(&rows)?)?;
    let mut csv = String::from("case,kind,category,status,variables,rows,nonzeros,backend_wall_ms,total_wall_ms,complete,validator,policy,requirements,constraint_report,set_parity,mismatch,non_modeled_state_unchanged,source_non_modeled_sha256,translated_non_modeled_sha256,policy_restriction,kernel_model_builds,kernel_solve_requests,kernel_infeasible,kernel_limits,kernel_backend_failures,kernel_translations\n");
    for row in &rows {
        let model = row.get("model").and_then(Value::as_object);
        let gates = row.get("gates").and_then(Value::as_object);
        let work = row.get("work").and_then(Value::as_object);
        let field = |obj: Option<&serde_json::Map<String, Value>>, key: &str| obj.and_then(|o| o.get(key)).map_or_else(|| "".into(), Value::to_string);
        let text = |obj: Option<&serde_json::Map<String, Value>>, key: &str| obj.and_then(|o| o.get(key)).and_then(Value::as_str).unwrap_or("").to_owned();
        let values = [text(row.as_object(), "case"), text(row.as_object(), "kind"), text(row.as_object(), "category"), text(row.as_object(), "status"), field(model, "variables"), field(model, "rows"), field(model, "nonzeros"), field(row.as_object(), "backend_wall_ms"), field(row.as_object(), "total_wall_ms"), field(gates, "complete"), field(gates, "validator"), field(gates, "policy"), field(gates, "requirements"), field(gates, "constraint_report"), field(gates, "set_parity"), text(row.as_object(), "mismatch"), field(row.as_object(), "non_modeled_state_unchanged"), text(row.as_object(), "source_non_modeled_sha256"), text(row.as_object(), "translated_non_modeled_sha256"), text(row.as_object(), "policy_restriction"), field(work, "kernel_model_builds"), field(work, "kernel_solve_requests"), field(work, "kernel_infeasible"), field(work, "kernel_limits"), field(work, "kernel_backend_failures"), field(work, "kernel_translations")];
        csv.push_str(&values.iter().map(|v| csv_cell(v)).collect::<Vec<_>>().join(",")); csv.push('\n');
    }
    fs::write(out_dir.join("cases.csv"), csv)?;
    let solved = rows.iter().filter(|r| r["status"] == "solved").count();
    let all_gates = rows.iter().filter(|r| r["status"] == "solved" && r["gates"].as_object().is_some_and(|g| g.values().all(|x| x.as_bool() == Some(true)))).count();
    println!("{} cases; {} solved; {} passed all authoritative gates", rows.len(), solved, all_gates);
    if only.is_none() && (solved != rows.len() || all_gates != rows.len()) { bail!("Layer-1 acceptance failed; inspect {}", out_dir.display()); }
    Ok(())
}
