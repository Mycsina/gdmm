//! M27 preflight: materialize three nominal, current-data Grenado starts.
//!
//! This helper only parses, validates, hashes, and (for one source) invokes
//! the production composed feasibility repair API. It never calls SearchEngine::run.

use anyhow::{Context, Result, bail};
use gd_evaluator::{build::Evaluator, quality::{BuildConstraints, ConstraintReport}};
use gd_model::{build_policy::{self, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SkillPin, SkillPinKind, UserPolicy}, build_spec::{Build, DevotionSet, GearChoice, SkillPoints}, charsheet::CharConfig, devotions, items::{self, ItemDb, Slot, SLOTS}, skills, store, validation::{BuildValidator, Severity}, vocab::StatVocab};
use gd_search::{archive::build_spec_json, constraint_kernel::{CompositionStages, Layer1Candidates}, search::{ComposedGearRepairOutcome, ComposedGearRepairRequest, SearchConfig, SearchEngine}};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, env, fs, path::PathBuf};

fn slot(name: &str) -> Result<Slot> {
    SLOTS.iter().find(|s| s.name().eq_ignore_ascii_case(name)).copied().with_context(|| format!("unknown slot {name:?}"))
}

fn ints<const N: usize>(v: Option<&Value>, key: &str) -> Result<[u16; N]> {
    let Some(v) = v else { return Ok([0; N]); };
    let a = v.as_array().with_context(|| format!("{key} must be an array"))?;
    if a.len() != N { bail!("{key} must have {N} entries"); }
    let mut out = [0; N];
    for (i, x) in a.iter().enumerate() { out[i] = x.as_u64().with_context(|| format!("{key}[{i}"))? as u16; }
    Ok(out)
}

