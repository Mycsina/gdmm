//! M30 production discover portfolio orchestration.
//!
//! This module owns the discover operation's portfolio, checkpoints, and
//! archive replay.  Numerical evaluation, feasibility, local search, and
//! archive admission remain owned by gd-search and the evaluator.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use gd_constraints::SolveLimits;
use gd_evaluator::quality::BuildConstraints;
use gd_model::damage::TargetProfile;
use gd_model::devotions::DevotionRules;
use gd_model::execution::ExecutionProfile;
use gd_model::skeleton::{BuildSkeleton, Playstyle};
use gd_model::validation::BuildValidator;
use gd_search::archive::{ArchiveConfig, ArchiveEntry, ArchivePoint, ArchiveReplayStats};
use gd_search::portfolio::{
    BranchOutcome, BranchResult, LocalBranchDiagnostic, LocalBranchStatus,
    LocalOperationClassification, PortfolioStart, StartOutcome, StartRejection, StartVariant,
    UniformLnsBudget, deduplicate_materialized_starts, materialize_starts, portfolio_seed,
    run_uniform_lns_branch,
};
use gd_session::EvaluationRuntime;
use serde::{Deserialize, Serialize};

use crate::discover::{DiscoverConfig, StyleFilter};
use crate::{LoadedModel, evaluator_for, search_config_for_skeleton};

