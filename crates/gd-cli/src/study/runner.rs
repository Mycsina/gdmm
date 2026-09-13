//! The study runner: the CLI layer that wires the declared study
//! contracts (the sibling modules) onto the search/evaluator machinery.
//!
//! This layer owns the search invocation, the lineage execution, the
//! heartbeat, the signals, and the report publication. It never reinterprets
//! the declared contracts (budgets, checkpoints, fingerprints, paths,
//! schemas): those stay the single source of truth. Its responsibilities per
//! the module contract in [`crate::study`]:
//!
//! - load `data/instances/*.json` with `InstanceFile::parse` (declared hash
//!   verified fail-closed) and map it onto the search/evaluator call;
//! - build `LineageInputs` once per process (the inputs are constant within
//!   a process) and derive the per-job fingerprint per seed;
//! - scan seed directories, decide every lineage with [`decide_job`], and
//!   move superseded lineages aside;
//! - configure the one global Rayon pool, run at most two seeds at a time,
//!   publish the heartbeat every 30 s, and abort on the failure ceiling;
//! - install SIGINT/SIGTERM handlers that set the [`ShutdownRequest`] flag;
//!   the runner checks it between checkpoint writes, finishes the current
//!   checkpoint atomically, then exits with
//!   [`crate::study::GRACEFUL_SHUTDOWN_EXIT_CODE`];
//! - write checkpoints, run reports, and the study summary via the
//!   `gd_search::durable_io` writers.
//!
//! Known v1 boundaries (deliberate): a stage whose per-chain init consumes
//! its whole budget completes, checkpoints, and reports normally, with the
//! init/search breakdown surfaced on the console, in the report metrics
//! (`init_seconds`/`search_seconds`), and in the ALNS block. Warm-start
//! stages inject the parent stage's best build as the search's initial
//! incumbent and cap the per-chain init at min(60 s, 20% of the incremental
//! budget), so the ALNS loop always gets search time.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gd_model::build_spec::Build;
use gd_model::damage::TargetProfile;
use gd_model::items::SLOTS;
use gd_model::rolls::RollMode;
use gd_rotation::{EnergyModel, RotationConfig};
use gd_search::alns::{AlnsStats, SearchMode};
use gd_search::archive::{
    Archive, ArchiveConfig, Dimension, Preset, default_weights, select_preset,
};
use gd_search::oracle::OracleTelemetry;
use gd_search::search::{Objective, SearchConfig, SearchEngine, SearchOutcome};

use crate::study::{
    ArchiveMetrics, CacheMetrics, CanonicalHash, CheckpointDecision, CheckpointEnvelope,
    CheckpointExpectation, CheckpointIdentity, CheckpointParent, CheckpointState, ColdStartBudget,
    ConvergenceAssessment, ConvergenceVerdict, DEFAULT_GLOBAL_WORKERS,
    DEFAULT_HEARTBEAT_INTERVAL_SECONDS, EngineeringStatus, FailureCeiling, GameDataHash,
    GateStatus, GlobalBudget, Heartbeat, InstanceDefinition, InstanceFile, InstanceSummary,
    JobStatus, LineageInputs, MAX_SEED_CONCURRENCY, OperatorMetrics, OracleMetrics, ProgressRow,
    RotationDefinition, RunKind, RunMetrics, RunReport, STUDY_STATUS_SCHEMA, SearchDefinition,
    ShutdownRequest, StructuralDiversityMetrics, StudyProgress, StudyRelativePath, StudyStatus,
    StudySummary, TargetDefinition, WarmStartBudgetPlan, canonical_json_bytes, collect_binary_hash,
    collect_cargo_lock_hash, collect_git_revision, decide_job, game_data_files,
    incremental_seconds, new_lineage_id, read_run_report, scan_checkpoints,
    validate_checkpoint_chain, write_checkpoint, write_instance, write_run_report,
    write_study_status, write_study_summary,
};

/// The evaluator semantic version the lineage fingerprint pins. The
/// workspace ships one version for all crates, so the CLI package version is
/// the study's evaluator version until the crates diverge.
const EVALUATOR_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The declared build-constraint profile every real-data instance runs
/// under: the honest celestial profile of the existing full-scale instance
/// (the documented "honest celestial-ish target"). The instance schema
/// declares target/search only, so this profile is pinned here rather than
/// per instance; per-instance constraints would be a schema extension.
fn honest_celestial_constraints(
    difficulty: gd_evaluator::quality::Difficulty,
) -> gd_evaluator::quality::BuildConstraints {
    use gd_evaluator::quality::BuildConstraints;
    use gd_model::charsheet::CONSTRAINT_RESISTS;
    let mut constraints = BuildConstraints::ascendant();
    constraints.difficulty = difficulty;
    constraints.min_resists = [0.0; gd_model::damage::N_TYPES];
    constraints.min_overcap = [0.0; gd_model::damage::N_TYPES];
    constraints.max_overcap = [0.0; gd_model::damage::N_TYPES];
    for &t in &CONSTRAINT_RESISTS {
        constraints.min_resists[t as usize] = 80.0;
        constraints.min_overcap[t as usize] = 30.0;
        constraints.max_overcap[t as usize] = 90.0;
    }
    constraints.min_life = 15_000.0;
    constraints.min_da = 2_800.0;
    constraints.min_armor = 1_800.0;
    constraints.min_absorption = 0.0;
    constraints.actives_range = Some((1, 3));
    constraints
}

/// The study's declared exit states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudyExit {
    /// Every scheduled lineage finished (or was already complete).
    Completed,
    /// SIGINT/SIGTERM arrived; the last checkpoint was finished atomically
    /// and the process must exit with [`crate::study::GRACEFUL_SHUTDOWN_EXIT_CODE`].
    ShutdownRequested,
}

/// The typed model the study runner loads once per process (the same
/// databases the `search` command builds; the study module lives in the lib
/// crate, so the loader is mirrored here rather than reused from the binary).
struct LoadedModel {
    store: gd_model::store::Store,
    vocab: gd_model::vocab::StatVocab,
    trees: Vec<gd_model::skills::ClassTree>,
    items: gd_model::items::ItemDb,
    devotions: gd_model::devotions::DevotionDb,
}

fn load_model(game_dir: &Path) -> Result<LoadedModel, String> {
    let cache = gd_model::store_cache::CacheConfig::from_env();
    let started = Instant::now();
    let store = gd_model::store::load_store_cfg(game_dir, true, &cache)
        .map_err(|error| format!("loading the store: {error}"))?;
    print!("{}", store.provenance.render());
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    println!(
        "model built in {:.1}s (vocab {})",
        started.elapsed().as_secs_f64(),
        vocab.len()
    );
    Ok(LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    })
}

/// Resolve a declared class name (or numeric id) onto a mastery id; the same
/// rules as the `search` command's parser.
fn parse_class(store: &gd_model::store::Store, arg: &str) -> Result<u8, String> {
    if let Ok(id) = arg.parse::<u8>()
        && (1..=10).contains(&id)
    {
        return Ok(id);
    }
    let lower = arg.to_ascii_lowercase();
    for id in 1..=10u8 {
        let tag = format!("tagSkillClassName{id:02}");
        if let Some(name) = store.display_name(&tag)
            && (name.to_ascii_lowercase() == lower || name.to_ascii_lowercase().starts_with(&lower))
        {
            return Ok(id);
        }
    }
    Err(format!(
        "unknown class {arg:?} (use 1-10 or a name like Soldier)"
    ))
}

/// Map the declared target block onto the evaluator target profile. The
/// instance file was validated at load time (resists length, finite
/// non-negative values, absorption in 0-100), so no re-validation is needed.
fn make_target(definition: &TargetDefinition) -> Result<TargetProfile, String> {
    let resists: [f32; gd_model::damage::N_TYPES] = definition
        .enemy_resists
        .iter()
        .map(|value| *value as f32)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "instance enemy resists must have exactly 10 values".to_string())?;
    Ok(TargetProfile {
        resists,
        da: definition.enemy_da as f32,
        armor: definition.enemy_armor as f32,
        absorption: definition.enemy_absorption as f32,
        freeze_eligible: definition.enemy_freeze_eligible,
        ..Default::default()
    })
}

