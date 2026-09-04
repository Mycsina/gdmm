//! The staged discovery funnel over build skeletons
//! Each skeleton becomes a from-scratch
//! ALNS search with fixed masteries, a locked main skill, and an
//! evaluation-count budget. Cells checkpoint to disk, so an interrupted
//! run resumes where it stopped.
//!
//! The confidence gate applies to every ranking decision
//! (survivor promotion, finalist promotion, and the final table): a cell
//! whose absolute confidence label is `unsupported` cannot rank above
//! validated or modelled cells unless `--allow-approximate` lifts the
//! gate. Labels stay visible in the summary either way.
//!
//! Rejection persistence: empty cells record why they produced nothing
//! (dominant restart-final gate, or a cell-level fallback), both in their
//! checkpoint JSON and as per-stage reason lines in funnel.md — so a sweep
//! whose cells are mostly empty can still answer "why did this build get
//! nothing".

use crate::{LoadedModel, load_model};
use anyhow::{Context, Result, bail};
use gd_session::EvaluationRuntime;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SEMANTIC_SCHEMA: u32 = 2;

pub(crate) struct FunnelConfig {
    pub game_dir: PathBuf,
    pub out_dir: PathBuf,
    pub sweep_evals: u64,
    pub survivor_evals: u64,
    pub final_evals: u64,
    pub top_survivors: usize,
    pub top_finalists: usize,
    pub seconds: Option<u64>,
    /// Skeleton indices to run (default: all). Only `dev funnel` reads a
    /// skeleton file, so only that entry point sets this.
    pub limit: Option<Vec<usize>>,
    /// Confidence gate: when false (the default), a cell whose
    /// absolute confidence label is `unsupported` cannot rank above
    /// validated or modelled cells. When true, unsupported cells rank by
    /// DPS like any other; either way the label stays visible in the
    /// summary.
    pub allow_approximate: bool,
    /// Collect opt-in search diagnostics for each cell.
    pub telemetry: bool,
    /// Optional markdown lines written right after the funnel.md title
    /// (`discover` records its filters and match count there).
    pub preamble: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunnelCell {
    /// Version of the semantic assumptions/checkpoint contract.
    /// Old cells are intentionally rerun so their missing assumptions cannot
    /// be mistaken for parity evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_schema: Option<u32>,
    /// Version of the detailed telemetry schema attached to this cell.
    /// Telemetry-enabled runs never reuse a checkpoint without this marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_schema: Option<u32>,
    pub pair: [u8; 2],
    pub main_skill: String,
    pub skill_name: String,
    pub dps: f32,
    pub survival: f32,
    pub confidence: String,
    pub evals_used: u64,
    /// Optional candidate/archive identity retained in checkpoints for
    /// semantic parity and audit. These fields are absent in legacy cells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_hash: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_build: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_result: Option<FunnelResultSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_hashes: Option<Vec<u64>>,
    /// The semantic inputs used by this cell.  Discover is a staged
    /// from-scratch operation, not a baseline EvaluationSession workflow, so
    /// this is a presentation/provenance record rather than session state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assumptions: Option<FunnelAssumptions>,
    /// Why this cell produced nothing feasible (`None` for productive
    /// cells). Empty cells MUST record their dominant reason: today most
    /// sweep cells are empty and their checkpoints could not answer why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejections: Option<Vec<crate::RejectionReasonEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<gd_search::search::SearchTelemetry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunnelResultSummary {
    pub dps: f32,
    pub sheet_dps: f32,
    pub rate: f32,
    pub sheet_rate: f32,
    pub charges: f32,
}

/// Assumptions shared by every skeleton search cell.  Keep the values
/// explicit and data-only: the funnel owns policy compilation and search
/// stages, while this record lets CLI consumers compare semantic inputs
/// without parsing human-facing markdown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunnelAssumptions {
    /// Identity of the generated skeleton and staged operation inputs. These
    /// are optional only for backward-readable legacy checkpoints; absence is
    /// never treated as a match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skeleton_pair: Option<[u8; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skeleton_main_skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Stage-specific effective evaluator budget and timeout identity.
    /// Optional for backward-readable legacy checkpoints; absence never
    /// matches a current expected identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_evals: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    pub target: FunnelTargetAssumptions,
    pub execution_profile: String,
    pub rotation: FunnelRotationAssumptions,
    pub roll_mode: String,
    pub data_fingerprint: u64,
    pub evaluator_semantic_identity: u64,
    pub policy_identity: u64,
    pub confidence_policy: String,
    pub approximation: String,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunnelRotationAssumptions {
    pub duration_seconds: f64,
    pub max_actions_per_minute: Option<f32>,
    pub movement_uptime_loss: f32,
    pub movement_pause_seconds: f32,
    pub priority: Vec<String>,
    pub execution_profile: Option<gd_model::execution::ExecutionProfile>,
    pub energy_model: String,
    pub rng_seed: u64,
    pub use_filler: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunnelTargetAssumptions {
    pub enemy_resist: [f32; gd_model::damage::N_TYPES],
    pub enemy_da: f32,
    pub enemy_armor: f32,
    pub enemy_absorption: f32,
    pub enemy_freeze_eligible: bool,
    pub enemy_pack_size: f32,
    pub enemy_pack_radius: f32,
}

impl FunnelTargetAssumptions {
    fn profile(&self) -> gd_model::damage::TargetProfile {
        gd_model::damage::TargetProfile {
            resists: self.enemy_resist,
            da: self.enemy_da,
            armor: self.enemy_armor,
            absorption: self.enemy_absorption,
            freeze_eligible: self.enemy_freeze_eligible,
            pack_size: self.enemy_pack_size,
            pack_radius: self.enemy_pack_radius,
        }
    }
}

fn assumptions_for(
    runtime: &EvaluationRuntime<'_>,
    policy: &gd_model::build_policy::CompiledBuildPolicy,
    config: &FunnelConfig,
    rotation: &gd_rotation::RotationConfig,
    provenance: &str,
) -> FunnelAssumptions {
    let data_fingerprint = runtime.data_fingerprint();
    FunnelAssumptions {
        skeleton_pair: None,
        skeleton_main_skill: None,
        stage: None,
        seed: None,
        budget_evals: None,
        requested_seconds: None,
        timeout_seconds: None,
        target: FunnelTargetAssumptions {
            enemy_resist: [0.0; gd_model::damage::N_TYPES],
            enemy_da: 3000.0,
            enemy_armor: 4000.0,
            enemy_absorption: 100.0,
            enemy_freeze_eligible: false,
            enemy_pack_size: 1.0,
            enemy_pack_radius: 6.0,
        },
        execution_profile: "practical".to_string(),
        rotation: FunnelRotationAssumptions {
            duration_seconds: rotation.duration_seconds,
            max_actions_per_minute: rotation.max_actions_per_minute,
            movement_uptime_loss: rotation.movement_uptime_loss,
            movement_pause_seconds: rotation.movement_pause_seconds,
            priority: rotation.priority.clone(),
            execution_profile: rotation.execution_profile.clone(),
            energy_model: format!("{:?}", rotation.energy_model),
            rng_seed: rotation.rng_seed,
            use_filler: rotation.use_filler,
        },
        roll_mode: gd_model::rolls::RollMode::Nominal.label(),
        data_fingerprint,
        evaluator_semantic_identity: gd_evaluator::hashes::semantics_identity_hash(
            data_fingerprint,
        ),
        // Compiled policy is not serialized by the model layer. Its Debug
        // representation is canonical over ordered maps/sets and gives the
        // checkpoint a stable, comparable identity without changing policy
        // enforcement or search behavior.
        policy_identity: gd_evaluator::hashes::hash_str(0, &format!("{policy:?}")),
        confidence_policy: if config.allow_approximate {
            "allow-approximate".to_string()
        } else {
            "validated-or-modelled-first".to_string()
        },
        approximation: "cell confidence is evaluator-derived; no nominal fallback".to_string(),
        provenance: provenance.to_string(),
    }
}

fn compile_skeleton_policy(
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
) -> Result<gd_model::build_policy::CompiledBuildPolicy> {
    let [a, b] = skeleton.mastery_pair;
    let user = gd_model::build_policy::UserPolicy {
        masteries: gd_model::build_policy::MasteryPolicy::Fixed([a, b]),
        skills: gd_model::build_policy::SkillPolicy {
            pins: vec![gd_model::build_policy::SkillPin {
                skill: skeleton.main_skill.clone(),
                kind: gd_model::build_policy::SkillPinKind::Minimum(1),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    gd_model::build_policy::compile(
        &user,
        &gd_model::build_policy::PolicyCompile {
            baseline: None,
            trees: &model.trees,
            items: &model.items,
            devotions: &model.devotions,
        },
    )
    .map_err(|err| anyhow::anyhow!("policy compile failed: {err}"))
}

fn practical_rotation() -> Result<gd_rotation::RotationConfig> {
    Ok(gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset("practical")
            .context("practical execution profile")?,
    ))
}

fn expected_assumptions(
    runtime: &EvaluationRuntime<'_>,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    config: &FunnelConfig,
    stage: &str,
    seed: u64,
    budget_evals: u64,
) -> Result<FunnelAssumptions> {
    let policy = compile_skeleton_policy(model, skeleton)?;
    let rotation = practical_rotation()?;
    let mut assumptions = assumptions_for(
        runtime,
        &policy,
        config,
        &rotation,
        &model.store.provenance.fingerprint(),
    );
    assumptions.skeleton_pair = Some(skeleton.mastery_pair);
    assumptions.skeleton_main_skill = Some(skeleton.main_skill.clone());
    assumptions.stage = Some(stage.to_string());
    assumptions.seed = Some(seed);
    assumptions.budget_evals = Some(budget_evals);
    assumptions.requested_seconds = config.seconds;
    assumptions.timeout_seconds = Some(effective_timeout_seconds(config));
    Ok(assumptions)
}

fn stage_budget(config: &FunnelConfig, stage: &str) -> Result<u64> {
    match stage {
        "stage1" => Ok(config.sweep_evals),
        "stage3" => Ok(config.survivor_evals),
        "stage4" => Ok(config.final_evals),
        other => bail!("unknown stage {other:?}"),
    }
}

fn effective_timeout_seconds(config: &FunnelConfig) -> u64 {
    config.seconds.unwrap_or(3600)
}

fn checkpoint_mismatch_reason(
    cell: &FunnelCell,
    expected: &FunnelAssumptions,
    telemetry: bool,
) -> Option<String> {
    if cell.semantic_schema != Some(SEMANTIC_SCHEMA) {
        return Some(format!(
            "semantic schema {:?} is not current schema {SEMANTIC_SCHEMA}",
            cell.semantic_schema
        ));
    }
    let Some(actual) = cell.assumptions.as_ref() else {
        return Some("legacy checkpoint has no semantic assumptions".to_string());
    };
    if actual.skeleton_pair != Some(cell.pair)
        || actual.skeleton_main_skill.as_deref() != Some(cell.main_skill.as_str())
    {
        return Some("checkpoint cell/skeleton identity disagrees".to_string());
    }
    if actual != expected {
        let fields = [
            (
                "skeleton",
                actual.skeleton_pair != expected.skeleton_pair
                    || actual.skeleton_main_skill != expected.skeleton_main_skill,
            ),
            ("stage", actual.stage != expected.stage),
            ("seed", actual.seed != expected.seed),
            ("budget", actual.budget_evals != expected.budget_evals),
            (
                "timeout/seconds",
                actual.requested_seconds != expected.requested_seconds
                    || actual.timeout_seconds != expected.timeout_seconds,
            ),
            ("target", actual.target != expected.target),
            (
                "execution/rotation",
                actual.rotation != expected.rotation
                    || actual.execution_profile != expected.execution_profile,
            ),
            ("roll", actual.roll_mode != expected.roll_mode),
            (
                "data/evaluator",
                actual.data_fingerprint != expected.data_fingerprint
                    || actual.evaluator_semantic_identity != expected.evaluator_semantic_identity,
            ),
            ("policy", actual.policy_identity != expected.policy_identity),
            (
                "confidence/provenance",
                actual.confidence_policy != expected.confidence_policy
                    || actual.approximation != expected.approximation
                    || actual.provenance != expected.provenance,
            ),
        ];
        let changed = fields
            .into_iter()
            .filter_map(|(name, changed)| changed.then_some(name))
            .collect::<Vec<_>>();
        return Some(format!(
            "semantic identity mismatch ({})",
            changed.join(", ")
        ));
    }
    if telemetry && (cell.telemetry_schema != Some(1) || cell.telemetry.is_none()) {
        return Some(
            "telemetry was requested but checkpoint has no schema-1 telemetry".to_string(),
        );
    }
    None
}

fn load_skeletons(path: &Path) -> Result<Vec<gd_model::skeleton::BuildSkeleton>> {
    let raw: gd_model::skeleton::SkeletonFile = serde_json::from_str(
        &std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?,
    )?;
    if raw.format != gd_model::skeleton::SKELETONS_FORMAT {
        bail!(
            "{} has format {:?}; expected {:?}",
            path.display(),
            raw.format,
            gd_model::skeleton::SKELETONS_FORMAT
        );
    }
    Ok(raw.skeletons)
}

fn cell_path(out_dir: &Path, stage: &str, idx: usize) -> PathBuf {
    out_dir.join(stage).join(format!("skeleton-{idx}.json"))
}

fn load_or_run_cell(
    config: &FunnelConfig,
    runtime: &EvaluationRuntime<'_>,
    model: &LoadedModel,
    skeletons: &[gd_model::skeleton::BuildSkeleton],
    idx: usize,
    stage: &str,
) -> Result<FunnelCell> {
    let path = cell_path(&config.out_dir, stage, idx);
    let seed = 1_000 + idx as u64;
    let budget = stage_budget(config, stage)?;
    let expected =
        expected_assumptions(runtime, model, &skeletons[idx], config, stage, seed, budget)?;
    if path.exists() {
        match std::fs::read_to_string(&path) {
            Ok(existing) => match serde_json::from_str::<FunnelCell>(&existing) {
                Ok(cell) => {
                    if let Some(reason) =
                        checkpoint_mismatch_reason(&cell, &expected, config.telemetry)
                    {
                        println!("checkpoint {} rerun: {reason}", path.display());
                    } else {
                        return Ok(cell);
                    }
                }
                Err(error) => println!(
                    "checkpoint {} rerun: unreadable checkpoint ({error})",
                    path.display()
                ),
            },
            Err(error) => println!(
                "checkpoint {} rerun: cannot read checkpoint ({error})",
                path.display()
            ),
        }
    }
    let (cell, _) = run_skeleton_search(
        config,
        runtime,
        model,
        &skeletons[idx],
        budget,
        seed,
        expected,
    )?;
    checkpoint_cell(&path, &cell)?;
    Ok(cell)
}

/// One restricted from-scratch search for a skeleton: fixed mastery pair,
/// locked main skill, practical rotation, evaluation-count budget.
fn run_skeleton_search(
    config: &FunnelConfig,
    runtime: &EvaluationRuntime<'_>,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    budget_evals: u64,
    seed: u64,
    assumptions: FunnelAssumptions,
) -> Result<(FunnelCell, Vec<gd_search::archive::ArchiveEntry>)> {
    let [a, b] = skeleton.mastery_pair;
    let compiled = compile_skeleton_policy(model, skeleton)?;
    let rotation = practical_rotation()?;
    let cfg = crate::search_config_for_skeleton(
        model,
        [a, b],
        &skeleton.main_skill,
        compiled,
        budget_evals,
        seed,
        config.seconds.map(Duration::from_secs),
        rotation,
    );

    // Discover creates builds from scratch and therefore remains operation
    // owned. The runtime is only used as the shared semantic/evaluator
    // factory; no fake baseline session is introduced for a skeleton.
    run_skeleton_search_with_evaluator(
        config,
        runtime.fork_evaluator(),
        model,
        skeleton,
        budget_evals,
        assumptions,
        cfg,
    )
}

/// Execute one already-configured skeleton search with an owned evaluator.
/// Keeping this narrow seam lets the parity test compare the historical
/// direct evaluator factory with the runtime factory without changing the
/// operation's search ownership or configuration.
pub(crate) fn run_skeleton_search_with_evaluator(
    config: &FunnelConfig,
    evaluator: gd_evaluator::build::Evaluator<'_>,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    budget_evals: u64,
    assumptions: FunnelAssumptions,
    cfg: gd_search::search::SearchConfig,
) -> Result<(FunnelCell, Vec<gd_search::archive::ArchiveEntry>)> {
    let mut engine =
        gd_search::search::SearchEngine::try_new(evaluator, cfg).map_err(anyhow::Error::msg)?;
    if config.telemetry {
        engine.enable_telemetry();
    }
    let outcome = engine.run(&model.items);
    let telemetry = config.telemetry.then(|| engine.telemetry_snapshot());

    let mut best_entry: Option<gd_search::archive::ArchiveEntry> = None;
    let mut best_dps = f32::NEG_INFINITY;
    for entry in &outcome.archive {
        if entry.point.dps() > best_dps {
            best_dps = entry.point.dps();
            best_entry = Some(entry.clone());
        }
    }
    let (point, build, result) = match &best_entry {
        Some(entry) => {
            let result = outcome
                .builds
                .iter()
                .find(|(_, b, _)| engine.ev.build_hash(b) == entry.hash)
                .map(|(_, _, r)| r.clone());
            (entry.point, entry.build.clone(), result)
        }
        None => {
            // A skeleton can legitimately produce nothing feasible within
            // its budget. Such cells report zero DPS and rank last instead
            // of aborting the funnel — and record why they are empty.
            let cell = FunnelCell {
                semantic_schema: Some(SEMANTIC_SCHEMA),
                telemetry_schema: config.telemetry.then_some(1),
                pair: skeleton.mastery_pair,
                main_skill: skeleton.main_skill.clone(),
                skill_name: skeleton.skill_name.clone(),
                dps: 0.0,
                survival: 0.0,
                confidence: String::new(),
                evals_used: engine.evals_used(),
                candidate_hash: None,
                candidate_build: None,
                candidate_result: None,
                archive_hashes: Some(Vec::new()),
                assumptions: Some(assumptions.clone()),
                rejections: Some(empty_cell_rejections(
                    engine.restart_gate_rejections(),
                    outcome.feasible_restarts,
                    outcome.alns_stats.as_ref(),
                    budget_evals,
                )),
                telemetry,
            };
            return Ok((cell, Vec::new()));
        }
    };

    let confidence = result
        .as_ref()
        .map(|result| {
            let components = gd_evaluator::confidence::build_confidence_components(
                &engine.ev,
                &build,
                Some(&skeleton.main_skill),
                &result,
            );
            gd_evaluator::confidence::ConfidenceReport::new(components)
                .absolute()
                .label()
                .to_string()
        })
        .unwrap_or_default();

    let candidate_result = result.as_ref().map(|result| FunnelResultSummary {
        dps: result.dps,
        sheet_dps: result.sheet_dps,
        rate: result.rate,
        sheet_rate: result.sheet_rate,
        charges: result.charges,
    });
    let candidate_hash = best_entry.as_ref().map(|entry| entry.hash);
    let candidate_build = best_entry
        .as_ref()
        .map(|_| gd_search::archive::build_spec_json(&build, &assumptions.target.profile()));
    let archive_hashes = Some(outcome.archive.iter().map(|entry| entry.hash).collect());

    let cell = FunnelCell {
        semantic_schema: Some(SEMANTIC_SCHEMA),
        telemetry_schema: config.telemetry.then_some(1),
        pair: skeleton.mastery_pair,
        main_skill: skeleton.main_skill.clone(),
        skill_name: skeleton.skill_name.clone(),
        dps: point.dps(),
        survival: point.values[2],
        confidence,
        evals_used: engine.evals_used(),
        candidate_hash,
        candidate_build,
        candidate_result,
        archive_hashes,
        assumptions: Some(assumptions),
        rejections: None,
        telemetry,
    };

    Ok((cell, outcome.archive))
}

/// Test-only compatibility path representing the pre-M29 direct evaluator
/// construction. It is intentionally not used by the CLI.
#[cfg(test)]
pub(crate) fn run_skeleton_search_direct_for_parity(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    budget_evals: u64,
    seed: u64,
    stage: &str,
) -> Result<(FunnelCell, Vec<gd_search::archive::ArchiveEntry>)> {
    let runtime = EvaluationRuntime::new(crate::evaluator_for(model)?);
    let assumptions =
        expected_assumptions(&runtime, model, skeleton, config, stage, seed, budget_evals)?;
    let policy = compile_skeleton_policy(model, skeleton)?;
    let rotation = practical_rotation()?;
    let cfg = crate::search_config_for_skeleton(
        model,
        skeleton.mastery_pair,
        &skeleton.main_skill,
        policy,
        budget_evals,
        seed,
        config.seconds.map(Duration::from_secs),
        rotation,
    );
    run_skeleton_search_with_evaluator(
        config,
        crate::evaluator_for(model)?,
        model,
        skeleton,
        budget_evals,
        assumptions,
        cfg,
    )
}

#[cfg(test)]
pub(crate) fn run_skeleton_search_runtime_for_parity(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    budget_evals: u64,
    seed: u64,
    stage: &str,
) -> Result<(FunnelCell, Vec<gd_search::archive::ArchiveEntry>)> {
    let runtime = EvaluationRuntime::new(crate::evaluator_for(model)?);
    let assumptions =
        expected_assumptions(&runtime, model, skeleton, config, stage, seed, budget_evals)?;
    let policy = compile_skeleton_policy(model, skeleton)?;
    let rotation = practical_rotation()?;
    let cfg = crate::search_config_for_skeleton(
        model,
        skeleton.mastery_pair,
        &skeleton.main_skill,
        policy,
        budget_evals,
        seed,
        config.seconds.map(Duration::from_secs),
        rotation,
    );
    run_skeleton_search_with_evaluator(
        config,
        runtime.fork_evaluator(),
        model,
        skeleton,
        budget_evals,
        assumptions,
        cfg,
    )
}

fn checkpoint_cell(path: &Path, cell: &FunnelCell) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("cell path parent")?)?;
    std::fs::write(path, serde_json::to_string_pretty(cell)?)?;
    Ok(())
}

/// Why a cell's search produced an empty archive: one entry per failed
/// restart-final eligibility gate (dominant first), or the two cell-level
/// fallbacks. Counts are restart finals per gate; details carry the budget
/// and, in ALNS mode, how many generated candidates were constraint-
/// infeasible. Pure over its inputs so every branch is unit-testable.
pub(crate) fn empty_cell_rejections(
    gates: gd_search::search::RestartGateRejections,
    feasible_restarts: u32,
    alns_stats: Option<&gd_search::alns::AlnsStats>,
    budget_evals: u64,
) -> Vec<crate::RejectionReasonEntry> {
    let candidate_detail = alns_stats
        .map(|stats| {
            format!(
                "; {} candidates generated, {} constraint-infeasible",
                stats.candidates_generated, stats.infeasible_candidates
            )
        })
        .unwrap_or_default();
    let push = |reason: &str, count: u64, detail: String| {
        (count > 0).then(|| crate::RejectionReasonEntry {
            reason: reason.to_string(),
            count,
            detail: Some(detail),
        })
    };
    let entries: Vec<crate::RejectionReasonEntry> = [
        push(
            "constraint-infeasible",
            gates.constraint_infeasible,
            format!(
                "restart-final build missed its game constraints within {budget_evals} evals{candidate_detail}"
            ),
        ),
        push(
            "validator-invalid",
            gates.validator_invalid,
            format!(
                "constraint-feasible restart-final build failed structural validation within {budget_evals} evals{candidate_detail}"
            ),
        ),
        push(
            "policy-invalid",
            gates.policy_invalid,
            format!(
                "valid restart-final build violated the compiled skeleton policy within {budget_evals} evals{candidate_detail}"
            ),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !entries.is_empty() {
        let mut sorted = entries;
        sorted.sort_by_key(|entry| std::cmp::Reverse(entry.count));
        return sorted;
    }
    if feasible_restarts > 0 {
        return vec![crate::RejectionReasonEntry {
            reason: "archive-empty-after-feasible".to_string(),
            count: u64::from(feasible_restarts),
            detail: Some(format!(
                "{feasible_restarts} restart finals passed every gate yet none entered the Pareto archive within {budget_evals} evals"
            )),
        }];
    }
    vec![crate::RejectionReasonEntry {
        reason: "no-restart-final".to_string(),
        count: 1,
        detail: Some(format!(
            "budget of {budget_evals} evals expired before any search restart completed{candidate_detail}"
        )),
    }]
}

/// Same emptiness definition the ranking uses.
fn is_empty_cell(cell: &FunnelCell) -> bool {
    cell.dps <= 0.0 && cell.confidence.is_empty()
}

/// Markdown evidence for a stage whose cells came out empty: one line per
/// top reason with distinct-cell counts (capped to keep funnel.md short).
fn empty_stage_reason_lines(cells: &[(usize, FunnelCell)]) -> Vec<String> {
    let empty_cells: Vec<&FunnelCell> = cells
        .iter()
        .map(|(_, cell)| cell)
        .filter(|cell| is_empty_cell(cell))
        .collect();
    if empty_cells.is_empty() {
        return Vec::new();
    }
    // Per reason key: how many cells hit it + the first representative detail.
    let mut per_reason: std::collections::HashMap<String, (u64, &str)> =
        std::collections::HashMap::new();
    for cell in &empty_cells {
        for entry in cell.rejections.iter().flatten() {
            let slot = per_reason
                .entry(entry.reason.clone())
                .or_insert((0, entry.detail.as_deref().unwrap_or("")));
            slot.0 += 1;
        }
    }
    let mut ranked: Vec<(String, u64, &str)> = per_reason
        .into_iter()
        .map(|(reason, (cells_hit, detail))| (reason, cells_hit, detail))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.truncate(8);
    let mut lines = vec![format!(
        "{} cells produced nothing feasible; top reasons:",
        empty_cells.len()
    )];
    for (reason, cells_hit, detail) in ranked {
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(" — {detail}")
        };
        let plural = if cells_hit == 1 { "cell" } else { "cells" };
        lines.push(format!("- {reason}: {cells_hit} {plural}{suffix}"));
    }
    lines
}

/// The confidence gate as a rank key: `(demoted, dps)`. A cell
/// whose absolute confidence label is `unsupported` is demoted below every
/// trusted (capture-validated / rule-validated / modelled) cell when the
/// gate is active; `approximate` labels stay in place, ranked by DPS like
/// any other cell. With `demote_unsupported` false, ordering is DPS only.
fn demoted(demote_unsupported: bool, confidence: &str) -> bool {
    demote_unsupported && confidence == "unsupported"
}

/// Rank cells by the confidence rank key: non-empty results first, undemoted
/// before demoted within that group, then descending DPS. Stable, so
/// equal keys keep their input order.
fn rank_cells(cells: &[(usize, FunnelCell)], demote_unsupported: bool) -> Vec<(usize, FunnelCell)> {
    let mut sorted = cells.to_vec();
    sorted.sort_by(|(_, a), (_, b)| {
        let empty_a = a.dps <= 0.0 && a.confidence.is_empty();
        let empty_b = b.dps <= 0.0 && b.confidence.is_empty();
        empty_a
            .cmp(&empty_b)
            .then(
                demoted(demote_unsupported, &a.confidence)
                    .cmp(&demoted(demote_unsupported, &b.confidence)),
            )
            .then(
                b.dps
                    .partial_cmp(&a.dps)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    sorted
}

pub(crate) fn run(config: &FunnelConfig, skeletons_path: &Path) -> Result<()> {
    let mut skeletons = load_skeletons(skeletons_path)?;
    if let Some(indices) = &config.limit {
        let mut kept = Vec::new();
        for &i in indices {
            if i >= skeletons.len() {
                bail!("skeleton index {i} out of range (0..{})", skeletons.len());
            }
            kept.push(skeletons[i].clone());
        }
        skeletons = kept;
    }
    let model = load_model(&config.game_dir)?;
    funnel_over(config, &model, skeletons)
}

/// The staged funnel over an in-memory skeleton list: the single code path
/// behind `gdmm dev funnel` and `gdmm discover`.
pub(crate) fn funnel_over(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeletons: Vec<gd_model::skeleton::BuildSkeleton>,
) -> Result<()> {
    if skeletons.is_empty() {
        bail!("no skeletons to run");
    }
    // The staged portfolio is not a baseline build workflow, so it does not
    // instantiate EvaluationSession. It does share one runtime-compatible
    // evaluator factory for all operation-owned skeleton searches.
    let runtime = EvaluationRuntime::new(crate::evaluator_for(model)?);
    std::fs::create_dir_all(config.out_dir.join("cells"))?;
    let demote_unsupported = !config.allow_approximate;

    println!(
        "stage 1: sweep, {} skeletons x {} evals",
        skeletons.len(),
        config.sweep_evals
    );
    let mut stage1 = Vec::new();
    for idx in 0..skeletons.len() {
        let cell = load_or_run_cell(config, &runtime, model, &skeletons, idx, "stage1")?;
        stage1.push((idx, cell));
    }
    let survivors_ranked = rank_cells(&stage1, demote_unsupported);
    let survivor_indices: Vec<usize> = survivors_ranked
        .iter()
        .take(config.top_survivors)
        .map(|(idx, _)| *idx)
        .collect();
    drop(survivors_ranked);

    println!(
        "stage 3: survivors, {} x {} evals",
        survivor_indices.len(),
        config.survivor_evals
    );
    let mut stage3 = Vec::new();
    for &idx in &survivor_indices {
        let cell = load_or_run_cell(config, &runtime, model, &skeletons, idx, "stage3")?;
        stage3.push((idx, cell));
    }
    let finalists_ranked = rank_cells(&stage3, demote_unsupported);
    let finalist_indices: Vec<usize> = finalists_ranked
        .iter()
        .take(config.top_finalists)
        .map(|(idx, _)| *idx)
        .collect();
    drop(finalists_ranked);

    println!(
        "stage 4: finals, {} x {} evals",
        finalist_indices.len(),
        config.final_evals
    );
    let mut stage4 = Vec::new();
    for &idx in &finalist_indices {
        let cell = load_or_run_cell(config, &runtime, model, &skeletons, idx, "stage4")?;
        stage4.push((idx, cell));
    }
    // The final table obeys the same confidence gate as every promotion:
    // the summary is ranked by the confidence rank key, not by stage-3 order.
    let finals_ranked = rank_cells(&stage4, demote_unsupported);
    write_summary(config, &stage1, &stage3, &finals_ranked)?;
    Ok(())
}

fn write_summary(
    config: &FunnelConfig,
    stage1: &[(usize, FunnelCell)],
    stage3: &[(usize, FunnelCell)],
    stage4: &[(usize, FunnelCell)],
) -> Result<()> {
    let preamble = config.preamble.as_deref().unwrap_or("");
    let mut text = format!(
        "# Discovery funnel\n\n{preamble}## Stage 4 finals\n\n\
         | pair | main skill | dps | survival | confidence |\n|---|---|---|---|---|\n",
    );
    for (_, cell) in stage4 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} | {:.0} | {} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps, cell.survival, cell.confidence
        ));
    }
    for line in empty_stage_reason_lines(stage4) {
        text.push_str(&line);
        text.push('\n');
    }
    // The confidence column keeps approximate/unsupported labels visible
    // at the survivor boundary too (labels stay visible everywhere).
    text.push_str(
        "\n## Stage 3 survivors\n\n| pair | main skill | dps | confidence |\n|---|---|---|---|\n",
    );
    for (_, cell) in stage3 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} | {} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps, cell.confidence
        ));
    }
    for line in empty_stage_reason_lines(stage3) {
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str(&format!("\nStage 1 swept {} skeletons.\n", stage1.len()));
    for line in empty_stage_reason_lines(stage1) {
        text.push_str(&line);
        text.push('\n');
    }
    if let Some(assumptions) = stage4
        .first()
        .or_else(|| stage3.first())
        .or_else(|| stage1.first())
        .and_then(|(_, cell)| cell.assumptions.as_ref())
    {
        text.push_str("\n## Semantic assumptions\n\n```json\n");
        text.push_str(&serde_json::to_string_pretty(assumptions)?);
        text.push_str("\n```\n");
    }
    std::fs::write(config.out_dir.join("funnel.md"), text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(confidence: &str, dps: f32) -> FunnelCell {
        FunnelCell {
            semantic_schema: None,
            telemetry_schema: None,
            pair: [1, 2],
            main_skill: format!("skill-{confidence}-{dps}"),
            skill_name: String::new(),
            dps,
            survival: 0.0,
            confidence: confidence.to_string(),
            evals_used: 1,
            candidate_hash: None,
            candidate_build: None,
            candidate_result: None,
            archive_hashes: None,
            assumptions: None,
            rejections: None,
            telemetry: None,
        }
    }

    /// An empty cell carrying the dominant reason the sweep produced
    /// nothing (as `run_skeleton_search` records them).
    fn empty_cell_with_rejections() -> FunnelCell {
        let mut cell = cell("", 0.0);
        cell.rejections = Some(empty_cell_rejections(
            gd_search::search::RestartGateRejections {
                constraint_infeasible: 4,
                validator_invalid: 0,
                policy_invalid: 1,
            },
            0,
            None,
            30_000,
        ));
        cell
    }

    fn labels(ranked: &[(usize, FunnelCell)]) -> Vec<&str> {
        ranked.iter().map(|(_, c)| c.confidence.as_str()).collect()
    }

    #[test]
    fn semantic_checkpoint_round_trip_preserves_discover_assumptions() {
        let cell = FunnelCell {
            semantic_schema: Some(SEMANTIC_SCHEMA),
            telemetry_schema: None,
            pair: [1, 2],
            main_skill: "records/skills/test/main.dbr".to_string(),
            skill_name: "Test".to_string(),
            dps: 123.0,
            survival: 4.0,
            confidence: "modelled".to_string(),
            evals_used: 7,
            candidate_hash: None,
            candidate_build: None,
            candidate_result: None,
            archive_hashes: None,
            assumptions: Some(FunnelAssumptions {
                skeleton_pair: Some([1, 2]),
                skeleton_main_skill: Some("records/skills/test/main.dbr".to_string()),
                stage: Some("stage1".to_string()),
                seed: Some(1000),
                budget_evals: Some(8),
                requested_seconds: Some(1),
                timeout_seconds: Some(1),
                target: FunnelTargetAssumptions {
                    enemy_resist: [0.0; gd_model::damage::N_TYPES],
                    enemy_da: 3000.0,
                    enemy_armor: 4000.0,
                    enemy_absorption: 100.0,
                    enemy_freeze_eligible: false,
                    enemy_pack_size: 1.0,
                    enemy_pack_radius: 6.0,
                },
                execution_profile: "practical".to_string(),
                rotation: FunnelRotationAssumptions {
                    duration_seconds: 30.0,
                    max_actions_per_minute: Some(90.0),
                    movement_uptime_loss: 0.15,
                    movement_pause_seconds: 1.0,
                    priority: Vec::new(),
                    execution_profile: gd_model::execution::ExecutionProfile::preset("practical"),
                    energy_model: "PerCast".to_string(),
                    rng_seed: 0x9E37_79B9_7F4A_7C15,
                    use_filler: true,
                },
                roll_mode: "nominal".to_string(),
                data_fingerprint: 11,
                evaluator_semantic_identity: 12,
                policy_identity: 13,
                confidence_policy: "validated-or-modelled-first".to_string(),
                approximation: "cell confidence is evaluator-derived; no nominal fallback"
                    .to_string(),
                provenance: "fixture".to_string(),
            }),
            rejections: None,
            telemetry: None,
        };
        let json = serde_json::to_string(&cell).unwrap();
        let parsed: FunnelCell = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.semantic_schema, Some(SEMANTIC_SCHEMA));
        assert_eq!(parsed.assumptions, cell.assumptions);
    }

    #[test]
    fn checkpoint_identity_reuse_and_mismatch_reasons_are_explicit() {
        let cell = FunnelCell {
            semantic_schema: Some(SEMANTIC_SCHEMA),
            telemetry_schema: Some(1),
            pair: [1, 2],
            main_skill: "records/skills/test/main.dbr".to_string(),
            skill_name: "Test".to_string(),
            dps: 123.0,
            survival: 4.0,
            confidence: "modelled".to_string(),
            evals_used: 7,
            candidate_hash: None,
            candidate_build: None,
            candidate_result: None,
            archive_hashes: None,
            assumptions: Some(FunnelAssumptions {
                skeleton_pair: Some([1, 2]),
                skeleton_main_skill: Some("records/skills/test/main.dbr".to_string()),
                stage: Some("stage1".to_string()),
                seed: Some(1000),
                budget_evals: Some(8),
                requested_seconds: Some(1),
                timeout_seconds: Some(1),
                target: FunnelTargetAssumptions {
                    enemy_resist: [0.0; gd_model::damage::N_TYPES],
                    enemy_da: 3000.0,
                    enemy_armor: 4000.0,
                    enemy_absorption: 100.0,
                    enemy_freeze_eligible: false,
                    enemy_pack_size: 1.0,
                    enemy_pack_radius: 6.0,
                },
                execution_profile: "practical".to_string(),
                rotation: FunnelRotationAssumptions {
                    duration_seconds: 30.0,
                    max_actions_per_minute: Some(90.0),
                    movement_uptime_loss: 0.15,
                    movement_pause_seconds: 1.0,
                    priority: Vec::new(),
                    execution_profile: gd_model::execution::ExecutionProfile::preset("practical"),
                    energy_model: "PerCast".to_string(),
                    rng_seed: 0x9E37_79B9_7F4A_7C15,
                    use_filler: true,
                },
                roll_mode: "nominal".to_string(),
                data_fingerprint: 11,
                evaluator_semantic_identity: 12,
                policy_identity: 13,
                confidence_policy: "validated-or-modelled-first".to_string(),
                approximation: "cell confidence is evaluator-derived; no nominal fallback"
                    .to_string(),
                provenance: "fixture".to_string(),
            }),
            rejections: None,
            telemetry: Some(gd_search::search::SearchTelemetry::default()),
        };
        let expected = cell.assumptions.clone().unwrap();
        assert_eq!(checkpoint_mismatch_reason(&cell, &expected, true), None);

        let changes: &[(&str, fn(&mut FunnelAssumptions))] = &[
            ("data/evaluator", |a: &mut FunnelAssumptions| {
                a.data_fingerprint += 1;
            }),
            ("skeleton", |a: &mut FunnelAssumptions| {
                a.skeleton_pair = Some([2, 3]);
            }),
            ("policy", |a: &mut FunnelAssumptions| {
                a.policy_identity += 1;
            }),
            ("target", |a: &mut FunnelAssumptions| {
                a.target.enemy_da += 1.0;
            }),
            ("execution", |a: &mut FunnelAssumptions| {
                a.rotation.duration_seconds += 1.0;
            }),
            ("roll", |a: &mut FunnelAssumptions| {
                a.roll_mode = "min".to_string();
            }),
            ("stage", |a: &mut FunnelAssumptions| {
                a.stage = Some("stage3".to_string());
            }),
            ("seed", |a: &mut FunnelAssumptions| {
                a.seed = Some(1001);
            }),
            ("budget", |a: &mut FunnelAssumptions| {
                a.budget_evals = Some(9);
            }),
            ("timeout/seconds", |a: &mut FunnelAssumptions| {
                a.requested_seconds = Some(2);
                a.timeout_seconds = Some(2);
            }),
        ];
        for (label, mutate) in changes {
            let mut changed = cell.clone();
            mutate(changed.assumptions.as_mut().unwrap());
            let reason = checkpoint_mismatch_reason(&changed, &expected, true)
                .expect("changed checkpoint must rerun");
            assert!(reason.contains(label), "{label}: {reason}");
        }

        let mut legacy = cell.clone();
        legacy.semantic_schema = None;
        legacy.assumptions = None;
        let reason = checkpoint_mismatch_reason(&legacy, &expected, true).unwrap();
        assert!(reason.contains("semantic schema"));

        let mut missing_telemetry = cell;
        missing_telemetry.telemetry_schema = None;
        missing_telemetry.telemetry = None;
        let reason = checkpoint_mismatch_reason(&missing_telemetry, &expected, true).unwrap();
        assert!(reason.contains("telemetry"));
    }

    #[test]
    fn stage_budgets_and_effective_timeout_are_identity_inputs() {
        let config = FunnelConfig {
            game_dir: PathBuf::new(),
            out_dir: PathBuf::new(),
            sweep_evals: 11,
            survivor_evals: 22,
            final_evals: 33,
            top_survivors: 1,
            top_finalists: 1,
            seconds: Some(7),
            limit: None,
            allow_approximate: false,
            telemetry: false,
            preamble: None,
        };
        assert_eq!(stage_budget(&config, "stage1").unwrap(), 11);
        assert_eq!(stage_budget(&config, "stage3").unwrap(), 22);
        assert_eq!(stage_budget(&config, "stage4").unwrap(), 33);
        assert_eq!(
            stage_budget(&config, "unknown").unwrap_err().to_string(),
            "unknown stage \"unknown\""
        );

        assert_eq!(effective_timeout_seconds(&config), 7);
        let default_timeout = FunnelConfig {
            seconds: None,
            ..config
        };
        assert_eq!(default_timeout.seconds, None);
        assert_eq!(effective_timeout_seconds(&default_timeout), 3600);
    }

    /// The core confidence rule: an unsupported headline cannot outrank a
    /// capture-validated row, no matter how much higher its DPS is.
    #[test]
    fn unsupported_demotes_below_validated() {
        let cells = vec![
            (0, cell("unsupported", 900.0)),
            (1, cell("capture-validated", 100.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(labels(&ranked), ["capture-validated", "unsupported"]);
    }

    /// Approximate stays in place: it is visible, not demoted, so it
    /// keeps the top spot it earned on DPS.
    #[test]
    fn approximate_stays_in_place() {
        let cells = vec![
            (0, cell("approximate", 300.0)),
            (1, cell("capture-validated", 100.0)),
            (2, cell("modeled", 200.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(
            labels(&ranked),
            ["approximate", "modeled", "capture-validated"]
        );
    }

    /// --allow-approximate lifts the gate: unsupported ranks by DPS and
    /// only its label marks it.
    #[test]
    fn gate_off_ranks_purely_by_dps() {
        let cells = vec![
            (0, cell("unsupported", 900.0)),
            (1, cell("capture-validated", 100.0)),
        ];
        let ranked = rank_cells(&cells, false);
        assert_eq!(labels(&ranked), ["unsupported", "capture-validated"]);
    }

    /// Within a demotion class the order is descending DPS; every trusted
    /// label (modelled included) beats unsupported.
    #[test]
    fn within_class_order_is_dps_and_all_trusted_beat_unsupported() {
        let cells = vec![
            (0, cell("rule-validated", 50.0)),
            (1, cell("unsupported", 800.0)),
            (2, cell("modeled", 150.0)),
            (3, cell("capture-validated", 20.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(
            labels(&ranked),
            [
                "modeled",
                "rule-validated",
                "capture-validated",
                "unsupported"
            ]
        );
    }

    /// Cells with no feasible build carry an empty label; they keep DPS
    /// ordering (0.0) inside the undemoted class, which naturally drops
    /// them below any productive row without special-casing.
    #[test]
    fn empty_label_is_not_demoted() {
        let cells = vec![(0, cell("", 0.0)), (1, cell("modeled", 10.0))];
        let ranked = rank_cells(&cells, true);
        assert_eq!(labels(&ranked), ["modeled", ""]);
    }
    #[test]
    fn empty_cells_rank_last_even_above_demotion() {
        let cells = vec![
            (0, cell("unsupported", 199_148.0)),
            (1, cell("", 0.0)),
            (2, cell("approximate", 41_799.0)),
        ];
        let ranked = rank_cells(&cells, true);
        let names: Vec<String> = ranked.into_iter().map(|(_, c)| c.main_skill).collect();
        assert!(names[0].contains("approximate-41799") || names[2].contains("unsupported-199148"));
        // The empty cell is always last.
        assert!(
            names[2].contains("skill--0"),
            "empty cell ranks last: {names:?}"
        );
    }

    /// The core evidence rule: an empty cell records why it is empty, with
    /// the dominant gate first.
    #[test]
    fn empty_cells_record_their_dominant_reason() {
        let rejected = empty_cell_with_rejections();
        assert!(is_empty_cell(&rejected), "still an empty cell for ranking");
        let entries = rejected.rejections.expect("empty cells carry reasons");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].reason, "constraint-infeasible");
        assert_eq!(entries[0].count, 4);
        assert!(entries[0].detail.as_deref().unwrap().contains("30000"));
        assert_eq!(entries[1].reason, "policy-invalid");
        // Productive cells stay lean: the field is absent from their JSON.
        let productive = cell("modeled", 100.0);
        assert!(productive.rejections.is_none());
        let json = serde_json::to_string(&productive).unwrap();
        assert!(!json.contains("rejections"), "{json}");
    }

    /// The two cell-level fallbacks when no gate was counted.
    #[test]
    fn empty_cell_fallbacks_cover_feasible_but_archiveless_and_dead_budgets() {
        let feasible_no_archive = empty_cell_rejections(Default::default(), 3, None, 30_000);
        assert_eq!(feasible_no_archive.len(), 1);
        assert_eq!(
            feasible_no_archive[0].reason,
            "archive-empty-after-feasible"
        );
        assert_eq!(feasible_no_archive[0].count, 3);

        let alns = gd_search::alns::AlnsStats::new(&[], &[]);
        let dead_budget = empty_cell_rejections(Default::default(), 0, Some(&alns), 30_000);
        assert_eq!(dead_budget.len(), 1);
        assert_eq!(dead_budget[0].reason, "no-restart-final");
        assert!(
            dead_budget[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("expired before any search restart completed")
        );
    }

    /// Checkpoints written before rejection persistence existed still load;
    /// they simply carry no reasons.
    #[test]
    fn old_funnel_cells_without_rejections_still_deserialize() {
        let old = r#"{"pair":[5,10],"main_skill":"onslaught1","skill_name":"Onslaught",
                      "dps":128211.0,"survival":25.0,"confidence":"unsupported","evals_used":30000}"#;
        let parsed: FunnelCell = serde_json::from_str(old).unwrap();
        assert!(parsed.rejections.is_none());
        assert!(!is_empty_cell(&parsed));
    }

    /// funnel.md gains per-stage reason lines when a stage has empty cells,
    /// and nothing when every cell produced a build.
    #[test]
    fn summary_lines_report_empty_stage_reasons() {
        let mut empty = empty_cell_with_rejections();
        empty.main_skill = "dead".to_string();
        let mut empty2 = empty_cell_with_rejections();
        empty2.main_skill = "dead2".to_string();
        let stage: Vec<(usize, FunnelCell)> = vec![
            (0, cell("modeled", 100.0)),
            (1, empty),
            (2, empty2),
            (3, cell("", 0.0)),
        ];
        let lines = empty_stage_reason_lines(&stage);
        assert_eq!(lines[0], "3 cells produced nothing feasible; top reasons:");
        assert!(
            lines[1].starts_with("- constraint-infeasible: 2 cells — "),
            "{}",
            lines[1]
        );
        assert!(
            lines[2].starts_with("- policy-invalid: 2 cells"),
            "{}",
            lines[2]
        );

        let single: Vec<(usize, FunnelCell)> = vec![(0, empty_cell_with_rejections())];
        let lines = empty_stage_reason_lines(&single);
        assert!(
            lines[1].contains("constraint-infeasible: 1 cell "),
            "{}",
            lines[1]
        );

        let productive: Vec<(usize, FunnelCell)> =
            vec![(0, cell("modeled", 100.0)), (1, cell("approx", 50.0))];
        assert!(empty_stage_reason_lines(&productive).is_empty());
    }
}
