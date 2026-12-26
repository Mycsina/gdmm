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

use crate::Application;
use crate::product::{ProductImproveRequest, ProductInspection, UnsupportedBaselineEffect};
use anyhow::{Context, Result, bail};
use gd_evaluator::ledger;
use gd_evaluator::quality::Difficulty;
use gd_model::build_spec::{Build, SlotRollSeeds};
use gd_model::charsheet::{CONSTRAINT_RESISTS, CharConfig};
use gd_model::damage::{self, N_TYPES};
use gd_model::devotions::DevotionRules;
use gd_model::inventory::{InventorySnapshot, OwnedItemInstance};
use gd_model::items::Slot;
use gd_model::rolls::RollMode;
use gd_model::validation::{BuildValidator, Severity};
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

/// Complete Solved Exile "Lab" + PoB "Calcs" diagnostic snapshot of one build.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuildDiagnostics {
    pub canonical_build_hash: String,
    pub practical_dps: f32,
    pub selected_encounter_survival: f32,
    pub difficulty: String,
    pub resistance_gaps: Vec<ResistanceGap>,
    pub defenses: DefensiveDiagnostics,
    pub point_headroom: PointHeadroom,
    pub confidence: DiagnosticsConfidence,
    pub legality_errors: Vec<String>,
    pub calcs: Option<CalcsBreakdown>,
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

