//! Deterministic one-slot gear advice. Owned mode evaluates exact physical
//! inventory rows, including their affixes, addons, and roll seeds. General
//! mode scans every player-usable base record and uses nominal values.

use anyhow::{Context, Result, bail};
use gd_model::build_spec::Build;
use gd_model::inventory::{InventorySource, OwnedItemInstance};
use gd_model::items::{ItemDb, SLOTS, Slot};
use gd_session::{EvaluationRuntime, EvaluationSession, SessionContext};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use super::LoadedModel;

/// `gdmm swap` configuration (see the CLI flags).
pub(crate) struct SwapOptions<'a> {
    pub stash_path: Option<&'a std::path::Path>,
    pub general: bool,
    pub ownership_scope: OwnershipScope,
    pub execution_profile: Option<&'a str>,
    pub pairs: bool,
    pub pair_top: usize,
    pub max_evals: u64,
    pub top: usize,
    pub repair_beam: usize,
}

/// The physical sources that an owned swap scan can use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum OwnershipScope {
    /// Use character stash, shared transfer, and GDIA items.
    #[default]
    #[value(name = "stash-and-gdia")]
    StashAndGdia,
    /// Use every exact physical item source.
    #[value(name = "all-owned")]
    AllOwned,
}

impl OwnershipScope {
    fn name(self) -> &'static str {
        match self {
            Self::StashAndGdia => "stash-and-gdia",
            Self::AllOwned => "all-owned",
        }
    }

    fn allows(self, source: &InventorySource) -> bool {
        match self {
            Self::StashAndGdia => matches!(
                source,
                InventorySource::SaveStash { .. }
                    | InventorySource::SharedTransfer { .. }
                    | InventorySource::Gdia { .. }
            ),
            Self::AllOwned => !matches!(source, InventorySource::LegacyPool { .. }),
        }
    }
}

/// One scored alternative: the raw sweep numbers. Deltas and confidence
/// labels are attached afterwards for the reported top rows only.
#[derive(Debug, Clone)]
pub(crate) struct Scored {
    pub path: String,
    pub name: String,
    pub instance_id: String,
    pub primary: f32,
    pub survival: f32,
}

#[derive(serde::Serialize)]
struct StashAccounting {
    ownership_scope: String,
    entries: usize,
    resolved: usize,
    included: usize,
    unresolved: usize,
    source_counts: std::collections::BTreeMap<String, usize>,
    excluded_by_policy: std::collections::BTreeMap<String, usize>,
    skipped: Vec<String>,
    unresolved_reasons: Vec<String>,
}

pub(crate) const DEFAULT_REPAIR_BEAM: usize = 1;

#[derive(serde::Serialize)]
struct CandidateRejection {
    item: String,
    reason: String,
}

#[derive(serde::Serialize)]
struct AlternativeReport {
    item: String,
    instance_id: String,
    base: String,
    prefix: String,
    suffix: String,
    component: String,
    augment: String,
    relic_bonus: String,
    ascended_affix: String,
    ascended_affix_2h: String,
    modifier: String,
    transmute: String,
    item_seed: u32,
    component_seed: u32,
    augment_seed: u32,
    seed_rerolls: u32,
    affix_rerolls: u32,
    name: String,
    dps_delta: f32,
    survival_delta: f32,
    confidence_absolute: String,
    confidence_relative: String,
    /// True only for general-mode base scans; owned rows use reconstructed
    /// physical rolls or are rejected with a precise uncertainty reason.
    roll_uncertain: bool,
    repair_tier: u8,
    secondary_changes: Vec<String>,
}

#[derive(serde::Serialize)]
struct SlotReport {
    slot: String,
    current: Option<String>,
    current_name: Option<String>,
    baseline_dps: f32,
    baseline_survival: f32,
    candidates_evaluated: usize,
    tier0_evaluated: usize,
    repair_evaluated: usize,
    repair_skipped: usize,
    rejected: Vec<CandidateRejection>,
    rejection_buckets: std::collections::BTreeMap<String, usize>,
    upgrade_found: bool,
    alternatives: Vec<AlternativeReport>,
}

#[derive(serde::Serialize)]
struct PairReport {
    slot_a: String,
    item_a: String,
    name_a: String,
    slot_b: String,
    item_b: String,
    name_b: String,
    instance_id_a: String,
    instance_id_b: String,
    component_a: String,
    augment_a: String,
    component_b: String,
    augment_b: String,
    relic_bonus_a: String,
    relic_bonus_b: String,
    repair_tier: u8,
    secondary_changes: Vec<String>,
    dps_delta: f32,
    survival_delta: f32,
}

#[derive(serde::Serialize)]
pub(crate) struct SwapReport {
    format: String,
    version: u32,
    generated: String,
    execution_profile: String,
    stash: StashAccounting,
    evaluations: u64,
    repair_beam: usize,
    pairs_capped: bool,
    pairs_skipped_combinations: u64,
    slots: Vec<SlotReport>,
    best_pair: Option<PairReport>,
    /// Structured session assumptions for the baseline and comparison
    /// contract. Optional: report files without this field deserialize
    /// to `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_assumptions: Option<serde_json::Value>,
}

/// Run the gear-swap sweep over an already-loaded model. It shares improve's
/// build parsing, validation, policy compilation, and practical-profile
/// evaluator, while using its own deterministic one-slot sweep.
pub(crate) fn run_swap(
    raw: &serde_json::Value,
    model: LoadedModel,
    options: &SwapOptions,
) -> Result<SwapReport> {
    run_swap_with_repair_beam(raw, model, options, options.repair_beam)
}

/// Run the one-slot sweep with a bounded exact-repair beam. Every eligible
/// physical row receives one exact Tier-0 evaluator score, but only the top K
/// per slot enters coupled addon and allocator repair. The report carries the
/// exact counts; a bounded run is never presented as complete advice.
pub(crate) fn run_swap_with_repair_beam(
    raw: &serde_json::Value,
    model: LoadedModel,
    options: &SwapOptions,
    repair_beam: usize,
) -> Result<SwapReport> {
    use gd_model::build_policy::{PolicyCompile, UserPolicy, compile};

    let SwapOptions {
        stash_path,
        general,
        ownership_scope,
        execution_profile,
        pairs,
        pair_top,
        max_evals,
        top,
        repair_beam: _,
    } = options;
    if *top == 0 {
        bail!("--top must be at least 1");
    }
    if repair_beam == 0 {
        bail!("--repair-beam must be at least 1");
    }
    if *general == stash_path.is_some() {
        bail!("choose exactly one candidate mode: --stash for owned items or --general");
    }
    if *pairs && *pair_top == 0 {
        bail!("--pair-top must be at least 1");
    }
    if *pairs && *max_evals == 0 {
        bail!("--max-evals must be at least 1");
    }
    let stash_raw = stash_path
        .map(|path| {
            std::fs::read_to_string(path)
                .with_context(|| format!("cannot read --stash {}", path.display()))
        })
        .transpose()?;

    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = model;
    let (build, _spec_main, target, _char_cfg) =
        super::parse_build_spec(raw, &store, &mut vocab, &mut trees, &items, &devotions)?;
    super::validate_improve_rolls(raw, &build)?;
    let main_skill = build
        .main_skill
        .clone()
        .ok_or_else(|| anyhow::anyhow!("swap requires a top-level main_skill"))?;

    let devotion_rules = gd_model::devotions::DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let validator = gd_model::validation::BuildValidator::new(&trees, &items, devotion_rules);
    for warning in validator
        .validate(&build)
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Warning)
    {
        eprintln!("warning: {warning}");
    }
    for warning in validator.validate_weapon_swap(super::secondary_set_present(raw)) {
        eprintln!("warning: {warning}");
    }

    let user_policy: UserPolicy = raw
        .get("policy")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("invalid top-level policy")?
        .unwrap_or_default();
    let policy_trees: Vec<_> = trees
        .iter()
        .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
        .cloned()
        .collect();
    let policy = compile(
        &user_policy,
        &PolicyCompile {
            baseline: Some(&build),
            trees: &policy_trees,
            items: &items,
            devotions: &devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("invalid top-level policy: {error}"))?;

    // Owned rows carry exact per-instance seeds and therefore always require
    // imported evaluation, even when the baseline spec has no seeds. General
    // mode is intentionally nominal for its changed slot.
    let roll_mode = if *general {
        gd_model::rolls::RollMode::Nominal
    } else {
        gd_model::rolls::RollMode::Imported
    };
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut evaluator = super::new_evaluator(&trees, &items, &vocab, &devotions);
    evaluator.data_fingerprint = data_fingerprint;
    evaluator.roll_mode = roll_mode;
    super::attach_imported_rolls(&mut evaluator, &build, &items, &vocab)?;

    // Product default: score with the practical execution profile, exactly
    // like improve. The seam always yields a profile.
    let profile_name = super::effective_improve_execution_profile(execution_profile.as_deref())
        .expect("the improve default execution profile is always set");
    let rotation = gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset(profile_name)
            .ok_or_else(|| anyhow::anyhow!("unknown execution profile {profile_name:?}"))?,
    );

    // Keep the swap operation's candidate pool, physical identity, repair
    // beam, and pair/archive ownership local, while using the shared session
    // contract for the user-workflow baseline and named candidate comparison.
    // The session has its own runtime fork because SearchEngine owns the
    // operation evaluator today; both runtimes use the same loaded model,
    // roll identity, context, and policy.
    let session_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut session_runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        session_fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    let session_context = SessionContext {
        target,
        rotation: Some(rotation.clone()),
        execution_profiles: vec![
            gd_evaluator::ensemble::ExecutionSpec::preset(profile_name)
                .expect("validated improve execution profile"),
        ],
        execution_aggregation: Some(gd_evaluator::ensemble::Aggregation::WeightedAverage),
        ..SessionContext::default()
    };
    let mut session = EvaluationSession::new(
        &mut session_runtime,
        build.clone(),
        session_context,
        Some(policy.clone()),
    )
    .map_err(anyhow::Error::msg)?;
    let session_assumptions = {
        let baseline_result = session.evaluate().map_err(anyhow::Error::msg)?;
        let assumptions = session.assumptions();
        let confidence = gd_evaluator::confidence::ConfidenceReport::new(
            gd_evaluator::confidence::build_confidence_components(
                session.runtime().evaluator(),
                session.current(),
                Some(&main_skill),
                &baseline_result,
            ),
        );
        Some(super::session_assumptions_json(&assumptions, &confidence))
    };

    let frontier_schema = super::frontier_schema_from_args(&[])?;
    let frontier_cost_weights = super::change_cost_weights_from_spec(raw, &[])?;
    let cfg = gd_search::search::SearchConfig {
        classes: build.classes,
        main_skill: Some(main_skill.clone()),
        budget_evals: None,
        objective: gd_search::search::Objective::Dps,
        baseline: Default::default(),
        constraints: gd_evaluator::quality::BuildConstraints::default(),
        level: build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(3600),
        top_n: 1,
        seed: 42,
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(rotation.clone()),
        execution_profiles: vec![
            gd_evaluator::ensemble::ExecutionSpec::preset(profile_name)
                .expect("validated improve execution profile"),
        ],
        execution_aggregation: Some(gd_evaluator::ensemble::Aggregation::WeightedAverage),
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: gd_search::alns::SearchMode::Alns,
        kernel_repair: None,
        archive: Some(Default::default()),
        frontier_schema: Some(frontier_schema),
        frontier_cost_weights: Some(frontier_cost_weights),
        frontier_baseline: Some(build.clone()),
        diverse: None,
        // Keep every candidate's own imported seeds. The normal improve
        // normalization strips seeds when records change; that is incorrect
        // for an exact physical owned row whose seed belongs to the new item.
        initial_build: None,
        initial_candidate: None,
        preserve_initial_build: false,
        init_budget_seconds: None,
        locked_items: Vec::new(),
        item_pool: None,
        policy: Some(policy),
        improve_subsystems: None,
        optimize_replacements_only: false,
        search_source: gd_search::search::SearchSource::Hypothetical,
    };
    cfg.validate_frontier().map_err(anyhow::Error::msg)?;
    let engine =
        gd_search::search::SearchEngine::try_new(evaluator, cfg).map_err(anyhow::Error::msg)?;

    // The imported build form the engine evaluates (seeds survive only on
    // unchanged slots); every candidate derives from it.
    let baseline = engine.normalize_build_for_evaluation(&build);
    let baseline_outcome = engine.evaluate_once(&baseline);
    let baseline_point = engine
        .archive_point_for_build(&baseline, &baseline_outcome)
        .map_err(anyhow::Error::msg)?;
    let baseline_primary = baseline_point.primary_value();
    let baseline_survival = baseline_point.value(gd_search::archive::Dimension::Survival);

    // Candidate ingestion is deliberately explicit. Owned mode accepts only
    // exact GDIA instances; path-only legacy rows are accounting failures.
    // General mode is a separate, opt-in scan over player-usable bases.
    let (candidates, stash): (Vec<CandidateRow>, StashAccounting) = if *general {
        let mut rows: Vec<CandidateRow> = items
            .items
            .iter()
            .filter(|item| items.is_player_usable(&item.path))
            .map(|item| CandidateRow::General {
                instance_id: format!("general:{}", item.path),
                base_record: item.path.clone(),
            })
            .collect();
        rows.sort_by(|a, b| a.base_record().cmp(b.base_record()));
        let count = rows.len();
        (
            rows,
            StashAccounting {
                ownership_scope: "general".to_string(),
                entries: count,
                resolved: count,
                included: count,
                unresolved: 0,
                source_counts: std::collections::BTreeMap::new(),
                excluded_by_policy: std::collections::BTreeMap::new(),
                skipped: Vec::new(),
                unresolved_reasons: Vec::new(),
            },
        )
    } else {
        let raw = stash_raw.as_deref().expect("owned mode requires stash");
        let pool =
            gd_search::item_pool::resolve_physical_pool(raw, &items).map_err(anyhow::Error::msg)?;
        if pool.items.iter().any(|row| !row.is_exact_physical())
            || pool
                .unresolved
                .iter()
                .any(|row| matches!(row.source, Some(InventorySource::LegacyPool { .. })))
        {
            bail!(
                "owned mode rejects legacy path-only pool entries; provide exact physical inventory instances"
            );
        }
        let gd_search::item_pool::PhysicalPoolResolution {
            items: pool_items,
            excluded_rows,
            entries,
            resolved,
            unresolved,
            source_fingerprints: _,
        } = pool;
        if !unresolved.is_empty() {
            let details = unresolved
                .iter()
                .map(|row| {
                    if row.base_record.is_empty() {
                        row.reason.clone()
                    } else {
                        format!("{}: {}", row.base_record, row.reason)
                    }
                })
                .collect::<Vec<_>>()
                .join("; ");
            bail!(
                "owned pool contains {} unresolved row(s); refusing partial recommendations: {details}",
                unresolved.len()
            );
        }
        let mut source_counts = source_count_map();
        let mut excluded_by_policy = source_count_map();
        let mut counted_sources = HashSet::new();
        for row in &pool_items {
            *source_counts
                .entry(source_kind(&row.source).to_string())
                .or_default() += 1;
            counted_sources.insert(row.source.clone());
        }
        for row in &excluded_rows {
            *source_counts
                .entry(source_kind(&row.item.source).to_string())
                .or_default() += 1;
            counted_sources.insert(row.item.source.clone());
        }
        for row in &unresolved {
            if let Some(source) = &row.source
                && counted_sources.insert(source.clone())
            {
                *source_counts
                    .entry(source_kind(source).to_string())
                    .or_default() += 1;
            }
        }
        let mut rows = Vec::new();
        for row in pool_items {
            if !row.is_exact_physical() {
                continue;
            }
            if !ownership_scope.allows(&row.source) {
                *excluded_by_policy
                    .entry(source_kind(&row.source).to_string())
                    .or_default() += 1;
                continue;
            }
            rows.push(CandidateRow::Physical(Box::new(row)));
        }
        if rows.is_empty() {
            bail!("owned pool resolves to zero exact physical item instances");
        }
        rows.sort_by(|a, b| {
            a.base_record()
                .cmp(b.base_record())
                .then(a.instance_id().cmp(b.instance_id()))
        });
        let skipped: Vec<String> = unresolved.iter().map(|u| u.base_record.clone()).collect();
        let unresolved_reasons: Vec<String> = unresolved
            .iter()
            .map(|u| {
                if u.base_record.is_empty() {
                    u.reason.clone()
                } else {
                    format!("{}: {}", u.base_record, u.reason)
                }
            })
            .collect();
        let included = rows.len();
        (
            rows,
            StashAccounting {
                ownership_scope: ownership_scope.name().to_string(),
                entries,
                resolved,
                included,
                unresolved: unresolved.len(),
                source_counts,
                excluded_by_policy,
                skipped,
                unresolved_reasons,
            },
        )
    };

    let mut evaluations = 0u64;
    let mut slot_reports = Vec::new();
    let mut pair_seeds: Vec<(Slot, Vec<CandEval>)> = Vec::new();
    for slot in SLOTS.iter().copied() {
        if !*pairs && !baseline.gear.items.contains_key(&slot) {
            continue; // one-slot advice replaces an equipped piece
        }
        let current_path = baseline.gear.items.get(&slot).cloned().unwrap_or_default();
        let current_name = baseline
            .gear
            .items
            .get(&slot)
            .and_then(|path| items.by_path.get(path))
            .map(|&id| items.items[id as usize].name.clone());

        let mut rejected: Vec<CandidateRejection> = Vec::new();
        let mut rejection_buckets = std::collections::BTreeMap::new();
        let mut eligible: Vec<RepairCandidate> = Vec::new();
        let mut pair_scored: Vec<CandEval> = Vec::new();
        let mut candidates_evaluated = 0usize;
        for row in &candidates {
            let Some(&item_id) = items.by_path.get(row.base_record()) else {
                continue;
            };
            let item = &items.items[item_id as usize];
            if !gd_model::items::item_fills_slot(item, slot) {
                continue;
            }
            if !items.is_player_usable(&item.path) {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &item.name,
                    "non-player-usable base record",
                );
                continue;
            }
            // A base-path match is not an instance match: duplicate physical
            // copies are intentionally retained and independently scored.
            let cand_result = match row {
                CandidateRow::Physical(physical) => {
                    if let Err(reason) = equipped_source_matches_slot(&physical.source, slot) {
                        reject(&mut rejected, &mut rejection_buckets, &item.name, reason);
                        continue;
                    }
                    apply_physical(&baseline, slot, physical, &items, !*general)
                }
                CandidateRow::General { base_record, .. } => {
                    apply_general(&baseline, slot, base_record)
                }
            };
            let cand = match cand_result {
                Ok(cand) => cand,
                Err(reason) => {
                    reject(&mut rejected, &mut rejection_buckets, &item.name, reason);
                    continue;
                }
            };
            if !*pairs && !gd_model::items::loadout_legal(&items, &cand.gear.items) {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &item.name,
                    "illegal loadout (two-handed/off-hand or dual-wield rules)",
                );
                continue;
            }
            if *pairs
                && engine.gear_slot_is_fixed(&baseline, slot)
                && cand.gear.items.get(&slot) != baseline.gear.items.get(&slot)
            {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &item.name,
                    "rejected by a frozen slot policy",
                );
                continue;
            }
            if !*pairs && !engine.policy_report(&cand).is_none_or(|r| r.is_ok()) {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &item.name,
                    "rejected by the build policy or locks",
                );
                continue;
            }
            if !*general
                && let Err(problems) =
                    gd_model::build_spec::imported_slot_rolls(&items, engine.ev.vocab, &cand)
            {
                let detail = problems
                    .into_iter()
                    .map(|(_, msg)| msg)
                    .collect::<Vec<_>>()
                    .join("; ");
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &item.name,
                    format!("roll reconstruction uncertainty: {detail}"),
                );
                continue;
            }
            candidates_evaluated += 1;
            let tier0_normalized = engine.normalize_build_for_evaluation(&cand);
            let tier0_outcome = engine.evaluate_once(&tier0_normalized);
            evaluations += 1;
            let tier0_rank = engine.tier0_rank_for_outcome(&tier0_outcome);
            // Pair search keeps an absolute per-slot beam, including rows
            // that are not useful alone. The complete physical build is
            // retained so pair-only set and loadout effects survive.
            if *pairs
                && let Ok(point) = engine.archive_point_for_build(&tier0_normalized, &tier0_outcome)
            {
                pair_scored.push(CandEval {
                    scored: Scored {
                        path: item.path.clone(),
                        name: item.name.clone(),
                        instance_id: row.instance_id().to_string(),
                        primary: point.primary_value(),
                        survival: point.value(gd_search::archive::Dimension::Survival),
                    },
                    outcome: tier0_outcome,
                    normalized: tier0_normalized,
                    repair_tier: 0,
                    secondary_changes: Vec::new(),
                    metadata: row.metadata(),
                });
            }
            eligible.push(RepairCandidate {
                tier0_rank,
                cand,
                path: item.path.clone(),
                name: item.name.clone(),
                instance_id: row.instance_id().to_string(),
                metadata: row.metadata(),
            });
        }
        eligible.sort_by(|a, b| {
            b.tier0_rank
                .0
                .cmp(&a.tier0_rank.0)
                .then(b.tier0_rank.1.total_cmp(&a.tier0_rank.1))
                .then(b.tier0_rank.2.total_cmp(&a.tier0_rank.2))
                .then(b.tier0_rank.3.total_cmp(&a.tier0_rank.3))
                .then(a.instance_id.cmp(&b.instance_id))
                .then(a.path.cmp(&b.path))
        });
        let repair_evaluated = eligible.len().min(repair_beam);
        let repair_skipped = eligible.len().saturating_sub(repair_evaluated);
        let mut scored: Vec<CandEval> = Vec::new();
        for candidate in eligible.into_iter().take(repair_beam) {
            let repaired = engine.repair_one_slot(&baseline, &candidate.cand, slot, 4);
            evaluations += repaired.evaluations;
            if let Some(reason) = repaired.rejection {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &candidate.name,
                    reason,
                );
                continue;
            }
            let normalized = repaired.build;
            let outcome = engine.evaluate_once(&normalized);
            let Ok(point) = engine.archive_point_for_build(&normalized, &outcome) else {
                reject(
                    &mut rejected,
                    &mut rejection_buckets,
                    &candidate.name,
                    "frontier projection failed",
                );
                continue;
            };
            evaluations += 1;
            scored.push(CandEval {
                scored: Scored {
                    path: candidate.path,
                    name: candidate.name,
                    instance_id: candidate.instance_id,
                    primary: point.primary_value(),
                    survival: point.value(gd_search::archive::Dimension::Survival),
                },
                outcome,
                normalized,
                repair_tier: repaired.highest_tier,
                secondary_changes: repaired.secondary_changes,
                metadata: candidate.metadata,
            });
        }
        scored.sort_by(|a, b| {
            b.scored
                .primary
                .total_cmp(&a.scored.primary)
                .then(b.scored.survival.total_cmp(&a.scored.survival))
                .then(a.scored.path.cmp(&b.scored.path))
        });
        let upgrade_found = scored
            .first()
            .is_some_and(|best| best.scored.primary > baseline_primary);
        let mut alternatives = Vec::new();
        if upgrade_found {
            for cand_eval in scored.iter().take(*top) {
                let delta = session
                    .compare_named_with_practical(
                        format!("swap:{}", cand_eval.scored.instance_id),
                        cand_eval.normalized.clone(),
                        Some(gd_search::delta::PracticalDpsPair {
                            current: baseline_outcome.result.dps_total(),
                            candidate: cand_eval.outcome.result.dps_total(),
                        }),
                    )
                    .map_err(anyhow::Error::msg)?
                    .delta
                    .clone();
                let metadata = cand_eval
                    .metadata
                    .with_final_build(&cand_eval.normalized, slot);
                alternatives.push(AlternativeReport {
                    item: cand_eval.scored.path.clone(),
                    instance_id: cand_eval.scored.instance_id.clone(),
                    base: metadata.base,
                    prefix: metadata.prefix,
                    suffix: metadata.suffix,
                    component: metadata.component,
                    augment: metadata.augment,
                    relic_bonus: metadata.relic_bonus,
                    ascended_affix: cand_eval.metadata.ascended_affix.clone(),
                    ascended_affix_2h: cand_eval.metadata.ascended_affix_2h.clone(),
                    modifier: cand_eval.metadata.modifier.clone(),
                    transmute: cand_eval.metadata.transmute.clone(),
                    item_seed: cand_eval.metadata.item_seed,
                    component_seed: cand_eval.metadata.component_seed,
                    augment_seed: cand_eval.metadata.augment_seed,
                    seed_rerolls: cand_eval.metadata.seed_rerolls,
                    affix_rerolls: cand_eval.metadata.affix_rerolls,
                    name: cand_eval.scored.name.clone(),
                    dps_delta: cand_eval.scored.primary - baseline_primary,
                    survival_delta: cand_eval.scored.survival - baseline_survival,
                    confidence_absolute: delta.confidence.absolute,
                    confidence_relative: delta.confidence.relative,
                    roll_uncertain: *general,
                    repair_tier: cand_eval.repair_tier,
                    secondary_changes: cand_eval.secondary_changes.clone(),
                });
            }
        }
        slot_reports.push(SlotReport {
            slot: slot.name().to_string(),
            current: (!current_path.is_empty()).then_some(current_path),
            current_name,
            baseline_dps: baseline_primary,
            baseline_survival,
            candidates_evaluated,
            tier0_evaluated: candidates_evaluated,
            repair_evaluated,
            repair_skipped,
            rejected,
            rejection_buckets,
            upgrade_found,
            alternatives,
        });
        if *pairs {
            pair_scored.sort_by(|a, b| {
                compare_production_pair_seed(
                    a.scored.primary,
                    a.scored.survival,
                    &a.scored.path,
                    &a.scored.instance_id,
                    b.scored.primary,
                    b.scored.survival,
                    &b.scored.path,
                    &b.scored.instance_id,
                )
            });
            pair_seeds.push((
                slot,
                pair_scored.into_iter().take(options.pair_top).collect(),
            ));
        }
    }

    let (best_pair, pairs_capped, pairs_skipped_combinations, pair_evaluations) = if *pairs {
        pairs_pass(
            &engine,
            &items,
            &baseline,
            baseline_primary,
            baseline_survival,
            &pair_seeds,
            options.max_evals,
        )
    } else {
        (None, false, 0, 0)
    };
    evaluations += pair_evaluations;

    Ok(SwapReport {
        format: "gdmm-gear-swap".to_string(),
        version: 1,
        generated: "deterministic".to_string(),
        execution_profile: profile_name.to_string(),
        stash,
        evaluations,
        repair_beam,
        pairs_capped,
        pairs_skipped_combinations,
        slots: slot_reports,
        best_pair,
        session_assumptions,
    })
}

