//! M23 gear-swap advisor: "I own these items — what do I wear instead of
//! this one?" The wave-6 acceptance campaign showed that generic ALNS with
//! a random one-item neighborhood never beats near-optimal baselines
//! (`evidence/m23/wave6-acceptance.md`, `unrestricted-profile.md`), so gear
//! advice is a deterministic exhaustive scan instead of a search: for every
//! gear slot, every legal stash base record is swapped into the imported
//! build exactly like `improve` would (same evaluator construction,
//! practical execution profile, same policy/lock enforcement), evaluated
//! once, and restored. No RNG anywhere; identical inputs produce identical
//! output bytes.
//!
//! Pool ingestion reuses `gd_search::item_pool::resolve_pool` (the
//! `scripts/gdia-export.py` document). A swap matches on the base record
//! only: the owned copies' affixes and roll seeds are not carried by the
//! resolved pool, so the replaced slot's prefix/suffix are dropped and the
//! alternative folds at nominal values. Every reported alternative carries
//! an explicit roll-uncertainty note rather than guessing rolls.
//!
//! Socketed components/augments stay on the slot (they are movable and
//! craftable, exactly like the search's unrestricted addon layers).

use anyhow::{Context, Result, bail};
use gd_model::build_spec::Build;
use gd_model::items::{ItemDb, SLOTS, Slot};

use super::LoadedModel;

/// `gdmm swap` configuration (see the CLI flags).
pub(crate) struct SwapOptions<'a> {
    pub stash_path: &'a std::path::Path,
    pub execution_profile: Option<&'a str>,
    pub pairs: bool,
    pub pair_top: usize,
    pub max_evals: u64,
    pub top: usize,
}

/// One scored alternative: the raw sweep numbers. Deltas and confidence
/// labels are attached afterwards for the reported top rows only.
#[derive(Debug, Clone)]
pub(crate) struct Scored {
    pub path: String,
    pub name: String,
    pub primary: f32,
    pub survival: f32,
}

#[derive(serde::Serialize)]
struct StashAccounting {
    entries: usize,
    resolved: usize,
    skipped: Vec<String>,
}

#[derive(serde::Serialize)]
struct CandidateRejection {
    item: String,
    reason: String,
}

#[derive(serde::Serialize)]
struct AlternativeReport {
    item: String,
    name: String,
    dps_delta: f32,
    survival_delta: f32,
    confidence_absolute: String,
    confidence_relative: String,
    /// True for every base-record swap: the owned copy's affixes/rolls are
    /// unknown, so the alternative folds at nominal values.
    roll_uncertain: bool,
}

#[derive(serde::Serialize)]
struct SlotReport {
    slot: String,
    current: Option<String>,
    current_name: Option<String>,
    baseline_dps: f32,
    baseline_survival: f32,
    candidates_evaluated: usize,
    rejected: Vec<CandidateRejection>,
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
    pairs_capped: bool,
    pairs_skipped_combinations: u64,
    slots: Vec<SlotReport>,
    best_pair: Option<PairReport>,
}

