//! Constrained improvement of a Grim Dawn build.
//!
//! This module owns the baseline-relative workflow. Physical inputs, allowed
//! changes, operation ownership, and result evidence have separate owners.
//! Game rules remain in gd-model, gd-evaluator, gd-rotation, and gd-survival.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use crate::Application;
use anyhow::{Context, Result, bail};
use gd_model::build_spec::CandidateBuild;
use gd_model::rolls::RollMode;
use gd_search::archive::{
    ArchiveConfig, ArchiveEntry, FrontierAxis, FrontierMetric, FrontierSchema, ImprovementFront,
};
use gd_search::search::{SearchEngine, SearchSource};
use gd_session::EvaluationSession;

mod inspection;
mod operation;
mod outcome;
mod policy;
mod recommendation;
mod request;
mod sources;
#[cfg(test)]
mod tests;

use inspection::{energy_json, make_inspection, named_recommendations, scenario_outcome_json};
pub use operation::ProductOperationHandle;
pub use outcome::{
    CompletedImprovement, ProductAlternative, ProductAssumptions, ProductError,
    ProductImproveResult, ProductInspection, ProductOutcome, ProductPlotMetrics, ProductTelemetry,
    ProductWork, UnsupportedBaselineEffect,
};
use policy::{compile_product_policy, product_config};
pub use recommendation::{
    CurrencyCost, PhysicalAvailability, PhysicalRequirement, RecommendationSummary,
};
pub use request::ProductImproveRequest;
pub use sources::{
    OwnedSources, ResolvedOwnedSources, resolve_owned_baseline_candidate,
    resolve_owned_sources_with_vault, verify_owned_sources_with_vault,
};
use sources::{character_scope_from_metadata, resolved_source_metadata};

#[derive(Clone, Copy)]
enum ProductObjective {
    Dps,
    Projection,
}

#[allow(clippy::too_many_arguments)]
fn inspect_unmodeled_action(
    evaluator: &gd_evaluator::build::Evaluator<'_>,
    candidate: CandidateBuild,
    main_skill: &str,
    reason: String,
    target: &gd_model::damage::TargetProfile,
    rotation: Option<&gd_rotation::RotationConfig>,
    survival: &gd_survival::SurvivalConfig,
    selected: &str,
    constraints: &gd_evaluator::quality::BuildConstraints,
) -> ProductInspection {
    use gd_evaluator::confidence::{
        ComponentConfidence, Confidence, ConfidenceReport, Relevance, build_confidence_components,
    };
    use gd_model::charsheet::CharConfig;

    // Evaluate the available mechanics directly. Search admission requires a
    // supported anchor and cannot produce a score for this inspection.
    let build = &candidate.build;
    let char_cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let main = Some(main_skill);
    let result = if let Some(rotation) = rotation {
        gd_rotation::evaluate_rotation_targets(
            evaluator,
            build,
            main,
            &[*target],
            &char_cfg,
            rotation,
        )
        .remove(0)
    } else {
        evaluator.evaluate_target(build, main, target, &char_cfg)
    };
    let scores =
        gd_survival::evaluate_survival(evaluator, build, main, &char_cfg, survival, rotation)
            .scores;
    let selected_encounter_survival = survival
        .index_of(selected)
        .and_then(|index| scores.outcomes.get(index))
        .map_or(0.0, |outcome| outcome.score);
    let mut components = build_confidence_components(evaluator, build, main, &result);
    components.push(ComponentConfidence::new(
        main_skill,
        "selected main action",
        Relevance::Headline,
        Confidence::Unsupported,
        reason,
    ));

    ProductInspection {
        build: build.clone(),
        canonical_build_hash: evaluator.build_hash(build),
        constraint: constraints.evaluate(&result),
        confidence: ConfidenceReport::new(components),
        provenance: candidate.provenance(),
        candidate,
        metrics: ProductPlotMetrics {
            practical_dps: result.dps_total(),
            selected_encounter_survival,
        },
        result,
        survival: scores,
    }
}

