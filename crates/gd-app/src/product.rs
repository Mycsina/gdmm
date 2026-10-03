//! Product-level improve orchestration for GUI and other application clients.
//!
//! This is the typed owner of the baseline-relative tradeoff workflow. It
//! builds the search configuration, compiles selectors and locks, resolves
//! physical sources, and postprocesses only completed fronts. Numerical
//! semantics stay in gd-model, gd-evaluator, gd-survival, and gd-search.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::Instant;
use std::{error::Error as StdError, fmt};

use anyhow::{Context, Result, bail};

use crate::{Application, LoadedModel};
use gd_model::build_policy::{
    self, MutablePart, OnlySelection, PolicyCompile, SlotBaseState, SlotPartState, Subsystem,
    UserPolicy,
};
use gd_model::build_spec::{Build, CandidateBuild, CandidateProvenance};
use gd_model::charsheet::CharConfig;
use gd_model::damage::TargetProfile;
use gd_model::inventory::InventorySnapshot;
use gd_model::items::Slot;
use gd_model::rolls::RollMode;
use gd_search::alns::SearchMode;
use gd_search::archive::{
    ArchiveConfig, ArchiveEntry, FrontierAxis, FrontierMetric, FrontierSchema, ImprovementFront,
};
use gd_search::search::{SearchConfig, SearchEngine, SearchSource};
use gd_session::{EvaluationSession, SessionContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedBaselineEffect {
    pub record: String,
    pub mechanic: String,
    pub relevance: gd_evaluator::confidence::Relevance,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProductError {
    BaselineUsesUnsupportedEffects {
        effects: Vec<UnsupportedBaselineEffect>,
    },
}

impl fmt::Display for ProductError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BaselineUsesUnsupportedEffects { effects } => write!(
                formatter,
                "baseline uses {} effect(s) that gdmm does not model",
                effects.len()
            ),
        }
    }
}

impl StdError for ProductError {}

/// All physical sources accepted by the product operation.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct OwnedSources {
    pub envelope: Option<String>,
    /// Deferred file input, mutually exclusive with `envelope`. Application-only
    /// intent: this field does not change the serialized OwnedSources contract.
    #[serde(skip)]
    pub envelope_path: Option<PathBuf>,
    pub player: Option<PathBuf>,
    pub transfers: Vec<PathBuf>,
    pub gdia: Option<PathBuf>,
}

