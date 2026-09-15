//! Typed application boundary for native and command-line front ends.
//!
//! This crate owns filesystem/model orchestration only. Evaluation, policy,
//! legality, confidence, and search remain in their existing crates.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};

pub mod import;
pub mod parser;
pub mod product;
pub use import::{character_spec, import_save_spec};
pub use parser::parse_build_spec;
pub use product::{
    OwnedSources, ProductAlternative, ProductImproveRequest, ProductImproveResult,
    ProductInspection, ProductOperationHandle, ProductPlotMetrics, ProductRunStatus,
    ProductTelemetry,
};

/// One loaded typed game model. The owner retains the store because its
/// provenance is the source of the evaluator data identity.
pub struct LoadedModel {
    pub store: gd_model::store::Store,
    pub vocab: gd_model::vocab::StatVocab,
    pub trees: Vec<gd_model::skills::ClassTree>,
    pub items: gd_model::items::ItemDb,
    pub devotions: gd_model::devotions::DevotionDb,
}

impl LoadedModel {
    pub fn data_fingerprint(&self) -> u64 {
        gd_evaluator::hashes::hash_str(0, &self.store.provenance.fingerprint())
    }
}

/// Load the typed model without writing to stdout. Presentation layers decide
/// how to render provenance and timing.
pub fn load_model(game_dir: &Path) -> Result<LoadedModel> {
    load_model_with_cache(game_dir, &gd_model::store_cache::CacheConfig::from_env())
}

pub fn load_model_with_cache(
    game_dir: &Path,
    cache: &gd_model::store_cache::CacheConfig,
) -> Result<LoadedModel> {
    let store = gd_model::store::load_store_cfg(game_dir, true, cache)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    #[cfg(debug_assertions)]
    gd_model::audit::reject_unknown(&store).map_err(anyhow::Error::msg)?;
    #[cfg(not(debug_assertions))]
    if std::env::var("GDMM_AUDIT_FIELDS").is_ok() {
        warn_unknown_fields(&store);
    }
    Ok(LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    })
}

