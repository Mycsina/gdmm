//! Production discover portfolio orchestration.
//! This module owns the discover operation's portfolio, checkpoints, and
//! archive replay. Numerical evaluation, feasibility, local search, and
//! archive admission remain owned by gd-search and the evaluator.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use gd_constraints::SolveLimits;
use gd_evaluator::build::{BuildResult, Evaluator};
use gd_evaluator::confidence::ConfidenceReport;
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet::CharConfig;
use gd_model::damage::TargetProfile;
use gd_model::devotions::DevotionRules;
use gd_model::execution::ExecutionProfile;
use gd_model::skeleton::{BuildSkeleton, Playstyle};
use gd_model::validation::BuildValidator;
use gd_search::archive::{ArchiveConfig, ArchiveEntry, ArchivePoint, ArchiveReplayStats};
use gd_search::portfolio::{
    ArchivedBranch, BranchOutcome, BranchProvenance, BranchResult, LocalBranchDiagnostic,
    LocalBranchStatus, LocalOperationClassification, PortfolioStart, StartOutcome, StartRejection,
    StartVariant, UniformLnsBudget, deduplicate_materialized_starts, materialize_starts,
    portfolio_seed, replay_ordered_archived_branches, run_uniform_lns_branch,
};
use gd_session::EvaluationRuntime;
use serde::{Deserialize, Serialize};

use crate::discover::{DiscoverConfig, StyleFilter};
use crate::{LoadedModel, evaluator_for, search_config_for_skeleton};

pub(crate) const PORTFOLIO_FORMAT: &str = "gdmm-m30-discover-portfolio-v1";
const PORTFOLIO_SCHEMA: u32 = 2;
const CODE_IDENTITY: &str = "gdmm-cli-portfolio/v1";
const SEARCH_IDENTITY: &str = "gd-search-uniform-joint-actions/v1";

const COHORT: &[(&str, [u8; 2], &str, Playstyle)] = &[
    (
        "attacker-cadence",
        [1, 2],
        "records/skills/playerclass01/cadence1.dbr",
        Playstyle::Attacker,
    ),
    (
        "attacker-onslaught",
        [2, 10],
        "records/skills/playerclass10/onslaught1.dbr",
        Playstyle::Attacker,
    ),
    (
        "caster-grenado",
        [2, 5],
        "records/skills/playerclass02/grenado1.dbr",
        Playstyle::Caster,
    ),
    (
        "caster-arcanemissile",
        [5, 7],
        "records/skills/playerclass05/arcanemissile.dbr",
        Playstyle::Caster,
    ),
    (
        "channel-aetherray-1-5",
        [1, 5],
        "records/skills/playerclass05/aetherray1.dbr",
        Playstyle::Channel,
    ),
    (
        "channel-aetherray-5-7",
        [5, 7],
        "records/skills/playerclass05/aetherray1.dbr",
        Playstyle::Channel,
    ),
    (
        "pet-hellhound",
        [1, 3],
        "records/skills/playerclass03/summon_hellhound1.dbr",
        Playstyle::Pet,
    ),
    (
        "pet-briarthorn",
        [2, 6],
        "records/skills/playerclass06/summon_briarthorn1.dbr",
        Playstyle::Pet,
    ),
    (
        "dot-pox",
        [3, 4],
        "records/skills/playerclass03/pox1.dbr",
        Playstyle::Caster,
    ),
    (
        "dot-devouringswarm",
        [2, 6],
        "records/skills/playerclass06/devouringswarm1.dbr",
        Playstyle::Caster,
    ),
];

