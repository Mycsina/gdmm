//! Study-only feasibility normalizer for the M27 Family C source.

use anyhow::{Context, Result, bail};
use gd_evaluator::{
    build::{Evaluator, fold_build_base},
    quality::{BuildConstraints, ConstraintReport},
};
use gd_model::{
    build_policy::{
        self, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SkillPin, SkillPinKind, UserPolicy,
    },
    build_spec::{Build, DevotionSet, GearChoice, SkillPoints},
    charsheet::CharConfig,
    devotions,
    items::{self, ItemDb, SLOTS, Slot},
    skills, store,
    validation::{BuildValidator, Severity},
    vocab::StatVocab,
};
use gd_search::archive::build_spec_json;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
};

fn slot(name: &str) -> Result<Slot> {
    SLOTS
        .iter()
        .find(|s| s.name().eq_ignore_ascii_case(name))
        .copied()
        .with_context(|| format!("unknown slot {name:?}"))
}

fn ints<const N: usize>(v: Option<&Value>, key: &str) -> Result<[u16; N]> {
    let Some(v) = v else {
        return Ok([0; N]);
    };
    let a = v
        .as_array()
        .with_context(|| format!("{key} must be an array"))?;
    if a.len() != N {
        bail!("{key} must have {N} entries");
    }
    let mut out = [0; N];
    for (i, x) in a.iter().enumerate() {
        out[i] = x.as_u64().with_context(|| format!("{key}[{i}]"))? as u16;
    }
    Ok(out)
}

fn parse_build(spec: &Value) -> Result<Build> {
    let mut build = Build {
        level: spec.get("level").and_then(Value::as_u64).unwrap_or(100) as u32,
        classes: ints::<2>(spec.get("classes"), "classes")?.map(|x| x as u8),
        mastery: ints::<2>(spec.get("mastery"), "mastery")?,
        attributes: ints::<3>(spec.get("attributes"), "attributes")?,
        skills: SkillPoints::default(),
        devotions: DevotionSet::default(),
        gear: GearChoice::default(),
        main_skill: spec
            .get("main_skill")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ..Build::default()
    };
    if let Some(xs) = spec.get("skills").and_then(Value::as_object) {
        for (p, n) in xs {
            build
                .skills
                .points
                .insert(p.clone(), n.as_u64().context("skill rank")? as u8);
        }
    }
    if let Some(xs) = spec.get("devotion_stars").and_then(Value::as_array) {
        build.devotions.stars = xs
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    if let Some(xs) = spec.get("devotions").and_then(Value::as_array) {
        build.devotions.constellations = xs
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    build.devotions.points_spent = spec
        .get("devotion_points_spent")
        .and_then(Value::as_u64)
        .unwrap_or(build.devotions.stars.len() as u64) as u32;
    if let Some(rolls) = spec.get("rolls") {
        build.rolls = serde_json::from_value(rolls.clone()).context("roll seeds")?;
    }
    for (name, raw) in spec
        .get("gear")
        .and_then(Value::as_object)
        .context("gear object")?
    {
        let s = slot(name)?;
        let obj = raw.as_object();
        let item = obj
            .and_then(|o| o.get("item"))
            .or(Some(raw))
            .and_then(Value::as_str)
            .context("gear item")?;
        build.gear.items.insert(s, item.to_owned());
        if let Some(obj) = obj {
            for (key, dst) in [
                ("prefix", &mut build.gear.prefix),
                ("suffix", &mut build.gear.suffix),
                ("component", &mut build.gear.component),
                ("augment", &mut build.gear.augment),
            ] {
                if let Some(v) = obj.get(key).and_then(Value::as_str) {
                    dst.insert(s, v.to_owned());
                }
            }
            if s == Slot::Relic
                && let Some(v) = obj.get("relic_bonus").and_then(Value::as_str)
            {
                build.gear.relic_bonus = Some(v.to_owned());
            }
        }
    }
    Ok(build)
}

fn evaluator<'a>(
    trees: &'a [skills::ClassTree],
    db: &'a ItemDb,
    vocab: &'a StatVocab,
    dev: &'a devotions::DevotionDb,
    fingerprint: u64,
) -> Evaluator<'a> {
    let mut ev = Evaluator {
        trees,
        items: db,
        vocab,
        constellations: &dev.constellations,
        star_stats: &dev.star_stats,
        affinity: &dev.affinity,
        devotion_names: &dev.names,
        procs: &dev.procs,
        sets: &db.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: fingerprint,
        hash_values: HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

fn compile_policy(
    build: &Build,
    trees: &[skills::ClassTree],
    db: &ItemDb,
    dev: &devotions::DevotionDb,
) -> Result<CompiledBuildPolicy> {
    let main = build.main_skill.clone().context("main skill")?;
    let user = UserPolicy {
        masteries: MasteryPolicy::Fixed(build.classes),
        skills: gd_model::build_policy::SkillPolicy {
            pins: vec![SkillPin {
                skill: main,
                kind: SkillPinKind::Minimum(1),
            }],
            frozen_to_baseline: false,
        },
        ..Default::default()
    };
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: None,
            trees,
            items: db,
            devotions: dev,
        },
    )
    .map_err(|e| anyhow::anyhow!("policy compile: {e:?}"))
}