#[cfg(not(debug_assertions))]
fn warn_unknown_fields(store: &gd_model::store::Store) {
    let audit = gd_model::audit::audit_fields(store);
    let mut warned = 0usize;
    for (field, (support, records, _)) in &audit.fields {
        if !matches!(
            support,
            gd_data::coverage::FieldSupport::Unsupported
                | gd_data::coverage::FieldSupport::Unclassified
        ) {
            continue;
        }
        warned += 1;
        if warned > 100 {
            continue;
        }
        let pairs = if *support == gd_data::coverage::FieldSupport::Unsupported {
            &audit.debt_records
        } else {
            &audit.unknown_records
        };
        eprintln!(
            "warning: unknown field {field} on {records} records, e.g. [{}]",
            pairs
                .iter()
                .filter(|(_, candidate)| candidate == field)
                .take(3)
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if warned > 100 {
        eprintln!(
            "warning: ... and {} more unknown fields (see `gdmm coverage`)",
            warned - 100
        );
    }
}

/// Parsed save plus the build-spec representation used by the existing build
/// and improve paths. The spec remains JSON for compatibility with CLI files.
#[derive(Debug, Clone)]
pub struct SaveImport {
    pub character: gd_model::save::SaveCharacter,
    pub spec: serde_json::Value,
    pub data_fingerprint: String,
    pub game_version: String,
}

/// Parse one save and retain its exact source identity. Build-spec shaping is
/// intentionally delegated to the existing CLI-compatible JSON contract by
/// the caller until the full parser is moved behind this boundary.
pub fn parse_save(data: &[u8]) -> Result<gd_model::save::SaveCharacter> {
    gd_model::save::parse_save(data).map_err(anyhow::Error::msg)
}

/// Collect and checked-merge save, transfer-stash, and GDIA sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryBuildReport {
    pub input_sources: usize,
    pub source_fingerprints: usize,
    pub items: usize,
    pub unresolved: usize,
    pub deduplicated: usize,
}

pub fn collect_inventory(
    player: Option<&Path>,
    transfers: &[PathBuf],
    gdia: Option<&Path>,
    items: Option<&gd_model::items::ItemDb>,
) -> Result<(gd_model::inventory::InventorySnapshot, InventoryBuildReport)> {
    use gd_data::provenance::sha256_hex;
    use gd_model::inventory::InventorySnapshot;
    if player.is_none() && transfers.is_empty() && gdia.is_none() {
        bail!("inventory-build requires at least one source");
    }
    let mut snapshots = Vec::new();
    if let Some(path) = player {
        let data = std::fs::read(path)
            .with_context(|| format!("reading player save {}", path.display()))?;
        let save =
            parse_save(&data).with_context(|| format!("parsing player save {}", path.display()))?;
        snapshots.push(InventorySnapshot::from_save(&save, sha256_hex(&data)));
    }
    for path in transfers {
        let data = std::fs::read(path)
            .with_context(|| format!("reading transfer stash {}", path.display()))?;
        let stash = gd_model::transfer::parse_transfer(&data)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("parsing transfer stash {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("transfer path has no UTF-8 file name"))?;
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("gst") | Some("dst") | Some("cst")
        ) {
            bail!(
                "transfer input {} must have a .gst, .dst, or .cst extension",
                path.display()
            );
        }
        snapshots.push(InventorySnapshot::from_transfer(
            &stash,
            sha256_hex(&data),
            name,
        ));
    }
    if let Some(path) = gdia {
        let data = std::fs::read(path)
            .with_context(|| format!("reading GDIA export {}", path.display()))?;
        let items = items.ok_or_else(|| anyhow::anyhow!("GDIA input requires --game-dir"))?;
        let raw = std::str::from_utf8(&data)
            .with_context(|| format!("GDIA export {} is not UTF-8 JSON", path.display()))?;
        let pool = gd_search::item_pool::resolve_physical_pool(raw, items).map_err(|error| {
            anyhow::anyhow!("resolving GDIA export {}: {error}", path.display())
        })?;
        let mut snapshot = pool.into_inventory_snapshot();
        snapshot.add_source("gdia-export.json", sha256_hex(&data));
        snapshots.push(snapshot);
    }
    let mut merged = InventorySnapshot::default();
    let mut deduplicated = 0;
    for snapshot in snapshots {
        let report = merged
            .try_extend(&snapshot)
            .map_err(|error| anyhow::anyhow!("merging inventory sources: {error}"))?;
        deduplicated += report.deduplicated_instance_ids.len();
    }
    Ok((
        merged.clone(),
        InventoryBuildReport {
            input_sources: usize::from(player.is_some())
                + transfers.len()
                + usize::from(gdia.is_some()),
            source_fingerprints: merged.source_fingerprints.len(),
            items: merged.items.len(),
            unresolved: merged.unresolved.len(),
            deduplicated,
        },
    ))
}

/// A typed improve request. The caller supplies the already compiled policy
/// and search configuration, so this boundary cannot invent policy semantics.
pub struct ImproveRequest {
    pub build: gd_model::build_spec::Build,
    pub roll_mode: gd_model::rolls::RollMode,
    pub context: gd_session::SessionContext,
    pub policy: Option<gd_model::build_policy::CompiledBuildPolicy>,
    pub config: gd_search::search::SearchConfig,
    pub options: gd_session::ImproveOptions,
}

pub struct ImproveResult {
    pub baseline: gd_evaluator::build::BuildResult,
    pub baseline_confidence: gd_evaluator::confidence::ConfidenceReport,
    pub assumptions: gd_session::SessionAssumptions,
    pub outcome: gd_search::search::SearchOutcome,
    pub alternatives: Vec<ImprovementAlternative>,
    pub cancelled: bool,
}

/// One retained search result with the existing detail needed by a GUI.
/// Candidate provenance is present only when the owned search path produced
/// an exact physical sidecar; structural builds remain valid hypothetical
/// alternatives.
pub struct ImprovementAlternative {
    pub objective: f32,
    pub build: gd_model::build_spec::Build,
    pub result: gd_evaluator::build::BuildResult,
    pub survival: Option<gd_survival::SurvivalScores>,
    pub delta: gd_search::delta::ActionableDelta,
    pub confidence: gd_evaluator::confidence::ConfidenceReport,
    pub candidate: Option<gd_model::build_spec::CandidateBuild>,
    pub provenance: Option<gd_model::build_spec::CandidateProvenance>,
}

/// A standard-library worker for GUI callers. It owns the model and session
/// for the operation, while the handle owns only control and observations.
pub struct OperationHandle {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<gd_search::search::SearchTelemetry>>>,
    join: Option<JoinHandle<Result<ImproveResult>>>,
}

impl OperationHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn progress(&self) -> Option<gd_search::search::SearchTelemetry> {
        self.progress.lock().ok().and_then(|value| value.clone())
    }
    pub fn try_join(&mut self) -> Option<Result<ImproveResult>> {
        if self.join.as_ref().is_some_and(|join| join.is_finished()) {
            return self.join.take().map(|join| {
                join.join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("improve worker panicked")))
            });
        }
        None
    }
    pub fn join(mut self) -> Result<ImproveResult> {
        self.join
            .take()
            .expect("operation already joined")
            .join()
            .map_err(|_| anyhow::anyhow!("improve worker panicked"))?
    }
}