impl OwnedSources {
    fn resolve_with_reader(
        &self,
        model: &LoadedModel,
        read: &mut impl FnMut(&std::path::Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<ResolvedOwnedSources> {
        if self.envelope.is_some() && self.envelope_path.is_some() {
            bail!("owned sources cannot specify both envelope JSON and envelope_path");
        }
        // Repeated identical paths within this operation share the same bytes.
        // The cache is local: later operations always resolve fresh input.
        let mut bytes_by_path = BTreeMap::new();
        let mut read_once = |path: &std::path::Path| {
            if let Some(bytes) = bytes_by_path.get(path) {
                return Ok(Vec::clone(bytes));
            }
            let bytes = read(path)?;
            bytes_by_path.insert(path.to_path_buf(), bytes.clone());
            Ok(bytes)
        };
        let envelope = if let Some(path) = &self.envelope_path {
            Some(
                String::from_utf8(
                    read_once(path).with_context(|| {
                        format!("reading inventory envelope {}", path.display())
                    })?,
                )
                .with_context(|| format!("inventory envelope {} is not UTF-8", path.display()))?,
            )
        } else {
            self.envelope.clone()
        };
        let mut merged = InventorySnapshot::default();
        let mut any = false;
        let mut input_sources = usize::from(envelope.is_some());
        let mut deduplicated = 0;
        if let Some(raw) = &envelope {
            let physical = gd_search::item_pool::resolve_physical_pool(raw, &model.items)
                .map_err(anyhow::Error::msg)?;
            if physical.source_fingerprints.is_empty() || !physical.unresolved.is_empty() {
                bail!(
                    "owned search requires complete source fingerprints and zero unresolved inventory rows"
                );
            }
            if physical
                .items
                .iter()
                .all(|item| item.base_record.is_empty())
            {
                bail!("--item-pool resolves to zero owned base records; refusing empty pool");
            }
            merged = physical.into_inventory_snapshot();
            any = true;
        }
        if self.player.is_some() || !self.transfers.is_empty() || self.gdia.is_some() {
            let (snapshot, report) = crate::collect_inventory_with_reader(
                self.player.as_deref(),
                &self.transfers,
                self.gdia.as_deref(),
                Some(&model.items),
                &mut read_once,
            )?;
            input_sources += report.input_sources;
            deduplicated += report.deduplicated;
            let merge_report = merged
                .try_extend(&snapshot)
                .map_err(|error| anyhow::anyhow!("merging owned sources: {error}"))?;
            deduplicated += merge_report.deduplicated_instance_ids.len();
            any = true;
        }
        if !any {
            bail!(
                "owned improve requires an inventory envelope, save, transfer stash, or GDIA source"
            );
        }
        if merged.items.is_empty() {
            bail!("owned improve source has no resolved physical items");
        }
        if !merged.unresolved.is_empty() {
            bail!(
                "owned improve source has {} unresolved items",
                merged.unresolved.len()
            );
        }
        if merged.source_fingerprints.is_empty() {
            bail!("owned improve source has no source fingerprints");
        }
        let metadata = serde_json::json!({
            "player": self.player,
            "transfers": self.transfers,
            "gdia": self.gdia,
            "envelope": envelope.as_ref().map(|raw| serde_json::json!({
                "path": self.envelope_path,
                "content_sha256": gd_data::provenance::sha256_hex(raw.as_bytes()),
            })),
            "source_fingerprints": merged.source_fingerprints,
            "inventory_report": {
                "input_sources": input_sources,
                "source_fingerprints": merged.source_fingerprints.len(),
                "items": merged.items.len(),
                "unresolved": merged.unresolved.len(),
                "deduplicated": deduplicated,
            },
        });
        Ok(ResolvedOwnedSources {
            snapshot: merged,
            metadata,
        })
    }
}

struct ResolvedOwnedSources {
    snapshot: InventorySnapshot,
    metadata: serde_json::Value,
}

/// Keep caller/import provenance separate from the authoritative current source.
/// The existing extensible source metadata object is not a request to reread files.
fn resolved_source_metadata(
    imported: Option<&serde_json::Value>,
    resolved: Option<&ResolvedOwnedSources>,
) -> Option<serde_json::Value> {
    match resolved {
        Some(resolved) => Some(serde_json::json!({
            "character": imported,
            "owned_sources": resolved.metadata,
        })),
        None => imported.cloned(),
    }
}

/// Typed request for the product improve workflow. GUI callers never build a
/// raw SearchConfig or CompiledBuildPolicy.
#[derive(Debug, Clone)]
pub struct ProductImproveRequest {
    pub build: Build,
    pub roll_mode: RollMode,
    pub context: SessionContext,
    pub policy: UserPolicy,
    pub only: Option<String>,
    /// Subsystem selection carried through the product config.
    pub improve_subsystems: Option<Vec<Subsystem>>,
    pub survival: gd_survival::SurvivalConfig,
    /// Selected encounter used for the plot and primary survival score.
    pub selected_encounter: Option<String>,
    pub owned: Option<OwnedSources>,
    /// Soft target for complete-build candidate evaluations across portfolio chains.
    pub budget_evals: Option<u64>,
    pub timeout: std::time::Duration,
    pub top_n: usize,
    pub seed: u64,
    pub minimum_practical_dps_percent: Option<f32>,
    pub no_proc_credit: bool,
    /// Original import provenance, retained verbatim. For owned operations the
    /// worker nests this under `character`, separately from authoritative
    /// `owned_sources` metadata derived from the resolved inventory.
    pub source_metadata: Option<serde_json::Value>,
    pub policy_metadata: Option<serde_json::Value>,
}

impl Default for ProductImproveRequest {
    fn default() -> Self {
        Self {
            build: Build::default(),
            roll_mode: RollMode::Nominal,
            context: SessionContext::default(),
            policy: UserPolicy::default(),
            only: None,
            improve_subsystems: None,
            survival: gd_survival::SurvivalConfig {
                primary: Some("sustained-boss".to_string()),
                ..Default::default()
            },
            selected_encounter: None,
            owned: None,
            budget_evals: Some(500),
            timeout: std::time::Duration::from_secs(60),
            top_n: 20,
            seed: 42,
            minimum_practical_dps_percent: None,
            no_proc_credit: false,
            source_metadata: None,
            policy_metadata: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductRunStatus {
    Completed,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProductPlotMetrics {
    pub practical_dps: f32,
    pub selected_encounter_survival: f32,
}

/// Inspectable build record. Candidate and provenance are always present;
/// hypothetical builds carry an empty provenance sidecar.
#[derive(Debug, Clone)]
pub struct ProductInspection {
    pub build: Build,
    pub canonical_build_hash: u64,
    pub result: gd_evaluator::build::BuildResult,
    pub survival: gd_survival::SurvivalScores,
    pub constraint: gd_evaluator::quality::ConstraintReport,
    pub confidence: gd_evaluator::confidence::ConfidenceReport,
    pub candidate: CandidateBuild,
    pub provenance: CandidateProvenance,
    pub metrics: ProductPlotMetrics,
}

#[derive(Debug, Clone)]
pub struct ProductAlternative {
    pub identity_hash: u64,
    pub objective: f32,
    pub inspection: ProductInspection,
    pub delta: gd_search::delta::ActionableDelta,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProductTelemetry {
    pub phase: String,
    /// Complete-build candidate evaluations consumed by the portfolio.
    pub search_evals: u64,
    /// Categorized full-evaluator requests, available after work collection.
    pub total_evaluator_requests: Option<u64>,
    /// Legacy alias for `search_evals`.
    pub evals: u64,
    pub chains_completed: usize,
    pub chains_total: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProductWork {
    /// Complete-build evaluations for the session and projection baselines.
    pub baseline_evals: u64,
    /// Complete-build candidate evaluations consumed by the bounded portfolio.
    pub search_evals: u64,
    /// Complete-build candidate evaluations made while materializing entries.
    pub postprocess_evals: u64,
    /// Sum of baseline, search, and postprocess candidate evaluations.
    pub total_evals: u64,
    /// Full evaluator API requests in the categorized work snapshots.
    pub total_evaluator_requests: u64,
    pub baseline: gd_evaluator::cache::WorkSnapshot,
    pub search: gd_evaluator::cache::WorkSnapshot,
    pub postprocess: gd_evaluator::cache::WorkSnapshot,
    pub total: gd_evaluator::cache::WorkSnapshot,
}

fn product_work(
    baseline: gd_evaluator::cache::WorkSnapshot,
    search: gd_evaluator::cache::WorkSnapshot,
    postprocess: gd_evaluator::cache::WorkSnapshot,
    baseline_evals: u64,
    search_evals: u64,
    postprocess_evals: u64,
) -> ProductWork {
    let mut total = baseline;
    total.add_assign(search);
    total.add_assign(postprocess);
    ProductWork {
        baseline_evals,
        search_evals,
        postprocess_evals,
        total_evals: baseline_evals
            .saturating_add(search_evals)
            .saturating_add(postprocess_evals),
        total_evaluator_requests: total.full_evaluator_requests,
        baseline,
        search,
        postprocess,
        total,
    }
}

fn portfolio_candidate_evals(chains: &[gd_search::diverse::ChainOutcome]) -> u64 {
    chains.iter().fold(0u64, |total, chain| {
        total.saturating_add(chain.candidate_evals)
    })
}

#[derive(Debug, Clone)]
pub struct ProductAssumptions {
    pub encounter: String,
    pub scenarios: Vec<String>,
    pub floors: Vec<(String, f32)>,
    pub aggregation: gd_evaluator::ensemble::Aggregation,
    pub difficulty: gd_evaluator::quality::Difficulty,
    pub roll_mode: RollMode,
    pub source_fingerprints: BTreeMap<String, String>,
}

impl serde::Serialize for ProductAssumptions {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("ProductAssumptions", 7)?;
        state.serialize_field("encounter", &self.encounter)?;
        state.serialize_field("scenarios", &self.scenarios)?;
        state.serialize_field("floors", &self.floors)?;
        state.serialize_field("aggregation", &format!("{:?}", self.aggregation))?;
        state.serialize_field("difficulty", &format!("{:?}", self.difficulty))?;
        state.serialize_field("roll_mode", &format!("{:?}", self.roll_mode))?;
        state.serialize_field("source_fingerprints", &self.source_fingerprints)?;
        state.end()
    }
}

#[derive(Clone, Copy)]
enum ProductObjective {
    Dps,
    Projection,
}

/// Canceled runs retain only the baseline and telemetry, so a partial front
/// cannot appear as a completed result.
pub struct ProductImproveResult {
    pub status: ProductRunStatus,
    pub baseline: ProductInspection,
    pub alternatives: Vec<ProductAlternative>,
    pub named_recommendations: Vec<(String, ProductAlternative)>,
    pub front: ImprovementFront,
    pub file: Option<gd_search::archive::ImprovementFile>,
    pub runs: Vec<gd_search::search::SearchOutcome>,
    /// Chain reports from the five-preference portfolio.
    pub chains: Vec<gd_search::diverse::ChainOutcome>,
    pub telemetry: ProductTelemetry,
    pub assumptions: gd_session::SessionAssumptions,
    pub product_assumptions: ProductAssumptions,
    pub work: ProductWork,
}

pub struct ProductOperationHandle {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<ProductTelemetry>>>,
    join: Option<JoinHandle<Result<ProductImproveResult>>>,
}

impl ProductOperationHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn progress(&self) -> Option<ProductTelemetry> {
        self.progress.lock().ok().and_then(|v| v.clone())
    }
    pub fn try_join(&mut self) -> Option<Result<ProductImproveResult>> {
        if self.join.as_ref().is_some_and(JoinHandle::is_finished) {
            return self.join.take().map(|j| {
                j.join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("product improve worker panicked")))
            });
        }
        None
    }
    pub fn join(mut self) -> Result<ProductImproveResult> {
        self.join
            .take()
            .expect("operation already joined")
            .join()
            .map_err(|_| anyhow::anyhow!("product improve worker panicked"))?
    }
}

impl Application {
    /// Run the baseline-relative five-chain tradeoff portfolio.
    pub fn improve_product(&self, request: ProductImproveRequest) -> Result<ProductImproveResult> {
        let busy = Arc::clone(self.product_busy());
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            bail!("an improve operation is already running");
        }
        let result = self.run_product(request, Arc::new(AtomicBool::new(false)), None);
        busy.store(false, Ordering::Release);
        result
    }

    pub fn start_product_improve(
        &self,
        request: ProductImproveRequest,
    ) -> Result<ProductOperationHandle> {
        let busy = Arc::clone(self.product_busy());
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            bail!("an improve operation is already running");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(None));
        let model = Arc::clone(&self.model);
        let worker_cancel = Arc::clone(&cancel);
        let worker_progress = Arc::clone(&progress);
        let join = std::thread::spawn(move || {
            let app = Application {
                model,
                busy: Arc::new(AtomicBool::new(false)),
            };
            let result = app.run_product(request, worker_cancel, Some(worker_progress));
            busy.store(false, Ordering::Release);
            result
        });
        Ok(ProductOperationHandle {
            cancel,
            progress,
            join: Some(join),
        })
    }

    fn product_busy(&self) -> &Arc<AtomicBool> {
        &self.busy
    }

    fn run_product(
        &self,
        request: ProductImproveRequest,
        cancel: Arc<AtomicBool>,
        progress: Option<Arc<Mutex<Option<ProductTelemetry>>>>,
    ) -> Result<ProductImproveResult> {
        self.run_product_with_reader(request, cancel, progress, &mut |path| std::fs::read(path))
    }

    fn run_product_with_reader(
        &self,
        request: ProductImproveRequest,
        cancel: Arc<AtomicBool>,
        progress: Option<Arc<Mutex<Option<ProductTelemetry>>>>,
        read: &mut impl FnMut(&std::path::Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<ProductImproveResult> {
        let operation_deadline = Instant::now() + request.timeout;
        let update = |phase: &str, search_evals: u64, done: usize, total: usize| {
            if let Some(progress) = &progress
                && let Ok(mut value) = progress.lock()
            {
                *value = Some(ProductTelemetry {
                    phase: phase.to_string(),
                    search_evals,
                    total_evaluator_requests: None,
                    evals: search_evals,
                    chains_completed: done,
                    chains_total: total,
                });
            }
        };
        update("preparing", 0, 0, 5);
        let resolved = request
            .owned
            .as_ref()
            .map(|sources| sources.resolve_with_reader(&self.model, read))
            .transpose()?;
        let source_metadata =
            resolved_source_metadata(request.source_metadata.as_ref(), resolved.as_ref());
        let source = resolved.as_ref().map(|resolved| &resolved.snapshot);
        if source.is_some() && request.roll_mode != RollMode::Imported {
            bail!("owned improve requires roll_mode=Imported for its exact physical source");
        }
        if source.is_none() && request.roll_mode == RollMode::Imported {
            bail!("roll_mode=Imported requires exact owned candidate provenance");
        }
        let candidate = source
            .as_ref()
            .map(|snapshot| {
                resolve_owned_baseline_candidate(
                    &request.build,
                    &snapshot.items,
                    &snapshot.source_fingerprints,
                )
            })
            .transpose()?;
        let policy = compile_product_policy(
            &request.policy,
            request.only.as_deref(),
            &request.build,
            &self.model,
        )?;
        let mut survival = request.survival.clone();
        survival.scenarios = gd_survival::default_scenarios();
        if let Some(primary) = request.selected_encounter.clone() {
            survival.primary = Some(primary);
        }
        let selected_encounter = survival
            .primary
            .clone()
            .or_else(|| survival.scenarios.first().map(|s| s.name.to_string()))
            .ok_or_else(|| anyhow::anyhow!("survival requires a selected encounter"))?;
        if survival.index_of(&selected_encounter).is_none() {
            bail!(
                "selected encounter {selected_encounter:?} is not one of the six supported scenarios"
            );
        }
        let product_assumptions = ProductAssumptions {
            encounter: selected_encounter.clone(),
            scenarios: survival
                .scenarios
                .iter()
                .map(|scenario| scenario.name.to_string())
                .collect(),
            floors: survival.floors.clone(),
            aggregation: survival.aggregation,
            difficulty: survival.difficulty,
            roll_mode: request.roll_mode,
            source_fingerprints: source
                .as_ref()
                .map(|snapshot| snapshot.source_fingerprints.clone())
                .unwrap_or_default(),
        };
        let main_skill = request
            .build
            .main_skill
            .clone()
            .ok_or_else(|| anyhow::anyhow!("product improve requires build.main_skill"))?;
        self.model
            .validate_main_action(&request.build, &main_skill)
            .context("validating product main action")?;
        let practical = request
            .context
            .rotation
            .clone()
            .or_else(|| {
                request
                    .context
                    .execution
                    .clone()
                    .map(gd_rotation::RotationConfig::for_profile)
            })
            .or_else(|| {
                gd_model::execution::ExecutionProfile::preset("practical")
                    .map(gd_rotation::RotationConfig::for_profile)
            });
        let execution_profiles = if request.context.execution_profiles.is_empty() {
            vec![
                gd_evaluator::ensemble::ExecutionSpec::preset("practical")
                    .context("practical execution profile")?,
            ]
        } else {
            request.context.execution_profiles.clone()
        };
        let execution_aggregation = request
            .context
            .execution_aggregation
            .or(Some(gd_evaluator::ensemble::Aggregation::WeightedAverage));
        let mut operation_context = request.context.clone();
        operation_context.rotation = practical.clone();
        // EvaluationSession requires exactly one execution representation.
        // The product's practical rotation is authoritative when a profile
        // was supplied, so do not leave both fields populated.
        if practical.is_some() {
            operation_context.execution = None;
        }
        operation_context.execution_profiles = execution_profiles.clone();
        operation_context.execution_aggregation = execution_aggregation;
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0)
                .map_err(anyhow::Error::msg)?,
            FrontierAxis::new(FrontierMetric::Survival, true, 3.0).map_err(anyhow::Error::msg)?,
        ])
        .map_err(anyhow::Error::msg)?;
        let target = request.context.target;
        let search_source = source
            .as_ref()
            .map_or(SearchSource::Hypothetical, |snapshot| SearchSource::Owned {
                items: snapshot.items.clone(),
                source_fingerprints: snapshot.source_fingerprints.clone(),
            });
        let cfg = product_config(
            &request,
            &survival,
            &main_skill,
            practical.clone(),
            execution_profiles,
            execution_aggregation,
            schema,
            policy.clone(),
            candidate.clone(),
            search_source,
            target,
            ProductObjective::Dps,
        )?;
        let projection_cfg = product_config(
            &request,
            &survival,
            &main_skill,
            practical.clone(),
            cfg.execution_profiles.clone(),
            cfg.execution_aggregation,
            schema,
            policy.clone(),
            candidate.clone(),
            cfg.search_source.clone(),
            target,
            ProductObjective::Projection,
        )?;
        let mut runtime = gd_session::EvaluationRuntime::from_model(
            &self.model.trees,
            &self.model.items,
            &self.model.devotions,
            &self.model.vocab,
            self.model.data_fingerprint(),
            request.roll_mode,
            &request.build,
        )
        .map_err(anyhow::Error::msg)?;
        runtime.set_proc_credit_enabled(!request.no_proc_credit);
        let projection = SearchEngine::try_new(runtime.fork_evaluator(), projection_cfg)
            .map_err(anyhow::Error::msg)?;
        let projection_work_start = projection.work_snapshot();
        let session_work_start = runtime.evaluator().cache.work_snapshot();
        let mut session = EvaluationSession::new(
            &mut runtime,
            request.build.clone(),
            operation_context.clone(),
            Some(policy.clone()),
        )
        .map_err(anyhow::Error::msg)?;
        let mut baseline_candidate_evals = 1u64;
        let _session_baseline = session.evaluate().map_err(anyhow::Error::msg)?;
        let session_work = session
            .runtime()
            .evaluator()
            .cache
            .work_snapshot()
            .saturating_delta(session_work_start);
        let assumptions = session.assumptions().clone();
        let baseline_eval = if let Some(candidate) = &candidate {
            baseline_candidate_evals += 1;
            projection
                .evaluate_candidate_once(candidate)
                .map_err(anyhow::Error::msg)?
        } else {
            let candidate = CandidateBuild::new(request.build.clone());
            let build_hash = projection.ev.build_hash(&candidate.build);
            baseline_candidate_evals += 1;
            gd_search::search::CandidateEvaluation {
                outcome: projection.evaluate_once(&candidate.build),
                identity: format!("{build_hash:016x}:{}", candidate.provenance_identity()),
                identity_hash: gd_evaluator::hashes::combine(
                    build_hash,
                    candidate.provenance_hash(),
                ),
                candidate,
            }
        };
        let baseline = make_inspection(
            &projection,
            &baseline_eval.candidate,
            &baseline_eval.outcome,
            &survival,
            &selected_encounter,
            practical.as_ref(),
            &main_skill,
        )?;
        let mut baseline_work = projection
            .work_snapshot()
            .saturating_delta(projection_work_start);
        baseline_work.add_assign(session_work);
        if baseline.confidence.absolute().is_blocking() {
            let effects = baseline
                .confidence
                .components()
                .iter()
                .filter(|component| component.confidence.is_blocking())
                .map(|component| UnsupportedBaselineEffect {
                    record: component.record.clone(),
                    mechanic: component.mechanic.clone(),
                    relevance: component.relevance,
                    reason: component.reason.clone(),
                })
                .collect();
            return Err(anyhow::Error::new(
                ProductError::BaselineUsesUnsupportedEffects { effects },
            ));
        }
        for (scenario, floor) in &survival.floors {
            let score = baseline
                .survival
                .outcomes
                .iter()
                .find(|outcome| outcome.scenario == *scenario)
                .map(|outcome| outcome.score)
                .unwrap_or(0.0);
            if score < *floor {
                bail!("baseline violates --survival-floor {scenario}={floor}: {score:.3}");
            }
        }
        update("searching", 0, 0, 5);
        let archive_config = ArchiveConfig::default();
        let base_point = projection
            .archive_point_for_build(&baseline_eval.candidate.build, &baseline_eval.outcome)
            .map_err(anyhow::Error::msg)?;
        let mut front = ImprovementFront::new_with_practical_dps_floor(
            archive_config.clone(),
            ArchiveEntry {
                hash: if candidate.is_some() {
                    baseline_eval.identity_hash
                } else {
                    projection.ev.build_hash(&baseline_eval.candidate.build)
                },
                build: baseline_eval.candidate.build.clone(),
                point: base_point,
            },
            request
                .minimum_practical_dps_percent
                .map(|percent| baseline.metrics.practical_dps * (percent / 100.0)),
        );
        front
            .set_baseline_candidate(baseline_eval.candidate.clone())
            .map_err(|error| anyhow::anyhow!("cannot retain baseline provenance: {error:?}"))?;
        let baseline_front = front.clone();
        let baseline_values = gd_search::search::Baseline {
            dps: baseline.result.dps_total(),
            life: baseline.result.sheet.life,
            da: baseline.result.sheet.da,
            armor: baseline.result.sheet.armor,
            absorption: baseline.result.sheet.absorption,
        };
        let dps_scale = archive_config.epsilons[0]
            / baseline
                .result
                .dps_total()
                .abs()
                .max(archive_config.epsilons[0]);
        let survival_scale = archive_config.epsilons[2]
            / baseline
                .survival
                .aggregate
                .abs()
                .max(archive_config.epsilons[2]);
        let mut run_cfg = product_config(
            &request,
            &survival,
            &main_skill,
            practical.clone(),
            cfg.execution_profiles.clone(),
            cfg.execution_aggregation,
            schema,
            policy.clone(),
            candidate.clone(),
            cfg.search_source.clone(),
            target,
            ProductObjective::Dps,
        )?;
        run_cfg.baseline = baseline_values;
        run_cfg.timeout = operation_deadline.saturating_duration_since(Instant::now());
        run_cfg.init_budget_seconds = Some((run_cfg.timeout.as_secs_f64() * 0.2).min(60.0));
        let mut diverse = gd_search::diverse::DiverseConfig::default();
        diverse.seed = request.seed;
        diverse.archive = archive_config.clone();
        diverse.init_budget_seconds = Some((run_cfg.timeout.as_secs_f64() * 0.2).min(60.0));
        let chains = gd_search::diverse::tradeoff_chains_with_scales(
            survival.clone(),
            [dps_scale, survival_scale],
        );
        if request
            .budget_evals
            .is_some_and(|budget| budget < chains.len() as u64)
        {
            bail!(
                "product improve budget must allow at least one evaluation for each of the {} preferences",
                chains.len()
            );
        }
        let run_session = EvaluationSession::new(
            &mut runtime,
            request.build.clone(),
            operation_context.clone(),
            Some(policy.clone()),
        )
        .map_err(anyhow::Error::msg)?;
        let portfolio_progress =
            Arc::new(Mutex::new(None::<gd_search::diverse::PortfolioProgress>));
        let progress_done = Arc::new(AtomicBool::new(false));
        let monitor = progress.as_ref().map(|sink| {
            let source = Arc::clone(&portfolio_progress);
            let done = Arc::clone(&progress_done);
            let sink = Arc::clone(sink);
            std::thread::spawn(move || {
                while !done.load(Ordering::Acquire) {
                    if let Ok(snapshot) = source.lock()
                        && let Some(snapshot) = snapshot.as_ref()
                        && let Ok(mut output) = sink.lock()
                    {
                        *output = Some(ProductTelemetry {
                            phase: "search".into(),
                            search_evals: snapshot.evals,
                            total_evaluator_requests: None,
                            evals: snapshot.evals,
                            chains_completed: snapshot.chains_completed,
                            chains_total: snapshot.chains_total,
                        });
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            })
        });
        let search_result = run_session.discover_with_chains_control_and_progress(
            &run_cfg,
            &diverse,
            chains,
            cancel.clone(),
            Some(portfolio_progress),
        );
        progress_done.store(true, Ordering::Release);
        if let Some(monitor) = monitor {
            let _ = monitor.join();
        }
        let diverse_outcome = search_result.map_err(anyhow::Error::msg)?;
        let search_evals = portfolio_candidate_evals(&diverse_outcome.chains);
        let chain_count = diverse_outcome.chains.len();
        update("searching", search_evals, chain_count, 5);
        let search_work = diverse_outcome.chains.iter().fold(
            gd_evaluator::cache::WorkSnapshot::default(),
            |mut total, chain| {
                total.add_assign(chain.work);
                total
            },
        );
        if cancel.load(Ordering::Acquire) || Instant::now() >= operation_deadline {
            let work = product_work(
                baseline_work,
                search_work,
                Default::default(),
                baseline_candidate_evals,
                search_evals,
                0,
            );
            return Ok(ProductImproveResult {
                status: ProductRunStatus::Canceled,
                baseline,
                alternatives: Vec::new(),
                named_recommendations: Vec::new(),
                front: baseline_front.clone(),
                file: None,
                runs: Vec::new(),
                chains: diverse_outcome.chains,
                telemetry: ProductTelemetry {
                    phase: "canceled".into(),
                    search_evals,
                    total_evaluator_requests: Some(work.total_evaluator_requests),
                    evals: search_evals,
                    chains_completed: chain_count,
                    chains_total: 5,
                },
                assumptions,
                product_assumptions,
                work,
            });
        }
        let mut alternatives = Vec::new();
        let mut deltas = std::collections::HashMap::new();
        let mut postprocess_candidate_evals = 0u64;
        let postprocess_work_start = projection.work_snapshot();
        for entry in diverse_outcome.compacted.entries() {
            if cancel.load(Ordering::Acquire) || Instant::now() >= operation_deadline {
                let work = product_work(
                    baseline_work,
                    search_work,
                    projection
                        .work_snapshot()
                        .saturating_delta(postprocess_work_start),
                    baseline_candidate_evals,
                    search_evals,
                    postprocess_candidate_evals,
                );
                return Ok(ProductImproveResult {
                    status: ProductRunStatus::Canceled,
                    baseline,
                    alternatives: Vec::new(),
                    named_recommendations: Vec::new(),
                    front: baseline_front.clone(),
                    file: None,
                    runs: Vec::new(),
                    chains: diverse_outcome.chains,
                    telemetry: ProductTelemetry {
                        phase: "canceled".into(),
                        search_evals,
                        total_evaluator_requests: Some(work.total_evaluator_requests),
                        evals: search_evals,
                        chains_completed: chain_count,
                        chains_total: 5,
                    },
                    assumptions,
                    product_assumptions: product_assumptions.clone(),
                    work,
                });
            }
            let candidate = diverse_outcome
                .compacted
                .candidate_for_entry(&entry)
                .map_err(anyhow::Error::msg)?;
            let candidate = match candidate {
                Some(candidate) => candidate,
                None if source.is_none() => CandidateBuild::new(entry.build.clone()),
                None => {
                    bail!(
                        "owned portfolio row {:016x} is missing candidate provenance",
                        entry.hash
                    )
                }
            };
            postprocess_candidate_evals += 1;
            let evaluated = projection
                .evaluate_candidate_once(&candidate)
                .map_err(anyhow::Error::msg)?;
            let point = projection
                .archive_point_for_build(&evaluated.candidate.build, &evaluated.outcome)
                .map_err(anyhow::Error::msg)?;
            if front
                .insert_candidate(evaluated.identity_hash, evaluated.candidate.clone(), point)
                .is_err()
            {
                continue;
            }
            let inspection = make_inspection(
                &projection,
                &evaluated.candidate,
                &evaluated.outcome,
                &survival,
                &selected_encounter,
                practical.as_ref(),
                &main_skill,
            )?;
            let delta = projection.actionable_delta(
                &baseline_eval.candidate.build,
                &baseline_eval.outcome,
                base_point,
                &evaluated.candidate.build,
                &evaluated.outcome,
                point,
                practical.as_ref(),
                practical.as_ref(),
            );
            deltas.insert(evaluated.identity_hash, delta.clone());
            alternatives.push(ProductAlternative {
                identity_hash: evaluated.identity_hash,
                objective: evaluated.outcome.result.dps_total(),
                inspection,
                delta,
            });
        }
        alternatives.sort_by(|a, b| {
            b.inspection
                .metrics
                .practical_dps
                .total_cmp(&a.inspection.metrics.practical_dps)
        });
        let named_recommendations = named_recommendations(&alternatives);
        let postprocess_work = projection
            .work_snapshot()
            .saturating_delta(postprocess_work_start);
        let work = product_work(
            baseline_work,
            search_work,
            postprocess_work,
            baseline_candidate_evals,
            search_evals,
            postprocess_candidate_evals,
        );
        if cancel.load(Ordering::Acquire) || Instant::now() >= operation_deadline {
            return Ok(ProductImproveResult {
                status: ProductRunStatus::Canceled,
                baseline,
                alternatives: Vec::new(),
                named_recommendations: Vec::new(),
                front: baseline_front,
                file: None,
                runs: Vec::new(),
                chains: diverse_outcome.chains,
                telemetry: ProductTelemetry {
                    phase: "canceled".into(),
                    search_evals,
                    total_evaluator_requests: Some(work.total_evaluator_requests),
                    evals: search_evals,
                    chains_completed: chain_count,
                    chains_total: 5,
                },
                assumptions,
                product_assumptions,
                work,
            });
        }
        let mut file = gd_search::archive::ImprovementFile::from_front_with_deltas(
            &front,
            &target,
            String::new(),
            None,
            source_metadata.clone(),
            request
                .policy_metadata
                .clone()
                .or_else(|| serde_json::to_value(&request.policy).ok()),
            &deltas,
        );
        // Keep the outer ImprovementFile format at v1; this marker versions
        // only the accounting semantics in product metadata.
        let mut product = serde_json::json!({
            "encounter": product_assumptions.encounter,
            "scenarios": product_assumptions.scenarios,
            "floors": product_assumptions.floors,
            "aggregation": format!("{:?}", product_assumptions.aggregation),
            "difficulty": format!("{:?}", product_assumptions.difficulty),
            "portfolio": ["damage", "damage-lean", "balanced", "survival-lean", "survival"],
            "normalization": {"dps_scale": dps_scale, "survival_scale": survival_scale},
            "requested_evals": request.budget_evals,
            "actual_evals": search_evals,
            "search_budget_evals": request.budget_evals,
            "search_actual_evals": search_evals,
            "budget_overrun_evals": request
                .budget_evals
                .map(|budget| search_evals.saturating_sub(budget)),
            "total_evaluator_requests": work.total_evaluator_requests,
            "legacy_evals_meaning": {
                "requested_evals": "soft search candidate-evaluation target",
                "actual_evals": "search candidate evaluations consumed",
            },
            "work": work,
            "timeout_seconds": request.timeout.as_secs_f64(),
            "seed": request.seed,
            "roll_mode": format!("{:?}", product_assumptions.roll_mode),
            "source_fingerprints": product_assumptions.source_fingerprints,
            "source": source_metadata,
            "policy": request.policy_metadata.clone().or_else(|| serde_json::to_value(&request.policy).ok()),
            "selectors": request.only,
            "requested_subsystems": request.improve_subsystems.as_ref().map(|subsystems| subsystems.iter().map(|subsystem| subsystem.name()).collect::<Vec<_>>()),
            "confidence": {
                "absolute": baseline.confidence.absolute().label(),
                "relative": baseline.confidence.relative().label(),
                "flags": baseline.confidence.policy_flags(),
            },
            "runtime": {
                "data_fingerprint": assumptions.data_fingerprint,
                "evaluator_semantic_identity": assumptions.evaluator_semantic_identity,
                "roll_identity": assumptions.roll_identity,
            },
            "execution": {
                "profiles": operation_context.execution_profiles.iter().map(|profile| format!("{:?}", profile)).collect::<Vec<_>>(),
                "aggregation": operation_context.execution_aggregation.map(|value| format!("{:?}", value)),
                "rotation": operation_context.rotation.as_ref().map(|rotation| serde_json::json!({
                    "duration_seconds": rotation.duration_seconds,
                    "max_actions_per_minute": rotation.max_actions_per_minute,
                    "movement_uptime_loss": rotation.movement_uptime_loss,
                    "use_filler": rotation.use_filler,
                })),
            },
            "chains": diverse_outcome.chains.iter().map(|chain| serde_json::json!({
                "name": chain.name,
                "evals": chain.evals,
                "candidate_evals": chain.candidate_evals,
                "full_evaluator_requests": chain.work.full_evaluator_requests,
                "work": chain.work,
                "iterations": chain.iterations,
                "accepted": chain.accepted,
            })).collect::<Vec<_>>(),
            "named_recommendations": named_recommendations.iter().map(|(name, alternative)| serde_json::json!({
                "name": name,
                "hash": format!("{:016x}", alternative.identity_hash),
            })).collect::<Vec<_>>(),
            "assumptions": serde_json::to_value(&product_assumptions).unwrap_or(serde_json::Value::Null),
            "baseline": {
                "hash": format!("{:016x}", baseline.canonical_build_hash),
                "survival": baseline.survival.outcomes.iter().map(scenario_outcome_json).collect::<Vec<_>>(),
                "constraint": {
                    "energy": energy_json(&baseline.constraint.energy),
                    "burst_deficit": baseline.constraint.burst_deficit,
                    "recovery_deficit": baseline.constraint.recovery_deficit,
                },
            },
            "alternatives": alternatives.iter().map(|alternative| serde_json::json!({
                "hash": format!("{:016x}", alternative.identity_hash),
                "confidence": {
                    "absolute": alternative.inspection.confidence.absolute().label(),
                    "relative": alternative.inspection.confidence.relative().label(),
                    "flags": alternative.inspection.confidence.policy_flags(),
                },
                "provenance": alternative.inspection.provenance,
                "metrics": alternative.inspection.metrics,
                "survival": alternative.inspection.survival.outcomes.iter().map(scenario_outcome_json).collect::<Vec<_>>(),
                "constraint": {
                    "energy": energy_json(&alternative.inspection.constraint.energy),
                    "burst_deficit": alternative.inspection.constraint.burst_deficit,
                    "recovery_deficit": alternative.inspection.constraint.recovery_deficit,
                },
                "required_change": alternative.delta,
            })).collect::<Vec<_>>(),
            "constraints": {
                "selected_subsystems": request.improve_subsystems.as_ref().map(|subsystems| subsystems.iter().map(|subsystem| subsystem.name()).collect::<Vec<_>>()),
                "legacy_lock_count": policy.gear.legacy_locks.len(),
            },
        });
        product
            .as_object_mut()
            .expect("product metadata is a JSON object")
            .insert("accounting_version".into(), serde_json::Value::from(2));
        file.product = Some(product);
        let file = Some(file);
        Ok(ProductImproveResult {
            status: ProductRunStatus::Completed,
            baseline,
            alternatives,
            named_recommendations,
            front,
            file,
            runs: Vec::new(),
            chains: diverse_outcome.chains,
            telemetry: ProductTelemetry {
                phase: "completed".into(),
                search_evals,
                total_evaluator_requests: Some(work.total_evaluator_requests),
                evals: search_evals,
                chains_completed: chain_count,
                chains_total: 5,
            },
            assumptions,
            product_assumptions,
            work,
        })
    }
}

fn compile_product_policy(
    inline: &UserPolicy,
    only: Option<&str>,
    baseline: &Build,
    model: &LoadedModel,
) -> Result<gd_model::build_policy::CompiledBuildPolicy> {
    let user = if let Some(raw) = only {
        let selection = build_policy::parse_only_selectors(raw).map_err(anyhow::Error::msg)?;
        compose_selector_policy(inline, &selection, baseline)?
    } else {
        inline.clone()
    };
    // Policy compilation indexes mastery ranks by configured class position.
    let policy_trees = baseline
        .classes
        .iter()
        .filter_map(|class| model.trees.iter().find(|tree| tree.id == *class))
        .cloned()
        .collect::<Vec<_>>();
    build_policy::compile(
        &user,
        &PolicyCompile {
            baseline: Some(baseline),
            trees: &policy_trees,
            items: &model.items,
            devotions: &model.devotions,
        },
    )
    .map_err(|error| anyhow::Error::msg(error.to_string()))
}

fn canonical_slot_policies(
    inline: &UserPolicy,
) -> Result<BTreeMap<String, gd_model::build_policy::SlotGearPolicy>> {
    let mut slots = BTreeMap::new();
    for (name, policy) in &inline.gear.slots {
        let slot = gd_model::items::SLOTS
            .iter()
            .find(|slot| slot.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow::anyhow!("unknown policy gear slot {name:?}"))?;
        // The compiler's base map can overwrite duplicate aliases. Reject
        // differing DTOs here rather than discard either restriction.
        if let Some(previous) = slots.insert(slot.name().to_string(), policy.clone())
            && previous != *policy
        {
            bail!("conflicting policy aliases for slot {}", slot.name());
        }
    }
    Ok(slots)
}

fn restrict_slot_policy(
    target: &mut gd_model::build_policy::SlotGearPolicy,
    requested: &gd_model::build_policy::SlotGearPolicy,
    slot: gd_model::items::Slot,
) {
    // Materialize preset affix restrictions before replacing its base state.
    // In particular, an explicit Frozen must not erase a preset affix freeze.
    if matches!(
        target.base,
        SlotBaseState::BaseAndAffixesFrozen | SlotBaseState::BaseAndOrdinaryAffixesFrozen
    ) {
        target.prefix = SlotPartState::Frozen;
        target.suffix = SlotPartState::Frozen;
        if target.base == SlotBaseState::BaseAndAffixesFrozen {
            target.ascended = SlotPartState::Frozen;
        }
        if slot == gd_model::items::Slot::Relic {
            target.relic_bonus = SlotPartState::Frozen;
        }
    }
    if requested.base != SlotBaseState::Free {
        target.base = requested.base;
    }
    for (target, requested) in [
        (&mut target.prefix, requested.prefix),
        (&mut target.suffix, requested.suffix),
        (&mut target.ascended, requested.ascended),
        (&mut target.relic_bonus, requested.relic_bonus),
    ] {
        if requested == SlotPartState::Frozen {
            *target = SlotPartState::Frozen;
        }
    }
    target.required = requested.required.clone();
}

fn compose_selector_policy(
    inline: &UserPolicy,
    selection: &OnlySelection,
    baseline: &Build,
) -> Result<UserPolicy> {
    let slots = canonical_slot_policies(inline)?;
    if selection.parts.is_empty() {
        let mut p = build_policy::subsystem_preset(&selection.subsystems, baseline);
        if selection.subsystems.contains(&Subsystem::Skills) {
            p.skills = inline.skills.clone();
        }
        if selection.subsystems.contains(&Subsystem::Devotions) {
            p.devotions = inline.devotions.clone();
        }
        if selection.subsystems.contains(&Subsystem::Attributes) {
            p.attributes = inline.attributes;
        }
        if selection.subsystems.contains(&Subsystem::Components) {
            p.components = inline.components.clone();
        }
        if selection.subsystems.contains(&Subsystem::Augments) {
            p.augments = inline.augments.clone();
        }
        for slot in gd_model::items::SLOTS {
            if let Some(requested) = slots.get(slot.name()) {
                let target = p.gear.slots.entry(slot.name().to_string()).or_default();
                restrict_slot_policy(target, requested, *slot);
            }
        }
        p.gear.legacy_locks = inline.gear.legacy_locks.clone();
        p.change_budgets = inline.change_budgets.clone();
        return Ok(p);
    }
    let mut p = build_policy::subsystem_preset(&selection.subsystems, baseline);
    p.change_budgets = inline.change_budgets.clone();
    if selection.has_global_part(MutablePart::Skills) {
        p.skills = inline.skills.clone();
    }
    if selection.has_global_part(MutablePart::Devotions) {
        p.devotions = inline.devotions.clone();
    }
    if selection.has_global_part(MutablePart::Attributes) {
        p.attributes = inline.attributes;
    }
    if selection.subsystems.contains(&Subsystem::Components) {
        p.components = inline.components.clone();
    }
    if selection.subsystems.contains(&Subsystem::Augments) {
        p.augments = inline.augments.clone();
    }
    for slot in gd_model::items::SLOTS {
        let mut target = gd_model::build_policy::SlotGearPolicy {
            // An omitted base layer is not an explicit whole-slot lock.
            // Other omitted layers are frozen independently below.
            base: SlotBaseState::BaseFrozen,
            prefix: SlotPartState::Frozen,
            suffix: SlotPartState::Frozen,
            ascended: SlotPartState::Frozen,
            relic_bonus: SlotPartState::Frozen,
            required: None,
        };
        for (part, selected) in [
            (
                MutablePart::Base,
                selection.has_global_part(MutablePart::Base)
                    || selection.has_part(MutablePart::Base, Some(*slot)),
            ),
            (
                MutablePart::Prefix,
                selection.has_global_part(MutablePart::Prefix)
                    || selection.has_part(MutablePart::Prefix, Some(*slot)),
            ),
            (
                MutablePart::Suffix,
                selection.has_global_part(MutablePart::Suffix)
                    || selection.has_part(MutablePart::Suffix, Some(*slot)),
            ),
            (
                MutablePart::Ascended,
                selection.has_global_part(MutablePart::Ascended)
                    || selection.has_part(MutablePart::Ascended, Some(*slot)),
            ),
            (
                MutablePart::RelicBonus,
                selection.has_global_part(MutablePart::RelicBonus)
                    || selection.has_part(MutablePart::RelicBonus, Some(*slot)),
            ),
        ] {
            if selected {
                match part {
                    MutablePart::Base => target.base = SlotBaseState::Free,
                    MutablePart::Prefix => target.prefix = SlotPartState::Free,
                    MutablePart::Suffix => target.suffix = SlotPartState::Free,
                    MutablePart::Ascended => target.ascended = SlotPartState::Free,
                    MutablePart::RelicBonus => target.relic_bonus = SlotPartState::Free,
                    _ => {}
                }
            }
        }
        if let Some(requested) = slots.get(slot.name()) {
            restrict_slot_policy(&mut target, requested, *slot);
        }
        p.gear.slots.insert(slot.name().to_string(), target);
    }
    for slot in gd_model::items::SLOTS {
        let whole_slot_frozen = slots
            .get(slot.name())
            .is_some_and(|requested| requested.base == SlotBaseState::Frozen);
        if whole_slot_frozen
            || !(selection.has_global_part(MutablePart::Components)
                || selection.has_part(MutablePart::Components, Some(*slot)))
        {
            p.components.frozen.push(slot.name().to_string());
        }
        if whole_slot_frozen
            || !(selection.has_global_part(MutablePart::Augments)
                || selection.has_part(MutablePart::Augments, Some(*slot)))
        {
            p.augments.frozen.push(slot.name().to_string());
        }
    }
    p.gear.legacy_locks = inline.gear.legacy_locks.clone();
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
fn product_config(
    request: &ProductImproveRequest,
    survival: &gd_survival::SurvivalConfig,
    main_skill: &str,
    rotation: Option<gd_rotation::RotationConfig>,
    execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    schema: FrontierSchema,
    policy: gd_model::build_policy::CompiledBuildPolicy,
    candidate: Option<CandidateBuild>,
    source: SearchSource,
    target: TargetProfile,
    objective: ProductObjective,
) -> Result<SearchConfig> {
    let objective = match objective {
        ProductObjective::Dps => gd_search::search::Objective::Dps,
        ProductObjective::Projection => {
            gd_search::search::Objective::Diverse(gd_search::search::DiverseScalar {
                weights: [0.0; 8],
                epsilons: ArchiveConfig::default().epsilons,
                reference: gd_search::diverse::default_reference(),
                survival_floor: None,
                clear_floor: None,
                max_buttons: None,
                max_apm: None,
                max_farm: None,
                survival_config: Some(survival.clone()),
            })
        }
    };
    let complete = gd_model::items::SLOTS
        .iter()
        .all(|slot| *slot == Slot::OffHand || request.build.gear.items.contains_key(slot));
    let item_pool = match &source {
        SearchSource::Owned { items, .. } => {
            Some(items.iter().map(|item| item.base_record.clone()).collect())
        }
        SearchSource::Hypothetical => None,
    };
    Ok(SearchConfig {
        classes: request.build.classes,
        main_skill: Some(main_skill.to_string()),
        budget_evals: request.budget_evals,
        objective,
        baseline: Default::default(),
        constraints: gd_evaluator::quality::BuildConstraints {
            difficulty: survival.difficulty,
            ..Default::default()
        },
        level: request.build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: request.timeout,
        top_n: request.top_n,
        seed: request.seed,
        roll_mode: request.roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation,
        execution_profiles,
        execution_aggregation,
        execution_primary_target: request.context.execution_primary_target.clone(),
        execution_primary: request.context.execution_primary.clone(),
        execution_floor: request.context.execution_floor,
        search_mode: SearchMode::Alns,
        kernel_repair: complete.then_some(gd_search::alns::KernelRepairConfig {
            joint_actions: true,
            joint_selector: Some(gd_search::alns::JointActionSelector::Uniform),
            ..Default::default()
        }),
        archive: None,
        frontier_schema: Some(schema),
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: Some(request.build.clone()),
        initial_candidate: candidate,
        preserve_initial_build: true,
        init_budget_seconds: Some((request.timeout.as_secs_f64() * 0.2).min(60.0)),
        locked_items: Vec::new(),
        item_pool,
        search_source: source,
        policy: Some(policy),
        improve_subsystems: request.improve_subsystems.clone(),
        optimize_replacements_only: false,
    })
}

/// Resolve every equipped slot to one exact, unused physical source row.
/// Baselines without enough roll identity to distinguish duplicate copies
/// fail closed instead of depending on source iteration order.
pub fn resolve_owned_baseline_candidate(
    build: &Build,
    source_items: &[gd_model::inventory::OwnedItemInstance],
    source_fingerprints: &BTreeMap<String, String>,
) -> Result<CandidateBuild> {
    let mut selected = BTreeMap::new();
    let mut used = BTreeSet::new();
    for (slot, base) in &build.gear.items {
        let layer = |actual: &str, expected: Option<&String>| {
            expected.map_or(actual.is_empty(), |expected| expected == actual)
        };
        let matches = source_items.iter().filter(|row| {
            row.base_record == *base
                && !used.contains(&row.instance_id)
                && build.rolls.get(slot.name()).is_none_or(|rolls| {
                    rolls.item_seed == row.item_seed
                        && rolls.component_seed == row.component_seed
                        && rolls.augment_seed == row.augment_seed
                        && rolls.seed_rerolls == row.seed_rerolls
                        && rolls.affix_rerolls == row.affix_rerolls
                })
                && layer(&row.prefix_record, build.gear.prefix.get(slot))
                && layer(&row.suffix_record, build.gear.suffix.get(slot))
                && layer(&row.component_record, build.gear.component.get(slot))
                && layer(&row.augment_record, build.gear.augment.get(slot))
                && layer(&row.ascended_affix_record, build.gear.ascended.get(slot))
                && (*slot != Slot::Relic
                    || layer(
                        &row.relic_completion_bonus_record,
                        build.gear.relic_bonus.as_ref(),
                    ))
        });
        let mut matches = matches.collect::<Vec<_>>();
        if matches.len() > 1 {
            bail!(
                "owned source has multiple matching copies for {} ({}); exact roll/instance identity is required",
                slot.name(),
                base
            );
        }
        let row = matches.pop().ok_or_else(|| {
            anyhow::anyhow!(
                "owned source has no exact baseline row for {} ({})",
                slot.name(),
                base
            )
        })?;
        used.insert(row.instance_id.clone());
        selected.insert(*slot, row.clone());
    }
    CandidateBuild::from_owned_complete(build.clone(), selected, source_fingerprints.clone())
        .map_err(anyhow::Error::msg)
}

fn practical_dps(point: &gd_search::archive::ArchivePoint) -> f32 {
    point
        .frontier
        .and_then(|p| {
            p.schema
                .axes()
                .iter()
                .position(|a| a.metric == FrontierMetric::PracticalDps)
                .map(|i| p.values[i])
        })
        .unwrap_or_else(|| point.dps())
}

fn energy_json(energy: &gd_evaluator::quality::EnergyVerdicts) -> serde_json::Value {
    serde_json::json!({
        "max_energy": energy.max_energy,
        "reserved_energy": energy.reserved_energy,
        "available_energy": energy.available_energy,
        "sustained_cost_per_sec": energy.sustained_cost_per_sec,
        "sustained_feasible": energy.sustained_feasible,
        "burst_seconds": energy.burst_seconds,
        "recovery_seconds": energy.recovery_seconds,
    })
}

fn scenario_outcome_json(outcome: &gd_survival::ScenarioOutcome) -> serde_json::Value {
    serde_json::json!({
        "scenario": outcome.scenario,
        "description": outcome.description,
        "hit_chance_pct": outcome.hit_chance_pct,
        "landed_hits_per_sec": outcome.landed_hits_per_sec,
        "incoming_dps_base": outcome.incoming_dps_base,
        "incoming_dps_coverage": outcome.incoming_dps_coverage,
        "sustain_per_sec": outcome.sustain_per_sec,
        "leech_per_sec": outcome.leech_per_sec,
        "energy_absorbed_per_sec": outcome.energy_absorbed_per_sec,
        "dot_pressure_per_sec": outcome.dot_pressure_per_sec,
        "time_to_death_seconds": outcome.time_to_death_seconds,
        "time_to_death_sustain_seconds": outcome.time_to_death_sustain_seconds,
        "survived_horizon": outcome.survived_horizon,
        "burst_window_seconds": outcome.burst_window_seconds,
        "burst_percentile": outcome.burst_percentile,
        "burst_damage_percentile": outcome.burst_damage_percentile,
        "burst_survived": outcome.burst_survived,
        "burst_survived_no_cb": outcome.burst_survived_no_cb,
        "score": outcome.score,
    })
}

fn named_recommendations(alternatives: &[ProductAlternative]) -> Vec<(String, ProductAlternative)> {
    let Some(damage) = alternatives.iter().max_by(|a, b| {
        a.inspection
            .metrics
            .practical_dps
            .total_cmp(&b.inspection.metrics.practical_dps)
    }) else {
        return Vec::new();
    };
    let survival = alternatives.iter().max_by(|a, b| {
        a.inspection
            .metrics
            .selected_encounter_survival
            .total_cmp(&b.inspection.metrics.selected_encounter_survival)
    });
    let max_dps = alternatives
        .iter()
        .map(|a| a.inspection.metrics.practical_dps)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_survival = alternatives
        .iter()
        .map(|a| a.inspection.metrics.selected_encounter_survival)
        .fold(f32::NEG_INFINITY, f32::max);
    let balanced = alternatives.iter().max_by(|a, b| {
        let score = |candidate: &ProductAlternative| {
            let dps = if max_dps > 0.0 {
                candidate.inspection.metrics.practical_dps / max_dps
            } else {
                0.0
            };
            let survival = if max_survival > 0.0 {
                candidate.inspection.metrics.selected_encounter_survival / max_survival
            } else {
                0.0
            };
            dps + survival
        };
        score(a).total_cmp(&score(b))
    });
    let mut output = vec![("damage".to_string(), damage.clone())];
    if let Some(survival) = survival
        && survival.inspection.build != damage.inspection.build
    {
        output.push(("survival".to_string(), survival.clone()));
    }
    if let Some(balanced) = balanced
        && !output
            .iter()
            .any(|(_, current)| current.inspection.build == balanced.inspection.build)
    {
        output.push(("balanced".to_string(), balanced.clone()));
    }
    output
}

fn make_inspection(
    engine: &SearchEngine<'_>,
    candidate: &CandidateBuild,
    outcome: &gd_search::search::EvalOutcome,
    survival: &gd_survival::SurvivalConfig,
    selected: &str,
    rotation: Option<&gd_rotation::RotationConfig>,
    main_skill: &str,
) -> Result<ProductInspection> {
    let point = engine
        .archive_point_for_build(&candidate.build, outcome)
        .map_err(anyhow::Error::msg)?;
    let char_cfg = CharConfig::from_allocations(
        candidate.build.level,
        candidate.build.attributes,
        candidate.build.mastery,
    );
    let scores = gd_survival::evaluate_survival(
        &engine.ev,
        &candidate.build,
        Some(main_skill),
        &char_cfg,
        survival,
        rotation,
    )
    .scores;
    let selected_encounter_survival = survival
        .index_of(selected)
        .and_then(|i| scores.outcomes.get(i))
        .map(|o| o.score)
        .unwrap_or(0.0);
    let constraint = engine.constraint_report(outcome);
    let confidence = gd_evaluator::confidence::ConfidenceReport::new(
        gd_evaluator::confidence::build_confidence_components(
            &engine.ev,
            &candidate.build,
            Some(main_skill),
            &outcome.result,
        ),
    );
    Ok(ProductInspection {
        build: candidate.build.clone(),
        canonical_build_hash: engine.ev.build_hash(&candidate.build),
        result: outcome.result.clone(),
        survival: scores,
        constraint,
        confidence,
        candidate: candidate.clone(),
        provenance: candidate.provenance(),
        metrics: ProductPlotMetrics {
            practical_dps: practical_dps(&point),
            selected_encounter_survival,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portfolio_budget_counts_candidate_evaluations_separately() {
        let chain = gd_search::diverse::ChainOutcome {
            name: "synthetic".into(),
            evals: 11_702,
            candidate_evals: 128,
            work: gd_evaluator::cache::WorkSnapshot {
                full_evaluator_requests: 174,
                ..Default::default()
            },
            iterations: 0,
            accepted: 0,
            initializations_started: 0,
            initializations_completed: 0,
            infeasible_initializations: 0,
            candidates_generated: 0,
            infeasible_candidates: 0,
            projection_skips: 0,
            initialization_runtime: Default::default(),
            search_runtime: Default::default(),
            inserts: 0,
            bias_events: 0,
            reseeds: 0,
            best_fitness: f32::NEG_INFINITY,
            report_alns: None,
        };

        assert_eq!(portfolio_candidate_evals(&[chain.clone()]), 128);
        assert_eq!(chain.work.full_evaluator_requests, 174);
        assert_eq!(
            chain.evals, 11_702,
            "outcome work remains distinct from candidate and evaluator counts"
        );
    }

    #[test]
    fn product_returns_completed_result_when_atomic_search_overshoots_target() {
        let app = tiny_application();
        let mut request = tiny_request();
        request.budget_evals = Some(5);
        let result = app.improve_product(request).expect("soft candidate target");
        assert_eq!(result.status, ProductRunStatus::Completed);
        assert!(result.work.search_evals > 5);
        let product = result.file.unwrap().product.unwrap();
        assert_eq!(product["search_budget_evals"], 5);
        assert_eq!(
            product["budget_overrun_evals"].as_u64(),
            Some(result.work.search_evals - 5)
        );
    }

    fn tiny_application() -> Application {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::devotions::DevotionDb;
        use gd_model::items::{Classification, Item, Slot};
        use gd_model::skills::ClassTree;

        let store = gd_model::store::Store {
            records: std::collections::HashMap::new(),
            tags: std::collections::HashMap::new(),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let record = Record {
            path: "records/skills/test/main.dbr".into(),
            type_name: "Skill_AttackSpell".into(),
            fields: vec![
                Field {
                    name: "skillMaxLevel".into(),
                    values: vec![FieldValue::Float(16.0)],
                },
                Field {
                    name: "skillUltimateLevel".into(),
                    values: vec![FieldValue::Float(20.0)],
                },
                Field {
                    name: "offensivePhysicalMin".into(),
                    values: vec![FieldValue::Float(1_000.0)],
                },
                Field {
                    name: "offensivePhysicalMax".into(),
                    values: vec![FieldValue::Float(2_000.0)],
                },
            ],
        };
        let skill = gd_model::skills::parse_skill(&record, &store, &mut vocab);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "Tiny One".into(),
                mastery: skill.clone(),
                skills: vec![skill.clone()],
            },
            ClassTree {
                id: 2,
                name: "Tiny Two".into(),
                mastery: skill,
                skills: Vec::new(),
            },
        ];
        let resist_stats = gd_model::charsheet::CONSTRAINT_RESISTS
            .into_iter()
            .map(|ty| {
                (
                    vocab.intern(&format!("defensive{}", gd_model::damage::field_name(ty))),
                    300.0,
                )
            })
            .collect();
        let item = Item {
            id: 0,
            path: "records/items/gearhead/tiny_head.dbr".into(),
            type_name: "ArmorProtective_Head".into(),
            name: "Tiny Head".into(),
            slot: Slot::Head,
            level: 1,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: resist_stats,
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            conversions: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        };
        let mut better = item.clone();
        better.id = 1;
        better.path = "records/items/gearhead/tiny_head_better.dbr".into();
        better.name = "Tiny Better Head".into();
        better
            .stats
            .push((vocab.intern("offensivePhysicalMin"), 10_000.0));
        better
            .stats
            .push((vocab.intern("offensivePhysicalMax"), 10_000.0));
        let mut items = gd_model::items::ItemDb::default();
        for (id, item) in [item, better].into_iter().enumerate() {
            items.by_path.insert(item.path.clone(), id as u32);
            items.by_slot[gd_model::items::slot_index(item.slot)].push(id as u32);
            items.items.push(item);
        }
        Application::new(LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions: DevotionDb {
                constellations: Default::default(),
                names: Default::default(),
                star_stats: Default::default(),
                affinity: Default::default(),
                procs: Default::default(),
            },
        })
    }

    fn tiny_request() -> ProductImproveRequest {
        let mut build = Build::default();
        build.level = 100;
        build.classes = [1, 2];
        build.main_skill = Some("records/skills/test/main.dbr".into());
        build
            .skills
            .points
            .insert("records/skills/test/main.dbr".into(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "records/items/gearhead/tiny_head.dbr".into());
        ProductImproveRequest {
            build,
            improve_subsystems: Some(vec![Subsystem::Gear]),
            budget_evals: Some(50),
            timeout: std::time::Duration::from_secs(1),
            top_n: 1,
            ..Default::default()
        }
    }

    fn selector_fixture() -> (Application, Build) {
        let mut app = tiny_application();
        // Keep mastery and ordinary skill paths distinct so validation can
        // detect a changed hard skill rank independently of mastery bars.
        for tree in &mut Arc::get_mut(&mut app.model).unwrap().trees {
            tree.mastery.path = format!("records/skills/test/mastery_{}.dbr", tree.id);
        }
        let mut baseline = tiny_request().build;
        baseline
            .skills
            .points
            .insert("records/skills/test/main.dbr".into(), 1);
        (app, baseline)
    }

    fn assert_policy_accepts(
        app: &Application,
        policy: &gd_model::build_policy::CompiledBuildPolicy,
        build: &Build,
        expected: bool,
        context: &str,
    ) {
        let report = policy.validate(
            build,
            &app.model.items,
            &app.model.trees,
            &app.model.devotions.constellations,
        );
        assert_eq!(
            report.violations.is_empty(),
            expected,
            "{context}: {report:?}"
        );
    }

    fn mutate_layer(build: &mut Build, part: MutablePart, slot: Slot) {
        let record = "records/test/changed.dbr".to_string();
        match part {
            MutablePart::Base => {
                build.gear.items.insert(slot, record);
            }
            MutablePart::Prefix => {
                build.gear.prefix.insert(slot, record);
            }
            MutablePart::Suffix => {
                build.gear.suffix.insert(slot, record);
            }
            MutablePart::Ascended => {
                build.gear.ascended.insert(slot, record);
            }
            MutablePart::Components => {
                build.gear.component.insert(slot, record);
            }
            MutablePart::Augments => {
                build.gear.augment.insert(slot, record);
            }
            MutablePart::RelicBonus => build.gear.relic_bonus = Some(record),
            _ => unreachable!(),
        }
    }

    const EQUIPMENT_PARTS: [MutablePart; 7] = [
        MutablePart::Base,
        MutablePart::Prefix,
        MutablePart::Suffix,
        MutablePart::Ascended,
        MutablePart::Components,
        MutablePart::Augments,
        MutablePart::RelicBonus,
    ];

    #[test]
    fn selector_policy_compiled_layers_are_independent() {
        let (app, baseline) = selector_fixture();
        for selected in EQUIPMENT_PARTS {
            let selected_slot = if selected == MutablePart::RelicBonus {
                Slot::Relic
            } else {
                Slot::Head
            };
            let selector = format!("{}:{}", selected.name(), selected_slot.name());
            let policy = compile_product_policy(
                &UserPolicy::default(),
                Some(&selector),
                &baseline,
                &app.model,
            )
            .unwrap();
            assert_policy_accepts(&app, &policy, &baseline, true, &selector);
            for slot in [Slot::Head, Slot::Chest, Slot::Relic] {
                for part in EQUIPMENT_PARTS {
                    if part == MutablePart::RelicBonus && slot != Slot::Relic {
                        continue;
                    }
                    let mut candidate = baseline.clone();
                    mutate_layer(&mut candidate, part, slot);
                    assert_policy_accepts(
                        &app,
                        &policy,
                        &candidate,
                        part == selected && slot == selected_slot,
                        &format!("{selector}: change {part:?} in {slot:?}"),
                    );
                }
            }
        }
    }

    #[test]
    fn selector_policy_compiled_omitted_domains_reject_mutation() {
        let (app, baseline) = selector_fixture();
        for selector in ["base:Head", "component:Head", "base:Head,augment:Chest"] {
            let policy = compile_product_policy(
                &UserPolicy::default(),
                Some(selector),
                &baseline,
                &app.model,
            )
            .unwrap();
            for domain in ["skills", "devotions", "attributes", "masteries", "rotation"] {
                let mut candidate = baseline.clone();
                match domain {
                    "skills" => {
                        candidate
                            .skills
                            .points
                            .insert("records/skills/test/main.dbr".into(), 2);
                    }
                    "devotions" => candidate
                        .devotions
                        .stars
                        .push("records/test/star.dbr".into()),
                    "attributes" => candidate.attributes[0] += 1,
                    "masteries" => candidate.classes = [1, 3],
                    "rotation" => candidate.main_skill = None,
                    _ => unreachable!(),
                }
                let report = policy.validate(
                    &candidate,
                    &app.model.items,
                    &app.model.trees,
                    &app.model.devotions.constellations,
                );
                assert!(
                    report.violations.iter().any(|v| v.domain == domain),
                    "{selector}: {domain} was not frozen: {report:?}"
                );
            }
        }
    }

    #[test]
    fn selector_policy_compiled_addons_and_mixed_scopes() {
        let (app, baseline) = selector_fixture();
        for selector in [
            "components,augments",
            "base:Head,component:Head,augment:Chest",
        ] {
            let policy = compile_product_policy(
                &UserPolicy::default(),
                Some(selector),
                &baseline,
                &app.model,
            )
            .unwrap();
            for slot in gd_model::items::SLOTS {
                for part in EQUIPMENT_PARTS {
                    if part == MutablePart::RelicBonus && *slot != Slot::Relic {
                        continue;
                    }
                    let allowed = if selector == "components,augments" {
                        matches!(part, MutablePart::Components | MutablePart::Augments)
                    } else {
                        (*slot == Slot::Head
                            && matches!(part, MutablePart::Base | MutablePart::Components))
                            || (*slot == Slot::Chest && part == MutablePart::Augments)
                    };
                    let mut candidate = baseline.clone();
                    mutate_layer(&mut candidate, part, *slot);
                    assert_policy_accepts(
                        &app,
                        &policy,
                        &candidate,
                        allowed,
                        &format!("{selector}: {part:?}:{slot:?}"),
                    );
                }
            }
        }
    }

    #[test]
    fn selector_policy_compiled_stricter_locks_survive() {
        let (app, baseline) = selector_fixture();
        let mut inline = UserPolicy::default();
        for slot in [Slot::Head, Slot::Relic] {
            inline.gear.slots.insert(
                slot.name().into(),
                gd_model::build_policy::SlotGearPolicy {
                    base: SlotBaseState::Frozen,
                    ..Default::default()
                },
            );
        }
        for selector in [
            "component:Head",
            "augment:Head",
            "base:Head,component:Head",
            "relic-bonus:Relic",
        ] {
            let policy =
                compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
            for (part, slot) in [
                (MutablePart::Base, Slot::Head),
                (MutablePart::Components, Slot::Head),
                (MutablePart::Augments, Slot::Head),
                (MutablePart::RelicBonus, Slot::Relic),
            ] {
                let mut candidate = baseline.clone();
                mutate_layer(&mut candidate, part, slot);
                assert_policy_accepts(&app, &policy, &candidate, false, selector);
            }
        }
        let mut inline = UserPolicy::default();
        inline.components.frozen.push("Head".into());
        inline.augments.frozen.push("Chest".into());
        inline.skills.frozen_to_baseline = true;
        inline.devotions.frozen_to_baseline = true;
        inline.attributes = build_policy::AttributePolicy::FrozenToBaseline;
        inline.change_budgets.max_gear_base_changes = Some(0);
        let selector = "component:Head,augment:Chest,skills,devotions,attributes";
        let policy =
            compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
        let frozen = compile_product_policy(
            &UserPolicy::default(),
            Some("base:Head"),
            &baseline,
            &app.model,
        )
        .unwrap();
        assert_eq!(policy.skills, frozen.skills);
        assert_eq!(policy.devotions, frozen.devotions);
        assert_eq!(policy.attributes, frozen.attributes);
        assert_eq!(policy.change_budgets, inline.change_budgets);
        for (part, slot) in [
            (MutablePart::Components, Slot::Head),
            (MutablePart::Augments, Slot::Chest),
        ] {
            let mut candidate = baseline.clone();
            mutate_layer(&mut candidate, part, slot);
            assert_policy_accepts(&app, &policy, &candidate, false, selector);
        }
    }

    #[test]
    fn selector_policy_compiled_broad_and_expanded_addons_are_equivalent() {
        let (app, baseline) = selector_fixture();
        for broad in [
            "components",
            "augments",
            "components,augments",
            "ascended",
            "components,augments,ascended",
        ] {
            let expanded = broad
                .split(',')
                .flat_map(|part| {
                    gd_model::items::SLOTS
                        .iter()
                        .map(move |slot| format!("{part}:{}", slot.name()))
                })
                .collect::<Vec<_>>()
                .join(",");
            let broad_policy =
                compile_product_policy(&UserPolicy::default(), Some(broad), &baseline, &app.model)
                    .unwrap();
            let expanded_policy = compile_product_policy(
                &UserPolicy::default(),
                Some(&expanded),
                &baseline,
                &app.model,
            )
            .unwrap();
            assert_eq!(broad_policy, expanded_policy, "{broad}");
        }
    }

    #[test]
    fn selector_policy_case_insensitive_whole_slot_locks() {
        let (app, baseline) = selector_fixture();
        for (name, slot, selectors) in [
            (
                "head",
                Slot::Head,
                vec!["component:Head", "augment:Head", "components", "augments"],
            ),
            ("hEaD", Slot::Head, vec!["component:Head", "augment:Head"]),
            ("rElIc", Slot::Relic, vec!["relic-bonus:Relic"]),
        ] {
            let mut inline = UserPolicy::default();
            inline.gear.slots.insert(
                name.into(),
                build_policy::SlotGearPolicy {
                    base: SlotBaseState::Frozen,
                    ..Default::default()
                },
            );
            for selector in selectors {
                let policy =
                    compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
                for part in [
                    MutablePart::Components,
                    MutablePart::Augments,
                    MutablePart::RelicBonus,
                ] {
                    if part == MutablePart::RelicBonus && slot != Slot::Relic {
                        continue;
                    }
                    let mut candidate = baseline.clone();
                    mutate_layer(&mut candidate, part, slot);
                    assert_policy_accepts(&app, &policy, &candidate, false, selector);
                }
            }
        }
    }

    #[test]
    fn selector_policy_broad_preserves_canonical_whole_slot_lock() {
        let (app, baseline) = selector_fixture();
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            "Head".into(),
            build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
        for selector in ["components", "augments"] {
            let policy =
                compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
            let mut candidate = baseline.clone();
            mutate_layer(
                &mut candidate,
                if selector == "components" {
                    MutablePart::Components
                } else {
                    MutablePart::Augments
                },
                Slot::Head,
            );
            assert_policy_accepts(&app, &policy, &candidate, false, selector);
        }
    }

    #[test]
    fn selector_policy_reversed_classes_preserve_mastery_ranks() {
        let (app, mut baseline) = selector_fixture();
        baseline.classes = [2, 1];
        baseline.mastery = [12, 32];
        let policy = compile_product_policy(
            &UserPolicy::default(),
            Some("component:Head"),
            &baseline,
            &app.model,
        )
        .unwrap();
        assert_policy_accepts(&app, &policy, &baseline, true, "reversed classes");
        for i in 0..2 {
            let mut candidate = baseline.clone();
            candidate.mastery[i] += 1;
            assert_policy_accepts(&app, &policy, &candidate, false, "changed mastery");
        }
    }

    #[test]
    fn selector_policy_slot_names_fail_closed_and_identical_aliases_coalesce() {
        let (app, baseline) = selector_fixture();
        for selector in ["components", "component:Head"] {
            let mut inline = UserPolicy::default();
            inline
                .gear
                .slots
                .insert("unknown".into(), Default::default());
            assert!(
                compile_product_policy(&inline, Some(selector), &baseline, &app.model)
                    .unwrap_err()
                    .to_string()
                    .contains("unknown policy gear slot")
            );
            inline.gear.slots.clear();
            inline.gear.slots.insert(
                "Head".into(),
                build_policy::SlotGearPolicy {
                    base: SlotBaseState::Frozen,
                    ..Default::default()
                },
            );
            inline.gear.slots.insert("head".into(), Default::default());
            assert!(
                compile_product_policy(&inline, Some(selector), &baseline, &app.model)
                    .unwrap_err()
                    .to_string()
                    .contains("conflicting policy aliases")
            );
            inline
                .gear
                .slots
                .insert("head".into(), inline.gear.slots["Head"].clone());
            let policy =
                compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
            let mut candidate = baseline.clone();
            mutate_layer(&mut candidate, MutablePart::Components, Slot::Head);
            assert_policy_accepts(&app, &policy, &candidate, false, "identical aliases");
        }
    }

    #[test]
    fn selector_policy_mixed_case_parts_and_required_item_survive() {
        let (app, baseline) = selector_fixture();
        for part in [
            MutablePart::Prefix,
            MutablePart::Suffix,
            MutablePart::Ascended,
            MutablePart::RelicBonus,
        ] {
            let slot = if part == MutablePart::RelicBonus {
                Slot::Relic
            } else {
                Slot::Head
            };
            let mut requested = build_policy::SlotGearPolicy::default();
            match part {
                MutablePart::Prefix => requested.prefix = SlotPartState::Frozen,
                MutablePart::Suffix => requested.suffix = SlotPartState::Frozen,
                MutablePart::Ascended => requested.ascended = SlotPartState::Frozen,
                MutablePart::RelicBonus => requested.relic_bonus = SlotPartState::Frozen,
                _ => unreachable!(),
            }
            let mut inline = UserPolicy::default();
            inline
                .gear
                .slots
                .insert(slot.name().to_ascii_lowercase(), requested);
            let selector = format!("{}:{}", part.name(), slot.name());
            let policy =
                compile_product_policy(&inline, Some(&selector), &baseline, &app.model).unwrap();
            let mut candidate = baseline.clone();
            mutate_layer(&mut candidate, part, slot);
            assert_policy_accepts(&app, &policy, &candidate, false, &selector);
        }
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            "hEaD".into(),
            build_policy::SlotGearPolicy {
                required: baseline.gear.items.get(&Slot::Head).cloned(),
                ..Default::default()
            },
        );
        for selector in ["base:Head", "gear"] {
            let policy =
                compile_product_policy(&inline, Some(selector), &baseline, &app.model).unwrap();
            assert_policy_accepts(&app, &policy, &baseline, true, selector);
            let mut candidate = baseline.clone();
            mutate_layer(&mut candidate, MutablePart::Base, Slot::Head);
            assert_policy_accepts(&app, &policy, &candidate, false, selector);
        }
    }

    #[test]
    fn selector_policy_restricted_broad_expansion_and_dto_round_trip() {
        let (app, baseline) = selector_fixture();
        for base in [
            SlotBaseState::Frozen,
            SlotBaseState::BaseFrozen,
            SlotBaseState::BaseAndOrdinaryAffixesFrozen,
        ] {
            let mut inline = UserPolicy::default();
            inline.gear.slots.insert(
                "hEaD".into(),
                build_policy::SlotGearPolicy {
                    base,
                    required: baseline.gear.items.get(&Slot::Head).cloned(),
                    ..Default::default()
                },
            );
            inline.components.frozen.push("Chest".into());
            inline.augments.frozen.push("Feet".into());
            for broad in [
                "components",
                "augments",
                "components,augments",
                "ascended",
                "components,augments,ascended",
            ] {
                let expanded = broad
                    .split(',')
                    .flat_map(|part| {
                        gd_model::items::SLOTS
                            .iter()
                            .map(move |slot| format!("{part}:{}", slot.name()))
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let expected =
                    compile_product_policy(&inline, Some(broad), &baseline, &app.model).unwrap();
                let expanded_policy =
                    compile_product_policy(&inline, Some(&expanded), &baseline, &app.model)
                        .unwrap();
                assert_eq!(expected, expanded_policy, "{broad}, {base:?}");
                let selection = build_policy::parse_only_selectors(broad).unwrap();
                let dto = compose_selector_policy(&inline, &selection, &baseline).unwrap();
                let decoded: UserPolicy =
                    serde_json::from_str(&serde_json::to_string(&dto).unwrap()).unwrap();
                let round_trip =
                    compile_product_policy(&decoded, None, &baseline, &app.model).unwrap();
                assert_eq!(expected, round_trip, "DTO round trip: {broad}");
                assert_policy_accepts(&app, &expected, &baseline, true, broad);
                for part in [MutablePart::Base, MutablePart::Prefix, MutablePart::Suffix] {
                    let mut candidate = baseline.clone();
                    mutate_layer(&mut candidate, part, Slot::Head);
                    assert_policy_accepts(&app, &expected, &candidate, false, broad);
                }
            }
        }
    }

    #[test]
    fn selector_policy_freezes_every_unselected_slot() {
        let selection = build_policy::parse_only_selectors("base:head").unwrap();
        let policy =
            compose_selector_policy(&UserPolicy::default(), &selection, &Build::default()).unwrap();
        assert_eq!(policy.gear.slots["Head"].base, SlotBaseState::Free);
        assert_eq!(policy.gear.slots["Chest"].base, SlotBaseState::BaseFrozen);
        assert!(policy.components.frozen.iter().any(|slot| slot == "Chest"));
    }

    #[test]
    fn selector_policy_preserves_whole_slot_freeze_for_each_selected_layer() {
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            "Head".to_string(),
            gd_model::build_policy::SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );

        for selector in ["base:Head", "component:Head", "ascended:Head"] {
            let selection = build_policy::parse_only_selectors(selector).unwrap();
            let policy = compose_selector_policy(&inline, &selection, &Build::default()).unwrap();
            let head = &policy.gear.slots["Head"];
            assert_eq!(head.base, SlotBaseState::Frozen, "selector {selector}");
            assert!(
                policy.components.frozen.iter().any(|slot| slot == "Head"),
                "selector {selector}"
            );
            assert!(
                policy.augments.frozen.iter().any(|slot| slot == "Head"),
                "selector {selector}"
            );
        }
    }

    #[test]
    fn selector_policy_preserves_granular_layer_freezes() {
        let mut inline = UserPolicy::default();
        inline.gear.slots.insert(
            "Head".to_string(),
            gd_model::build_policy::SlotGearPolicy {
                prefix: SlotPartState::Frozen,
                ascended: SlotPartState::Frozen,
                ..Default::default()
            },
        );
        let selection =
            build_policy::parse_only_selectors("base:Head,prefix:Head,ascended:Head").unwrap();
        let policy = compose_selector_policy(&inline, &selection, &Build::default()).unwrap();
        let head = &policy.gear.slots["Head"];
        assert_eq!(head.base, SlotBaseState::Free);
        assert_eq!(head.prefix, SlotPartState::Frozen);
        assert_eq!(head.ascended, SlotPartState::Frozen);
        assert_eq!(head.suffix, SlotPartState::Frozen);
        assert_eq!(head.relic_bonus, SlotPartState::Frozen);
    }

    #[test]
    fn canceled_status_is_distinct_from_completed() {
        assert_ne!(ProductRunStatus::Canceled, ProductRunStatus::Completed);
    }

    #[test]
    fn global_budget_split_preserves_every_evaluation() {
        let split = gd_search::diverse::allocate_chain_budget(101, 5);
        assert_eq!(split, vec![21, 20, 20, 20, 20]);
        assert_eq!(split.iter().sum::<u64>(), 101);
    }

    #[test]
    fn candidate_provenance_round_trips_for_product_selection() {
        let candidate = CandidateBuild::new(Build::default());
        let encoded = serde_json::to_string(&candidate.provenance()).unwrap();
        let decoded: CandidateProvenance = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, candidate.provenance());
    }

    fn owned_envelope() -> String {
        use gd_model::inventory::{InventorySource, OwnedItemInstance};
        let mut snapshot = InventorySnapshot::default();
        snapshot.add_source("player.gdc", "resolved-save");
        for (index, path) in [
            "records/items/gearhead/tiny_head.dbr",
            "records/items/gearhead/tiny_head_better.dbr",
        ]
        .into_iter()
        .enumerate()
        {
            snapshot.items.push(OwnedItemInstance::from_save(
                &gd_model::save::SaveItem {
                    base_name: path.into(),
                    stack_size: 1,
                    ..Default::default()
                },
                InventorySource::SaveInventory {
                    save_sha256: "resolved-save".into(),
                    bag: 0,
                    index,
                },
            ));
        }
        serde_json::to_string(&snapshot.to_envelope()).unwrap()
    }

    #[test]
    fn owned_worker_uses_one_snapshot_for_result_metadata_and_provenance() {
        let app = tiny_application();
        let raw = owned_envelope();
        let hash = gd_data::provenance::sha256_hex(raw.as_bytes());
        let mut request = tiny_request();
        request.timeout = std::time::Duration::from_secs(10);
        request.roll_mode = RollMode::Imported;
        request.owned = Some(OwnedSources {
            envelope_path: Some("inventory.json".into()),
            // The same input supplied twice still has only one byte read.
            gdia: Some("inventory.json".into()),
            ..Default::default()
        });
        let imported = serde_json::json!({
            "source_fingerprints": {"player.gdc": "stale-import"},
            "owned_sources": {"source_fingerprints": {"player.gdc": "stale-caller"}},
            "save_path": "historical/player.gdc",
        });
        request.source_metadata = Some(imported.clone());
        let mut reads = 0;
        let result = app
            .run_product_with_reader(
                request,
                Arc::new(AtomicBool::new(false)),
                None,
                &mut |path| {
                    assert_eq!(path, std::path::Path::new("inventory.json"));
                    reads += 1;
                    // A second read would observe changed/invalid content.
                    Ok(if reads == 1 {
                        raw.as_bytes().to_vec()
                    } else {
                        b"changed".to_vec()
                    })
                },
            )
            .unwrap();
        assert_eq!(reads, 1);
        assert_eq!(result.status, ProductRunStatus::Completed);
        let fingerprints = &result.product_assumptions.source_fingerprints;
        assert_eq!(fingerprints["player.gdc"], "resolved-save");
        assert_eq!(fingerprints["gdia-export.json"], hash);
        assert_eq!(
            &result.baseline.provenance.source_fingerprints,
            fingerprints
        );
        for alternative in &result.alternatives {
            assert_eq!(
                &alternative.inspection.provenance.source_fingerprints,
                fingerprints
            );
        }
        let file = result.file.unwrap();
        let metadata = file.source.as_ref().unwrap();
        assert_eq!(metadata["character"], imported);
        assert_eq!(
            metadata["owned_sources"]["inventory_report"]["input_sources"],
            2
        );
        assert_eq!(metadata["owned_sources"]["inventory_report"]["items"], 2);
        assert_eq!(
            metadata["owned_sources"]["inventory_report"]["deduplicated"],
            2
        );
        assert_eq!(
            metadata["owned_sources"]["inventory_report"]["source_fingerprints"],
            fingerprints.len()
        );
        assert_eq!(
            metadata["owned_sources"]["source_fingerprints"],
            serde_json::to_value(fingerprints).unwrap()
        );
        assert_eq!(
            metadata["owned_sources"]["envelope"]["content_sha256"],
            hash
        );
        assert_eq!(file.product.as_ref().unwrap()["source"], *metadata);
        let decoded: gd_search::archive::ImprovementFile =
            serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(decoded.source, file.source);
    }

    #[test]
    fn owned_envelope_conflict_fails_before_any_io() {
        let app = tiny_application();
        let sources = OwnedSources {
            envelope: Some(owned_envelope()),
            envelope_path: Some("inventory.json".into()),
            ..Default::default()
        };
        let error = sources
            .resolve_with_reader(&app.model, &mut |_| {
                panic!("conflicting input must not read")
            })
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("both envelope JSON and envelope_path")
        );
        let serialized = serde_json::to_value(sources).unwrap();
        assert!(
            serialized.get("envelope_path").is_none(),
            "application-only path must not alter serialized source DTO"
        );
    }

    #[test]
    fn owned_inline_envelope_has_no_file_reads_and_retains_fingerprint() {
        let app = tiny_application();
        let sources = OwnedSources {
            envelope: Some(owned_envelope()),
            ..Default::default()
        };
        let resolved = sources
            .resolve_with_reader(&app.model, &mut |_| panic!("inline input must not read"))
            .unwrap();
        assert_eq!(
            resolved.snapshot.source_fingerprints["player.gdc"],
            "resolved-save"
        );
        assert!(resolved.metadata["envelope"]["path"].is_null());
    }

    #[test]
    fn owned_source_errors_fail_closed_with_source_context() {
        let app = tiny_application();
        for sources in [
            OwnedSources {
                envelope_path: Some("missing.json".into()),
                ..Default::default()
            },
            OwnedSources {
                player: Some("missing.gdc".into()),
                ..Default::default()
            },
            OwnedSources {
                transfers: vec!["missing.gst".into()],
                ..Default::default()
            },
            OwnedSources {
                gdia: Some("missing-gdia.json".into()),
                ..Default::default()
            },
        ] {
            let mut reads = 0;
            let error = sources
                .resolve_with_reader(&app.model, &mut |_| {
                    reads += 1;
                    Err(std::io::Error::from(std::io::ErrorKind::NotFound))
                })
                .err()
                .unwrap();
            assert_eq!(reads, 1);
            assert!(error.to_string().contains("missing"));
            let mut reads = 0;
            assert!(
                sources
                    .resolve_with_reader(&app.model, &mut |_| {
                        reads += 1;
                        Ok(b"invalid content".to_vec())
                    })
                    .is_err()
            );
            assert_eq!(reads, 1);
        }
    }

    #[test]
    fn owned_save_is_read_once_and_metadata_hashes_parsed_bytes() {
        let app = tiny_application();
        let bytes = include_bytes!("../../../fixtures/import/owner_60420b38.gdc");
        let sources = OwnedSources {
            player: Some("player.gdc".into()),
            ..Default::default()
        };
        let mut reads = 0;
        let resolved = sources
            .resolve_with_reader(&app.model, &mut |_| {
                reads += 1;
                assert_eq!(reads, 1);
                Ok(bytes.to_vec())
            })
            .unwrap();
        assert_eq!(reads, 1);
        assert_eq!(
            resolved.snapshot.source_fingerprints["player.gdc"],
            gd_data::provenance::sha256_hex(bytes)
        );
        assert_eq!(
            resolved.metadata["source_fingerprints"],
            serde_json::to_value(&resolved.snapshot.source_fingerprints).unwrap()
        );
        assert_eq!(
            resolved.metadata["inventory_report"]["items"],
            resolved.snapshot.items.len()
        );
    }

    #[test]
    fn owned_worker_surfaces_read_failure_through_operation_handle() {
        let app = tiny_application();
        let mut request = tiny_request();
        request.roll_mode = RollMode::Imported;
        request.owned = Some(OwnedSources {
            envelope_path: Some("/nonexistent-gdmm-owned-source/inventory.json".into()),
            ..Default::default()
        });
        let operation = app.start_product_improve(request).unwrap();
        let error = operation.join().err().unwrap();
        assert!(error.to_string().contains("reading inventory envelope"));
        assert!(!app.busy.load(Ordering::Acquire));
    }

    #[test]
    fn product_operation_preserves_identity_metadata_and_cancel_status() {
        let app = tiny_application();
        let mut initial_request = tiny_request();
        initial_request.source_metadata = Some(serde_json::json!({"kind": "typed-source"}));
        initial_request.policy_metadata = Some(serde_json::json!({
            "gear": {"legacy_locks": ["Head"]}
        }));
        let result = app
            .improve_product(initial_request)
            .expect("tiny product improve");
        assert_eq!(result.status, ProductRunStatus::Completed);
        assert_eq!(
            result.front.baseline.hash,
            result.baseline.canonical_build_hash
        );
        assert!(
            !result.alternatives.is_empty(),
            "tiny model must retain an alternative"
        );
        let projection = result
            .front
            .baseline
            .point
            .frontier
            .expect("selected projection");
        assert_eq!(projection.schema.axes().len(), 2);
        assert!(result.baseline.survival.outcomes.len() >= 6);
        assert!(result.baseline.constraint.energy.sustained_cost_per_sec >= 0.0);
        assert!(result.baseline.constraint.burst_deficit >= 0.0);
        assert!(result.baseline.constraint.recovery_deficit >= 0.0);
        assert_eq!(
            result.work.search_evals,
            result
                .chains
                .iter()
                .map(|chain| chain.candidate_evals)
                .sum::<u64>()
        );
        assert_eq!(
            result.work.search.full_evaluator_requests,
            result
                .chains
                .iter()
                .map(|chain| chain.work.full_evaluator_requests)
                .sum::<u64>()
        );
        assert_eq!(result.work.baseline_evals, 2);
        assert_eq!(
            result.work.total_evaluator_requests,
            result.work.total.full_evaluator_requests
        );
        for alternative in &result.alternatives {
            let entry = result
                .front
                .ordered_candidates()
                .into_iter()
                .find(|entry| entry.hash == alternative.identity_hash)
                .expect("alternative retained in front");
            let survival_axis = entry
                .point
                .frontier
                .as_ref()
                .and_then(|projection| {
                    projection
                        .schema
                        .axes()
                        .iter()
                        .position(|axis| axis.metric == FrontierMetric::Survival)
                        .map(|index| projection.values[index])
                })
                .expect("survival plot coordinate");
            assert_eq!(
                survival_axis,
                alternative.inspection.metrics.selected_encounter_survival
            );
        }
        let file = result.file.expect("serialized product front");
        let product = file.product.as_ref().expect("product metadata");
        assert_eq!(product["accounting_version"], 2);
        assert_eq!(product["assumptions"]["encounter"], "sustained-boss");
        assert!(product["named_recommendations"].is_array());
        assert_eq!(product["requested_evals"], 50);
        assert_eq!(product["search_budget_evals"], 50);
        assert_eq!(
            product["search_actual_evals"].as_u64(),
            Some(result.work.search_evals)
        );
        assert_eq!(
            product["total_evaluator_requests"].as_u64(),
            Some(result.work.total_evaluator_requests)
        );
        let first_chain = &result.chains[0];
        assert_eq!(product["chains"][0]["evals"], first_chain.evals);
        assert_eq!(
            product["chains"][0]["candidate_evals"],
            first_chain.candidate_evals
        );
        assert_eq!(
            product["chains"][0]["full_evaluator_requests"],
            first_chain.work.full_evaluator_requests
        );
        assert_eq!(product["work"]["baseline_evals"], 2);
        assert_eq!(
            file.source,
            Some(serde_json::json!({"kind": "typed-source"}))
        );
        assert_eq!(
            file.policy,
            Some(serde_json::json!({"gear": {"legacy_locks": ["Head"]}}))
        );
        assert_eq!(
            product["alternatives"].as_array().unwrap().len(),
            result.alternatives.len()
        );
        assert!(product["work"]["total_evals"].as_u64().is_some());
        let round_trip: gd_search::archive::ImprovementFile =
            serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(round_trip.product, file.product);

        let mut request = tiny_request();
        request.timeout = std::time::Duration::from_secs(5);
        request.budget_evals = Some(100);
        let operation = app
            .start_product_improve(request)
            .expect("start tiny product improve");
        operation.cancel();
        let canceled = operation.join().expect("canceled product improve");
        assert_eq!(canceled.status, ProductRunStatus::Canceled);
        assert!(canceled.file.is_none());
        assert!(canceled.alternatives.is_empty());
    }

    #[test]
    fn explicit_execution_profile_is_normalized_to_one_session_context() {
        let app = tiny_application();
        let mut request = tiny_request();
        request.context.execution =
            Some(gd_model::execution::ExecutionProfile::preset("practical").unwrap());
        app.improve_product(request)
            .expect("explicit execution profile remains session-valid");
    }
}
