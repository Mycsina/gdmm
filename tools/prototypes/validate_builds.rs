//! Prototype-only authoritative validation harness for M24-E2.
//!
//! This binary deliberately uses the workspace validator, policy compiler,
//! folded requirement predicate, and evaluator constraint report. It is not
//! part of a production crate and does not choose or rank builds.

use anyhow::{Context, Result, bail};
use gd_model::{build_policy, build_spec::{Build, DevotionSet, GearChoice, SkillPoints}, charsheet::CharConfig, devotions, items::{self, Slot}, skills, store, vocab::StatVocab, validation::{BuildValidator, Severity}};
use serde_json::{Value, json};
use std::{collections::HashMap, env, fs, path::Path};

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
        out[i] = x.as_u64().with_context(|| format!("{key}[{i}]"))? as u16;
    }
    Ok(out)
}

fn parse_build(spec: &Value) -> Result<Build> {
    let classes = ints::<2>(spec.get("classes"), "classes")?.map(|x| x as u8);
    let mastery = ints::<2>(spec.get("mastery"), "mastery")?;
    let attributes = ints::<3>(spec.get("attributes"), "attributes")?;
    let mut build = Build {
        level: spec.get("level").and_then(Value::as_u64).unwrap_or(100) as u32,
        classes, mastery, attributes,
        skills: SkillPoints::default(),
        devotions: DevotionSet::default(),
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
    let gear = spec.get("gear").and_then(Value::as_object).context("gear must be an object")?;
    for (name, raw) in gear {
        let s = slot(name)?;
        let obj = raw.as_object();
        let item = obj.and_then(|x| x.get("item")).or(Some(raw));
        let item = item.and_then(Value::as_str).context("gear item path")?;
        build.gear.items.insert(s, item.to_owned());
        if let Some(obj) = obj {
            for (key, dst) in [("prefix", &mut build.gear.prefix), ("suffix", &mut build.gear.suffix), ("augment", &mut build.gear.augment), ("component", &mut build.gear.component)] {
                if let Some(path) = obj.get(key).and_then(Value::as_str) { dst.insert(s, path.to_owned()); }
            }
        }
    }
    Ok(build)
}

fn evaluator<'a>(trees: &'a [skills::ClassTree], items: &'a items::ItemDb, vocab: &'a StatVocab, db: &'a devotions::DevotionDb) -> gd_evaluator::build::Evaluator<'a> {
    let mut ev = gd_evaluator::build::Evaluator {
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

fn main() -> Result<()> {
    let game_dir = env::args().nth(1).context("game directory")?;
    let spec_path = env::args().nth(2).context("spec JSON")?;
    let spec: Value = serde_json::from_str(&fs::read_to_string(&spec_path)?)?;
    let store = store::load_model_store(Path::new(&game_dir))?;
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&store, &mut vocab);
    let db = items::build_item_db(&store, &mut vocab);
    let devdb = devotions::build_devotion_db(&store, &mut vocab);
    let build = parse_build(&spec)?;

    let rules = devotions::DevotionRules::new(&devdb.constellations, &devdb.affinity, &devdb.names);
    let validator = BuildValidator::new(&trees, &db, rules);
    let violations = validator.validate(&build);
    let errors: Vec<String> = violations.iter().filter(|v| v.severity == Severity::Error).map(ToString::to_string).collect();
    let structural = errors.is_empty();

    // This is a compiled skeleton policy: class pair is fixed and its engine
    // skill is required. It is deliberately checked separately from game
    // legality and remains ordinary CompiledBuildPolicy machinery.
    let mut user = build_policy::UserPolicy { masteries: build_policy::MasteryPolicy::Fixed(build.classes), ..Default::default() };
    if let Some(skill) = &build.main_skill {
        user.skills.pins.push(build_policy::SkillPin { skill: skill.clone(), kind: build_policy::SkillPinKind::Minimum(1) });
    }
    let policy = build_policy::compile(&user, &build_policy::PolicyCompile { baseline: None, trees: &trees, items: &db, devotions: &devdb });
    let (policy_ok, policy_detail) = match policy {
        Ok(policy) => { let report = policy.validate(&build, &db, &trees, &devdb.constellations); (report.feasible(), report.violations.iter().map(ToString::to_string).collect::<Vec<_>>()) }
        Err(e) => (false, vec![format!("compile: {e:?}")]),
    };

    let ev = evaluator(&trees, &db, &vocab, &devdb);
    let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let (base, _, _) = gd_evaluator::build::fold_build_base(&ev, &build, &cfg);
    let mut set_before = vec![0.0; vocab.len()];
    let mut set_after = vec![0.0; vocab.len()];
    gd_model::charsheet::fold_character(&mut set_before, &vocab, &cfg);
    ev.fold_gear(&mut set_before, &mut vec![0.0; vocab.len()], &build);
    set_after.clone_from(&set_before);
    ev.fold_sets(&mut set_after, &mut vec![0.0; vocab.len()], &build);
    let mut active_sets = Vec::new();
    let mut set_mismatches = Vec::new();
    for (path, set) in &db.sets {
        let count = set.members.iter().filter(|member| build.gear.items.values().any(|equipped| equipped == *member)).count();
        if count == 0 { continue; }
        let Some(tier) = set.stats.get(count.saturating_sub(1)) else { continue; };
        active_sets.push(json!({"set": path, "count": count, "tier": count}));
        for &(idx, expected) in tier {
            let actual = set_after.get(idx as usize).copied().unwrap_or(0.0) - set_before.get(idx as usize).copied().unwrap_or(0.0);
            if (actual - expected).abs() > 0.001 { set_mismatches.push(json!({"set": path, "stat": vocab.name(idx), "expected": expected, "actual": actual})); }
        }
    }
    let requirement_results: Vec<Value> = build.gear.items.iter().map(|(s, path)| {
        let ok = db.by_path.get(path).and_then(|&id| db.items.get(id as usize)).is_some_and(|item| gd_search::search::item_requirements_met(item, &base, &vocab, build.level));
        json!({"slot": s.name(), "item": path, "ok": ok})
    }).collect();
    let requirements_ok = requirement_results.iter().all(|x| x["ok"].as_bool() == Some(true));

    let enemy = [0.0_f32; gd_model::damage::N_TYPES];
    let result = ev.evaluate(&build, build.main_skill.as_deref(), &enemy, &cfg);
    let constraints = gd_evaluator::quality::BuildConstraints::ultimate().evaluate(&result);
    let report = json!({
        "context": spec.get("context").cloned().unwrap_or(Value::Null),
        "structural_validator": {"ok": structural, "errors": errors, "warnings": violations.iter().filter(|v| v.severity == Severity::Warning).map(ToString::to_string).collect::<Vec<_>>()},
        "policy": {"ok": policy_ok, "violations": policy_detail},
        "requirements": {"ok": requirements_ok, "items": requirement_results},
        "set_tier_parity": {"ok": set_mismatches.is_empty(), "active_sets": active_sets, "mismatches": set_mismatches},
        "constraint_report": {"ok": constraints.feasible, "violation_count": constraints.violation_count, "effective_resists": constraints.effective_resists, "deficits": constraints.resistance_deficits},
        "all_gates": structural && policy_ok && requirements_ok && constraints.feasible && set_mismatches.is_empty(),
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