#[derive(Debug, Clone)]
struct OracleCandidate {
    path: String,
    name: String,
    instance_id: String,
    source: InventorySource,
    metadata: CandidateMetadata,
    build: Build,
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
struct OracleCounterReport {
    slot_a: String,
    slot_b: String,
    raw_assignments: u64,
    same_instance_rejected: u64,
    legality_rejected: u64,
    policy_rejected: u64,
    repair_stage_rejections: u64,
    frontier_rejected: u64,
    feasible_pairs: u64,
    strict_improvements: u64,
    negligible_improvements: u64,
    reported_repair_evaluations: u64,
    actual_evaluator_calls: u64,
    best: Option<OracleBestPair>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OracleCandidateReport {
    path: String,
    name: String,
    instance_id: String,
    source: InventorySource,
    metadata: CandidateMetadata,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OracleBestPair {
    slot_a: String,
    candidate_index_a: usize,
    candidate_a: OracleCandidateReport,
    slot_b: String,
    candidate_index_b: usize,
    candidate_b: OracleCandidateReport,
    pair_ordinal: u64,
    practical_dps: f32,
    survival: f32,
    dps_delta: f32,
    survival_delta: f32,
    repair_tier: u8,
    secondary_changes: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OracleShardReport {
    format: String,
    version: u32,
    shard: usize,
    total_shards: usize,
    input_hash: String,
    owner_save_hash: Option<String>,
    data_fingerprint: String,
    semantic_fingerprint: String,
    evaluator_semantic_version: String,
    candidate_order_hash: String,
    candidate_counts: BTreeMap<String, usize>,
    source_fingerprints: BTreeMap<String, String>,
    repair_max_tier: u8,
    baseline_practical_dps: f32,
    negligible_relative_threshold: f32,
    counters: OracleCounterReport,
    elapsed_seconds: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OracleAggregateReport {
    format: String,
    version: u32,
    complete: bool,
    total_shards: usize,
    completed_shards: usize,
    input_hash: String,
    owner_save_hash: Option<String>,
    data_fingerprint: String,
    semantic_fingerprint: String,
    evaluator_semantic_version: String,
    candidate_order_hash: String,
    repair_max_tier: u8,
    baseline_practical_dps: f32,
    negligible_relative_threshold: f32,
    ownership_scope: String,
    source_fingerprints: BTreeMap<String, String>,
    candidate_counts: BTreeMap<String, usize>,
    shards: Vec<OracleShardReport>,
    raw_assignments: u64,
    same_instance_rejected: u64,
    legality_rejected: u64,
    policy_rejected: u64,
    repair_stage_rejections: u64,
    frontier_rejected: u64,
    feasible_pairs: u64,
    strict_improvements: u64,
    negligible_improvements: u64,
    reported_repair_evaluations: u64,
    actual_evaluator_calls: u64,
    best: Option<OracleBestPair>,
    production_reachability: Option<ProductionReachability>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ProductionReachability {
    pair_top: usize,
    max_evals: u64,
    slot_a: String,
    slot_b: String,
    candidate_index_a: usize,
    candidate_index_b: usize,
    slot_a_in_beam: bool,
    slot_b_in_beam: bool,
    target_visit_ordinal: Option<u64>,
    reached_before_cap: bool,
    production_combinations_seen: u64,
    production_skipped_combinations: u64,
    production_evaluator_calls: u64,
    reason: String,
}

fn oracle_production_reachability(
    engine: &gd_search::search::SearchEngine<'_>,
    baseline: &Build,
    best: Option<&OracleBestPair>,
    candidates_by_slot: &BTreeMap<String, Vec<OracleCandidate>>,
    slots: &[Slot],
    pair_top: usize,
    max_evals: u64,
) -> (Option<ProductionReachability>, u64) {
    let mut beams: Vec<Vec<(usize, f32, f32)>> = Vec::new();
    let mut calls = 0u64;
    for slot in slots {
        let candidates = candidates_by_slot
            .get(slot.name())
            .expect("non-empty slot candidate list");
        let mut scored = Vec::new();
        for (index, candidate) in candidates.iter().enumerate() {
            let normalized = engine.normalize_build_for_evaluation(&candidate.build);
            let outcome = engine.evaluate_once(&normalized);
            calls += 1;
            if let Ok(point) = engine.archive_point_for_build(&normalized, &outcome) {
                scored.push((
                    index,
                    point.primary_value(),
                    point.value(gd_search::archive::Dimension::Survival),
                ));
            }
        }
        scored.sort_by(
            |(left_index, left_primary, left_survival),
             (right_index, right_primary, right_survival)| {
                compare_production_pair_seed(
                    *left_primary,
                    *left_survival,
                    &candidates[*left_index].path,
                    &candidates[*left_index].instance_id,
                    *right_primary,
                    *right_survival,
                    &candidates[*right_index].path,
                    &candidates[*right_index].instance_id,
                )
            },
        );
        scored.truncate(pair_top);
        beams.push(scored);
    }
    let Some(best) = best else {
        return (None, calls);
    };
    let slot_a = slots.iter().position(|slot| slot.name() == best.slot_a);
    let slot_b = slots.iter().position(|slot| slot.name() == best.slot_b);
    let (Some(slot_a), Some(slot_b)) = (slot_a, slot_b) else {
        return (None, calls);
    };
    let candidate_index_a = best.candidate_index_a;
    let candidate_index_b = best.candidate_index_b;
    let in_a = beams[slot_a]
        .iter()
        .any(|(index, _, _)| *index == candidate_index_a);
    let in_b = beams[slot_b]
        .iter()
        .any(|(index, _, _)| *index == candidate_index_b);
    let mut combinations_seen = 0u64;
    let mut evals = 0u64;
    let mut target_visit_ordinal = None;
    let mut reached_before_cap = false;
    let mut capped = false;
    let mut reason = if !in_a || !in_b {
        "oracle best pair is not fully present in the production per-slot beam".to_string()
    } else {
        "target pair was not visited".to_string()
    };
    if in_a && in_b {
        'pairs: for (left_slot_index, left_beam) in beams.iter().enumerate() {
            for (right_slot_index, right_beam) in beams.iter().enumerate().skip(left_slot_index + 1)
            {
                for (left_index, _, _) in left_beam {
                    for (right_index, _, _) in right_beam {
                        if candidates_by_slot[slots[left_slot_index].name()][*left_index]
                            .instance_id
                            == candidates_by_slot[slots[right_slot_index].name()][*right_index]
                                .instance_id
                        {
                            continue;
                        }
                        combinations_seen += 1;
                        let target = (slots[left_slot_index].name() == best.slot_a
                            && slots[right_slot_index].name() == best.slot_b
                            && *left_index == candidate_index_a
                            && *right_index == candidate_index_b)
                            || (slots[left_slot_index].name() == best.slot_b
                                && slots[right_slot_index].name() == best.slot_a
                                && *left_index == candidate_index_b
                                && *right_index == candidate_index_a);
                        if target {
                            target_visit_ordinal = Some(combinations_seen);
                        }
                        if evals >= max_evals {
                            capped = true;
                            reason = if target {
                                "target pair was next, but the production cap was already reached"
                                    .to_string()
                            } else {
                                "production cap reached before target pair".to_string()
                            };
                            break 'pairs;
                        }
                        let left_slot = slots[left_slot_index];
                        let right_slot = slots[right_slot_index];
                        let pair = oracle_pair_build(
                            baseline,
                            left_slot,
                            &candidates_by_slot[left_slot.name()][*left_index],
                            right_slot,
                            &candidates_by_slot[right_slot.name()][*right_index],
                        );
                        let repaired = engine.repair_gear_slots_bounded(
                            baseline,
                            &pair,
                            &[left_slot, right_slot],
                            3,
                            max_evals.saturating_sub(evals),
                        );
                        calls += 1 + repaired.evaluations;
                        evals += repaired.evaluations;
                        if !engine.gear_build_is_legal(&repaired.working) {
                            if target {
                                reason = "target pair was visited but remained illegal".to_string();
                            }
                            continue;
                        }
                        if evals >= max_evals {
                            capped = true;
                            reason = if target {
                                "target pair repair reached the production cap".to_string()
                            } else {
                                "production cap reached before target pair".to_string()
                            };
                            break 'pairs;
                        }
                        let normalized = engine.normalize_build_for_evaluation(&repaired.working);
                        let outcome = engine.evaluate_once(&normalized);
                        calls += 1;
                        evals += 1;
                        let _ = engine.archive_point_for_build(&normalized, &outcome);
                        if target {
                            reached_before_cap = true;
                            reason = "target pair reached the production evaluator".to_string();
                            break 'pairs;
                        }
                    }
                }
            }
        }
    }
    let total_combinations: u64 = (0..beams.len())
        .flat_map(|left| (left + 1..beams.len()).map(move |right| (left, right)))
        .map(|(left, right)| {
            beams[left]
                .iter()
                .flat_map(|(left_index, _, _)| {
                    beams[right].iter().filter(|(right_index, _, _)| {
                        candidates_by_slot[slots[left].name()][*left_index].instance_id
                            != candidates_by_slot[slots[right].name()][*right_index].instance_id
                    })
                })
                .count() as u64
        })
        .sum();
    let production_skipped_combinations = if capped {
        total_combinations
            .saturating_sub(combinations_seen)
            .saturating_add(1)
    } else {
        0
    };
    (
        Some(ProductionReachability {
            pair_top,
            max_evals,
            slot_a: best.slot_a.clone(),
            slot_b: best.slot_b.clone(),
            candidate_index_a,
            candidate_index_b,
            slot_a_in_beam: in_a,
            slot_b_in_beam: in_b,
            target_visit_ordinal,
            reached_before_cap,
            production_combinations_seen: combinations_seen,
            production_skipped_combinations,
            production_evaluator_calls: calls,
            reason,
        }),
        calls,
    )
}

/// One evaluated slot candidate during the sweep.
struct CandEval {
    scored: Scored,
    outcome: gd_search::search::EvalOutcome,
    normalized: Build,
    repair_tier: u8,
    secondary_changes: Vec<String>,
    metadata: CandidateMetadata,
}

struct RepairCandidate {
    tier0_rank: gd_search::search::RankKey,
    cand: Build,
    path: String,
    name: String,
    instance_id: String,
    metadata: CandidateMetadata,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CandidateMetadata {
    base: String,
    prefix: String,
    suffix: String,
    component: String,
    augment: String,
    relic_bonus: String,
    ascended_affix: String,
    ascended_affix_2h: String,
    modifier: String,
    transmute: String,
    item_seed: u32,
    component_seed: u32,
    augment_seed: u32,
    seed_rerolls: u32,
    affix_rerolls: u32,
}

impl CandidateMetadata {
    /// Render the addon/affix fields from the final repaired build. Physical
    /// row metadata remains the source for identity-only fields such as
    /// seeds and cosmetic transmute records.
    fn with_final_build(&self, build: &Build, slot: Slot) -> Self {
        let mut metadata = self.clone();
        metadata.base = build.gear.items.get(&slot).cloned().unwrap_or_default();
        metadata.prefix = build.gear.prefix.get(&slot).cloned().unwrap_or_default();
        metadata.suffix = build.gear.suffix.get(&slot).cloned().unwrap_or_default();
        metadata.ascended_affix = build.gear.ascended.get(&slot).cloned().unwrap_or_default();
        metadata.component = build.gear.component.get(&slot).cloned().unwrap_or_default();
        metadata.augment = build.gear.augment.get(&slot).cloned().unwrap_or_default();
        metadata.relic_bonus = if slot == Slot::Relic {
            build.gear.relic_bonus.clone().unwrap_or_default()
        } else {
            String::new()
        };
        metadata
    }
}

fn oracle_candidates_for_slot(
    engine: &gd_search::search::SearchEngine<'_>,
    items: &ItemDb,
    baseline: &Build,
    rows: &[OwnedItemInstance],
    slot: Slot,
) -> Vec<OracleCandidate> {
    let mut candidates = Vec::new();
    for row in rows {
        let Some(&item_id) = items.by_path.get(&row.base_record) else {
            continue;
        };
        let item = &items.items[item_id as usize];
        if !gd_model::items::item_fills_slot(item, slot)
            || !items.is_player_usable(&item.path)
            || equipped_source_matches_slot(&row.source, slot).is_err()
        {
            continue;
        }
        let Ok(candidate) = apply_physical(baseline, slot, row, items, true) else {
            continue;
        };
        if engine.gear_slot_is_fixed(baseline, slot)
            && candidate.gear.items.get(&slot) != baseline.gear.items.get(&slot)
        {
            continue;
        }
        if gd_model::build_spec::imported_slot_rolls(items, engine.ev.vocab, &candidate).is_err() {
            continue;
        }
        candidates.push(OracleCandidate {
            path: item.path.clone(),
            name: item.name.clone(),
            instance_id: row.instance_id.clone(),
            source: row.source.clone(),
            metadata: CandidateRow::Physical(Box::new(row.clone())).metadata(),
            build: candidate,
        });
    }
    candidates.sort_by(|a, b| a.path.cmp(&b.path).then(a.instance_id.cmp(&b.instance_id)));
    candidates
}

fn oracle_pair_build(
    baseline: &Build,
    slot_a: Slot,
    candidate_a: &OracleCandidate,
    slot_b: Slot,
    candidate_b: &OracleCandidate,
) -> Build {
    let out = copy_pair_slot(baseline.clone(), slot_a, &candidate_a.build);
    copy_pair_slot(out, slot_b, &candidate_b.build)
}

fn oracle_best_is_better(candidate: &OracleBestPair, best: &OracleBestPair) -> bool {
    candidate
        .practical_dps
        .total_cmp(&best.practical_dps)
        .is_gt()
        || (candidate.practical_dps == best.practical_dps
            && (candidate.survival.total_cmp(&best.survival).is_gt()
                || (candidate.survival == best.survival
                    && (candidate.slot_a < best.slot_a
                        || (candidate.slot_a == best.slot_a
                            && (candidate.candidate_index_a < best.candidate_index_a
                                || (candidate.candidate_index_a == best.candidate_index_a
                                    && (candidate.slot_b < best.slot_b
                                        || (candidate.slot_b == best.slot_b
                                            && candidate.candidate_index_b
                                                < best.candidate_index_b)))))))))
}

fn oracle_raw_assignment_count(counts: &[usize]) -> u64 {
    (0..counts.len())
        .flat_map(|i| (i + 1..counts.len()).map(move |j| (counts[i], counts[j])))
        .map(|(left, right)| (left as u64).saturating_mul(right as u64))
        .sum()
}

fn oracle_actual_calls_for_pair(repair_evaluations: u64, final_evaluated: bool) -> u64 {
    1 + repair_evaluations + u64::from(final_evaluated)
}

fn oracle_record_pair_calls(
    counters: &mut OracleCounterReport,
    repair_evaluations: u64,
    final_evaluated: bool,
) {
    counters.actual_evaluator_calls =
        counters
            .actual_evaluator_calls
            .saturating_add(oracle_actual_calls_for_pair(
                repair_evaluations,
                final_evaluated,
            ));
}

fn oracle_candidate_order_hash(
    candidates_by_slot: &BTreeMap<String, Vec<OracleCandidate>>,
) -> String {
    let mut material = String::new();
    for (slot, candidates) in candidates_by_slot {
        material.push_str(slot);
        material.push('\n');
        for candidate in candidates {
            material.push_str(&candidate.path);
            material.push('|');
            material.push_str(&candidate.instance_id);
            material.push('|');
            material.push_str(&candidate.source.instance_id());
            material.push('|');
            material.push_str(&candidate.metadata.item_seed.to_string());
            material.push('|');
            material.push_str(&candidate.metadata.component_seed.to_string());
            material.push('|');
            material.push_str(&candidate.metadata.augment_seed.to_string());
            material.push('\n');
        }
    }
    gd_data::provenance::sha256_hex(material.as_bytes())
}

fn write_oracle_file(path: &Path, contents: &str) -> Result<()> {
    let temporary = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("oracle"),
        std::process::id()
    ));
    std::fs::write(&temporary, contents)
        .with_context(|| format!("cannot write temporary oracle file {}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("cannot publish oracle file {}", path.display()))?;
    Ok(())
}

struct OracleIdentity<'a> {
    input_hash: &'a str,
    owner_save_hash: Option<&'a str>,
    data_fingerprint: &'a str,
    semantic_fingerprint: &'a str,
    candidate_order_hash: &'a str,
    candidate_counts: &'a BTreeMap<String, usize>,
    source_fingerprints: &'a BTreeMap<String, String>,
}

fn oracle_shard_matches_identity(
    report: &OracleShardReport,
    identity: &OracleIdentity<'_>,
    shard: usize,
    total_shards: usize,
    baseline_practical_dps: f32,
) -> bool {
    report.shard == shard
        && report.total_shards == total_shards
        && report.input_hash == identity.input_hash
        && report.owner_save_hash.as_deref() == identity.owner_save_hash
        && report.data_fingerprint == identity.data_fingerprint
        && report.semantic_fingerprint == identity.semantic_fingerprint
        && report.evaluator_semantic_version == gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION
        && report.candidate_order_hash == identity.candidate_order_hash
        && report.candidate_counts == *identity.candidate_counts
        && report.source_fingerprints == *identity.source_fingerprints
        && report.repair_max_tier == 3
        && report.baseline_practical_dps == baseline_practical_dps
}

#[allow(clippy::too_many_arguments)]
fn compare_production_pair_seed(
    left_primary: f32,
    left_survival: f32,
    left_path: &str,
    left_instance_id: &str,
    right_primary: f32,
    right_survival: f32,
    right_path: &str,
    right_instance_id: &str,
) -> std::cmp::Ordering {
    right_primary
        .total_cmp(&left_primary)
        .then(right_survival.total_cmp(&left_survival))
        .then(left_path.cmp(right_path))
        .then(left_instance_id.cmp(right_instance_id))
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn oracle_process_shard(
    engine: &gd_search::search::SearchEngine<'_>,
    baseline: &Build,
    baseline_primary: f32,
    baseline_survival: f32,
    negligible_relative_threshold: f32,
    shard: usize,
    total_shards: usize,
    input_hash: &str,
    owner_save_hash: Option<&str>,
    data_fingerprint: &str,
    semantic_fingerprint: &str,
    evaluator_semantic_version: &str,
    candidate_order_hash: &str,
    candidate_counts: &BTreeMap<String, usize>,
    source_fingerprints: &BTreeMap<String, String>,
    slot_a: Slot,
    candidates_a: &[OracleCandidate],
    slot_b: Slot,
    candidates_b: &[OracleCandidate],
) -> OracleShardReport {
    oracle_process_shard_impl(
        engine,
        baseline,
        baseline_primary,
        baseline_survival,
        negligible_relative_threshold,
        shard,
        total_shards,
        input_hash,
        owner_save_hash,
        data_fingerprint,
        semantic_fingerprint,
        evaluator_semantic_version,
        candidate_order_hash,
        candidate_counts,
        source_fingerprints,
        slot_a,
        candidates_a,
        slot_b,
        candidates_b,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn oracle_process_shard_parallel(
    engine: &gd_search::search::SearchEngine<'_>,
    baseline: &Build,
    baseline_primary: f32,
    baseline_survival: f32,
    negligible_relative_threshold: f32,
    shard: usize,
    total_shards: usize,
    input_hash: &str,
    owner_save_hash: Option<&str>,
    data_fingerprint: &str,
    semantic_fingerprint: &str,
    evaluator_semantic_version: &str,
    candidate_order_hash: &str,
    candidate_counts: &BTreeMap<String, usize>,
    source_fingerprints: &BTreeMap<String, String>,
    slot_a: Slot,
    candidates_a: &[OracleCandidate],
    slot_b: Slot,
    candidates_b: &[OracleCandidate],
) -> OracleShardReport {
    oracle_process_shard_impl(
        engine,
        baseline,
        baseline_primary,
        baseline_survival,
        negligible_relative_threshold,
        shard,
        total_shards,
        input_hash,
        owner_save_hash,
        data_fingerprint,
        semantic_fingerprint,
        evaluator_semantic_version,
        candidate_order_hash,
        candidate_counts,
        source_fingerprints,
        slot_a,
        candidates_a,
        slot_b,
        candidates_b,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn oracle_process_shard_impl(
    engine: &gd_search::search::SearchEngine<'_>,
    baseline: &Build,
    baseline_primary: f32,
    baseline_survival: f32,
    negligible_relative_threshold: f32,
    shard: usize,
    total_shards: usize,
    input_hash: &str,
    owner_save_hash: Option<&str>,
    data_fingerprint: &str,
    semantic_fingerprint: &str,
    evaluator_semantic_version: &str,
    candidate_order_hash: &str,
    candidate_counts: &BTreeMap<String, usize>,
    source_fingerprints: &BTreeMap<String, String>,
    slot_a: Slot,
    candidates_a: &[OracleCandidate],
    slot_b: Slot,
    candidates_b: &[OracleCandidate],
    parallel: bool,
) -> OracleShardReport {
    let raw_assignments = (candidates_a.len() as u64).saturating_mul(candidates_b.len() as u64);
    let counters_template = OracleCounterReport {
        slot_a: slot_a.name().to_string(),
        slot_b: slot_b.name().to_string(),
        raw_assignments,
        same_instance_rejected: 0,
        legality_rejected: 0,
        policy_rejected: 0,
        repair_stage_rejections: 0,
        frontier_rejected: 0,
        feasible_pairs: 0,
        strict_improvements: 0,
        negligible_improvements: 0,
        reported_repair_evaluations: 0,
        actual_evaluator_calls: 0,
        best: None,
    };
    let started = std::time::Instant::now();
    let process = |(candidate_index_a, candidate_a): (usize, &OracleCandidate)| {
        let mut counters = counters_template.clone();
        counters.raw_assignments = candidates_b.len() as u64;
        for (candidate_index_b, candidate_b) in candidates_b.iter().enumerate() {
            let current_ordinal =
                (candidate_index_a * candidates_b.len() + candidate_index_b) as u64;
            if candidate_a.instance_id == candidate_b.instance_id {
                counters.same_instance_rejected += 1;
                continue;
            }
            let pair = oracle_pair_build(baseline, slot_a, candidate_a, slot_b, candidate_b);
            let repaired = engine.repair_gear_slots(baseline, &pair, &[slot_a, slot_b], 3);
            counters.reported_repair_evaluations += repaired.evaluations;
            if repaired.rejection.is_some() {
                counters.repair_stage_rejections += 1;
            }
            let repair_tier = repaired.highest_tier;
            let working = repaired.working;
            let normalized = engine.normalize_build_for_evaluation(&working);
            let policy_invalid = engine
                .policy_report(&normalized)
                .is_some_and(|report| !report.is_ok());
            if policy_invalid {
                oracle_record_pair_calls(&mut counters, repaired.evaluations, false);
                counters.policy_rejected += 1;
                continue;
            }
            if !engine.gear_build_is_legal(&normalized) {
                oracle_record_pair_calls(&mut counters, repaired.evaluations, false);
                counters.legality_rejected += 1;
                continue;
            }
            oracle_record_pair_calls(&mut counters, repaired.evaluations, true);
            let outcome = engine.evaluate_once(&normalized);
            let point = match engine.archive_point_for_build(&normalized, &outcome) {
                Ok(point) => point,
                Err(_) => {
                    counters.frontier_rejected += 1;
                    continue;
                }
            };
            counters.feasible_pairs += 1;
            let practical_dps = point.primary_value();
            let survival = point.value(gd_search::archive::Dimension::Survival);
            let gain = practical_dps - baseline_primary;
            if gain > 0.0 {
                counters.strict_improvements += 1;
                if gain <= baseline_primary * negligible_relative_threshold {
                    counters.negligible_improvements += 1;
                }
            }
            let best = OracleBestPair {
                slot_a: slot_a.name().to_string(),
                candidate_index_a,
                candidate_a: OracleCandidateReport {
                    path: candidate_a.path.clone(),
                    name: candidate_a.name.clone(),
                    instance_id: candidate_a.instance_id.clone(),
                    source: candidate_a.source.clone(),
                    metadata: candidate_a.metadata.with_final_build(&normalized, slot_a),
                },
                slot_b: slot_b.name().to_string(),
                candidate_index_b,
                candidate_b: OracleCandidateReport {
                    path: candidate_b.path.clone(),
                    name: candidate_b.name.clone(),
                    instance_id: candidate_b.instance_id.clone(),
                    source: candidate_b.source.clone(),
                    metadata: candidate_b.metadata.with_final_build(&normalized, slot_b),
                },
                pair_ordinal: current_ordinal,
                practical_dps,
                survival,
                dps_delta: gain,
                survival_delta: survival - baseline_survival,
                repair_tier,
                secondary_changes: engine.gear_secondary_changes(baseline, &normalized),
            };
            if counters
                .best
                .as_ref()
                .is_none_or(|old| oracle_best_is_better(&best, old))
            {
                counters.best = Some(best);
            }
        }
        counters
    };
    let groups: Vec<OracleCounterReport> = if parallel {
        use rayon::prelude::*;
        candidates_a.par_iter().enumerate().map(process).collect()
    } else {
        candidates_a.iter().enumerate().map(process).collect()
    };
    let mut counters = counters_template;
    counters.raw_assignments = raw_assignments;
    for group in groups {
        counters.same_instance_rejected += group.same_instance_rejected;
        counters.legality_rejected += group.legality_rejected;
        counters.policy_rejected += group.policy_rejected;
        counters.repair_stage_rejections += group.repair_stage_rejections;
        counters.frontier_rejected += group.frontier_rejected;
        counters.feasible_pairs += group.feasible_pairs;
        counters.strict_improvements += group.strict_improvements;
        counters.negligible_improvements += group.negligible_improvements;
        counters.reported_repair_evaluations += group.reported_repair_evaluations;
        counters.actual_evaluator_calls += group.actual_evaluator_calls;
        if let Some(best) = group.best
            && counters
                .best
                .as_ref()
                .is_none_or(|old| oracle_best_is_better(&best, old))
        {
            counters.best = Some(best);
        }
    }
    OracleShardReport {
        format: "gdmm-owner-pair-oracle-shard".to_string(),
        version: 1,
        shard,
        total_shards,
        input_hash: input_hash.to_string(),
        owner_save_hash: owner_save_hash.map(str::to_string),
        data_fingerprint: data_fingerprint.to_string(),
        semantic_fingerprint: semantic_fingerprint.to_string(),
        evaluator_semantic_version: evaluator_semantic_version.to_string(),
        candidate_order_hash: candidate_order_hash.to_string(),
        candidate_counts: candidate_counts.clone(),
        source_fingerprints: source_fingerprints.clone(),
        repair_max_tier: 3,
        baseline_practical_dps: baseline_primary,
        negligible_relative_threshold,
        counters,
        elapsed_seconds: started.elapsed().as_secs_f64(),
    }
}

/// Run the uncapped, deterministic owner-pair validation oracle. Each
/// non-empty unordered slot pair is one resumable JSON shard. This command
/// deliberately does not call the bounded production pair pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_owner_pair_oracle(
    game_dir: &Path,
    spec_path: &Path,
    stash_path: &Path,
    out_dir: &Path,
    selected_shard: Option<usize>,
    resume: bool,
    production_pair_top: usize,
    production_max_evals: u64,
) -> Result<()> {
    use gd_model::build_policy::{PolicyCompile, UserPolicy, compile};

    if production_pair_top == 0 {
        bail!("--production-pair-top must be at least 1");
    }
    if production_max_evals == 0 {
        bail!("--production-max-evals must be at least 1");
    }

    let spec_bytes = std::fs::read(spec_path)
        .with_context(|| format!("cannot read build spec {}", spec_path.display()))?;
    let raw: serde_json::Value = serde_json::from_slice(&spec_bytes)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let stash_bytes = std::fs::read(stash_path)
        .with_context(|| format!("cannot read owned inventory {}", stash_path.display()))?;
    let stash_raw = std::str::from_utf8(&stash_bytes)
        .with_context(|| format!("owned inventory {} is not UTF-8", stash_path.display()))?;
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = super::load_model(game_dir)?;
    let (build, _spec_main, target, _char_cfg) =
        super::parse_build_spec(&raw, &store, &mut vocab, &mut trees, &items, &devotions)?;
    super::validate_improve_rolls(&raw, &build)?;
    let main_skill = build
        .main_skill
        .clone()
        .ok_or_else(|| anyhow::anyhow!("owner pair oracle requires a top-level main_skill"))?;
    let devotion_rules = gd_model::devotions::DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let validator = gd_model::validation::BuildValidator::new(&trees, &items, devotion_rules);
    for warning in validator
        .validate(&build)
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Warning)
    {
        eprintln!("warning: {warning}");
    }
    let user_policy: UserPolicy = raw
        .get("policy")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("invalid top-level policy")?
        .unwrap_or_default();
    let policy_trees: Vec<_> = trees
        .iter()
        .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
        .cloned()
        .collect();
    let policy = compile(
        &user_policy,
        &PolicyCompile {
            baseline: Some(&build),
            trees: &policy_trees,
            items: &items,
            devotions: &devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("invalid top-level policy: {error}"))?;
    let roll_mode = gd_model::rolls::RollMode::Imported;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut evaluator = super::new_evaluator(&trees, &items, &vocab, &devotions);
    evaluator.data_fingerprint = data_fingerprint;
    evaluator.roll_mode = roll_mode;
    super::attach_imported_rolls(&mut evaluator, &build, &items, &vocab)?;
    let profile_name = super::effective_improve_execution_profile(None)
        .expect("the improve default execution profile is always set");
    let rotation = gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset(profile_name)
            .ok_or_else(|| anyhow::anyhow!("unknown execution profile {profile_name:?}"))?,
    );
    let frontier_schema = super::frontier_schema_from_args(&[])?;
    let frontier_cost_weights = super::change_cost_weights_from_spec(&raw, &[])?;
    let cfg = gd_search::search::SearchConfig {
        classes: build.classes,
        main_skill: Some(main_skill),
        budget_evals: None,
        objective: gd_search::search::Objective::Dps,
        baseline: Default::default(),
        constraints: gd_evaluator::quality::BuildConstraints::default(),
        level: build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(3600),
        top_n: 1,
        seed: 42,
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(rotation.clone()),
        execution_profiles: vec![
            gd_evaluator::ensemble::ExecutionSpec::preset(profile_name)
                .expect("validated improve execution profile"),
        ],
        execution_aggregation: Some(gd_evaluator::ensemble::Aggregation::WeightedAverage),
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: gd_search::alns::SearchMode::Alns,
        kernel_repair: None,
        archive: Some(Default::default()),
        frontier_schema: Some(frontier_schema),
        frontier_cost_weights: Some(frontier_cost_weights),
        frontier_baseline: Some(build.clone()),
        diverse: None,
        initial_build: None,
        initial_candidate: None,
        preserve_initial_build: false,
        init_budget_seconds: None,
        locked_items: Vec::new(),
        item_pool: None,
        policy: Some(policy),
        improve_subsystems: None,
        optimize_replacements_only: false,
        search_source: gd_search::search::SearchSource::Hypothetical,
    };
    cfg.validate_frontier().map_err(anyhow::Error::msg)?;
    let engine =
        gd_search::search::SearchEngine::try_new(evaluator, cfg).map_err(anyhow::Error::msg)?;
    let baseline = engine.normalize_build_for_evaluation(&build);
    let baseline_outcome = engine.evaluate_once(&baseline);
    let baseline_point = engine
        .archive_point_for_build(&baseline, &baseline_outcome)
        .map_err(anyhow::Error::msg)?;
    let baseline_primary = baseline_point.primary_value();
    let baseline_survival = baseline_point.value(gd_search::archive::Dimension::Survival);
    let pool = gd_search::item_pool::resolve_physical_pool(stash_raw, &items)
        .map_err(anyhow::Error::msg)?;
    if pool.items.iter().any(|row| !row.is_exact_physical())
        || pool
            .unresolved
            .iter()
            .any(|row| matches!(row.source, Some(InventorySource::LegacyPool { .. })))
    {
        bail!("owner pair oracle requires exact physical inventory rows");
    }
    let source_fingerprints = pool.source_fingerprints.clone();
    let owner_save_hash = raw
        .get("source")
        .and_then(|source| source.get("import_save"))
        .and_then(serde_json::Value::as_str)
        .map(|path| {
            std::fs::read(path)
                .map(|bytes| gd_data::provenance::sha256_hex(&bytes))
                .unwrap_or_else(|_| format!("missing:{path}"))
        });
    let mut input_bytes = spec_bytes;
    input_bytes.push(0);
    input_bytes.extend_from_slice(&stash_bytes);
    let input_hash = gd_data::provenance::sha256_hex(&input_bytes);
    let data_fingerprint = store.provenance.fingerprint();
    let semantic_material = format!(
        "gdmm-owner-pair-oracle-v1:imported:repair-tier3:build-policy:physical-order-path-instance:{}",
        gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION
    );
    let semantic_fingerprint = gd_data::provenance::sha256_hex(semantic_material.as_bytes());
    let rows: Vec<OwnedItemInstance> = pool
        .items
        .into_iter()
        .filter(|row| OwnershipScope::StashAndGdia.allows(&row.source))
        .collect();
    if rows.is_empty() {
        bail!("owned inventory resolves to zero stash/GDIA physical rows");
    }
    let mut candidates_by_slot: BTreeMap<String, Vec<OracleCandidate>> = BTreeMap::new();
    for slot in SLOTS.iter().copied() {
        let candidates = oracle_candidates_for_slot(&engine, &items, &baseline, &rows, slot);
        candidates_by_slot.insert(slot.name().to_string(), candidates);
    }
    let nonempty_slots: Vec<Slot> = SLOTS
        .iter()
        .copied()
        .filter(|slot| {
            candidates_by_slot
                .get(slot.name())
                .is_some_and(|candidates| !candidates.is_empty())
        })
        .collect();
    let candidate_order_hash = oracle_candidate_order_hash(&candidates_by_slot);
    let candidate_counts: BTreeMap<String, usize> = candidates_by_slot
        .iter()
        .map(|(slot, candidates)| (slot.clone(), candidates.len()))
        .collect();
    let identity = OracleIdentity {
        input_hash: &input_hash,
        owner_save_hash: owner_save_hash.as_deref(),
        data_fingerprint: &data_fingerprint,
        semantic_fingerprint: &semantic_fingerprint,
        candidate_order_hash: &candidate_order_hash,
        candidate_counts: &candidate_counts,
        source_fingerprints: &source_fingerprints,
    };
    let mut pairs = Vec::new();
    for (i, slot_a) in nonempty_slots.iter().enumerate() {
        for slot_b in nonempty_slots.iter().skip(i + 1) {
            pairs.push((*slot_a, *slot_b));
        }
    }
    if let Some(shard) = selected_shard
        && shard >= pairs.len()
    {
        bail!(
            "--shard {shard} is outside the {} non-empty slot pairs",
            pairs.len()
        );
    }
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("cannot create oracle output {}", out_dir.display()))?;
    let threshold = 0.001_f32;
    let shard_indices: Vec<usize> =
        selected_shard.map_or_else(|| (0..pairs.len()).collect(), |shard| vec![shard]);
    for shard in shard_indices {
        let path = out_dir.join(format!("shard-{shard:03}.json"));
        if path.exists() {
            if resume {
                continue;
            }
            bail!(
                "oracle shard {} already exists; pass --resume",
                path.display()
            );
        }
        let (slot_a, slot_b) = pairs[shard];
        let candidates_a = candidates_by_slot
            .get(slot_a.name())
            .expect("non-empty slot candidate list");
        let candidates_b = candidates_by_slot
            .get(slot_b.name())
            .expect("non-empty slot candidate list");
        let report = oracle_process_shard_parallel(
            &engine,
            &baseline,
            baseline_primary,
            baseline_survival,
            threshold,
            shard,
            pairs.len(),
            &input_hash,
            owner_save_hash.as_deref(),
            &data_fingerprint,
            &semantic_fingerprint,
            &candidate_order_hash,
            gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
            &candidate_counts,
            &source_fingerprints,
            slot_a,
            candidates_a,
            slot_b,
            candidates_b,
        );
        let encoded = serde_json::to_string_pretty(&report)?;
        write_oracle_file(&path, &encoded)?;
        println!(
            "shard {} {}/{}: {}×{} raw {}, feasible {}, best {:?} ({:.1}s)",
            shard,
            shard + 1,
            pairs.len(),
            slot_a.name(),
            slot_b.name(),
            report.counters.raw_assignments,
            report.counters.feasible_pairs,
            report.counters.best.as_ref().map(|best| best.dps_delta),
            report.elapsed_seconds,
        );
    }
    let mut shard_reports = Vec::new();
    for shard in 0..pairs.len() {
        let path = out_dir.join(format!("shard-{shard:03}.json"));
        if !path.is_file() {
            continue;
        }
        let report: OracleShardReport = serde_json::from_str(&std::fs::read_to_string(&path)?)
            .with_context(|| format!("invalid oracle shard {}", path.display()))?;
        if !oracle_shard_matches_identity(&report, &identity, shard, pairs.len(), baseline_primary)
        {
            bail!(
                "oracle shard {} does not match the current input",
                path.display()
            );
        }
        shard_reports.push(report);
    }
    shard_reports.sort_by_key(|report| report.shard);
    let mut aggregate = OracleAggregateReport {
        format: "gdmm-owner-pair-oracle".to_string(),
        version: 1,
        complete: shard_reports.len() == pairs.len(),
        total_shards: pairs.len(),
        completed_shards: shard_reports.len(),
        input_hash,
        owner_save_hash: owner_save_hash.clone(),
        data_fingerprint,
        semantic_fingerprint,
        evaluator_semantic_version: gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION.to_string(),
        candidate_order_hash,
        repair_max_tier: 3,
        baseline_practical_dps: baseline_primary,
        negligible_relative_threshold: threshold,
        ownership_scope: OwnershipScope::StashAndGdia.name().to_string(),
        source_fingerprints,
        candidate_counts: candidate_counts.clone(),
        shards: shard_reports,
        raw_assignments: 0,
        same_instance_rejected: 0,
        legality_rejected: 0,
        policy_rejected: 0,
        repair_stage_rejections: 0,
        frontier_rejected: 0,
        feasible_pairs: 0,
        strict_improvements: 0,
        negligible_improvements: 0,
        reported_repair_evaluations: 0,
        actual_evaluator_calls: 1,
        best: None,
        production_reachability: None,
    };
    for report in &aggregate.shards {
        let c = &report.counters;
        aggregate.raw_assignments += c.raw_assignments;
        aggregate.same_instance_rejected += c.same_instance_rejected;
        aggregate.legality_rejected += c.legality_rejected;
        aggregate.policy_rejected += c.policy_rejected;
        aggregate.repair_stage_rejections += c.repair_stage_rejections;
        aggregate.frontier_rejected += c.frontier_rejected;
        aggregate.feasible_pairs += c.feasible_pairs;
        aggregate.strict_improvements += c.strict_improvements;
        aggregate.negligible_improvements += c.negligible_improvements;
        aggregate.reported_repair_evaluations += c.reported_repair_evaluations;
        aggregate.actual_evaluator_calls += c.actual_evaluator_calls;
        if let Some(best) = &c.best
            && aggregate
                .best
                .as_ref()
                .is_none_or(|old| oracle_best_is_better(best, old))
        {
            aggregate.best = Some(best.clone());
        }
    }
    let expected_raw_assignments = oracle_raw_assignment_count(
        &nonempty_slots
            .iter()
            .map(|slot| candidates_by_slot.get(slot.name()).map_or(0, Vec::len))
            .collect::<Vec<_>>(),
    );
    if aggregate.complete && aggregate.raw_assignments != expected_raw_assignments {
        bail!(
            "oracle raw assignment accounting mismatch: {} reported, {} expected",
            aggregate.raw_assignments,
            expected_raw_assignments
        );
    }
    if aggregate.complete {
        let (reachability, _reachability_calls) = oracle_production_reachability(
            &engine,
            &baseline,
            aggregate.best.as_ref(),
            &candidates_by_slot,
            &nonempty_slots,
            production_pair_top,
            production_max_evals,
        );
        aggregate.production_reachability = reachability;
    }
    let aggregate_path = out_dir.join("report.json");
    write_oracle_file(&aggregate_path, &serde_json::to_string_pretty(&aggregate)?)?;
    println!(
        "oracle: {}/{} shards, raw {}, feasible {}, strict improvements {}, best {:?}",
        aggregate.completed_shards,
        aggregate.total_shards,
        aggregate.raw_assignments,
        aggregate.feasible_pairs,
        aggregate.strict_improvements,
        aggregate.best.as_ref().map(|best| best.dps_delta),
    );
    Ok(())
}

enum CandidateRow {
    Physical(Box<OwnedItemInstance>),
    General {
        instance_id: String,
        base_record: String,
    },
}

impl CandidateRow {
    fn base_record(&self) -> &str {
        match self {
            Self::Physical(item) => &item.base_record,
            Self::General { base_record, .. } => base_record,
        }
    }

    fn instance_id(&self) -> &str {
        match self {
            Self::Physical(item) => &item.instance_id,
            Self::General { instance_id, .. } => instance_id,
        }
    }

    fn metadata(&self) -> CandidateMetadata {
        match self {
            Self::Physical(item) => CandidateMetadata {
                base: item.base_record.clone(),
                prefix: item.prefix_record.clone(),
                suffix: item.suffix_record.clone(),
                component: item.component_record.clone(),
                augment: item.augment_record.clone(),
                relic_bonus: item.relic_completion_bonus_record.clone(),
                ascended_affix: item.ascended_affix_record.clone(),
                ascended_affix_2h: item.ascended_affix_2h_record.clone(),
                modifier: item.modifier_record.clone(),
                transmute: item.transmute_record.clone(),
                item_seed: item.item_seed,
                component_seed: item.component_seed,
                augment_seed: item.augment_seed,
                seed_rerolls: item.seed_rerolls,
                affix_rerolls: item.affix_rerolls,
            },
            Self::General { base_record, .. } => CandidateMetadata {
                base: base_record.clone(),
                prefix: String::new(),
                suffix: String::new(),
                component: String::new(),
                augment: String::new(),
                relic_bonus: String::new(),
                ascended_affix: String::new(),
                ascended_affix_2h: String::new(),
                modifier: String::new(),
                transmute: String::new(),
                item_seed: 0,
                component_seed: 0,
                augment_seed: 0,
                seed_rerolls: 0,
                affix_rerolls: 0,
            },
        }
    }
}

fn source_kind(source: &InventorySource) -> &'static str {
    match source {
        InventorySource::Equipped { .. } => "Equipped",
        InventorySource::SaveStash { .. } => "SaveStash",
        InventorySource::SaveInventory { .. } => "SaveInventory",
        InventorySource::SharedTransfer { .. } => "SharedTransfer",
        InventorySource::Gdia { .. } => "Gdia",
        InventorySource::LegacyPool { .. } => "LegacyPool",
    }
}

fn source_count_map() -> std::collections::BTreeMap<String, usize> {
    [
        "Equipped",
        "SaveStash",
        "SaveInventory",
        "SharedTransfer",
        "Gdia",
        "LegacyPool",
    ]
    .into_iter()
    .map(|kind| (kind.to_string(), 0))
    .collect()
}

fn format_source_counts(counts: &std::collections::BTreeMap<String, usize>) -> String {
    counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(source, count)| format!("{source}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn reject(
    rejected: &mut Vec<CandidateRejection>,
    buckets: &mut std::collections::BTreeMap<String, usize>,
    item: &str,
    reason: impl Into<String>,
) {
    let reason = reason.into();
    let bucket = reason
        .split_once(':')
        .map_or(reason.as_str(), |(head, _)| head)
        .to_string();
    *buckets.entry(bucket).or_default() += 1;
    rejected.push(CandidateRejection {
        item: item.to_string(),
        reason,
    });
}

fn apply_physical(
    baseline: &Build,
    slot: Slot,
    physical: &OwnedItemInstance,
    items: &ItemDb,
    exact_rolls: bool,
) -> Result<Build, String> {
    let base = items
        .by_path
        .get(&physical.base_record)
        .and_then(|&id| items.items.get(id as usize))
        .ok_or_else(|| format!("unresolved base record: {}", physical.base_record))?;
    for (label, path, pool) in [
        (
            "prefix",
            physical.prefix_record.as_str(),
            items.prefixes.as_slice(),
        ),
        (
            "suffix",
            physical.suffix_record.as_str(),
            items.suffixes.as_slice(),
        ),
        (
            "component",
            physical.component_record.as_str(),
            items.components.as_slice(),
        ),
        (
            "augment",
            physical.augment_record.as_str(),
            items.augments.as_slice(),
        ),
    ] {
        if !path.is_empty() && !pool.iter().any(|item| item.path == path) {
            return Err(format!("unresolved {label} record: {path}"));
        }
    }
    if !physical.prefix_record.is_empty()
        && !gd_model::items::affix_reachable(items, &physical.prefix_record, true, base)
    {
        return Err(format!(
            "prefix record is not reachable from a legal affix pool: {}",
            physical.prefix_record
        ));
    }
    if !physical.suffix_record.is_empty()
        && !gd_model::items::affix_reachable(items, &physical.suffix_record, false, base)
    {
        return Err(format!(
            "suffix record is not reachable from a legal affix pool: {}",
            physical.suffix_record
        ));
    }
    if !physical.relic_completion_bonus_record.is_empty()
        && !items
            .relic_bonuses
            .iter()
            .any(|item| item.path == physical.relic_completion_bonus_record)
    {
        return Err(format!(
            "unresolved relic completion bonus record: {}",
            physical.relic_completion_bonus_record
        ));
    }
    if !physical.relic_completion_bonus_record.is_empty()
        && (slot != Slot::Relic
            || !gd_model::items::relic_bonus_matches_item(
                items,
                &physical.relic_completion_bonus_record,
                base,
            ))
    {
        return Err(format!(
            "relic completion bonus is not legal on {}: {}",
            slot.name(),
            physical.relic_completion_bonus_record
        ));
    }
    // TransmuteRecord is the item's appearance/illusion metadata and has no
    // gameplay contribution. ModifierRecord is the old crafting-bonus field;
    // no corresponding gameplay source exists in ItemDb, so fail closed when
    // it is populated instead of claiming an exact score.
    if !physical.modifier_record.is_empty() {
        return Err(format!(
            "unmodeled crafting modifier record: {}",
            physical.modifier_record
        ));
    }
    if !physical.ascended_affix_2h_record.is_empty() {
        return Err(format!(
            "unmodeled transfer-stash two-handed Ascended record: {}",
            physical.ascended_affix_2h_record
        ));
    }
    let ascended = physical.ascended_affix_record.as_str();
    if !ascended.is_empty() {
        if gd_model::items::affix_ascended_tier(items, ascended).is_none() {
            return Err(format!("unresolved Ascended bonus record: {ascended}"));
        }
        if !gd_model::items::ascended_affix_allowed_on(items, ascended, base) {
            return Err(format!(
                "Ascended bonus is not legal on base item: {ascended}"
            ));
        }
    }
    let mut candidate = baseline.clone();
    candidate
        .gear
        .items
        .insert(slot, physical.base_record.clone());
    candidate.gear.prefix.remove(&slot);
    candidate.gear.suffix.remove(&slot);
    candidate.gear.ascended.remove(&slot);
    candidate.gear.component.remove(&slot);
    candidate.gear.augment.remove(&slot);
    if !physical.prefix_record.is_empty() {
        candidate
            .gear
            .prefix
            .insert(slot, physical.prefix_record.clone());
    }
    if !physical.suffix_record.is_empty() {
        candidate
            .gear
            .suffix
            .insert(slot, physical.suffix_record.clone());
    }
    if !ascended.is_empty() {
        candidate.gear.ascended.insert(slot, ascended.to_string());
    }
    if !physical.component_record.is_empty() {
        candidate
            .gear
            .component
            .insert(slot, physical.component_record.clone());
    }
    if !physical.augment_record.is_empty() {
        candidate
            .gear
            .augment
            .insert(slot, physical.augment_record.clone());
    }
    if slot == Slot::Relic {
        candidate.gear.relic_bonus = (!physical.relic_completion_bonus_record.is_empty())
            .then(|| physical.relic_completion_bonus_record.clone());
    }
    if exact_rolls {
        candidate.rolls.insert(
            slot.name().to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: physical.item_seed,
                component_seed: physical.component_seed,
                augment_seed: physical.augment_seed,
                seed_rerolls: physical.seed_rerolls,
                affix_rerolls: physical.affix_rerolls,
            },
        );
    } else {
        candidate.rolls.remove(slot.name());
    }
    Ok(candidate)
}

/// An equipped physical row remains owned by its current slot. It can be
/// considered only for that same slot; unknown equipment labels fail closed
/// because the active one-slot model cannot prove that the copy is free.
fn equipped_source_matches_slot(source: &InventorySource, target: Slot) -> Result<(), String> {
    let InventorySource::Equipped { slot, .. } = source else {
        return Ok(());
    };
    let normalized = slot.to_ascii_lowercase();
    let equipped = match normalized.as_str() {
        "head" => Slot::Head,
        "shoulders" => Slot::Shoulders,
        "chest" => Slot::Chest,
        "hands" => Slot::Hands,
        "legs" => Slot::Legs,
        "waist" => Slot::Waist,
        "feet" => Slot::Feet,
        "amulet" => Slot::Amulet,
        "medal" => Slot::Medal,
        "relic" => Slot::Relic,
        "ring 1" => Slot::Ring1,
        "ring 2" => Slot::Ring2,
        "primary weapon 0" | "alternate weapon 0" => Slot::MainHand,
        "primary weapon 1" | "alternate weapon 1" => Slot::OffHand,
        _ => {
            return Err(format!(
                "equipped physical source slot is unknown: {slot:?}; refusing to duplicate it"
            ));
        }
    };
    if equipped == target {
        Ok(())
    } else {
        Err(format!(
            "physical item is already equipped in {}; cannot place it in {}",
            equipped.name(),
            target.name()
        ))
    }
}

fn apply_general(baseline: &Build, slot: Slot, base_record: &str) -> Result<Build, String> {
    let mut candidate = baseline.clone();
    candidate.gear.items.insert(slot, base_record.to_string());
    candidate.gear.prefix.remove(&slot);
    candidate.gear.suffix.remove(&slot);
    candidate.gear.ascended.remove(&slot);
    candidate.gear.component.remove(&slot);
    candidate.gear.augment.remove(&slot);
    if slot == Slot::Relic {
        candidate.gear.relic_bonus = None;
    }
    Ok(candidate)
}

fn copy_pair_slot(mut out: Build, slot: Slot, source: &Build) -> Build {
    for (dst, src) in [(&mut out.gear.items, &source.gear.items)] {
        if let Some(path) = src.get(&slot) {
            dst.insert(slot, path.clone());
        } else {
            dst.remove(&slot);
        }
    }
    for (dst, src) in [
        (&mut out.gear.prefix, &source.gear.prefix),
        (&mut out.gear.suffix, &source.gear.suffix),
        (&mut out.gear.ascended, &source.gear.ascended),
        (&mut out.gear.component, &source.gear.component),
        (&mut out.gear.augment, &source.gear.augment),
    ] {
        if let Some(path) = src.get(&slot) {
            dst.insert(slot, path.clone());
        } else {
            dst.remove(&slot);
        }
    }
    if slot == Slot::Relic {
        out.gear.relic_bonus = source.gear.relic_bonus.clone();
    }
    out.rolls
        .retain(|name, _| !slot.name().eq_ignore_ascii_case(name));
    if let Some((name, seeds)) = source
        .rolls
        .iter()
        .find(|(name, _)| slot.name().eq_ignore_ascii_case(name))
    {
        out.rolls.insert(name.clone(), *seeds);
    }
    out
}

fn pair_build_from_candidates(
    baseline: &Build,
    slot_a: Slot,
    a: &CandEval,
    slot_b: Slot,
    b: &CandEval,
) -> Build {
    let out = copy_pair_slot(baseline.clone(), slot_a, &a.normalized);
    copy_pair_slot(out, slot_b, &b.normalized)
}

fn repair_pair_chain(
    engine: &gd_search::search::SearchEngine<'_>,
    baseline: &Build,
    working: &mut Build,
    slot_a: Slot,
    slot_b: Slot,
    eval_budget: u64,
) -> gd_search::search::LocalGearRepair {
    let repaired =
        engine.repair_gear_slots_bounded(baseline, working, &[slot_a, slot_b], 3, eval_budget);
    *working = repaired.working.clone();
    repaired
}

/// Sweep each unordered slot pair over its best exact first-pass candidates.
/// Stops at `max_evals`; the skipped combination count shows when the result
/// is incomplete.
#[allow(clippy::too_many_arguments)]
fn pairs_pass(
    engine: &gd_search::search::SearchEngine<'_>,
    items: &ItemDb,
    baseline: &Build,
    baseline_primary: f32,
    baseline_survival: f32,
    seeds: &[(Slot, Vec<CandEval>)],
    max_evals: u64,
) -> (Option<PairReport>, bool, u64, u64) {
    let total_combinations: u64 = (0..seeds.len())
        .flat_map(|i| (i + 1..seeds.len()).map(move |j| (i, j)))
        .map(|(i, j)| {
            seeds[i]
                .1
                .iter()
                .flat_map(|a| {
                    seeds[j].1.iter().filter(move |b| {
                        a.scored.instance_id.starts_with("general:")
                            || a.scored.instance_id != b.scored.instance_id
                    })
                })
                .count() as u64
        })
        .sum();
    let mut evals = 0u64;
    let mut best: Option<(f32, f32, PairReport)> = None; // (primary, survival, report)
    let mut capped = false;
    let mut combinations_seen = 0u64;
    'budget: for i in 0..seeds.len() {
        for j in i + 1..seeds.len() {
            let (slot_a, alts_a) = &seeds[i];
            let (slot_b, alts_b) = &seeds[j];
            for a in alts_a {
                for b in alts_b {
                    if !a.scored.instance_id.starts_with("general:")
                        && a.scored.instance_id == b.scored.instance_id
                    {
                        continue; // one physical copy cannot go into both slots
                    }
                    combinations_seen += 1;
                    if evals >= max_evals {
                        capped = true;
                        break 'budget;
                    }
                    let mut working = pair_build_from_candidates(baseline, *slot_a, a, *slot_b, b);
                    let repaired = repair_pair_chain(
                        engine,
                        baseline,
                        &mut working,
                        *slot_a,
                        *slot_b,
                        max_evals.saturating_sub(evals),
                    );
                    evals += repaired.evaluations;
                    let repair_tier = repaired.working_tier;
                    if !engine.gear_build_is_legal(&working) {
                        continue;
                    }
                    if evals >= max_evals {
                        capped = true;
                        break 'budget;
                    }
                    let item_a = items
                        .by_path
                        .get(&a.scored.path)
                        .map(|&id| &items.items[id as usize]);
                    let item_b = items
                        .by_path
                        .get(&b.scored.path)
                        .map(|&id| &items.items[id as usize]);
                    let (Some(item_a), Some(item_b)) = (item_a, item_b) else {
                        continue;
                    };
                    let normalized = engine.normalize_build_for_evaluation(&working);
                    let secondary_changes = engine.gear_secondary_changes(baseline, &normalized);
                    let outcome = engine.evaluate_once(&normalized);
                    let point = match engine.archive_point_for_build(&normalized, &outcome) {
                        Ok(point) => point,
                        Err(_) => continue,
                    };
                    evals += 1;
                    let primary = point.primary_value();
                    let survival = point.value(gd_search::archive::Dimension::Survival);
                    let better = match &best {
                        None => primary > baseline_primary,
                        Some((bp, bs, _)) => primary > *bp || (primary == *bp && survival > *bs),
                    };
                    if better {
                        best = Some((
                            primary,
                            survival,
                            PairReport {
                                slot_a: slot_a.name().to_string(),
                                item_a: a.scored.path.clone(),
                                name_a: item_a.name.clone(),
                                instance_id_a: a.scored.instance_id.clone(),
                                slot_b: slot_b.name().to_string(),
                                item_b: b.scored.path.clone(),
                                name_b: item_b.name.clone(),
                                instance_id_b: b.scored.instance_id.clone(),
                                component_a: working
                                    .gear
                                    .component
                                    .get(slot_a)
                                    .cloned()
                                    .unwrap_or_default(),
                                augment_a: working
                                    .gear
                                    .augment
                                    .get(slot_a)
                                    .cloned()
                                    .unwrap_or_default(),
                                component_b: working
                                    .gear
                                    .component
                                    .get(slot_b)
                                    .cloned()
                                    .unwrap_or_default(),
                                augment_b: working
                                    .gear
                                    .augment
                                    .get(slot_b)
                                    .cloned()
                                    .unwrap_or_default(),
                                relic_bonus_a: if *slot_a == Slot::Relic {
                                    working.gear.relic_bonus.clone().unwrap_or_default()
                                } else {
                                    String::new()
                                },
                                relic_bonus_b: if *slot_b == Slot::Relic {
                                    working.gear.relic_bonus.clone().unwrap_or_default()
                                } else {
                                    String::new()
                                },
                                repair_tier,
                                secondary_changes,
                                dps_delta: primary - baseline_primary,
                                survival_delta: survival - baseline_survival,
                            },
                        ));
                    }
                }
            }
        }
    }
    let skipped = if capped {
        total_combinations
            .saturating_sub(combinations_seen)
            .saturating_add(1)
    } else {
        0
    };
    (best.map(|(_, _, report)| report), capped, skipped, evals)
}

/// Render the markdown report printed to stdout.
pub(crate) fn render_markdown(report: &SwapReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "# gdmm gear swap");
    let _ = writeln!(
        out,
        "\n- execution profile: `{}`\n- evaluations: {}\n- repair beam: {} exact Tier-0 candidates per slot; advice is not complete",
        report.execution_profile, report.evaluations, report.repair_beam
    );
    let _ = writeln!(
        out,
        "- ownership scope: `{}`\n- owned pool: {} entries, {} resolved, {} included, {} unresolved rows",
        report.stash.ownership_scope,
        report.stash.entries,
        report.stash.resolved,
        report.stash.included,
        report.stash.unresolved,
    );
    if !report.stash.unresolved_reasons.is_empty() {
        let _ = writeln!(
            out,
            "- unresolved details: {}",
            report.stash.unresolved_reasons.join("; ")
        );
    }
    let _ = writeln!(
        out,
        "- source counts: {}",
        format_source_counts(&report.stash.source_counts)
    );
    if let Some(assumptions) = &report.session_assumptions {
        let _ = writeln!(out, "\n## session assumptions\n\n```json");
        let _ = writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(assumptions).unwrap_or_else(|_| "{}".to_string())
        );
        let _ = writeln!(out, "```\n");
    }
    let excluded = report
        .stash
        .excluded_by_policy
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(source, count)| format!("{source}={count}"))
        .collect::<Vec<_>>();
    let _ = writeln!(
        out,
        "- excluded by ownership policy: {}",
        if excluded.is_empty() {
            "none".to_string()
        } else {
            excluded.join(", ")
        }
    );
    if let Some(pair) = &report.best_pair {
        let _ = writeln!(
            out,
            "- best pair: {} `{}` [{}] × {} `{}` [{}] (Δdps {:+.0}, Δsurvival {:+.3}, repair tier {})",
            pair.slot_a,
            pair.name_a,
            pair.instance_id_a,
            pair.slot_b,
            pair.name_b,
            pair.instance_id_b,
            pair.dps_delta,
            pair.survival_delta,
            pair.repair_tier
        );
        let _ = writeln!(
            out,
            "  final addons: {} component `{}` augment `{}` relic bonus `{}`; {} component `{}` augment `{}` relic bonus `{}`",
            pair.slot_a,
            pair.component_a,
            pair.augment_a,
            pair.relic_bonus_a,
            pair.slot_b,
            pair.component_b,
            pair.augment_b,
            pair.relic_bonus_b
        );
        if !pair.secondary_changes.is_empty() {
            let _ = writeln!(
                out,
                "  secondary changes: {}",
                pair.secondary_changes.join("; ")
            );
        }
    } else if report.pairs_capped {
        let _ = writeln!(out, "- best pair: none found before the evaluation cap");
    }
    if report.pairs_capped {
        let _ = writeln!(
            out,
            "- PAIRS CAP HIT: {} combinations were never evaluated; raise --max-evals for a complete sweep",
            report.pairs_skipped_combinations
        );
    }
    for slot in &report.slots {
        let current = slot.current_name.as_deref().unwrap_or("<unknown>");
        let _ = writeln!(
            out,
            "\n## {}\n\ncurrent: {current} — baseline dps {:.0}, survival {:.3}",
            slot.slot, slot.baseline_dps, slot.baseline_survival
        );
        if !slot.upgrade_found {
            let _ = writeln!(
                out,
                "\nno upgrade found among {} candidate(s)",
                slot.candidates_evaluated
            );
        } else {
            let _ = writeln!(
                out,
                "\nupgrade found among {} candidate(s):",
                slot.candidates_evaluated
            );
        }
        let _ = writeln!(
            out,
            "\nTier-0: {} exact, repair: {} evaluated, {} skipped by exact Tier-0 beam (bounded; not complete)",
            slot.tier0_evaluated, slot.repair_evaluated, slot.repair_skipped
        );
        if !slot.alternatives.is_empty() {
            let _ = writeln!(
                out,
                "\n| alternative | instance | Δ practical dps | Δ survival | confidence (absolute/relative) | repair | secondary changes | rolls |"
            );
            let _ = writeln!(out, "|---|---|---|---|---|---|---|---|");
            for alt in &slot.alternatives {
                let _ = writeln!(
                    out,
                    "| {} (`{}`) | `{}` | {:+.0} | {:+.3} | {}/{} | {} | {} | {} |",
                    alt.name,
                    alt.item,
                    alt.instance_id,
                    alt.dps_delta,
                    alt.survival_delta,
                    alt.confidence_absolute,
                    alt.confidence_relative,
                    alt.repair_tier,
                    if alt.secondary_changes.is_empty() {
                        "-".to_string()
                    } else {
                        alt.secondary_changes.join("; ")
                    },
                    if alt.roll_uncertain {
                        "general base scan; no physical roll identity"
                    } else {
                        "-"
                    }
                );
            }
        }
        if !slot.rejected.is_empty() {
            let _ = writeln!(out, "\nrejected: {}", slot.rejected.len());
            for rejection in slot.rejected.iter().take(5) {
                let _ = writeln!(out, "- {}: {}", rejection.item, rejection.reason);
            }
            if slot.rejected.len() > 5 {
                let _ = writeln!(out, "- … and {} more", slot.rejected.len() - 5);
            }
        }
    }
    out
}

/// Write the JSON report atomically.
pub(crate) fn save_report(report: &SwapReport, path: &std::path::Path) -> Result<()> {
    gd_search::durable_io::write_json_pretty(path, report).map_err(anyhow::Error::msg)?;
    println!("wrote gear-swap report to {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::{Field, FieldValue, Record};
    use gd_model::devotions::DevotionDb;
    use gd_model::items::{Classification, Item, SetRecord};
    use gd_model::skills::ClassTree;

    fn skill_record() -> Record {
        Record {
            path: "records/skills/test/main.dbr".to_string(),
            type_name: "Skill_AttackSpell".to_string(),
            fields: vec![
                Field {
                    name: "skillMaxLevel".to_string(),
                    values: vec![FieldValue::Float(16.0)],
                },
                Field {
                    name: "skillUltimateLevel".to_string(),
                    values: vec![FieldValue::Float(20.0)],
                },
                Field {
                    name: "offensivePhysicalMin".to_string(),
                    values: vec![FieldValue::Float(1_000.0)],
                },
                Field {
                    name: "offensivePhysicalMax".to_string(),
                    values: vec![FieldValue::Float(2_000.0)],
                },
            ],
        }
    }

    fn gear_item(id: u32, path: &str, name: &str, slot: Slot, two_hand: bool) -> Item {
        Item {
            id,
            path: path.to_string(),
            type_name: String::new(),
            name: name.to_string(),
            slot,
            level: 1,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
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
            two_hand,
        }
    }

    /// The strict tiny model with a planted per-slot upgrade chain.
    fn tiny_model() -> LoadedModel {
        let store = gd_model::store::Store {
            records: std::collections::HashMap::new(),
            tags: std::collections::HashMap::new(),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let skill = gd_model::skills::parse_skill(&skill_record(), &store, &mut vocab);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "Tiny One".to_string(),
                mastery: skill.clone(),
                skills: vec![skill.clone()],
            },
            ClassTree {
                id: 2,
                name: "Tiny Two".to_string(),
                mastery: skill.clone(),
                skills: Vec::new(),
            },
        ];
        let mut items = gd_model::items::ItemDb::default();
        let records = [
            gear_item(
                0,
                "records/items/gearhead/tiny_head.dbr",
                "Tiny Head",
                Slot::Head,
                false,
            ),
            gear_item(
                1,
                "records/items/gearhead/tiny_head_better.dbr",
                "Tiny Better Head",
                Slot::Head,
                false,
            ),
            gear_item(
                2,
                "records/items/gearchest/tiny_chest.dbr",
                "Tiny Chest",
                Slot::Chest,
                false,
            ),
            gear_item(
                3,
                "records/items/gearchest/tiny_chest_better.dbr",
                "Tiny Better Chest",
                Slot::Chest,
                false,
            ),
            gear_item(
                4,
                "records/items/gearoffhand/tiny_board.dbr",
                "Tiny Board",
                Slot::OffHand,
                false,
            ),
            gear_item(
                5,
                "records/items/gearweapon/tiny_maul.dbr",
                "Tiny Maul",
                Slot::MainHand,
                true,
            ),
        ];
        for item in records {
            items.by_path.insert(item.path.clone(), item.id);
            items.by_slot[gd_model::items::slot_index(item.slot)].push(item.id);
            let mut item = item;
            if item.path.ends_with("better.dbr") || item.path.ends_with("maul.dbr") {
                item.stats
                    .push((vocab.intern("offensivePhysicalMin"), 10_000.0));
                item.stats
                    .push((vocab.intern("offensivePhysicalMax"), 10_000.0));
            }
            items.items.push(item);
        }
        LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions: DevotionDb {
                constellations: std::collections::HashMap::new(),
                names: std::collections::HashMap::new(),
                star_stats: std::collections::HashMap::new(),
                affinity: std::collections::HashMap::new(),
                procs: std::collections::HashMap::new(),
            },
        }
    }