fn gates(
    build: &Build,
    trees: &[skills::ClassTree],
    db: &ItemDb,
    dev: &devotions::DevotionDb,
    policy: &CompiledBuildPolicy,
    ev: &Evaluator<'_>,
    target: &gd_model::damage::TargetProfile,
    constraints: &BuildConstraints,
) -> Value {
    let validator = BuildValidator::new(
        trees,
        db,
        devotions::DevotionRules::new(&dev.constellations, &dev.affinity, &dev.names),
    );
    let structural = validator
        .validate(build)
        .into_iter()
        .filter(|v| v.severity == Severity::Error)
        .map(|v| v.to_string())
        .collect::<Vec<_>>();
    let policy_report = policy.validate(build, db, trees, &dev.constellations);
    let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let mut requirements = build
        .gear
        .items
        .iter()
        .map(|(s, p)| {
            let ok = db
                .by_path
                .get(p)
                .and_then(|&id| db.items.get(id as usize))
                .is_some_and(|item| {
                    let mut without = build.clone();
                    without.gear.items.remove(s);
                    let (base, _, _) = fold_build_base(ev, &without, &cfg);
                    gd_search::search::item_requirements_met(item, &base, ev.vocab, build.level)
                });
            json!({"slot":s.name(),"item":p,"ok":ok})
        })
        .collect::<Vec<_>>();
    requirements.sort_by(|a, b| a["slot"].as_str().cmp(&b["slot"].as_str()));
    let result = ev.evaluate(build, build.main_skill.as_deref(), &target.resists, &cfg);
    let report: ConstraintReport = constraints.evaluate(&result);
    json!({"structural":{"ok":structural.is_empty(),"errors":structural},"policy":{"ok":policy_report.feasible(),"violations":policy_report.violations.iter().map(ToString::to_string).collect::<Vec<_>>()},"loadout":{"ok":items::loadout_legal(db, &build.gear.items)},"requirements":{"ok":requirements.iter().all(|x| x["ok"] == true),"items":requirements},"constraints":{"ok":report.feasible,"violation_count":report.violation_count,"deficits":report.resistance_deficits,"effective_resists":report.effective_resists},"canonical_hash":ev.build_hash(build),"mastery":build.mastery})
}

