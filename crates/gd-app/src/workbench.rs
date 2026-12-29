//! Interactive ARPG build workbench API (PoB / Solved Exile capabilities).
//!
//! Exposes UI-independent, revision-friendly operations backed by the shared
//! semantic crates (`gd-model`, `gd-evaluator`, `gd-rotation`, `gd-survival`,
//! `gd-session`) without forcing players through multi-chain ALNS first:
//!
//! - `diagnose_build`: Solved Exile "Lab" diagnostics (resistance cap/overcap
//!   gaps, defensive/energy bottlenecks, point-budget headroom, itemized
//!   confidence, and PoB-style `DamageLedger` Calcs breakdown) — works even on
//!   partially modeled builds such as Thermite Mine.
//! - `preview_change`: PoB-style instant what-if delta preview for any single
//!   typed mutation (owned physical copy, base item, component, augment, skill
//!   rank, attributes, or devotion star) with central legality validation.
//! - `scan_owned_slot_upgrades`: Deterministic one-slot upgrade scanner over an
//!   owned inventory with hardcore/mod scope filtering, exact candidate-local
//!   roll evaluation, and an explicit search funnel reporting every rejection.
//! - `stat_weights`: Finite differences for character stats and target resistance.
//! - `scan_skill_point_upgrades` and `scan_addon_upgrades`: Ranked previews of
//!   legal single changes from the selected classes or addon catalog.

use crate::Application;
use crate::product::{
    ProductImproveRequest, ProductInspection, ProductPlotMetrics, UnsupportedBaselineEffect,
};
use anyhow::{Context, Result, bail};
use gd_evaluator::build::{BuildResult, Evaluator};
use gd_evaluator::confidence::{
    ComponentConfidence, Confidence, ConfidenceReport, Relevance, build_confidence_components,
};
use gd_evaluator::ensemble::{
    Aggregation, EvaluationMatrixConfig, EvaluationMatrixScores, ExecutionSpec, ProfileSpec,
};
use gd_evaluator::ledger;
use gd_evaluator::quality::Difficulty;
use gd_model::build_spec::{Build, CandidateBuild, PointBudgets, SlotRollSeeds};
use gd_model::charsheet::{CONSTRAINT_RESISTS, CharConfig};
use gd_model::damage::{self, N_TYPES};
use gd_model::inventory::{InventorySnapshot, OwnedItemInstance};
use gd_model::items::{Slot, addon_matches_item};
use gd_model::rolls::RollMode;
use gd_model::validation::{BuildValidator, Severity, ViolationCode};
use gd_search::archive::{ArchiveConfig, FrontierAxis, FrontierMetric, FrontierSchema};
use gd_search::search::{DiverseScalar, Objective, SearchConfig, SearchEngine};
use gd_session::EvaluationRuntime;
pub use gd_survival::{DEFENSE_DAMAGE_TYPES, DEFENSE_REFERENCE_HIT, DefenseBreakdown};
use serde::Serialize;
use std::collections::BTreeMap;

/// Difficulty-adjusted gap for one primary resistance.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResistanceGap {
    pub damage_type: String,
    pub effective_uncapped: f32,
    pub displayed: f32,
    pub cap: f32,
    pub cap_deficit: f32,
    pub overcap: f32,
    pub overcap_target: f32,
    pub overcap_deficit: f32,
}

/// Summary of defensive & sustain bottlenecks across modeled encounters.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DefensiveDiagnostics {
    pub life: f32,
    pub oa: f32,
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
    pub absorption_gap: f32,
    pub weakest_scenario: Option<String>,
    pub weakest_scenario_score: f32,
    pub burst_failures: Vec<String>,
    pub energy_sustained_feasible: bool,
    pub energy_burst_seconds: f32,
    pub energy_recovery_seconds: f32,
    pub energy_net_deficit_per_sec: f32,
}

/// Spent vs available points against canonical or save-derived ceilings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PointHeadroom {
    pub skills_spent: u32,
    pub skills_budget: u32,
    pub skills_remaining: u32,
    pub attributes_spent: u32,
    pub attributes_budget: u32,
    pub attributes_remaining: u32,
    pub devotions_spent: u32,
    pub devotions_budget: u32,
    pub devotions_remaining: u32,
    pub from_save_ceilings: bool,
}

/// Per-quantity confidence transparency so unsupported headline mechanics do
/// not hide trustworthy sheet/resistance/budget diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticsConfidence {
    pub absolute_label: String,
    pub relative_label: String,
    pub blocks_dps_ranking: bool,
    pub sheet_and_resistances_available: bool,
    pub unsupported_effects: Vec<UnsupportedEffectSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnsupportedEffectSummary {
    pub record: String,
    pub mechanic: String,
    pub relevance: String,
    pub reason: String,
}

impl From<&UnsupportedBaselineEffect> for UnsupportedEffectSummary {
    fn from(effect: &UnsupportedBaselineEffect) -> Self {
        Self {
            record: effect.record.clone(),
            mechanic: effect.mechanic.clone(),
            relevance: effect.relevance.label().to_string(),
            reason: effect.reason.clone(),
        }
    }
}

/// One serializable stage line from the evaluator's canonical damage ledger.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalcsLine {
    pub stage: String,
    pub stage_title: &'static str,
    pub unit: &'static str,
    /// Total for this stage, unit and damage type.
    pub stage_subtotal: f64,
    pub damage_type: Option<String>,
    pub key: String,
    pub source: String,
    pub value: f32,
}

/// PoB-style transparent calculation breakdown from `gd_evaluator::ledger`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalcsBreakdown {
    pub main_skill: String,
    pub dps: f32,
    pub crit_mult: f32,
    pub rate: f32,
    pub hit_by_type: BTreeMap<String, f32>,
    pub final_by_type: BTreeMap<String, f32>,
    pub lines: Vec<CalcsLine>,
}

pub struct WorkbenchDiagnostics {
    pub build: BuildDiagnostics,
    pub attribute_values: Vec<AttributeValue>,
    pub damage_walkthrough: Option<DamageWalkthrough>,
}

pub struct WorkbenchCoreDiagnostics {
    pub build: BuildDiagnostics,
    pub damage_walkthrough: Option<DamageWalkthrough>,
    inspection: ProductInspection,
}

pub struct AttributeValue {
    pub attribute: &'static str,
    pub points: u16,
    pub change: Option<AttributeChange>,
}

pub struct AttributeChange {
    pub dps: f32,
    pub ehp: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConversionScope {
    Weapon,
    Skill,
    Gear,
    ArmorPiercing,
}

pub struct DamageConversion {
    pub from: u8,
    pub to: u8,
    pub percent: f32,
    pub scope: ConversionScope,
    pub source: Option<String>,
}

pub struct ResistanceReduction {
    pub damage_type: u8,
    pub flat: f32,
    pub stacking: f32,
    pub relative: f32,
    pub target_resist: f32,
    pub effective_resist: f32,
    pub damage_gain_pct: f32,
}

pub struct DamageWalkthrough {
    pub base: [f32; N_TYPES],
    pub converted: [f32; N_TYPES],
    pub multipliers: [f32; N_TYPES],
    pub conversions: Vec<DamageConversion>,
    /// Hit-stage damage moved between types, including the unconverted remainder.
    pub conversion_flow: [[f32; N_TYPES]; N_TYPES],
    pub resistance_reductions: Vec<ResistanceReduction>,
}

/// Complete Solved Exile "Lab" + PoB "Calcs" diagnostic snapshot of one build.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuildDiagnostics {
    pub canonical_build_hash: String,
    pub practical_dps: f32,
    pub selected_encounter_survival: f32,
    pub difficulty: String,
    pub resistance_gaps: Vec<ResistanceGap>,
    pub defenses: DefensiveDiagnostics,
    #[serde(with = "SerializedDefenseBreakdown")]
    pub defense_breakdown: DefenseBreakdown,
    pub point_headroom: PointHeadroom,
    pub confidence: DiagnosticsConfidence,
    pub legality_errors: Vec<String>,
    pub calcs: Option<CalcsBreakdown>,
}

#[derive(Serialize)]
#[serde(remote = "DefenseBreakdown")]
struct SerializedDefenseBreakdown {
    max_hit_by_type: [f64; N_TYPES],
    ehp_reference: f64,
    life_regen_per_sec: f64,
    leech_per_sec: f64,
    total_recovery_per_sec: f64,
}

/// Single interactive what-if mutation supported by `preview_change`.
#[derive(Debug, Clone)]
pub enum ChangeMutation {
    EquipOwned {
        slot: Slot,
        item: OwnedItemInstance,
    },
    EquipBaseItem {
        slot: Slot,
        base_record: String,
    },
    SetComponent {
        slot: Slot,
        component_record: Option<String>,
    },
    SetAugment {
        slot: Slot,
        augment_record: Option<String>,
    },
    SetSkillRank {
        skill_path: String,
        points: u8,
    },
    AdjustAttributes {
        physique: i16,
        cunning: i16,
        spirit: i16,
    },
    ToggleDevotionStar {
        star_path: String,
        allocated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResistDelta {
    pub damage_type: String,
    pub before: f32,
    pub after: f32,
    pub delta: f32,
}

/// PoB-style exact before/after delta for a candidate mutation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangePreview {
    pub practical_dps_before: f32,
    pub practical_dps_after: f32,
    pub practical_dps_delta: f32,
    pub practical_dps_delta_pct: f32,
    pub ehp_before: f32,
    pub ehp_after: f32,
    pub ehp_delta: f32,
    pub survival_before: f32,
    pub survival_after: f32,
    pub survival_delta: f32,
    pub life_delta: f32,
    pub oa_delta: f32,
    pub da_delta: f32,
    pub armor_delta: f32,
    pub absorption_delta: f32,
    pub resist_deltas: Vec<ResistDelta>,
    pub resist_deficit_before: f32,
    pub resist_deficit_after: f32,
    pub fixes_resist_gap: bool,
    pub legality_errors: Vec<String>,
    pub is_legal: bool,
    pub confidence_before: String,
    pub confidence_after: String,
    pub confidence_changed: bool,
}

/// Explicit accounting of every item record or physical item considered during a slot scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UpgradeFunnel {
    pub total_inventory_rows: usize,
    pub scope_compatible_rows: usize,
    pub slot_matching_rows: usize,
    pub legal_candidates: usize,
    pub positive_upgrades: usize,
    pub rejection_reasons: BTreeMap<String, usize>,
}

impl UpgradeFunnel {
    fn reject(&mut self, reason: &str) {
        *self.rejection_reasons.entry(reason.into()).or_default() += 1;
    }
}

/// One ranked owned replacement returned by `scan_owned_slot_upgrades`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotUpgradeCandidate {
    pub slot: String,
    pub instance_id: String,
    pub source_kind: String,
    pub base_record: String,
    pub display_name: String,
    pub item_seed: u32,
    pub improves_dps: bool,
    pub improves_survival: bool,
    pub fixes_resist_gap: bool,
    pub preview: ChangePreview,
}

/// Result of deterministically scanning all legal owned replacements for a slot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotUpgradeScan {
    pub slot: String,
    pub baseline_dps: f32,
    pub baseline_ehp: f32,
    pub baseline_survival: f32,
    pub funnel: UpgradeFunnel,
    pub candidates: Vec<SlotUpgradeCandidate>,
}