/// Run the study for one declared instance.
///
/// `budgets_csv` must be a nonempty prefix of the locked cumulative schedule
/// (`1,5,15,60,300,900`). `cold_seeds` runs single-step cold-start controls:
/// seeds `0..cold_seeds` at 60 s and seeds `cold_seeds..2*cold_seeds` at
/// 900 s (a cold lineage is exactly one checkpoint, so a seed cannot carry
/// both controls).
#[allow(clippy::too_many_arguments)]
pub fn run_study(
    game_dir: &Path,
    instance_name: &str,
    budgets_csv: &str,
    seeds: usize,
    cold_seeds: usize,
    out_root: &Path,
    workers: Option<usize>,
    report_oracle: bool,
    resume: bool,
) -> Result<StudyExit, String> {
    if seeds == 0 && cold_seeds == 0 {
        return Err(
            "study needs at least one seed (--seeds) or one cold-start seed (--cold-seeds)"
                .to_string(),
        );
    }
    let plan = parse_budgets(budgets_csv)?;
    let instance = load_instance_file(instance_name)?;
    let definition = instance.definition();
    let model = load_model(game_dir)?;
    let global = GlobalBudget::new(workers.unwrap_or(DEFAULT_GLOBAL_WORKERS))?;
    global.configure_global_rayon_pool()?;
    let started_unix = now_unix();
    let started = Instant::now();

    let cwd = std::env::current_dir().map_err(|error| format!("current directory: {error}"))?;
    let (git_commit, dirty_tree) = collect_git_revision(&cwd)?;
    let inputs = LineageInputs {
        git_commit,
        dirty_tree,
        binary_hash: collect_binary_hash()?,
        cargo_lock_hash: collect_cargo_lock_hash(&cwd)?,
        game_data: game_data_files(&model.store.provenance),
        instance: definition.clone(),
        evaluator_version: EVALUATOR_VERSION.to_string(),
    };

    let shutdown = ShutdownRequest::new();
    register_signal_handlers(shutdown.shared_flag())?;

    let target = make_target(&definition.target)?;
    let search_mode = SearchMode::parse(&definition.search.search_mode).ok_or_else(|| {
        format!(
            "instance search_mode {} is not supported by the study runner (expected coordinate or alns)",
            definition.search.search_mode
        )
    })?;
    let preset = match &definition.search.preset {
        None => None,
        Some(name) => Some(Preset::parse(name).ok_or_else(|| {
            format!(
                "instance preset {name:?} is unknown (presets: {})",
                Preset::ALL.join(", ")
            )
        })?),
    };
    if definition.search.objective != "dps" {
        return Err(format!(
            "instance objective {:?} is not supported by the study runner v1 (only \"dps\" is; \
             the preset selects the reported build from the archive)",
            definition.search.objective
        ));
    }
    let archive_config = declared_archive_config(&definition.search)?;
    let rotation = definition.search.rotation.as_ref().map(rotation_config);

    let tasks = build_tasks(instance_name, &plan, seeds, cold_seeds)?;
    if !resume {
        let mut existing = false;
        for task in &tasks {
            let scan = scan_checkpoints(
                out_root,
                &StudyRelativePath::seed_dir(instance_name, task.run_kind, task.seed)?,
            )?;
            if !scan.valid.is_empty() || !scan.corrupt.is_empty() {
                existing = true;
                break;
            }
        }
        if existing {
            return Err(format!(
                "study output {} already contains checkpoints for {instance_name}; pass --resume \
                 to continue (every lineage fingerprint is validated before resuming)",
                out_root.display()
            ));
        }
    }

    let state = Arc::new(Mutex::new(StudyState::new(started_unix, &tasks)));
    reconcile_state(&state, out_root, &tasks)?;
    println!(
        "== study {instance_name} ==  hash {} | plan [{}] | seeds {} | cold {} | workers {} \
         | root {} | workers per seed {}-{}",
        definition.definition_hash,
        plan.steps()
            .iter()
            .map(|step| step.cumulative_seconds.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        seeds,
        cold_seeds,
        global.workers(),
        out_root.display(),
        global.workers_per_seed(1)?,
        global.workers_per_seed(2)?,
    );
    println!(
        "  lineage: commit {}{} | binary {} | Cargo.lock {} | game data {} | evaluator {}",
        &inputs.git_commit[..12],
        if inputs.dirty_tree {
            " (dirty tree)"
        } else {
            ""
        },
        &inputs.binary_hash.as_str()[..12],
        &inputs.cargo_lock_hash.as_str()[..12],
        &GameDataHash::of_files(&inputs.game_data).as_str()[..12],
        inputs.evaluator_version,
    );
    write_instance(
        out_root,
        &StudyRelativePath::instance_file(instance_name)?,
        definition,
    )?;
    write_status_snapshot(out_root, &state, &global, started_unix)?;

    // Heartbeat thread: publishes study-status.json every 30 s from the
    // shared snapshot, independent of how long the current step runs.
    let heartbeat = Heartbeat::new(
        DEFAULT_HEARTBEAT_INTERVAL_SECONDS,
        StudyRelativePath::status_file(),
    )?;
    let heartbeat_stop = Arc::new(AtomicBool::new(false));
    let heartbeat_thread = {
        let state = Arc::clone(&state);
        let root = out_root.to_path_buf();
        let stop = Arc::clone(&heartbeat_stop);
        std::thread::spawn(move || {
            let mut last_publish = now_unix();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(5));
                let now = now_unix();
                if heartbeat.due(now, last_publish) {
                    let status = build_status(&state, global.workers());
                    let _ = write_study_status(&root, &StudyRelativePath::status_file(), &status);
                    last_publish = now;
                }
            }
        })
    };

    let mut ceiling = FailureCeiling::new(3)?;
    let mut oracle_aggregate = OracleTelemetry::default();
    let mut next = 0usize;
    let mut aborted = false;
    let mut requested = false;
    while next < tasks.len() && !aborted && !shutdown.requested() {
        let active = (tasks.len() - next).min(MAX_SEED_CONCURRENCY);
        let threads = global.workers_per_seed(active)?;
        {
            let mut state = state.lock().unwrap();
            state.active_seeds = active;
        }
        let chunk = &tasks[next..next + active];
        let context = StudyContext {
            instance: definition,
            model: &model,
            target: &target,
            search_mode,
            preset,
            archive_config: &archive_config,
            rotation: rotation.clone(),
            out_root,
            inputs: &inputs,
            threads,
            report_oracle,
            state: &state,
            shutdown: &shutdown,
            started,
            started_unix,
        };
        let results: Vec<Result<LineageOutcome, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|task| scope.spawn(|| run_lineage(&context, task)))
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|_| Err("lineage task panicked".to_string()))
                })
                .collect()
        });
        for (index, result) in results.into_iter().enumerate() {
            let task = &chunk[index];
            match result {
                Ok(outcome) => {
                    ceiling.record_success();
                    if let Some(oracle) = outcome.oracle {
                        oracle_aggregate.merge(&oracle);
                    }
                }
                Err(message) => {
                    println!(
                        "[study] {} seed {} {:?} failed: {}",
                        instance_name, task.seed, task.run_kind, message
                    );
                    state.lock().unwrap().consecutive_failures += 1;
                    if ceiling.record_failure() {
                        println!(
                            "[study] failure ceiling reached ({} consecutive); aborting cleanly",
                            ceiling.consecutive_failures()
                        );
                        aborted = true;
                    }
                }
            }
        }
        next += active;
        requested = shutdown.requested();
    }
    heartbeat_stop.store(true, Ordering::Relaxed);
    let _ = heartbeat_thread.join();

    write_status_snapshot(out_root, &state, &global, started_unix)?;
    let summary = build_summary(
        instance_name,
        definition,
        &plan,
        seeds,
        cold_seeds,
        out_root,
        &state,
    )?;
    write_study_summary(out_root, &StudyRelativePath::summary_file(), &summary)?;
    print_study_summary(&summary);
    if report_oracle {
        println!("\n== oracle aggregate (all lineages) ==");
        print!("{}", oracle_aggregate.render());
    }
    if requested || shutdown.requested() {
        println!(
            "\n[study] shutdown requested; the in-flight checkpoint was finished atomically. \
             Re-run with --resume to continue."
        );
        return Ok(StudyExit::ShutdownRequested);
    }
    Ok(StudyExit::Completed)
}