pub struct Application {
    model: Arc<LoadedModel>,
    busy: Arc<AtomicBool>,
}

impl Application {
    pub fn new(model: LoadedModel) -> Self {
        Self {
            model: Arc::new(model),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn model(&self) -> &LoadedModel {
        &self.model
    }

    pub fn improve(&self, request: ImproveRequest) -> Result<ImproveResult> {
        let busy = Arc::clone(&self.busy);
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(anyhow::anyhow!("an improve operation is already running"));
        }
        let result = self.improve_with_control(request, Arc::new(AtomicBool::new(false)), None);
        busy.store(false, Ordering::Release);
        result
    }

    pub fn start_improve(&self, request: ImproveRequest) -> OperationHandle {
        let busy = Arc::clone(&self.busy);
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(None));
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            let join = std::thread::spawn(|| {
                Err(anyhow::anyhow!("an improve operation is already running"))
            });
            return OperationHandle {
                cancel,
                progress,
                join: Some(join),
            };
        }
        let worker_cancel = Arc::clone(&cancel);
        let worker_progress = Arc::clone(&progress);
        let model = Arc::clone(&self.model);
        let join = std::thread::spawn(move || {
            let application = Application {
                model,
                busy: Arc::new(AtomicBool::new(false)),
            };
            let result =
                application.improve_with_control(request, worker_cancel, Some(worker_progress));
            busy.store(false, Ordering::Release);
            result
        });
        OperationHandle {
            cancel,
            progress,
            join: Some(join),
        }
    }

    fn improve_with_control(
        &self,
        request: ImproveRequest,
        cancel: Arc<AtomicBool>,
        progress: Option<Arc<Mutex<Option<gd_search::search::SearchTelemetry>>>>,
    ) -> Result<ImproveResult> {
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
        let mut session = gd_session::EvaluationSession::new(
            &mut runtime,
            request.build,
            request.context,
            request.policy,
        )
        .map_err(anyhow::Error::msg)?;
        let baseline = session.evaluate().map_err(anyhow::Error::msg)?;
        let baseline_confidence = gd_evaluator::confidence::ConfidenceReport::new(
            gd_evaluator::confidence::build_confidence_components(
                session.runtime().evaluator(),
                session.baseline(),
                session.baseline().main_skill.as_deref(),
                &baseline,
            ),
        );
        let assumptions = session.assumptions().clone();
        let outcome = session
            .improve_with_control(
                request.config,
                request.options,
                cancel.clone(),
                progress.clone(),
            )
            .map_err(anyhow::Error::msg)?;
        let baseline_build = session.baseline().clone();
        let baseline_point = session.archive_point_for_result(&baseline_build, &baseline);
        let alternatives = outcome
            .builds
            .iter()
            .enumerate()
            .map(|(index, (objective, build, result))| {
                let point = session.archive_point_for_result(build, result);
                let confidence = gd_evaluator::confidence::ConfidenceReport::new(
                    gd_evaluator::confidence::build_confidence_components(
                        session.runtime().evaluator(),
                        build,
                        build.main_skill.as_deref(),
                        result,
                    ),
                );
                let delta = gd_search::delta::ActionableDelta::from_evaluated(
                    session.runtime().evaluator(),
                    &baseline_build,
                    &baseline,
                    baseline_point,
                    build,
                    result,
                    point,
                    assumptions.rotation.as_ref(),
                    assumptions.rotation.as_ref(),
                    baseline_build.main_skill.as_deref(),
                    build.main_skill.as_deref(),
                );
                let candidate = outcome
                    .candidate_builds_aligned
                    .get(index)
                    .cloned()
                    .flatten();
                let provenance = candidate.as_ref().map(|candidate| candidate.provenance());
                ImprovementAlternative {
                    objective: *objective,
                    build: build.clone(),
                    result: result.clone(),
                    survival: outcome.survival_scores.get(index).cloned().flatten(),
                    delta,
                    confidence,
                    candidate,
                    provenance,
                }
            })
            .collect();
        Ok(ImproveResult {
            baseline,
            baseline_confidence,
            assumptions,
            outcome,
            alternatives,
            cancelled: cancel.load(Ordering::Acquire),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_handle_cancel_is_observable_without_joining_worker() {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(None));
        let join = std::thread::spawn(|| Err(anyhow::anyhow!("synthetic stop")));
        let handle = OperationHandle {
            cancel,
            progress,
            join: Some(join),
        };
        assert!(!handle.is_cancelled());
        handle.cancel();
        assert!(handle.is_cancelled());
        assert!(handle.join().is_err());
    }

    #[test]
    fn inventory_rejects_an_empty_source_request() {
        let error = collect_inventory(None, &[], None, None).unwrap_err();
        assert!(error.to_string().contains("at least one source"));
    }
}