#[derive(Debug, Clone)]
pub(crate) struct PortfolioOptions {
    pub out_dir: PathBuf,
    pub style: Option<StyleFilter>,
    pub no_pets: bool,
    pub class_pair: Option<[u8; 2]>,
    pub evals: u64,
    pub allocator_diagnostic: u64,
    pub seconds: u64,
    pub portfolio_limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    hash: u64,
    build: serde_json::Value,
    point: [f32; 8],
    result_hash: u64,
    confidence: StoredConfidence,
    identity: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StoredConfidenceComponent {
    record: String,
    mechanic: String,
    relevance: String,
    confidence: String,
    reason: String,
    cancels_in_relative: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StoredConfidence {
    absolute: String,
    relative: String,
    components: Vec<StoredConfidenceComponent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCandidateResult {
    score: f32,
    dps: f32,
    sheet_dps: f32,
    rate: f32,
    clear: f32,
    resists_ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCandidate {
    hash: u64,
    candidate_hash: u64,
    build: serde_json::Value,
    result: StoredCandidateResult,
    result_hash: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartRecord {
    format: String,
    identity: serde_json::Value,
    skeleton_id: String,
    variant: String,
    status: String,
    canonical_hash: Option<u64>,
    build: Option<serde_json::Value>,
    policy_identity: Option<u64>,
    gates: Option<serde_json::Value>,
    rejection: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalRecord {
    format: String,
    identity: serde_json::Value,
    skeleton_id: String,
    variant: String,
    local_seed: u64,
    status: String,
    classifications: Vec<String>,
    diagnostics: Vec<String>,
    confidence_rejections: Vec<String>,
    evals: u64,
    elapsed_ms: u128,
    first_feasible_ms: Option<u128>,
    work: gd_evaluator::cache::WorkSnapshot,
    cache_hits: u64,
    archive_entries: Vec<StoredEntry>,
    candidates: Vec<StoredCandidate>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchiveRecord {
    format: String,
    schema: u32,
    identity: serde_json::Value,
    replay: ArchiveReplayStats,
    pool: Vec<StoredEntry>,
    provenance: Vec<StoredArchiveProvenance>,
    entries: Vec<StoredEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredArchiveProvenance {
    skeleton_id: String,
    variant: String,
    local_seed: u64,
    emission_index: usize,
    canonical_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordError {
    MalformedRecord(String),
    CheckpointIdentityMismatch(String),
    BuildHashMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    ResultHashMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    CandidateHashMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    ArchiveHashMismatch(String),
    ConfidenceMismatch(String),
    ArchiveReplayMismatch(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedRecord(path) => write!(f, "MalformedRecord: {path}"),
            Self::CheckpointIdentityMismatch(path) => {
                write!(f, "CheckpointIdentityMismatch: {path}")
            }
            Self::BuildHashMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "BuildHashMismatch: {path} expected {expected}, got {actual}"
            ),
            Self::ResultHashMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "ResultHashMismatch: {path} expected {expected}, got {actual}"
            ),
            Self::CandidateHashMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "CandidateHashMismatch: {path} expected {expected}, got {actual}"
            ),
            Self::ArchiveHashMismatch(path) => write!(f, "ArchiveHashMismatch: {path}"),
            Self::ConfidenceMismatch(path) => write!(f, "ConfidenceMismatch: {path}"),
            Self::ArchiveReplayMismatch(detail) => {
                write!(f, "ArchiveReplayMismatch: {detail}")
            }
        }
    }
}

impl Error for RecordError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PortfolioManifest {
    format: String,
    schema: u32,
    identity: serde_json::Value,
    assumptions: serde_json::Value,
    starts: Vec<StartRecordSummary>,
    locals: Vec<LocalRecordSummary>,
    archive: ArchiveSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartRecordSummary {
    skeleton_id: String,
    variant: String,
    status: String,
    canonical_hash: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalRecordSummary {
    skeleton_id: String,
    variant: String,
    local_seed: u64,
    status: String,
    classifications: Vec<String>,
    diagnostics: Vec<String>,
    confidence_rejections: Vec<String>,
    evals: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchiveSummary {
    entries: Vec<u64>,
    replay: ArchiveReplayStats,
}

fn target() -> TargetProfile {
    TargetProfile {
        da: 3_000.0,
        armor: 4_000.0,
        absorption: 100.0,
        ..TargetProfile::default()
    }
}

fn execution_profile() -> ExecutionProfile {
    ExecutionProfile::preset("practical").expect("built-in practical execution profile")
}

fn confidence_record(report: &ConfidenceReport) -> StoredConfidence {
    StoredConfidence {
        absolute: report.absolute().label().to_string(),
        relative: report.relative().label().to_string(),
        components: report
            .components()
            .iter()
            .map(|component| StoredConfidenceComponent {
                record: component.record.clone(),
                mechanic: component.mechanic.clone(),
                relevance: component.relevance.label().to_string(),
                confidence: component.confidence.label().to_string(),
                reason: component.reason.clone(),
                cancels_in_relative: component.cancels_in_relative,
            })
            .collect(),
    }
}

fn confidence_for(
    evaluator: &Evaluator<'_>,
    build: &gd_model::build_spec::Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    execution: &ExecutionProfile,
) -> (ConfidenceReport, StoredConfidence) {
    let config = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let rotation = gd_rotation::RotationConfig::for_profile(execution.clone());
    let result: BuildResult = gd_rotation::evaluate_rotation_targets(
        evaluator,
        build,
        main_skill,
        &[*target],
        &config,
        &rotation,
    )
    .into_iter()
    .next()
    .expect("one target produces one rotation result");
    let report = ConfidenceReport::new(gd_evaluator::confidence::build_confidence_components(
        evaluator, build, main_skill, &result,
    ));
    let stored = confidence_record(&report);
    (report, stored)
}

fn style_matches(style: Option<StyleFilter>, no_pets: bool, skeleton: &BuildSkeleton) -> bool {
    if no_pets && skeleton.playstyle == Playstyle::Pet {
        return false;
    }
    if let Some(style) = style {
        let expected = match style {
            StyleFilter::Attacker => Playstyle::Attacker,
            StyleFilter::Caster => Playstyle::Caster,
            StyleFilter::Channel => Playstyle::Channel,
            StyleFilter::Pet => Playstyle::Pet,
        };
        if skeleton.playstyle != expected {
            return false;
        }
    }
    true
}

pub(crate) fn select_cohort(
    all: &[BuildSkeleton],
    style: Option<StyleFilter>,
    no_pets: bool,
    class_pair: Option<[u8; 2]>,
    limit: Option<usize>,
) -> Result<Vec<(String, BuildSkeleton)>> {
    let mut selected = Vec::new();
    for (id, pair, skill, playstyle) in COHORT {
        let Some(skeleton) = all.iter().find(|candidate| {
            candidate.mastery_pair == *pair
                && candidate.main_skill == *skill
                && candidate.playstyle == *playstyle
                && style_matches(style, no_pets, candidate)
                && class_pair.is_none_or(|wanted| wanted == *pair)
        }) else {
            continue;
        };
        selected.push(((*id).to_string(), skeleton.clone()));
    }
    if let Some(limit) = limit {
        selected.truncate(limit);
    }
    if selected.is_empty() {
        bail!("no canonical M30 portfolio skeleton matches the requested filters");
    }
    Ok(selected)
}

fn assumptions(
    model: &LoadedModel,
    options: &PortfolioOptions,
    portfolio: u64,
    source_hash: &str,
    selected_skeletons: usize,
) -> serde_json::Value {
    let data = gd_evaluator::hashes::hash_str(0, source_hash);
    let requested_starts = selected_skeletons as u64 * StartVariant::ALL.len() as u64;
    let local_runs = requested_starts * gd_search::portfolio::LOCAL_SEEDS.len() as u64;
    let (reserved_evals, reserved_allocator) = reservation_totals(
        selected_skeletons,
        StartVariant::ALL.len(),
        gd_search::portfolio::LOCAL_SEEDS.len(),
        options.evals,
        options.allocator_diagnostic,
    );
    serde_json::json!({
        "operation": {
            "format": PORTFOLIO_FORMAT,
            "schema": PORTFOLIO_SCHEMA,
            "code_identity": CODE_IDENTITY,
            "search_identity": SEARCH_IDENTITY,
        },
        "game": {
            "installed_build": model.store.provenance.game_version,
            "data_fingerprint": source_hash,
        },
        "target": {
            "profile": "configured",
            "resists": vec![0.0; gd_model::damage::N_TYPES],
            "da": 3000.0,
            "armor": 4000.0,
            "absorption": 100.0,
            "freeze_eligible": false,
            "pack_size": 1.0,
            "pack_radius": 6.0
        },
        "execution": {"profile": "practical", "identity": "practical/v1"},
        "policy": {
            "kind": "fixed mastery pair + minimum main skill",
            "effective_compiled_policy": "per-start policy_identity",
            "change_limits": {"min_base_changes": 2, "max_base_changes": 4},
        },
        "roll": {"mode": "nominal", "identity": 0},
        "confidence": "unsupported-blocks-trusted-archive; approximate-visible",
        "approximation": "no nominal fallback; full confidence reports are persisted",
        "provenance": {
            "data_fingerprint": source_hash,
            "data_identity": data,
            "evaluator_semantic_identity": gd_evaluator::hashes::semantics_identity_hash(data),
            "game_version": model.store.provenance.fingerprint(),
        },
        "portfolio_seed": portfolio,
        "local_seeds": gd_search::portfolio::LOCAL_SEEDS,
        "evaluator_requests_per_local": options.evals,
        "allocator_diagnostic_ceiling_per_local": options.allocator_diagnostic,
        "wall_seconds_per_local": options.seconds,
        "search": {
            "action_set": "compatible-joint-actions",
            "scheduler": "uniform",
            "restarts": 1,
            "iterations": 128,
        },
        "archive": {
            "schema": "legacy-eight-dimension-v1",
            "epsilons": ArchiveConfig::default().epsilons,
        },
        "reservation": {
            "requested_skeletons": selected_skeletons,
            "variants_per_skeleton": StartVariant::ALL.len(),
            "requested_starts": requested_starts,
            "local_runs": local_runs,
            "evaluator_requests": reserved_evals,
            "allocator_probes": reserved_allocator,
            "redistribution": false,
        },
    })
}

fn start_identity(assumptions: &serde_json::Value, start: &PortfolioStart) -> serde_json::Value {
    serde_json::json!({
        "format": PORTFOLIO_FORMAT,
        "schema": PORTFOLIO_SCHEMA,
        "operation": "start",
        "assumptions": assumptions,
        "skeleton_id": start.provenance.skeleton_id,
        "variant": start.provenance.variant.label(),
        "portfolio_seed": start.provenance.portfolio_seed,
        "start_seed": start.provenance.start_seed,
        "mastery_pair": start.provenance.mastery_pair,
        "main_skill": start.provenance.main_skill,
        "canonical_hash": start.provenance.canonical_hash,
        "policy_identity": start.provenance.policy_identity,
        "changed_slots": start
            .provenance
            .changed_slots
            .iter()
            .map(|slot| slot.name())
            .collect::<Vec<_>>(),
    })
}

fn rejected_start_identity(
    assumptions: &serde_json::Value,
    portfolio: u64,
    skeleton_id: &str,
    variant: StartVariant,
) -> serde_json::Value {
    serde_json::json!({
        "format": PORTFOLIO_FORMAT,
        "schema": PORTFOLIO_SCHEMA,
        "operation": "start",
        "assumptions": assumptions,
        "skeleton_id": skeleton_id,
        "variant": variant.label(),
        "portfolio_seed": portfolio,
        "start_seed": gd_search::portfolio::start_seed(portfolio, skeleton_id, variant),
    })
}

fn local_identity(
    assumptions: &serde_json::Value,
    start: &PortfolioStart,
    budget: UniformLnsBudget,
) -> serde_json::Value {
    serde_json::json!({
        "format": PORTFOLIO_FORMAT,
        "schema": PORTFOLIO_SCHEMA,
        "operation": "local",
        "assumptions": assumptions,
        "skeleton_id": start.provenance.skeleton_id,
        "variant": start.provenance.variant.label(),
        "portfolio_seed": start.provenance.portfolio_seed,
        "start_seed": start.provenance.start_seed,
        "canonical_hash": start.provenance.canonical_hash,
        "policy_identity": start.provenance.policy_identity,
        "local_seed": budget.local_seed,
        "evaluator_requests": budget.evaluator_requests,
        "allocator_diagnostic": budget.allocator_probes,
        "wall_seconds": budget.timeout.as_secs(),
        "scheduler": "uniform-compatible-joint-actions",
        "restarts": budget.restarts,
        "iterations": budget.iterations,
        "archive_schema": "legacy-eight-dimension-v1",
        "archive_epsilons": ArchiveConfig::default().epsilons,
        "code_identity": CODE_IDENTITY,
        "search_identity": SEARCH_IDENTITY,
    })
}

fn gates_json(gates: &gd_search::constraint_kernel::AuthoritativeGates) -> serde_json::Value {
    serde_json::json!({
        "complete": gates.complete,
        "validator": gates.validator,
        "policy": gates.policy,
        "requirements": gates.requirements,
        "constraint_report": gates.constraint_report,
        "set_parity": gates.set_parity,
        "violations": gates.violations,
    })
}

fn rejection_text(reason: &StartRejection) -> String {
    format!("{reason:?}")
}

fn write_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().context("checkpoint parent")?;
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension("tmp");
    let bytes = serde_json::to_vec_pretty(value)?;
    let mut file = File::create(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn result_identity(point: [f32; 8]) -> u64 {
    let mut bytes = String::from("m30/result/v1/");
    for value in point {
        bytes.push_str(&format!("{:08x}", value.to_bits()));
    }
    gd_evaluator::hashes::hash_str(0, &bytes)
}

fn candidate_result(
    result: &gd_evaluator::build::BuildResult,
    score: f32,
) -> StoredCandidateResult {
    StoredCandidateResult {
        score,
        dps: result.dps_total(),
        sheet_dps: result.sheet_dps,
        rate: result.rate,
        clear: result.clear.score,
        resists_ok: result.resists_ok,
    }
}

fn candidate_result_identity(result: &StoredCandidateResult) -> u64 {
    let bytes = serde_json::to_string(result).expect("candidate result is serializable");
    gd_evaluator::hashes::hash_str(0, &format!("m30/candidate-result/v1/{bytes}"))
}

fn candidate_identity(build_hash: u64, result_hash: u64, build: &serde_json::Value) -> u64 {
    let bytes = serde_json::to_string(build).expect("candidate build is serializable");
    gd_evaluator::hashes::hash_str(
        0,
        &format!("m30/candidate/v1/{build_hash}/{result_hash}/{bytes}"),
    )
}

fn reservation_totals(
    selected_skeletons: usize,
    variants: usize,
    local_replicas: usize,
    evaluator_requests: u64,
    allocator_probes: u64,
) -> (u64, u64) {
    let local_runs = selected_skeletons as u64 * variants as u64 * local_replicas as u64;
    (
        local_runs.saturating_mul(evaluator_requests),
        local_runs.saturating_mul(allocator_probes),
    )
}

fn confidence_identity(confidence: &StoredConfidence) -> u64 {
    let encoded = serde_json::to_string(confidence).expect("confidence is serializable");
    gd_evaluator::hashes::hash_str(0, &format!("m30/confidence/v1/{encoded}"))
}

fn entry_identity(
    hash: u64,
    result_hash: u64,
    build: &serde_json::Value,
    confidence: &StoredConfidence,
) -> u64 {
    gd_evaluator::hashes::hash_str(
        0,
        &format!(
            "m30/archive/v2/{hash}/{result_hash}/{}/{build}",
            confidence_identity(confidence)
        ),
    )
}

fn stored_entry(
    entry: &ArchiveEntry,
    target: &TargetProfile,
    evaluator: &Evaluator<'_>,
    main_skill: Option<&str>,
    execution: &ExecutionProfile,
) -> (StoredEntry, bool) {
    let build = gd_search::archive::build_spec_json(&entry.build, target);
    let point = entry.point.values;
    let result_hash = result_identity(point);
    let (report, confidence) =
        confidence_for(evaluator, &entry.build, main_skill, target, execution);
    let trusted = !report.absolute().is_blocking();
    let stored = StoredEntry {
        hash: entry.hash,
        identity: entry_identity(entry.hash, result_hash, &build, &confidence),
        build,
        point,
        result_hash,
        confidence,
    };
    (stored, trusted)
}

fn trusted_stored_entry(
    entry: &ArchiveEntry,
    target: &TargetProfile,
    evaluator: &Evaluator<'_>,
    main_skill: Option<&str>,
    execution: &ExecutionProfile,
) -> Result<StoredEntry> {
    let (stored, trusted) = stored_entry(entry, target, evaluator, main_skill, execution);
    if trusted {
        Ok(stored)
    } else {
        bail!(
            "unsupported confidence reached pooled archive admission for {}",
            entry.hash
        )
    }
}

fn restore_entry(
    stored: &StoredEntry,
    path: &Path,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
) -> Result<ArchiveEntry> {
    validate_stored_entry_hashes(stored, path)?;
    let build = gd_search::archive::build_from_spec_json(&stored.build).ok_or_else(|| {
        RecordError::MalformedRecord(format!("{} archived build {}", path.display(), stored.hash))
    })?;
    let hash = evaluator.build_hash(&build);
    if hash != stored.hash {
        return Err(RecordError::BuildHashMismatch {
            path: path.display().to_string(),
            expected: stored.hash,
            actual: hash,
        }
        .into());
    }
    Ok(ArchiveEntry {
        hash,
        build,
        point: ArchivePoint::new(stored.point),
    })
}

fn validate_stored_entry_hashes(stored: &StoredEntry, path: &Path) -> Result<()> {
    let result_hash = result_identity(stored.point);
    if result_hash != stored.result_hash {
        return Err(RecordError::ResultHashMismatch {
            path: path.display().to_string(),
            expected: stored.result_hash,
            actual: result_hash,
        }
        .into());
    }
    let identity = entry_identity(stored.hash, result_hash, &stored.build, &stored.confidence);
    if identity != stored.identity {
        return Err(RecordError::ArchiveHashMismatch(path.display().to_string()).into());
    }
    Ok(())
}

fn stored_entry_is_trusted(stored: &StoredEntry) -> bool {
    matches!(
        stored.confidence.absolute.as_str(),
        "capture-validated" | "rule-validated" | "modeled" | "approximate"
    )
}

fn validate_stored_confidence(
    stored: &StoredEntry,
    build: &gd_model::build_spec::Build,
    path: &Path,
    evaluator: &Evaluator<'_>,
    main_skill: Option<&str>,
    target: &TargetProfile,
    execution: &ExecutionProfile,
) -> Result<()> {
    let (_, expected) = confidence_for(evaluator, build, main_skill, target, execution);
    if expected != stored.confidence {
        return Err(RecordError::ConfidenceMismatch(path.display().to_string()).into());
    }
    Ok(())
}

fn restore_local_entries(
    record: &LocalRecord,
    path: &Path,
    evaluator: &Evaluator<'_>,
    main_skill: Option<&str>,
    target: &TargetProfile,
    execution: &ExecutionProfile,
) -> Result<Vec<ArchiveEntry>> {
    record
        .archive_entries
        .iter()
        .map(|stored| {
            let entry = restore_entry(stored, path, evaluator)?;
            validate_stored_confidence(
                stored,
                &entry.build,
                path,
                evaluator,
                main_skill,
                target,
                execution,
            )?;
            Ok(stored_entry_is_trusted(stored).then_some(entry))
        })
        .collect::<Result<Vec<_>>>()
        .map(|entries| entries.into_iter().flatten().collect())
}

fn branch_status(status: LocalBranchStatus) -> &'static str {
    match status {
        LocalBranchStatus::LocalCompleted => "LocalCompleted",
        LocalBranchStatus::LocalEvaluatorBudgetExhausted => "LocalEvaluatorBudgetExhausted",
        LocalBranchStatus::LocalWallStopped => "LocalWallStopped",
    }
}

fn classification_name(value: LocalOperationClassification) -> &'static str {
    match value {
        LocalOperationClassification::LocalNoFeasibleStart => "LocalNoFeasibleStart",
        LocalOperationClassification::LocalNoFeasibleArchive => "LocalNoFeasibleArchive",
        LocalOperationClassification::LocalFinalizationConstraintInfeasible => {
            "LocalFinalizationConstraintInfeasible"
        }
    }
}

fn diagnostic_name(value: LocalBranchDiagnostic) -> &'static str {
    match value {
        LocalBranchDiagnostic::LocalAllocatorDiagnosticCeilingObserved => {
            "LocalAllocatorDiagnosticCeilingObserved"
        }
    }
}

fn write_start_record(
    root: &Path,
    assumptions: &serde_json::Value,
    start: &PortfolioStart,
) -> Result<()> {
    let id = format!(
        "{}-{}",
        start.provenance.skeleton_id,
        start.provenance.variant.label()
    );
    let record = StartRecord {
        format: PORTFOLIO_FORMAT.to_string(),
        identity: start_identity(assumptions, start),
        skeleton_id: start.provenance.skeleton_id.clone(),
        variant: start.provenance.variant.label().to_string(),
        status: "StartAccepted".to_string(),
        canonical_hash: Some(start.provenance.canonical_hash),
        build: Some(gd_search::archive::build_spec_json(&start.build, &target())),
        policy_identity: Some(start.provenance.policy_identity),
        gates: Some(gates_json(&start.provenance.gates)),
        rejection: None,
    };
    write_atomic(&root.join("starts").join(format!("{id}.json")), &record)
}

fn write_rejected_start(
    root: &Path,
    assumptions: &serde_json::Value,
    portfolio: u64,
    skeleton_id: &str,
    variant: StartVariant,
    reason: &StartRejection,
) -> Result<()> {
    let id = format!("{skeleton_id}-{}", variant.label());
    let record = StartRecord {
        format: PORTFOLIO_FORMAT.to_string(),
        identity: rejected_start_identity(assumptions, portfolio, skeleton_id, variant),
        skeleton_id: skeleton_id.to_string(),
        variant: variant.label().to_string(),
        status: "StartRejected".to_string(),
        canonical_hash: None,
        build: None,
        policy_identity: None,
        gates: None,
        rejection: Some(rejection_text(reason)),
    };
    write_atomic(&root.join("starts").join(format!("{id}.json")), &record)
}

fn start_path(root: &Path, skeleton_id: &str, variant: StartVariant) -> PathBuf {
    root.join("starts")
        .join(format!("{skeleton_id}-{}.json", variant.label()))
}

fn local_path(root: &Path, skeleton_id: &str, variant: StartVariant, seed: u64) -> PathBuf {
    root.join("locals")
        .join(format!("{skeleton_id}-{}-{seed}.json", variant.label()))
}

fn verify_start_record(
    record: &StartRecord,
    path: &Path,
    start: &PortfolioStart,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
) -> Result<()> {
    if record.status != "StartAccepted" {
        return Err(RecordError::MalformedRecord(path.display().to_string()).into());
    }
    let build_value = record
        .build
        .as_ref()
        .ok_or_else(|| RecordError::MalformedRecord(path.display().to_string()))?;
    let build = gd_search::archive::build_from_spec_json(build_value)
        .ok_or_else(|| RecordError::MalformedRecord(path.display().to_string()))?;
    let actual = evaluator.build_hash(&build);
    let expected = record
        .canonical_hash
        .ok_or_else(|| RecordError::MalformedRecord(path.display().to_string()))?;
    if actual != expected || actual != start.provenance.canonical_hash {
        return Err(RecordError::BuildHashMismatch {
            path: path.display().to_string(),
            expected: start.provenance.canonical_hash,
            actual,
        }
        .into());
    }
    if record.policy_identity != Some(start.provenance.policy_identity)
        || record.gates.as_ref() != Some(&gates_json(&start.provenance.gates))
    {
        return Err(RecordError::CheckpointIdentityMismatch(path.display().to_string()).into());
    }
    Ok(())
}

fn load_start(path: &Path, expected: &serde_json::Value) -> Result<Option<StartRecord>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let record: StartRecord = serde_json::from_str(&raw)
        .map_err(|_| RecordError::MalformedRecord(path.display().to_string()))?;
    if record.format != PORTFOLIO_FORMAT || record.identity != *expected {
        return Err(RecordError::CheckpointIdentityMismatch(path.display().to_string()).into());
    }
    match record.status.as_str() {
        "StartAccepted" if record.canonical_hash.is_some() && record.build.is_some() => {}
        "StartRejected" if record.rejection.is_some() => {}
        _ => return Err(RecordError::MalformedRecord(path.display().to_string()).into()),
    }
    Ok(Some(record))
}

fn load_local(path: &Path, expected: &serde_json::Value) -> Result<Option<LocalRecord>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let record: LocalRecord = serde_json::from_str(&raw)
        .map_err(|_| RecordError::MalformedRecord(path.display().to_string()))?;
    if record.format != PORTFOLIO_FORMAT || record.identity != *expected {
        return Err(RecordError::CheckpointIdentityMismatch(path.display().to_string()).into());
    }
    if record.status == "LocalFailed" {
        return Ok(None);
    }
    if !matches!(
        record.status.as_str(),
        "LocalCompleted" | "LocalEvaluatorBudgetExhausted" | "LocalWallStopped"
    ) {
        return Err(RecordError::MalformedRecord(path.display().to_string()).into());
    }
    Ok(Some(record))
}

fn validate_candidates(
    record: &LocalRecord,
    path: &Path,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
) -> Result<()> {
    for candidate in &record.candidates {
        let build = gd_search::archive::build_from_spec_json(&candidate.build)
            .ok_or_else(|| RecordError::MalformedRecord(path.display().to_string()))?;
        validate_candidate_hashes(candidate, path, evaluator.build_hash(&build))?;
    }
    Ok(())
}

fn validate_candidate_hashes(
    candidate: &StoredCandidate,
    path: &Path,
    build_hash: u64,
) -> Result<()> {
    if build_hash != candidate.hash {
        return Err(RecordError::BuildHashMismatch {
            path: path.display().to_string(),
            expected: candidate.hash,
            actual: build_hash,
        }
        .into());
    }
    let actual_result = candidate_result_identity(&candidate.result);
    if actual_result != candidate.result_hash {
        return Err(RecordError::ResultHashMismatch {
            path: path.display().to_string(),
            expected: candidate.result_hash,
            actual: actual_result,
        }
        .into());
    }
    let actual_candidate = candidate_identity(build_hash, actual_result, &candidate.build);
    if actual_candidate != candidate.candidate_hash {
        return Err(RecordError::CandidateHashMismatch {
            path: path.display().to_string(),
            expected: candidate.candidate_hash,
            actual: actual_candidate,
        }
        .into());
    }
    Ok(())
}

fn local_record(
    branch: BranchResult,
    identity: serde_json::Value,
    target: &TargetProfile,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
    execution: &ExecutionProfile,
) -> LocalRecord {
    let main_skill = Some(branch.provenance.start.main_skill.as_str());
    let (entries, confidence_rejections): (Vec<_>, Vec<_>) = branch
        .outcome
        .archive
        .iter()
        .map(|entry| {
            let (stored, trusted) = stored_entry(entry, target, evaluator, main_skill, execution);
            if trusted {
                (stored, None)
            } else {
                let absolute = stored.confidence.absolute.clone();
                let reasons = stored
                    .confidence
                    .components
                    .iter()
                    .filter(|component| component.confidence == "unsupported")
                    .map(|component| format!("{}: {}", component.mechanic, component.reason))
                    .collect::<Vec<_>>()
                    .join("; ");
                (
                    stored,
                    Some(format!(
                        "{}: unsupported confidence ({absolute}): {reasons}",
                        entry.hash,
                    )),
                )
            }
        })
        .fold(
            (Vec::new(), Vec::new()),
            |(mut entries, mut rejected), (entry, reason)| {
                if let Some(reason) = reason {
                    rejected.push(reason);
                } else {
                    entries.push(entry);
                }
                (entries, rejected)
            },
        );
    LocalRecord {
        format: PORTFOLIO_FORMAT.to_string(),
        identity,
        skeleton_id: branch.provenance.start.skeleton_id.clone(),
        variant: branch.provenance.start.variant.label().to_string(),
        local_seed: branch.provenance.local_seed,
        status: branch_status(branch.status).to_string(),
        classifications: branch
            .classifications
            .iter()
            .map(|v| classification_name(*v).to_string())
            .collect(),
        confidence_rejections,
        diagnostics: branch
            .diagnostics
            .iter()
            .map(|v| diagnostic_name(*v).to_string())
            .collect(),
        evals: branch.outcome.evals,
        elapsed_ms: branch.outcome.elapsed.as_millis(),
        first_feasible_ms: branch.outcome.first_feasible.map(|v| v.as_millis()),
        work: branch.outcome.work,
        cache_hits: branch.outcome.cache_hits,
        archive_entries: entries,
        candidates: branch
            .outcome
            .builds
            .iter()
            .map(|(score, build, result)| {
                let build_json = gd_search::archive::build_spec_json(build, target);
                let result = candidate_result(result, *score);
                let result_hash = candidate_result_identity(&result);
                let hash = evaluator.build_hash(build);
                StoredCandidate {
                    hash,
                    candidate_hash: candidate_identity(hash, result_hash, &build_json),
                    build: build_json,
                    result_hash,
                    result,
                }
            })
            .collect(),
        error: None,
    }
}

fn local_summary(record: &LocalRecord) -> LocalRecordSummary {
    LocalRecordSummary {
        skeleton_id: record.skeleton_id.clone(),
        variant: record.variant.clone(),
        local_seed: record.local_seed,
        status: record.status.clone(),
        classifications: record.classifications.clone(),
        diagnostics: record.diagnostics.clone(),
        confidence_rejections: record.confidence_rejections.clone(),
        evals: record.evals,
    }
}

pub(crate) fn run(config: &DiscoverConfig, model: &LoadedModel) -> Result<()> {
    let options = PortfolioOptions {
        out_dir: config.out_dir.clone(),
        style: config.style,
        no_pets: config.no_pets,
        class_pair: config.class_pair,
        evals: config.evals,
        allocator_diagnostic: config.allocator_diagnostic,
        seconds: config.seconds,
        portfolio_limit: config.portfolio_limit,
    };
    if options.evals < 2 || options.seconds == 0 {
        bail!("invalid portfolio budget or local seed configuration");
    }
    let all = gd_model::skeleton::generate_skeletons(&model.trees, &model.vocab);
    let selected = select_cohort(
        &all,
        options.style,
        options.no_pets,
        options.class_pair,
        options.portfolio_limit,
    )?;
    println!(
        "discover portfolio filters ({}) selected {} canonical skeletons from {} generated skeletons",
        crate::discover::describe(config),
        selected.len(),
        all.len()
    );
    let source_hash = model.store.provenance.fingerprint();
    let declarations = selected
        .iter()
        .map(|(id, _)| (id.clone(), StartVariant::ALL.to_vec()))
        .collect::<Vec<_>>();
    let portfolio = portfolio_seed(&source_hash, &declarations);
    let assumptions = assumptions(model, &options, portfolio, &source_hash, selected.len());
    let root = options.out_dir.join("portfolio");
    fs::create_dir_all(&root)?;
    write_atomic(&root.join("assumptions.json"), &assumptions)?;

    let runtime = EvaluationRuntime::new(evaluator_for(model)?);
    let constraints = BuildConstraints::default();
    let devotion_rules = DevotionRules::new(
        &model.devotions.constellations,
        &model.devotions.affinity,
        &model.devotions.names,
    );
    let validator = BuildValidator::new(&model.trees, &model.items, devotion_rules);
    let mut materializations = Vec::new();
    let start_target = target();
    for (skeleton_id, skeleton) in &selected {
        let materialization = materialize_starts(
            skeleton_id,
            skeleton,
            portfolio,
            runtime.evaluator(),
            &model.devotions,
            &constraints,
            &validator,
            SolveLimits::default(),
        );
        for outcome in &materialization.outcomes {
            match outcome {
                StartOutcome::Accepted(start) => {
                    let path = start_path(&root, skeleton_id, start.provenance.variant);
                    let expected = start_identity(&assumptions, start);
                    if let Some(record) = load_start(&path, &expected)? {
                        verify_start_record(&record, &path, start, runtime.evaluator())?;
                    } else {
                        write_start_record(&root, &assumptions, start)?;
                    }
                }
                StartOutcome::Rejected { variant, reason } => {
                    let path = start_path(&root, skeleton_id, *variant);
                    let expected =
                        rejected_start_identity(&assumptions, portfolio, skeleton_id, *variant);
                    if load_start(&path, &expected)?.is_none() {
                        write_rejected_start(
                            &root,
                            &assumptions,
                            portfolio,
                            skeleton_id,
                            *variant,
                            reason,
                        )?;
                    }
                }
            }
        }
        materializations.push(materialization);
    }
    let starts = deduplicate_materialized_starts(&materializations);
    let mut local_summaries = Vec::new();
    let mut start_summaries = Vec::new();
    for materialization in &materializations {
        for outcome in &materialization.outcomes {
            match outcome {
                StartOutcome::Accepted(start) => start_summaries.push(StartRecordSummary {
                    skeleton_id: start.provenance.skeleton_id.clone(),
                    variant: start.provenance.variant.label().to_string(),
                    status: "StartAccepted".to_string(),
                    canonical_hash: Some(start.provenance.canonical_hash),
                }),
                StartOutcome::Rejected { variant, .. } => {
                    start_summaries.push(StartRecordSummary {
                        skeleton_id: materialization.skeleton_id.clone(),
                        variant: variant.label().to_string(),
                        status: "StartRejected".to_string(),
                        canonical_hash: None,
                    })
                }
            }
        }
    }
    let target = start_target;
    let execution = execution_profile();
    let mut replay_branches = Vec::new();
    for &start in starts.starts.iter() {
        for &local_seed in &gd_search::portfolio::LOCAL_SEEDS {
            let budget = UniformLnsBudget {
                evaluator_requests: options.evals,
                allocator_probes: options.allocator_diagnostic,
                iterations: 128,
                restarts: 1,
                timeout: Duration::from_secs(options.seconds),
                local_seed,
            };
            let local_identity = local_identity(&assumptions, start, budget);
            let path = local_path(
                &root,
                &start.provenance.skeleton_id,
                start.provenance.variant,
                local_seed,
            );
            if let Some(record) = load_local(&path, &local_identity)? {
                validate_candidates(&record, &path, runtime.evaluator())?;
                let entries = restore_local_entries(
                    &record,
                    &path,
                    runtime.evaluator(),
                    Some(start.provenance.main_skill.as_str()),
                    &target,
                    &execution,
                )?;
                replay_branches.push(ArchivedBranch {
                    provenance: BranchProvenance {
                        start: start.provenance.clone(),
                        local_seed,
                    },
                    entries,
                });
                local_summaries.push(local_summary(&record));
                continue;
            }
            let rotation = gd_rotation::RotationConfig::for_profile(execution.clone());
            let base = search_config_for_skeleton(
                model,
                start.build.classes,
                start.build.main_skill.as_deref().unwrap_or(""),
                start.policy.clone(),
                options.evals,
                local_seed,
                Some(Duration::from_secs(options.seconds)),
                rotation,
            );
            match run_uniform_lns_branch(
                runtime.fork_evaluator(),
                &model.items,
                base,
                start,
                budget,
            ) {
                BranchOutcome::LocalCompleted(branch)
                | BranchOutcome::LocalEvaluatorBudgetExhausted(branch)
                | BranchOutcome::LocalWallStopped(branch) => {
                    let record = local_record(
                        branch,
                        local_identity,
                        &target,
                        runtime.evaluator(),
                        &execution,
                    );
                    let entries = restore_local_entries(
                        &record,
                        &path,
                        runtime.evaluator(),
                        Some(start.provenance.main_skill.as_str()),
                        &target,
                        &execution,
                    )?;
                    write_atomic(&path, &record)?;
                    replay_branches.push(ArchivedBranch {
                        provenance: BranchProvenance {
                            start: start.provenance.clone(),
                            local_seed,
                        },
                        entries,
                    });
                    local_summaries.push(local_summary(&record));
                }
                BranchOutcome::LocalFailed {
                    provenance,
                    error,
                    budget,
                } => {
                    let record = LocalRecord {
                        format: PORTFOLIO_FORMAT.to_string(),
                        identity: local_identity,
                        skeleton_id: provenance.start.skeleton_id,
                        variant: provenance.start.variant.label().to_string(),
                        local_seed,
                        status: "LocalFailed".to_string(),
                        classifications: Vec::new(),
                        diagnostics: Vec::new(),
                        confidence_rejections: Vec::new(),
                        evals: 0,
                        elapsed_ms: 0,
                        first_feasible_ms: None,
                        work: Default::default(),
                        cache_hits: 0,
                        archive_entries: Vec::new(),
                        candidates: Vec::new(),
                        error: Some(format!("{error:?}; budget={budget:?}")),
                    };
                    write_atomic(&path, &record)?;
                    local_summaries.push(local_summary(&record));
                }
            }
        }
    }

    let pooled = replay_ordered_archived_branches(ArchiveConfig::default(), &replay_branches)
        .map_err(|e| RecordError::ArchiveReplayMismatch(format!("{e:?}")))?;
    let archive = pooled.archive;
    let replay = pooled.stats;
    let stored_entries = pooled
        .entries
        .iter()
        .map(|entry| {
            trusted_stored_entry(
                entry,
                &target,
                runtime.evaluator(),
                entry.build.main_skill.as_deref(),
                &execution,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    if archive
        .entries()
        .iter()
        .any(|entry| entry.hash != runtime.evaluator().build_hash(&entry.build))
    {
        return Err(RecordError::ArchiveHashMismatch(root.display().to_string()).into());
    }
    let archive_identity = serde_json::json!({
        "format": PORTFOLIO_FORMAT,
        "schema": PORTFOLIO_SCHEMA,
        "assumptions": assumptions,
        "portfolio_seed": portfolio,
    });
    let archive_entries = archive
        .entries()
        .iter()
        .map(|entry| {
            trusted_stored_entry(
                entry,
                &target,
                runtime.evaluator(),
                entry.build.main_skill.as_deref(),
                &execution,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let pooled_entries = stored_entries.clone();
    let provenance = pooled
        .provenance
        .iter()
        .map(|row| StoredArchiveProvenance {
            skeleton_id: row.branch.start.skeleton_id.clone(),
            variant: row.branch.start.variant.label().to_string(),
            local_seed: row.branch.local_seed,
            emission_index: row.emission_index,
            canonical_hash: row.canonical_hash,
        })
        .collect::<Vec<_>>();
    let archive_record = ArchiveRecord {
        format: PORTFOLIO_FORMAT.to_string(),
        schema: PORTFOLIO_SCHEMA,
        identity: archive_identity.clone(),
        replay,
        pool: pooled_entries,
        provenance,
        entries: archive_entries,
    };
    let archive_path = root.join("archive.json");
    write_atomic(&archive_path, &archive_record)?;
    let readback: ArchiveRecord = serde_json::from_str(
        &fs::read_to_string(&archive_path)
            .map_err(|_| RecordError::MalformedRecord(archive_path.display().to_string()))?,
    )
    .map_err(|_| RecordError::MalformedRecord(archive_path.display().to_string()))?;
    if readback.format != PORTFOLIO_FORMAT
        || readback.schema != PORTFOLIO_SCHEMA
        || readback.identity != archive_identity
    {
        return Err(
            RecordError::CheckpointIdentityMismatch(archive_path.display().to_string()).into(),
        );
    }
    if readback.provenance.len() != readback.pool.len()
        || readback
            .provenance
            .iter()
            .zip(&readback.pool)
            .any(|(provenance, entry)| provenance.canonical_hash != entry.hash)
    {
        return Err(RecordError::ArchiveHashMismatch(archive_path.display().to_string()).into());
    }
    let mut readback_branches = Vec::<ArchivedBranch>::new();
    for (stored, provenance) in readback.pool.iter().zip(&readback.provenance) {
        let Some(&start) = starts.starts.iter().find(|candidate| {
            candidate.provenance.skeleton_id == provenance.skeleton_id
                && candidate.provenance.variant.label() == provenance.variant
        }) else {
            return Err(RecordError::CheckpointIdentityMismatch(
                archive_path.display().to_string(),
            )
            .into());
        };
        let entry = restore_entry(stored, &archive_path, runtime.evaluator())?;
        validate_stored_confidence(
            stored,
            &entry.build,
            &archive_path,
            runtime.evaluator(),
            Some(start.provenance.main_skill.as_str()),
            &target,
            &execution,
        )?;
        let branch_index = readback_branches.iter().position(|branch| {
            branch.provenance.start.skeleton_id == provenance.skeleton_id
                && branch.provenance.start.variant.label() == provenance.variant
                && branch.provenance.local_seed == provenance.local_seed
        });
        let branch = if let Some(index) = branch_index {
            &mut readback_branches[index]
        } else {
            readback_branches.push(ArchivedBranch {
                provenance: BranchProvenance {
                    start: start.provenance.clone(),
                    local_seed: provenance.local_seed,
                },
                entries: Vec::new(),
            });
            readback_branches.last_mut().unwrap()
        };
        if provenance.emission_index != branch.entries.len() {
            return Err(
                RecordError::ArchiveHashMismatch(archive_path.display().to_string()).into(),
            );
        }
        branch.entries.push(entry);
    }
    let replayed = replay_ordered_archived_branches(ArchiveConfig::default(), &readback_branches)
        .map_err(|e| RecordError::ArchiveReplayMismatch(format!("{e:?}")))?;
    let replayed_hashes = replayed
        .archive
        .entries()
        .iter()
        .map(|entry| entry.hash)
        .collect::<Vec<_>>();
    let serialized_final_hashes = readback
        .entries
        .iter()
        .map(|stored| {
            let entry = restore_entry(stored, &archive_path, runtime.evaluator())?;
            validate_stored_confidence(
                stored,
                &entry.build,
                &archive_path,
                runtime.evaluator(),
                entry.build.main_skill.as_deref(),
                &target,
                &execution,
            )?;
            Ok(entry.hash)
        })
        .collect::<Result<Vec<_>>>()?;
    if replayed.stats != readback.replay || replayed_hashes != serialized_final_hashes {
        return Err(RecordError::ArchiveReplayMismatch(archive_path.display().to_string()).into());
    }
    let manifest = PortfolioManifest {
        format: PORTFOLIO_FORMAT.to_string(),
        schema: PORTFOLIO_SCHEMA,
        identity: archive_identity,
        assumptions: assumptions.clone(),
        starts: start_summaries,
        locals: local_summaries,
        archive: ArchiveSummary {
            entries: archive.entries().iter().map(|entry| entry.hash).collect(),
            replay,
        },
    };
    write_atomic(&root.join("manifest.json"), &manifest)?;
    write_report(&root.join("discover.md"), &manifest, &starts.duplicates)?;
    println!(
        "discover portfolio: {} starts, {} local runs, {} archive entries",
        manifest
            .starts
            .iter()
            .filter(|s| s.status == "StartAccepted")
            .count(),
        manifest.locals.len(),
        manifest.archive.entries.len()
    );
    println!(
        "assumptions: target=configured(da=3000,armor=4000,absorption=100) execution=practical policy=fixed-mastery-pair+minimum-main-skill roll=nominal confidence=unsupported-blocks-trusted-archive approximation=no-nominal-fallback data={} evaluator={}",
        source_hash, assumptions["provenance"]["evaluator_semantic_identity"]
    );
    println!(
        "reservation: {} evaluator requests, {} allocator probes; redistribution=false",
        assumptions["reservation"]["evaluator_requests"],
        assumptions["reservation"]["allocator_probes"]
    );
    Ok(())
}

fn write_report(
    path: &Path,
    manifest: &PortfolioManifest,
    duplicates: &[gd_search::portfolio::CrossSkeletonDuplicate],
) -> Result<()> {
    let mut text = String::new();
    text.push_str("# Discover portfolio\n\n");
    text.push_str("## Assumptions\n\n```json\n");
    text.push_str(&serde_json::to_string_pretty(&manifest.assumptions)?);
    text.push_str(
        "\n```\n\n## Starts\n\n| skeleton | variant | status | hash |\n|---|---|---|---|\n",
    );
    for start in &manifest.starts {
        text.push_str(&format!(
            "| {} | {} | {} | {:?} |\n",
            start.skeleton_id, start.variant, start.status, start.canonical_hash
        ));
    }
    text.push_str("\n## Local runs\n\n| skeleton | variant | seed | status | classifications | diagnostics | confidence rejections | evals |\n|---|---|---:|---|---|---|---|---:|\n");
    for local in &manifest.locals {
        text.push_str(&format!(
            "| {} | {} | {} | {} | {:?} | {:?} | {:?} | {} |\n",
            local.skeleton_id,
            local.variant,
            local.local_seed,
            local.status,
            local.classifications,
            local.diagnostics,
            local.confidence_rejections,
            local.evals
        ));
    }
    text.push_str(&format!(
        "\nArchive entries: {}\nReplay: {:?}\nDuplicate starts: {}\n",
        manifest.archive.entries.len(),
        manifest.archive.replay,
        duplicates.len()
    ));
    fs::write(path, text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "gdmm-m30-{name}-{}-{}.json",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ))
    }

    #[test]
    fn cohort_selects_the_current_arcane_missile_record() {
        let skeleton = BuildSkeleton {
            mastery_pair: [5, 7],
            main_skill: "records/skills/playerclass05/arcanemissile.dbr".to_string(),
            skill_name: "Arcane Missile".to_string(),
            playstyle: Playstyle::Caster,
            weapon_requirement: gd_model::skeleton::WeaponRequirement::Unknown,
            notes: None,
        };
        let selected = select_cohort(
            &[skeleton],
            Some(StyleFilter::Caster),
            false,
            Some([5, 7]),
            None,
        )
        .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, "caster-arcanemissile");
        assert_eq!(
            selected[0].1.main_skill,
            "records/skills/playerclass05/arcanemissile.dbr"
        );
    }

    fn empty_local(identity: serde_json::Value, status: &str) -> LocalRecord {
        LocalRecord {
            format: PORTFOLIO_FORMAT.to_string(),
            identity,
            skeleton_id: "fixture".to_string(),
            variant: "S0".to_string(),
            local_seed: 17,
            status: status.to_string(),
            classifications: Vec::new(),
            diagnostics: Vec::new(),
            confidence_rejections: Vec::new(),
            evals: 0,
            elapsed_ms: 0,
            first_feasible_ms: None,
            work: Default::default(),
            cache_hits: 0,
            archive_entries: Vec::new(),
            candidates: Vec::new(),
            error: None,
        }
    }

    #[test]
    fn local_checkpoint_reuse_requires_exact_identity() {
        let path = checkpoint_path("identity");
        let identity = serde_json::json!({"seed": 17, "schema": PORTFOLIO_SCHEMA});
        write_atomic(&path, &empty_local(identity.clone(), "LocalCompleted")).unwrap();
        assert!(load_local(&path, &identity).unwrap().is_some());
        let mismatch = load_local(&path, &serde_json::json!({"seed": 41})).unwrap_err();
        assert!(mismatch.to_string().contains("CheckpointIdentityMismatch"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn evaluator_semantics_change_rejects_v11_local_checkpoint() {
        let path = checkpoint_path("v11-semantics");
        let v11 = gd_evaluator::hashes::combine(
            gd_evaluator::hashes::hash_str(
                0x51E7_3A44_7E2C_1D39,
                "gd-evaluator-semantics-2026-09-09-v11",
            ),
            0,
        );
        let v12 = gd_evaluator::hashes::semantics_identity_hash(0);
        assert_ne!(v11, v12, "v12 must not reuse v11 evaluator identities");
        let identity = |semantic| {
            serde_json::json!({
                "assumptions": {
                    "provenance": {"evaluator_semantic_identity": semantic}
                }
            })
        };
        write_atomic(&path, &empty_local(identity(v11), "LocalCompleted")).unwrap();
        let error = load_local(&path, &identity(v12)).unwrap_err();
        assert!(error.to_string().contains("CheckpointIdentityMismatch"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn incomplete_local_checkpoint_is_not_reused() {
        let path = checkpoint_path("incomplete");
        let identity = serde_json::json!({"seed": 17});
        write_atomic(&path, &empty_local(identity.clone(), "LocalFailed")).unwrap();
        assert!(load_local(&path, &identity).unwrap().is_none());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn malformed_local_checkpoint_fails_closed() {
        let path = checkpoint_path("malformed");
        fs::write(&path, "not-json").unwrap();
        let error = load_local(&path, &serde_json::json!({})).unwrap_err();
        assert!(error.to_string().contains("MalformedRecord"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn archive_replay_keeps_authoritative_duplicate_accounting() {
        let entry = ArchiveEntry {
            hash: 7,
            build: gd_model::build_spec::Build::default(),
            point: ArchivePoint::new([1.0; 8]),
        };
        let mut archive = gd_search::archive::Archive::new(ArchiveConfig::default());
        let stats = archive.replay_diagnosed([entry.clone(), entry]).unwrap();
        assert_eq!(stats.inserted, 1);
        assert_eq!(stats.duplicate_hash, 1);
        assert_eq!(archive.entries().len(), 1);
    }

    #[test]
    fn result_identity_changes_when_a_result_changes() {
        let first = result_identity([1.0; 8]);
        let second = result_identity([1.0, 2.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        assert_ne!(first, second);
    }

    #[test]
    fn candidate_result_identity_detects_semantic_tampering() {
        let result = StoredCandidateResult {
            score: 10.0,
            dps: 10.0,
            sheet_dps: 9.0,
            rate: 1.0,
            clear: 0.0,
            resists_ok: true,
        };
        let identity = candidate_result_identity(&result);
        let mut changed = result;
        changed.dps = 11.0;
        assert_ne!(identity, candidate_result_identity(&changed));
    }

    #[test]
    fn candidate_identity_detects_build_or_result_tampering() {
        let build = serde_json::json!({"skill": "fixture"});
        let identity = candidate_identity(17, 41, &build);
        assert_ne!(identity, candidate_identity(18, 41, &build));
        assert_ne!(identity, candidate_identity(17, 42, &build));
        assert_ne!(
            identity,
            candidate_identity(17, 41, &serde_json::json!({"skill": "other"}))
        );
    }

    fn candidate_fixture() -> StoredCandidate {
        let build = gd_model::build_spec::Build {
            level: 37,
            ..Default::default()
        };
        let hash = gd_evaluator::hashes::full_hash(&build);
        let build = gd_search::archive::build_spec_json(&build, &target());
        let result = StoredCandidateResult {
            score: 10.0,
            dps: 10.0,
            sheet_dps: 9.0,
            rate: 1.0,
            clear: 0.0,
            resists_ok: true,
        };
        let result_hash = candidate_result_identity(&result);
        StoredCandidate {
            hash,
            candidate_hash: candidate_identity(hash, result_hash, &build),
            build,
            result,
            result_hash,
        }
    }

    #[test]
    fn persisted_candidate_hashes_fail_closed_by_type() {
        let path = Path::new("candidate.json");
        let candidate = candidate_fixture();
        assert!(validate_candidate_hashes(&candidate, path, candidate.hash).is_ok());

        let mut build = candidate.clone();
        build.hash = 18;
        assert!(matches!(
            validate_candidate_hashes(&build, path, candidate.hash)
                .unwrap_err()
                .downcast_ref(),
            Some(RecordError::BuildHashMismatch { .. })
        ));

        let mut result = candidate.clone();
        result.result.dps += 1.0;
        assert!(matches!(
            validate_candidate_hashes(&result, path, candidate.hash)
                .unwrap_err()
                .downcast_ref(),
            Some(RecordError::ResultHashMismatch { .. })
        ));

        let mut composite = candidate.clone();
        composite.candidate_hash ^= 1;
        assert!(matches!(
            validate_candidate_hashes(&composite, path, candidate.hash)
                .unwrap_err()
                .downcast_ref(),
            Some(RecordError::CandidateHashMismatch { .. })
        ));
    }

    #[test]
    fn persisted_archive_hashes_fail_closed_by_type() {
        let path = Path::new("archive.json");
        let build =
            gd_search::archive::build_spec_json(&gd_model::build_spec::Build::default(), &target());
        let confidence = StoredConfidence {
            absolute: "modeled".to_string(),
            relative: "modeled".to_string(),
            components: Vec::new(),
        };
        let entry = StoredEntry {
            hash: 17,
            identity: entry_identity(17, result_identity([1.0; 8]), &build, &confidence),
            build,
            point: [1.0; 8],
            result_hash: result_identity([1.0; 8]),
            confidence,
        };
        assert!(validate_stored_entry_hashes(&entry, path).is_ok());

        let mut result = entry.clone();
        result.result_hash ^= 1;
        assert!(matches!(
            validate_stored_entry_hashes(&result, path)
                .unwrap_err()
                .downcast_ref(),
            Some(RecordError::ResultHashMismatch { .. })
        ));

        let mut archive = entry;
        archive.identity ^= 1;
        assert!(matches!(
            validate_stored_entry_hashes(&archive, path)
                .unwrap_err()
                .downcast_ref(),
            Some(RecordError::ArchiveHashMismatch(_))
        ));
    }

    #[test]
    fn restored_entry_rejects_recomputed_identity_with_changed_confidence() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let store = gd_model::store::Store {
            records: std::collections::HashMap::new(),
            tags: std::collections::HashMap::new(),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let skill = gd_model::skills::parse_skill(
            &gd_data::record::Record {
                path: "records/skills/test/main.dbr".to_string(),
                type_name: "Skill_AttackSpell".to_string(),
                fields: Vec::new(),
            },
            &store,
            &mut vocab,
        );
        let model = LoadedModel {
            store,
            vocab,
            trees: vec![
                gd_model::skills::ClassTree {
                    id: 0,
                    name: "Tiny One".to_string(),
                    mastery: skill.clone(),
                    skills: vec![skill.clone()],
                },
                gd_model::skills::ClassTree {
                    id: 1,
                    name: "Tiny Two".to_string(),
                    mastery: skill,
                    skills: Vec::new(),
                },
            ],
            items: gd_model::items::ItemDb::default(),
            devotions: gd_model::devotions::DevotionDb {
                constellations: std::collections::HashMap::new(),
                names: std::collections::HashMap::new(),
                star_stats: std::collections::HashMap::new(),
                affinity: std::collections::HashMap::new(),
                procs: std::collections::HashMap::new(),
            },
        };
        let evaluator = evaluator_for(&model).unwrap();
        let build = gd_model::build_spec::Build::default();
        let point = [0.0; 8];
        let target = target();
        let execution = execution_profile();
        let (_, confidence) = confidence_for(&evaluator, &build, None, &target, &execution);
        let build_json = gd_search::archive::build_spec_json(&build, &target);
        let hash = evaluator.build_hash(&build);
        let result_hash = result_identity(point);
        let mut stored = StoredEntry {
            hash,
            build: build_json.clone(),
            point,
            result_hash,
            identity: entry_identity(hash, result_hash, &build_json, &confidence),
            confidence: confidence.clone(),
        };
        let path = Path::new("archive.json");

        let restored = restore_entry(&stored, path, &evaluator).unwrap();
        assert_eq!(restored.hash, hash);
        validate_stored_confidence(
            &stored,
            &restored.build,
            path,
            &evaluator,
            None,
            &target,
            &execution,
        )
        .unwrap();

        stored.confidence.absolute = "modeled".to_string();
        stored.identity = entry_identity(hash, result_hash, &build_json, &stored.confidence);
        restore_entry(&stored, path, &evaluator).unwrap();
        let error = validate_stored_confidence(
            &stored, &build, path, &evaluator, None, &target, &execution,
        )
        .unwrap_err();
        assert!(error.to_string().contains("ConfidenceMismatch"));
    }

    #[test]
    fn unsupported_confidence_is_not_trusted_for_archive_admission() {
        let mut entry = StoredConfidence {
            absolute: "modeled".to_string(),
            relative: "modeled".to_string(),
            components: Vec::new(),
        };
        assert!(stored_entry_is_trusted(&StoredEntry {
            hash: 1,
            build: serde_json::Value::Null,
            point: [0.0; 8],
            result_hash: 0,
            confidence: entry.clone(),
            identity: 0,
        }));
        entry.absolute = "unsupported".to_string();
        assert!(!stored_entry_is_trusted(&StoredEntry {
            hash: 1,
            build: serde_json::Value::Null,
            point: [0.0; 8],
            result_hash: 0,
            confidence: entry,
            identity: 0,
        }));
    }

    #[test]
    fn serialized_archive_provenance_round_trips_structurally() {
        let provenance = StoredArchiveProvenance {
            skeleton_id: "fixture".to_string(),
            variant: "S1".to_string(),
            local_seed: 41,
            emission_index: 3,
            canonical_hash: 17,
        };
        let encoded = serde_json::to_string(&provenance).unwrap();
        assert_eq!(
            serde_json::from_str::<StoredArchiveProvenance>(&encoded).unwrap(),
            provenance
        );
    }

    #[test]
    fn exact_checkpoint_reuse_preserves_semantic_hashes_without_runner_work() {
        let path = checkpoint_path("reuse");
        let identity = serde_json::json!({"schema": PORTFOLIO_SCHEMA, "seed": 17});
        let mut fresh = empty_local(identity.clone(), "LocalCompleted");
        let candidate = candidate_fixture();
        fresh.candidates = vec![candidate.clone()];
        let mut runner_calls = 0;
        let run_once = |runner_calls: &mut usize| {
            *runner_calls += 1;
            write_atomic(&path, &fresh).unwrap();
            fresh.clone()
        };
        let first = load_local(&path, &identity)
            .unwrap()
            .unwrap_or_else(|| run_once(&mut runner_calls));
        let first_build = gd_search::archive::build_from_spec_json(&first.candidates[0].build)
            .expect("checkpoint build spec");
        validate_candidate_hashes(
            &first.candidates[0],
            &path,
            gd_evaluator::hashes::full_hash(&first_build),
        )
        .expect("checkpoint build hash must survive reuse");
        let reused = load_local(&path, &identity)
            .unwrap()
            .unwrap_or_else(|| run_once(&mut runner_calls));
        assert_eq!(runner_calls, 1);
        assert_eq!(
            first
                .candidates
                .iter()
                .map(|candidate| (candidate.candidate_hash, candidate.result_hash))
                .collect::<Vec<_>>(),
            reused
                .candidates
                .iter()
                .map(|candidate| (candidate.candidate_hash, candidate.result_hash))
                .collect::<Vec<_>>()
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reservations_are_fixed_over_requested_portfolio_cells() {
        assert_eq!(
            reservation_totals(10, 3, 2, 2_000, 20_000),
            (120_000, 1_200_000)
        );
    }
}