/// `gdmm study hash <file>`: parse and validate an instance file and print
/// its recomputed definition hash (used to pin the declared hash before a
/// study starts; the declared hash field is verified at load time).
pub fn print_instance_hash(path: &Path) -> Result<(), String> {
    let bytes =
        std::fs::read(path).map_err(|error| format!("reading {}: {error}", path.display()))?;
    let definition: InstanceDefinition = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse instance definition JSON {}: {error}", path.display()))?;
    definition.validate()?;
    let hash = definition.recompute_definition_hash()?;
    println!("{}", hash.as_str());
    Ok(())
}

// ---------------------------------------------------------------------------
// Instance -> search mapping
// ---------------------------------------------------------------------------

/// Parse the `--budgets` CSV: a nonempty prefix of the locked schedule.
fn parse_budgets(csv: &str) -> Result<WarmStartBudgetPlan, String> {
    let budgets = csv
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(|token| {
            token
                .parse::<u64>()
                .map_err(|_| format!("invalid cumulative budget {token:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    WarmStartBudgetPlan::new(&budgets)
}

fn load_instance_file(name: &str) -> Result<InstanceFile, String> {
    let path = Path::new("data")
        .join("instances")
        .join(format!("{name}.json"));
    let bytes = std::fs::read(&path).map_err(|error| {
        let available = std::fs::read_dir(path.parent().expect("data/instances"))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| {
                        entry
                            .file_name()
                            .to_str()
                            .map(|name| name.trim_end_matches(".json").to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|_| String::new());
        format!(
            "no instance {name:?} in data/instances/ (searched {}): {error}; available: {available}",
            path.display()
        )
    })?;
    InstanceFile::parse(&bytes, name)
}

fn declared_archive_config(search: &SearchDefinition) -> Result<ArchiveConfig, String> {
    let mut overrides = Vec::with_capacity(search.archive_epsilons.len());
    for (dimension, epsilon) in &search.archive_epsilons {
        let dim = Dimension::parse(dimension).ok_or_else(|| {
            format!(
                "instance archive epsilon dimension {dimension:?} is not an archive dimension \
                 (dimensions: {})",
                gd_search::archive::DIMENSIONS.map(|d| d.name()).join(", ")
            )
        })?;
        if !epsilon.is_finite() || *epsilon <= 0.0 {
            return Err(format!(
                "instance archive epsilon {dimension} must be finite and positive"
            ));
        }
        let _ = dim;
        overrides.push((dimension.clone(), *epsilon as f32));
    }
    ArchiveConfig::default()
        .with_overrides(&overrides)
        .map_err(|error| format!("instance archive epsilons: {error}"))
}

fn rotation_config(declared: &RotationDefinition) -> RotationConfig {
    RotationConfig {
        duration_seconds: declared.seconds,
        max_actions_per_minute: declared.max_actions_per_minute.map(|value| value as f32),
        movement_uptime_loss: declared.movement_uptime_loss as f32,
        movement_pause_seconds: 1.0,
        priority: declared.skills.clone(),
        execution_profile: None,
        energy_model: EnergyModel::default(),
        rng_seed: 0x9E37_79B9_7F4A_7C15,
        use_filler: true,
    }
}

fn resolve_main_skill(
    trees: &[gd_model::skills::ClassTree],
    skill: &str,
) -> Result<Option<String>, String> {
    let hit = trees
        .iter()
        .flat_map(|tree| tree.skills.iter())
        .find(|sk| {
            sk.path == skill
                || sk
                    .name
                    .to_ascii_lowercase()
                    .contains(&skill.to_ascii_lowercase())
        })
        .map(|sk| sk.path.clone());
    match hit {
        Some(path) => Ok(Some(path)),
        None => Err(format!("no skill matches {skill:?} (instance main_skill)")),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_search_config(
    instance: &InstanceDefinition,
    model: &LoadedModel,
    target: &TargetProfile,
    search_mode: SearchMode,
    archive_config: &ArchiveConfig,
    rotation: Option<RotationConfig>,
    seed: u64,
    budget_incremental: u64,
) -> Result<SearchConfig, String> {
    use gd_evaluator::quality::Difficulty;
    let classes = [
        parse_class(&model.store, &instance.classes[0])?,
        parse_class(&model.store, &instance.classes[1])?,
    ];
    if classes[0] == classes[1] {
        return Err(format!(
            "instance {} declares the same class twice",
            instance.name
        ));
    }
    let difficulty = match instance.target.difficulty.to_ascii_lowercase().as_str() {
        "normal" => Difficulty::Normal,
        "elite" => Difficulty::Elite,
        "ultimate" => Difficulty::Ultimate,
        "ascendant" => Difficulty::Ascendant,
        _ => {
            return Err(format!(
                "instance difficulty {:?} must be normal, elite, ultimate, or ascendant",
                instance.target.difficulty
            ));
        }
    };
    let constraints = honest_celestial_constraints(difficulty);
    let main_skill = resolve_main_skill(&model.trees, &instance.main_skill)?;
    Ok(SearchConfig {
        classes,
        main_skill,
        budget_evals: None,
        objective: Objective::Dps,
        baseline: gd_search::search::Baseline::default(),
        constraints,
        level: 100,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: 1.0,
        enemy_pack_radius: 6.0,
        beam_width: 64,
        timeout: Duration::from_secs(budget_incremental),
        top_n: 8,
        seed,
        roll_mode: RollMode::Nominal,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation,
        execution_profiles: Vec::new(),
        execution_aggregation: None,
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode,
        kernel_repair: None,
        archive: Some(archive_config.clone()),
        frontier_schema: None,
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: None,
        initial_candidate: None,
        preserve_initial_build: false,
        init_budget_seconds: None,
        locked_items: instance
            .search
            .locked_items
            .iter()
            .map(|lock| gd_search::search::LockSpec {
                fragment: lock.fragment.clone(),
                count: lock.count,
            })
            .collect(),
        item_pool: None,
        policy: None,
        improve_subsystems: None,
        optimize_replacements_only: false,
        search_source: gd_search::search::SearchSource::Hypothetical,
    })
}

fn build_evaluator(model: &LoadedModel) -> Result<gd_evaluator::build::Evaluator<'_>, String> {
    let mut evaluator = gd_evaluator::build::Evaluator {
        trees: &model.trees,
        items: &model.items,
        vocab: &model.vocab,
        constellations: &model.devotions.constellations,
        star_stats: &model.devotions.star_stats,
        affinity: &model.devotions.affinity,
        devotion_names: &model.devotions.names,
        procs: &model.devotions.procs,
        sets: &model.items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&model.vocab),
        roll_mode: RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: gd_evaluator::hashes::hash_str(0, &model.store.provenance.fingerprint()),
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    evaluator.build_index();
    Ok(evaluator)
}

// ---------------------------------------------------------------------------
// Lineage execution
// ---------------------------------------------------------------------------

/// One schedulable lineage: a warm-start chain of one (instance, seed) or a
/// single-step cold-start control.
struct LineageTask {
    instance: String,
    seed: u64,
    run_kind: RunKind,
    /// Budget steps in execution order (warm: the plan prefix; cold: one
    /// budget).
    budgets: Vec<u64>,
    /// True when the steps form one warm-start chain (parent wiring +
    /// chain validation).
    warm_chain: bool,
}

fn build_tasks(
    instance: &str,
    plan: &WarmStartBudgetPlan,
    seeds: usize,
    cold_seeds: usize,
) -> Result<Vec<LineageTask>, String> {
    let mut tasks = Vec::with_capacity(seeds + cold_seeds * 2);
    for seed in 0..seeds {
        tasks.push(LineageTask {
            instance: instance.to_string(),
            seed: seed as u64,
            run_kind: RunKind::WarmStart,
            budgets: plan
                .steps()
                .iter()
                .map(|step| step.cumulative_seconds)
                .collect(),
            warm_chain: true,
        });
    }
    // Cold-start controls are single-step lineages: seeds 0..cold_seeds at
    // 60 s and seeds cold_seeds..2*cold_seeds at 900 s. A cold lineage is
    // exactly one checkpoint per identity, so a seed cannot carry both.
    for (index, budget) in ColdStartBudget::ALLOWED_SECONDS.iter().enumerate() {
        for offset in 0..cold_seeds {
            tasks.push(LineageTask {
                instance: instance.to_string(),
                seed: (index * cold_seeds + offset) as u64,
                run_kind: RunKind::ColdStart,
                budgets: vec![*budget],
                warm_chain: false,
            });
        }
    }
    Ok(tasks)
}

/// Everything a lineage task needs; shared read-only across the concurrent
/// seed tasks of one chunk.
struct StudyContext<'a> {
    instance: &'a InstanceDefinition,
    model: &'a LoadedModel,
    target: &'a TargetProfile,
    search_mode: SearchMode,
    preset: Option<Preset>,
    archive_config: &'a ArchiveConfig,
    rotation: Option<RotationConfig>,
    out_root: &'a Path,
    inputs: &'a LineageInputs,
    threads: usize,
    report_oracle: bool,
    state: &'a Mutex<StudyState>,
    shutdown: &'a ShutdownRequest,
    started: Instant,
    started_unix: u64,
}

/// The per-lineage outcome the scheduler collects.
struct LineageOutcome {
    oracle: Option<OracleTelemetry>,
}

/// The shared live state of one study process (heartbeat + progress).
struct StudyState {
    started_unix: u64,
    rows: BTreeMap<RowKey, JobStatus>,
    lineage_ids: BTreeMap<RowKey, String>,
    active_seeds: usize,
    consecutive_failures: u64,
    corrupt_seen: u64,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RowKey {
    instance: String,
    seed: u64,
    run_kind: String,
    budget: u64,
}

fn run_kind_label(kind: RunKind) -> String {
    match kind {
        RunKind::WarmStart => "warm-start".to_string(),
        RunKind::ColdStart => "cold-start".to_string(),
    }
}

impl StudyState {
    fn new(started_unix: u64, tasks: &[LineageTask]) -> Self {
        let mut rows = BTreeMap::new();
        for task in tasks {
            for &budget in &task.budgets {
                rows.insert(
                    RowKey {
                        instance: task.instance.clone(),
                        seed: task.seed,
                        run_kind: run_kind_label(task.run_kind),
                        budget,
                    },
                    JobStatus::Pending,
                );
            }
        }
        Self {
            started_unix,
            rows,
            lineage_ids: BTreeMap::new(),
            active_seeds: 0,
            consecutive_failures: 0,
            corrupt_seen: 0,
        }
    }

    fn mark(&mut self, task: &LineageTask, budget: u64, status: JobStatus, lineage_id: &str) {
        let key = RowKey {
            instance: task.instance.clone(),
            seed: task.seed,
            run_kind: run_kind_label(task.run_kind),
            budget,
        };
        if let Some(entry) = self.rows.get_mut(&key) {
            *entry = status;
        }
        if status == JobStatus::Completed || status == JobStatus::Failed {
            self.lineage_ids.insert(key, lineage_id.to_string());
        }
    }
}

/// Mark every row whose checkpoint already exists on disk as Completed with
/// its recorded lineage id, so a resumed study's progress and summary count
/// previously finished jobs (and never re-runs them).
fn reconcile_state(
    state: &Mutex<StudyState>,
    out_root: &Path,
    tasks: &[LineageTask],
) -> Result<(), String> {
    let mut state = state.lock().unwrap();
    for task in tasks {
        let seed_dir = StudyRelativePath::seed_dir(&task.instance, task.run_kind, task.seed)?;
        let scan = scan_checkpoints(out_root, &seed_dir)?;
        state.corrupt_seen += scan.corrupt.len() as u64;
        for (_, envelope) in &scan.valid {
            if envelope.identity.instance == task.instance
                && envelope.identity.seed == task.seed
                && envelope.identity.run_kind == task.run_kind
                && task
                    .budgets
                    .contains(&envelope.state.budget_seconds_cumulative)
            {
                state.mark(
                    task,
                    envelope.state.budget_seconds_cumulative,
                    JobStatus::Completed,
                    &envelope.lineage_id,
                );
            }
        }
    }
    Ok(())
}

fn run_lineage(context: &StudyContext<'_>, task: &LineageTask) -> Result<LineageOutcome, String> {
    let seed_dir = StudyRelativePath::seed_dir(&task.instance, task.run_kind, task.seed)?;
    let scan = scan_checkpoints(context.out_root, &seed_dir)?;
    if !scan.corrupt.is_empty() {
        context.state.lock().unwrap().corrupt_seen += scan.corrupt.len() as u64;
    }
    let fingerprint = context.inputs.fingerprint(task.seed, context.threads)?;
    let expectation = CheckpointExpectation::new(
        CheckpointIdentity {
            instance: task.instance.clone(),
            seed: task.seed,
            run_kind: task.run_kind,
        },
        new_lineage_id(&task.instance, task.seed, context.started_unix),
        fingerprint,
        *task
            .budgets
            .last()
            .expect("lineage tasks always carry budget steps"),
    )?;

    let (lineage_id, first_step) = match decide_job(&expectation, &scan.valid, &scan.corrupt)? {
        CheckpointDecision::Complete => {
            let (_, envelope) = scan
                .valid
                .iter()
                .filter(|(_, envelope)| envelope.identity == expectation.identity)
                .max_by_key(|(_, envelope)| envelope.state.budget_seconds_cumulative)
                .expect("Complete implies a matching checkpoint exists");
            for &budget in &task.budgets {
                context.state.lock().unwrap().mark(
                    task,
                    budget,
                    JobStatus::Completed,
                    &envelope.lineage_id,
                );
            }
            println!(
                "[study] {} seed {} {:?}: complete ({})",
                task.instance, task.seed, task.run_kind, envelope.lineage_id
            );
            return Ok(LineageOutcome { oracle: None });
        }
        CheckpointDecision::Continue { from_budget, .. } => {
            let (_, envelope) = scan
                .valid
                .iter()
                .find(|(_, envelope)| {
                    envelope.identity == expectation.identity
                        && envelope.state.budget_seconds_cumulative == from_budget
                })
                .expect("Continue implies the predecessor checkpoint exists");
            let start = task
                .budgets
                .iter()
                .position(|budget| *budget == from_budget)
                .map(|index| index + 1)
                .expect("the predecessor is a declared step of the plan");
            let parent_report = read_run_report(
                context.out_root,
                &StudyRelativePath::run_report_path(
                    &task.instance,
                    task.run_kind,
                    task.seed,
                    from_budget,
                )?,
            )?;
            println!(
                "[study] {} seed {} {:?}: continue from {}s (parent best {:.2}, lineage {})",
                task.instance,
                task.seed,
                task.run_kind,
                from_budget,
                parent_report.metrics.best_score,
                envelope.lineage_id
            );
            (envelope.lineage_id.clone(), start)
        }
        CheckpointDecision::Fresh => (
            new_lineage_id(&task.instance, task.seed, context.started_unix),
            0,
        ),
        CheckpointDecision::Supersede { reason, paths } => {
            println!(
                "[study] {} seed {} {:?}: superseding {} checkpoint(s) ({:?}); starting a new \
                     lineage",
                task.instance,
                task.seed,
                task.run_kind,
                paths.len(),
                reason
            );
            supersede_paths(context.out_root, &task.instance, &paths)?;
            (
                new_lineage_id(&task.instance, task.seed, context.started_unix),
                0,
            )
        }
    };

    for &budget in &task.budgets[first_step..] {
        context
            .state
            .lock()
            .unwrap()
            .mark(task, budget, JobStatus::Running, &lineage_id);
    }

    let mut oracle = OracleTelemetry::default();
    let mut stopped = false;
    for (index, &budget) in task.budgets.iter().enumerate().skip(first_step) {
        if context.shutdown.requested() {
            stopped = true;
            break;
        }
        let incremental = incremental_seconds(budget)?;
        let parent = if task.warm_chain && index > 0 {
            let parent_budget = task.budgets[index - 1];
            Some(CheckpointParent {
                lineage_id: lineage_id.clone(),
                cumulative_seconds: parent_budget,
                path: StudyRelativePath::checkpoint_path(
                    &task.instance,
                    task.run_kind,
                    task.seed,
                    parent_budget,
                )?,
            })
        } else {
            None
        };
        // warm-start: the stage's search starts from the parent stage's
        // best build (the run report's opaque spec is the chain's seed) and
        // caps its per-chain init at min(60 s, 20% of the incremental
        // budget), so the ALNS loop gets search time on real instances.
        let (initial_build, seeded_from) = if task.warm_chain && index > 0 {
            let parent_budget = task.budgets[index - 1];
            let report = read_run_report(
                context.out_root,
                &StudyRelativePath::run_report_path(
                    &task.instance,
                    task.run_kind,
                    task.seed,
                    parent_budget,
                )?,
            )?;
            if report.metrics.best_score > 0.0 && !report.best_build.is_null() {
                let build = gd_search::archive::build_from_spec_json(&report.best_build)
                    .ok_or_else(|| {
                        format!(
                            "parent run report at {parent_budget}s carries an unparsable \
                             best_build; refusing to seed the {}s stage",
                            budget
                        )
                    })?;
                (Some(build), Some(parent_budget))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let init_cap = Some((60.0f64).min(0.2 * incremental as f64));
        let wall_seconds_total = context.started.elapsed().as_secs_f64();
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_step(
                context.instance,
                context.model,
                context.target,
                context.search_mode,
                context.preset,
                context.archive_config,
                context.rotation.clone(),
                task.seed,
                incremental,
                context.report_oracle,
                initial_build,
                init_cap,
            )
        }));
        let results = match step {
            Ok(Ok(results)) => results,
            Ok(Err(message)) => {
                context
                    .state
                    .lock()
                    .unwrap()
                    .mark(task, budget, JobStatus::Failed, &lineage_id);
                return Err(message);
            }
            Err(_) => {
                context
                    .state
                    .lock()
                    .unwrap()
                    .mark(task, budget, JobStatus::Failed, &lineage_id);
                return Err(format!(
                    "step at {}s panicked (model or search defect; see the panic message)",
                    budget
                ));
            }
        };
        let checkpoint = CheckpointEnvelope {
            schema: crate::study::CHECKPOINT_SCHEMA.to_string(),
            lineage_id: lineage_id.clone(),
            identity: CheckpointIdentity {
                instance: task.instance.clone(),
                seed: task.seed,
                run_kind: task.run_kind,
            },
            fingerprint: expectation.fingerprint.clone(),
            state: CheckpointState {
                budget_seconds_cumulative: budget,
                budget_seconds_incremental: incremental,
                wall_seconds_total,
                warm_start_parent: parent,
                completed_at_unix: now_unix(),
            },
        };
        let checkpoint_path =
            StudyRelativePath::checkpoint_path(&task.instance, task.run_kind, task.seed, budget)?;
        write_checkpoint(context.out_root, &checkpoint_path, &checkpoint)?;
        let report = RunReport {
            schema: crate::study::RUN_REPORT_SCHEMA.to_string(),
            lineage_id: lineage_id.clone(),
            identity: CheckpointIdentity {
                instance: task.instance.clone(),
                seed: task.seed,
                run_kind: task.run_kind,
            },
            budget_seconds_cumulative: budget,
            budget_seconds_incremental: incremental,
            wall_seconds_total,
            fingerprint: expectation.fingerprint.clone(),
            checkpoint_path: checkpoint_path.clone(),
            best_build: results.best_spec.clone(),
            metrics: results.metrics.clone(),
            seeded_from_budget_seconds: seeded_from,
        };
        let report_path =
            StudyRelativePath::run_report_path(&task.instance, task.run_kind, task.seed, budget)?;
        write_run_report(context.out_root, &report_path, &report)?;
        context
            .state
            .lock()
            .unwrap()
            .mark(task, budget, JobStatus::Completed, &lineage_id);
        println!(
            "[study] {} seed {} {:?} {budget}s: best {:.2} ({} builds, {} evals, {:.1}s) \
             | init {:.1}s/{} warm-ups{}, search {:.1}s, {} iterations, {} candidates | {}",
            task.instance,
            task.seed,
            task.run_kind,
            results.metrics.best_score,
            results.metrics.unique_canonical_builds,
            results.metrics.evaluations,
            results.elapsed.as_secs_f64(),
            results
                .alns
                .as_ref()
                .map(|a| a.initialization_runtime.as_secs_f64())
                .unwrap_or(0.0),
            results
                .alns
                .as_ref()
                .map(|a| a.initializations_completed)
                .unwrap_or(0),
            seeded_from
                .map(|parent_budget| format!(", seeded from {parent_budget}s best"))
                .unwrap_or_default(),
            results
                .alns
                .as_ref()
                .map(|a| a.search_runtime.as_secs_f64())
                .unwrap_or(0.0),
            results.alns.as_ref().map(|a| a.iterations).unwrap_or(0),
            results
                .alns
                .as_ref()
                .map(|a| a.candidates_generated)
                .unwrap_or(0),
            checkpoint_path.as_str(),
        );
        if let Some(alns) = &results.alns
            && let Some(block) = &alns.oracle
        {
            oracle.merge(block);
        }
    }
    if !stopped {
        // Validate the complete lineage chain (warm: the full chain; cold:
        // the single checkpoint).
        let scan = scan_checkpoints(context.out_root, &seed_dir)?;
        let mut chain: Vec<CheckpointEnvelope> = scan
            .valid
            .into_iter()
            .filter(|(_, envelope)| {
                envelope.identity.instance == task.instance
                    && envelope.identity.seed == task.seed
                    && envelope.identity.run_kind == task.run_kind
            })
            .map(|(_, envelope)| envelope)
            .collect();
        chain.sort_by_key(|envelope| envelope.state.budget_seconds_cumulative);
        validate_checkpoint_chain(&chain).map_err(|error| {
            format!(
                "{} seed {} {:?} checkpoint chain failed validation: {error}",
                task.instance, task.seed, task.run_kind
            )
        })?;
        println!(
            "[study] {} seed {} {:?}: lineage {} validated ({} checkpoint{})",
            task.instance,
            task.seed,
            task.run_kind,
            lineage_id,
            chain.len(),
            if chain.len() == 1 { "" } else { "s" },
        );
    }
    if context.report_oracle {
        println!(
            "\n[study] oracle ({} seed {} {:?}):",
            task.instance, task.seed, task.run_kind
        );
        print!("{}", oracle.render());
    }
    Ok(LineageOutcome {
        oracle: context.report_oracle.then_some(oracle),
    })
}

/// Move the seed directories of the listed checkpoint paths into
/// `<instance>/superseded-<ts>/`.
fn supersede_paths(root: &Path, instance: &str, paths: &[StudyRelativePath]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut timestamp = now_unix().to_string();
    let mut target_dir = StudyRelativePath::superseded_dir(instance, &timestamp)?;
    while root.join(target_dir.as_str()).exists() {
        timestamp = format!("{}-{}", now_unix(), paths.len());
        target_dir = StudyRelativePath::superseded_dir(instance, &timestamp)?;
    }
    let mut moved = BTreeSet::new();
    for path in paths {
        let seed_dir = path
            .as_str()
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .ok_or_else(|| format!("checkpoint path has no parent: {}", path.as_str()))?;
        if !moved.insert(seed_dir.clone()) {
            continue;
        }
        let source = root.join(&seed_dir);
        let seed_name = seed_dir
            .rsplit_once('/')
            .map(|(_, name)| name)
            .unwrap_or(&seed_dir);
        let destination = root.join(target_dir.as_str()).join(seed_name);
        if !source.exists() {
            continue;
        }
        let parent = destination.parent().expect("superseded seed dir parent");
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("creating {}: {error}", parent.display()))?;
        std::fs::rename(&source, &destination).map_err(|error| {
            format!(
                "moving {} to {}: {error}",
                source.display(),
                destination.display()
            )
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Step execution and metrics
// ---------------------------------------------------------------------------

/// The measured results of one completed budget step.
struct StepResults {
    metrics: RunMetrics,
    best_spec: serde_json::Value,
    alns: Option<AlnsStats>,
    elapsed: Duration,
}

#[allow(clippy::too_many_arguments)]
fn execute_step(
    instance: &InstanceDefinition,
    model: &LoadedModel,
    target: &TargetProfile,
    search_mode: SearchMode,
    preset: Option<Preset>,
    archive_config: &ArchiveConfig,
    rotation: Option<RotationConfig>,
    seed: u64,
    budget_incremental: u64,
    report_oracle: bool,
    initial_build: Option<Build>,
    init_budget_seconds: Option<f64>,
) -> Result<StepResults, String> {
    let mut cfg = build_search_config(
        instance,
        model,
        target,
        search_mode,
        archive_config,
        rotation,
        seed,
        budget_incremental,
    )?;
    cfg.initial_build = initial_build;
    cfg.init_budget_seconds = init_budget_seconds;
    let evaluator = build_evaluator(model)?;
    let mut engine = SearchEngine::try_new(evaluator, cfg).map_err(|error| error.to_string())?;
    engine.oracle_telemetry = report_oracle;
    let outcome = engine.run(&model.items);
    let front = engine
        .cfg
        .archive
        .as_ref()
        .map(|config| {
            Archive::from_entries_with_schema(
                config.clone(),
                engine.cfg.frontier_schema,
                outcome.archive.clone(),
            )
        })
        .transpose()?;
    let best = front
        .as_ref()
        .and_then(|front| {
            preset
                .and_then(|preset| select_preset(front, preset, &default_weights()))
                .map(|index| {
                    let entry = &front.entries()[index];
                    (entry.point.dps() as f64, entry.build.clone())
                })
        })
        .or_else(|| {
            outcome
                .builds
                .first()
                .map(|(score, build, _)| (*score as f64, build.clone()))
        });
    let (best_score, best_spec) = match &best {
        Some((score, build)) => (*score, gd_search::archive::build_spec_json(build, target)),
        None => (0.0, serde_json::Value::Null),
    };
    let best_build_hash =
        CanonicalHash::digest(&canonical_json_bytes(&best_spec).unwrap_or_default());
    let metrics = compute_metrics(
        &outcome,
        &engine,
        front.as_ref(),
        best_score,
        best_build_hash,
        instance,
        archive_config,
    );
    Ok(StepResults {
        metrics,
        best_spec,
        alns: outcome.alns_stats.clone(),
        elapsed: outcome.elapsed,
    })
}

fn compute_metrics(
    outcome: &SearchOutcome,
    engine: &SearchEngine<'_>,
    front: Option<&Archive>,
    best_score: f64,
    best_build_hash: CanonicalHash,
    instance: &InstanceDefinition,
    archive_config: &ArchiveConfig,
) -> RunMetrics {
    let scores: Vec<f64> = outcome
        .builds
        .iter()
        .map(|(score, _, _)| *score as f64)
        .collect();
    let mut sorted = scores.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let (median_score, score_iqr) = quantiles(&sorted);

    let unique_canonical_builds = if let Some(front) = front
        && !front.is_empty()
    {
        let mut hashes: Vec<u64> = front.entries().iter().map(|entry| entry.hash).collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes.len()
    } else {
        let mut hashes: Vec<u64> = outcome
            .builds
            .iter()
            .map(|(_, build, _)| engine.ev.build_hash(build))
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes.len()
    };

    let elapsed = outcome.elapsed.as_secs_f64().max(1e-9);
    let cache = CacheMetrics {
        evaluations: outcome.evals,
        cache_hits: outcome.cache_hits,
        hit_rate: if outcome.evals + outcome.cache_hits > 0 {
            outcome.cache_hits as f64 / (outcome.evals + outcome.cache_hits) as f64
        } else {
            0.0
        },
    };
    let archive = archive_metrics(front, archive_config, instance);
    let diversity = structural_diversity(
        &outcome
            .builds
            .iter()
            .map(|(_, build, _)| build)
            .collect::<Vec<_>>(),
    );
    RunMetrics {
        best_score,
        median_score,
        score_iqr,
        time_to_first_feasible_seconds: outcome
            .first_feasible
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(-1.0),
        time_to_best_known_seconds: outcome.elapsed.as_secs_f64(),
        unique_canonical_builds,
        evaluations: outcome.evals,
        evaluations_per_second: outcome.evals as f64 / elapsed,
        best_build_hash,
        operator: operator_metrics(outcome.alns_stats.as_ref()),
        oracle: oracle_metrics(outcome.alns_stats.as_ref().and_then(|a| a.oracle.as_ref())),
        cache,
        archive,
        diversity,
        init_seconds: outcome
            .alns_stats
            .as_ref()
            .map(|a| a.initialization_runtime.as_secs_f64())
            .unwrap_or(0.0),
        search_seconds: outcome
            .alns_stats
            .as_ref()
            .map(|a| a.search_runtime.as_secs_f64())
            .unwrap_or(0.0),
    }
}

/// Nearest-rank quantiles over an ascending population; (median, IQR).
fn quantiles(sorted: &[f64]) -> (f64, f64) {
    if sorted.is_empty() {
        return (0.0, 0.0);
    }
    let p = |q: f64| {
        let index = ((sorted.len() as f64 - 1.0) * q).round() as usize;
        sorted[index.min(sorted.len() - 1)]
    };
    (p(0.5), p(0.75) - p(0.25))
}

fn operator_metrics(alns: Option<&AlnsStats>) -> OperatorMetrics {
    let mut attempts = BTreeMap::new();
    let mut acceptances = BTreeMap::new();
    let mut improvements = BTreeMap::new();
    if let Some(alns) = alns {
        for operator in &alns.operators {
            attempts.insert(operator.name.to_string(), operator.uses);
            acceptances.insert(operator.name.to_string(), operator.accepted);
            improvements.insert(operator.name.to_string(), operator.improved);
        }
    }
    OperatorMetrics {
        attempts,
        acceptances,
        improvements,
    }
}

fn oracle_metrics(block: Option<&OracleTelemetry>) -> OracleMetrics {
    match block {
        Some(block) => OracleMetrics {
            calls: block.invocations,
            useful_calls: block.accepted_proposals,
            traps_detected: block.true_traps,
            traps_closed: block.closed_traps,
        },
        None => OracleMetrics {
            calls: 0,
            useful_calls: 0,
            traps_detected: 0,
            traps_closed: 0,
        },
    }
}

fn archive_metrics(
    front: Option<&Archive>,
    config: &ArchiveConfig,
    instance: &InstanceDefinition,
) -> ArchiveMetrics {
    let reference: BTreeMap<String, f64> = instance.search.hypervolume.reference.clone();
    let mut hypervolume = 0.0;
    if let Some(front) = front {
        let dims: Vec<Dimension> = instance
            .search
            .hypervolume
            .dimensions
            .iter()
            .filter_map(|name| Dimension::parse(name))
            .collect();
        let mut reference8 = [0.0f32; 8];
        for (name, value) in &reference {
            if let Some(dim) = Dimension::parse(name) {
                reference8[dim as usize] = *value as f32;
            }
        }
        let points: Vec<_> = front.entries().iter().map(|entry| entry.point).collect();
        if !dims.is_empty() {
            hypervolume = gd_search::diverse::hypervolume(&points, config, &reference8, &dims);
        }
    }
    ArchiveMetrics {
        entries: front.map(|front| front.len()).unwrap_or(0),
        hypervolume,
        // No engine-side coverage metric exists yet ( reports
        // hypervolume and entry counts); kept at 0.0 rather than inventing
        // one (the fallback keeps the summary valid when no final exists).
        coverage: 0.0,
        reference,
    }
}

fn structural_diversity(builds: &[&Build]) -> StructuralDiversityMetrics {
    let sample: Vec<&Build> = builds.iter().take(24).copied().collect();
    let distinct_items = sample
        .iter()
        .flat_map(|build| build.gear.items.values())
        .collect::<BTreeSet<_>>()
        .len();
    let mut layouts = BTreeSet::new();
    for build in &sample {
        let mut constellations: Vec<&String> = build.devotions.constellations.iter().collect();
        constellations.sort();
        layouts.insert(constellations);
    }
    let mut slot_distance_sum = 0.0;
    let mut pairs = 0u64;
    for i in 0..sample.len() {
        for j in (i + 1)..sample.len() {
            let a = &sample[i].gear.items;
            let b = &sample[j].gear.items;
            let distance = SLOTS
                .iter()
                .filter(|slot| a.get(*slot) != b.get(*slot))
                .count() as f64;
            slot_distance_sum += distance;
            pairs += 1;
        }
    }
    StructuralDiversityMetrics {
        distinct_items,
        distinct_devotion_layouts: layouts.len(),
        mean_pairwise_slot_distance: if pairs > 0 {
            slot_distance_sum / pairs as f64
        } else {
            0.0
        },
    }
}

// ---------------------------------------------------------------------------
// Status, summary, signals
// ---------------------------------------------------------------------------

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn build_status(state: &Mutex<StudyState>, workers: usize) -> StudyStatus {
    let state = state.lock().unwrap();
    StudyStatus {
        schema: STUDY_STATUS_SCHEMA.to_string(),
        started_at_unix: state.started_unix,
        updated_at_unix: now_unix(),
        heartbeat_interval_seconds: DEFAULT_HEARTBEAT_INTERVAL_SECONDS,
        global_workers: workers,
        active_seeds: state.active_seeds,
        consecutive_failures: state.consecutive_failures,
        progress: StudyProgress {
            rows: state
                .rows
                .iter()
                .map(|(key, status)| ProgressRow {
                    instance: key.instance.clone(),
                    seed: key.seed,
                    run_kind: if key.run_kind == "cold-start" {
                        RunKind::ColdStart
                    } else {
                        RunKind::WarmStart
                    },
                    budget_seconds: key.budget,
                    status: *status,
                    lineage_id: state.lineage_ids.get(key).cloned().unwrap_or_default(),
                })
                .collect(),
        },
    }
}

fn write_status_snapshot(
    root: &Path,
    state: &Mutex<StudyState>,
    global: &GlobalBudget,
    _started_unix: u64,
) -> Result<(), String> {
    let status = build_status(state, global.workers());
    write_study_status(root, &StudyRelativePath::status_file(), &status)
}

fn register_signal_handlers(flag: Arc<AtomicBool>) -> Result<(), String> {
    use signal_hook::consts::{SIGINT, SIGTERM};
    signal_hook::flag::register(SIGINT, Arc::clone(&flag))
        .map_err(|error| format!("registering SIGINT handler: {error}"))?;
    signal_hook::flag::register(SIGTERM, flag)
        .map_err(|error| format!("registering SIGTERM handler: {error}"))?;
    Ok(())
}

fn build_summary(
    instance_name: &str,
    definition: &InstanceDefinition,
    plan: &WarmStartBudgetPlan,
    seeds: usize,
    cold_seeds: usize,
    out_root: &Path,
    state: &Mutex<StudyState>,
) -> Result<StudySummary, String> {
    let final_budget = plan.last_cumulative_seconds();
    let mut best_score = f64::NEG_INFINITY;
    let mut best_budget = 0u64;
    let mut best_seed = 0u64;
    let mut seeds_completed = 0usize;
    let mut improvement_sum = 0.0;
    let mut improvement_pairs = 0usize;
    let mut final_scores: Vec<f64> = Vec::new();
    for seed in 0..seeds {
        let checkpoint = StudyRelativePath::checkpoint_path(
            instance_name,
            RunKind::WarmStart,
            seed as u64,
            final_budget,
        )?;
        if !out_root.join(checkpoint.as_str()).exists() {
            continue;
        }
        seeds_completed += 1;
        let mut lineage_best = f64::NEG_INFINITY;
        let mut lineage_best_budget = 0u64;
        let mut score_at_300: Option<f64> = None;
        let mut score_at_900: Option<f64> = None;
        for step in plan.steps() {
            let budget = step.cumulative_seconds;
            let report_path = StudyRelativePath::run_report_path(
                instance_name,
                RunKind::WarmStart,
                seed as u64,
                budget,
            )?;
            let Ok(report) = read_run_report(out_root, &report_path) else {
                continue;
            };
            if report.metrics.best_score > lineage_best {
                lineage_best = report.metrics.best_score;
                lineage_best_budget = budget;
            }
            if budget == 300 {
                score_at_300 = Some(report.metrics.best_score);
            }
            if budget == 900 {
                score_at_900 = Some(report.metrics.best_score);
            }
            if budget == final_budget {
                final_scores.push(report.metrics.best_score);
            }
        }
        if let (Some(score_300), Some(score_900)) = (score_at_300, score_at_900)
            && score_300 > 0.0
        {
            improvement_sum += (score_900 - score_300) / score_300 * 100.0;
            improvement_pairs += 1;
        }
        if lineage_best > best_score {
            best_score = lineage_best;
            best_budget = lineage_best_budget;
            best_seed = seed as u64;
        }
    }
    for (index, budget) in ColdStartBudget::ALLOWED_SECONDS.iter().enumerate() {
        for offset in 0..cold_seeds {
            let seed = (index * cold_seeds + offset) as u64;
            let checkpoint = StudyRelativePath::checkpoint_path(
                instance_name,
                RunKind::ColdStart,
                seed,
                *budget,
            )?;
            if out_root.join(checkpoint.as_str()).exists() {
                seeds_completed += 1;
            }
        }
    }

    let improvement = if improvement_pairs > 0 {
        improvement_sum / improvement_pairs as f64
    } else {
        0.0
    };
    let final_seed_variance = variance(&final_scores);
    let (verdict, mut evidence) = if improvement_pairs == 0 {
        (
            ConvergenceVerdict::Uncertain,
            vec![
                "no 300s/900s pair: the budget plan does not reach the 900s stage".to_string(),
                "v1 runner: convergence verdicts need the full evidence set (ablation, winner \
                 repetition, late-run operator rates); nothing is reported as converged without it"
                    .to_string(),
            ],
        )
    } else if improvement > 5.0 {
        (
            ConvergenceVerdict::StillImproving,
            vec![
                format!(
                    "best-known improved {improvement:.2}% (mean over {improvement_pairs} seeds) \
                     from 300s to 900s"
                ),
                "v1 runner: verdict heuristics are provisional; the review criteria govern the \
                 final verdicts"
                    .to_string(),
            ],
        )
    } else {
        (
            ConvergenceVerdict::Uncertain,
            vec![
                format!(
                    "300s->900s best-known change {improvement:.2}% over {improvement_pairs} \
                     seeds: no material late improvement measured"
                ),
                "v1 runner: winner repetition, local ablation, and late-run operator rates are \
                 not yet measured; the verdict stays uncertain"
                    .to_string(),
            ],
        )
    };
    if best_score.is_finite() {
        evidence.push(format!(
            "best known: {best_score:.2} at {best_budget}s (seed {best_seed}, {seeds_completed} \
             lineages completed)"
        ));
    }

    let state = state.lock().unwrap();
    let jobs_completed = state
        .rows
        .values()
        .filter(|status| **status == JobStatus::Completed)
        .count() as u64;
    let jobs_total = state.rows.len() as u64;
    let gates = GateStatus {
        jobs_completed,
        jobs_total,
        jobs_resumable: state.corrupt_seen == 0,
        corrupt_checkpoints: state.corrupt_seen,
        consecutive_failures: state.consecutive_failures,
        max_consecutive_failures: 3,
    };
    Ok(StudySummary {
        schema: crate::study::STUDY_SUMMARY_SCHEMA.to_string(),
        generated_at_unix: now_unix(),
        engineering: EngineeringStatus {
            integration_pass: true,
            tests_pass: false,
            agent_branches_merged: vec![],
            owner_dependent_tasks_pending: vec![
                "tests_pass is not evaluated by the study runner; the suite status comes from \
                 the repo verification run"
                    .to_string(),
            ],
            unexpected_semantic_changes: vec![],
        },
        progress: StudyProgress {
            rows: state
                .rows
                .iter()
                .map(|(key, status)| ProgressRow {
                    instance: key.instance.clone(),
                    seed: key.seed,
                    run_kind: if key.run_kind == "cold-start" {
                        RunKind::ColdStart
                    } else {
                        RunKind::WarmStart
                    },
                    budget_seconds: key.budget,
                    status: *status,
                    lineage_id: state.lineage_ids.get(key).cloned().unwrap_or_default(),
                })
                .collect(),
        },
        instances: vec![InstanceSummary {
            name: instance_name.to_string(),
            title: definition.title.clone(),
            definition_hash: definition.definition_hash.clone(),
            seeds_planned: seeds + cold_seeds * 2,
            seeds_completed,
            best_score: if best_score.is_finite() {
                best_score
            } else {
                0.0
            },
            best_budget_seconds: best_budget,
            best_seed,
            assessment: ConvergenceAssessment {
                verdict,
                evidence,
                best_known: if best_score.is_finite() {
                    best_score
                } else {
                    0.0
                },
                improvement_300_to_900_percent: improvement,
                late_improvement_rate: 0.0,
                canonical_winner: None,
                winner_seed_count: 0,
                final_seed_variance,
            },
        }],
        gates,
    })
}

fn variance(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64
}

fn print_study_summary(summary: &StudySummary) {
    println!("\n== study summary ==");
    for instance in &summary.instances {
        println!(
            "instance {}: {} | {} of {} lineages completed | best {:.2} at {}s (seed {})",
            instance.name,
            instance.title,
            instance.seeds_completed,
            instance.seeds_planned,
            instance.best_score,
            instance.best_budget_seconds,
            instance.best_seed
        );
        println!(
            "  improvement 300->900: {:.2}% | final-seed variance {:.2} | verdict {:?}",
            instance.assessment.improvement_300_to_900_percent,
            instance.assessment.final_seed_variance,
            instance.assessment.verdict
        );
        for line in &instance.assessment.evidence {
            println!("  - {line}");
        }
    }
    let gates = &summary.gates;
    println!(
        "gates: jobs {}/{} completed | resumable {} | corrupt checkpoints {} | consecutive \
         failures {}/{}",
        gates.jobs_completed,
        gates.jobs_total,
        gates.jobs_resumable,
        gates.corrupt_checkpoints,
        gates.consecutive_failures,
        gates.max_consecutive_failures
    );
    println!(
        "engineering: integration {}, tests {} (not evaluated by the runner), semantic changes \
         {}",
        summary.engineering.integration_pass,
        summary.engineering.tests_pass,
        summary.engineering.unexpected_semantic_changes.len()
    );
    println!(
        "artifacts: summary {} | status {} | per-lineage checkpoints + run reports under {}",
        StudyRelativePath::summary_file().as_str(),
        StudyRelativePath::status_file().as_str(),
        StudyRelativePath::instance_dir(&summary.instances[0].name)
            .map(|path| path.as_str().to_string())
            .unwrap_or_else(|_| "?".to_string())
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_csv_parses_prefixes_and_rejects_garbage() {
        let plan = parse_budgets("1,5,15,60").unwrap();
        assert_eq!(
            plan.steps()
                .iter()
                .map(|step| step.cumulative_seconds)
                .collect::<Vec<_>>(),
            vec![1, 5, 15, 60]
        );
        assert!(parse_budgets("1,5,15,60,300,900").is_ok());
        assert!(parse_budgets("").is_err());
        assert!(parse_budgets("1,15").is_err());
        assert!(parse_budgets("60,1,5").is_err());
        assert!(parse_budgets("1,5,banana").is_err());
        assert!(parse_budgets("1, 5, 15").is_ok());
    }

    #[test]
    fn cold_tasks_are_single_step_and_split_by_budget() {
        let plan = WarmStartBudgetPlan::new(&[1, 5, 15, 60, 300, 900]).unwrap();
        let tasks = build_tasks("grenado-real", &plan, 2, 3).unwrap();
        assert_eq!(tasks.len(), 2 + 6);
        let warm: Vec<_> = tasks.iter().filter(|task| task.warm_chain).collect();
        assert_eq!(warm.len(), 2);
        assert_eq!(warm[0].budgets, vec![1, 5, 15, 60, 300, 900]);
        let cold: Vec<_> = tasks.iter().filter(|task| !task.warm_chain).collect();
        assert_eq!(cold.len(), 6);
        for task in &cold {
            assert_eq!(task.budgets.len(), 1);
        }
        assert_eq!(cold[0].seed, 0);
        assert_eq!(cold[0].budgets[0], 60);
        assert_eq!(cold[3].seed, 3);
        assert_eq!(cold[3].budgets[0], 900);
    }

    #[test]
    fn quantiles_are_nearest_rank() {
        assert_eq!(quantiles(&[]), (0.0, 0.0));
        assert_eq!(quantiles(&[1.0, 2.0, 3.0, 4.0]), (3.0, 1.0));
        assert_eq!(quantiles(&[1.0, 2.0, 3.0]), (2.0, 1.0));
        assert_eq!(quantiles(&[5.0]), (5.0, 0.0));
    }

    #[test]
    fn row_keys_are_ordered_and_distinct() {
        let mut keys = [
            RowKey {
                instance: "grenado-real".to_string(),
                seed: 0,
                run_kind: "cold-start".to_string(),
                budget: 60,
            },
            RowKey {
                instance: "grenado-real".to_string(),
                seed: 0,
                run_kind: "warm-start".to_string(),
                budget: 1,
            },
            RowKey {
                instance: "grenado-real".to_string(),
                seed: 0,
                run_kind: "warm-start".to_string(),
                budget: 5,
            },
        ];
        keys.sort();
        // RowKey orders by (instance, seed, run_kind, budget): the cold-start
        // row sorts first on its run_kind label.
        assert_eq!(keys[0].run_kind, "cold-start");
        assert_eq!(keys[0].budget, 60);
        assert_eq!(keys[1].budget, 1);
        assert_eq!(keys[2].budget, 5);
    }
}