    static STASH_FILE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn spec_with_gear(
        gear: serde_json::Value,
        policy: Option<serde_json::Value>,
    ) -> serde_json::Value {
        let mut spec = serde_json::json!({
            "classes": [1, 2],
            "mastery": [16, 16],
            "attributes": [0, 0, 0],
            "skills": {"records/skills/test/main.dbr": 16},
            "devotions": [],
            "devotion_stars": [],
            "gear": gear,
            "main_skill": "records/skills/test/main.dbr"
        });
        if let Some(policy) = policy {
            spec["policy"] = policy;
        }
        spec
    }

    fn write_stash(paths: &[&str]) -> std::path::PathBuf {
        let entries: Vec<serde_json::Value> = paths
            .iter()
            .enumerate()
            .map(|(index, path)| serde_json::json!({"gdia_id": index, "base_record": path, "name": "stash item"}))
            .collect();
        write_stash_entries(entries)
    }

    fn write_stash_entries(entries: Vec<serde_json::Value>) -> std::path::PathBuf {
        let document = serde_json::json!({ "schema": "gdmm-item-pool-v2", "source_db_sha256": "test", "items": entries });
        let path = std::env::temp_dir().join(format!(
            "gdmm-gearswap-test-{}-{}.json",
            std::process::id(),
            STASH_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&path, serde_json::to_string(&document).unwrap()).unwrap();
        path
    }

    fn write_legacy_stash(path_value: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "gdmm-gearswap-legacy-test-{}-{}.json",
            std::process::id(),
            STASH_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let rows = [serde_json::json!({ "record_path": path_value })];
        std::fs::write(&path, serde_json::to_string(&rows).unwrap()).unwrap();
        path
    }

    fn swap_options(stash: &std::path::Path, pairs: bool) -> SwapOptions<'_> {
        SwapOptions {
            stash_path: Some(stash),
            general: false,
            ownership_scope: OwnershipScope::StashAndGdia,
            execution_profile: None,
            pairs,
            pair_top: 6,
            max_evals: 20000,
            top: 3,
            repair_beam: 8,
        }
    }