pub fn parse_build(spec: &Value) -> Result<Build> {
    let mut build = Build { level: spec.get("level").and_then(Value::as_u64).unwrap_or(100) as u32, classes: ints::<2>(spec.get("classes"), "classes")?.map(|x| x as u8), mastery: ints::<2>(spec.get("mastery"), "mastery")?, attributes: ints::<3>(spec.get("attributes"), "attributes")?, skills: SkillPoints::default(), devotions: DevotionSet::default(), gear: GearChoice::default(), main_skill: spec.get("main_skill").and_then(Value::as_str).map(str::to_owned), ..Build::default() };
    if let Some(xs) = spec.get("skills").and_then(Value::as_object) { for (p, n) in xs { build.skills.points.insert(p.clone(), n.as_u64().context("skill rank")? as u8); } }
    if let Some(xs) = spec.get("devotion_stars").and_then(Value::as_array) { build.devotions.stars = xs.iter().filter_map(Value::as_str).map(str::to_owned).collect(); }
    if let Some(xs) = spec.get("devotions").and_then(Value::as_array) { build.devotions.constellations = xs.iter().filter_map(Value::as_str).map(str::to_owned).collect(); }
    if let Some(obj) = spec.get("devotions").and_then(Value::as_object) {
        build.devotions.constellations = obj.get("constellations").and_then(Value::as_array).map(|xs| xs.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        build.devotions.stars = obj.get("stars").and_then(Value::as_array).map(|xs| xs.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    }
    build.devotions.points_spent = spec.get("devotion_points_spent").and_then(Value::as_u64).or_else(|| spec.get("devotions").and_then(Value::as_object).and_then(|o| o.get("points_spent")).and_then(Value::as_u64)).unwrap_or(build.devotions.stars.len() as u64) as u32;
    for (name, raw) in spec.get("gear").and_then(Value::as_object).context("gear object")? {
        let s = slot(name)?; let obj = raw.as_object();
        let item = obj.and_then(|o| o.get("item")).or(Some(raw)).and_then(Value::as_str).context("gear item")?;
        build.gear.items.insert(s, item.to_owned());
        if let Some(obj) = obj { for (key, dst) in [("prefix", &mut build.gear.prefix), ("suffix", &mut build.gear.suffix), ("component", &mut build.gear.component), ("augment", &mut build.gear.augment)] { if let Some(v) = obj.get(key).and_then(Value::as_str) { dst.insert(s, v.to_owned()); } } if s == Slot::Relic && let Some(v) = obj.get("relic_bonus").and_then(Value::as_str) { build.gear.relic_bonus = Some(v.to_owned()); } }
    }
    Ok(build)
}

pub fn evaluator<'a>(trees: &'a [skills::ClassTree], db: &'a ItemDb, vocab: &'a StatVocab, dev: &'a devotions::DevotionDb, fingerprint: u64) -> Evaluator<'a> {
    let mut ev = Evaluator { trees, items: db, vocab, constellations: &dev.constellations, star_stats: &dev.star_stats, affinity: &dev.affinity, devotion_names: &dev.names, procs: &dev.procs, sets: &db.sets, skill_index: Default::default(), item_sets: Default::default(), refs: Default::default(), sheet_refs: gd_model::charsheet::sheet_refs(vocab), roll_mode: gd_model::rolls::RollMode::Nominal, imported_slot_rolls: Default::default(), data_fingerprint: fingerprint, hash_values: HashMap::new(), cache: Default::default(), bonus_cache: Default::default() };
    ev.build_index(); ev
}

pub fn policy(build: &Build, trees: &[skills::ClassTree], db: &ItemDb, dev: &devotions::DevotionDb) -> Result<CompiledBuildPolicy> {
    let main = build.main_skill.clone().context("main skill")?;
    let user = UserPolicy { masteries: MasteryPolicy::Fixed(build.classes), skills: gd_model::build_policy::SkillPolicy { pins: vec![SkillPin { skill: main, kind: SkillPinKind::Minimum(1) }], frozen_to_baseline: false }, ..Default::default() };
    build_policy::compile(&user, &PolicyCompile { baseline: None, trees, items: db, devotions: dev }).map_err(|e| anyhow::anyhow!("policy compile: {e:?}"))
}

pub fn gates(build: &Build, trees: &[skills::ClassTree], db: &ItemDb, dev: &devotions::DevotionDb, policy: &CompiledBuildPolicy, ev: &Evaluator<'_>, target: &gd_model::damage::TargetProfile, constraints: &BuildConstraints) -> Result<Value> {
    let rules = devotions::DevotionRules::new(&dev.constellations, &dev.affinity, &dev.names); let validator = BuildValidator::new(trees, db, rules);
    let violations = validator.validate(build); let structural_errors: Vec<_> = violations.iter().filter(|v| v.severity == Severity::Error).map(ToString::to_string).collect();
    let policy_report = policy.validate(build, db, trees, &dev.constellations); let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery); let (base, _, _) = gd_evaluator::build::fold_build_base(ev, build, &cfg);
    let mut requirements = build.gear.items.iter().map(|(s,p)| json!({"slot":s.name(),"item":p,"ok":db.by_path.get(p).and_then(|&id|db.items.get(id as usize)).is_some_and(|i| gd_search::search::item_requirements_met(i,&base,ev.vocab,build.level))})).collect::<Vec<_>>();
    requirements.sort_by(|a, b| a["slot"].as_str().cmp(&b["slot"].as_str()));
    let loadout_ok = gd_model::items::loadout_legal(db, &build.gear.items);
    let result = ev.evaluate(build, build.main_skill.as_deref(), &target.resists, &cfg); let cr: ConstraintReport = constraints.evaluate(&result);
    let out = json!({"structural":{"ok":structural_errors.is_empty(),"errors":structural_errors},"policy":{"ok":policy_report.feasible(),"violations":policy_report.violations.iter().map(ToString::to_string).collect::<Vec<_>>()},"loadout":{"ok":loadout_ok},"requirements":{"ok":requirements.iter().all(|v|v["ok"]==true),"items":requirements},"constraints":{"ok":cr.feasible,"violation_count":cr.violation_count,"deficits":cr.resistance_deficits},"canonical_hash":ev.build_hash(build),"roll_mode":"nominal"});
    Ok(out)
}

pub fn domains(db: &ItemDb) -> BTreeMap<Slot, Layer1Candidates> {
    SLOTS.iter().map(|s| {
        let mut paths = db.by_slot[*s as usize].iter().filter_map(|id| db.items.get(*id as usize)).filter(|i| db.is_player_usable(&i.path)).map(|i| i.path.clone()).collect::<Vec<_>>();
        paths.sort();
        (*s, Layer1Candidates(paths))
    }).collect()
}

fn set_distance(a: &BTreeSet<String>, b: &BTreeSet<String>) -> usize {
    a.symmetric_difference(b).count()
}

fn structural_distance(a: &Build, b: &Build) -> Value {
    let a_devotions = a.devotions.constellations.iter().cloned().chain(a.devotions.stars.iter().cloned()).collect::<BTreeSet<_>>();
    let b_devotions = b.devotions.constellations.iter().cloned().chain(b.devotions.stars.iter().cloned()).collect::<BTreeSet<_>>();
    let skill_keys = a.skills.points.keys().chain(b.skills.points.keys()).cloned().collect::<BTreeSet<_>>();
    let skill_differences = skill_keys.iter().filter(|k| a.skills.points.get(*k) != b.skills.points.get(*k)).count();
    let gear_base_differences = SLOTS.iter().filter(|s| a.gear.items.get(s) != b.gear.items.get(s)).count();
    let mut gear_attachment_differences = 0;
    for s in SLOTS {
        for (left, right) in [
            (a.gear.prefix.get(&s), b.gear.prefix.get(&s)),
            (a.gear.suffix.get(&s), b.gear.suffix.get(&s)),
            (a.gear.component.get(&s), b.gear.component.get(&s)),
            (a.gear.augment.get(&s), b.gear.augment.get(&s)),
        ] { gear_attachment_differences += usize::from(left != right); }
    }
    let attribute_components_different = a.attributes.iter().zip(b.attributes.iter()).filter(|(x,y)| x != y).count();
    let family_same = a.classes == b.classes && a.mastery == b.mastery && a.main_skill == b.main_skill && a.devotions.constellations == b.devotions.constellations && a.devotions.stars == b.devotions.stars;
    json!({
        "gear_base_slot_differences": gear_base_differences,
        "gear_attachment_differences": gear_attachment_differences,
        "skill_assignment_differences": skill_differences,
        "devotion_node_symmetric_difference": set_distance(&a_devotions, &b_devotions),
        "attribute_components_different": attribute_components_different,
        "family_same": family_same,
        "left_family": {"classes": a.classes, "mastery": a.mastery, "main_skill": a.main_skill, "devotion_nodes": a_devotions.len()},
        "right_family": {"classes": b.classes, "mastery": b.mastery, "main_skill": b.main_skill, "devotion_nodes": b_devotions.len()},
    })
}

fn repair_changes(before: &Build, after: &Build, scope: &BTreeSet<Slot>) -> Result<Value> {
    let family_same = before.classes == after.classes && before.mastery == after.mastery && before.main_skill == after.main_skill && before.devotions == after.devotions;
    if !family_same {
        bail!("feasibility repair changed the structural family: classes {} mastery {} main_skill {} devotions {}",
            before.classes != after.classes, before.mastery != after.mastery,
            before.main_skill != after.main_skill, before.devotions != after.devotions);
    }
    let slots = SLOTS.iter().filter(|s| before.gear.items.get(s) != after.gear.items.get(s)).map(|s| s.name()).collect::<Vec<_>>();
    if slots.iter().any(|s| !scope.iter().any(|x| x.name() == *s)) { bail!("repair changed a base slot outside its declared scope"); }
    if slots.len() > scope.len() { bail!("repair exceeded the base-change scope"); }
    let mut gear = Vec::new();
    for s in SLOTS {
        for (kind, left, right) in [
            ("item", before.gear.items.get(&s), after.gear.items.get(&s)),
            ("prefix", before.gear.prefix.get(&s), after.gear.prefix.get(&s)),
            ("suffix", before.gear.suffix.get(&s), after.gear.suffix.get(&s)),
            ("component", before.gear.component.get(&s), after.gear.component.get(&s)),
            ("augment", before.gear.augment.get(&s), after.gear.augment.get(&s)),
        ] { if left != right { gear.push(json!({"slot":s.name(),"field":kind,"before":left,"after":right})); } }
    }
    let skill_keys = before.skills.points.keys().chain(after.skills.points.keys()).cloned().collect::<BTreeSet<_>>();
    let skills = skill_keys.iter().filter(|k| before.skills.points.get(*k) != after.skills.points.get(*k)).map(|k| json!({"skill":k,"before":before.skills.points.get(k),"after":after.skills.points.get(k)})).collect::<Vec<_>>();
    let attributes = before.attributes.iter().zip(after.attributes.iter()).enumerate().filter(|(_, (x,y))| x != y).map(|(i,(x,y))| json!({"component":i,"before":x,"after":y})).collect::<Vec<_>>();
    Ok(json!({"scope":scope.iter().map(|s| s.name()).collect::<Vec<_>>(),"changed_base_slots":slots,"gear":gear,"attributes":attributes,"skills":skills,"family_changed":false}))
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1); let game = PathBuf::from(args.next().context("game dir")?); let out = PathBuf::from(args.next().unwrap_or_else(|| "evidence/m27/improve-starts".into()));
    fs::create_dir_all(&out)?; let store = store::load_model_store(&game)?; let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint()); let mut vocab = StatVocab::new(); let trees = skills::class_trees(&store, &mut vocab); let mut db = items::build_item_db(&store, &mut vocab);
    // The production pools are semantically sets, but their vectors may have
    // been populated from unordered parser maps. Stable path order makes this
    // study materializer's candidate/tie selection reproducible without
    // changing production semantics.
    db.augments.sort_by(|a, b| a.path.cmp(&b.path));
    db.components.sort_by(|a, b| a.path.cmp(&b.path));
    db.augment_by_path = db.augments.iter().enumerate().map(|(i, x)| (x.path.clone(), i as u32)).collect();
    db.component_by_path = db.components.iter().enumerate().map(|(i, x)| (x.path.clone(), i as u32)).collect();
    let dev = devotions::build_devotion_db(&store, &mut vocab);
    let instance = gd_search::bench::full_scale_grenado_definition(); let target = instance.target; let constraints = BuildConstraints::ultimate();
    let source_paths = [("survivalist", "evidence/grenado-showcase/specs/survivalist.json"), ("high-dps", "evidence/grenado-showcase/specs/high-dps.json"), ("tanky-dps", "evidence/grenado-showcase/specs/tanky-dps.json")];
    let mut source_builds = Vec::new();
    for (name, source) in source_paths {
        let mut build = parse_build(&serde_json::from_str(&fs::read_to_string(source)?)?)?;
        if build.level != 100 {
            bail!("{name} source has level {}, expected explicit level 100", build.level);
        }
        let mastery_before = build.mastery;
        let raw_canonical_hash = evaluator(&trees, &db, &vocab, &dev, fingerprint).build_hash(&build);
        build.mastery = [50, 0];
        source_builds.push((name, source, build, mastery_before, raw_canonical_hash));
    }
    let shared_classes = source_builds[0].2.classes;
    let shared_skill = source_builds[0].2.main_skill.clone();
    for (name, _, build, _, _) in &source_builds {
        if build.classes != shared_classes || build.main_skill != shared_skill {
            bail!("{name} source does not share the fixed class/main-skill family");
        }
        if build.mastery != [50, 0] {
            bail!("{name} source normalization did not produce mastery [50,0]");
        }
    }
    let pol = policy(&source_builds[0].2, &trees, &db, &dev)?; let mut rows = Vec::new(); let mut builds = BTreeMap::new();
    for (name, source, mut build, mastery_before, raw_canonical_hash) in source_builds {
        let original = build.clone(); let mut repair = None;
        if name == "high-dps" || name == "tanky-dps" {
            let cfg = SearchConfig { classes: build.classes, main_skill: build.main_skill.clone(), constraints: constraints.clone(), level: build.level, policy: Some(pol.clone()), seed: 17, ..Default::default() };
            let engine = SearchEngine::new(evaluator(&trees, &db, &vocab, &dev, fingerprint), cfg); let free_slots = BTreeSet::from([Slot::Head,Slot::Chest,Slot::Medal,Slot::Ring1]); let mut candidates = domains(&db); candidates.retain(|slot, _| free_slots.contains(slot)); let request = ComposedGearRepairRequest { baseline: &build, free_slots: free_slots.clone(), candidates, stages: CompositionStages { addons: true, attributes: true, skills: true }, limits: Default::default(), min_base_changes: Some(1), max_base_changes: Some(4), deadline: None, evaluator_limit: None, allocator_probe_limit: None };
            let repaired = engine.repair_gear_slots_composed(&request); let ComposedGearRepairOutcome::Repaired(r) = repaired else { bail!("{name} feasibility repair failed: {repaired:?}"); }; build = r.build.clone(); build.mastery = [50, 0]; repair = Some(repair_changes(&original, &build, &free_slots)?);
        }
        let candidate_pol = policy(&build, &trees, &db, &dev)?; if format!("{candidate_pol:?}") != format!("{pol:?}") { bail!("{name} compiled a different policy shape"); }
        let current_ev = evaluator(&trees, &db, &vocab, &dev, fingerprint); let report = gates(&build, &trees, &db, &dev, &pol, &current_ev, &target, &constraints)?; if report["structural"]["ok"] != true || report["policy"]["ok"] != true || report["loadout"]["ok"] != true || report["requirements"]["ok"] != true || report["constraints"]["ok"] != true { bail!("{name} failed gates: {report}"); }
        if build.level != 100 || build.mastery != [50, 0] {
            bail!("{name} emitted a build outside the fixed level/mastery setup");
        }
        let mut spec = build_spec_json(&build, &target); spec.as_object_mut().context("build spec object")?.insert("level".to_owned(), json!(build.level)); let spec_path = out.join(format!("{name}.json")); fs::write(&spec_path, serde_json::to_vec_pretty(&spec)?)?; let mastery_used = build.mastery; builds.insert(name.to_string(), build); rows.push(json!({"id":name,"source":source,"raw_source":{"canonical_hash":raw_canonical_hash,"mastery":mastery_before},"matched_setup":{"mastery_before":mastery_before,"mastery_used":mastery_used},"repair":repair,"spec":format!("evidence/m27/real-starts/{name}.json"),"gates":report,"build":spec}));
    }
    let ids = ["survivalist", "high-dps", "tanky-dps"];
    let mut distances = Vec::new();
    for (i, left) in ids.iter().enumerate() { for right in ids.iter().skip(i + 1) { distances.push(json!({"left":left,"right":right,"distance":structural_distance(&builds[*left], &builds[*right])})); } }
    let candidate_counts = domains(&db).into_iter().map(|(s, pool)| (s.name().to_owned(), pool.0.len())).collect::<BTreeMap<_,_>>();
    fs::write(out.join("manifest.json"), serde_json::to_vec_pretty(&json!({"schema":"gdmm-m27-real-starts-v2","data_provenance":store.provenance.fingerprint(),"fingerprint":fingerprint,"target":{"name":"full-scale-grenado celestial target","resists":target.resists,"da":target.da,"armor":target.armor,"absorption":target.absorption,"freeze_eligible":target.freeze_eligible},"constraints":"BuildConstraints::ultimate() accepted nine resistance hard floors (M26-C corrected control)","execution_profile":"practical","policy_shape":"fixed classes [2,5], main skill minimum 1, no baseline, no baseline-relative change budget; study mastery allocation [50,0]","policy_identity":"fixed classes [2,5]; main skill records/skills/playerclass02/grenado1.dbr minimum 1; full player-usable domains; emitted study mastery [50,0]","roll_mode":"nominal","candidate_domain":"all player-usable ItemDb entries","candidate_counts":candidate_counts,"scheduler":"uniform compatible actions","budgets":{"wall_ms":60000,"full_evaluator_requests":2000,"allocator_probes":20000,"workers":1},"seeds":[17,29,41,73],"starts":rows,"structural_distances":distances}))?)?;
    Ok(())
}
