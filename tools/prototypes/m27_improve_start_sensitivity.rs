//! Bounded M27 improve start-sensitivity study.
//!
//! This study-only binary runs the already selected uniform compatible-action
//! improve path from three supplied, current-data feasible starts. It does not
//! change the product search path or run discovery.

#[path = "m27_prepare_starts.rs"]
#[allow(dead_code)]
mod prepare;

use anyhow::{Context, Result, bail};
use gd_data::provenance::sha256_hex;
use gd_evaluator::{build::Evaluator, quality::BuildConstraints};
use gd_model::{
    build_policy::CompiledBuildPolicy,
    build_spec::Build,
    charsheet::CharConfig,
    devotions,
    items::{self, ItemDb, SLOTS, Slot},
    skills, store,
    vocab::StatVocab,
};
use gd_search::{
    alns::{JointActionSelector, KernelRepairConfig, SearchMode},
    archive::ArchiveConfig,
    bench::full_scale_grenado_definition,
    search::{Baseline, Objective, SearchConfig, SearchEngine},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const TARGET_NAME: &str = "full-scale-grenado";
const EXECUTION_PROFILE: &str = "practical";
const REPAIRED_C_LABEL: &str = "REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED";
const GENUINE_FEASIBLE_LABEL: &str = "REAL-SOURCE / GENUINE-FEASIBLE";
const INPUT_CONTRACT: &str = "evidence/m27/improve-start-input-contract.json";
const FULL_EVALUATOR_CAP: u64 = 2_000;
const ALLOCATOR_PROBE_CAP: u64 = 20_000;
const SEEDS: [u64; 4] = [17, 29, 41, 73];
const START_NAMES: [&str; 3] = ["Family A", "Family B", "Family C"];

#[derive(Debug, Clone, Serialize)]
struct Distance {
    base_gear: usize,
    attachments: usize,
    skill_l1: u32,
    devotion_symmetric_difference: usize,
    attributes: usize,
    set_package: usize,
    weapon_form: usize,
}

#[derive(Debug, Clone, Serialize)]
struct StartInput {
    family: String,
    label: String,
    input_class: String,
    spec: String,
    source_sha256: String,
    study_spec_sha256: String,
    source_canonical_hash: String,
    source_canonical_hash_u64: u64,
    study_canonical_hash: String,
    study_canonical_hash_u64: u64,
    mastery: [u16; 2],
    source_to_repair: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
struct Cell {
    family: String,
    label: String,
    seed: u64,
    start_hash: String,
    start_hash_u64: u64,
    final_hash: Option<String>,
    final_hash_u64: Option<u64>,
    start_practical_quality: f32,
    final_practical_quality: Option<f32>,
    start_archive_points: usize,
    final_archive_points: usize,
    accepted: u64,
    distinct_candidates: u64,
    improvements: u64,
    new_bests: u64,
    first_movement_ms: Option<f64>,
    first_improvement_ms: Option<f64>,
    work: gd_evaluator::cache::WorkSnapshot,
    elapsed_ms: f64,
    stop: String,
    start_distance: Option<Distance>,
    nearest_start_family: Option<String>,
    crossed_family: bool,
    joint_actions: BTreeMap<String, Value>,
    final_front: Vec<[f32; 8]>,
    kernel_work: gd_evaluator::cache::WorkSnapshot,
    specialized_repair_work: gd_evaluator::cache::WorkSnapshot,
}

#[derive(Debug, Clone, Serialize)]
struct StudyReport {
    format: &'static str,
    status: String,
    error: Option<String>,
    code_commit: String,
    game_dir: String,
    data_provenance: String,
    data_fingerprint: u64,
    target: Value,
    execution_profile: &'static str,
    policy: Value,
    domains: &'static str,
    scheduler: &'static str,
    search_mode: &'static str,
    budgets: Value,
    seeds: Vec<u64>,
    starts: Vec<StartInput>,
    distances: BTreeMap<String, Distance>,
    cells: Vec<Cell>,
    decision: Value,
}

fn hash_hex(hash: u64) -> String {
    sha256_hex(&hash.to_le_bytes())
}

fn conventional_median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        (values[middle - 1] + values[middle]) / 2.0
    }
}

fn cap_reasons(work: gd_evaluator::cache::WorkSnapshot) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if work.full_evaluator_requests >= FULL_EVALUATOR_CAP {
        reasons.push("full evaluator request cap");
    }
    if work.allocator_probes >= ALLOCATOR_PROBE_CAP {
        reasons.push("allocator probe cap");
    }
    reasons
}