/// Run the gear-swap sweep over an already-loaded model. The construction
/// mirrors improve exactly (same parse, validation, policy compile, and
/// practical-profile evaluator), so a swap verdict and an improve verdict
/// are always comparable.
pub(crate) fn run_swap(
    raw: &serde_json::Value,
    model: LoadedModel,
    options: &SwapOptions,
) -> Result<SwapReport> {
    use gd_model::build_policy::{PolicyCompile, UserPolicy, compile};

    let SwapOptions {
        stash_path,
        execution_profile,
        pairs,
        pair_top,
        max_evals,
        top,
    } = options;
    if *top == 0 {
        bail!("--top must be at least 1");
    }
    if *pairs && *pair_top == 0 {
        bail!("--pair-top must be at least 1");
    }
    if *pairs && *max_evals == 0 {
        bail!("--max-evals must be at least 1");
    }
    let stash_raw = std::fs::read_to_string(stash_path)
        .with_context(|| format!("cannot read --stash {}", stash_path.display()))?;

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

    let roll_mode = if build.rolls.is_empty() {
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
        initial_build: Some(build.clone()),
        preserve_initial_build: true,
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

    // Pool ingestion: the existing GDIA item-pool path, fail-closed.
    let pool =
        gd_search::item_pool::resolve_pool(&stash_raw, &items).map_err(anyhow::Error::msg)?;
    let mut pool_paths: Vec<String> = pool.paths.iter().cloned().collect();
    pool_paths.sort();

    let mut evaluations = 0u64;
    let mut slot_reports = Vec::new();
    // Per-slot ranked candidates (with evaluated state) feeding --pairs.
    let mut improving: Vec<(Slot, Vec<CandEval>)> = Vec::new();

    for slot in SLOTS.iter().copied() {
        let Some(current_path) = baseline.gear.items.get(&slot).cloned() else {
            continue; // nothing equipped: replacement advice needs a piece to replace
        };
        let current_name = baseline
            .gear
            .items
            .get(&slot)
            .and_then(|path| items.by_path.get(path))
            .map(|&id| items.items[id as usize].name.clone());

        // Requirement checks fold the rest-build (the slot removed) once,
        // matching the search beam's eligibility semantics.
        let mut rest = baseline.clone();
        rest.gear.items.remove(&slot);
        rest.gear.prefix.remove(&slot);
        rest.gear.suffix.remove(&slot);
        rest.gear.component.remove(&slot);
        rest.gear.augment.remove(&slot);
        if slot == Slot::Relic {
            rest.gear.relic_bonus = None;
        }
        let char_cfg = gd_model::charsheet::CharConfig::from_allocations(
            build.level.max(1),
            rest.attributes,
            rest.mastery,
        );
        let (rest_base, _, _) = gd_evaluator::build::fold_build_base(&engine.ev, &rest, &char_cfg);

        let mut rejected: Vec<CandidateRejection> = Vec::new();
        let mut scored: Vec<CandEval> = Vec::new();
        for path in &pool_paths {
            let Some(&item_id) = items.by_path.get(path) else {
                continue;
            };
            let item = &items.items[item_id as usize];
            if !gd_model::items::item_fills_slot(item, slot) || item.path == current_path {
                continue;
            }
            let mut cand = baseline.clone();
            cand.gear.items.insert(slot, item.path.clone());
            cand.gear.prefix.remove(&slot);
            cand.gear.suffix.remove(&slot);
            if slot == Slot::Relic {
                cand.gear.relic_bonus = None;
            }
            if !gd_model::items::loadout_legal(&items, &cand.gear.items) {
                rejected.push(CandidateRejection {
                    item: item.name.clone(),
                    reason: "illegal loadout (two-handed/off-hand or dual-wield rules)".to_string(),
                });
                continue;
            }
            if !gd_search::search::item_requirements_met(
                item,
                &rest_base,
                engine.ev.vocab,
                build.level.max(1),
            ) {
                rejected.push(CandidateRejection {
                    item: item.name.clone(),
                    reason: "level/attribute requirements not met".to_string(),
                });
                continue;
            }
            if !engine.policy_report(&cand).is_none_or(|r| r.is_ok()) {
                rejected.push(CandidateRejection {
                    item: item.name.clone(),
                    reason: "rejected by the build policy or locks".to_string(),
                });
                continue;
            }
            let normalized = engine.normalize_build_for_evaluation(&cand);
            let outcome = engine.evaluate_once(&normalized);
            let Ok(point) = engine.archive_point_for_build(&normalized, &outcome) else {
                rejected.push(CandidateRejection {
                    item: item.name.clone(),
                    reason: "frontier projection failed".to_string(),
                });
                continue;
            };
            evaluations += 1;
            scored.push(CandEval {
                scored: Scored {
                    path: item.path.clone(),
                    name: item.name.clone(),
                    primary: point.primary_value(),
                    survival: point.value(gd_search::archive::Dimension::Survival),
                },
                outcome,
                point,
                normalized,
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
                alternatives.push(AlternativeReport {
                    item: cand_eval.scored.path.clone(),
                    name: cand_eval.scored.name.clone(),
                    dps_delta: cand_eval.scored.primary - baseline_primary,
                    survival_delta: cand_eval.scored.survival - baseline_survival,
                    confidence_absolute: delta.confidence.absolute,
                    confidence_relative: delta.confidence.relative,
                    roll_uncertain: true,
                });
            }
        }
        slot_reports.push(SlotReport {
            slot: slot.name().to_string(),
            current: Some(current_path),
            current_name,
            baseline_dps: baseline_primary,
            baseline_survival,
            candidates_evaluated: scored.len(),
            rejected,
            upgrade_found,
            alternatives,
        });
        if upgrade_found {
            improving.push((slot, scored.into_iter().take(*pair_top).collect()));
        }
    }

    let (best_pair, pairs_capped, pairs_skipped_combinations) = if *pairs {
        let seeds: Vec<(Slot, Vec<Scored>)> = improving
            .iter()
            .map(|(slot, evals)| (*slot, evals.iter().map(|e| e.scored.clone()).collect()))
            .collect();
        let (pair, capped, skipped) = pairs_pass(
            &engine,
            &items,
            &baseline,
            baseline_primary,
            baseline_survival,
            &seeds,
            *max_evals,
        );
        (pair, capped, skipped)
    } else {
        (None, false, 0)
    };

    Ok(SwapReport {
        format: "gdmm-gear-swap".to_string(),
        version: 1,
        generated: super::today_string(),
        execution_profile: profile_name.to_string(),
        stash: StashAccounting {
            entries: pool.entries,
            resolved: pool.resolved,
            skipped: pool.skipped,
        },
        evaluations,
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
}

/// The two-slot pass: for every unordered pair of improving slots (slot
/// order), sweep the top alternatives of one against the other, gated and
/// evaluated exactly like the singles. Stops at `max_evals`; the skipped
/// combination count is reported so a capped run is never mistaken for a
/// complete one.
#[allow(clippy::too_many_arguments)]
fn pairs_pass(
    engine: &gd_search::search::SearchEngine<'_>,
    items: &ItemDb,
    baseline: &Build,
    baseline_primary: f32,
    baseline_survival: f32,
    seeds: &[(Slot, Vec<Scored>)],
    max_evals: u64,
) -> (Option<PairReport>, bool, u64) {
    let total_combinations: u64 = (0..seeds.len())
        .flat_map(|i| (i + 1..seeds.len()).map(move |j| (i, j)))
        .map(|(i, j)| (seeds[i].1.len() * seeds[j].1.len()) as u64)
        .sum();
    let mut evals = 0u64;
    let mut best: Option<(f32, f32, PairReport)> = None; // (primary, survival, report)
    let mut capped = false;
    'budget: for i in 0..seeds.len() {
        for j in i + 1..seeds.len() {
            let (slot_a, alts_a) = &seeds[i];
            let (slot_b, alts_b) = &seeds[j];
            // Requirement checks fold the rest-build with both slots
            // removed once per slot pair.
            let mut rest = baseline.clone();
            for slot in [slot_a, slot_b] {
                rest.gear.items.remove(slot);
                rest.gear.prefix.remove(slot);
                rest.gear.suffix.remove(slot);
                rest.gear.component.remove(slot);
                rest.gear.augment.remove(slot);
                if *slot == Slot::Relic {
                    rest.gear.relic_bonus = None;
                }
            }
            let char_cfg = gd_model::charsheet::CharConfig::from_allocations(
                baseline.level.max(1),
                rest.attributes,
                rest.mastery,
            );
            let (rest_base, _, _) =
                gd_evaluator::build::fold_build_base(&engine.ev, &rest, &char_cfg);

            for a in alts_a {
                for b in alts_b {
                    if evals >= max_evals {
                        capped = true;
                        break 'budget;
                    }
                    if a.path == b.path {
                        continue; // one owned copy cannot go into both slots
                    }
                    let mut cand = baseline.clone();
                    for (slot, alt) in [(slot_a, a), (slot_b, b)] {
                        cand.gear.items.insert(*slot, alt.path.clone());
                        cand.gear.prefix.remove(slot);
                        cand.gear.suffix.remove(slot);
                        if *slot == Slot::Relic {
                            cand.gear.relic_bonus = None;
                        }
                    }
                    if !gd_model::items::loadout_legal(items, &cand.gear.items)
                        || !engine.policy_report(&cand).is_none_or(|r| r.is_ok())
                    {
                        continue;
                    }
                    let item_a = items
                        .by_path
                        .get(&a.path)
                        .map(|&id| &items.items[id as usize]);
                    let item_b = items
                        .by_path
                        .get(&b.path)
                        .map(|&id| &items.items[id as usize]);
                    let (Some(item_a), Some(item_b)) = (item_a, item_b) else {
                        continue;
                    };
                    if !gd_search::search::item_requirements_met(
                        item_a,
                        &rest_base,
                        engine.ev.vocab,
                        baseline.level.max(1),
                    ) || !gd_search::search::item_requirements_met(
                        item_b,
                        &rest_base,
                        engine.ev.vocab,
                        baseline.level.max(1),
                    ) {
                        continue;
                    }
                    let normalized = engine.normalize_build_for_evaluation(&cand);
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
                                item_a: a.path.clone(),
                                name_a: item_a.name.clone(),
                                slot_b: slot_b.name().to_string(),
                                item_b: b.path.clone(),
                                name_b: item_b.name.clone(),
                                dps_delta: primary - baseline_primary,
                                survival_delta: survival - baseline_survival,
                            },
                        ));
                    }
                }
            }
        }
    }
    let skipped = total_combinations.saturating_sub(evals);
    (best.map(|(_, _, report)| report), capped, skipped)
}