pub(crate) const PORTFOLIO_FORMAT: &str = "gdmm-m30-discover-portfolio-v1";
const PORTFOLIO_SCHEMA: u32 = 1;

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
        "records/skills/playerclass05/arcanemissile1.dbr",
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
    pub local_seeds: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    hash: u64,
    build: serde_json::Value,
    point: [f32; 8],
    result_hash: u64,
    identity: u64,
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
    evals: u64,
    elapsed_ms: u128,
    first_feasible_ms: Option<u128>,
    work: gd_evaluator::cache::WorkSnapshot,
    cache_hits: u64,
    archive_entries: Vec<StoredEntry>,
    candidate_hashes: Vec<u64>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    ArchiveHashMismatch(String),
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
            Self::ArchiveHashMismatch(path) => write!(f, "ArchiveHashMismatch: {path}"),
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
) -> serde_json::Value {
    let data = gd_evaluator::hashes::hash_str(0, source_hash);
    serde_json::json!({
        "target": {"profile": "boss", "da": 3000.0, "armor": 4000.0, "absorption": 100.0},
        "execution": "practical",
        "policy": "fixed mastery pair + minimum main skill",
        "roll": {"mode": "nominal", "identity": 0},
        "confidence": "validated-or-modelled-first",
        "approximation": "no nominal fallback; confidence labels remain visible",
        "provenance": {
            "data_fingerprint": source_hash,
            "data_identity": data,
            "evaluator_semantic_identity": gd_evaluator::hashes::semantics_identity_hash(data),
            "game_version": model.store.provenance.fingerprint(),
        },
        "portfolio_seed": portfolio,
        "local_seeds": options.local_seeds,
        "evaluator_requests_per_local": options.evals,
        "allocator_diagnostic_ceiling_per_local": options.allocator_diagnostic,
        "wall_seconds_per_local": options.seconds,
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

fn entry_identity(hash: u64, result_hash: u64, build: &serde_json::Value) -> u64 {
    gd_evaluator::hashes::hash_str(0, &format!("m30/archive/v1/{hash}/{result_hash}/{build}"))
}

fn stored_entry(entry: &ArchiveEntry, target: &TargetProfile) -> StoredEntry {
    let build = gd_search::archive::build_spec_json(&entry.build, target);
    let point = entry.point.values;
    let result_hash = result_identity(point);
    StoredEntry {
        hash: entry.hash,
        identity: entry_identity(entry.hash, result_hash, &build),
        build,
        point,
        result_hash,
    }
}

fn restore_entry(
    stored: &StoredEntry,
    path: &Path,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
) -> Result<ArchiveEntry> {
    let result_hash = result_identity(stored.point);
    if result_hash != stored.result_hash {
        return Err(RecordError::ResultHashMismatch {
            path: path.display().to_string(),
            expected: stored.result_hash,
            actual: result_hash,
        }
        .into());
    }
    let identity = entry_identity(stored.hash, result_hash, &stored.build);
    if identity != stored.identity {
        return Err(RecordError::ArchiveHashMismatch(path.display().to_string()).into());
    }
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

fn local_record(
    branch: BranchResult,
    identity: serde_json::Value,
    target: &TargetProfile,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
) -> LocalRecord {
    let entries = branch
        .outcome
        .archive
        .iter()
        .map(|entry| stored_entry(entry, target))
        .collect();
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
        candidate_hashes: branch
            .outcome
            .builds
            .iter()
            .map(|(_, build, _)| evaluator.build_hash(build))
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
        evals: record.evals,
    }
}

fn archive_provenance(
    record: &LocalRecord,
    entries: &[StoredEntry],
) -> Vec<StoredArchiveProvenance> {
    entries
        .iter()
        .enumerate()
        .map(|(emission_index, entry)| StoredArchiveProvenance {
            skeleton_id: record.skeleton_id.clone(),
            variant: record.variant.clone(),
            local_seed: record.local_seed,
            emission_index,
            canonical_hash: entry.hash,
        })
        .collect()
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
        local_seeds: gd_search::portfolio::LOCAL_SEEDS.to_vec(),
    };
    if options.evals < 2 || options.seconds == 0 || options.local_seeds.is_empty() {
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
    let assumptions = assumptions(model, &options, portfolio, &source_hash);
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
    let mut stored_entries = Vec::new();
    let mut stored_provenance = Vec::new();
    for start in starts.starts {
        for &local_seed in &options.local_seeds {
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
                for entry in &record.archive_entries {
                    restore_entry(entry, &path, runtime.evaluator())?;
                }
                stored_entries.extend(record.archive_entries.clone());
                stored_provenance.extend(archive_provenance(&record, &record.archive_entries));
                local_summaries.push(local_summary(&record));
                continue;
            }
            let profile = ExecutionProfile::preset("practical")
                .ok_or_else(|| anyhow::anyhow!("missing practical execution profile"))?;
            let rotation = gd_rotation::RotationConfig::for_profile(profile);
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
                    let record = local_record(branch, local_identity, &target, runtime.evaluator());
                    write_atomic(&path, &record)?;
                    stored_entries.extend(record.archive_entries.clone());
                    stored_provenance.extend(archive_provenance(&record, &record.archive_entries));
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
                        evals: 0,
                        elapsed_ms: 0,
                        first_feasible_ms: None,
                        work: Default::default(),
                        cache_hits: 0,
                        archive_entries: Vec::new(),
                        candidate_hashes: Vec::new(),
                        error: Some(format!("{error:?}; budget={budget:?}")),
                    };
                    write_atomic(&path, &record)?;
                    local_summaries.push(local_summary(&record));
                }
            }
        }
    }

    let mut restored = Vec::new();
    for stored in &stored_entries {
        restored.push(restore_entry(
            stored,
            &root.join("locals"),
            runtime.evaluator(),
        )?);
    }
    let mut archive = gd_search::archive::Archive::new(ArchiveConfig::default());
    let replay = archive
        .replay_diagnosed(restored)
        .map_err(|e| RecordError::ArchiveReplayMismatch(format!("{e:?}")))?;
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
        .map(|entry| stored_entry(entry, &target))
        .collect::<Vec<_>>();
    let pooled_entries = stored_entries.clone();
    let archive_record = ArchiveRecord {
        format: PORTFOLIO_FORMAT.to_string(),
        schema: PORTFOLIO_SCHEMA,
        identity: archive_identity.clone(),
        replay,
        pool: pooled_entries,
        provenance: stored_provenance,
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
    let readback_pool = readback
        .pool
        .iter()
        .map(|entry| restore_entry(entry, &archive_path, runtime.evaluator()))
        .collect::<Result<Vec<_>>>()?;
    if readback.provenance.len() != readback.pool.len()
        || readback
            .provenance
            .iter()
            .zip(&readback.pool)
            .any(|(provenance, entry)| provenance.canonical_hash != entry.hash)
    {
        return Err(RecordError::ArchiveHashMismatch(archive_path.display().to_string()).into());
    }
    let mut replayed = gd_search::archive::Archive::new(ArchiveConfig::default());
    let replayed_stats = replayed
        .replay_diagnosed(readback_pool)
        .map_err(|e| RecordError::ArchiveReplayMismatch(format!("{e:?}")))?;
    let replayed_hashes = replayed
        .entries()
        .iter()
        .map(|entry| entry.hash)
        .collect::<Vec<_>>();
    let serialized_final_hashes = readback
        .entries
        .iter()
        .map(|entry| {
            restore_entry(entry, &archive_path, runtime.evaluator()).map(|entry| entry.hash)
        })
        .collect::<Result<Vec<_>>>()?;
    if replayed_stats != readback.replay || replayed_hashes != serialized_final_hashes {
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
        "assumptions: target=boss execution=practical policy=fixed-mastery-pair+minimum-main-skill roll=nominal confidence=validated-or-modelled-first approximation=no-nominal-fallback data={} evaluator={}",
        source_hash, assumptions["provenance"]["evaluator_semantic_identity"]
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
    text.push_str("\n## Local runs\n\n| skeleton | variant | seed | status | classifications | diagnostics | evals |\n|---|---|---:|---|---|---|---:|\n");
    for local in &manifest.locals {
        text.push_str(&format!(
            "| {} | {} | {} | {} | {:?} | {:?} | {} |\n",
            local.skeleton_id,
            local.variant,
            local.local_seed,
            local.status,
            local.classifications,
            local.diagnostics,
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
            evals: 0,
            elapsed_ms: 0,
            first_feasible_ms: None,
            work: Default::default(),
            cache_hits: 0,
            archive_entries: Vec::new(),
            candidate_hashes: Vec::new(),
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
}