fn expected_input_class(family: &str) -> &'static str {
    if family == "Family C" {
        REPAIRED_C_LABEL
    } else {
        GENUINE_FEASIBLE_LABEL
    }
}

fn validate_contract_entry(family: &str, path: &Path, entry: &Value) -> Result<String> {
    let expected = expected_input_class(family);
    let actual = entry
        .get("input_class")
        .and_then(Value::as_str)
        .with_context(|| format!("{family} input contract has no input_class"))?;
    if actual != expected {
        bail!(
            "{family} input class mismatch: requested {expected:?}, contract records {actual:?}"
        );
    }
    let listed_path = entry
        .get("study_spec")
        .and_then(Value::as_str)
        .with_context(|| format!("{family} input contract has no study_spec"))?;
    if listed_path != path.to_string_lossy() {
        bail!(
            "{family} input path mismatch: requested {:?}, contract records {:?}",
            path,
            listed_path
        );
    }
    let source_mastery = entry
        .get("source_mastery")
        .and_then(Value::as_array)
        .with_context(|| format!("{family} input contract has no source_mastery"))?;
    let mastery = source_mastery
        .iter()
        .map(|value| value.as_u64().map(|value| value as u16))
        .collect::<Option<Vec<_>>>()
        .with_context(|| format!("{family} input contract has invalid source_mastery"))?;
    if mastery != [50, 50] {
        bail!(
            "{family} input contract source mastery must be [50,50], got {mastery:?}"
        );
    }
    Ok(actual.to_owned())
}

fn validate_input_contract(family: &str, path: &Path) -> Result<String> {
    let raw: Value = serde_json::from_str(
        &fs::read_to_string(INPUT_CONTRACT)
            .with_context(|| format!("read input contract {INPUT_CONTRACT}"))?,
    )?;
    let entry = raw
        .get("inputs")
        .and_then(Value::as_array)
        .and_then(|inputs| {
            inputs
                .iter()
                .find(|entry| entry.get("family").and_then(Value::as_str) == Some(family))
        })
        .with_context(|| format!("no {family} entry in {INPUT_CONTRACT}"))?;
    validate_contract_entry(family, path, entry)
}

fn parse_args() -> Result<(PathBuf, [PathBuf; 3], PathBuf, bool)> {
    let mut args = env::args_os().skip(1);
    let game = PathBuf::from(args.next().context("game directory")?);
    let paths = [
        PathBuf::from(args.next().context("Family A spec")?),
        PathBuf::from(args.next().context("Family B spec")?),
        PathBuf::from(args.next().context("Family C repaired spec")?),
    ];
    let out = PathBuf::from(args.next().context("output directory")?);
    let run = args.any(|arg| arg == "--run");
    Ok((game, paths, out, run))
}

fn config(
    build: &Build,
    policy: &CompiledBuildPolicy,
    seed: u64,
    target: &gd_model::damage::TargetProfile,
) -> SearchConfig {
    SearchConfig {
        classes: build.classes,
        main_skill: build.main_skill.clone(),
        budget_evals: Some(2_000),
        objective: Objective::Dps,
        baseline: Baseline::default(),
        constraints: BuildConstraints::ultimate(),
        level: 100,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: Duration::from_secs(60),
        top_n: 1,
        seed,
        roll_mode: gd_model::rolls::RollMode::Nominal,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(gd_rotation::RotationConfig::for_profile(
            gd_model::execution::ExecutionProfile::preset(EXECUTION_PROFILE)
                .expect("known execution profile"),
        )),
        execution_profiles: Vec::new(),
        execution_aggregation: None,
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: SearchMode::Alns,
        kernel_repair: Some(KernelRepairConfig {
            min_free_slots: 2,
            max_free_slots: 4,
            min_base_changes: 2,
            max_base_changes: 4,
            limits: gd_constraints::SolveLimits::default(),
            selector: gd_search::alns::KernelSelector::Uniform,
            max_iterations: 128,
            max_evaluator_requests: 2_000,
            max_allocator_probes: 20_000,
            max_restarts: 1,
            witness: None,
            study_free_slots: None,
            study_kernel_only: false,
            joint_actions: true,
            joint_selector: Some(JointActionSelector::Uniform),
        }),
        archive: Some(ArchiveConfig::default()),
        frontier_schema: None,
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: Some(build.clone()),
        preserve_initial_build: true,
        init_budget_seconds: Some(0.0),
        locked_items: Vec::new(),
        item_pool: None,
        policy: Some(policy.clone()),
        improve_subsystems: None,
    }
}