/// Explicit accounting of every physical item considered during a slot scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UpgradeFunnel {
    pub total_inventory_rows: usize,
    pub scope_compatible_rows: usize,
    pub slot_matching_rows: usize,
    pub legal_candidates: usize,
    pub positive_upgrades: usize,
    pub rejection_reasons: BTreeMap<String, usize>,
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
    pub baseline_survival: f32,
    pub funnel: UpgradeFunnel,
    pub candidates: Vec<SlotUpgradeCandidate>,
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
        let difficulty = request.survival.difficulty;
        let resistance_gaps = compute_resistance_gaps(&inspection, difficulty, overcap_target);

        let weakest = inspection
            .survival
            .outcomes
            .iter()
            .min_by(|a, b| a.score.total_cmp(&b.score));
        let burst_failures = inspection
            .survival
            .outcomes
            .iter()
            .filter(|o| !o.burst_survived)
            .map(|o| o.scenario.to_string())
            .collect();
        let sheet = &inspection.result.sheet;
        let defenses = DefensiveDiagnostics {
            life: sheet.life,
            oa: sheet.oa,
            da: sheet.da,
            armor: sheet.armor,
            absorption: sheet.absorption,
            absorption_gap: (100.0 - sheet.absorption).max(0.0),
            weakest_scenario: weakest.map(|o| o.scenario.to_string()),
            weakest_scenario_score: weakest.map_or(0.0, |o| o.score),
            burst_failures,
            energy_sustained_feasible: inspection.constraint.energy.sustained_feasible,
            energy_burst_seconds: inspection.constraint.energy.burst_seconds,
            energy_recovery_seconds: inspection.constraint.energy.recovery_seconds,
            energy_net_deficit_per_sec: inspection.constraint.energy_deficit,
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
        let calcs = self.compute_calcs_breakdown(request, &inspection.build)?;

        Ok(BuildDiagnostics {
            canonical_build_hash: format!("{:016x}", inspection.canonical_build_hash),
            practical_dps: inspection.metrics.practical_dps,
            selected_encounter_survival: inspection.metrics.selected_encounter_survival,
            difficulty: format!("{difficulty:?}"),
            resistance_gaps,
            defenses,
            point_headroom,
            confidence,
            legality_errors,
            calcs,
        })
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

        let mut mutated_req = request.clone();
        mutated_req.build = mutated_build.clone();
        mutated_req.owned = None;
        if matches!(mutation, ChangeMutation::EquipOwned { .. }) {
            mutated_req.roll_mode = RollMode::Imported;
        }

        let after = self.inspect_build(&mutated_req)?;
        let legality_errors = self.validate_build_errors(&mutated_build);
        Ok(build_change_preview(
            &baseline,
            &after,
            request.survival.difficulty,
            legality_errors,
        ))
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
        let baseline = self.inspect_build(request)?;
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

        let mut candidates = Vec::new();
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
            let mut mutated_build = request.build.clone();
            apply_mutation(&mut mutated_build, &mutation)?;

            let legality_errors = self.validate_build_errors(&mutated_build);
            if !legality_errors.is_empty() {
                *funnel
                    .rejection_reasons
                    .entry("illegal_for_character".to_string())
                    .or_insert(0) += 1;
                continue;
            }
            funnel.legal_candidates += 1;

            let mut candidate_req = request.clone();
            candidate_req.build = mutated_build;
            candidate_req.owned = None;
            candidate_req.roll_mode = RollMode::Imported;

            let after = self.inspect_build(&candidate_req)?;
            let preview =
                build_change_preview(&baseline, &after, request.survival.difficulty, Vec::new());

            let improves_dps = preview.practical_dps_delta > 1e-3;
            let improves_survival = preview.survival_delta > 1e-3;
            let fixes_resist_gap = preview.fixes_resist_gap;
            if improves_dps || improves_survival || fixes_resist_gap {
                funnel.positive_upgrades += 1;
            } else {
                *funnel
                    .rejection_reasons
                    .entry("not_an_upgrade".to_string())
                    .or_insert(0) += 1;
            }

            candidates.push(SlotUpgradeCandidate {
                slot: slot.name().to_string(),
                instance_id: row.instance_id.clone(),
                source_kind: row.source.fingerprint_key().to_string(),
                base_record: row.base_record.clone(),
                display_name: item.name.clone(),
                item_seed: row.item_seed,
                improves_dps,
                improves_survival,
                fixes_resist_gap,
                preview,
            });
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
                .then_with(|| {
                    b.preview
                        .survival_delta
                        .total_cmp(&a.preview.survival_delta)
                })
                .then_with(|| a.instance_id.cmp(&b.instance_id))
        });
        if limit > 0 && candidates.len() > limit {
            candidates.truncate(limit);
        }

        Ok(SlotUpgradeScan {
            slot: slot.name().to_string(),
            baseline_dps: baseline.metrics.practical_dps,
            baseline_survival: baseline.metrics.selected_encounter_survival,
            funnel,
            candidates,
        })
    }

    fn validate_build_errors(&self, build: &Build) -> Vec<String> {
        let rules = DevotionRules::new(
            &self.model.devotions.constellations,
            &self.model.devotions.affinity,
            &self.model.devotions.names,
        );
        let validator = BuildValidator::new(&self.model.trees, &self.model.items, rules);
        validator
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
    ) -> Result<Option<CalcsBreakdown>> {
        let Some(main_skill) = build.main_skill.as_deref() else {
            return Ok(None);
        };
        let mut runtime = gd_session::EvaluationRuntime::from_model(
            &self.model.trees,
            &self.model.items,
            &self.model.devotions,
            &self.model.vocab,
            self.model.data_fingerprint(),
            request.roll_mode,
            build,
        )
        .map_err(anyhow::Error::msg)?;
        runtime.set_proc_credit_enabled(!request.no_proc_credit);
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let Ok(dmg_ledger) = ledger::build_ledger_cached(
            runtime.evaluator(),
            build,
            main_skill,
            &request.context.target,
            &[],
            true,
            &cfg,
        ) else {
            return Ok(None);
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
        let lines = dmg_ledger
            .lines
            .into_iter()
            .map(|line| CalcsLine {
                stage: line.stage.to_string(),
                damage_type: (line.dmg_type as usize)
                    .lt(&N_TYPES)
                    .then(|| damage::field_name(line.dmg_type).to_string()),
                key: line.key,
                source: line.source,
                value: line.value,
            })
            .collect();

        Ok(Some(CalcsBreakdown {
            main_skill: main_skill.to_string(),
            dps: dmg_ledger.dps,
            crit_mult: dmg_ledger.crit_mult,
            rate: dmg_ledger.rate,
            hit_by_type,
            final_by_type,
            lines,
        }))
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
    let dps_delta_pct = if dps_before.abs() > 1e-4 {
        (dps_delta / dps_before) * 100.0
    } else {
        0.0
    };
    let surv_before = before.metrics.selected_encounter_survival;
    let surv_after = after.metrics.selected_encounter_survival;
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

    #[test]
    fn diagnose_build_reports_resistance_gaps_headroom_and_calcs() {
        let (app, request) = workbench_fixture();
        let diag = app.diagnose_build(&request, 25.0).unwrap();
        assert!(diag.practical_dps > 0.0);
        assert_eq!(diag.resistance_gaps.len(), CONSTRAINT_RESISTS.len());
        assert!(diag.resistance_gaps[0].cap_deficit > 0.0);
        assert!(diag.point_headroom.skills_remaining > 0);
        let calcs = diag.calcs.expect("calcs ledger present");
        assert!(calcs.dps > 0.0);
        assert!(!calcs.lines.is_empty());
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
