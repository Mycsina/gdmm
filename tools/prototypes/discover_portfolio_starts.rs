//! Bounded M27 discover-portfolio start feasibility study.
//!
//! This is an evidence-only harness. It creates ordinary canonical Builds
//! with the production Layer-1 kernel, then creates two deterministic
//! restricted-repair variants per skeleton. It deliberately does not run
//! ALNS/LNS or modify the product discover path.

use anyhow::{Context, Result, bail};
use gd_constraints::{HighsBackend, SolveLimits};
use gd_data::provenance::sha256_hex;
use gd_evaluator::{build::Evaluator, quality::BuildConstraints};
use gd_model::{
    build_policy::{
        self, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SkillPin, SkillPinKind, UserPolicy,
    },
    build_spec::{Build, DevotionSet, GearChoice, SkillPoints},
    charsheet::CharConfig,
    devotions,
    items::{self, ItemDb, SLOTS, Slot},
    skills, store,
    validation::BuildValidator,
    vocab::StatVocab,
};
use gd_search::constraint_kernel::{
    ConstraintKernel, Layer1Candidates, Layer1Outcome, RepairOutcome, RestrictedRepairRequest,
};
use gd_search::{
    alns::{JointActionSelector, KernelRepairConfig, SearchMode},
    archive::{Archive, ArchiveConfig, ArchiveEntry, ArchiveReplayStats},
    search::{Baseline, Objective, SearchConfig, SearchEngine},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

const COHORT: &[(&str, [u8; 2], &str, &str)] = &[
    (
        "attacker-cadence",
        [1, 2],
        "records/skills/playerclass01/cadence1.dbr",
        "attacker",
    ),
    (
        "attacker-onslaught",
        [2, 10],
        "records/skills/playerclass10/onslaught1.dbr",
        "attacker",
    ),
    (
        "caster-grenado",
        [2, 5],
        "records/skills/playerclass02/grenado1.dbr",
        "caster",
    ),
    (
        "caster-arcanemissile",
        [5, 7],
        "records/skills/playerclass05/arcanemissile.dbr",
        "caster",
    ),
    (
        "channel-aetherray-1-5",
        [1, 5],
        "records/skills/playerclass05/aetherray1.dbr",
        "channel",
    ),
    (
        "channel-aetherray-5-7",
        [5, 7],
        "records/skills/playerclass05/aetherray1.dbr",
        "channel",
    ),
    (
        "pet-hellhound",
        [1, 3],
        "records/skills/playerclass03/summon_hellhound1.dbr",
        "pet",
    ),
    (
        "pet-briarthorn",
        [2, 6],
        "records/skills/playerclass06/summon_briarthorn1.dbr",
        "pet",
    ),
    (
        "dot-pox",
        [3, 4],
        "records/skills/playerclass03/pox1.dbr",
        "dot",
    ),
    (
        "dot-devouringswarm",
        [2, 6],
        "records/skills/playerclass06/devouringswarm1.dbr",
        "dot",
    ),
];

const TARGET_PROFILE_NAME: &str = "boss";
const EXECUTION_PROFILE_NAME: &str = "practical";
const ARCHIVE_SCHEMA_NAME: &str = "legacy-eight-dimension-v1";
const LNS_MODE_ARG: &str = "--run-lns";

fn policy_identity(classes: [u8; 2], main_skill: &str) -> String {
    let descriptor = serde_json::json!({
        "masteries": classes,
        "skill_pins": [{"skill": main_skill, "kind": "minimum", "value": 1}],
        "gear": "player_usable",
        "devotions": "unrestricted",
    });
    sha256_hex(descriptor.to_string().as_bytes())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartRecord {
    skeleton: String,
    authoritative_playstyle: String,
    study_family: String,
    pair: [u8; 2],
    main_skill: String,
    policy_identity: String,
    variant: String,
    status: String,
    hash: Option<String>,
    changed_slots: Vec<String>,
    gates: Option<GateRecord>,
    build_spec: Option<serde_json::Value>,
    distinct: Option<bool>,
    distance_from_s0: Option<StartDistance>,
    error: Option<String>,
    elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartDistance {
    gear_base_hamming: usize,
    skill_l1: u32,
    devotion_symmetric_difference: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PairwiseDistance {
    skeleton: String,
    left: String,
    right: String,
    distance: StartDistance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GateRecord {
    complete: bool,
    validator: bool,
    policy: bool,
    requirements: bool,
    constraint_report: bool,
    set_parity: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct StudyFile {
    format: String,
    game_dir: String,
    game_version: String,
    version_source: String,
    data_fingerprint: String,
    source_sha256: String,
    code_commit: String,
    executable_sha256: String,
    evaluator_semantic_version: String,
    target_profile: String,
    execution_profile: String,
    archive_schema: String,
    policy_identity: String,
    skeleton_source: String,
    cohort_size: usize,
    requested_starts: usize,
    validated_starts: usize,
    duplicate_start_losses: usize,
    distinct_validated_skeletons: usize,
    unique_validated_hashes: usize,
    duplicate_basin_rate: f64,
    basin_coverage: f64,
    validated_families: usize,
    starts: Vec<StartRecord>,
    pairwise_distances: Vec<PairwiseDistance>,
}

#[derive(Debug, Serialize)]
struct ProvenanceSidecar<'a> {
    format: &'static str,
    game_dir: &'a str,
    game_version: &'a str,
    version_source: &'a str,
    data_fingerprint: &'a str,
    source_sha256: String,
    code_commit: &'a str,
    executable_sha256: String,
    evaluator_semantic_version: &'static str,
    target_profile: &'static str,
    execution_profile: &'static str,
    archive_schema: &'static str,
    policy_identity: String,
    skeleton_source: &'a str,
    cohort: &'static [(&'static str, [u8; 2], &'static str, &'static str)],
    start_factory: &'static str,
    gates: [&'static str; 6],
    lns_matrix: &'static str,
    archive_replay: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct LnsArchiveRecord {
    hash: String,
    point: [f32; 8],
    build_spec: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
struct LnsRunRecord {
    skeleton: String,
    authoritative_playstyle: String,
    study_family: String,
    variant: String,
    policy_identity: String,
    seed: u64,
    starting_hash: String,
    starting_dps: f32,
    evaluation_path: &'static str,
    final_hash: Option<String>,
    final_dps: Option<f32>,
    final_front: Vec<LnsArchiveRecord>,
    evals: u64,
    elapsed_ms: f64,
    first_feasible_ms: Option<f64>,
    work: gd_evaluator::cache::WorkSnapshot,
    telemetry: gd_search::search::SearchTelemetry,
    archive_replay: ReplayAccounting,
    cross_family_movement: Option<CrossFamilyMovement>,
}

#[derive(Debug, Clone, Serialize)]
struct ReplayAccounting {
    input_entries: usize,
    accepted: usize,
    duplicate_hash: usize,
    dominated: usize,
    same_cell: usize,
    occupied_cells: usize,
    final_members: usize,
    retained_families: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct CrossFamilyMovement {
    nearest_skeleton: String,
    nearest_variant: String,
    nearest_family: String,
    gear_base_hamming: usize,
    skill_l1: u32,
    devotion_symmetric_difference: usize,
    crossed_family: bool,
}

#[derive(Debug, Serialize)]
struct GroupReplayRecord {
    name: String,
    validated_starts: usize,
    distinct_start_hashes: usize,
    duplicate_basin_rate: f64,
    replay: ReplayAccounting,
}

#[derive(Debug, Serialize)]
struct LnsStudyFile {
    format: &'static str,
    matrix_status: String,
    matrix_error: Option<String>,
    game_dir: String,
    game_version: String,
    version_source: String,
    data_fingerprint: String,
    source_sha256: String,
    code_commit: String,
    executable_sha256: String,
    evaluator_semantic_version: &'static str,
    target_profile: &'static str,
    execution_profile: &'static str,
    archive_schema: &'static str,
    policy_identity: String,
    scheduler: &'static str,
    budgets: serde_json::Value,
    runs: Vec<LnsRunRecord>,
    per_skeleton: Vec<GroupReplayRecord>,
    per_family: Vec<GroupReplayRecord>,
    pooled_replay: ReplayAccounting,
    pooled_archive: Vec<LnsArchiveRecord>,
}

const EXPECTED_SEEDS: [u64; 2] = [17, 41];

fn expected_lns_cells() -> BTreeSet<(String, String, u64)> {
    COHORT
        .iter()
        .flat_map(|(skeleton, _, _, _)| {
            ["S0", "S1", "S2"].into_iter().flat_map(move |variant| {
                EXPECTED_SEEDS
                    .into_iter()
                    .map(move |seed| ((*skeleton).to_owned(), variant.to_owned(), seed))
            })
        })
        .collect()
}

fn validate_lns_matrix(runs: &[LnsRunRecord]) -> Result<(), String> {
    let expected = expected_lns_cells();
    let mut seen = BTreeSet::new();
    let mut duplicates = Vec::new();
    for run in runs {
        let cell = (run.skeleton.clone(), run.variant.clone(), run.seed);
        if !seen.insert(cell.clone()) {
            duplicates.push(format!("{}/{}/seed={}", cell.0, cell.1, cell.2));
        }
    }
    let missing = expected
        .difference(&seen)
        .map(|(skeleton, variant, seed)| format!("{skeleton}/{variant}/seed={seed}"))
        .collect::<Vec<_>>();
    let unexpected = seen
        .difference(&expected)
        .map(|(skeleton, variant, seed)| format!("{skeleton}/{variant}/seed={seed}"))
        .collect::<Vec<_>>();
    if duplicates.is_empty() && missing.is_empty() && unexpected.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "LNS matrix incomplete: expected {} unique cells, saw {}; duplicates={duplicates:?}; missing={missing:?}; unexpected={unexpected:?}",
            expected.len(),
            seen.len()
        ))
    }
}

fn validate_group_completeness(
    per_skeleton: &[GroupReplayRecord],
    per_family: &[GroupReplayRecord],
) -> Result<(), String> {
    let expected_skeletons = COHORT
        .iter()
        .map(|(id, _, _, _)| (*id).to_owned())
        .collect::<BTreeSet<_>>();
    let expected_families = ["attacker", "caster", "channel", "pet", "dot"]
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    let skeletons = per_skeleton
        .iter()
        .map(|group| group.name.clone())
        .collect::<BTreeSet<_>>();
    let families = per_family
        .iter()
        .map(|group| group.name.clone())
        .collect::<BTreeSet<_>>();
    if skeletons == expected_skeletons
        && families == expected_families
        && per_skeleton.len() == expected_skeletons.len()
        && per_family.len() == expected_families.len()
    {
        Ok(())
    } else {
        Err(format!(
            "aggregate groups incomplete: skeletons={skeletons:?} expected={expected_skeletons:?}; families={families:?} expected={expected_families:?}"
        ))
    }
}

fn evaluator<'a>(
    trees: &'a [skills::ClassTree],
    items: &'a ItemDb,
    vocab: &'a StatVocab,
    db: &'a devotions::DevotionDb,
    fingerprint: &str,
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
        data_fingerprint: gd_evaluator::hashes::hash_str(0, fingerprint),
        hash_values: HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

fn domains(db: &ItemDb) -> BTreeMap<Slot, Layer1Candidates> {
    SLOTS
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

fn policy(
    classes: [u8; 2],
    trees: &[skills::ClassTree],
    items: &ItemDb,
    devotions: &devotions::DevotionDb,
    main_skill: &str,
) -> Result<CompiledBuildPolicy> {
    let user = UserPolicy {
        masteries: MasteryPolicy::Fixed(classes),
        skills: build_policy::SkillPolicy {
            pins: vec![SkillPin {
                skill: main_skill.to_owned(),
                kind: SkillPinKind::Minimum(1),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: None,
            trees,
            items,
            devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("policy compile failed: {error}"))
}

fn template(classes: [u8; 2], main_skill: &str) -> Build {
    let mut skills = SkillPoints::default();
    // The skeleton pin is a minimum-one requirement. Keeping the seed at one
    // avoids inventing a rank that can exceed a skill's current hard cap (for
    // example Bloody Pox), while the ordinary optimizer can allocate later.
    skills.points.insert(main_skill.to_owned(), 1);
    Build {
        level: 100,
        classes,
        mastery: [50, 50],
        attributes: [0, 0, 0],
        skills,
        devotions: DevotionSet::default(),
        gear: GearChoice::default(),
        main_skill: Some(main_skill.to_owned()),
        ..Build::default()
    }
}

fn gate_record(g: &gd_search::constraint_kernel::AuthoritativeGates) -> GateRecord {
    GateRecord {
        complete: g.complete,
        validator: g.validator,
        policy: g.policy,
        requirements: g.requirements,
        constraint_report: g.constraint_report,
        set_parity: g.set_parity,
    }
}

fn hash_hex(hash: u64) -> String {
    sha256_hex(&hash.to_le_bytes())
}

fn solve_start(
    template: &Build,
    policy: &CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &Evaluator<'_>,
    validator: &BuildValidator<'_>,
    constraints: &BuildConstraints,
) -> Result<(Build, GateRecord), String> {
    let character =
        CharConfig::from_allocations(template.level, template.attributes, template.mastery);
    let request = gd_search::constraint_kernel::Layer1ServiceRequest {
        template: template.clone(),
        candidates: domains.clone(),
        fixed: BTreeMap::new(),
        preserve_all: BTreeSet::new(),
        policy: Some(policy),
        baseline: None,
        constraints,
        evaluator,
        character: &character,
        validator,
        limits: SolveLimits::default(),
    };
    let mut kernel = ConstraintKernel::new(HighsBackend::new());
    match kernel.solve(&request) {
        Layer1Outcome::Validated(value) => Ok((value.build, gate_record(&value.gates))),
        Layer1Outcome::Infeasible { diagnostics, .. }
        | Layer1Outcome::Limit { diagnostics, .. }
        | Layer1Outcome::BackendFailure { diagnostics, .. } => {
            Err(format!("{}: {}", diagnostics.code, diagnostics.message))
        }
        Layer1Outcome::InvalidRequest { error }
        | Layer1Outcome::TranslationFailure { error, .. } => Err(error.to_string()),
        Layer1Outcome::AuthoritativeRejection { error, gates, .. } => {
            Err(format!("{error}; gates={:?}", gate_record(&gates)))
        }
    }
}

fn repair_start(
    baseline: &Build,
    policy: &CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &Evaluator<'_>,
    validator: &BuildValidator<'_>,
    constraints: &BuildConstraints,
    slots: BTreeSet<Slot>,
    min_changes: u32,
    max_changes: u32,
) -> Result<(Build, Vec<String>, GateRecord), String> {
    let character =
        CharConfig::from_allocations(baseline.level, baseline.attributes, baseline.mastery);
    let candidates = slots
        .iter()
        .filter_map(|slot| domains.get(slot).cloned().map(|domain| (*slot, domain)))
        .collect::<BTreeMap<_, _>>();
    let request = RestrictedRepairRequest {
        baseline,
        free_slots: slots,
        candidates,
        policy: Some(policy),
        constraints,
        evaluator,
        character: &character,
        validator,
        limits: SolveLimits::default(),
        min_base_changes: Some(min_changes),
        max_base_changes: Some(max_changes),
    };
    let mut kernel = ConstraintKernel::new(HighsBackend::new());
    match kernel.repair(&request) {
        RepairOutcome::Repaired(value) => Ok((
            value.build,
            value
                .changed_slots
                .iter()
                .map(|x| x.slot.name().to_owned())
                .collect(),
            gate_record(&value.gates),
        )),
        RepairOutcome::Infeasible { diagnostics, .. }
        | RepairOutcome::Limit { diagnostics, .. }
        | RepairOutcome::BackendFailure { diagnostics, .. } => {
            Err(format!("{}: {}", diagnostics.code, diagnostics.message))
        }
        RepairOutcome::InvalidBaseline { error } | RepairOutcome::InvalidRequest { error } => {
            Err(error.to_string())
        }
        RepairOutcome::TranslationFailure { error, .. }
        | RepairOutcome::AuthoritativeRejection { error, .. } => Err(error.to_string()),
    }
}

/// Keep a restricted-repair candidate pool from reusing a baseline item. This
/// is study-only distance control: candidate semantics still come entirely
/// from the production ItemDb and the kernel remains capped at four free
/// slots per request.
fn domains_excluding_baseline(
    domains: &BTreeMap<Slot, Layer1Candidates>,
    slots: &BTreeSet<Slot>,
    baseline: &Build,
) -> BTreeMap<Slot, Layer1Candidates> {
    slots
        .iter()
        .filter_map(|slot| {
            let baseline_item = baseline.gear.items.get(slot);
            let candidates = domains
                .get(slot)?
                .0
                .iter()
                .filter(|path| Some(*path) != baseline_item)
                .cloned()
                .collect::<Vec<_>>();
            Some((*slot, Layer1Candidates(candidates)))
        })
        .collect()
}

/// Build S2 through two disjoint production restricted-repair calls. The
/// kernel intentionally accepts at most four free slots, so the study does
/// not widen that topology; chaining the calls gives an honest eight-slot
/// minimum distance from S0 while each request remains a normal full-gear
/// repair with authoritative gates.
fn repair_s2(
    baseline: &Build,
    policy: &CompiledBuildPolicy,
    domains: &BTreeMap<Slot, Layer1Candidates>,
    evaluator: &Evaluator<'_>,
    validator: &BuildValidator<'_>,
    constraints: &BuildConstraints,
) -> Result<(Build, Vec<String>, GateRecord), String> {
    let first_slots = BTreeSet::from([Slot::Feet, Slot::Hands, Slot::Ring1, Slot::Ring2]);
    let second_slots = BTreeSet::from([Slot::Waist, Slot::Amulet, Slot::Medal, Slot::Relic]);
    let first_domains = domains_excluding_baseline(domains, &first_slots, baseline);
    let (first, mut changed_first, _) = repair_start(
        baseline,
        policy,
        &first_domains,
        evaluator,
        validator,
        constraints,
        first_slots,
        4,
        4,
    )?;
    let second_domains = domains_excluding_baseline(domains, &second_slots, baseline);
    let (second, changed_second, gates) = repair_start(
        &first,
        policy,
        &second_domains,
        evaluator,
        validator,
        constraints,
        second_slots,
        4,
        4,
    )?;
    changed_first.extend(changed_second);
    Ok((second, changed_first, gates))
}

fn record_ok(
    skeleton: &str,
    authoritative_playstyle: &str,
    study_family: &str,
    pair: [u8; 2],
    main_skill: &str,
    variant: &str,
    build: &Build,
    changed_slots: Vec<String>,
    evaluator: &Evaluator<'_>,
    gates: GateRecord,
    elapsed_ms: f64,
) -> StartRecord {
    StartRecord {
        skeleton: skeleton.to_owned(),
        authoritative_playstyle: authoritative_playstyle.to_owned(),
        study_family: study_family.to_owned(),
        pair,
        main_skill: main_skill.to_owned(),
        policy_identity: policy_identity(pair, main_skill),
        variant: variant.to_owned(),
        status: "validated".to_owned(),
        hash: Some(hash_hex(evaluator.build_hash(build))),
        changed_slots,
        gates: Some(gates),
        build_spec: Some(gd_search::archive::build_spec_json(
            build,
            &gd_model::damage::TargetProfile::preset(TARGET_PROFILE_NAME)
                .expect("known target profile"),
        )),
        distinct: None,
        distance_from_s0: None,
        error: None,
        elapsed_ms,
    }
}

fn record_err(
    skeleton: &str,
    authoritative_playstyle: &str,
    study_family: &str,
    pair: [u8; 2],
    main_skill: &str,
    variant: &str,
    error: String,
    elapsed_ms: f64,
) -> StartRecord {
    StartRecord {
        skeleton: skeleton.to_owned(),
        authoritative_playstyle: authoritative_playstyle.to_owned(),
        study_family: study_family.to_owned(),
        pair,
        main_skill: main_skill.to_owned(),
        policy_identity: policy_identity(pair, main_skill),
        variant: variant.to_owned(),
        status: "failed".to_owned(),
        hash: None,
        changed_slots: Vec::new(),
        gates: None,
        build_spec: None,
        distinct: None,
        distance_from_s0: None,
        error: Some(error),
        elapsed_ms,
    }
}

const PRACTICAL_EVALUATION_PATH: &str =
    "SearchEngine::eval primary result with configured practical rotation";

fn search_target(cfg: &SearchConfig) -> gd_model::damage::TargetProfile {
    // Keep this mirror byte-for-byte aligned with SearchEngine::target. The
    // engine deliberately uses a single-target pack for its primary result.
    gd_model::damage::TargetProfile {
        resists: cfg.enemy_resist,
        da: cfg.enemy_da,
        armor: cfg.enemy_armor,
        absorption: cfg.enemy_absorption,
        freeze_eligible: cfg.enemy_freeze_eligible,
        pack_size: 1.0,
        pack_radius: cfg.enemy_pack_radius,
    }
}

fn evaluate_search_primary(
    evaluator: &Evaluator<'_>,
    build: &Build,
    cfg: &SearchConfig,
) -> gd_evaluator::build::BuildResult {
    let character = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let main_skill = build.main_skill.as_deref().or(cfg.main_skill.as_deref());
    let target = search_target(cfg);
    match cfg.rotation.as_ref() {
        Some(rotation) => gd_rotation::evaluate_rotation_targets(
            evaluator,
            build,
            main_skill,
            &[target],
            &character,
            rotation,
        )
        .into_iter()
        .next()
        .expect("one configured primary target"),
        None => evaluator.evaluate_target(build, main_skill, &target, &character),
    }
}

/// The fixed compatible-LNS configuration used by the explicit `--run-lns`
/// study mode. The default invocation never enters this path.
fn uniform_lns_config(
    build: &Build,
    policy: &CompiledBuildPolicy,
    classes: [u8; 2],
    main_skill: &str,
    seed: u64,
) -> SearchConfig {
    let target =
        gd_model::damage::TargetProfile::preset(TARGET_PROFILE_NAME).expect("known target profile");
    SearchConfig {
        classes,
        main_skill: Some(main_skill.to_owned()),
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
        timeout: std::time::Duration::from_secs(60),
        top_n: 1,
        seed,
        roll_mode: gd_model::rolls::RollMode::Nominal,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(gd_rotation::RotationConfig::for_profile(
            gd_model::execution::ExecutionProfile::preset(EXECUTION_PROFILE_NAME)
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
            limits: SolveLimits::default(),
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

/// Replay is delegated to the archive's insertion predicate. The caller must
/// provide a stable order (the start harness sorts by skeleton/variant).
fn replay_archive(entries: Vec<ArchiveEntry>) -> Result<(Archive, ArchiveReplayStats), String> {
    let mut archive = Archive::new(ArchiveConfig::default());
    archive
        .replay_diagnosed(entries)
        .map(|stats| (archive, stats))
        .map_err(|error| format!("archive replay rejected malformed entry: {error:?}"))
}

fn replay_accounting(
    entries: Vec<ArchiveEntry>,
    family_by_hash: &HashMap<u64, String>,
) -> Result<ReplayAccounting, String> {
    let input_entries = entries.len();
    let (archive, stats) = replay_archive(entries)?;
    let occupied_cells = archive
        .entries()
        .iter()
        .map(|entry| archive.config.cell(&entry.point))
        .collect::<BTreeSet<_>>()
        .len();
    let retained_families = archive
        .entries()
        .iter()
        .filter_map(|entry| family_by_hash.get(&entry.hash).cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(ReplayAccounting {
        input_entries,
        accepted: stats.inserted,
        duplicate_hash: stats.duplicate_hash,
        dominated: stats.dominated,
        same_cell: stats.same_cell,
        occupied_cells,
        final_members: archive.len(),
        retained_families,
    })
}

fn start_group_metrics<'a, I>(starts: I) -> (usize, usize, f64)
where
    I: IntoIterator<Item = &'a StartRecord>,
{
    let hashes = starts
        .into_iter()
        .filter_map(|start| {
            matches!(start.status.as_str(), "validated" | "duplicate")
                .then(|| start.hash.as_deref())
        })
        .flatten()
        .collect::<Vec<_>>();
    let unique = hashes.iter().copied().collect::<BTreeSet<_>>();
    let validated_starts = hashes.len();
    // The study records duplicate losses separately. This rate is computed
    // from attempts, not from the number of retained archive entries.
    let duplicate = validated_starts.saturating_sub(unique.len());
    (
        validated_starts,
        unique.len(),
        if validated_starts == 0 {
            0.0
        } else {
            duplicate as f64 / validated_starts as f64
        },
    )
}

fn nearest_start(
    build: &Build,
    starts: &[(String, String, String, Build)],
    source_family: &str,
) -> Option<CrossFamilyMovement> {
    starts
        .iter()
        .min_by_key(|(_, _, _, candidate)| {
            let d = start_distance(build, candidate);
            (
                d.gear_base_hamming,
                d.skill_l1,
                d.devotion_symmetric_difference,
            )
        })
        .map(|(skeleton, variant, family, candidate)| {
            let d = start_distance(build, candidate);
            CrossFamilyMovement {
                nearest_skeleton: skeleton.clone(),
                nearest_variant: variant.clone(),
                nearest_family: family.clone(),
                gear_base_hamming: d.gear_base_hamming,
                skill_l1: d.skill_l1,
                devotion_symmetric_difference: d.devotion_symmetric_difference,
                crossed_family: family != source_family,
            }
        })
}

/// Run the configured study matrix only when explicitly requested. The
/// default invocation remains the 30-start feasibility phase, so a costly
/// local-search matrix cannot be launched accidentally by a validation run.
fn run_lns_study(
    game_dir: &Path,
    game_version: &str,
    version_source: &str,
    fingerprint: &str,
    source_sha256: &str,
    code_commit: &str,
    executable_sha256: &str,
    skeleton_path: &Path,
    starts: &[StartRecord],
    builds_by_skeleton: &BTreeMap<String, Vec<(String, Build)>>,
    trees: &[skills::ClassTree],
    items: &ItemDb,
    vocab: &StatVocab,
    devdb: &devotions::DevotionDb,
    out_dir: &Path,
) -> Result<()> {
    let mut runs = Vec::new();
    let mut pooled_entries = Vec::new();
    let mut entries_by_skeleton: BTreeMap<String, Vec<ArchiveEntry>> = BTreeMap::new();
    let mut entries_by_family: BTreeMap<String, Vec<ArchiveEntry>> = BTreeMap::new();
    let mut family_by_hash = HashMap::new();
    let mut all_start_builds = Vec::new();
    for (skeleton, variants) in builds_by_skeleton {
        let Some((_, _, _, family)) = COHORT.iter().find(|(id, _, _, _)| id == skeleton) else {
            continue;
        };
        for (variant, build) in variants {
            if starts.iter().any(|start| {
                start.skeleton == *skeleton
                    && start.variant == *variant
                    && start.status == "validated"
            }) {
                all_start_builds.push((
                    skeleton.clone(),
                    variant.clone(),
                    (*family).to_owned(),
                    build.clone(),
                ));
            }
        }
    }
    let target = gd_model::damage::TargetProfile::preset(TARGET_PROFILE_NAME)
        .ok_or_else(|| anyhow::anyhow!("target profile is unavailable"))?;
    for (id, pair, main_skill, family) in COHORT {
        let authoritative_playstyle = starts
            .iter()
            .find(|start| start.skeleton == *id)
            .map(|start| start.authoritative_playstyle.as_str())
            .unwrap_or("unknown")
            .to_owned();
        let compiled = policy(*pair, trees, items, devdb, main_skill)?;
        let Some(variants) = builds_by_skeleton.get(*id) else {
            continue;
        };
        for (variant, build) in variants {
            let Some(start) = starts.iter().find(|start| {
                start.skeleton == *id && start.variant == *variant && start.status == "validated"
            }) else {
                continue;
            };
            let starting_hash = start
                .hash
                .clone()
                .ok_or_else(|| anyhow::anyhow!("validated start {id}/{variant} has no hash"))?;
            for seed in [17_u64, 41_u64] {
                let ev = evaluator(trees, items, vocab, devdb, fingerprint);
                let cfg = uniform_lns_config(build, &compiled, *pair, main_skill, seed);
                let starting_dps = evaluate_search_primary(&ev, build, &cfg).dps_total();
                let mut engine = SearchEngine::try_new(ev, cfg)
                    .map_err(|error| anyhow::anyhow!("{id}/{variant}/seed={seed}: {error}"))?;
                engine.enable_telemetry();
                engine.enable_result_timing();
                let outcome = engine.run(items);
                let telemetry = engine.telemetry_snapshot();
                let (final_hash, final_dps) = outcome
                    .builds
                    .first()
                    .map(|(_, final_build, result)| {
                        let hash_ev = evaluator(trees, items, vocab, devdb, fingerprint);
                        (
                            hash_hex(hash_ev.build_hash(final_build)),
                            result.dps_total(),
                        )
                    })
                    .map_or((None, None), |(hash, dps)| (Some(hash), Some(dps)));
                let front = outcome
                    .archive
                    .iter()
                    .map(|entry| LnsArchiveRecord {
                        hash: hash_hex(entry.hash),
                        point: entry.point.values,
                        build_spec: gd_search::archive::build_spec_json(&entry.build, &target),
                    })
                    .collect::<Vec<_>>();
                for entry in &outcome.archive {
                    family_by_hash.insert(entry.hash, (*family).to_owned());
                }
                let run_replay = replay_accounting(outcome.archive.clone(), &family_by_hash)
                    .map_err(|error| anyhow::anyhow!(error))?;
                entries_by_skeleton
                    .entry((*id).to_owned())
                    .or_default()
                    .extend(outcome.archive.iter().cloned());
                entries_by_family
                    .entry((*family).to_owned())
                    .or_default()
                    .extend(outcome.archive.iter().cloned());
                let cross_family_movement =
                    outcome.builds.first().and_then(|(_, final_build, _)| {
                        nearest_start(final_build, &all_start_builds, family)
                    });
                pooled_entries.extend(outcome.archive.iter().cloned());
                runs.push(LnsRunRecord {
                    skeleton: (*id).to_owned(),
                    authoritative_playstyle: authoritative_playstyle.clone(),
                    study_family: (*family).to_owned(),
                    variant: (*variant).to_owned(),
                    policy_identity: start.policy_identity.clone(),
                    seed,
                    starting_hash: starting_hash.clone(),
                    starting_dps,
                    evaluation_path: PRACTICAL_EVALUATION_PATH,
                    final_hash,
                    final_dps,
                    final_front: front,
                    evals: outcome.evals,
                    elapsed_ms: outcome.elapsed.as_secs_f64() * 1000.0,
                    first_feasible_ms: outcome
                        .first_feasible
                        .map(|elapsed| elapsed.as_secs_f64() * 1000.0),
                    work: outcome.work,
                    telemetry,
                    archive_replay: run_replay,
                    cross_family_movement,
                });
            }
        }
    }
    pooled_entries.sort_by(|left, right| {
        left.hash.cmp(&right.hash).then_with(|| {
            right
                .point
                .dps()
                .partial_cmp(&left.point.dps())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    let pooled_replay = replay_accounting(pooled_entries.clone(), &family_by_hash)
        .map_err(|error| anyhow::anyhow!(error))?;
    let mut per_skeleton = Vec::new();
    for (id, _, _, _) in COHORT {
        let entries = entries_by_skeleton.get(*id).cloned().unwrap_or_default();
        let (validated_starts, distinct_start_hashes, duplicate_basin_rate) =
            start_group_metrics(starts.iter().filter(|start| start.skeleton == *id));
        per_skeleton.push(GroupReplayRecord {
            name: (*id).to_owned(),
            validated_starts,
            distinct_start_hashes,
            duplicate_basin_rate,
            replay: replay_accounting(entries, &family_by_hash)
                .map_err(|error| anyhow::anyhow!(error))?,
        });
    }
    let mut per_family = Vec::new();
    for family in ["attacker", "caster", "channel", "pet", "dot"] {
        let entries = entries_by_family.get(family).cloned().unwrap_or_default();
        let (validated_starts, distinct_start_hashes, duplicate_basin_rate) =
            start_group_metrics(starts.iter().filter(|start| start.study_family == family));
        per_family.push(GroupReplayRecord {
            name: family.to_owned(),
            validated_starts,
            distinct_start_hashes,
            duplicate_basin_rate,
            replay: replay_accounting(entries, &family_by_hash)
                .map_err(|error| anyhow::anyhow!(error))?,
        });
    }
    let (archive, _) = replay_archive(pooled_entries).map_err(|error| anyhow::anyhow!(error))?;
    let pooled_archive = archive
        .entries()
        .iter()
        .map(|entry| LnsArchiveRecord {
            hash: hash_hex(entry.hash),
            point: entry.point.values,
            build_spec: gd_search::archive::build_spec_json(&entry.build, &target),
        })
        .collect();
    let study = LnsStudyFile {
        format: "gdmm-m27-discover-portfolio-lns-v1",
        matrix_status: "complete".to_owned(),
        matrix_error: None,
        game_dir: game_dir.display().to_string(),
        game_version: game_version.to_owned(),
        version_source: version_source.to_owned(),
        data_fingerprint: fingerprint.to_owned(),
        source_sha256: source_sha256.to_owned(),
        code_commit: code_commit.to_owned(),
        executable_sha256: executable_sha256.to_owned(),
        evaluator_semantic_version: gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
        target_profile: TARGET_PROFILE_NAME,
        execution_profile: EXECUTION_PROFILE_NAME,
        archive_schema: ARCHIVE_SCHEMA_NAME,
        policy_identity: "per-start; see starts.json starts[].policy_identity".to_owned(),
        scheduler: "uniform compatible joint actions",
        budgets: serde_json::json!({
            "seeds": [17, 41],
            "iterations": 128,
            "evaluator_requests": 2_000,
            "allocator_probes": 20_000,
            "wall_seconds": 60,
            "restarts": 1,
            "roll_mode": "nominal",
        }),
        runs,
        per_skeleton,
        per_family,
        pooled_replay,
        pooled_archive,
    };
    let matrix_error = validate_lns_matrix(&study.runs)
        .err()
        .or_else(|| validate_group_completeness(&study.per_skeleton, &study.per_family).err());
    if let Some(error) = matrix_error {
        let mut partial = study;
        partial.matrix_status = "partial".to_owned();
        partial.matrix_error = Some(error.clone());
        fs::write(
            out_dir.join("lns.partial.json"),
            serde_json::to_string_pretty(&partial)?,
        )?;
        bail!("{error}; wrote explicit partial evidence to lns.partial.json");
    }
    fs::write(
        out_dir.join("lns.json"),
        serde_json::to_string_pretty(&study)?,
    )?;
    println!("wrote {} LNS runs and lns.json", study.runs.len());
    let _ = skeleton_path;
    Ok(())
}

fn start_distance(left: &Build, right: &Build) -> StartDistance {
    let gear_base_hamming = SLOTS
        .iter()
        .filter(|slot| left.gear.items.get(slot) != right.gear.items.get(slot))
        .count();
    let mut skill_keys = BTreeSet::new();
    skill_keys.extend(left.skills.points.keys().cloned());
    skill_keys.extend(right.skills.points.keys().cloned());
    let skill_l1 = skill_keys
        .iter()
        .map(|key| {
            left.skills
                .points
                .get(key)
                .copied()
                .unwrap_or_default()
                .abs_diff(right.skills.points.get(key).copied().unwrap_or_default())
                as u32
        })
        .sum();
    let left_devotions = left
        .devotions
        .constellations
        .iter()
        .chain(left.devotions.stars.iter())
        .collect::<BTreeSet<_>>();
    let right_devotions = right
        .devotions
        .constellations
        .iter()
        .chain(right.devotions.stars.iter())
        .collect::<BTreeSet<_>>();
    let devotion_symmetric_difference = left_devotions
        .symmetric_difference(&right_devotions)
        .count();
    StartDistance {
        gear_base_hamming,
        skill_l1,
        devotion_symmetric_difference,
    }
}

fn skeleton_source(path: &Path) -> Result<BTreeMap<([u8; 2], String), String>> {
    let raw: gd_model::skeleton::SkeletonFile = serde_json::from_str(
        &fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?,
    )?;
    if raw.format != gd_model::skeleton::SKELETONS_FORMAT {
        bail!("{} has unexpected format {:?}", path.display(), raw.format);
    }
    let mut styles = BTreeMap::new();
    for (id, pair, skill, family) in COHORT {
        let skeleton = raw
            .skeletons
            .iter()
            .find(|s| s.mastery_pair == *pair && s.main_skill == *skill)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "cohort skeleton {id} ({family}) is absent from {}",
                    path.display()
                )
            })?;
        let style = serde_json::to_value(skeleton.playstyle)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        styles.insert((*pair, (*skill).to_owned()), style);
    }
    Ok(styles)
}

fn main() -> Result<()> {
    let run_lns = env::args().any(|arg| arg == LNS_MODE_ARG);
    let game_dir = PathBuf::from(env::args().nth(1).context("game directory")?);
    let skeleton_path = PathBuf::from(
        env::args()
            .nth(2)
            .unwrap_or_else(|| "evidence/m23/discovery-v5/discovered-skeletons.json".into()),
    );
    let out_dir = PathBuf::from(
        env::args()
            .nth(3)
            .unwrap_or_else(|| "evidence/m27/discover-portfolio".into()),
    );
    let code_commit = env::var("GDMM_STUDY_CODE_COMMIT")
        .context("GDMM_STUDY_CODE_COMMIT must identify the committed harness")?;
    let checkout_commit = Command::new("git")
        .args(["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"])
        .output()
        .context("resolve checkout commit")?;
    if !checkout_commit.status.success() {
        bail!("cannot resolve checkout commit for study identity");
    }
    let checkout_commit = String::from_utf8(checkout_commit.stdout)
        .context("checkout commit is not UTF-8")?
        .trim()
        .to_owned();
    if code_commit != checkout_commit {
        bail!(
            "GDMM_STUDY_CODE_COMMIT={code_commit:?} does not match checkout HEAD {checkout_commit}"
        );
    }
    let executable_sha256 = sha256_hex(&fs::read(env::current_exe()?)?);
    let source_bytes = fs::read(&skeleton_path)?;
    let source_sha256 = sha256_hex(&source_bytes);
    if source_sha256.trim().is_empty() {
        bail!("skeleton source hash is empty");
    }
    let evaluator_semantic_version = gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION;
    if evaluator_semantic_version.trim().is_empty() {
        bail!("evaluator semantic version is empty");
    }
    if TARGET_PROFILE_NAME.trim().is_empty()
        || gd_model::damage::TargetProfile::preset(TARGET_PROFILE_NAME).is_none()
    {
        bail!("target profile {TARGET_PROFILE_NAME:?} is not available");
    }
    if EXECUTION_PROFILE_NAME.trim().is_empty()
        || gd_model::execution::ExecutionProfile::preset(EXECUTION_PROFILE_NAME).is_none()
    {
        bail!("execution profile {EXECUTION_PROFILE_NAME:?} is not available");
    }
    if ARCHIVE_SCHEMA_NAME.trim().is_empty() {
        bail!("archive schema identity is empty");
    }
    let authoritative_styles = skeleton_source(&skeleton_path)?;
    fs::create_dir_all(&out_dir)?;

    let store = store::load_model_store(&game_dir)?;
    let fingerprint = store.provenance.fingerprint();
    if fingerprint.trim().is_empty() {
        bail!("game-data fingerprint is empty");
    }
    let mut vocab = StatVocab::new();
    let trees = skills::class_trees(&store, &mut vocab);
    let items = items::build_item_db(&store, &mut vocab);
    let devdb = devotions::build_devotion_db(&store, &mut vocab);
    let domains = domains(&items);
    let validator = BuildValidator::new(
        &trees,
        &items,
        devotions::DevotionRules::new(&devdb.constellations, &devdb.affinity, &devdb.names),
    );
    let constraints = BuildConstraints::ultimate();
    let evaluator = evaluator(&trees, &items, &vocab, &devdb, &fingerprint);

    println!(
        "m27 start feasibility: {} skeletons x 3 starts; game={} fingerprint={}",
        COHORT.len(),
        store.provenance.game_version,
        fingerprint
    );
    let mut starts = Vec::with_capacity(COHORT.len() * 3);
    let mut builds_by_skeleton: BTreeMap<String, Vec<(String, Build)>> = BTreeMap::new();
    for (id, pair, main_skill, family) in COHORT {
        let authoritative_playstyle = authoritative_styles
            .get(&(*pair, (*main_skill).to_owned()))
            .expect("validated cohort metadata")
            .as_str();
        let template = template(*pair, main_skill);
        let compiled = policy(*pair, &trees, &items, &devdb, main_skill)?;
        if policy_identity(*pair, main_skill).trim().is_empty() {
            bail!("policy identity is empty for {id}");
        }
        let started = Instant::now();
        let base = solve_start(
            &template,
            &compiled,
            &domains,
            &evaluator,
            &validator,
            &constraints,
        );
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let base = match base {
            Ok((build, gates)) => {
                println!(
                    "  {id} S0 validated hash={}",
                    hash_hex(evaluator.build_hash(&build))
                );
                builds_by_skeleton
                    .entry((*id).to_owned())
                    .or_default()
                    .push(("S0".to_owned(), build.clone()));
                starts.push(record_ok(
                    id,
                    authoritative_playstyle,
                    family,
                    *pair,
                    main_skill,
                    "S0",
                    &build,
                    Vec::new(),
                    &evaluator,
                    gates,
                    elapsed,
                ));
                build
            }
            Err(error) => {
                println!("  {id} S0 failed: {error}");
                starts.push(record_err(
                    id,
                    authoritative_playstyle,
                    family,
                    *pair,
                    main_skill,
                    "S0",
                    error,
                    elapsed,
                ));
                for variant in ["S1", "S2"] {
                    starts.push(record_err(
                        id,
                        authoritative_playstyle,
                        family,
                        *pair,
                        main_skill,
                        variant,
                        "not attempted: S0 did not produce an ordinary feasible baseline"
                            .to_owned(),
                        0.0,
                    ));
                }
                continue;
            }
        };

        for (variant, slots, min, max) in [(
            "S1",
            BTreeSet::from([Slot::Head, Slot::Shoulders, Slot::Chest, Slot::Legs]),
            4,
            4,
        )] {
            let started = Instant::now();
            match repair_start(
                &base,
                &compiled,
                &domains,
                &evaluator,
                &validator,
                &constraints,
                slots,
                min,
                max,
            ) {
                Ok((build, changed, gates)) => {
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    println!(
                        "  {id} {variant} validated hash={} changed={changed:?}",
                        hash_hex(evaluator.build_hash(&build))
                    );
                    builds_by_skeleton
                        .entry((*id).to_owned())
                        .or_default()
                        .push((variant.to_owned(), build.clone()));
                    starts.push(record_ok(
                        id,
                        authoritative_playstyle,
                        family,
                        *pair,
                        main_skill,
                        variant,
                        &build,
                        changed,
                        &evaluator,
                        gates,
                        elapsed,
                    ));
                }
                Err(error) => {
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    println!("  {id} {variant} failed: {error}");
                    starts.push(record_err(
                        id,
                        authoritative_playstyle,
                        family,
                        *pair,
                        main_skill,
                        variant,
                        error,
                        elapsed,
                    ));
                }
            }
        }
        let variant = "S2";
        let started = Instant::now();
        match repair_s2(
            &base,
            &compiled,
            &domains,
            &evaluator,
            &validator,
            &constraints,
        ) {
            Ok((build, changed, gates)) => {
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "  {id} {variant} validated hash={} changed={changed:?}",
                    hash_hex(evaluator.build_hash(&build))
                );
                builds_by_skeleton
                    .entry((*id).to_owned())
                    .or_default()
                    .push((variant.to_owned(), build.clone()));
                starts.push(record_ok(
                    id,
                    authoritative_playstyle,
                    family,
                    *pair,
                    main_skill,
                    variant,
                    &build,
                    changed,
                    &evaluator,
                    gates,
                    elapsed,
                ));
            }
            Err(error) => {
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                println!("  {id} {variant} failed: {error}");
                starts.push(record_err(
                    id,
                    authoritative_playstyle,
                    family,
                    *pair,
                    main_skill,
                    variant,
                    error,
                    elapsed,
                ));
            }
        }
    }

    let mut pairwise_distances = Vec::new();
    for (id, variants) in &builds_by_skeleton {
        for left_index in 0..variants.len() {
            for right_index in left_index + 1..variants.len() {
                let (left, left_build) = &variants[left_index];
                let (right, right_build) = &variants[right_index];
                let distance = start_distance(left_build, right_build);
                pairwise_distances.push(PairwiseDistance {
                    skeleton: id.clone(),
                    left: left.clone(),
                    right: right.clone(),
                    distance: distance.clone(),
                });
                let required_gear = match (left.as_str(), right.as_str()) {
                    ("S0", "S1") | ("S1", "S0") => 4,
                    ("S0", "S2") | ("S2", "S0") => 8,
                    ("S1", "S2") | ("S2", "S1") => 4,
                    _ => 0,
                };
                if distance.gear_base_hamming < required_gear {
                    for start in &mut starts {
                        if start.skeleton == *id
                            && (start.variant == *left || start.variant == *right)
                        {
                            start.status = "distance_failed".to_owned();
                            start.error = Some(format!(
                                "gear distance {}-{}={} below required {required_gear}",
                                left, right, distance.gear_base_hamming
                            ));
                        }
                    }
                }
            }
        }
    }

    for start in &mut starts {
        let Some(variants) = builds_by_skeleton.get(&start.skeleton) else {
            continue;
        };
        let Some((_, baseline)) = variants.iter().find(|(variant, _)| variant == "S0") else {
            continue;
        };
        if let Some((_, build)) = variants
            .iter()
            .find(|(variant, _)| variant == &start.variant)
        {
            start.distance_from_s0 = Some(start_distance(baseline, build));
        }
    }

    // Distinctness is assessed only after all three deterministic attempts for
    // a skeleton have completed. A duplicate is a valid kernel witness but is
    // not counted as an independent basin/start for the portfolio study.
    let mut hashes_by_skeleton: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for start in &starts {
        if start.status == "validated" {
            if let Some(hash) = start.hash.as_deref() {
                *hashes_by_skeleton
                    .entry(start.skeleton.clone())
                    .or_default()
                    .entry(hash.to_owned())
                    .or_default() += 1;
            }
        }
    }
    let mut duplicate_start_losses = 0;
    for start in &mut starts {
        if start.status != "validated" {
            start.distinct = None;
            continue;
        }
        let hash = start.hash.as_deref().expect("validated starts have hashes");
        let distinct = hashes_by_skeleton[&start.skeleton][hash] == 1;
        start.distinct = Some(distinct);
        if !distinct {
            duplicate_start_losses += 1;
            start.status = "duplicate".to_owned();
            start.error =
                Some("canonical hash duplicated another start for this skeleton".to_owned());
        }
    }
    let validated = starts.iter().filter(|x| x.status == "validated").count();
    let validated_before_duplicate = starts
        .iter()
        .filter(|x| x.hash.is_some() && x.gates.is_some())
        .count();
    let unique_validated_hashes = starts
        .iter()
        .filter_map(|x| (x.hash.is_some() && x.gates.is_some()).then(|| x.hash.as_deref().unwrap()))
        .collect::<BTreeSet<_>>()
        .len();
    let duplicate_basin_rate = if validated_before_duplicate == 0 {
        0.0
    } else {
        duplicate_start_losses as f64 / validated_before_duplicate as f64
    };
    let basin_coverage = if validated_before_duplicate == 0 {
        0.0
    } else {
        unique_validated_hashes as f64 / validated_before_duplicate as f64
    };
    let validated_families = starts
        .iter()
        .filter(|x| x.status == "validated")
        .map(|x| x.study_family.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let distinct_validated_skeletons = COHORT
        .iter()
        .filter(|(id, _, _, _)| {
            starts
                .iter()
                .filter(|x| x.skeleton == *id && x.status == "validated")
                .count()
                == 3
        })
        .count();
    let study = StudyFile {
        format: "gdmm-m27-discover-portfolio-starts-v1".to_owned(),
        game_dir: game_dir.display().to_string(),
        game_version: store.provenance.game_version,
        version_source: store.provenance.version_source,
        data_fingerprint: fingerprint,
        source_sha256: source_sha256.clone(),
        code_commit: code_commit.clone(),
        executable_sha256: executable_sha256.clone(),
        evaluator_semantic_version: evaluator_semantic_version.to_owned(),
        target_profile: TARGET_PROFILE_NAME.to_owned(),
        execution_profile: EXECUTION_PROFILE_NAME.to_owned(),
        archive_schema: ARCHIVE_SCHEMA_NAME.to_owned(),
        policy_identity: "per-start; see starts[].policy_identity".to_owned(),
        skeleton_source: skeleton_path.display().to_string(),
        cohort_size: COHORT.len(),
        requested_starts: COHORT.len() * 3,
        validated_starts: validated,
        duplicate_start_losses,
        distinct_validated_skeletons,
        unique_validated_hashes,
        duplicate_basin_rate,
        basin_coverage,
        validated_families,
        starts,
        pairwise_distances,
    };
    fs::write(
        out_dir.join("starts.json"),
        serde_json::to_string_pretty(&study)?,
    )?;
    let game_dir_text = game_dir.display().to_string();
    let skeleton_path_text = skeleton_path.display().to_string();
    let provenance = ProvenanceSidecar {
        format: "gdmm-m27-discover-portfolio-provenance-v1",
        game_dir: &game_dir_text,
        game_version: &study.game_version,
        version_source: &study.version_source,
        data_fingerprint: &study.data_fingerprint,
        source_sha256,
        code_commit: &study.code_commit,
        executable_sha256,
        evaluator_semantic_version: gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
        target_profile: TARGET_PROFILE_NAME,
        execution_profile: EXECUTION_PROFILE_NAME,
        archive_schema: ARCHIVE_SCHEMA_NAME,
        policy_identity: "per-start; see starts[].policy_identity".to_owned(),
        skeleton_source: &skeleton_path_text,
        cohort: COHORT,
        start_factory: "ConstraintKernel::solve S0; RestrictedRepair S1 free={Head,Shoulders,Chest,Legs} min=4 max=4; S2=two disjoint RestrictedRepair calls free={Feet,Hands,Ring1,Ring2} then {Waist,Amulet,Medal,Relic}, each min=4 max=4, excluding S0 base items",
        gates: [
            "complete",
            "validator",
            "policy",
            "requirements",
            "constraint_report",
            "set_parity",
        ],
        lns_matrix: "not run; configured helper is 10 skeletons x 3 starts x seeds={17,41}, 128 actions, 2000 evaluator requests, 20000 allocator probes, 60s",
        archive_replay: "Archive::replay_diagnosed; caller order is authoritative and rejection categories are duplicate_hash, dominated, same_cell",
    };
    fs::write(
        out_dir.join("provenance.json"),
        serde_json::to_string_pretty(&provenance)?,
    )?;
    println!(
        "validated {validated}/{} starts; wrote {} and provenance.json",
        COHORT.len() * 3,
        out_dir.join("starts.json").display()
    );
    if run_lns {
        run_lns_study(
            &game_dir,
            &study.game_version,
            &study.version_source,
            &study.data_fingerprint,
            &study.source_sha256,
            &study.code_commit,
            &study.executable_sha256,
            &skeleton_path,
            &study.starts,
            &builds_by_skeleton,
            &trees,
            &items,
            &vocab,
            &devdb,
            &out_dir,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_cell(skeleton: &str, variant: &str, seed: u64) -> LnsRunRecord {
        LnsRunRecord {
            skeleton: skeleton.to_owned(),
            authoritative_playstyle: "caster".to_owned(),
            study_family: "caster".to_owned(),
            variant: variant.to_owned(),
            policy_identity: "policy".to_owned(),
            seed,
            starting_hash: "start".to_owned(),
            starting_dps: 0.0,
            evaluation_path: PRACTICAL_EVALUATION_PATH,
            final_hash: None,
            final_dps: None,
            final_front: Vec::new(),
            evals: 0,
            elapsed_ms: 0.0,
            first_feasible_ms: None,
            work: gd_evaluator::cache::WorkSnapshot::default(),
            telemetry: gd_search::search::SearchTelemetry::default(),
            archive_replay: ReplayAccounting {
                input_entries: 0,
                accepted: 0,
                duplicate_hash: 0,
                dominated: 0,
                same_cell: 0,
                occupied_cells: 0,
                final_members: 0,
                retained_families: Vec::new(),
            },
            cross_family_movement: None,
        }
    }

    fn empty_group(name: &str) -> GroupReplayRecord {
        GroupReplayRecord {
            name: name.to_owned(),
            validated_starts: 0,
            distinct_start_hashes: 0,
            duplicate_basin_rate: 0.0,
            replay: ReplayAccounting {
                input_entries: 0,
                accepted: 0,
                duplicate_hash: 0,
                dominated: 0,
                same_cell: 0,
                occupied_cells: 0,
                final_members: 0,
                retained_families: Vec::new(),
            },
        }
    }

    fn entry(hash: u64, dps: f32) -> ArchiveEntry {
        ArchiveEntry {
            hash,
            build: Build::default(),
            point: gd_search::archive::ArchivePoint::new([dps, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        }
    }

    #[test]
    fn replay_aggregation_reports_all_nonfatal_losses_and_cells() {
        let entries = vec![
            entry(1, 1_000.0),
            entry(1, 1_100.0), // duplicate hash
            entry(2, 500.0),   // dominated
            entry(3, 1_200.0), // same cell, better representative
            entry(4, 1_100.0), // same-cell loss
            entry(5, 2_000.0), // new cell, dominates the prior one
        ];
        let family_by_hash = HashMap::from([
            (1, "attacker".to_owned()),
            (2, "caster".to_owned()),
            (3, "caster".to_owned()),
            (4, "pet".to_owned()),
            (5, "pet".to_owned()),
        ]);
        let accounting = replay_accounting(entries, &family_by_hash).expect("replay");
        assert_eq!(accounting.input_entries, 6);
        assert_eq!(accounting.accepted, 3);
        assert_eq!(accounting.duplicate_hash, 1);
        assert_eq!(accounting.dominated, 1);
        assert_eq!(accounting.same_cell, 1);
        assert_eq!(accounting.occupied_cells, 1);
        assert_eq!(accounting.final_members, 1);
        assert_eq!(accounting.retained_families, vec!["pet"]);
    }

    #[test]
    fn start_and_final_quality_name_the_same_practical_primary_path() {
        assert!(PRACTICAL_EVALUATION_PATH.contains("SearchEngine::eval"));
        assert!(PRACTICAL_EVALUATION_PATH.contains("practical rotation"));
        assert_eq!(TARGET_PROFILE_NAME, "boss");
        assert_eq!(EXECUTION_PROFILE_NAME, "practical");
    }

    #[test]
    fn start_group_metrics_counts_duplicate_attempts_not_only_retained_starts() {
        let make = |status: &str, hash: &str| StartRecord {
            skeleton: "s".to_owned(),
            authoritative_playstyle: "caster".to_owned(),
            study_family: "caster".to_owned(),
            pair: [1, 2],
            main_skill: "skill".to_owned(),
            policy_identity: "policy".to_owned(),
            variant: status.to_owned(),
            status: status.to_owned(),
            hash: Some(hash.to_owned()),
            changed_slots: Vec::new(),
            gates: None,
            build_spec: None,
            distinct: None,
            distance_from_s0: None,
            error: None,
            elapsed_ms: 0.0,
        };
        let starts = [
            make("validated", "a"),
            make("duplicate", "a"),
            make("validated", "b"),
        ];
        assert_eq!(start_group_metrics(starts.iter()), (3, 2, 1.0 / 3.0));
    }

    #[test]
    fn missing_variant_fails_matrix_validation() {
        let mut runs = expected_lns_cells()
            .into_iter()
            .map(|(skeleton, variant, seed)| run_cell(&skeleton, &variant, seed))
            .collect::<Vec<_>>();
        runs.pop();
        let error = validate_lns_matrix(&runs).expect_err("missing cell must fail closed");
        assert!(error.contains("missing"));
        assert!(error.contains("expected 60"));
    }

    #[test]
    fn duplicate_cell_fails_matrix_validation() {
        let mut runs = expected_lns_cells()
            .into_iter()
            .map(|(skeleton, variant, seed)| run_cell(&skeleton, &variant, seed))
            .collect::<Vec<_>>();
        runs.push(runs[0].clone());
        let error = validate_lns_matrix(&runs).expect_err("duplicate cell must fail closed");
        assert!(error.contains("duplicates"));
    }

    #[test]
    fn zero_count_groups_are_complete_and_present() {
        let skeletons = COHORT
            .iter()
            .map(|(id, _, _, _)| empty_group(id))
            .collect::<Vec<_>>();
        let families = ["attacker", "caster", "channel", "pet", "dot"]
            .into_iter()
            .map(empty_group)
            .collect::<Vec<_>>();
        validate_group_completeness(&skeletons, &families).expect("zero groups are valid");
    }
}