/// Compare with the original targets even when search used an attainable
/// set of floors. A baseline that already satisfies its constraints keeps
/// the ordinary DPS/survival tradeoff.
fn qualifies_for_improvement(baseline: &ProductInspection, candidate: &ProductInspection) -> bool {
    if baseline.constraint.feasible {
        return candidate.constraint.feasible;
    }
    let resistance_deltas = candidate
        .constraint
        .resistance_deficits
        .iter()
        .zip(baseline.constraint.resistance_deficits)
        .map(|(after, before)| before - after);
    let floor_deltas = candidate
        .survival
        .floor_deficits
        .iter()
        .zip(&baseline.survival.floor_deficits)
        .map(|(after, before)| before - after);
    let mut repaired = false;
    for improvement in resistance_deltas.chain(floor_deltas) {
        if improvement < 0.0 {
            return false;
        }
        repaired |= improvement > 0.0;
    }
    let before = &baseline.metrics;
    let after = &candidate.metrics;
    repaired
        || after.selected_encounter_survival > before.selected_encounter_survival
        || (after.selected_encounter_survival == before.selected_encounter_survival
            && after.practical_dps > before.practical_dps)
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

impl Application {
    fn run_product(
        &self,
        request: ProductImproveRequest,
        vault_path: Option<&std::path::Path>,
        cancel: Arc<AtomicBool>,
        progress: Option<Arc<Mutex<Option<ProductTelemetry>>>>,
    ) -> Result<ProductImproveResult> {
        self.run_product_with_reader(request, vault_path, cancel, progress, &mut |path| {
            std::fs::read(path)
        })
    }

    /// Inspect a single build directly without running search or blocking on
    /// unsupported headline mechanics. Returns the complete sheet, survival,
    /// constraint, and itemized confidence report so interactive planners can
    /// diagnose partially modeled characters (such as Thermite Mine builds).
    pub fn inspect_build(&self, request: &ProductImproveRequest) -> Result<ProductInspection> {
        self.inspect_build_with_reader(request, &mut |path| std::fs::read(path))
    }

    pub fn inspect_build_with_reader(
        &self,
        request: &ProductImproveRequest,
        read: &mut impl FnMut(&std::path::Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<ProductInspection> {
        let (char_hardcore, char_mod) =
            character_scope_from_metadata(request.source_metadata.as_ref());
        let resolved = request
            .owned
            .as_ref()
            .map(|sources| {
                sources.resolve_with_reader(&self.model, char_hardcore, char_mod.as_deref(), read)
            })
            .transpose()?;
        let source = resolved.as_ref().map(|resolved| &resolved.snapshot);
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
        let main_skill = request
            .build
            .main_skill
            .clone()
            .ok_or_else(|| anyhow::anyhow!("build inspection requires build.main_skill"))?;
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
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0)
                .map_err(anyhow::Error::msg)?,
            FrontierAxis::new(FrontierMetric::Survival, true, 3.0).map_err(anyhow::Error::msg)?,
        ])
        .map_err(anyhow::Error::msg)?;
        let search_source = source
            .as_ref()
            .map_or(SearchSource::Hypothetical, |snapshot| SearchSource::Owned {
                items: snapshot.items.clone(),
                source_fingerprints: snapshot.source_fingerprints.clone(),
            });
        let projection_cfg = product_config(
            request,
            &survival,
            &main_skill,
            practical.clone(),
            execution_profiles,
            execution_aggregation,
            schema,
            policy,
            candidate.clone(),
            search_source,
            request.context.target,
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
        let warning = crate::parser::inspection_main_action_warning(
            runtime.evaluator(),
            &request.build,
            &main_skill,
        )
        .context("validating main action")?;
        if let Some(reason) = warning {
            projection_cfg
                .validate_frontier()
                .map_err(anyhow::Error::msg)?;
            let mut candidate =
                candidate.unwrap_or_else(|| CandidateBuild::new(request.build.clone()));
            if candidate.is_owned() {
                candidate.build.rolls = candidate.roll_seeds();
                runtime
                    .replace_imported_rolls(&candidate.build)
                    .map_err(anyhow::Error::msg)?;
            }
            return Ok(inspect_unmodeled_action(
                runtime.evaluator(),
                candidate,
                &main_skill,
                reason,
                &request.context.target,
                practical.as_ref(),
                &survival,
                &selected_encounter,
                &projection_cfg.constraints,
            ));
        }
        let projection = SearchEngine::try_new(runtime.fork_evaluator(), projection_cfg)
            .map_err(anyhow::Error::msg)?;
        let baseline_eval = if let Some(candidate) = &candidate {
            projection
                .evaluate_candidate_once(candidate)
                .map_err(anyhow::Error::msg)?
        } else {
            let candidate = CandidateBuild::new(request.build.clone());
            let build_hash = projection.ev.build_hash(&candidate.build);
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
        make_inspection(
            &projection,
            &baseline_eval.candidate,
            &baseline_eval.outcome,
            &survival,
            &selected_encounter,
            practical.as_ref(),
            &main_skill,
        )
    }

    fn run_product_with_reader(
        &self,
        request: ProductImproveRequest,
        vault_path: Option<&std::path::Path>,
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
        let (char_hardcore, char_mod) =
            character_scope_from_metadata(request.source_metadata.as_ref());
        let default_sources = OwnedSources::default();
        let sources = request
            .owned
            .as_ref()
            .or(vault_path.map(|_| &default_sources));
        let resolved = sources
            .map(|sources| {
                sources.resolve_with_reader_and_vault(
                    &self.model,
                    char_hardcore,
                    char_mod.as_deref(),
                    vault_path,
                    read,
                )
            })
            .transpose()?;
        let source_metadata =
            resolved_source_metadata(request.source_metadata.as_ref(), resolved.as_ref());
        let policy = compile_product_policy(
            &request.policy,
            request.only.as_deref(),
            &request.build,
            &self.model,
        )?;
        let source = resolved.as_ref().map(|resolved| &resolved.snapshot);
        if source.is_some() && request.roll_mode != RollMode::Imported {
            bail!("owned improve requires roll_mode=Imported for its exact physical source");
        }
        let mutates_rolled_gear = gd_model::items::SLOTS.iter().any(|slot| {
            !matches!(
                policy.gear.base.get(slot),
                Some(gd_model::build_policy::CompiledSlotBase::Frozen(_))
            ) || !policy.gear.prefix.contains_key(slot)
                || !policy.gear.suffix.contains_key(slot)
                || !policy.gear.ascended.contains_key(slot)
        });
        if source.is_none() && request.roll_mode == RollMode::Imported && mutates_rolled_gear {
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
            FrontierAxis::new(FrontierMetric::ResistanceDeficit, false, 0.01)
                .map_err(anyhow::Error::msg)?,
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
        let session = EvaluationSession::new(
            &mut runtime,
            request.build.clone(),
            operation_context.clone(),
            Some(policy.clone()),
        )
        .map_err(anyhow::Error::msg)?;
        let mut baseline_candidate_evals = 0u64;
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
        let mut search_survival = survival.clone();
        let survival_score = |scenario: &str| {
            baseline
                .survival
                .outcomes
                .iter()
                .find(|outcome| outcome.scenario == scenario)
                .map_or(0.0, |outcome| outcome.score)
        };
        for (scenario, floor) in &mut search_survival.floors {
            *floor = floor.min(survival_score(scenario));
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
        // A leveling baseline may start below the product's resistance
        // targets. Use its attained values as the search admission floor,
        // then compare every deficit against the original targets below.
        for (minimum, effective) in run_cfg
            .constraints
            .min_resists
            .iter_mut()
            .zip(baseline.constraint.effective_resists)
        {
            if *minimum > 0.0 {
                *minimum = minimum.min(effective);
            }
        }
        run_cfg.baseline = baseline_values;
        // Reserve a small postprocessing margin inside the time budget so a
        // bounded search that uses its full search window completes cleanly
        // with the upgrades it found instead of discarding them.
        let remaining = operation_deadline.saturating_duration_since(Instant::now());
        let search_budget = remaining
            .mul_f64(0.85)
            .max(std::time::Duration::from_secs(1).min(remaining));
        run_cfg.timeout = search_budget;
        run_cfg.init_budget_seconds = Some((run_cfg.timeout.as_secs_f64() * 0.2).min(60.0));
        let mut diverse = gd_search::diverse::DiverseConfig::default();
        diverse.seed = request.seed;
        diverse.archive = archive_config.clone();
        diverse.init_budget_seconds = Some((run_cfg.timeout.as_secs_f64() * 0.2).min(60.0));
        let chains = gd_search::diverse::tradeoff_chains_with_scales(
            search_survival,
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
        let monitor = progress
            .as_ref()
            .map(|sink| {
                operation::ProductProgressMonitor::start(
                    Arc::clone(&portfolio_progress),
                    Arc::clone(sink),
                )
            })
            .transpose()?;
        let search_result = run_session.discover_with_chains_control_and_progress(
            &run_cfg,
            &diverse,
            chains,
            cancel.clone(),
            Some(portfolio_progress),
        );
        drop(monitor);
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
        if cancel.load(Ordering::Acquire) {
            let work = product_work(
                baseline_work,
                search_work,
                Default::default(),
                baseline_candidate_evals,
                search_evals,
                0,
            );
            return Ok(ProductImproveResult {
                outcome: ProductOutcome::Canceled,
                baseline,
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
            if cancel.load(Ordering::Acquire) {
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
                    outcome: ProductOutcome::Canceled,
                    baseline,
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
            let inspection = make_inspection(
                &projection,
                &evaluated.candidate,
                &evaluated.outcome,
                &survival,
                &selected_encounter,
                practical.as_ref(),
                &main_skill,
            )?;
            if !qualifies_for_improvement(&baseline, &inspection) {
                continue;
            }
            let point = projection
                .archive_point_for_build(&evaluated.candidate.build, &evaluated.outcome)
                .map_err(anyhow::Error::msg)?;
            if front
                .insert_candidate(evaluated.identity_hash, evaluated.candidate.clone(), point)
                .is_err()
            {
                continue;
            }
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
        if cancel.load(Ordering::Acquire) {
            return Ok(ProductImproveResult {
                outcome: ProductOutcome::Canceled,
                baseline,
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
        if let (Some(path), Some(sources), Some(resolved)) =
            (vault_path, sources, resolved.as_ref())
        {
            let current = sources.resolve_with_reader_and_vault(
                &self.model,
                char_hardcore,
                char_mod.as_deref(),
                Some(path),
                read,
            )?;
            if current.snapshot.source_fingerprints != resolved.snapshot.source_fingerprints {
                bail!("owned inventory changed during Improve; run the search again");
            }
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
        let target_json = serde_json::json!({
            "resists": target.resists,
            "da": target.da,
            "armor": target.armor,
            "absorption": target.absorption,
            "freeze_eligible": target.freeze_eligible,
            "pack_size": target.pack_size,
            "pack_radius": target.pack_radius,
        });
        let execution_json = serde_json::json!({
            "profiles": operation_context.execution_profiles.iter().map(|profile| serde_json::json!({
                "name": profile.name,
                "weight": profile.weight,
                "duration_seconds": profile.profile.duration_seconds,
                "movement_loss": profile.profile.movement_loss,
                "max_apm": profile.profile.max_apm,
                "ready_delay_seconds": profile.profile.ready_delay_seconds,
                "cooldown_utilization": profile.profile.cooldown_utilization,
            })).collect::<Vec<_>>(),
            "aggregation": operation_context.execution_aggregation.map(|value| format!("{:?}", value)),
            "rotation": operation_context.rotation.as_ref().map(|rotation| {
                let effective = rotation.effective_execution_profile();
                serde_json::json!({
                    "duration_seconds": effective.duration_seconds,
                    "max_actions_per_minute": effective.max_apm,
                    "movement_uptime_loss": effective.movement_loss,
                    "movement_pause_seconds": rotation.movement_pause_seconds,
                    "ready_delay_seconds": effective.ready_delay_seconds,
                    "cooldown_utilization": effective.cooldown_utilization,
                    "use_filler": rotation.use_filler,
                })
            }),
        });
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
            "execution": execution_json,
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
        let product_obj = product
            .as_object_mut()
            .expect("product metadata is a JSON object");
        product_obj.insert("accounting_version".into(), serde_json::Value::from(2));
        product_obj.insert("target".into(), target_json);
        file.product = Some(product);
        Ok(ProductImproveResult {
            outcome: ProductOutcome::Completed(Box::new(CompletedImprovement {
                alternatives,
                named_recommendations,
                front,
                file,
            })),
            baseline,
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
