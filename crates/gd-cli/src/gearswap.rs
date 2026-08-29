//! Deterministic one-slot gear advice. Owned mode evaluates exact physical
//! inventory rows, including their affixes, addons, and roll seeds. General
//! mode scans every player-usable base record and uses nominal values.

use anyhow::{Context, Result, bail};
use gd_model::build_spec::Build;
use gd_model::inventory::{InventorySource, OwnedItemInstance};
use gd_model::items::{ItemDb, SLOTS, Slot};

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
        archive: Some(Default::default()),
        frontier_schema: Some(frontier_schema),
        frontier_cost_weights: Some(frontier_cost_weights),
        frontier_baseline: Some(build.clone()),
        diverse: None,
        // Keep every candidate's own imported seeds. The normal improve
        // normalization strips seeds when records change; that is incorrect
        // for an exact physical owned row whose seed belongs to the new item.
        initial_build: None,
        preserve_initial_build: false,
        init_budget_seconds: None,
        locked_items: Vec::new(),
        item_pool: None,
        policy: Some(policy),
        improve_subsystems: None,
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
            entries,
            resolved,
            unresolved,
            source_fingerprints: _,
        } = pool;
        let mut source_counts = source_count_map();
        let mut excluded_by_policy = source_count_map();
        for row in &pool_items {
            *source_counts
                .entry(source_kind(&row.source).to_string())
                .or_default() += 1;
        }
        for row in &unresolved {
            if let Some(source) = &row.source {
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
                    point,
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
                point,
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
                let delta = engine.actionable_delta_with_practical(
                    &baseline,
                    &baseline_outcome,
                    baseline_point,
                    &cand_eval.normalized,
                    &cand_eval.outcome,
                    cand_eval.point,
                    None,
                    None,
                    Some(gd_search::delta::PracticalDpsPair {
                        current: baseline_outcome.result.dps_total(),
                        candidate: cand_eval.outcome.result.dps_total(),
                    }),
                );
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
                b.scored
                    .primary
                    .total_cmp(&a.scored.primary)
                    .then(b.scored.survival.total_cmp(&a.scored.survival))
                    .then(a.scored.path.cmp(&b.scored.path))
                    .then(a.scored.instance_id.cmp(&b.scored.instance_id))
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
    })
}

/// One evaluated slot candidate during the sweep.
struct CandEval {
    scored: Scored,
    outcome: gd_search::search::EvalOutcome,
    point: gd_search::archive::ArchivePoint,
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

#[derive(Clone)]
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
    let mut ascended = Vec::new();
    for (label, path) in [
        ("ascended affix", physical.ascended_affix_record.as_str()),
        (
            "second ascended affix",
            physical.ascended_affix_2h_record.as_str(),
        ),
    ] {
        if path.is_empty() {
            continue;
        }
        let in_prefix = items.prefixes.iter().any(|item| item.path == path);
        let in_suffix = items.suffixes.iter().any(|item| item.path == path);
        if !in_prefix && !in_suffix {
            return Err(format!("unresolved {label} record: {path}"));
        }
        let prefix_legal = in_prefix && gd_model::items::affix_reachable(items, path, true, base);
        let suffix_legal = in_suffix && gd_model::items::affix_reachable(items, path, false, base);
        if !gd_model::items::ascended_affix_allowed_on(items, path, base)
            || (!prefix_legal && !suffix_legal)
        {
            return Err(format!("{label} is not legal on base item: {path}"));
        }
        ascended.push((path.to_string(), prefix_legal, suffix_legal));
    }
    let mut candidate = baseline.clone();
    candidate
        .gear
        .items
        .insert(slot, physical.base_record.clone());
    candidate.gear.prefix.remove(&slot);
    candidate.gear.suffix.remove(&slot);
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
    for (path, in_prefix, in_suffix) in ascended {
        if !candidate.gear.prefix.contains_key(&slot) && in_prefix {
            candidate.gear.prefix.insert(slot, path);
        } else if !candidate.gear.suffix.contains_key(&slot) && in_suffix {
            candidate.gear.suffix.insert(slot, path);
        } else {
            return Err("ascended affix has no compatible free affix slot".to_string());
        }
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
            "records/items/missing/not-in-db.dbr",
        ]);
        let report = run_swap(&raw, model, &swap_options(&stash, false)).unwrap();
        let head = head_slot(&report);
        assert!(head.upgrade_found);
        assert_eq!(head.alternatives[0].name, "Tiny Better Head");
        assert!(head.alternatives[0].dps_delta > 0.0);
        assert!(!head.alternatives[0].roll_uncertain);
        // The unknown stash path is accounted for, never searched.
        assert_eq!(
            report.stash.skipped,
            vec!["records/items/missing/not-in-db.dbr".to_string()]
        );
        // The chest upgrade is not a Head candidate; the equipped board and
        // the better chest never enter the Head sweep.
        assert_eq!(head.candidates_evaluated, 1);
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
}