    fn general_options() -> SwapOptions<'static> {
        SwapOptions {
            stash_path: None,
            general: true,
            ownership_scope: OwnershipScope::StashAndGdia,
            execution_profile: None,
            pairs: false,
            pair_top: 6,
            max_evals: 20_000,
            top: 3,
            repair_beam: 8,
        }
    }

    fn head_slot(report: &SwapReport) -> &SlotReport {
        report.slots.iter().find(|s| s.slot == "Head").unwrap()
    }

    #[test]
    fn planted_upgrade_is_found_and_ranked_first() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Off Hand": {"item": "records/items/gearoffhand/tiny_board.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearchest/tiny_chest_better.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert!(head.upgrade_found);
        assert_eq!(head.alternatives[0].name, "Tiny Better Head");
        assert!(head.alternatives[0].dps_delta > 0.0);
        assert!(!head.alternatives[0].roll_uncertain);
        assert!(report.stash.skipped.is_empty());
        // The chest upgrade is not a Head candidate; the equipped board and
        // the better chest never enter the Head sweep.
        assert_eq!(head.candidates_evaluated, 1);
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn selected_swap_delta_matches_independent_session_comparison() {
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let stash = write_stash_entries(vec![serde_json::json!({
            "gdia_id": 0,
            "base_record": "records/items/gearhead/tiny_head_better.dbr",
            "item_seed": 17
        })]);
        let report = run_swap(&raw, tiny_model(), &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        let alternative = &head.alternatives[0];

        // Rebuild the selected candidate independently from the same typed
        // fixture and compare it through the session contract. This checks
        // the structured baseline/delta fields without depending on CLI
        // markdown or the operation's candidate-pool implementation.
        let mut model = tiny_model();
        let (baseline, main_skill, target, _cfg) = super::super::parse_build_spec(
            &raw,
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .unwrap();
        let stash_raw = std::fs::read_to_string(&stash).unwrap();
        let pool = gd_search::item_pool::resolve_physical_pool(&stash_raw, &model.items).unwrap();
        let owned = &pool.items[0];
        let mut ambiguous = owned.clone();
        ambiguous.ascended_affix_2h_record = "records/ascended2h/unverified.dbr".into();
        assert!(
            apply_physical(&baseline, Slot::Head, &ambiguous, &model.items, true)
                .unwrap_err()
                .contains("unmodeled transfer-stash two-handed Ascended record")
        );
        assert_eq!(
            owned.source,
            gd_model::inventory::InventorySource::Gdia {
                db_sha256: "test".to_string(),
                gdia_id: 0,
            }
        );
        assert_eq!(report.stash.source_counts.get("Gdia"), Some(&1));
        assert_eq!(report.stash.entries, 1);
        assert_eq!(report.stash.resolved, 1);
        assert_eq!(report.stash.included, 1);
        let candidate = apply_physical(&baseline, Slot::Head, owned, &model.items, true).unwrap();
        assert!(!candidate.rolls.is_empty());
        let expected_rolls =
            gd_model::build_spec::imported_slot_rolls(&model.items, &model.vocab, &candidate)
                .unwrap();
        let head_seeds = candidate.rolls.get("Head").unwrap();
        assert_eq!(head_seeds.item_seed, owned.item_seed);
        assert_eq!(head_seeds.component_seed, owned.component_seed);
        assert_eq!(head_seeds.augment_seed, owned.augment_seed);
        assert_eq!(head_seeds.seed_rerolls, owned.seed_rerolls);
        assert_eq!(head_seeds.affix_rerolls, owned.affix_rerolls);
        let rotation = gd_rotation::RotationConfig::for_profile(
            gd_model::execution::ExecutionProfile::preset("practical").unwrap(),
        );
        let fingerprint = gd_evaluator::hashes::hash_str(0, &model.store.provenance.fingerprint());
        let mut runtime = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &model.devotions,
            &model.vocab,
            fingerprint,
            gd_model::rolls::RollMode::Imported,
            &baseline,
        )
        .unwrap();
        let mut session = EvaluationSession::new(
            &mut runtime,
            baseline,
            SessionContext {
                target,
                rotation: Some(rotation),
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let expected_build = candidate.clone();
        let named = session.compare_named("selected-swap", candidate).unwrap();
        let expected_runtime = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &model.devotions,
            &model.vocab,
            fingerprint,
            gd_model::rolls::RollMode::Imported,
            &expected_build,
        )
        .unwrap();
        let expected = gd_rotation::evaluate_rotation_targets(
            expected_runtime.evaluator(),
            &expected_build,
            main_skill.as_deref(),
            &[target],
            &gd_model::charsheet::CharConfig::from_allocations(
                expected_build.level,
                expected_build.attributes,
                expected_build.mastery,
            ),
            &gd_rotation::RotationConfig::for_profile(
                gd_model::execution::ExecutionProfile::preset("practical").unwrap(),
            ),
        )
        .into_iter()
        .next()
        .unwrap();
        assert_eq!(
            &*expected_runtime.evaluator().imported_slot_rolls,
            &expected_rolls
        );
        let dps = named.delta.metrics.dps;
        assert!((named.candidate.dps_total() - expected.dps_total()).abs() < 1e-4);
        assert!((head.baseline_dps - dps.current.unwrap()).abs() < 1e-4);
        assert!((alternative.dps_delta - dps.delta.unwrap()).abs() < 1e-4);
        assert_eq!(alternative.repair_tier, 0);
        assert!(!alternative.roll_uncertain);
        assert_eq!(alternative.instance_id, owned.instance_id);
        assert_eq!(alternative.item_seed, owned.item_seed);
        assert_eq!(alternative.component_seed, owned.component_seed);
        assert_eq!(alternative.augment_seed, owned.augment_seed);
        assert_eq!(alternative.seed_rerolls, owned.seed_rerolls);
        assert_eq!(alternative.affix_rerolls, owned.affix_rerolls);
        assert_eq!(alternative.base, owned.base_record);
        assert_eq!(alternative.prefix, owned.prefix_record);
        assert_eq!(alternative.suffix, owned.suffix_record);
        assert_eq!(alternative.component, owned.component_record);
        assert_eq!(alternative.augment, owned.augment_record);
        assert_eq!(alternative.relic_bonus, owned.relic_completion_bonus_record);
        assert_eq!(alternative.ascended_affix, owned.ascended_affix_record);
        assert_eq!(
            alternative.ascended_affix_2h,
            owned.ascended_affix_2h_record
        );
        assert_eq!(alternative.modifier, owned.modifier_record);
        assert_eq!(alternative.transmute, owned.transmute_record);
        let report_json = serde_json::to_value(&report).unwrap();
        for key in [
            "format",
            "version",
            "generated",
            "execution_profile",
            "stash",
            "evaluations",
            "repair_beam",
            "pairs_capped",
            "pairs_skipped_combinations",
            "slots",
            "best_pair",
            "session_assumptions",
        ] {
            assert!(report_json.get(key).is_some(), "missing report field {key}");
        }
        let assumptions = &report_json["session_assumptions"];
        assert_eq!(assumptions["target"]["da"], 0.0);
        assert_eq!(assumptions["target"]["armor"], 0.0);
        assert_eq!(assumptions["target"]["absorption"], 0.0);
        assert!(assumptions["execution"].is_null());
        assert_eq!(
            assumptions["execution_profiles"][0]["profile"]["duration_seconds"],
            30.0
        );
        assert_eq!(
            assumptions["execution_profiles"][0]["profile"]["max_apm"],
            90.0
        );
        assert_eq!(assumptions["rotation"]["duration_seconds"], 30.0);
        assert_eq!(assumptions["rotation"]["use_filler"], true);
        assert!(assumptions["policy"]["identity"].is_number());
        assert!(assumptions["policy"]["change_limits"].is_object());
        assert_eq!(assumptions["roll"]["mode"], "imported");
        assert!(assumptions["roll"]["identity"].is_number());
        assert!(assumptions["provenance"]["data_fingerprint"].is_number());
        assert!(assumptions["provenance"]["evaluator_semantic_identity"].is_number());
        assert!(assumptions["confidence"]["absolute"].is_string());
        assert!(assumptions["confidence"]["relative"].is_string());
        assert!(assumptions["approximation"].is_array());
        for key in [
            "ownership_scope",
            "entries",
            "resolved",
            "included",
            "unresolved",
            "source_counts",
            "excluded_by_policy",
            "skipped",
            "unresolved_reasons",
        ] {
            assert!(
                report_json["stash"].get(key).is_some(),
                "missing stash field {key}"
            );
        }
        for key in [
            "slot",
            "current",
            "current_name",
            "baseline_dps",
            "baseline_survival",
            "candidates_evaluated",
            "tier0_evaluated",
            "repair_evaluated",
            "repair_skipped",
            "rejected",
            "rejection_buckets",
            "upgrade_found",
            "alternatives",
        ] {
            assert!(
                report_json["slots"][0].get(key).is_some(),
                "missing slot field {key}"
            );
        }
        for key in [
            "item",
            "instance_id",
            "base",
            "prefix",
            "suffix",
            "component",
            "augment",
            "relic_bonus",
            "ascended_affix",
            "ascended_affix_2h",
            "modifier",
            "transmute",
            "item_seed",
            "component_seed",
            "augment_seed",
            "seed_rerolls",
            "affix_rerolls",
            "name",
            "dps_delta",
            "survival_delta",
            "confidence_absolute",
            "confidence_relative",
            "roll_uncertain",
            "repair_tier",
            "secondary_changes",
        ] {
            assert!(
                report_json["slots"][0]["alternatives"][0]
                    .get(key)
                    .is_some(),
                "missing alternative field {key}"
            );
        }
        assert_eq!(report.format, "gdmm-gear-swap");
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn frozen_slot_is_rejected_by_policy_not_swept() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            Some(serde_json::json!({"gear": {"slots": {"Head": {"base": "frozen"}}}})),
        );
        let stash = write_stash(&["records/items/gearhead/tiny_head_better.dbr"]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert!(!head.upgrade_found);
        assert!(head.alternatives.is_empty());
        assert_eq!(head.candidates_evaluated, 0);
        assert!(
            head.rejected
                .iter()
                .any(|r| r.reason.contains("policy or locks"))
        );
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn fragment_lock_blocks_swapping_the_matched_piece_away() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            Some(serde_json::json!({"gear": {"legacy_locks": [
                {"fragment": "tiny head", "count": 1}
            ]}})),
        );
        let stash = write_stash(&["records/items/gearhead/tiny_head_better.dbr"]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert!(!head.upgrade_found);
        assert!(
            head.rejected
                .iter()
                .any(|r| r.reason.contains("policy or locks"))
        );
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn two_hander_with_offhand_equipped_is_illegal() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Off Hand": {"item": "records/items/gearoffhand/tiny_board.dbr"}
            }),
            None,
        );
        let stash = write_stash(&["records/items/gearweapon/tiny_maul.dbr"]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        // The maul is a MainHand record; it is not a Head candidate.
        let head = head_slot(&report);
        assert!(!head.upgrade_found);
        assert_eq!(head.candidates_evaluated, 0);
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn pairs_passes_complete_physical_candidates() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Chest": {"item": "records/items/gearchest/tiny_chest.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearchest/tiny_chest_better.dbr",
        ]);
        let options = swap_options(&stash, true);
        let report = run_swap(&raw, model, &options).unwrap();
        let pair = report
            .best_pair
            .as_ref()
            .expect("pair advice should find both upgrades");
        assert_eq!(pair.slot_a, "Head");
        assert_eq!(pair.slot_b, "Chest");
        assert_ne!(pair.instance_id_a, pair.instance_id_b);
        assert!(pair.dps_delta > 0.0);
        assert!(!pair.secondary_changes.is_empty());
        let markdown = render_markdown(&report);
        assert!(markdown.contains(&pair.instance_id_a));
        assert!(markdown.contains(&pair.instance_id_b));
        let _ = std::fs::remove_file(&stash);

        let mut general = general_options();
        general.pairs = true;
        let report = run_swap(&raw, tiny_model(), &general).unwrap();
        let pair = report.best_pair.expect("general pair advice should run");
        assert!(pair.instance_id_a.starts_with("general:"));
        assert!(pair.instance_id_b.starts_with("general:"));
    }

    #[test]
    fn pairs_find_synergy_that_neither_single_can_improve() {
        let mut model = tiny_model();
        let flat_min = model.vocab.intern("offensivePhysicalMin");
        let flat_max = model.vocab.intern("offensivePhysicalMax");
        for path in [
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearchest/tiny_chest_better.dbr",
        ] {
            let id = *model.items.by_path.get(path).unwrap() as usize;
            model.items.items[id].stats.clear();
            model.items.items[id].set = Some("pair-set".to_string());
        }
        model.items.sets.insert(
            "pair-set".to_string(),
            SetRecord {
                path: "pair-set".to_string(),
                name: "Pair Set".to_string(),
                members: vec![
                    "records/items/gearhead/tiny_head_better.dbr".to_string(),
                    "records/items/gearchest/tiny_chest_better.dbr".to_string(),
                ],
                stats: vec![Vec::new(), vec![(flat_min, 20_000.0), (flat_max, 20_000.0)]],
                conversions: Vec::new(),
                skill_bonuses: Vec::new(),
                mastery_bonuses: Vec::new(),
                skill_modifiers: Vec::new(),
                granted_skills: Vec::new(),
                dual_wield_melee: Vec::new(),
                dual_wield_ranged: Vec::new(),
            },
        );
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Chest": {"item": "records/items/gearchest/tiny_chest.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearchest/tiny_chest_better.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, true)).unwrap();
        let pair = report
            .best_pair
            .as_ref()
            .expect("pair-only set synergy should be found");
        assert!(pair.dps_delta > 0.0);
        assert!(
            pair.repair_tier >= 2,
            "pair should report its final repair layer"
        );
        assert!(!head_slot(&report).upgrade_found);
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn pairs_allow_two_physical_copies_of_the_same_base() {
        let mut model = tiny_model();
        let flat_min = model.vocab.intern("offensivePhysicalMin");
        let flat_max = model.vocab.intern("offensivePhysicalMax");
        let mut ring = gear_item(
            6,
            "records/items/gearring/ring.dbr",
            "Ring",
            Slot::Ring1,
            false,
        );
        let mut better = gear_item(
            7,
            "records/items/gearring/ring_better.dbr",
            "Better Ring",
            Slot::Ring1,
            false,
        );
        ring.stats = vec![(flat_min, 1.0), (flat_max, 1.0)];
        better.stats = vec![(flat_min, 5_000.0), (flat_max, 5_000.0)];
        for item in [ring, better] {
            model.items.by_path.insert(item.path.clone(), item.id);
            model.items.by_slot[gd_model::items::slot_index(item.slot)].push(item.id);
            model.items.items.push(item);
        }
        let raw = spec_with_gear(
            serde_json::json!({
                "Ring 1": {"item": "records/items/gearring/ring.dbr"},
                "Ring 2": {"item": "records/items/gearring/ring.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearring/ring_better.dbr",
            "records/items/gearring/ring_better.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, true)).unwrap();
        let pair = report
            .best_pair
            .as_ref()
            .expect("two copies of one base should form a pair");
        assert_eq!(pair.item_a, pair.item_b);
        assert_ne!(pair.instance_id_a, pair.instance_id_b);
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn pairs_do_not_count_same_instance_rejection_as_cap_skips() {
        let mut model = tiny_model();
        let flat_min = model.vocab.intern("offensivePhysicalMin");
        let flat_max = model.vocab.intern("offensivePhysicalMax");
        let mut ring = gear_item(
            6,
            "records/items/gearring/ring.dbr",
            "Ring",
            Slot::Ring1,
            false,
        );
        ring.stats = vec![(flat_min, 5_000.0), (flat_max, 5_000.0)];
        model.items.by_path.insert(ring.path.clone(), ring.id);
        model.items.by_slot[gd_model::items::slot_index(ring.slot)].push(ring.id);
        model.items.items.push(ring);
        let raw = spec_with_gear(
            serde_json::json!({
                "Ring 1": {"item": "records/items/gearring/ring.dbr"},
                "Ring 2": {"item": "records/items/gearring/ring.dbr"}
            }),
            None,
        );
        let stash = write_stash(&["records/items/gearring/ring.dbr"]);
        let mut options = swap_options(&stash, true);
        options.max_evals = 1;
        let report = run_swap(&raw, model, &options).unwrap();
        assert!(report.best_pair.is_none());
        assert!(!report.pairs_capped);
        assert_eq!(report.pairs_skipped_combinations, 0);
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn pairs_report_cap_when_repair_budget_is_exhausted() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Chest": {"item": "records/items/gearchest/tiny_chest.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearchest/tiny_chest_better.dbr",
        ]);
        let mut options = swap_options(&stash, true);
        options.max_evals = 1;
        let report = run_swap(&raw, model, &options).unwrap();
        assert!(report.pairs_capped);
        assert!(report.pairs_skipped_combinations > 0);
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn pairs_retain_two_hand_to_one_hand_plus_offhand_transition() {
        let mut model = tiny_model();
        let flat_min = model.vocab.intern("offensivePhysicalMin");
        let flat_max = model.vocab.intern("offensivePhysicalMax");
        let mut sword = gear_item(
            6,
            "records/items/gearweapon/tiny_sword.dbr",
            "Tiny Sword",
            Slot::MainHand,
            false,
        );
        sword.type_name = "WeaponMelee_Sword".to_string();
        sword.dual_wield_melee = true;
        sword.base_attack_speed = 1.0;
        sword.set = Some("weapon-pair".to_string());
        sword.stats = vec![(flat_min, 30_000.0), (flat_max, 30_000.0)];
        model.items.by_path.insert(sword.path.clone(), sword.id);
        model.items.by_slot[gd_model::items::slot_index(sword.slot)].push(sword.id);
        model.items.items.push(sword);
        model.items.sets.insert(
            "weapon-pair".to_string(),
            SetRecord {
                path: "weapon-pair".to_string(),
                name: "Weapon Pair".to_string(),
                members: vec!["records/items/gearweapon/tiny_sword.dbr".to_string()],
                stats: vec![
                    Vec::new(),
                    vec![(flat_min, 100_000.0), (flat_max, 100_000.0)],
                ],
                conversions: Vec::new(),
                skill_bonuses: Vec::new(),
                mastery_bonuses: Vec::new(),
                skill_modifiers: Vec::new(),
                granted_skills: Vec::new(),
                dual_wield_melee: vec![false, true],
                dual_wield_ranged: Vec::new(),
            },
        );
        let raw = spec_with_gear(
            serde_json::json!({
                "Main Hand": {"item": "records/items/gearweapon/tiny_maul.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearweapon/tiny_sword.dbr",
            "records/items/gearweapon/tiny_sword.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, true)).unwrap();
        let pair = report.best_pair.as_ref().unwrap_or_else(|| {
            panic!(
                "pair should retain individually illegal weapon transition\n{}",
                render_markdown(&report)
            )
        });
        assert_eq!(pair.slot_a, "Main Hand");
        assert_eq!(pair.slot_b, "Off Hand");
        assert!(pair.dps_delta > 0.0);
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn no_upgrade_is_reported_honestly() {
        let model = tiny_model();
        // The baseline already wears the best items; nothing beats it.
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head_better.dbr"}
            }),
            None,
        );
        let stash = write_stash(&["records/items/gearhead/tiny_head.dbr"]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert!(!head.upgrade_found);
        assert_eq!(head.candidates_evaluated, 1);
        assert!(head.alternatives.is_empty());
        let _ = std::fs::remove_file(&stash);
    }

    #[test]
    fn duplicate_physical_copies_remain_distinct_candidates() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/gearhead/tiny_head_better.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert_eq!(head.candidates_evaluated, 2);
        assert_eq!(head.alternatives.len(), 2);
        assert_ne!(
            head.alternatives[0].instance_id,
            head.alternatives[1].instance_id
        );
        let markdown = render_markdown(&report);
        assert!(markdown.contains("gdia:test:0"));
        assert!(markdown.contains("gdia:test:1"));
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn equipped_physical_rows_cannot_be_duplicated_into_another_slot() {
        let source = InventorySource::Equipped {
            save_sha256: "save".to_string(),
            slot: "Ring 1".to_string(),
        };
        assert!(equipped_source_matches_slot(&source, Slot::Ring1).is_ok());
        let reason = equipped_source_matches_slot(&source, Slot::Ring2).unwrap_err();
        assert!(reason.contains("already equipped in Ring 1"));

        let alternate_weapon = InventorySource::Equipped {
            save_sha256: "save".to_string(),
            slot: "alternate weapon 1".to_string(),
        };
        assert!(equipped_source_matches_slot(&alternate_weapon, Slot::OffHand).is_ok());

        let unknown = InventorySource::Equipped {
            save_sha256: "save".to_string(),
            slot: "weapon mystery".to_string(),
        };
        let reason = equipped_source_matches_slot(&unknown, Slot::MainHand).unwrap_err();
        assert!(reason.contains("source slot is unknown"));
    }

    #[test]
    fn ownership_scopes_cover_every_inventory_source() {
        let sources = [
            (
                InventorySource::Equipped {
                    save_sha256: "save".into(),
                    slot: "Head".into(),
                },
                false,
                true,
            ),
            (
                InventorySource::SaveStash {
                    save_sha256: "save".into(),
                    tab: 0,
                    index: 0,
                },
                true,
                true,
            ),
            (
                InventorySource::SaveInventory {
                    save_sha256: "save".into(),
                    bag: 0,
                    index: 0,
                },
                false,
                true,
            ),
            (
                InventorySource::SharedTransfer {
                    transfer_sha256: "transfer".into(),
                    file_kind: "stash.gst".into(),
                    tab: 0,
                    index: 0,
                },
                true,
                true,
            ),
            (
                InventorySource::Gdia {
                    db_sha256: "db".into(),
                    gdia_id: 1,
                },
                true,
                true,
            ),
            (
                InventorySource::LegacyPool {
                    pool_id: "legacy".into(),
                    index: 0,
                },
                false,
                false,
            ),
        ];
        for (source, default_allowed, all_owned_allowed) in sources {
            assert_eq!(
                OwnershipScope::StashAndGdia.allows(&source),
                default_allowed,
                "unexpected default policy for {}",
                source_kind(&source)
            );
            assert_eq!(
                OwnershipScope::AllOwned.allows(&source),
                all_owned_allowed,
                "unexpected all-owned policy for {}",
                source_kind(&source)
            );
        }
    }

    #[test]
    fn default_scope_reports_excluded_exact_sources() {
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let sources = [
            InventorySource::Equipped {
                save_sha256: "save".into(),
                slot: "Head".into(),
            },
            InventorySource::SaveStash {
                save_sha256: "save".into(),
                tab: 0,
                index: 1,
            },
            InventorySource::SaveInventory {
                save_sha256: "save".into(),
                bag: 0,
                index: 2,
            },
            InventorySource::SharedTransfer {
                transfer_sha256: "transfer".into(),
                file_kind: "stash.gst".into(),
                tab: 0,
                index: 3,
            },
            InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: 4,
            },
        ];
        let items = sources
            .into_iter()
            .map(|source| {
                serde_json::json!({
                    "instance_id": source.instance_id(),
                    "source": source,
                    "position": null,
                    "base_record": "records/items/gearhead/tiny_head_better.dbr",
                    "prefix_record": "", "suffix_record": "", "modifier_record": "",
                    "transmute_record": "", "component_record": "",
                    "relic_completion_bonus_record": "", "augment_record": "",
                    "ascended_affix_record": "", "ascended_affix_2h_record": "",
                    "item_seed": 0, "component_seed": 0, "augment_seed": 0,
                    "seed_rerolls": 0, "affix_rerolls": 0, "stack_count": 1
                })
            })
            .collect::<Vec<_>>();
        let pool = std::env::temp_dir().join(format!(
            "gdmm-gearswap-policy-{}-{}.json",
            std::process::id(),
            STASH_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let document = serde_json::json!({
            "schema": "gdmm-inventory-v1",
            "source_fingerprints": {},
            "items": items,
            "unresolved": []
        });
        std::fs::write(&pool, serde_json::to_string(&document).unwrap()).unwrap();
        let report = run_swap(&raw, tiny_model(), &swap_options(&pool, false)).unwrap();
        assert_eq!(report.stash.ownership_scope, "stash-and-gdia");
        assert_eq!(report.stash.included, 3);
        assert_eq!(report.stash.excluded_by_policy["Equipped"], 1);
        assert_eq!(report.stash.excluded_by_policy["SaveInventory"], 1);
        assert_eq!(report.stash.source_counts["Gdia"], 1);
        assert_eq!(report.stash.source_counts["SharedTransfer"], 1);
        assert_eq!(report.stash.source_counts["SaveStash"], 1);
        let markdown = render_markdown(&report);
        assert!(markdown.contains("ownership scope: `stash-and-gdia`"));
        assert!(markdown.contains("excluded by ownership policy: Equipped=1, SaveInventory=1"));
        let mut all_owned = swap_options(&pool, false);
        all_owned.ownership_scope = OwnershipScope::AllOwned;
        let report = run_swap(&raw, tiny_model(), &all_owned).unwrap();
        assert_eq!(report.stash.ownership_scope, "all-owned");
        assert_eq!(report.stash.included, 5);
        assert!(
            report
                .stash
                .excluded_by_policy
                .values()
                .all(|count| *count == 0)
        );
        let _ = std::fs::remove_file(pool);
    }

    #[test]
    fn final_repair_metadata_uses_build_addons_instead_of_source_row() {
        let mut build = Build::default();
        build
            .gear
            .items
            .insert(Slot::MainHand, "final-base".to_string());
        build
            .gear
            .component
            .insert(Slot::MainHand, "final-component".to_string());
        build
            .gear
            .augment
            .insert(Slot::MainHand, "final-augment".to_string());
        build.gear.relic_bonus = Some("baseline-relic-bonus".to_string());
        let source = CandidateMetadata {
            base: "source-base".to_string(),
            prefix: "source-prefix".to_string(),
            suffix: "source-suffix".to_string(),
            component: "source-component".to_string(),
            augment: "source-augment".to_string(),
            relic_bonus: "source-relic".to_string(),
            ascended_affix: String::new(),
            ascended_affix_2h: String::new(),
            modifier: String::new(),
            transmute: String::new(),
            item_seed: 1,
            component_seed: 2,
            augment_seed: 3,
            seed_rerolls: 0,
            affix_rerolls: 0,
        };
        let final_metadata = source.with_final_build(&build, Slot::MainHand);
        assert_eq!(final_metadata.base, "final-base");
        assert_eq!(final_metadata.component, "final-component");
        assert_eq!(final_metadata.augment, "final-augment");
        assert_eq!(final_metadata.prefix, "");
        assert_eq!(final_metadata.relic_bonus, "");
        assert_eq!(final_metadata.item_seed, 1);
    }

    #[test]
    fn physical_seed_identities_are_reconstructed_and_scored_independently() {
        let model = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let stash = write_stash_entries(vec![
            serde_json::json!({
                "gdia_id": 1,
                "base_record": "records/items/gearhead/tiny_head_better.dbr",
                "item_seed": 1
            }),
            serde_json::json!({
                "gdia_id": 2,
                "base_record": "records/items/gearhead/tiny_head_better.dbr",
                "item_seed": 2
            }),
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert_eq!(head.candidates_evaluated, 2);
        assert_eq!(head.alternatives.len(), 2);
        assert_ne!(
            head.alternatives[0].instance_id,
            head.alternatives[1].instance_id
        );
        assert_ne!(
            head.alternatives[0].item_seed, head.alternatives[1].item_seed,
            "reports must retain each physical roll identity"
        );
        assert_ne!(
            head.alternatives[0].dps_delta, head.alternatives[1].dps_delta,
            "distinct physical seeds must reach evaluation, not only reporting"
        );
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn general_mode_is_explicit_and_scans_player_usable_bases() {
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let report = run_swap(&raw, tiny_model(), &general_options()).unwrap();
        let head = head_slot(&report);
        assert!(head.upgrade_found);
        assert!(head.alternatives[0].instance_id.starts_with("general:"));
        assert!(head.alternatives[0].roll_uncertain);
    }

    #[test]
    fn owned_mode_rejects_legacy_pool_rows() {
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let stash = write_legacy_stash("records/items/gearhead/tiny_head_better.dbr");
        let error = match run_swap(&raw, tiny_model(), &swap_options(&stash, false)) {
            Ok(_) => panic!("legacy owned rows must fail closed"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("rejects legacy"));
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn owned_mode_rejects_valid_plus_stale_pool_before_recommendations() {
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
            }),
            None,
        );
        let stash = write_stash(&[
            "records/items/gearhead/tiny_head_better.dbr",
            "records/items/missing/not-in-db.dbr",
        ]);
        let error = match run_swap(&raw, tiny_model(), &swap_options(&stash, false)) {
            Ok(_) => panic!("owned recommendations must fail closed on a stale row"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("refusing partial recommendations"));
        assert!(message.contains("records/items/missing/not-in-db.dbr"));
        let _ = std::fs::remove_file(stash);
    }

    #[test]
    fn oracle_raw_count_is_the_complete_cross_slot_assignment_count() {
        assert_eq!(
            oracle_raw_assignment_count(&[
                291, 223, 299, 238, 232, 172, 272, 166, 182, 153, 153, 1292, 1196,
            ]),
            10_031_068
        );
        assert_eq!(oracle_actual_calls_for_pair(0, false), 1);
        assert_eq!(oracle_actual_calls_for_pair(7, true), 9);
    }

    #[test]
    fn oracle_counter_records_repair_and_final_evaluator_calls_once() {
        let mut counters = OracleCounterReport::default();
        oracle_record_pair_calls(&mut counters, 7, true);
        assert_eq!(counters.actual_evaluator_calls, 9);
        let mut rejected = OracleCounterReport::default();
        oracle_record_pair_calls(&mut rejected, 7, false);
        assert_eq!(rejected.actual_evaluator_calls, 8);
    }

    #[test]
    fn oracle_report_publication_leaves_no_partial_file() {
        let path = std::env::temp_dir().join(format!(
            "gdmm-owner-oracle-atomic-{}-{}.json",
            std::process::id(),
            STASH_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        write_oracle_file(&path, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let temporary = path.with_file_name(format!(
            ".{}.tmp-{}",
            path.file_name().unwrap().to_str().unwrap(),
            std::process::id()
        ));
        assert!(!temporary.exists());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn oracle_resume_rejects_stale_input_identity() {
        let counts = BTreeMap::from([(String::from("Head"), 2_usize)]);
        let sources = BTreeMap::from([(String::from("gdia"), String::from("db"))]);
        let identity = OracleIdentity {
            input_hash: "input-a",
            owner_save_hash: Some("save-a"),
            data_fingerprint: "data-a",
            semantic_fingerprint: "semantic-a",
            candidate_order_hash: "order-a",
            candidate_counts: &counts,
            source_fingerprints: &sources,
        };
        let mut report = OracleShardReport {
            format: "gdmm-owner-pair-oracle-shard".to_string(),
            version: 1,
            shard: 0,
            total_shards: 1,
            input_hash: "input-a".to_string(),
            owner_save_hash: Some("save-a".to_string()),
            data_fingerprint: "data-a".to_string(),
            semantic_fingerprint: "semantic-a".to_string(),
            evaluator_semantic_version: gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION
                .to_string(),
            candidate_order_hash: "order-a".to_string(),
            candidate_counts: counts.clone(),
            source_fingerprints: sources.clone(),
            repair_max_tier: 3,
            baseline_practical_dps: 100.0,
            negligible_relative_threshold: 0.001,
            counters: OracleCounterReport::default(),
            elapsed_seconds: 0.0,
        };
        assert!(oracle_shard_matches_identity(
            &report, &identity, 0, 1, 100.0
        ));
        report.input_hash = "input-b".to_string();
        assert!(!oracle_shard_matches_identity(
            &report, &identity, 0, 1, 100.0
        ));
    }

    #[test]
    fn oracle_process_shard_enumerates_and_scores_a_complete_pair_set() {
        let LoadedModel {
            store,
            mut vocab,
            mut trees,
            items,
            devotions,
        } = tiny_model();
        let raw = spec_with_gear(
            serde_json::json!({
                "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
                "Chest": {"item": "records/items/gearchest/tiny_chest.dbr"}
            }),
            None,
        );
        let (build, _main, target, _character) = super::super::parse_build_spec(
            &raw, &store, &mut vocab, &mut trees, &items, &devotions,
        )
        .unwrap();
        let mut evaluator = super::super::new_evaluator(&trees, &items, &vocab, &devotions);
        evaluator.roll_mode = gd_model::rolls::RollMode::Nominal;
        let cfg = gd_search::search::SearchConfig {
            classes: build.classes,
            main_skill: build.main_skill.clone(),
            budget_evals: None,
            objective: gd_search::search::Objective::Dps,
            baseline: Default::default(),
            constraints: gd_evaluator::quality::BuildConstraints::default(),
            level: build.level.max(1),
            enemy_resist: target.resists,
            enemy_da: target.da,
            enemy_armor: target.armor,
            enemy_absorption: target.absorption,
            enemy_freeze_eligible: target.freeze_eligible,
            enemy_pack_size: target.pack_size,
            enemy_pack_radius: target.pack_radius,
            beam_width: 8,
            timeout: std::time::Duration::from_secs(60),
            top_n: 1,
            seed: 42,
            roll_mode: gd_model::rolls::RollMode::Nominal,
            skill_budget: None,
            attribute_budget: None,
            devotion_budget: None,
            rotation: None,
            execution_profiles: Vec::new(),
            execution_aggregation: None,
            execution_primary_target: None,
            execution_primary: None,
            execution_floor: None,
            search_mode: gd_search::alns::SearchMode::Alns,
            kernel_repair: None,
            archive: Some(Default::default()),
            frontier_schema: None,
            frontier_cost_weights: None,
            frontier_baseline: None,
            diverse: None,
            initial_build: None,
            initial_candidate: None,
            preserve_initial_build: false,
            init_budget_seconds: None,
            locked_items: Vec::new(),
            item_pool: None,
            policy: None,
            improve_subsystems: None,
            optimize_replacements_only: false,
            search_source: gd_search::search::SearchSource::Hypothetical,
        };
        let engine = gd_search::search::SearchEngine::try_new(evaluator, cfg).unwrap();
        let baseline = engine.normalize_build_for_evaluation(&build);
        let baseline_outcome = engine.evaluate_once(&baseline);
        let baseline_point = engine
            .archive_point_for_build(&baseline, &baseline_outcome)
            .unwrap();
        let baseline_primary = baseline_point.primary_value();
        let baseline_survival = baseline_point.value(gd_search::archive::Dimension::Survival);
        let mut head_a = baseline.clone();
        head_a.gear.items.insert(
            Slot::Head,
            "records/items/gearhead/tiny_head.dbr".to_string(),
        );
        let mut head_b = baseline.clone();
        head_b.gear.items.insert(
            Slot::Head,
            "records/items/gearhead/tiny_head_better.dbr".to_string(),
        );
        let mut chest = baseline.clone();
        chest.gear.items.insert(
            Slot::Chest,
            "records/items/gearchest/tiny_chest_better.dbr".to_string(),
        );
        let candidate = |build: Build, id: &str, path: &str| OracleCandidate {
            path: path.to_string(),
            name: path.to_string(),
            instance_id: id.to_string(),
            source: InventorySource::Gdia {
                db_sha256: "test".to_string(),
                gdia_id: id.parse().unwrap_or(0),
            },
            metadata: CandidateRow::General {
                instance_id: id.to_string(),
                base_record: path.to_string(),
            }
            .metadata(),
            build,
        };
        let heads = vec![
            candidate(head_a, "same", "records/items/gearhead/tiny_head.dbr"),
            candidate(
                head_b,
                "other",
                "records/items/gearhead/tiny_head_better.dbr",
            ),
        ];
        let chests = vec![candidate(
            chest,
            "same",
            "records/items/gearchest/tiny_chest_better.dbr",
        )];
        let candidate_counts =
            BTreeMap::from([(String::from("Head"), 2), (String::from("Chest"), 1)]);
        let source_fingerprints = BTreeMap::from([(String::from("gdia"), String::from("test"))]);
        let report = oracle_process_shard(
            &engine,
            &baseline,
            baseline_primary,
            baseline_survival,
            0.001,
            0,
            1,
            "input",
            None,
            "data",
            "semantic",
            gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
            "order",
            &candidate_counts,
            &source_fingerprints,
            Slot::Head,
            &heads,
            Slot::Chest,
            &chests,
        );
        let parallel_report = oracle_process_shard_parallel(
            &engine,
            &baseline,
            baseline_primary,
            baseline_survival,
            0.001,
            0,
            1,
            "input",
            None,
            "data",
            "semantic",
            gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
            "order",
            &candidate_counts,
            &source_fingerprints,
            Slot::Head,
            &heads,
            Slot::Chest,
            &chests,
        );
        assert_eq!(
            serde_json::to_string(&report.counters).unwrap(),
            serde_json::to_string(&parallel_report.counters).unwrap(),
            "parallel oracle must preserve counters, ordinals, and tie-breaking"
        );
        assert_eq!(report.counters.raw_assignments, 2);
        assert_eq!(report.counters.same_instance_rejected, 1);
        assert_eq!(report.counters.feasible_pairs, 1);
        assert_eq!(
            report.counters.actual_evaluator_calls,
            report.counters.reported_repair_evaluations + 2
        );
        assert_eq!(
            report
                .counters
                .best
                .as_ref()
                .unwrap()
                .candidate_b
                .instance_id,
            "same"
        );
    }

    #[test]
    fn oracle_pair_copy_preserves_distinct_physical_rolls() {
        let mut baseline = Build::default();
        baseline
            .gear
            .items
            .insert(Slot::Head, "old-head".to_string());
        baseline
            .gear
            .items
            .insert(Slot::Hands, "old-hands".to_string());
        let mut head = Build::default();
        head.gear.items.insert(Slot::Head, "new-head".to_string());
        head.rolls.insert(
            "Head".to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 11,
                component_seed: 12,
                augment_seed: 13,
                seed_rerolls: 1,
                affix_rerolls: 2,
            },
        );
        let mut hands = Build::default();
        hands
            .gear
            .items
            .insert(Slot::Hands, "new-hands".to_string());
        hands.rolls.insert(
            "Hands".to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 21,
                component_seed: 22,
                augment_seed: 23,
                seed_rerolls: 3,
                affix_rerolls: 4,
            },
        );
        let paired = oracle_pair_build(
            &baseline,
            Slot::Head,
            &OracleCandidate {
                path: "new-head".to_string(),
                name: "new head".to_string(),
                instance_id: "gdia:1".to_string(),
                source: InventorySource::Gdia {
                    db_sha256: "db".to_string(),
                    gdia_id: 1,
                },
                metadata: CandidateRow::General {
                    instance_id: "general".to_string(),
                    base_record: "new-head".to_string(),
                }
                .metadata(),
                build: head,
            },
            Slot::Hands,
            &OracleCandidate {
                path: "new-hands".to_string(),
                name: "new hands".to_string(),
                instance_id: "gdia:2".to_string(),
                source: InventorySource::Gdia {
                    db_sha256: "db".to_string(),
                    gdia_id: 2,
                },
                metadata: CandidateRow::General {
                    instance_id: "general".to_string(),
                    base_record: "new-hands".to_string(),
                }
                .metadata(),
                build: hands,
            },
        );
        assert_eq!(paired.gear.items[&Slot::Head], "new-head");
        assert_eq!(paired.gear.items[&Slot::Hands], "new-hands");
        assert_eq!(paired.rolls["Head"].item_seed, 11);
        assert_eq!(paired.rolls["Hands"].item_seed, 21);
    }

    #[test]
    fn production_pair_seed_order_is_shared_by_replay() {
        let mut keys = [
            ("z-item", "z-id", 100.0_f32, 10.0_f32),
            ("a-item", "a-id", 100.0_f32, 10.0_f32),
            ("m-item", "m-id", 101.0_f32, 0.0_f32),
        ];
        keys.sort_by(
            |(left_path, left_id, left_primary, left_survival),
             (right_path, right_id, right_primary, right_survival)| {
                compare_production_pair_seed(
                    *left_primary,
                    *left_survival,
                    left_path,
                    left_id,
                    *right_primary,
                    *right_survival,
                    right_path,
                    right_id,
                )
            },
        );
        assert_eq!(
            keys.iter().map(|key| key.0).collect::<Vec<_>>(),
            vec!["m-item", "a-item", "z-item"]
        );
    }
}