fn primary_quality(ev: &Evaluator<'_>, build: &Build, cfg: &SearchConfig) -> f32 {
    let character = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let target = gd_model::damage::TargetProfile {
        resists: cfg.enemy_resist,
        da: cfg.enemy_da,
        armor: cfg.enemy_armor,
        absorption: cfg.enemy_absorption,
        freeze_eligible: cfg.enemy_freeze_eligible,
        pack_size: 1.0,
        pack_radius: cfg.enemy_pack_radius,
    };
    gd_rotation::evaluate_rotation_targets(
        ev,
        build,
        build.main_skill.as_deref(),
        &[target],
        &character,
        cfg.rotation.as_ref().expect("practical rotation"),
    )
    .into_iter()
    .next()
    .expect("one primary target")
    .dps_total()
}

fn set_keys(build: &Build, db: &ItemDb) -> BTreeSet<String> {
    db.sets
        .iter()
        .filter_map(|(path, set)| {
            let count = set
                .members
                .iter()
                .filter(|member| build.gear.items.values().any(|item| item == *member))
                .count();
            (count > 0).then(|| format!("{path}#{count}"))
        })
        .collect()
}

fn distance(a: &Build, b: &Build, db: &ItemDb) -> Distance {
    let base_gear = SLOTS
        .iter()
        .filter(|slot| a.gear.items.get(slot) != b.gear.items.get(slot))
        .count();
    let attachments = SLOTS
        .iter()
        .map(|slot| {
            [
                a.gear.prefix.get(slot) != b.gear.prefix.get(slot),
                a.gear.suffix.get(slot) != b.gear.suffix.get(slot),
                a.gear.component.get(slot) != b.gear.component.get(slot),
                a.gear.augment.get(slot) != b.gear.augment.get(slot),
            ]
            .into_iter()
            .filter(|different| *different)
            .count()
        })
        .sum();
    let mut skill_keys = BTreeSet::new();
    skill_keys.extend(a.skills.points.keys().cloned());
    skill_keys.extend(b.skills.points.keys().cloned());
    let skill_l1 = skill_keys
        .iter()
        .map(|key| {
            a.skills
                .points
                .get(key)
                .copied()
                .unwrap_or_default()
                .abs_diff(b.skills.points.get(key).copied().unwrap_or_default()) as u32
        })
        .sum();
    let ad = a
        .devotions
        .constellations
        .iter()
        .chain(a.devotions.stars.iter())
        .collect::<BTreeSet<_>>();
    let bd = b
        .devotions
        .constellations
        .iter()
        .chain(b.devotions.stars.iter())
        .collect::<BTreeSet<_>>();
    let attributes = a
        .attributes
        .iter()
        .zip(b.attributes.iter())
        .map(|(x, y)| usize::from(x != y))
        .sum();
    let set_package = set_keys(a, db)
        .symmetric_difference(&set_keys(b, db))
        .count();
    let weapon_form =
        usize::from(a.gear.items.get(&Slot::MainHand) != b.gear.items.get(&Slot::MainHand))
            + usize::from(a.gear.items.get(&Slot::OffHand) != b.gear.items.get(&Slot::OffHand));
    Distance {
        base_gear,
        attachments,
        skill_l1,
        devotion_symmetric_difference: ad.symmetric_difference(&bd).count(),
        attributes,
        set_package,
        weapon_form,
    }
}

fn distance_key(d: &Distance) -> (usize, usize, u32, usize, usize, usize, usize) {
    (
        d.base_gear,
        d.attachments,
        d.skill_l1,
        d.devotion_symmetric_difference,
        d.attributes,
        d.set_package,
        d.weapon_form,
    )
}