/// One forward finite difference from the current build.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatWeightEntry {
    pub stat_label: String,
    /// Applied stat bonus in flat units or percentage points.
    pub delta_amount: f32,
    pub dps_delta: f32,
    pub dps_delta_pct: f32,
    pub ehp_delta: f32,
    pub survival_delta: f32,
    pub life_delta: f32,
    /// Local tangent estimate in the stat's units, available for gains above 0.01% DPS.
    /// A resistance reduction uses negative percentage points.
    pub amount_for_plus_5pct_dps: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatWeightsReport {
    pub baseline_dps: f32,
    pub baseline_ehp: f32,
    pub baseline_survival: f32,
    /// Outgoing damage type used for the enemy resistance experiment. Physical
    /// is the default when the modeled damage breakdown is empty.
    pub primary_damage_type: String,
    pub confidence: String,
    pub entries: Vec<StatWeightEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillPointUpgrade {
    pub skill_path: String,
    pub display_name: String,
    pub current_points: u8,
    pub next_points: u8,
    pub dps_delta: f32,
    pub dps_delta_pct: f32,
    pub ehp_delta: f32,
    pub survival_delta: f32,
    pub preview: ChangePreview,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillPointScan {
    pub points_remaining: u32,
    pub candidates: Vec<SkillPointUpgrade>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddonUpgradeCandidate {
    pub kind: &'static str,
    pub record_path: String,
    pub display_name: String,
    pub improves_dps: bool,
    pub improves_survival: bool,
    pub fixes_resist_gap: bool,
    pub preview: ChangePreview,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddonUpgradeScan {
    pub slot: String,
    pub baseline_dps: f32,
    pub baseline_ehp: f32,
    pub baseline_survival: f32,
    /// Inventory and scope counts both refer to the full addon catalog.
    pub funnel: UpgradeFunnel,
    pub candidates: Vec<AddonUpgradeCandidate>,
}

impl Application {
    /// Diagnose a build (Solved Exile "Lab" + PoB "Calcs") without running
    /// search or blocking on unsupported headline mechanics.
    pub fn diagnose_build(
        &self,
        request: &ProductImproveRequest,
        overcap_target: f32,
    ) -> Result<BuildDiagnostics> {
        let inspection = self.inspect_build(request)?;
        let runtime = workbench_runtime(&self.model, request, &inspection.build)?;
        Ok(self.build_diagnostics(request, &inspection, overcap_target, runtime.evaluator()))
    }

    pub fn diagnose_workbench(
        &self,
        request: &ProductImproveRequest,
        overcap_target: f32,
    ) -> Result<WorkbenchDiagnostics> {
        let core = self.diagnose_workbench_core(request, overcap_target)?;
        let attribute_values = self.workbench_attribute_values(request, &core)?;
        Ok(WorkbenchDiagnostics {
            build: core.build,
            attribute_values,
            damage_walkthrough: core.damage_walkthrough,
        })
    }

    /// Build the Lab and Calcs view before running any perturbations.
    pub fn diagnose_workbench_core(
        &self,
        request: &ProductImproveRequest,
        overcap_target: f32,
    ) -> Result<WorkbenchCoreDiagnostics> {
        let inspection = self.inspect_build(request)?;
        let build = &inspection.build;
        let runtime = workbench_runtime(&self.model, request, build)?;
        let evaluator = runtime.evaluator();
        let diagnostics = self.build_diagnostics(request, &inspection, overcap_target, evaluator);
        let walkthrough = damage_walkthrough(
            evaluator,
            build,
            &request.context.target,
            diagnostics.calcs.as_ref(),
        );
        Ok(WorkbenchCoreDiagnostics {
            build: diagnostics,
            damage_walkthrough: walkthrough,
            inspection,
        })
    }

    pub fn workbench_attribute_values(
        &self,
        request: &ProductImproveRequest,
        core: &WorkbenchCoreDiagnostics,
    ) -> Result<Vec<AttributeValue>> {
        let build = &core.inspection.build;
        let runtime = workbench_runtime(&self.model, request, build)?;
        measure_attribute_values(request, runtime.evaluator(), build)
    }

    pub fn workbench_stat_weights(
        &self,
        request: &ProductImproveRequest,
        core: &WorkbenchCoreDiagnostics,
    ) -> Result<StatWeightsReport> {
        self.stat_weights_for_inspection(request, &core.inspection)
    }

    fn build_diagnostics(
        &self,
        request: &ProductImproveRequest,
        inspection: &ProductInspection,
        overcap_target: f32,
        evaluator: &Evaluator<'_>,
    ) -> BuildDiagnostics {
        let difficulty = request.survival.difficulty;
        let resistance_gaps = compute_resistance_gaps(inspection, difficulty, overcap_target);

        let sheet = &inspection.result.sheet;
        let defense_breakdown = gd_survival::defense_breakdown(
            sheet,
            difficulty,
            inspection.result.leech.health_per_second,
        );
        let defenses = DefensiveDiagnostics {
            life: sheet.life,
            oa: sheet.oa,
            da: sheet.da,
            armor: sheet.armor,
            absorption: sheet.absorption,
            absorption_gap: (100.0 - sheet.absorption).max(0.0),
            weakest_scenario: None,
            weakest_scenario_score: defense_breakdown.ehp_reference as f32,
            burst_failures: Vec::new(),
            energy_sustained_feasible: inspection.constraint.energy.sustained_feasible,
            energy_burst_seconds: inspection.constraint.energy.burst_seconds,
            energy_recovery_seconds: inspection.constraint.energy.recovery_seconds,
            energy_net_deficit_per_sec: (inspection.constraint.energy.sustained_cost_per_sec
                - sheet.energy_regen)
                .max(0.0),
        };

        let point_headroom = compute_point_headroom(&inspection.build, &self.model.devotions);

        let unsupported_effects = inspection
            .confidence
            .components()
            .iter()
            .filter(|c| c.confidence.is_blocking())
            .map(|c| UnsupportedEffectSummary {
                record: c.record.clone(),
                mechanic: c.mechanic.clone(),
                relevance: c.relevance.label().to_string(),
                reason: c.reason.clone(),
            })
            .collect::<Vec<_>>();
        let confidence = DiagnosticsConfidence {
            absolute_label: inspection.confidence.absolute().label().to_string(),
            relative_label: inspection.confidence.relative().label().to_string(),
            blocks_dps_ranking: inspection.confidence.absolute().is_blocking(),
            sheet_and_resistances_available: true,
            unsupported_effects,
        };

        let legality_errors = self.validate_build_errors(&inspection.build);
        let calcs = self.compute_calcs_breakdown(request, &inspection.build, evaluator);

        BuildDiagnostics {
            canonical_build_hash: format!("{:016x}", inspection.canonical_build_hash),
            practical_dps: inspection.metrics.practical_dps,
            selected_encounter_survival: inspection.metrics.selected_encounter_survival,
            difficulty: format!("{difficulty:?}"),
            resistance_gaps,
            defenses,
            defense_breakdown,
            point_headroom,
            confidence,
            legality_errors,
            calcs,
        }
    }

    /// Preview a single typed mutation against the baseline build, returning
    /// exact numerical deltas and legality violations.
    pub fn preview_change(
        &self,
        request: &ProductImproveRequest,
        mutation: &ChangeMutation,
    ) -> Result<ChangePreview> {
        let baseline = self.inspect_build(request)?;
        let mut mutated_build = request.build.clone();
        apply_mutation(&mut mutated_build, mutation)?;
        let legality_errors = self.validate_build_errors(&mutated_build);
        self.evaluate_change_preview(
            request,
            &baseline,
            mutated_build,
            if matches!(mutation, ChangeMutation::EquipOwned { .. }) {
                RollMode::Imported
            } else {
                request.roll_mode
            },
            legality_errors,
        )
    }

    /// Measure independent stat perturbations using practical DPS and the
    /// selected survival encounter. The RR sample changes the outgoing target.
    pub fn stat_weights(&self, request: &ProductImproveRequest) -> Result<StatWeightsReport> {
        let inspection = self.inspect_build(request)?;
        self.stat_weights_for_inspection(request, &inspection)
    }

    fn stat_weights_for_inspection(
        &self,
        request: &ProductImproveRequest,
        inspection: &ProductInspection,
    ) -> Result<StatWeightsReport> {
        let build = &inspection.build;
        let damage_type = primary_damage_type(&inspection.result);
        let samples = [
            ("+100 OA", "characterOffensiveAbility", 100.0),
            ("+100 DA", "characterDefensiveAbility", 100.0),
            ("+500 Life", "characterLife", 500.0),
            ("+10% Attack Speed", "characterAttackSpeedModifier", 10.0),
            ("+10% Cast Speed", "characterSpellCastSpeedModifier", 10.0),
            ("+100% All Damage", "offensiveTotalDamageModifier", 100.0),
        ];
        let mut vocab = self.model.vocab.clone();
        let mut devotions = gd_model::devotions::DevotionDb {
            constellations: self.model.devotions.constellations.clone(),
            star_links: self.model.devotions.star_links.clone(),
            names: self.model.devotions.names.clone(),
            star_stats: self.model.devotions.star_stats.clone(),
            affinity: self.model.devotions.affinity.clone(),
            procs: self.model.devotions.procs.clone(),
        };
        // Model the extra stats as unconditional passive sources in this local
        // evaluator. Each sample has its own identity and preserves the
        // baseline's actual stars, constellation layout, and proc bindings.
        for (_, field, amount) in samples {
            let source = stat_weight_source(field);
            devotions
                .constellations
                .insert(source.clone(), vec![source.clone()]);
            devotions
                .star_stats
                .insert(source, vec![(vocab.intern(field), amount)]);
        }
        let mut runtime = gd_session::EvaluationRuntime::from_model(
            &self.model.trees,
            &self.model.items,
            &devotions,
            &vocab,
            self.model.data_fingerprint(),
            request.roll_mode,
            build,
        )
        .map_err(anyhow::Error::msg)?;
        runtime.set_proc_credit_enabled(!request.no_proc_credit);
        let evaluation = StatWeightEvaluation::new(request)?;
        let mut resistance_sample = evaluation.clone();
        resistance_sample.matrix.targets[0].target.resists[damage_type as usize] -= 10.0;
        let damage_name = damage::type_name(damage_type);
        let evaluator = runtime.evaluator();
        let (baseline, entries) = std::thread::scope(|scope| {
            let samples = samples.map(|(label, field, amount)| {
                let evaluation = &evaluation;
                scope.spawn(move || {
                    let mut perturbed = build.clone();
                    let sources = if perturbed.devotions.stars.is_empty() {
                        &mut perturbed.devotions.constellations
                    } else {
                        &mut perturbed.devotions.stars
                    };
                    sources.push(stat_weight_source(field));
                    (label, amount, evaluation.measure(evaluator, &perturbed))
                })
            });
            let resistance = scope.spawn(|| resistance_sample.measure(evaluator, build));
            let baseline = evaluation.measure(evaluator, build);
            let mut entries = Vec::with_capacity(samples.len() + 1);
            for sample in samples {
                let (label, amount, after) = sample.join().expect("stat weight sample panicked");
                entries.push(baseline.delta(&after, label.into(), amount));
            }
            entries.push(baseline.delta(
                &resistance.join().expect("resistance sample panicked"),
                format!("-10% Enemy Resistance (RR, {damage_name})"),
                -10.0,
            ));
            (baseline, entries)
        });
        Ok(StatWeightsReport {
            baseline_dps: baseline.dps,
            baseline_ehp: baseline.finite_ehp(),
            baseline_survival: baseline.survival,
            primary_damage_type: damage_name.into(),
            confidence: inspection.confidence.absolute().label().into(),
            entries,
        })
    }

    /// Rank legal one-point skill allocations by practical DPS, then survival.
    /// A zero limit returns every evaluated allocation.
    pub fn scan_skill_point_upgrades(
        &self,
        request: &ProductImproveRequest,
        limit: usize,
    ) -> Result<SkillPointScan> {
        let mut evaluation = ScanEvaluation::new(self, request)?;
        let baseline = evaluation.baseline(self, request)?;
        let build = &baseline.build;
        let headroom = compute_point_headroom(build, &self.model.devotions);
        let points_remaining = headroom.skills_remaining;
        let mut pending = Vec::new();
        let extra_budget = (headroom.skills_spent == headroom.skills_budget).then(|| {
            let mut budget = build.resolved_point_budgets();
            budget.skills += 1;
            budget
        });
        let beyond_game_maximum = extra_budget
            .is_some_and(|budget| budget.skills > PointBudgets::maximum(build.level).skills);

        let validator = self.workbench_validator();
        let mut seen = std::collections::BTreeSet::new();
        for skill in self
            .model
            .trees
            .iter()
            .filter(|tree| build.classes.contains(&tree.id))
            .flat_map(|tree| &tree.skills)
        {
            if !seen.insert(&skill.path) {
                continue;
            }
            let current_points = build.skills.points.get(&skill.path).copied().unwrap_or(0);
            let Some(next_points) = current_points.checked_add(1) else {
                continue;
            };
            let mut mutated = build.clone();
            apply_mutation(
                &mut mutated,
                &ChangeMutation::SetSkillRank {
                    skill_path: skill.path.clone(),
                    points: next_points,
                },
            )?;
            // At the game maximum, central validation clamps the budget.
            // Check every rule against the original ceiling except the one
            // additional point that this scan is explicitly measuring.
            let legal = if beyond_game_maximum {
                validator.validate(&mutated).iter().all(|violation| {
                    violation.severity != Severity::Error
                        || violation.code == ViolationCode::SkillBudgetExceeded
                })
            } else {
                if let Some(budget) = extra_budget {
                    mutated.point_budgets = Some(budget);
                }
                validator.is_valid(&mutated)
            };
            if !legal {
                continue;
            }
            if let Some(budget) = extra_budget {
                mutated.point_budgets = Some(budget);
            }
            pending.push((mutated, (skill, current_points, next_points)));
        }
        let mut candidates = evaluation.scan_candidates(
            self,
            request,
            request.roll_mode,
            &baseline,
            &pending,
            gd_search::parallel::available_workers(),
            |(skill, current_points, next_points), preview| SkillPointUpgrade {
                skill_path: skill.path.clone(),
                display_name: skill.name.clone(),
                current_points: *current_points,
                next_points: *next_points,
                dps_delta: preview.practical_dps_delta,
                dps_delta_pct: preview.practical_dps_delta_pct,
                ehp_delta: preview.ehp_delta,
                survival_delta: preview.survival_delta,
                preview,
            },
        )?;
        candidates.sort_by(|a, b| {
            b.dps_delta
                .total_cmp(&a.dps_delta)
                .then_with(|| b.ehp_delta.total_cmp(&a.ehp_delta))
                .then_with(|| a.skill_path.cmp(&b.skill_path))
        });
        if limit > 0 {
            candidates.truncate(limit);
        }
        Ok(SkillPointScan {
            points_remaining,
            candidates,
        })
    }

    /// Scan single-layer replacements from the component and augment catalog.
    /// Rank improvements first, then practical DPS and survival. A zero limit
    /// returns every evaluated replacement.
    pub fn scan_addon_upgrades(
        &self,
        request: &ProductImproveRequest,
        slot: Slot,
        limit: usize,
    ) -> Result<AddonUpgradeScan> {
        let mut evaluation = ScanEvaluation::new(self, request)?;
        let baseline = evaluation.baseline(self, request)?;
        let build = &baseline.build;
        let items = &self.model.items;
        let total = items.components.len() + items.augments.len();
        let mut scan = AddonUpgradeScan {
            slot: slot.name().into(),
            baseline_dps: baseline.metrics.practical_dps,
            baseline_ehp: baseline.metrics.ehp_reference,
            baseline_survival: baseline.metrics.selected_encounter_survival,
            funnel: UpgradeFunnel {
                total_inventory_rows: total,
                scope_compatible_rows: total,
                ..Default::default()
            },
            candidates: Vec::new(),
        };
        let Some(base_path) = build.gear.items.get(&slot) else {
            if total > 0 {
                scan.funnel
                    .rejection_reasons
                    .insert("empty_slot".into(), total);
            }
            return Ok(scan);
        };
        let base = items
            .by_path
            .get(base_path)
            .and_then(|&id| items.items.get(id as usize))
            .with_context(|| format!("unknown equipped item {base_path:?} in {}", slot.name()))?;
        let validator = self.workbench_validator();

        let mut pending = Vec::new();
        for (kind, catalog, equipped) in [
            (
                "component",
                &items.components,
                build.gear.component.get(&slot),
            ),
            ("augment", &items.augments, build.gear.augment.get(&slot)),
        ] {
            for addon in catalog {
                if !addon_matches_item(addon, base) {
                    scan.funnel.reject("incompatible_item");
                    continue;
                }
                scan.funnel.slot_matching_rows += 1;
                if equipped == Some(&addon.path) {
                    scan.funnel.reject("already_equipped");
                    continue;
                }
                let mutation = if kind == "component" {
                    ChangeMutation::SetComponent {
                        slot,
                        component_record: Some(addon.path.clone()),
                    }
                } else {
                    ChangeMutation::SetAugment {
                        slot,
                        augment_record: Some(addon.path.clone()),
                    }
                };
                let mut mutated = build.clone();
                apply_mutation(&mut mutated, &mutation)?;
                if !validator.is_valid(&mutated) {
                    scan.funnel.reject("illegal_for_character");
                    continue;
                }
                if let Some(main_skill) = mutated.main_skill.as_deref()
                    && evaluation
                        .runtime
                        .evaluator()
                        .main_action_role(Some(&mutated), mutated.classes, main_skill, true)
                        .is_err()
                {
                    scan.funnel.reject("main_action_unavailable");
                    continue;
                }
                scan.funnel.legal_candidates += 1;
                pending.push((mutated, (kind, addon)));
            }
        }
        scan.candidates = evaluation.scan_candidates(
            self,
            request,
            request.roll_mode,
            &baseline,
            &pending,
            gd_search::parallel::available_workers(),
            |(kind, addon), preview| AddonUpgradeCandidate {
                kind,
                record_path: addon.path.clone(),
                display_name: addon.name.clone(),
                improves_dps: preview.practical_dps_delta > 1e-3,
                improves_survival: preview.ehp_delta > 1.0,
                fixes_resist_gap: preview.fixes_resist_gap,
                preview,
            },
        )?;
        for candidate in &scan.candidates {
            if candidate.improves_dps || candidate.improves_survival || candidate.fixes_resist_gap {
                scan.funnel.positive_upgrades += 1;
            } else {
                scan.funnel.reject("not_an_upgrade");
            }
        }
        scan.candidates.sort_by(|a, b| {
            let positive = |candidate: &AddonUpgradeCandidate| {
                candidate.improves_dps || candidate.improves_survival || candidate.fixes_resist_gap
            };
            positive(b)
                .cmp(&positive(a))
                .then_with(|| {
                    b.preview
                        .practical_dps_delta
                        .total_cmp(&a.preview.practical_dps_delta)
                })
                .then_with(|| b.preview.ehp_delta.total_cmp(&a.preview.ehp_delta))
                .then_with(|| a.record_path.cmp(&b.record_path))
                .then_with(|| a.kind.cmp(b.kind))
        });
        if limit > 0 {
            scan.candidates.truncate(limit);
        }
        Ok(scan)
    }

    /// Deterministically scan every physical item in `inventory` compatible
    /// with the character's hardcore/mod scope and target `slot`, returning a
    /// ranked upgrade list and an explicit funnel of rejections.
    pub fn scan_owned_slot_upgrades(
        &self,
        request: &ProductImproveRequest,
        slot: Slot,
        inventory: &InventorySnapshot,
        limit: usize,
    ) -> Result<SlotUpgradeScan> {
        let mut evaluation = ScanEvaluation::new(self, request)?;
        let baseline = evaluation.baseline(self, request)?;
        let (char_hc, char_mod) = extract_character_scope(request.source_metadata.as_ref());

        let mut funnel = UpgradeFunnel {
            total_inventory_rows: inventory.items.len(),
            ..Default::default()
        };
        let (compatible, excluded_scope) =
            inventory.filter_compatible_scope(char_hc, char_mod.as_deref());
        funnel.scope_compatible_rows = compatible.items.len();
        if excluded_scope > 0 {
            *funnel
                .rejection_reasons
                .entry("scope_mismatch_hardcore_or_mod".to_string())
                .or_insert(0) += excluded_scope;
        }

        let mut pending = Vec::new();
        let validator = self.workbench_validator();
        for row in &compatible.items {
            let Some(&item_id) = self.model.items.by_path.get(&row.base_record) else {
                *funnel
                    .rejection_reasons
                    .entry("unknown_base_record".to_string())
                    .or_insert(0) += 1;
                continue;
            };
            let item = &self.model.items.items[item_id as usize];
            if !slot_accepts_item(slot, item.slot) {
                continue;
            }
            funnel.slot_matching_rows += 1;

            let mutation = ChangeMutation::EquipOwned {
                slot,
                item: row.clone(),
            };
            let mut mutated_build = baseline.build.clone();
            apply_mutation(&mut mutated_build, &mutation)?;

            if !validator.is_valid(&mutated_build) {
                *funnel
                    .rejection_reasons
                    .entry("illegal_for_character".to_string())
                    .or_insert(0) += 1;
                continue;
            }
            if gd_model::build_spec::imported_slot_rolls(
                &self.model.items,
                &self.model.vocab,
                &mutated_build,
            )
            .is_err()
            {
                *funnel
                    .rejection_reasons
                    .entry("unmodeled_item_rolls".to_string())
                    .or_insert(0) += 1;
                continue;
            }
            funnel.legal_candidates += 1;

            pending.push((mutated_build, (row, item)));
        }
        let mut candidates = evaluation.scan_candidates(
            self,
            request,
            RollMode::Imported,
            &baseline,
            &pending,
            gd_search::parallel::available_workers(),
            |(row, item), preview| SlotUpgradeCandidate {
                slot: slot.name().to_string(),
                instance_id: row.instance_id.clone(),
                source_kind: row.source.fingerprint_key().to_string(),
                base_record: row.base_record.clone(),
                display_name: item.name.clone(),
                item_seed: row.item_seed,
                improves_dps: preview.practical_dps_delta > 1e-3,
                improves_survival: preview.ehp_delta > 1.0,
                fixes_resist_gap: preview.fixes_resist_gap,
                preview,
            },
        )?;
        for candidate in &candidates {
            if candidate.improves_dps || candidate.improves_survival || candidate.fixes_resist_gap {
                funnel.positive_upgrades += 1;
            } else {
                funnel.reject("not_an_upgrade");
            }
        }

        candidates.sort_by(|a, b| {
            let a_strict = a.improves_dps || a.improves_survival || a.fixes_resist_gap;
            let b_strict = b.improves_dps || b.improves_survival || b.fixes_resist_gap;
            b_strict
                .cmp(&a_strict)
                .then_with(|| {
                    b.preview
                        .practical_dps_delta_pct
                        .total_cmp(&a.preview.practical_dps_delta_pct)
                })
                .then_with(|| b.preview.ehp_delta.total_cmp(&a.preview.ehp_delta))
                .then_with(|| a.instance_id.cmp(&b.instance_id))
        });
        if limit > 0 && candidates.len() > limit {
            candidates.truncate(limit);
        }

        Ok(SlotUpgradeScan {
            slot: slot.name().to_string(),
            baseline_dps: baseline.metrics.practical_dps,
            baseline_ehp: baseline.metrics.ehp_reference,
            baseline_survival: baseline.metrics.selected_encounter_survival,
            funnel,
            candidates,
        })
    }

    fn evaluate_change_preview(
        &self,
        request: &ProductImproveRequest,
        baseline: &ProductInspection,
        build: Build,
        roll_mode: RollMode,
        legality_errors: Vec<String>,
    ) -> Result<ChangePreview> {
        let mut mutated = request.clone();
        mutated.build = build;
        mutated.owned = None;
        mutated.roll_mode = roll_mode;
        let after = self.inspect_build(&mutated)?;
        Ok(build_change_preview(
            baseline,
            &after,
            request.survival.difficulty,
            legality_errors,
        ))
    }

    fn workbench_validator(&self) -> BuildValidator<'_> {
        BuildValidator::from_devotion_db(
            &self.model.trees,
            &self.model.items,
            &self.model.devotions,
        )
    }

    fn validate_build_errors(&self, build: &Build) -> Vec<String> {
        self.workbench_validator()
            .validate(build)
            .into_iter()
            .filter(|v| v.severity == Severity::Error)
            .map(|v| v.message)
            .collect()
    }

    fn compute_calcs_breakdown(
        &self,
        request: &ProductImproveRequest,
        build: &Build,
        evaluator: &Evaluator<'_>,
    ) -> Option<CalcsBreakdown> {
        let main_skill = build.main_skill.as_deref()?;
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let Ok(dmg_ledger) = ledger::build_ledger_cached(
            evaluator,
            build,
            main_skill,
            &request.context.target,
            &[],
            true,
            &cfg,
        ) else {
            return None;
        };

        let mut hit_by_type = BTreeMap::new();
        let mut final_by_type = BTreeMap::new();
        for ty in 0..N_TYPES {
            let name = damage::field_name(ty as u8).to_string();
            if dmg_ledger.hit[ty].abs() > 1e-4 {
                hit_by_type.insert(name.clone(), dmg_ledger.hit[ty]);
            }
            if dmg_ledger.final_per_type[ty].abs() > 1e-4 {
                final_by_type.insert(name, dmg_ledger.final_per_type[ty]);
            }
        }
        let mut subtotals = BTreeMap::new();
        let mut lines: Vec<_> = dmg_ledger
            .lines
            .into_iter()
            .map(|line| {
                let (stage_title, unit) = calcs_stage(&line);
                let damage_type = (usize::from(line.dmg_type) < N_TYPES)
                    .then(|| damage::type_name(line.dmg_type).to_string());
                *subtotals
                    .entry((stage_title, unit, damage_type.clone()))
                    .or_insert(0.0) += f64::from(line.value);
                let source = self.calcs_source(evaluator, &line, stage_title);
                CalcsLine {
                    stage: line.stage.to_string(),
                    stage_title,
                    unit,
                    stage_subtotal: 0.0,
                    damage_type,
                    key: line.key,
                    source,
                    value: line.value,
                }
            })
            .collect();
        for line in &mut lines {
            line.stage_subtotal =
                subtotals[&(line.stage_title, line.unit, line.damage_type.clone())];
        }

        Some(CalcsBreakdown {
            main_skill: main_skill.to_string(),
            dps: dmg_ledger.dps,
            crit_mult: dmg_ledger.crit_mult,
            rate: dmg_ledger.rate,
            hit_by_type,
            final_by_type,
            lines,
        })
    }

    fn calcs_source(
        &self,
        ev: &Evaluator<'_>,
        line: &ledger::LedgerLine,
        fallback: &'static str,
    ) -> String {
        fn records(text: &str) -> impl Iterator<Item = &str> {
            text.split_inclusive(".dbr")
                .filter(|chunk| chunk.ends_with(".dbr"))
                .filter_map(|chunk| chunk.rfind("records/").map(|start| &chunk[start..]))
        }
        let mut names = Vec::new();
        // The source can include multiple records, such as a weapon plus
        // an affix or a cooldown reset supplied by several skills.
        for path in records(&line.source).chain(records(&line.key)) {
            let items = &self.model.items;
            let store = &self.model.store;
            let devotions = &self.model.devotions;
            let item = items
                .by_path
                .get(path)
                .map(|&i| &items.items[i as usize])
                .or_else(|| ev.find_component(path))
                .or_else(|| ev.find_augment(path))
                .or_else(|| ev.find_affix(path))
                .or_else(|| items.relic_bonuses.iter().find(|item| item.path == path));
            let stem = path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .trim_end_matches(".dbr");
            let visible = |name: &str| {
                let name = store.display_name(name).unwrap_or(name);
                !name.is_empty()
                    && name != "?"
                    && name != stem
                    && !name.contains(".dbr")
                    && !name.contains("records/")
            };
            let name = ev
                .find_action_skill(path)
                .map(|skill| skill.name.as_str())
                .into_iter()
                .chain(item.map(|item| item.name.as_str()))
                .chain(
                    [
                        "skillDisplayName",
                        "itemNameTag",
                        "affixNameTag",
                        "lootRandomizerName",
                        "setName",
                        "description",
                        "skillName",
                    ]
                    .into_iter()
                    .filter_map(|field| store.string(path, field))
                    .filter_map(|tag| store.display_name(tag)),
                )
                .chain(devotions.names.get(path).map(String::as_str))
                .chain(
                    devotions
                        .constellations
                        .iter()
                        .find_map(|(constellation, stars)| {
                            stars
                                .iter()
                                .any(|star| star == path)
                                .then(|| devotions.names.get(constellation))
                                .flatten()
                                .map(String::as_str)
                        }),
                )
                .find(|name| visible(name));
            if let Some(name) = name {
                let name = store.display_name(name).unwrap_or(name);
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        if !names.is_empty() {
            return names.join(" + ");
        }
        if line.source.contains("character base") {
            return "Character".to_owned();
        }
        if let Some(mastery) = line
            .source
            .strip_prefix("mastery ")
            .and_then(|text| text.split_once(" @").map(|(name, _)| name))
            .filter(|name| !name.contains(".dbr") && !name.contains("records/"))
        {
            return mastery.to_owned();
        }
        if line.key.contains("defaultwpbasicattack.dbr") {
            return "Default Attack".to_owned();
        }
        fallback.to_owned()
    }
}

fn calcs_stage(line: &ledger::LedgerLine) -> (&'static str, &'static str) {
    match (line.stage, line.key.as_str()) {
        ("base", _) => ("Base damage", "flat"),
        ("conversion", _) => ("Damage converted", "flat"),
        ("pct", _) => ("Damage bonuses", "%"),
        ("hit", _) => ("Damage per hit", "flat"),
        ("crit", _) => ("Expected critical multiplier", "x"),
        ("rate", "rate:cooldown") => ("Cooldown", "s"),
        ("rate", _) => ("Attack or cast rate", "/s"),
        ("resist", key) if key.starts_with("resist:reduced:") => {
            ("Relative resistance reduction", "%")
        }
        ("resist", key) if key.starts_with("resist:stack:") || key.starts_with("resist:flat:") => {
            ("Resistance reduction", "pp")
        }
        ("resist", _) => ("Damage after mitigation", "flat"),
        ("mix", _) => ("Attack cycle contributions", "flat"),
        ("dot", _) => ("Sustained damage over time", "DPS"),
        ("dps", _) => ("Total damage per second", "DPS"),
        _ => ("Damage contribution", "flat"),
    }
}

fn damage_walkthrough(
    ev: &Evaluator<'_>,
    build: &Build,
    target: &damage::TargetProfile,
    calcs: Option<&CalcsBreakdown>,
) -> Option<DamageWalkthrough> {
    let skill = ev.find_action_skill(build.main_skill.as_deref()?)?;
    let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
    let (mut base, mut min_only, combat_stats) =
        gd_evaluator::build::fold_build_base(ev, build, &cfg);
    let gear_terms = ev.gear_conversions(build, true);
    let mut scratch = Vec::new();

    // Use the isolated attack's unbuffed rate to credit proc windows, as the
    // damage ledger does. All hit and resistance rules stay in the evaluator.
    let proc_fold = ev.has_foldable_payloads(build).then(|| {
        let inputs = ev.collect_skill_inputs(&base, build, skill, &combat_stats, &mut scratch);
        let hit = ev.compute_hit(
            &scratch,
            &min_only,
            &inputs,
            &gear_terms,
            build,
            inputs.level,
            skill,
        );
        let sheet = gd_model::charsheet::compute_sheet_refs(&scratch, &ev.sheet_refs);
        let cdr = scratch
            .get(usize::from(ev.refs.cooldown_reduction))
            .copied()
            .unwrap_or_default();
        let rate = ev.compute_rate(
            &sheet,
            &inputs.stats,
            build,
            skill,
            hit.is_weapon_skill,
            hit.base_aps,
            cdr,
        );
        let raw_sheet = gd_model::charsheet::compute_sheet_refs(&base, &ev.sheet_refs);
        ev.static_buff_fold(build, target, &raw_sheet, f64::from(rate.rate))
    });
    if ev.has_timed_buffs(build) {
        ev.apply_timed_buff_fold(&ev.timed_buff_fold(build), &mut base, &mut min_only);
    }
    if let Some(fold) = proc_fold.filter(|fold| fold.has_stats()) {
        (base, min_only) = fold.combat_vectors(&base, &min_only);
    }
    let inputs = ev.collect_skill_inputs(&base, build, skill, &combat_stats, &mut scratch);
    let hit = ev.compute_hit(
        &scratch,
        &min_only,
        &inputs,
        &gear_terms,
        build,
        inputs.level,
        skill,
    );
    let rr = ev.compute_rr(&scratch, build, target.freeze_eligible);

    let mut conversions = Vec::new();
    if let Some(path) = build.gear.items.get(&Slot::MainHand)
        && let Some(item) = ev
            .items
            .by_path
            .get(path)
            .and_then(|&index| ev.items.items.get(index as usize))
    {
        append_conversions(
            &mut conversions,
            ConversionScope::Weapon,
            path,
            &item.conversions,
        );
    }
    append_conversions(
        &mut conversions,
        ConversionScope::Skill,
        &skill.path,
        &skill.conversions,
    );
    let active_modifier = |path: &String| {
        (build.skills.points.get(path).copied().unwrap_or_default() > 0)
            .then(|| ev.find_skill(path))
            .flatten()
    };
    for modifier in skill.modifiers.iter().filter_map(active_modifier) {
        append_conversions(
            &mut conversions,
            ConversionScope::Skill,
            &modifier.path,
            &modifier.conversions,
        );
    }
    for shape in ev
        .trees
        .iter()
        .flat_map(|tree| &tree.skills)
        .filter(|shape| {
            build
                .skills
                .points
                .get(&shape.path)
                .copied()
                .unwrap_or_default()
                > 0
                && shape.grants_form_attack(&skill.path)
        })
    {
        for modifier in shape.modifiers.iter().filter_map(active_modifier) {
            append_conversions(
                &mut conversions,
                ConversionScope::Skill,
                &modifier.path,
                &modifier.conversions,
            );
        }
    }
    for modifier in &inputs.item_modifiers {
        if !modifier.conversions.is_empty() {
            let source =
                item_modifier_source(ev, build, modifier).unwrap_or(&modifier.modifier_skill);
            append_conversions(
                &mut conversions,
                ConversionScope::Skill,
                source,
                &modifier.conversions,
            );
        }
    }
    conversions.extend(
        ledger::gear_conversions_sourced(ev, build, true)
            .into_iter()
            .map(|(source, from, to, percent)| DamageConversion {
                from,
                to,
                percent,
                scope: ConversionScope::Gear,
                source: Some(source),
            }),
    );
    if hit.ap_pct > 0.0 {
        conversions.push(DamageConversion {
            from: damage::PHYS,
            to: damage::PIERCE,
            percent: hit.ap_pct,
            scope: ConversionScope::ArmorPiercing,
            source: build.gear.items.get(&Slot::MainHand).cloned(),
        });
    }

    let resistance_reductions = (0..N_TYPES)
        .filter(|&t| rr.flat[t] != 0.0 || rr.stack[t] != 0.0 || rr.reduced[t] != 0.0)
        .map(|t| {
            let resist = target.resists[t];
            let with_shred =
                damage::effective_resist(resist, rr.stack[t], rr.reduced[t], rr.flat[t]);
            let without_shred = damage::effective_resist(resist, 0.0, 0.0, 0.0);
            ResistanceReduction {
                damage_type: t as u8,
                flat: rr.flat[t],
                stacking: rr.stack[t],
                relative: rr.reduced[t],
                target_resist: resist,
                effective_resist: with_shred * 100.0,
                damage_gain_pct: ((1.0 - with_shred) / (1.0 - without_shred) - 1.0) * 100.0,
            }
        })
        .collect();
    let base =
        std::array::from_fn(|t| hit.flat[t] + hit.global_flat[t] + hit.weapon[t] * hit.wpct_factor);
    let mut conversion_flow = [[0.0; N_TYPES]; N_TYPES];
    for line in calcs
        .into_iter()
        .flat_map(|calcs| &calcs.lines)
        .filter(|line| line.stage == "conversion" && line.value > 0.0)
    {
        let mut key = line.key.split(':').skip(1);
        if let Some((from, to)) = key
            .next()
            .zip(key.next())
            .and_then(|(src, dst)| Some((src.parse::<usize>().ok()?, dst.parse::<usize>().ok()?)))
            .filter(|&(from, to)| from < N_TYPES && to < N_TYPES)
        {
            conversion_flow[from][to] += line.value;
        }
    }
    for (ty, row) in conversion_flow.iter_mut().enumerate() {
        row[ty] += hit.pre_pct[ty].max(0.0);
    }
    Some(DamageWalkthrough {
        base,
        // The evaluator's pre_pct is the unconverted remainder. Its hit
        // already includes incoming conversions and the per-type multiplier.
        converted: std::array::from_fn(|ty| {
            let multiplier = hit.combat_mult[ty];
            if multiplier != 0.0 {
                hit.hit[ty] / multiplier
            } else {
                conversion_flow.iter().map(|row| row[ty]).sum()
            }
        }),
        multipliers: hit.combat_mult,
        conversions,
        conversion_flow,
        resistance_reductions,
    })
}

fn append_conversions(
    output: &mut Vec<DamageConversion>,
    scope: ConversionScope,
    source: &str,
    terms: &[(u8, u8, f32)],
) {
    output.extend(terms.iter().map(|&(from, to, percent)| DamageConversion {
        from,
        to,
        percent,
        scope,
        source: Some(source.to_owned()),
    }));
}

fn item_modifier_source<'a>(
    ev: &'a Evaluator<'_>,
    build: &Build,
    modifier: &gd_model::items::ItemSkillModifier,
) -> Option<&'a str> {
    // The evaluator supplies the actual modifier reference. Match its owner
    // by identity since multiple items can grant the same modifier record.
    let owns = |candidate: &gd_model::items::ItemSkillModifier| std::ptr::eq(candidate, modifier);
    let owns_modifier = |item: &&gd_model::items::Item| item.skill_modifiers.iter().any(owns);
    for slot in gd_model::items::SLOTS {
        let Some(path) = build.gear.items.get(slot) else {
            continue;
        };
        let items = [
            ev.items
                .by_path
                .get(path)
                .and_then(|&id| ev.items.items.get(id as usize)),
            build
                .gear
                .prefix
                .get(slot)
                .and_then(|path| ev.find_affix(path)),
            build
                .gear
                .suffix
                .get(slot)
                .and_then(|path| ev.find_affix(path)),
            build
                .gear
                .ascended
                .get(slot)
                .and_then(|path| ev.find_affix(path)),
            build
                .gear
                .augment
                .get(slot)
                .and_then(|path| ev.find_augment(path)),
            build
                .gear
                .component
                .get(slot)
                .and_then(|path| ev.find_component(path)),
        ];
        if let Some(item) = items.into_iter().flatten().find(owns_modifier) {
            return Some(&item.path);
        }
    }
    if let Some(bonus) = build.gear.relic_bonus.as_deref()
        && let Some(item) = ev
            .items
            .relic_bonuses
            .iter()
            .filter(owns_modifier)
            .find(|item| item.path == bonus)
    {
        return Some(&item.path);
    }
    ev.sets.iter().find_map(|(path, set)| {
        set.skill_modifiers
            .iter()
            .flatten()
            .any(owns)
            .then_some(path.as_str())
    })
}

/// The product inspection projection, kept warm for one scan. Owned sources
/// and explicit policies still use product inspection for baseline resolution.
struct ScanEvaluation<'a> {
    runtime: EvaluationRuntime<'a>,
    engine: Option<SearchEngine<'a>>,
    config: SearchConfig,
    target: damage::TargetProfile,
}

impl<'a> ScanEvaluation<'a> {
    fn new(app: &'a Application, request: &ProductImproveRequest) -> Result<Self> {
        let mut survival = request.survival.clone();
        survival.scenarios = gd_survival::default_scenarios();
        if let Some(primary) = &request.selected_encounter {
            survival.primary = Some(primary.clone());
        }
        let selected = survival
            .primary
            .as_deref()
            .or_else(|| survival.scenarios.first().map(|scenario| scenario.name))
            .context("survival requires a selected encounter")?;
        let _selected_encounter = survival.index_of(selected).with_context(|| {
            format!("selected encounter {selected:?} is not one of the six supported scenarios")
        })?;
        let rotation = request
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
            vec![ExecutionSpec::preset("practical").context("practical execution profile")?]
        } else {
            request.context.execution_profiles.clone()
        };
        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0)
                .map_err(anyhow::Error::msg)?,
            FrontierAxis::new(FrontierMetric::Survival, true, 3.0).map_err(anyhow::Error::msg)?,
        ])
        .map_err(anyhow::Error::msg)?;
        let target = request.context.target;
        let config = SearchConfig {
            classes: request.build.classes,
            main_skill: request.build.main_skill.clone(),
            objective: Objective::Diverse(DiverseScalar {
                weights: [0.0; 8],
                epsilons: ArchiveConfig::default().epsilons,
                reference: gd_search::diverse::default_reference(),
                survival_floor: None,
                clear_floor: None,
                max_buttons: None,
                max_apm: None,
                max_farm: None,
                survival_config: Some(survival.clone()),
            }),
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
            rotation,
            execution_profiles,
            execution_aggregation: request
                .context
                .execution_aggregation
                .or(Some(Aggregation::WeightedAverage)),
            execution_primary_target: request.context.execution_primary_target.clone(),
            execution_primary: request.context.execution_primary.clone(),
            execution_floor: request.context.execution_floor,
            frontier_schema: Some(schema),
            initial_build: Some(request.build.clone()),
            preserve_initial_build: true,
            roll_mode: request.roll_mode,
            ..Default::default()
        };
        config.validate_frontier().map_err(anyhow::Error::msg)?;
        let runtime = workbench_runtime(&app.model, request, &request.build)?;
        Ok(Self {
            runtime,
            engine: None,
            config,
            target,
        })
    }

    fn baseline(
        &mut self,
        app: &Application,
        request: &ProductImproveRequest,
    ) -> Result<ProductInspection> {
        if request.owned.is_some() || request.only.is_some() || request.policy != Default::default()
        {
            app.inspect_build(request)
        } else {
            self.inspect(request.build.clone(), request.roll_mode)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_candidates<T: Sync, R: Send>(
        &self,
        app: &'a Application,
        request: &ProductImproveRequest,
        roll_mode: RollMode,
        baseline: &ProductInspection,
        candidates: &[(Build, T)],
        workers: usize,
        row: impl Fn(&T, ChangePreview) -> R + Sync,
    ) -> Result<Vec<R>> {
        let rows = gd_search::parallel::map_ordered(
            candidates,
            workers,
            || Self::new(app, request),
            |worker, (build, data)| {
                let after = worker.inspect(build.clone(), roll_mode)?;
                let preview =
                    build_change_preview(baseline, &after, request.survival.difficulty, Vec::new());
                Ok(row(data, preview))
            },
        );
        gd_search::flush_evaluation_cache();
        rows
    }

    fn inspect(&mut self, build: Build, roll_mode: RollMode) -> Result<ProductInspection> {
        if self.runtime.evaluator().roll_mode != roll_mode {
            self.runtime
                .set_roll_mode(roll_mode, &build)
                .map_err(anyhow::Error::msg)?;
        } else if roll_mode == RollMode::Imported {
            self.runtime
                .replace_imported_rolls(&build)
                .map_err(anyhow::Error::msg)?;
        }
        let main = build
            .main_skill
            .as_deref()
            .context("build inspection requires build.main_skill")?;
        let runtime_ev = self.runtime.evaluator();
        let warning = crate::parser::inspection_main_action_warning(runtime_ev, &build, main)
            .context("validating main action")?;
        let char_cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let rotation = self.config.rotation.as_ref();

        let (evaluator, result, practical_dps, constraint, survival) = if warning.is_none() {
            if self.engine.is_none() {
                let mut config = self
                    .config
                    .fork_without_live_sink()
                    .map_err(anyhow::Error::msg)?;
                if let Some(anchor) = config.initial_build.as_mut() {
                    // Validate the modeled action against the first modeled
                    // build, with the original legal budget in the config.
                    let point_budgets = anchor.point_budgets;
                    *anchor = build.clone();
                    anchor.point_budgets = point_budgets;
                }
                config.roll_mode = roll_mode;
                self.engine = Some(
                    SearchEngine::try_new(self.runtime.fork_evaluator(), config)
                        .map_err(anyhow::Error::msg)?,
                );
            }
            let engine = self.engine.as_mut().unwrap();
            engine.ev.roll_mode = roll_mode;
            engine.ev.imported_slot_rolls = runtime_ev.imported_slot_rolls.clone();
            engine.cfg.roll_mode = roll_mode;
            // Each preview treats its resulting build as the roll baseline.
            engine.cfg.initial_build = Some(build.clone());
            let outcome = engine.evaluate_once(&build);
            let point = engine
                .archive_point_for_build(&build, &outcome)
                .map_err(anyhow::Error::msg)?;
            let practical_dps = point
                .frontier
                .map_or_else(|| point.dps(), |frontier| frontier.values[0]);
            let constraint = engine.constraint_report(&outcome);
            (
                &engine.ev,
                outcome.result,
                practical_dps,
                constraint,
                outcome.survival,
            )
        } else {
            let result = if let Some(rotation) = rotation {
                gd_rotation::evaluate_rotation_targets(
                    runtime_ev,
                    &build,
                    Some(main),
                    &[self.target],
                    &char_cfg,
                    rotation,
                )
                .remove(0)
            } else {
                runtime_ev.evaluate_target(&build, Some(main), &self.target, &char_cfg)
            };
            let practical_dps = result.dps_total();
            let constraint = self.config.constraints.evaluate(&result);
            (runtime_ev, result, practical_dps, constraint, None)
        };

        let leech_per_sec = result.leech.health_per_second;
        let difficulty = self.config.constraints.difficulty;
        let survival = survival.unwrap_or_else(|| {
            gd_survival::analytical_scores(&result.sheet, difficulty, leech_per_sec)
        });
        let breakdown = gd_survival::defense_breakdown(&result.sheet, difficulty, leech_per_sec);
        let selected_encounter_survival = if breakdown.ehp_reference.is_finite() {
            breakdown.ehp_reference as f32
        } else {
            0.0
        };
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
        let resistance_effective = self
            .config
            .constraints
            .difficulty
            .sheet_resistances(&result.sheet)
            .effective_uncapped;
        let mut components = build_confidence_components(evaluator, &build, Some(main), &result);
        if let Some(reason) = warning {
            components.push(ComponentConfidence::new(
                main,
                "selected main action",
                Relevance::Headline,
                Confidence::Unsupported,
                reason,
            ));
        }
        let canonical_build_hash = evaluator.build_hash(&build);
        let candidate = CandidateBuild::new(build.clone());
        Ok(ProductInspection {
            build,
            canonical_build_hash,
            result,
            survival,
            constraint,
            confidence: ConfidenceReport::new(components),
            provenance: candidate.provenance(),
            candidate,
            metrics: ProductPlotMetrics {
                practical_dps,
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
}

fn workbench_runtime<'a>(
    model: &'a crate::LoadedModel,
    request: &ProductImproveRequest,
    build: &Build,
) -> Result<EvaluationRuntime<'a>> {
    let mut runtime = EvaluationRuntime::from_model(
        &model.trees,
        &model.items,
        &model.devotions,
        &model.vocab,
        model.data_fingerprint(),
        request.roll_mode,
        build,
    )
    .map_err(anyhow::Error::msg)?;
    runtime.set_proc_credit_enabled(!request.no_proc_credit);
    Ok(runtime)
}

fn stat_weight_source(field: &str) -> String {
    format!("workbench:stat-weight:{field}")
}

fn primary_damage_type(result: &BuildResult) -> u8 {
    let mut primary = damage::PHYS;
    let mut largest = 0.0;
    // Rotation stores hit damage per second. Static evaluation stores it per hit.
    let hit_rate = if result.rotation.is_some() {
        1.0
    } else {
        result.rate
    };
    for (ty, (&hit, &dot)) in result
        .dmg_breakdown
        .iter()
        .zip(&result.dot_breakdown)
        .enumerate()
    {
        let pet_dps: f32 = result
            .pets
            .iter()
            .map(|pet| (pet.hit[ty] * pet.rate + pet.dot[ty]) * pet.uptime)
            .sum();
        let dps = hit * hit_rate + dot + pet_dps;
        if dps > largest {
            largest = dps;
            primary = ty as u8;
        }
    }
    primary
}

#[derive(Clone)]
struct StatWeightEvaluation {
    matrix: EvaluationMatrixConfig,
    executions: Vec<gd_model::execution::ExecutionProfile>,
    rotation: gd_rotation::RotationConfig,
    survival: gd_survival::SurvivalConfig,
}

fn measure_attribute_values(
    request: &ProductImproveRequest,
    evaluator: &Evaluator<'_>,
    build: &Build,
) -> Result<Vec<AttributeValue>> {
    let evaluation = StatWeightEvaluation::new(request)?;
    Ok(std::thread::scope(|scope| {
        let mut samples = Vec::with_capacity(6);
        for (index, attribute) in ["Physique", "Cunning", "Spirit"].into_iter().enumerate() {
            for points in [1, 10] {
                let evaluation = &evaluation;
                let sample = build.attributes[index]
                    .checked_add(points)
                    .map(|allocation| {
                        scope.spawn(move || {
                            let mut sample = build.clone();
                            sample.attributes[index] = allocation;
                            evaluation.measure(evaluator, &sample)
                        })
                    });
                samples.push((attribute, points, sample));
            }
        }
        let baseline = evaluation.measure(evaluator, build);
        samples
            .into_iter()
            .map(|(attribute, points, sample)| AttributeValue {
                attribute,
                points,
                change: sample.map(|sample| {
                    let after = sample.join().expect("attribute sample panicked");
                    let ehp = after.ehp - baseline.ehp;
                    AttributeChange {
                        dps: after.dps - baseline.dps,
                        ehp: ehp.is_finite().then_some(ehp),
                    }
                }),
            })
            .collect()
    }))
}

impl StatWeightEvaluation {
    fn new(request: &ProductImproveRequest) -> Result<Self> {
        let context = &request.context;
        let rotation = context
            .rotation
            .clone()
            .or_else(|| {
                context
                    .execution
                    .clone()
                    .or_else(|| gd_model::execution::ExecutionProfile::preset("practical"))
                    .map(gd_rotation::RotationConfig::for_profile)
            })
            .context("stat weights require a rotation profile")?;
        let matrix = EvaluationMatrixConfig {
            targets: vec![ProfileSpec {
                name: "selected-target",
                target: context.target,
                weight: 1.0,
            }],
            executions: if context.execution_profiles.is_empty() {
                vec![ExecutionSpec::preset("practical").context("practical execution profile")?]
            } else {
                context.execution_profiles.clone()
            },
            aggregation: context
                .execution_aggregation
                .unwrap_or(Aggregation::WeightedAverage),
            primary_target: context.execution_primary_target.clone(),
            primary_execution: context.execution_primary.clone(),
            floor: context.execution_floor,
        };
        let executions = matrix
            .executions
            .iter()
            .map(|spec| spec.profile.clone())
            .collect();
        let mut survival = request.survival.clone();
        survival.scenarios = gd_survival::default_scenarios();
        if let Some(selected) = &request.selected_encounter {
            survival.primary = Some(selected.clone());
        }
        Ok(Self {
            matrix,
            executions,
            rotation,
            survival,
        })
    }

    fn measure(&self, evaluator: &Evaluator<'_>, build: &Build) -> StatWeightMeasurement {
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let main = build.main_skill.as_deref();
        let targets = [self.matrix.targets[0].target];
        let results = gd_rotation::evaluate_rotation_execution_matrix(
            evaluator,
            build,
            main,
            &targets,
            &self.executions,
            &cfg,
            &self.rotation,
        );
        let values = results
            .iter()
            .map(BuildResult::dps_total)
            .collect::<Vec<_>>();
        let dps = EvaluationMatrixScores::compute(&self.matrix, &values).aggregate;
        let breakdown = gd_survival::defense_breakdown(
            &results[0].sheet,
            self.survival.difficulty,
            results[0].leech.health_per_second,
        );
        let ehp = if breakdown.ehp_reference.is_finite() {
            breakdown.ehp_reference as f32
        } else {
            0.0
        };
        StatWeightMeasurement {
            dps,
            ehp: breakdown.ehp_reference,
            survival: ehp,
            life: results[0].sheet.life,
        }
    }
}

struct StatWeightMeasurement {
    dps: f32,
    ehp: f64,
    survival: f32,
    life: f32,
}

impl StatWeightMeasurement {
    fn finite_ehp(&self) -> f32 {
        if self.ehp.is_finite() {
            self.ehp as f32
        } else {
            0.0
        }
    }

    fn delta(&self, after: &Self, stat_label: String, delta_amount: f32) -> StatWeightEntry {
        let dps_delta = after.dps - self.dps;
        let dps_delta_pct = dps_delta_percent(self.dps, dps_delta);
        StatWeightEntry {
            stat_label,
            delta_amount,
            dps_delta,
            dps_delta_pct,
            ehp_delta: after.finite_ehp() - self.finite_ehp(),
            survival_delta: after.survival - self.survival,
            life_delta: after.life - self.life,
            amount_for_plus_5pct_dps: (dps_delta_pct > 0.01)
                .then(|| delta_amount * 5.0 / dps_delta_pct),
        }
    }
}

fn slot_accepts_item(target_slot: Slot, item_slot: Slot) -> bool {
    if target_slot == item_slot {
        return true;
    }
    matches!(
        (target_slot, item_slot),
        (Slot::Ring1 | Slot::Ring2, Slot::Ring1 | Slot::Ring2)
    )
}

fn extract_character_scope(
    source_metadata: Option<&serde_json::Value>,
) -> (Option<bool>, Option<String>) {
    let Some(meta) = source_metadata else {
        return (None, None);
    };
    let candidate = meta.get("character").unwrap_or(meta);
    let hardcore = candidate
        .get("hardcore")
        .or_else(|| candidate.get("is_hardcore"))
        .and_then(serde_json::Value::as_bool);
    let mod_name = candidate
        .get("mod")
        .or_else(|| candidate.get("mod_name"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    (hardcore, mod_name)
}

fn apply_mutation(build: &mut Build, mutation: &ChangeMutation) -> Result<()> {
    match mutation {
        ChangeMutation::EquipOwned { slot, item } => {
            build.gear.items.insert(*slot, item.base_record.clone());
            set_opt_record(&mut build.gear.prefix, *slot, &item.prefix_record);
            set_opt_record(&mut build.gear.suffix, *slot, &item.suffix_record);
            set_opt_record(&mut build.gear.component, *slot, &item.component_record);
            set_opt_record(&mut build.gear.augment, *slot, &item.augment_record);
            set_opt_record(&mut build.gear.ascended, *slot, &item.ascended_affix_record);
            if *slot == Slot::Relic {
                build.gear.relic_bonus = (!item.relic_completion_bonus_record.is_empty())
                    .then(|| item.relic_completion_bonus_record.clone());
            }
            build.rolls.insert(
                slot.name().to_string(),
                SlotRollSeeds {
                    item_seed: item.item_seed,
                    component_seed: item.component_seed,
                    augment_seed: item.augment_seed,
                    seed_rerolls: item.seed_rerolls,
                    affix_rerolls: item.affix_rerolls,
                },
            );
        }
        ChangeMutation::EquipBaseItem { slot, base_record } => {
            build.gear.items.insert(*slot, base_record.clone());
            build.gear.prefix.remove(slot);
            build.gear.suffix.remove(slot);
            build.gear.ascended.remove(slot);
            build.rolls.remove(slot.name());
        }
        ChangeMutation::SetComponent {
            slot,
            component_record,
        } => {
            match component_record {
                Some(path) if !path.is_empty() => {
                    build.gear.component.insert(*slot, path.clone());
                }
                _ => {
                    build.gear.component.remove(slot);
                }
            }
            if let Some(rolls) = build.rolls.get_mut(slot.name()) {
                rolls.component_seed = 0;
            }
        }
        ChangeMutation::SetAugment {
            slot,
            augment_record,
        } => {
            match augment_record {
                Some(path) if !path.is_empty() => {
                    build.gear.augment.insert(*slot, path.clone());
                }
                _ => {
                    build.gear.augment.remove(slot);
                }
            }
            if let Some(rolls) = build.rolls.get_mut(slot.name()) {
                rolls.augment_seed = 0;
            }
        }
        ChangeMutation::SetSkillRank { skill_path, points } => {
            if *points == 0 {
                build.skills.points.remove(skill_path);
            } else {
                build.skills.points.insert(skill_path.clone(), *points);
            }
        }
        ChangeMutation::AdjustAttributes {
            physique,
            cunning,
            spirit,
        } => {
            let apply_delta = |cur: u16, delta: i16, label: &str| -> Result<u16> {
                let next = i32::from(cur) + i32::from(delta);
                u16::try_from(next)
                    .with_context(|| format!("{label} attribute allocation cannot become negative"))
            };
            build.attributes[0] = apply_delta(build.attributes[0], *physique, "physique")?;
            build.attributes[1] = apply_delta(build.attributes[1], *cunning, "cunning")?;
            build.attributes[2] = apply_delta(build.attributes[2], *spirit, "spirit")?;
        }
        ChangeMutation::ToggleDevotionStar {
            star_path,
            allocated,
        } => {
            if star_path.is_empty() {
                bail!("devotion star path must not be empty");
            }
            if *allocated {
                if !build.devotions.stars.iter().any(|s| s == star_path) {
                    build.devotions.stars.push(star_path.clone());
                }
            } else {
                build.devotions.stars.retain(|s| s != star_path);
            }
            build.devotions.points_spent = build.devotions.stars.len() as u32;
        }
    }
    Ok(())
}

fn set_opt_record(map: &mut std::collections::HashMap<Slot, String>, slot: Slot, value: &str) {
    if value.is_empty() {
        map.remove(&slot);
    } else {
        map.insert(slot, value.to_string());
    }
}

fn compute_resistance_gaps(
    inspection: &ProductInspection,
    difficulty: Difficulty,
    overcap_target: f32,
) -> Vec<ResistanceGap> {
    let sheet_res = difficulty.sheet_resistances(&inspection.result.sheet);
    let overcap_target = overcap_target.max(0.0);
    let mut gaps: Vec<ResistanceGap> = CONSTRAINT_RESISTS
        .into_iter()
        .map(|ty| {
            let idx = ty as usize;
            let eff = sheet_res.effective_uncapped[idx];
            let cap = sheet_res.caps[idx];
            let displayed = sheet_res.displayed[idx];
            let cap_deficit = (cap - eff).max(0.0);
            let overcap = eff - cap;
            let overcap_deficit = (cap + overcap_target - eff).max(0.0);
            ResistanceGap {
                damage_type: damage::field_name(ty).to_string(),
                effective_uncapped: eff,
                displayed,
                cap,
                cap_deficit,
                overcap,
                overcap_target,
                overcap_deficit,
            }
        })
        .collect();
    gaps.sort_by(|a, b| {
        b.cap_deficit
            .total_cmp(&a.cap_deficit)
            .then_with(|| b.overcap_deficit.total_cmp(&a.overcap_deficit))
            .then_with(|| a.damage_type.cmp(&b.damage_type))
    });
    gaps
}

fn compute_point_headroom(
    build: &Build,
    devotions: &gd_model::devotions::DevotionDb,
) -> PointHeadroom {
    let budgets = build.resolved_point_budgets();
    let skills_spent = u32::from(build.mastery[0])
        + u32::from(build.mastery[1])
        + build
            .skills
            .points
            .values()
            .map(|&p| u32::from(p))
            .sum::<u32>();
    let attributes_spent = u32::from(build.attributes[0])
        + u32::from(build.attributes[1])
        + u32::from(build.attributes[2]);
    let devotions_spent = if !build.devotions.stars.is_empty() {
        build.devotions.stars.len() as u32
    } else if !build.devotions.constellations.is_empty() {
        build
            .devotions
            .constellations
            .iter()
            .map(|c| devotions.constellations.get(c).map_or(0, Vec::len) as u32)
            .sum()
    } else {
        build.devotions.points_spent
    };
    PointHeadroom {
        skills_spent,
        skills_budget: budgets.skills,
        skills_remaining: budgets.skills.saturating_sub(skills_spent),
        attributes_spent,
        attributes_budget: budgets.attributes,
        attributes_remaining: budgets.attributes.saturating_sub(attributes_spent),
        devotions_spent,
        devotions_budget: budgets.devotions,
        devotions_remaining: budgets.devotions.saturating_sub(devotions_spent),
        from_save_ceilings: build.point_budgets.is_some(),
    }
}

fn build_change_preview(
    before: &ProductInspection,
    after: &ProductInspection,
    difficulty: Difficulty,
    legality_errors: Vec<String>,
) -> ChangePreview {
    let dps_before = before.metrics.practical_dps;
    let dps_after = after.metrics.practical_dps;
    let dps_delta = dps_after - dps_before;
    let dps_delta_pct = dps_delta_percent(dps_before, dps_delta);
    let surv_before = before.metrics.selected_encounter_survival;
    let surv_after = after.metrics.selected_encounter_survival;
    let ehp_before = before.metrics.ehp_reference;
    let ehp_after = after.metrics.ehp_reference;
    let res_before = difficulty.sheet_resistances(&before.result.sheet);
    let res_after = difficulty.sheet_resistances(&after.result.sheet);

    let mut resist_deltas = Vec::new();
    let mut deficit_before = 0.0f32;
    let mut deficit_after = 0.0f32;
    for ty in CONSTRAINT_RESISTS {
        let idx = ty as usize;
        let rb = res_before.effective_uncapped[idx];
        let ra = res_after.effective_uncapped[idx];
        deficit_before += (res_before.caps[idx] - rb).max(0.0);
        deficit_after += (res_after.caps[idx] - ra).max(0.0);
        let delta = ra - rb;
        if delta.abs() > 1e-3 {
            resist_deltas.push(ResistDelta {
                damage_type: damage::field_name(ty).to_string(),
                before: rb,
                after: ra,
                delta,
            });
        }
    }

    let conf_before = before.confidence.absolute().label().to_string();
    let conf_after = after.confidence.absolute().label().to_string();
    let confidence_changed = conf_before != conf_after;
    let is_legal = legality_errors.is_empty();

    ChangePreview {
        practical_dps_before: dps_before,
        practical_dps_after: dps_after,
        practical_dps_delta: dps_delta,
        practical_dps_delta_pct: dps_delta_pct,
        ehp_before,
        ehp_after,
        ehp_delta: ehp_after - ehp_before,
        survival_before: surv_before,
        survival_after: surv_after,
        survival_delta: surv_after - surv_before,
        life_delta: after.result.sheet.life - before.result.sheet.life,
        oa_delta: after.result.sheet.oa - before.result.sheet.oa,
        da_delta: after.result.sheet.da - before.result.sheet.da,
        armor_delta: after.result.sheet.armor - before.result.sheet.armor,
        absorption_delta: after.result.sheet.absorption - before.result.sheet.absorption,
        resist_deltas,
        resist_deficit_before: deficit_before,
        resist_deficit_after: deficit_after,
        fixes_resist_gap: deficit_after + 1e-3 < deficit_before,
        legality_errors,
        is_legal,
        confidence_before: conf_before,
        confidence_after: conf_after,
        confidence_changed,
    }
}

fn dps_delta_percent(before: f32, delta: f32) -> f32 {
    if before.abs() > 1e-4 {
        (delta / before) * 100.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoadedModel;
    use gd_data::record::{Field, FieldValue, Record};
    use gd_model::devotions::DevotionDb;
    use gd_model::inventory::InventorySource;
    use gd_model::items::{Classification, Item};
    use gd_model::skills::ClassTree;
    use std::collections::HashMap;

    fn workbench_fixture() -> (Application, ProductImproveRequest) {
        let store = gd_model::store::Store {
            records: HashMap::new(),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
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
                name: "Soldier".into(),
                mastery: skill.clone(),
                skills: vec![skill.clone()],
            },
            ClassTree {
                id: 2,
                name: "Demolitionist".into(),
                mastery: skill,
                skills: Vec::new(),
            },
        ];

        let fire_res = vocab.intern("defensiveFire");
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let life = vocab.intern("characterLife");

        let base_head = Item {
            id: 0,
            path: "records/items/gearhead/base_head.dbr".into(),
            type_name: "ArmorProtective_Head".into(),
            name: "Base Helm".into(),
            slot: Slot::Head,
            level: 1,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: vec![(fire_res, 20.0), (life, 100.0)],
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
            jitter: 25.0,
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
        let mut better_head = base_head.clone();
        better_head.id = 1;
        better_head.path = "records/items/gearhead/better_head.dbr".into();
        better_head.name = "Better Helm".into();
        better_head.stats = vec![
            (fire_res, 90.0),
            (life, 500.0),
            (phys_min, 2_000.0),
            (phys_max, 2_000.0),
        ];

        let mut high_level_head = better_head.clone();
        high_level_head.id = 2;
        high_level_head.path = "records/items/gearhead/lvl100_head.dbr".into();
        high_level_head.name = "Level 100 Helm".into();
        high_level_head.level = 100;
        high_level_head.reqs = [100, 0, 0, 0];

        let mut items = gd_model::items::ItemDb::default();
        for (id, item) in [base_head, better_head, high_level_head]
            .into_iter()
            .enumerate()
        {
            items.by_path.insert(item.path.clone(), id as u32);
            items.by_slot[gd_model::items::slot_index(item.slot)].push(id as u32);
            items.items.push(item);
        }

        let app = Application::new(LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions: DevotionDb {
                constellations: Default::default(),
                star_links: Default::default(),
                names: Default::default(),
                star_stats: Default::default(),
                affinity: Default::default(),
                procs: Default::default(),
            },
        });

        let mut build = Build::default();
        build.level = 50;
        build.classes = [1, 2];
        build.main_skill = Some("records/skills/test/main.dbr".into());
        build
            .skills
            .points
            .insert("records/skills/test/main.dbr".into(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "records/items/gearhead/base_head.dbr".into());

        let request = ProductImproveRequest {
            build,
            source_metadata: Some(serde_json::json!({"hardcore": false, "mod": ""})),
            ..Default::default()
        };
        (app, request)
    }

    fn owned(id: i64, base: &str, seed: u32, hc: bool, mod_name: &str) -> OwnedItemInstance {
        let source = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: id,
        };
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: seed,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
            is_hardcore: Some(hc),
            mod_name: Some(mod_name.into()),
        }
    }

    fn fixture_addon(
        model: &mut LoadedModel,
        path: &str,
        flags: &str,
        min_level: u32,
        stats: &[(&str, f32)],
    ) -> Item {
        let mut addon = model.items.items[0].clone();
        addon.path = path.into();
        addon.name = path.into();
        addon.jitter = 0.0;
        addon.reqs = [min_level, 0, 0, 0];
        addon.augment_slots = vec![(flags.into(), true)];
        addon.stats = stats
            .iter()
            .map(|&(field, value)| (model.vocab.intern(field), value))
            .collect();
        addon
    }

    fn assert_close(actual: f32, expected: f32) {
        let tolerance = 1e-4 * expected.abs().max(1.0);
        assert!(
            (actual - expected).abs() <= tolerance,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn stat_weights_match_independent_evaluations_and_target_resistance_change() {
        let (mut app, mut request) = workbench_fixture();
        let stats = [
            ("characterOffensiveAbility", 100.0),
            ("characterDefensiveAbility", 100.0),
            ("characterLife", 500.0),
            ("characterAttackSpeedModifier", 10.0),
            ("characterSpellCastSpeedModifier", 10.0),
            ("offensiveTotalDamageModifier", 100.0),
        ];
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        model.trees[0].skills[0].cast_time_seconds = 0.8;
        model.trees[0].skills[0].cast_time_default = 0.8;
        let fire_min = model.vocab.intern("offensiveFireMin");
        let fire_max = model.vocab.intern("offensiveFireMax");
        model.trees[0].skills[0].level_stats[0].extend([(fire_min, 3_000.0), (fire_max, 3_000.0)]);
        for (field, amount) in stats {
            let addon = fixture_addon(model, field, "head", 1, &[(field, amount)]);
            model
                .items
                .component_by_path
                .insert(field.into(), model.items.components.len() as u32);
            model.items.components.push(addon);
        }
        let existing_life = model.vocab.intern("characterLife");
        model
            .devotions
            .star_stats
            .insert("fixture-star".into(), vec![(existing_life, 250.0)]);
        model
            .devotions
            .constellations
            .insert("fixture-constellation".into(), vec!["fixture-star".into()]);
        request
            .build
            .devotions
            .constellations
            .push("fixture-constellation".into());
        request.context.target.da = 700.0;
        request.context.target.resists[damage::FIRE as usize] = 45.0;
        request.selected_encounter = gd_survival::default_scenarios()
            .last()
            .map(|s| s.name.into());
        request.context.execution_profiles = vec![
            ExecutionSpec::preset("practical").unwrap(),
            ExecutionSpec::preset("relaxed").unwrap(),
        ];

        let original = request.build.clone();
        let report = app.stat_weights(&request).unwrap();
        assert_eq!(report.entries.len(), 7);
        assert_eq!(report.primary_damage_type, "Fire");
        let baseline = app.inspect_build(&request).unwrap();
        assert_close(report.baseline_dps, baseline.metrics.practical_dps);
        assert_close(
            report.baseline_survival,
            baseline.metrics.selected_encounter_survival,
        );
        for ((field, amount), entry) in stats.into_iter().zip(&report.entries) {
            let preview = app
                .preview_change(
                    &request,
                    &ChangeMutation::SetComponent {
                        slot: Slot::Head,
                        component_record: Some(field.into()),
                    },
                )
                .unwrap();
            assert!(preview.is_legal);
            assert_eq!(entry.delta_amount, amount);
            assert_close(entry.dps_delta, preview.practical_dps_delta);
            assert_close(entry.dps_delta_pct, preview.practical_dps_delta_pct);
            assert_close(entry.survival_delta, preview.survival_delta);
            assert_close(entry.life_delta, preview.life_delta);
        }
        assert!(report.entries[0].dps_delta > 0.0);
        assert_eq!(report.entries[1].amount_for_plus_5pct_dps, None);
        assert_close(report.entries[2].life_delta, 500.0);
        assert!(report.entries[2].ehp_delta > 0.0);
        assert!(report.entries[4].dps_delta > 0.0);
        assert!(report.entries[5].dps_delta > 0.0);

        let mut reduced_resist = request.clone();
        reduced_resist.context.target.resists[damage::FIRE as usize] -= 10.0;
        let after = app.inspect_build(&reduced_resist).unwrap();
        let rr = &report.entries[6];
        assert_eq!(rr.delta_amount, -10.0);
        assert!(rr.dps_delta > 0.0);
        assert_close(
            rr.dps_delta,
            after.metrics.practical_dps - baseline.metrics.practical_dps,
        );
        assert_eq!(rr.survival_delta, 0.0);
        assert_close(
            rr.amount_for_plus_5pct_dps.unwrap(),
            -50.0 / rr.dps_delta_pct,
        );
        assert_eq!(request.build, original);

        request.build.devotions.constellations.clear();
        request.build.devotions.stars.push("fixture-star".into());
        assert_eq!(app.stat_weights(&request).unwrap(), report);
    }

    #[test]
    fn stat_weight_threshold_requires_a_measurable_relative_gain() {
        let baseline = StatWeightMeasurement {
            dps: 1_000.0,
            ehp: 20_000.0,
            survival: 1.0,
            life: 500.0,
        };
        let mut after = StatWeightMeasurement {
            dps: 1_000.05,
            ..baseline
        };
        assert_eq!(
            baseline
                .delta(&after, "sample".into(), 100.0)
                .amount_for_plus_5pct_dps,
            None
        );
        after.dps = 1_020.0;
        assert_eq!(
            baseline
                .delta(&after, "sample".into(), 100.0)
                .amount_for_plus_5pct_dps,
            Some(250.0)
        );
        let zero = StatWeightMeasurement {
            dps: 0.0,
            ..baseline
        };
        let entry = zero.delta(&after, "sample".into(), 100.0);
        assert_eq!(entry.dps_delta, 1_020.0);
        assert_eq!(entry.dps_delta_pct, 0.0);
        assert_eq!(entry.amount_for_plus_5pct_dps, None);
    }

    #[test]
    fn skill_scan_ranks_exact_previews_and_enforces_classes_tiers_caps_and_budget() {
        let (mut app, mut request) = workbench_fixture();
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        let life = model.vocab.intern("characterLife");
        let physical_pct = model.vocab.intern("offensivePhysicalModifier");
        let main = &mut model.trees[0].skills[0];
        main.level_stats.push(
            main.level_stats[0]
                .iter()
                .map(|&(id, value)| (id, value * 3.0))
                .collect(),
        );
        main.damage_payload_levels.push(true);
        let passive = |path: &str, mastery_req: u8, stats| {
            let mut skill = model.trees[0].skills[0].clone();
            skill.path = path.into();
            skill.name = path.into();
            skill.type_name = "Skill_Passive".into();
            skill.max_level = 1;
            skill.ultimate = 1;
            skill.mastery_req = mastery_req;
            skill.level_stats = vec![stats];
            skill
        };
        let soldier = [
            passive("locked", 6, vec![(physical_pct, 900.0)]),
            passive("capped", 1, Vec::new()),
            passive("b-neutral", 1, Vec::new()),
            passive("a-neutral", 1, Vec::new()),
        ];
        let demolitionist = passive("health", 3, vec![(life, 500.0)]);
        let outsider = ClassTree {
            id: 3,
            name: "Other".into(),
            mastery: model.trees[0].mastery.clone(),
            skills: vec![passive("wrong-class", 0, vec![(physical_pct, 999.0)])],
        };
        model.trees[0].skills.extend(soldier);
        model.trees[1].skills.push(demolitionist);
        for tree in &mut model.trees {
            for stats in &mut tree.mastery.level_stats {
                stats.clear();
            }
        }
        model.trees.push(outsider);
        request.build.mastery = [5, 3];
        request.build.skills.points.insert("capped".into(), 1);
        request.build.point_budgets = Some(gd_model::build_spec::PointBudgets {
            skills: 11,
            attributes: 0,
            devotions: 0,
        });

        let main_path = request.build.main_skill.as_deref().unwrap();
        let scan = app.scan_skill_point_upgrades(&request, 0).unwrap();
        assert_eq!(scan.points_remaining, 1);
        let paths = scan
            .candidates
            .iter()
            .map(|entry| entry.skill_path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, [main_path, "health", "a-neutral", "b-neutral"]);
        assert!(scan.candidates[0].dps_delta > 0.0);
        assert!(scan.candidates[1].survival_delta > 0.0);
        assert_eq!(scan.candidates[1].current_points, 0);
        for entry in &scan.candidates {
            assert_eq!(entry.next_points, entry.current_points + 1);
            assert_eq!(
                entry.preview,
                app.preview_change(
                    &request,
                    &ChangeMutation::SetSkillRank {
                        skill_path: entry.skill_path.clone(),
                        points: entry.next_points,
                    },
                )
                .unwrap()
            );
            assert!(entry.preview.is_legal);
        }
        assert_eq!(
            app.scan_skill_point_upgrades(&request, 2)
                .unwrap()
                .candidates,
            scan.candidates[..2]
        );

        request.build.point_budgets.as_mut().unwrap().skills = 10;
        let exhausted = app.scan_skill_point_upgrades(&request, 0).unwrap();
        assert_eq!(exhausted.points_remaining, 0);
        assert_eq!(exhausted.candidates, scan.candidates);

        request.build.level = 1;
        request.build.mastery = [5, 6];
        request.build.point_budgets = None;
        let at_maximum = app.scan_skill_point_upgrades(&request, 0).unwrap();
        assert_eq!(at_maximum.points_remaining, 0);
        let paths = at_maximum
            .candidates
            .iter()
            .map(|entry| entry.skill_path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, [main_path, "health", "a-neutral", "b-neutral"]);
        assert!(
            at_maximum
                .candidates
                .iter()
                .all(|entry| entry.preview.is_legal)
        );
    }

    #[test]
    fn skill_scan_matches_preview_when_an_unmodeled_action_gains_a_damage_payload() {
        let (mut app, request) = workbench_fixture();
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        let skill = &mut model.trees[0].skills[0];
        let damage_stats = std::mem::take(&mut skill.level_stats[0]);
        skill.level_stats.push(damage_stats);
        skill.damage_payload_levels = vec![false, true];

        let scan = app.scan_skill_point_upgrades(&request, 0).unwrap();
        let [entry] = scan.candidates.as_slice() else {
            panic!(
                "expected exactly one candidate, got {}",
                scan.candidates.len()
            );
        };
        let preview = app
            .preview_change(
                &request,
                &ChangeMutation::SetSkillRank {
                    skill_path: entry.skill_path.clone(),
                    points: 2,
                },
            )
            .unwrap();
        assert_eq!(entry.preview, preview);
        assert_eq!(entry.preview.confidence_before, "unsupported");
        assert!(entry.preview.practical_dps_after > 0.0);
    }

    #[test]
    fn addon_scan_ranks_exact_layers_and_accounts_for_the_full_catalog() {
        let (mut app, mut request) = workbench_fixture();
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        for (is_component, path, flag, req, stats) in [
            (true, "equipped", "head", 1, &[][..]),
            (
                true,
                "b-damage",
                "head",
                1,
                &[("offensivePhysicalModifier", 100.0)],
            ),
            (
                true,
                "a-damage",
                "head",
                1,
                &[("offensivePhysicalModifier", 100.0)],
            ),
            (
                true,
                "wrong-item",
                "chest",
                1,
                &[("offensivePhysicalModifier", 500.0)],
            ),
            (
                false,
                "high-level",
                "head",
                75,
                &[("offensivePhysicalModifier", 500.0)],
            ),
            (
                false,
                "defense",
                "head",
                1,
                &[("defensiveFire", 80.0), ("characterLife", 500.0)],
            ),
            (false, "neutral", "head", 1, &[]),
        ] {
            let addon = fixture_addon(model, path, flag, req, stats);
            let (catalog, index) = if is_component {
                (
                    &mut model.items.components,
                    &mut model.items.component_by_path,
                )
            } else {
                (&mut model.items.augments, &mut model.items.augment_by_path)
            };
            index.insert(path.into(), catalog.len() as u32);
            catalog.push(addon);
        }
        request
            .build
            .gear
            .component
            .insert(Slot::Head, "equipped".into());
        request.build.rolls.insert(
            Slot::Head.name().into(),
            SlotRollSeeds {
                item_seed: 42,
                component_seed: 123,
                ..Default::default()
            },
        );
        request.roll_mode = RollMode::Imported;
        let original = request.build.clone();

        let scan = app.scan_addon_upgrades(&request, Slot::Head, 0).unwrap();
        assert_eq!(scan.funnel.total_inventory_rows, 7);
        assert_eq!(scan.funnel.scope_compatible_rows, 7);
        assert_eq!(scan.funnel.slot_matching_rows, 6);
        assert_eq!(scan.funnel.legal_candidates, 4);
        assert_eq!(scan.funnel.positive_upgrades, 3);
        assert_eq!(
            scan.funnel.rejection_reasons,
            BTreeMap::from([
                ("incompatible_item".into(), 1),
                ("already_equipped".into(), 1),
                ("illegal_for_character".into(), 1),
                ("not_an_upgrade".into(), 1),
            ])
        );
        let paths = scan
            .candidates
            .iter()
            .map(|entry| entry.record_path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["a-damage", "b-damage", "defense", "neutral"]);
        assert!(scan.candidates[0].improves_dps);
        assert!(scan.candidates[2].improves_survival);
        assert!(scan.candidates[2].fixes_resist_gap);
        for entry in &scan.candidates {
            let mutation = match entry.kind {
                "component" => ChangeMutation::SetComponent {
                    slot: Slot::Head,
                    component_record: Some(entry.record_path.clone()),
                },
                "augment" => ChangeMutation::SetAugment {
                    slot: Slot::Head,
                    augment_record: Some(entry.record_path.clone()),
                },
                other => panic!("unexpected addon kind {other:?}"),
            };
            assert_eq!(
                entry.preview,
                app.preview_change(&request, &mutation).unwrap()
            );
            assert!(entry.preview.is_legal);
        }
        let limited = app.scan_addon_upgrades(&request, Slot::Head, 1).unwrap();
        assert_eq!(limited.funnel, scan.funnel);
        assert_eq!(limited.candidates, scan.candidates[..1]);
        let empty = app.scan_addon_upgrades(&request, Slot::OffHand, 0).unwrap();
        assert_eq!(empty.funnel.rejection_reasons["empty_slot"], 7);
        assert!(empty.candidates.is_empty());
        assert_eq!(request.build, original);
    }

    #[test]
    fn diagnose_build_reports_resistance_gaps_headroom_and_calcs() {
        let (app, request) = workbench_fixture();
        let diag = app.diagnose_build(&request, 25.0).unwrap();
        assert!(diag.practical_dps > 0.0);
        assert_eq!(diag.resistance_gaps.len(), CONSTRAINT_RESISTS.len());
        assert!(diag.resistance_gaps[0].cap_deficit > 0.0);
        assert!(diag.point_headroom.skills_remaining > 0);
        assert!(diag.defense_breakdown.ehp_reference.is_sign_positive());
        assert!(
            diag.defense_breakdown
                .max_hit_by_type
                .iter()
                .all(|hit| *hit > 0.0)
        );
        let calcs = diag.calcs.expect("calcs ledger present");
        assert!(calcs.dps > 0.0);
        let dps = calcs
            .lines
            .iter()
            .find(|line| line.key == "dps:total")
            .unwrap();
        assert_eq!(dps.unit, "DPS");
        assert!((dps.stage_subtotal - f64::from(calcs.dps)).abs() < 1e-3);
        let base = calcs
            .lines
            .iter()
            .find(|line| line.stage == "base")
            .unwrap();
        assert_eq!(base.stage_title, "Base damage");
        assert_eq!(base.unit, "flat");
        assert!(base.damage_type.is_some());
        assert!(calcs.lines.iter().all(|line| !line.source.contains(".dbr")));
    }

    #[test]
    fn walkthrough_preserves_fractional_conversion_and_all_three_resistance_reductions() {
        let (mut app, mut request) = workbench_fixture();
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        model.trees[0].skills[0].conversions = vec![(damage::PHYS, damage::FIRE, 45.25)];
        model.items.items[0].conversions = vec![(damage::PHYS, damage::COLD, 12.5)];
        for (stat, value) in [
            ("offensiveFireResistanceReductionAbsolute", 8.0),
            ("offensiveFireReductionPercent", 20.0),
            ("offensiveFireResistanceReductionPercent", 15.0),
        ] {
            model.items.items[0]
                .stats
                .push((model.vocab.intern(stat), value));
        }
        request.context.target.resists[damage::FIRE as usize] = 50.0;
        let report = app.diagnose_workbench(&request, 25.0).unwrap();
        let flow = report.damage_walkthrough.unwrap();
        assert_eq!(flow.conversions.len(), 2);
        for (conversion, (destination, percent, scope)) in flow.conversions.iter().zip([
            (damage::FIRE, 45.25, ConversionScope::Skill),
            (damage::COLD, 12.5, ConversionScope::Gear),
        ]) {
            assert_eq!(conversion.from, damage::PHYS);
            assert_eq!(conversion.to, destination);
            assert_eq!(conversion.percent, percent);
            assert!(conversion.scope == scope);
            assert_close(
                flow.conversion_flow[damage::PHYS as usize][destination as usize],
                flow.converted[destination as usize],
            );
        }
        let [rr] = flow.resistance_reductions.as_slice() else {
            panic!("expected only Fire resistance reduction");
        };
        assert_eq!(rr.damage_type, damage::FIRE);
        assert_eq!((rr.flat, rr.stacking, rr.relative), (8.0, 20.0, 15.0));
        assert_close(rr.effective_resist, 17.5);
        assert_close(rr.damage_gain_pct, 65.0);
    }

    #[test]
    fn core_walkthrough_attributes_equal_conversion_terms_to_their_owners() {
        let (mut app, request) = workbench_fixture();
        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        let skill = &mut model.trees[0].skills[0];
        let term = (damage::PHYS, damage::FIRE, 25.0);
        skill.conversions.push(term);
        let helm = &mut model.items.items[0];
        helm.conversions.push(term);
        helm.skill_modifiers
            .push(gd_model::items::ItemSkillModifier {
                modified_skill: skill.path.clone(),
                modifier_skill: "records/skills/item-modifier.dbr".into(),
                stats: Vec::new(),
                conversions: vec![term],
            });
        let skill_path = skill.path.clone();
        let helm_path = helm.path.clone();
        let set_path = "records/items/test-set.dbr";
        model.items.sets.insert(
            set_path.into(),
            gd_model::items::SetRecord {
                path: set_path.into(),
                name: "Test Set".into(),
                members: vec![helm_path.clone()],
                stats: vec![Vec::new()],
                conversions: vec![term],
                skill_bonuses: vec![Vec::new()],
                mastery_bonuses: vec![Vec::new()],
                skill_modifiers: vec![Vec::new()],
                granted_skills: vec![Vec::new()],
                dual_wield_melee: vec![false],
                dual_wield_ranged: vec![false],
            },
        );

        let core = app.diagnose_workbench_core(&request, 25.0).unwrap();
        let flow = core.damage_walkthrough.unwrap();
        let terms: Vec<_> = flow
            .conversions
            .iter()
            .map(|term| {
                assert_eq!(
                    (term.from, term.to, term.percent),
                    (damage::PHYS, damage::FIRE, 25.0)
                );
                (term.scope, term.source.as_deref().unwrap())
            })
            .collect();
        assert!(
            terms
                == [
                    (ConversionScope::Skill, skill_path.as_str()),
                    (ConversionScope::Skill, helm_path.as_str()),
                    (ConversionScope::Gear, helm_path.as_str()),
                    (
                        ConversionScope::Gear,
                        "set records/items/test-set.dbr (1 piece tier)"
                    ),
                ]
        );
        assert_close(
            flow.conversion_flow[damage::PHYS as usize][damage::FIRE as usize],
            flow.base[damage::PHYS as usize] * (1.0 - 0.75_f32.powi(4)),
        );
    }

    #[test]
    fn attribute_values_compare_each_allocation_with_the_same_build() {
        let (app, mut request) = workbench_fixture();
        request.build.attributes = [12, 8, 3];
        request.context.target.da = 700.0;
        let report = app.diagnose_workbench(&request, 25.0).unwrap();
        assert_eq!(report.attribute_values.len(), 6);
        for (index, attribute) in ["Physique", "Cunning", "Spirit"].into_iter().enumerate() {
            for (offset, points) in [1, 10].into_iter().enumerate() {
                let row = &report.attribute_values[index * 2 + offset];
                assert_eq!((row.attribute, row.points), (attribute, points));
                let change = row.change.as_ref().unwrap();
                let mut sample = request.clone();
                sample.build.attributes[index] += points;
                let after = app.inspect_build(&sample).unwrap();
                assert_close(
                    change.dps,
                    after.metrics.practical_dps - report.build.practical_dps,
                );
                assert_close(
                    change.ehp.unwrap() as f32,
                    after.metrics.ehp_reference
                        - report.build.defense_breakdown.ehp_reference as f32,
                );
            }
        }
        assert_eq!(request.build.attributes, [12, 8, 3]);
    }

    #[test]
    fn diagnose_build_reports_actual_energy_deficit_without_a_constraint_limit() {
        let (mut app, mut request) = workbench_fixture();
        request.context.rotation = Some(gd_rotation::RotationConfig {
            energy_model: gd_rotation::EnergyModel::AverageRate,
            ..Default::default()
        });
        let sustained = app.diagnose_build(&request, 25.0).unwrap().defenses;
        assert!(sustained.energy_sustained_feasible);
        assert_eq!(sustained.energy_net_deficit_per_sec, 0.0);

        let model = std::sync::Arc::get_mut(&mut app.model).unwrap();
        let cost = model.vocab.intern("skillManaCost");
        let skill = &mut model.trees[0].skills[0];
        skill.mana_cost = 1_000.0;
        skill.level_stats[0].push((cost, skill.mana_cost));
        let insufficient = app.diagnose_build(&request, 25.0).unwrap().defenses;
        assert!(!insufficient.energy_sustained_feasible);
        assert!(insufficient.energy_net_deficit_per_sec > 0.0);
    }

    #[test]
    fn preview_change_computes_exact_deltas_and_legality() {
        let (app, request) = workbench_fixture();
        let upgrade = app
            .preview_change(
                &request,
                &ChangeMutation::EquipBaseItem {
                    slot: Slot::Head,
                    base_record: "records/items/gearhead/better_head.dbr".into(),
                },
            )
            .unwrap();
        assert!(upgrade.is_legal);
        assert!(upgrade.practical_dps_delta > 0.0);
        assert!(upgrade.life_delta > 0.0);
        assert!(upgrade.fixes_resist_gap);

        let too_high = app
            .preview_change(
                &request,
                &ChangeMutation::EquipBaseItem {
                    slot: Slot::Head,
                    base_record: "records/items/gearhead/lvl100_head.dbr".into(),
                },
            )
            .unwrap();
        assert!(!too_high.is_legal);
        assert!(!too_high.legality_errors.is_empty());
    }

    #[test]
    fn scan_owned_slot_upgrades_filters_scope_validates_legality_and_ranks_exact_rolls() {
        let (app, request) = workbench_fixture();
        let mut inv = InventorySnapshot::default();
        // Two differently rolled softcore copies of Better Helm
        inv.add_item(owned(
            1,
            "records/items/gearhead/better_head.dbr",
            0,
            false,
            "",
        ));
        inv.add_item(owned(
            2,
            "records/items/gearhead/better_head.dbr",
            1,
            false,
            "",
        ));
        // Hardcore copy -> must be excluded by scope
        inv.add_item(owned(
            3,
            "records/items/gearhead/better_head.dbr",
            2,
            true,
            "",
        ));
        // Level 100 helm on level 50 char -> must be rejected as illegal
        inv.add_item(owned(
            4,
            "records/items/gearhead/lvl100_head.dbr",
            3,
            false,
            "",
        ));

        let scan = app
            .scan_owned_slot_upgrades(&request, Slot::Head, &inv, 10)
            .unwrap();
        assert_eq!(scan.funnel.total_inventory_rows, 4);
        assert_eq!(scan.funnel.scope_compatible_rows, 3);
        assert_eq!(scan.funnel.slot_matching_rows, 3);
        assert_eq!(scan.funnel.legal_candidates, 2);
        assert_eq!(scan.funnel.positive_upgrades, 2);
        assert_eq!(
            scan.funnel.rejection_reasons["scope_mismatch_hardcore_or_mod"],
            1
        );
        assert_eq!(scan.funnel.rejection_reasons["illegal_for_character"], 1);
        assert_eq!(scan.candidates.len(), 2);
        for entry in &scan.candidates {
            let item = inv
                .items
                .iter()
                .find(|row| row.instance_id == entry.instance_id)
                .unwrap();
            let preview = app
                .preview_change(
                    &request,
                    &ChangeMutation::EquipOwned {
                        slot: Slot::Head,
                        item: item.clone(),
                    },
                )
                .unwrap();
            assert_eq!(entry.preview, preview);
        }
        // Two different seeds produce distinct exact DPS values and are sorted highest-first.
        assert_ne!(
            scan.candidates[0].preview.practical_dps_after,
            scan.candidates[1].preview.practical_dps_after
        );
        assert!(
            scan.candidates[0].preview.practical_dps_after
                >= scan.candidates[1].preview.practical_dps_after
        );
    }
}
