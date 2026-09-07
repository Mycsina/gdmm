use anyhow::{Context, Result};
use gd_evaluator::build::Evaluator;
use gd_evaluator::confidence::ConfidenceReport;
use gd_model::charsheet::CharConfig;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions;
use gd_model::skills;
use gd_model::store;
use gd_model::vocab::StatVocab;
use serde_json::Value;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::Path;

fn target() -> TargetProfile {
    TargetProfile { resists: [0.0; N_TYPES], da: 3000.0, armor: 4000.0, absorption: 100.0, freeze_eligible: false, pack_size: 1.0, pack_radius: 6.0 }
}

const HISTORICAL_LEVEL: u32 = 100;

fn evaluator<'a>(trees: &'a [skills::ClassTree], items: &'a gd_model::items::ItemDb, vocab: &'a StatVocab, db: &'a devotions::DevotionDb, fingerprint: u64) -> Evaluator<'a> {
    let mut evaluator = Evaluator { trees, items, vocab, constellations: &db.constellations, star_stats: &db.star_stats, affinity: &db.affinity, devotion_names: &db.names, procs: &db.procs, sets: &items.sets, skill_index: HashMap::new(), item_sets: HashMap::new(), refs: Default::default(), sheet_refs: gd_model::charsheet::sheet_refs(vocab), roll_mode: gd_model::rolls::RollMode::Nominal, imported_slot_rolls: Default::default(), data_fingerprint: fingerprint, hash_values: HashMap::new(), cache: Default::default(), bonus_cache: Default::default() };
    evaluator.build_index();
    evaluator
}

fn row(evaluator: &Evaluator<'_>, build: &gd_model::build_spec::Build, profile: &str) -> Result<Value> {
    let execution = gd_model::execution::ExecutionProfile::preset(profile).context("execution")?;
    let rotation = gd_rotation::RotationConfig::for_profile(execution);
    let config = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let result = gd_rotation::evaluate_rotation_targets(evaluator, build, build.main_skill.as_deref(), &[target()], &config, &rotation).into_iter().next().context("rotation result")?;
    let report = ConfidenceReport::new(gd_evaluator::confidence::build_confidence_components(evaluator, build, build.main_skill.as_deref(), &result));
    let components = report.components().iter().map(|component| serde_json::json!({"record": component.record, "mechanic": component.mechanic, "relevance": component.relevance.label(), "confidence": component.confidence.label(), "reason": component.reason})).collect::<Vec<_>>();
    Ok(serde_json::json!({"profile": profile, "hash": evaluator.build_hash(build), "dps": result.dps_total(), "absolute": report.absolute().label(), "relative": report.relative().label(), "components": components, "devotions": {"constellations": build.devotions.constellations, "stars": build.devotions.stars, "points_spent": build.devotions.points_spent}}))
}

fn strip_context_fields(value: &Value) -> Result<Value> {
    let mut core = value
        .as_object()
        .cloned()
        .context("build spec object")?;
    for key in [
        "enemy_resists",
        "enemy_da",
        "enemy_armor",
        "enemy_absorption",
    ] {
        core.remove(key);
    }
    Ok(Value::Object(core))
}

fn restore_build(spec: &Value, target: &TargetProfile) -> Result<(gd_model::build_spec::Build, Value)> {
    let mut build = gd_search::archive::build_from_spec_json(spec)
        .context("canonical build spec restoration")?;
    let level_was_omitted = !spec
        .as_object()
        .is_some_and(|object| object.contains_key("level"));
    if level_was_omitted {
        // M27's start factory pins every retained finalist at level 100, but
        // the historical archive serializer omitted that field.
        build.level = HISTORICAL_LEVEL;
    }
    let canonical = strip_context_fields(&gd_search::archive::build_spec_json(&build, target))?;
    let mut source = strip_context_fields(spec)?;
    if level_was_omitted {
        source
            .as_object_mut()
            .expect("source build spec object")
            .insert("level".to_owned(), Value::from(HISTORICAL_LEVEL));
    }
    anyhow::ensure!(source == canonical, "canonical build-spec round trip mismatch");
    Ok((build, canonical))
}