fn joint_action_values(
    stats: Option<&gd_search::alns::NeighborhoodTelemetry>,
) -> (u64, u64, u64, u64, BTreeMap<String, Value>) {
    let mut accepted = 0;
    let mut distinct = 0;
    let mut improvements = 0;
    let mut new_bests = 0;
    let mut actions = BTreeMap::new();
    if let Some(stats) = stats {
        for row in stats.actions.values() {
            accepted += row.accepted;
            distinct += row.distinct_candidates;
            improvements += row.improvements;
            new_bests += row.new_best;
            actions.insert(
                row.action.stable_id().to_string(),
                json!({
                    "destroy": format!("{:?}", row.action.destroy),
                    "repair": format!("{:?}", row.action.repair),
                    "considered": row.considered,
                    "applicable": row.applicable,
                    "selected": row.selected,
                    "attempts": row.attempts,
                    "failed_repairs": row.failed_repairs,
                    "no_ops": row.no_ops,
                    "successful_repairs": row.successful_repairs,
                    "distinct_candidates": row.distinct_candidates,
                    "duplicate_proposals": row.duplicate_proposals,
                    "accepted": row.accepted,
                    "improvements": row.improvements,
                    "new_best": row.new_best,
                    "kernel_solves": row.kernel_solves,
                    "specialized_repairs": row.specialized_repairs,
                    "evaluator_requests": row.evaluator_requests,
                    "allocator_probes": row.allocator_probes,
                    "wall_ms": row.wall_time.as_secs_f64() * 1000.0
                }),
            );
        }
    }
    (accepted, distinct, improvements, new_bests, actions)
}

fn target_value(target: &gd_model::damage::TargetProfile) -> Value {
    json!({"name": TARGET_NAME, "resists": target.resists, "da": target.da, "armor": target.armor, "absorption": target.absorption, "freeze_eligible": target.freeze_eligible, "pack_size": target.pack_size, "pack_radius": target.pack_radius})
}

fn epsilon_coverage(from: &[[f32; 8]], to: &[[f32; 8]]) -> f64 {
    if from.is_empty() {
        return 0.0;
    }
    let archive = ArchiveConfig::default();
    let covered = from
        .iter()
        .filter(|point| {
            let left = gd_search::archive::ArchivePoint::new(**point);
            to.iter().any(|candidate| {
                let right = gd_search::archive::ArchivePoint::new(*candidate);
                archive.cell(&right) == archive.cell(&left) || archive.cell_dominates(&right, &left)
            })
        })
        .count();
    covered as f64 / from.len() as f64
}

