//! Build inspection and recommendations from accepted improvement candidates.

use super::{ProductAlternative, ProductInspection, ProductPlotMetrics};
use anyhow::Result;
use gd_model::build_spec::CandidateBuild;
use gd_model::charsheet::CharConfig;
use gd_search::archive::FrontierMetric;
use gd_search::search::SearchEngine;

pub(super) fn practical_dps(point: &gd_search::archive::ArchivePoint) -> f32 {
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

pub(super) fn energy_json(energy: &gd_evaluator::quality::EnergyVerdicts) -> serde_json::Value {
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

pub(super) fn scenario_outcome_json(outcome: &gd_survival::ScenarioOutcome) -> serde_json::Value {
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

pub(super) fn named_recommendations(
    alternatives: &[ProductAlternative],
) -> Vec<(String, ProductAlternative)> {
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
            .ehp_reference
            .total_cmp(&b.inspection.metrics.ehp_reference)
            .then_with(|| {
                a.inspection
                    .metrics
                    .worst_max_hit
                    .total_cmp(&b.inspection.metrics.worst_max_hit)
            })
    });
    let min_dps = alternatives
        .iter()
        .map(|a| a.inspection.metrics.practical_dps)
        .fold(f32::INFINITY, f32::min);
    let max_dps = alternatives
        .iter()
        .map(|a| a.inspection.metrics.practical_dps)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_ehp = alternatives
        .iter()
        .map(|a| a.inspection.metrics.ehp_reference)
        .fold(f32::INFINITY, f32::min);
    let max_ehp = alternatives
        .iter()
        .map(|a| a.inspection.metrics.ehp_reference)
        .fold(f32::NEG_INFINITY, f32::max);
    let norm = |val: f32, lo: f32, hi: f32| -> f32 {
        let span = hi - lo;
        if span > 1e-6 {
            ((val - lo) / span).clamp(0.0, 1.0)
        } else {
            1.0
        }
    };
    // Select the true Pareto knee on (Practical DPS, Analytical Reference EHP).
    let balanced = alternatives.iter().max_by(|a, b| {
        let knee_key = |candidate: &ProductAlternative| {
            let nd = norm(candidate.inspection.metrics.practical_dps, min_dps, max_dps);
            let ne = norm(candidate.inspection.metrics.ehp_reference, min_ehp, max_ehp);
            let worst = nd.min(ne);
            let utopia_dist_sq = (1.0 - nd).powi(2) + (1.0 - ne).powi(2);
            (worst, -utopia_dist_sq)
        };
        let (wa, da) = knee_key(a);
        let (wb, db) = knee_key(b);
        wa.total_cmp(&wb).then_with(|| da.total_cmp(&db))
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

pub(super) fn make_inspection(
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
    let leech_per_sec = survival
        .index_of(selected)
        .and_then(|i| scores.outcomes.get(i))
        .map(|o| o.leech_per_sec)
        .unwrap_or(0.0);
    let breakdown = gd_survival::defense_breakdown(
        &outcome.result.sheet,
        engine.cfg.constraints.difficulty,
        leech_per_sec,
    );
    let max_hit_by_type = breakdown.max_hit_by_type.map(|v| v as f32);
    let worst_max_hit = max_hit_by_type
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f32::INFINITY, f32::min);
    let worst_max_hit = if worst_max_hit.is_finite() {
        worst_max_hit
    } else {
        0.0
    };
    let resistance_effective = engine
        .cfg
        .constraints
        .difficulty
        .sheet_resistances(&outcome.result.sheet)
        .effective_uncapped;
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
            ehp_reference: breakdown.ehp_reference as f32,
            worst_max_hit,
            max_hit_by_type,
            life_regen_per_sec: breakdown.life_regen_per_sec as f32,
            leech_per_sec: breakdown.leech_per_sec as f32,
            total_recovery_per_sec: breakdown.total_recovery_per_sec as f32,
            resistance_effective,
        },
    })
}