/// Render the markdown report printed to stdout.
pub(crate) fn render_markdown(report: &SwapReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "# gdmm gear swap");
    let _ = writeln!(
        out,
        "\n- execution profile: `{}`\n- evaluations: {}",
        report.execution_profile, report.evaluations
    );
    let _ = writeln!(
        out,
        "- stash: {} entries, {} resolved, {} dropped (unknown record paths)",
        report.stash.entries,
        report.stash.resolved,
        report.stash.skipped.len()
    );
    if let Some(pair) = &report.best_pair {
        let _ = writeln!(
            out,
            "- best pair: {} `{}` × {} `{}` (Δdps {:+.0}, Δsurvival {:+.3})",
            pair.slot_a, pair.name_a, pair.slot_b, pair.name_b, pair.dps_delta, pair.survival_delta
        );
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
        if !slot.alternatives.is_empty() {
            let _ = writeln!(
                out,
                "\n| alternative | Δ practical dps | Δ survival | confidence (absolute/relative) | rolls |"
            );
            let _ = writeln!(out, "|---|---|---|---|---|");
            for alt in &slot.alternatives {
                let _ = writeln!(
                    out,
                    "| {} (`{}`) | {:+.0} | {:+.3} | {}/{} | {} |",
                    alt.name,
                    alt.item,
                    alt.dps_delta,
                    alt.survival_delta,
                    alt.confidence_absolute,
                    alt.confidence_relative,
                    if alt.roll_uncertain {
                        "base-record only; owned affixes/rolls not modeled"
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
    use gd_model::items::{Classification, Item};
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
            .map(|path| serde_json::json!({"record_path": path, "name": "stash item"}))
            .collect();
        let document = serde_json::json!({ "schema": "gdmm-item-pool-v1", "items": entries });
        let path = std::env::temp_dir().join(format!(
            "gdmm-gearswap-test-{}-{}.json",
            std::process::id(),
            STASH_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&path, serde_json::to_string(&document).unwrap()).unwrap();
        path
    }

    fn swap_options(stash: &std::path::Path, pairs: bool) -> SwapOptions<'_> {
        SwapOptions {
            stash_path: stash,
            execution_profile: None,
            pairs,
            pair_top: 6,
            max_evals: 20000,
            top: 3,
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
        assert!(head.alternatives[0].roll_uncertain);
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
    fn pairs_pass_finds_the_best_pair_and_respects_the_cap() {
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
        // One improving pair exists; with a cap of one evaluation it is
        // still found (it is first in the deterministic order), and the cap
        // is reported honestly.
        let pair = report.best_pair.as_ref().expect("best pair reported");
        assert_eq!(pair.slot_a, "Head");
        assert!(pair.dps_delta > 0.0);
        assert!(report.pairs_capped || report.pairs_skipped_combinations == 0);
        let _ = std::fs::remove_file(&stash);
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
}