fn decision(cells: &[Cell], starts: usize) -> Value {
    let complete = cells.len() == starts * SEEDS.len();
    let mut by_family: BTreeMap<&str, Vec<&Cell>> = BTreeMap::new();
    for cell in cells {
        by_family.entry(&cell.family).or_default().push(cell);
    }
    let family_counts_ok = by_family.len() == starts
        && by_family
            .values()
            .all(|cells| cells.len() >= SEEDS.len().saturating_sub(1));
    let full_evaluator_cap_hits = cells
        .iter()
        .filter(|cell| cell.work.full_evaluator_requests >= FULL_EVALUATOR_CAP)
        .count();
    let allocator_probe_cap_hits = cells
        .iter()
        .filter(|cell| cell.work.allocator_probes >= ALLOCATOR_PROBE_CAP)
        .count();
    let shared_cap_hits = cells
        .iter()
        .filter(|cell| !cap_reasons(cell.work).is_empty())
        .count();
    let resource_limited = !complete || !family_counts_ok || shared_cap_hits > 1;
    let improve_counts = by_family
        .values()
        .map(|rows| rows.iter().filter(|row| row.improvements > 0).count())
        .collect::<Vec<_>>();
    let medians = by_family
        .iter()
        .map(|(family, rows)| {
            let mut qualities = rows
                .iter()
                .filter_map(|row| row.final_practical_quality)
                .collect::<Vec<_>>();
            (
                (*family).to_owned(),
                conventional_median(&mut qualities),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let best_median = medians.values().copied().fold(0.0_f32, f32::max);
    let worst_median = medians.values().copied().fold(f32::INFINITY, f32::min);
    let quality_ratio = if best_median > 0.0 {
        worst_median / best_median
    } else {
        0.0
    };
    let families = by_family.keys().copied().collect::<Vec<_>>();
    let mut pairwise = Vec::new();
    for (left_index, left) in families.iter().enumerate() {
        for right in families.iter().skip(left_index + 1) {
            let left_points = by_family[left]
                .iter()
                .flat_map(|cell| cell.final_front.iter().copied())
                .collect::<Vec<_>>();
            let right_points = by_family[right]
                .iter()
                .flat_map(|cell| cell.final_front.iter().copied())
                .collect::<Vec<_>>();
            let left_to_right = epsilon_coverage(&left_points, &right_points);
            let right_to_left = epsilon_coverage(&right_points, &left_points);
            pairwise.push(json!({
                "left": left,
                "right": right,
                "left_to_right": left_to_right,
                "right_to_left": right_to_left,
                "bidirectional_overlap": left_to_right.min(right_to_left)
            }));
        }
    }
    let broad = complete
        && improve_counts.iter().all(|count| *count >= 3)
        && quality_ratio >= 0.85
        && pairwise.iter().all(|pair| {
            pair["left_to_right"].as_f64().unwrap_or(0.0) >= 0.50
                || pair["right_to_left"].as_f64().unwrap_or(0.0) >= 0.50
        });
    let local = complete
        && improve_counts.iter().all(|count| *count >= 1)
        && (quality_ratio < 0.70
            || pairwise.iter().any(|pair| {
                pair["left_to_right"].as_f64().unwrap_or(0.0) < 0.25
                    && pair["right_to_left"].as_f64().unwrap_or(0.0) < 0.25
            }));
    let outcome = if resource_limited {
        "RESOURCE-LIMITED"
    } else if broad {
        "BROAD-ENOUGH"
    } else if local {
        "LOCAL-ONLY"
    } else {
        "AMBIGUOUS"
    };
    json!({
        "outcome": outcome,
        "checks": {
            "exact_cell_count": complete,
            "cell_count": cells.len(),
            "expected_cell_count": starts * SEEDS.len(),
            "family_counts_ok": family_counts_ok,
            "full_evaluator_cap_hits": full_evaluator_cap_hits,
            "allocator_probe_cap_hits": allocator_probe_cap_hits,
            "shared_product_cap_hits": shared_cap_hits,
            "improvements_per_family": improve_counts,
            "median_final_quality": medians,
            "worst_to_best_median_quality": quality_ratio,
            "epsilon_front_coverage": pairwise,
            "broad_quality_and_movement_check": broad,
            "local_improvement_check": local
        },
        "rules": {
            "resource_limited_precedence": "fewer than 12 complete, fewer than 3 completed seeds for a family, or more than one cell reaches a product work cap; work caps take precedence even when the wall stop says completed",
            "broad_enough": "all complete; each family improves in >=3/4 seeds; quality/front comparison must be reviewed from the cell fronts",
            "local_only": "all complete; every family improves at least once; a material quality or frontier separation is required"
        }
    })
}

fn source_repair_value(path: &Path, family: &str) -> Option<Value> {
    if family != "Family C" {
        return None;
    }
    let result = Path::new("evidence/m27/family-c-repair/family-c-repair-result.json");
    let raw: Value = serde_json::from_str(&fs::read_to_string(result).ok()?).ok()?;
    Some(json!({
        "label": REPAIRED_C_LABEL,
        "source_spec": "evidence/m27/family-c-repair/source/family-c-source.json",
        "repaired_spec": path,
        "source_sha256": "d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548",
        "source_canonical_hash": "cf478c8ca3fa7169",
        "selected_delta": raw.get("selected_delta").or_else(|| raw.get("delta")).cloned().unwrap_or(Value::Null),
        "alternatives": raw
            .get("all_selected_optimum_alternatives")
            .or_else(|| raw.get("all_structurally_minimal_alternatives"))
            .cloned()
            .unwrap_or(Value::Null)
    }))
}

fn validate_start(
    path: &Path,
    family: &str,
    input_class: &str,
    trees: &[skills::ClassTree],
    db: &ItemDb,
    dev: &devotions::DevotionDb,
    ev: &Evaluator<'_>,
    target: &gd_model::damage::TargetProfile,
) -> Result<(Build, StartInput)> {
    let bytes = fs::read(path).with_context(|| format!("read {family} spec {}", path.display()))?;
    let study_spec_sha256 = sha256_hex(&bytes);
    let spec: Value = serde_json::from_slice(&bytes)?;
    let build = prepare::parse_build(&spec)?;
    if build.level != 100 || build.mastery != [50, 50] {
        bail!(
            "{family} must be level 100 with source mastery [50,50], got level {} mastery {:?}",
            build.level,
            build.mastery
        );
    }
    if build.classes != [2, 5]
        || build.main_skill.as_deref() != Some("records/skills/playerclass02/grenado1.dbr")
    {
        bail!("{family} is not the fixed Grenado [2,5] problem");
    }
    let compiled = prepare::policy(&build, trees, db, dev)?;
    let gates = prepare::gates(
        &build,
        trees,
        db,
        dev,
        &compiled,
        ev,
        target,
        &BuildConstraints::ultimate(),
    )?;
    for gate in [
        "structural",
        "policy",
        "loadout",
        "requirements",
        "constraints",
    ] {
        if gates
            .get(gate)
            .and_then(|value| value.get("ok"))
            .and_then(Value::as_bool)
            != Some(true)
        {
            bail!("{family} fails authoritative {gate} gate: {gates}");
        }
    }
    let hash = ev.build_hash(&build);
    let label = if family == "Family C" {
        REPAIRED_C_LABEL.to_owned()
    } else {
        GENUINE_FEASIBLE_LABEL.to_owned()
    };
    let c = source_repair_value(path, family);
    if family == "Family C" && hash != 8_187_755_809_990_603_557_u64 {
        bail!(
            "Family C repaired hash mismatch: expected 718b6f8f757a7325, got {}",
            hash_hex(hash)
        );
    }
    Ok((
        build,
        StartInput {
            family: family.to_owned(),
            label,
            input_class: input_class.to_owned(),
            spec: path.display().to_string(),
            source_sha256: if family == "Family C" {
                "d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548".to_owned()
            } else {
                study_spec_sha256.clone()
            },
            study_spec_sha256,
            source_canonical_hash: if family == "Family C" {
                "cf478c8ca3fa7169".to_owned()
            } else {
                hash_hex(hash)
            },
            source_canonical_hash_u64: if family == "Family C" {
                14936061224871948649_u64
            } else {
                hash
            },
            study_canonical_hash: hash_hex(hash),
            study_canonical_hash_u64: hash,
            mastery: [50, 50],
            source_to_repair: c,
        },
    ))
}

fn main() -> Result<()> {
    let (game_dir, paths, out_dir, run) = parse_args()?;
    fs::create_dir_all(&out_dir)?;
    let input_classes = paths
        .iter()
        .enumerate()
        .map(|(index, path)| validate_input_contract(START_NAMES[index], path))
        .collect::<Result<Vec<_>>>()?;
    let store = store::load_model_store(&game_dir)?;
    let data_provenance = store.provenance.fingerprint();
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &data_provenance);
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
    let instance = full_scale_grenado_definition();
    let target = instance.target;
    let ev_for_input = prepare::evaluator(&trees, &db, &vocab, &dev, data_fingerprint);
    let mut builds = Vec::new();
    let mut starts = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let family = START_NAMES[index];
        let (build, start) =
            validate_start(
                path,
                family,
                &input_classes[index],
                &trees,
                &db,
                &dev,
                &ev_for_input,
                &target,
            )?;
        builds.push(build);
        starts.push(start);
    }
    let compiled = prepare::policy(&builds[0], &trees, &db, &dev)?;
    let mut distances = BTreeMap::new();
    for left in 0..builds.len() {
        for right in (left + 1)..builds.len() {
            distances.insert(
                format!("{} -> {}", START_NAMES[left], START_NAMES[right]),
                distance(&builds[left], &builds[right], &db),
            );
        }
    }
    let policy = json!({"classes": [2,5], "main_skill": "records/skills/playerclass02/grenado1.dbr", "mastery": [50,50], "ownership": "all player-usable", "roll_mode": "nominal", "compiled_debug": format!("{:?}", compiled)});
    let mut report = StudyReport {
        format: "gdmm-m27-improve-start-sensitivity-v1",
        status: "preflight-only".to_owned(),
        error: None,
        code_commit: Command::new("git")
            .args(["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .unwrap_or_default()
            .trim()
            .to_owned(),
        game_dir: game_dir.display().to_string(),
        data_provenance,
        data_fingerprint,
        target: target_value(&target),
        execution_profile: EXECUTION_PROFILE,
        policy,
        domains: "full player-usable ItemDb domains",
        scheduler: "uniform compatible actions",
        search_mode: "SearchMode::Alns with initial_build and preserve_initial_build=true",
        budgets: json!({"wall_ms": 60000, "full_evaluator_requests": 2000, "allocator_probes": 20000, "workers": 1, "restarts": 1, "max_iterations": 128}),
        seeds: SEEDS.to_vec(),
        starts,
        distances,
        cells: Vec::new(),
        decision: decision(&[], 3),
    };
    if !run {
        fs::write(
            out_dir.join("preflight.json"),
            serde_json::to_string_pretty(&report)?,
        )?;
        println!("validated 3/3 real [50,50] starts; matrix not run");
        return Ok(());
    }
    for (index, build) in builds.iter().enumerate() {
        for seed in SEEDS {
            let cfg = config(build, &compiled, seed, &target);
            let ev = prepare::evaluator(&trees, &db, &vocab, &dev, data_fingerprint);
            let start_quality = primary_quality(&ev, build, &cfg);
            let start_hash_u64 = ev.build_hash(build);
            let start_archive_points = 1;
            let mut engine = match SearchEngine::try_new(ev, cfg) {
                Ok(engine) => engine,
                Err(error) => {
                    report.status = "partial".to_owned();
                    report.error = Some(format!(
                        "{} seed {} could not start: {error}",
                        START_NAMES[index], seed
                    ));
                    fs::write(
                        out_dir.join("improve-start-sensitivity.partial.json"),
                        serde_json::to_string_pretty(&report)?,
                    )?;
                    bail!("{}", report.error.as_deref().unwrap_or("study failed"));
                }
            };
            engine.enable_telemetry();
            engine.enable_result_timing();
            engine.enable_action_observations();
            let outcome = engine.run(&db);
            let telemetry = engine.telemetry_snapshot();
            let (accepted, distinct, improvements, new_bests, actions) = joint_action_values(
                outcome
                    .alns_stats
                    .as_ref()
                    .and_then(|stats| stats.joint_actions.as_ref()),
            );
            let (final_hash, final_hash_u64, final_quality) = outcome
                .builds
                .first()
                .map(|(_, build, result)| {
                    (
                        Some(hash_hex(engine.ev.build_hash(build))),
                        Some(engine.ev.build_hash(build)),
                        Some(result.dps_total()),
                    )
                })
                .unwrap_or((None, None, None));
            let observations = outcome
                .alns_stats
                .as_ref()
                .and_then(|stats| stats.joint_actions.as_ref())
                .and_then(|actions| actions.attempt_observations.as_ref());
            let first_movement_ms = observations
                .and_then(|rows| {
                    let mut elapsed = Duration::ZERO;
                    for row in rows {
                        elapsed += row.wall_time;
                        if row.distinct_candidate {
                            return Some(elapsed.as_secs_f64() * 1000.0);
                        }
                    }
                    None
                });
            let first_improvement_ms = observations
                .and_then(|rows| rows.iter().find(|row| row.improving))
                .map(|_| {
                    telemetry
                        .front_improvements
                        .first()
                        .map(|event| event.elapsed.as_secs_f64() * 1000.0)
                        .unwrap_or_default()
                });
            let nearest = outcome.builds.first().and_then(|(_, final_build, _)| {
                builds
                    .iter()
                    .enumerate()
                    .map(|(candidate, source)| (candidate, distance(final_build, source, &db)))
                    .min_by_key(|(_, d)| distance_key(d))
            });
            let nearest_start_family = nearest
                .as_ref()
                .map(|(candidate, _)| START_NAMES[*candidate].to_owned());
            let crossed_family = nearest
                .as_ref()
                .is_some_and(|(candidate, _)| *candidate != index);
            let final_distance = outcome
                .builds
                .first()
                .map(|(_, final_build, _)| distance(build, final_build, &db));
            report.cells.push(Cell {
                family: START_NAMES[index].to_owned(),
                label: report.starts[index].label.clone(),
                seed,
                start_hash: hash_hex(start_hash_u64),
                start_hash_u64,
                final_hash,
                final_hash_u64,
                start_practical_quality: start_quality,
                final_practical_quality: final_quality,
                start_archive_points,
                final_archive_points: outcome.archive.len(),
                accepted,
                distinct_candidates: distinct,
                improvements,
                new_bests,
                first_movement_ms,
                first_improvement_ms,
                work: outcome.work,
                elapsed_ms: outcome.elapsed.as_secs_f64() * 1000.0,
                stop: {
                    let reasons = cap_reasons(outcome.work);
                    if reasons.is_empty() {
                        if outcome.elapsed >= Duration::from_secs(60) {
                            "wall cap".to_owned()
                        } else {
                            "completed".to_owned()
                        }
                    } else {
                        reasons.join(" + ")
                    }
                },
                start_distance: final_distance,
                nearest_start_family,
                crossed_family,
                joint_actions: actions,
                final_front: outcome
                    .archive
                    .iter()
                    .map(|entry| entry.point.values)
                    .collect(),
                kernel_work: outcome
                    .alns_stats
                    .as_ref()
                    .and_then(|stats| stats.kernel_repairs.as_ref())
                    .map(|stats| stats.kernel_work)
                    .unwrap_or_default(),
                specialized_repair_work: outcome
                    .alns_stats
                    .as_ref()
                    .and_then(|stats| stats.kernel_repairs.as_ref())
                    .map(|stats| stats.specialized_repair_work)
                    .unwrap_or_default(),
            });
        }
    }
    report.status = "complete".to_owned();
    report.decision = decision(&report.cells, 3);
    let expected = (0..3)
        .flat_map(|family| SEEDS.iter().map(move |seed| (family, *seed)))
        .collect::<BTreeSet<_>>();
    let actual = report
        .cells
        .iter()
        .map(|cell| {
            (
                START_NAMES
                    .iter()
                    .position(|name| *name == cell.family)
                    .unwrap_or(99),
                cell.seed,
            )
        })
        .collect::<BTreeSet<_>>();
    if actual != expected {
        report.status = "partial".to_owned();
        report.error = Some(format!(
            "expected exactly {} unique cells, saw {}",
            expected.len(),
            actual.len()
        ));
        fs::write(
            out_dir.join("improve-start-sensitivity.partial.json"),
            serde_json::to_string_pretty(&report)?,
        )?;
        bail!("{}", report.error.as_deref().unwrap_or("matrix incomplete"));
    }
    fs::write(
        out_dir.join("improve-start-sensitivity.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    println!(
        "wrote {} improve start-sensitivity cells",
        report.cells.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(family: &str, seed: u64) -> Cell {
        Cell {
            family: family.to_owned(),
            label: "REAL-SOURCE".to_owned(),
            seed,
            start_hash: "a".to_owned(),
            start_hash_u64: 1,
            final_hash: None,
            final_hash_u64: None,
            start_practical_quality: 1.0,
            final_practical_quality: Some(1.0),
            start_archive_points: 1,
            final_archive_points: 1,
            accepted: 0,
            distinct_candidates: 0,
            improvements: 0,
            new_bests: 0,
            first_movement_ms: None,
            first_improvement_ms: None,
            work: Default::default(),
            elapsed_ms: 1.0,
            stop: "completed".to_owned(),
            start_distance: None,
            nearest_start_family: None,
            crossed_family: false,
            joint_actions: BTreeMap::new(),
            final_front: Vec::new(),
            kernel_work: Default::default(),
            specialized_repair_work: Default::default(),
        }
    }

    #[test]
    fn work_cap_precedes_wall_completion() {
        let mut cells = Vec::new();
        for family in START_NAMES.iter().take(2) {
            for seed in SEEDS {
                cells.push(cell(family, seed));
            }
        }
        cells[0].work.full_evaluator_requests = FULL_EVALUATOR_CAP;
        let result = decision(&cells, 3);
        assert_eq!(result["outcome"], "RESOURCE-LIMITED");
        assert_eq!(result["checks"]["full_evaluator_cap_hits"], 1);
    }

    #[test]
    fn even_median_uses_two_middle_values() {
        let mut values = [1.0, 9.0, 3.0, 7.0];
        assert_eq!(conventional_median(&mut values), 5.0);
    }

    #[test]
    fn provenance_mismatch_fails_closed() {
        let entry = json!({
            "input_class": "SOURCE-DERIVED / NORMALIZED",
            "study_spec": "evidence/m27/real-starts/survivalist.json",
            "source_mastery": [50, 0]
        });
        let error = validate_contract_entry(
            "Family A",
            Path::new("evidence/m27/real-starts/survivalist.json"),
            &entry,
        )
        .expect_err("a normalized source must not satisfy a genuine request");
        assert!(error.to_string().contains("input class mismatch"));
    }

    #[test]
    fn exact_three_by_four_matrix_is_required() {
        let mut cells = Vec::new();
        for family in START_NAMES {
            for seed in SEEDS {
                cells.push(cell(family, seed));
            }
        }
        assert_eq!(decision(&cells, 3)["checks"]["exact_cell_count"], true);
    }
}