fn digest(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(fs::read(path)?);
    Ok(format!("{:x}", h.finalize()))
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let game = PathBuf::from(args.next().context("game dir")?);
    let source = PathBuf::from(args.next().context("source spec")?);
    let out = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "evidence/m27/family-c-repair".into()),
    );
    fs::create_dir_all(&out)?;
    let store = store::load_model_store(&game)?;
    let fingerprint_text = store.provenance.fingerprint();
    let fingerprint = gd_evaluator::hashes::hash_str(0, &fingerprint_text);
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&store, &mut vocab);
    let mut db = items::build_item_db(&store, &mut vocab);
    db.augments.sort_by(|a, b| a.path.cmp(&b.path));
    db.components.sort_by(|a, b| a.path.cmp(&b.path));
    db.augment_by_path = db
        .augments
        .iter()
        .enumerate()
        .map(|(i, x)| (x.path.clone(), i as u32))
        .collect();
    db.component_by_path = db
        .components
        .iter()
        .enumerate()
        .map(|(i, x)| (x.path.clone(), i as u32))
        .collect();
    let dev = devotions::build_devotion_db(&store, &mut vocab);
    let target = gd_search::bench::full_scale_grenado_definition().target;
    let constraints = BuildConstraints::ultimate();
    let source_json: Value = serde_json::from_str(&fs::read_to_string(&source)?)?;
    let baseline = parse_build(&source_json)?;
    let policy = compile_policy(&baseline, &trees, &db, &dev)?;
    let ev = evaluator(&trees, &db, &vocab, &dev, fingerprint);
    let before = gates(
        &baseline,
        &trees,
        &db,
        &dev,
        &policy,
        &ev,
        &target,
        &constraints,
    );
    eprintln!("baseline gates: {}", serde_json::to_string(&before)?);
    let mut alternatives = Vec::<(Build, Value)>::new();
    let mut tested = 0usize;
    let mut relevant = 0usize;
    for &s in SLOTS {
        let Some(item_path) = baseline.gear.items.get(&s) else {
            continue;
        };
        let Some(&id) = db.by_path.get(item_path) else {
            continue;
        };
        let Some(base_item) = db.items.get(id as usize) else {
            continue;
        };
        for (kind, pool) in [("component", &db.components), ("augment", &db.augments)] {
            for addon in pool.iter().filter(|a| {
                a.reqs[0] <= baseline.level
                    && a.augment_slots
                        .iter()
                        .any(|(flag, enabled)| *enabled && items::flag_matches_slot(flag, s))
            }) {
                tested += 1;
                let mut candidate = baseline.clone();
                let old = if kind == "component" {
                    candidate.gear.component.get(&s).cloned()
                } else {
                    candidate.gear.augment.get(&s).cloned()
                };
                if old.as_deref() == Some(addon.path.as_str()) {
                    continue;
                }
                if !addon.stats.iter().any(|(i, v)| {
                    *v != 0.0 && ev.vocab.name(*i).to_ascii_lowercase().contains("pierce")
                }) {
                    continue;
                }
                relevant += 1;
                if kind == "component" {
                    candidate.gear.component.insert(s, addon.path.clone());
                } else {
                    candidate.gear.augment.insert(s, addon.path.clone());
                }
                let report = gates(
                    &candidate,
                    &trees,
                    &db,
                    &dev,
                    &policy,
                    &ev,
                    &target,
                    &constraints,
                );
                if report["structural"]["ok"] == true
                    && report["policy"]["ok"] == true
                    && report["loadout"]["ok"] == true
                    && report["requirements"]["ok"] == true
                    && report["constraints"]["ok"] == true
                {
                    alternatives.push((candidate, json!({"slot":s.name(),"field":kind,"before":old,"after":addon.path,"name":addon.name,"effective_pierce":report["constraints"]["effective_resists"][1]})));
                }
            }
        }
        let _ = base_item;
    }
    if alternatives.is_empty() {
        bail!(
            "no one-attachment feasibility repair found after testing {tested} applicable candidates ({relevant} relevant resistance candidates)"
        );
    }
    alternatives.sort_by(|(a, da), (b, db)| {
        let ap = da["effective_pierce"].as_f64().unwrap_or(f64::INFINITY);
        let bp = db["effective_pierce"].as_f64().unwrap_or(f64::INFINITY);
        ap.total_cmp(&bp)
            .then_with(|| {
                serde_json::to_string(da)
                    .unwrap_or_default()
                    .cmp(&serde_json::to_string(db).unwrap_or_default())
            })
            .then_with(|| ev.build_hash(a).cmp(&ev.build_hash(b)))
    });
    let minimum_pierce = alternatives[0].1["effective_pierce"]
        .as_f64()
        .expect("effective Pierce");
    let minimal = alternatives
        .iter()
        .filter(|(_, d)| {
            (d["effective_pierce"].as_f64().unwrap_or(f64::INFINITY) - minimum_pierce).abs()
                < f64::EPSILON
        })
        .map(|(_, d)| d)
        .collect::<Vec<_>>();
    let (chosen, mut delta) = alternatives[0].clone();
    let after = gates(
        &chosen,
        &trees,
        &db,
        &dev,
        &policy,
        &ev,
        &target,
        &constraints,
    );
    let mut spec = build_spec_json(&chosen, &target);
    spec.as_object_mut()
        .expect("build spec object")
        .insert("rolls".to_owned(), serde_json::to_value(&chosen.rolls)?);
    delta.as_object_mut().expect("delta object").insert(
        "source_rolls_preserved".to_owned(),
        Value::Bool(baseline.rolls == chosen.rolls),
    );
    fs::write(
        out.join("family-c-repaired.json"),
        serde_json::to_vec_pretty(&spec)?,
    )?;
    let source_save = out.join("source/family-c-player.gdc");
    fs::write(
        out.join("family-c-repair-result.json"),
        serde_json::to_vec_pretty(
            &json!({"label":"REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED","source_save":"source/family-c-player.gdc","source_save_sha256":digest(&source_save)?,"source_spec":source.display().to_string(),"source_spec_sha256":digest(&source)?,"source_build_hash":before["canonical_hash"],"repaired_build_hash":after["canonical_hash"],"data_fingerprint":fingerprint_text,"before":before,"after":after,"source_roll_count":baseline.rolls.len(),"repaired_roll_count":chosen.rolls.len(),"repaired_rolls_equal_source":baseline.rolls == chosen.rolls,"tested_applicable_addons":tested,"relevant_resistance_candidates":relevant,"base_changes":0,"attachment_changes":1,"structurally_minimal_feasible_one_attachment_count":alternatives.len(),"selected_optimum_alternative_count":minimal.len(),"alternative_count":minimal.len(),"minimal_effective_pierce":minimum_pierce,"selected_delta":delta,"all_selected_optimum_alternatives":minimal,"all_structurally_minimal_alternatives":alternatives.iter().map(|(_,d)| d).collect::<Vec<_>>()}),
        )?,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"tested":tested,"relevant":relevant,"feasible_one_attachment_count":alternatives.len(),"minimal_effective_pierce":minimum_pierce,"minimal_alternative_count":minimal.len(),"selected":delta,"before":before,"after":after})
        )?
    );
    Ok(())
}