fn main() -> Result<()> {
    let game_dir = env::args().nth(1).context("game directory")?;
    let input_path = env::args().nth(2).context("lns.json")?;
    let output_path = env::args().nth(3).context("output")?;
    let store = store::load_model_store(Path::new(&game_dir))?;
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = devotions::build_devotion_db(&store, &mut vocab);
    let evaluator = evaluator(&trees, &items, &vocab, &devotions, fingerprint);
    let input: Value = serde_json::from_str(&fs::read_to_string(input_path)?)?;
    let target = target();
    let mut rows = Vec::new();
    let mut source_devotion_nonempty = 0usize;
    let mut source_star_nonempty = 0usize;
    let mut source_devotion_points = Vec::new();
    let mut level_defaulted_entries = 0usize;
    for (index, entry) in input["pooled_archive"].as_array().context("pooled archive")?.iter().enumerate() {
        if !entry["build_spec"]
            .as_object()
            .is_some_and(|object| object.contains_key("level"))
        {
            level_defaulted_entries += 1;
        }
        let (build, _) = restore_build(&entry["build_spec"], &target)?;
        source_devotion_nonempty += usize::from(!build.devotions.constellations.is_empty());
        source_star_nonempty += usize::from(!build.devotions.stars.is_empty());
        source_devotion_points.push(build.devotions.points_spent);
        let hash_hex = gd_data::provenance::sha256_hex(&evaluator.build_hash(&build).to_le_bytes());
        let practical = row(&evaluator, &build, "practical")?;
        let relaxed = row(&evaluator, &build, "relaxed")?;
        rows.push(serde_json::json!({"index": index, "recorded_hash": entry["hash"], "restored_hash": hash_hex, "archive_hash_match": entry["hash"].as_str() == Some(hash_hex.as_str()), "practical": practical, "relaxed": relaxed}));
    }
    for profile in ["practical", "relaxed"] {
        let mut ranked = rows.iter().map(|row| (row[profile]["dps"].as_f64().unwrap(), row["index"].as_u64().unwrap())).collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (rank, (_, index)) in ranked.into_iter().enumerate() { rows[index as usize][profile]["rank"] = serde_json::json!(rank + 1); }
    }
    source_devotion_points.sort_unstable();
    source_devotion_points.dedup();
    let archive_hash_matches = rows
        .iter()
        .filter(|row| row["archive_hash_match"].as_bool() == Some(true))
        .count();
    fs::write(output_path, serde_json::to_vec_pretty(&serde_json::json!({"status": "complete", "validation": "accepted_for_current_configured_target", "format": "gdmm-trust-closure-v1", "data_fingerprint": store.provenance.fingerprint(), "restoration": {"parser": "gd_search::archive::build_from_spec_json", "inverse": "gd_search::archive::build_spec_json", "canonical_round_trip": true, "entries": rows.len(), "historical_level": HISTORICAL_LEVEL, "level_defaulted_entries": level_defaulted_entries, "source_code_commit": input["code_commit"], "source_evaluator_semantic_version": input["evaluator_semantic_version"], "source_target_profile": input["target_profile"], "source_target_context": {"resists": input["pooled_archive"][0]["build_spec"]["enemy_resists"], "da": input["pooled_archive"][0]["build_spec"]["enemy_da"], "armor": input["pooled_archive"][0]["build_spec"]["enemy_armor"], "absorption": input["pooled_archive"][0]["build_spec"]["enemy_absorption"], "absorption_contract": "literal 0.7 percentage points under current 0-100 contract; not normalized"}, "source_nonempty_constellations": source_devotion_nonempty, "source_nonempty_stars": source_star_nonempty, "source_points_spent": source_devotion_points, "archive_hash_matches": archive_hash_matches}, "target": {"profile": "configured", "resists": vec![0.0; N_TYPES], "da": 3000.0, "armor": 4000.0, "absorption": 100.0, "freeze_eligible": false, "pack_size": 1.0, "pack_radius": 6.0}, "rows": rows}))?)?;
    Ok(())
}
