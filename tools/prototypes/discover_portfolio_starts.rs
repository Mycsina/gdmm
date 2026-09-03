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
    build_policy::{self, CompiledBuildPolicy, MasteryPolicy, PolicyCompile, SkillPin, SkillPinKind, UserPolicy},
    build_spec::{Build, DevotionSet, GearChoice, SkillPoints},
    charsheet::CharConfig,
    devotions,
    items::{self, ItemDb, Slot, SLOTS},
    skills,
    store,
    validation::BuildValidator,
    vocab::StatVocab,
};
use gd_search::constraint_kernel::{
    ConstraintKernel, Layer1Candidates, Layer1Outcome, RepairOutcome, RestrictedRepairRequest,
};
use gd_search::{
    alns::{JointActionSelector, KernelRepairConfig, SearchMode},
    archive::{Archive, ArchiveConfig, ArchiveEntry, ArchiveReplayStats},
    search::{Baseline, Objective, SearchConfig},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

const COHORT: &[(&str, [u8; 2], &str, &str)] = &[
    ("attacker-cadence", [1, 2], "records/skills/playerclass01/cadence1.dbr", "attacker"),
    ("attacker-onslaught", [2, 10], "records/skills/playerclass10/onslaught1.dbr", "attacker"),
    ("caster-grenado", [2, 5], "records/skills/playerclass02/grenado1.dbr", "caster"),
    ("caster-arcanemissile", [5, 7], "records/skills/playerclass05/arcanemissile.dbr", "caster"),
    ("channel-aetherray-1-5", [1, 5], "records/skills/playerclass05/aetherray1.dbr", "channel"),
    ("channel-aetherray-5-7", [5, 7], "records/skills/playerclass05/aetherray1.dbr", "channel"),
    ("pet-hellhound", [1, 3], "records/skills/playerclass03/summon_hellhound1.dbr", "pet"),
    ("pet-briarthorn", [2, 6], "records/skills/playerclass06/summon_briarthorn1.dbr", "pet"),
    ("dot-pox", [3, 4], "records/skills/playerclass03/pox1.dbr", "dot"),
    ("dot-devouringswarm", [2, 6], "records/skills/playerclass06/devouringswarm1.dbr", "dot"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartRecord {
    skeleton: String,
    family: String,
    pair: [u8; 2],
    main_skill: String,
    variant: String,
    status: String,
    hash: Option<String>,
    changed_slots: Vec<String>,
    gates: Option<GateRecord>,
    build_spec: Option<serde_json::Value>,
    distinct: Option<bool>,
    error: Option<String>,
    elapsed_ms: f64,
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
}

#[derive(Debug, Serialize)]
struct ProvenanceSidecar<'a> {
    format: &'static str,
    game_dir: &'a str,
    game_version: &'a str,
    version_source: &'a str,
    data_fingerprint: &'a str,
    skeleton_source: &'a str,
    cohort: &'static [(&'static str, [u8; 2], &'static str, &'static str)],
    start_factory: &'static str,
    gates: [&'static str; 6],
    lns_matrix: &'static str,
    archive_replay: &'static str,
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
    let character = CharConfig::from_allocations(template.level, template.attributes, template.mastery);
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
    let character = CharConfig::from_allocations(baseline.level, baseline.attributes, baseline.mastery);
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
            value.changed_slots.iter().map(|x| x.slot.name().to_owned()).collect(),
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

fn record_ok(
    skeleton: &str,
    family: &str,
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
        family: family.to_owned(),
        pair,
        main_skill: main_skill.to_owned(),
        variant: variant.to_owned(),
        status: "validated".to_owned(),
        hash: Some(hash_hex(evaluator.build_hash(build))),
        changed_slots,
        gates: Some(gates),
        build_spec: Some(gd_search::archive::build_spec_json(
            build,
            &gd_model::damage::TargetProfile::default(),
        )),
        distinct: None,
        error: None,
        elapsed_ms,
    }
}

fn record_err(
    skeleton: &str,
    family: &str,
    pair: [u8; 2],
    main_skill: &str,
    variant: &str,
    error: String,
    elapsed_ms: f64,
) -> StartRecord {
    StartRecord {
        skeleton: skeleton.to_owned(),
        family: family.to_owned(),
        pair,
        main_skill: main_skill.to_owned(),
        variant: variant.to_owned(),
        status: "failed".to_owned(),
        hash: None,
        changed_slots: Vec::new(),
        gates: None,
        build_spec: None,
        distinct: None,
        error: Some(error),
        elapsed_ms,
    }
}

/// The exact compatible LNS configuration used by the eventual 60-cell
/// study. This helper is intentionally not called by this feasibility binary.
/// It makes the study matrix auditable without silently running it here.
#[allow(dead_code)]
fn uniform_lns_config(
    build: &Build,
    policy: &CompiledBuildPolicy,
    classes: [u8; 2],
    main_skill: &str,
    seed: u64,
) -> SearchConfig {
    SearchConfig {
        classes,
        main_skill: Some(main_skill.to_owned()),
        budget_evals: Some(2_000),
        objective: Objective::Dps,
        baseline: Baseline::default(),
        constraints: BuildConstraints::ultimate(),
        level: 100,
        enemy_resist: [0.0; gd_model::damage::N_TYPES],
        enemy_da: 2_200.0,
        enemy_armor: 1_500.0,
        enemy_absorption: 70.0,
        enemy_freeze_eligible: false,
        enemy_pack_size: 1.0,
        enemy_pack_radius: 6.0,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(60),
        top_n: 1,
        seed,
        roll_mode: gd_model::rolls::RollMode::Nominal,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(gd_rotation::RotationConfig::default()),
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
#[allow(dead_code)]
fn replay_archive(entries: Vec<ArchiveEntry>) -> Result<(Archive, ArchiveReplayStats), String> {
    let mut archive = Archive::new(ArchiveConfig::default());
    archive
        .replay_diagnosed(entries)
        .map(|stats| (archive, stats))
        .map_err(|error| format!("archive replay rejected malformed entry: {error:?}"))
}

fn skeleton_source(path: &Path) -> Result<()> {
    let raw: gd_model::skeleton::SkeletonFile = serde_json::from_str(
        &fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?,
    )?;
    if raw.format != gd_model::skeleton::SKELETONS_FORMAT {
        bail!("{} has unexpected format {:?}", path.display(), raw.format);
    }
    for (id, pair, skill, family) in COHORT {
        if !raw.skeletons.iter().any(|s| s.mastery_pair == *pair && s.main_skill == *skill) {
            bail!("cohort skeleton {id} ({family}) is absent from {}", path.display());
        }
    }
    Ok(())
}

fn main() -> Result<()> {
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
    skeleton_source(&skeleton_path)?;
    fs::create_dir_all(&out_dir)?;

    let store = store::load_model_store(&game_dir)?;
    let fingerprint = store.provenance.fingerprint();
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
        COHORT.len(), store.provenance.game_version, fingerprint
    );
    let mut starts = Vec::with_capacity(COHORT.len() * 3);
    for (id, pair, main_skill, family) in COHORT {
        let template = template(*pair, main_skill);
        let compiled = policy(*pair, &trees, &items, &devdb, main_skill)?;
        let started = Instant::now();
        let base = solve_start(&template, &compiled, &domains, &evaluator, &validator, &constraints);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let base = match base {
            Ok((build, gates)) => {
                println!("  {id} S0 validated hash={}", hash_hex(evaluator.build_hash(&build)));
                starts.push(record_ok(id, family, *pair, main_skill, "S0", &build, Vec::new(), &evaluator, gates, elapsed));
                build
            }
            Err(error) => {
                println!("  {id} S0 failed: {error}");
                starts.push(record_err(id, family, *pair, main_skill, "S0", error, elapsed));
                for variant in ["S1", "S2"] {
                    starts.push(record_err(
                        id,
                        family,
                        *pair,
                        main_skill,
                        variant,
                        "not attempted: S0 did not produce an ordinary feasible baseline".to_owned(),
                        0.0,
                    ));
                }
                continue;
            }
        };

        for (variant, slots, min, max) in [
            ("S1", BTreeSet::from([Slot::Head, Slot::Shoulders]), 1, 2),
            ("S2", BTreeSet::from([Slot::Ring1, Slot::Ring2, Slot::Waist, Slot::Amulet]), 2, 4),
        ] {
            let started = Instant::now();
            match repair_start(&base, &compiled, &domains, &evaluator, &validator, &constraints, slots, min, max) {
                Ok((build, changed, gates)) => {
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    println!("  {id} {variant} validated hash={} changed={changed:?}", hash_hex(evaluator.build_hash(&build)));
                    starts.push(record_ok(id, family, *pair, main_skill, variant, &build, changed, &evaluator, gates, elapsed));
                }
                Err(error) => {
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    println!("  {id} {variant} failed: {error}");
                    starts.push(record_err(id, family, *pair, main_skill, variant, error, elapsed));
                }
            }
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
            start.error = Some("canonical hash duplicated another start for this skeleton".to_owned());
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
        .map(|x| x.family.as_str())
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
    };
    fs::write(out_dir.join("starts.json"), serde_json::to_string_pretty(&study)?)?;
    let game_dir_text = game_dir.display().to_string();
    let skeleton_path_text = skeleton_path.display().to_string();
    let provenance = ProvenanceSidecar {
        format: "gdmm-m27-discover-portfolio-provenance-v1",
        game_dir: &game_dir_text,
        game_version: &study.game_version,
        version_source: &study.version_source,
        data_fingerprint: &study.data_fingerprint,
        skeleton_source: &skeleton_path_text,
        cohort: COHORT,
        start_factory: "ConstraintKernel::solve S0; RestrictedRepair S1 free={Head,Shoulders} min=1 max=2; RestrictedRepair S2 free={Ring1,Ring2,Waist,Amulet} min=2 max=4",
        gates: ["complete", "validator", "policy", "requirements", "constraint_report", "set_parity"],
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
    Ok(())
}
