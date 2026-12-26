//! Decision view over accepted application recommendations.

use super::*;
use gd_app::product::{PhysicalAvailability, RecommendationSummary};

impl Gui {
    pub(super) fn draw_decision_summary(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        if result.completed().is_none() {
            ui.heading("Search canceled");
            ui.label("The baseline is retained. Partial recommendations cannot be saved. Review the search settings and try again.");
            return;
        }
        if result.alternatives().is_empty() {
            ui.heading("No accepted improvement in this run");
            ui.label("The bounded search did not retain a better option under these limits. This does not establish that your build is optimal.");
            ui.small("Review allowed changes, item sources and the encounter, or increase search effort.");
            let constraint = &result.baseline.constraint;
            if !constraint.feasible {
                ui.colored_label(
                    egui::Color32::from_rgb(230, 177, 93),
                    format!(
                        "Your baseline misses {} selected requirements for {:?}.",
                        constraint.violation_count, result.product_assumptions.difficulty
                    ),
                );
                ui.label("Search only returns builds that meet these requirements. Allowed changes may be too narrow to repair the deficits.");
                let mut needs = Vec::new();
                let resistance_gaps = constraint
                    .resistance_deficits
                    .iter()
                    .filter(|gap| **gap > 0.0)
                    .count();
                if resistance_gaps > 0 {
                    needs.push(format!(
                        "resistance requirements in {resistance_gaps} damage types"
                    ));
                }
                for (gap, label) in [
                    (constraint.life_deficit, "life"),
                    (constraint.da_deficit, "defensive ability"),
                    (constraint.armor_deficit, "armor"),
                    (constraint.absorption_deficit, "armor absorption"),
                    (constraint.energy_deficit, "energy sustain"),
                    (constraint.burst_deficit, "burst energy"),
                    (constraint.recovery_deficit, "energy recovery"),
                    (constraint.reserved_deficit, "reserved energy"),
                    (constraint.rotation_buttons_deficit, "action limits"),
                    (constraint.survival_floor_deficit, "survival floor"),
                ] {
                    if gap > 0.0 {
                        needs.push(label.to_string());
                    }
                }
                if !needs.is_empty() {
                    ui.label(format!("Needs attention: {}.", needs.join(", ")));
                }
            }

            let (confidence, reason) = self.confidence_player_summary(&result.baseline.confidence);
            ui.strong(confidence);
            ui.label(reason);
            return;
        }

        let Some(alternative) = self
            .selected
            .and_then(|index| result.alternatives().get(index))
        else {
            ui.label("Choose a recommendation above to see its benefit, required changes and confidence.");
            return;
        };
        let summary = RecommendationSummary::from_alternative(
            alternative,
            &result.baseline,
            &result.product_assumptions,
        );
        let baseline = &result.baseline.metrics;
        let candidate = &alternative.inspection.metrics;
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Is this change worth making?");
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.strong("Practical damage");
                    ui.label(egui::RichText::new(format!("{:.0} -> {:.0} DPS", baseline.practical_dps, candidate.practical_dps)).size(21.0));
                    if baseline.practical_dps > 0.0 {
                        ui.label(format!("{:+.1}% versus your baseline", (candidate.practical_dps / baseline.practical_dps - 1.0) * 100.0));
                    }
                });
                ui.add_space(30.0);
                ui.vertical(|ui| {
                    ui.strong(format!("{} survival", pretty_scenario(&summary.assumptions.encounter)));
                    ui.label(egui::RichText::new(format!("{} -> {}", format_survival_seconds(baseline.selected_encounter_survival), format_survival_seconds(candidate.selected_encounter_survival))).size(21.0));
                });
            });
            ui.separator();
            let (confidence, reason) = self.confidence_player_summary(&alternative.inspection.confidence);
            ui.strong(confidence);
            ui.label(reason);
            ui.small(format!("Baseline-relative confidence: {}. Benefit compares the complete builds; it is not attributed to individual edits.", summary.confidence.relative));
            ui.add_space(6.0);
            ui.strong("What you need to change");
            let changes = &summary.changes;
            let changed = [
                ("Equipment", &changes.gear_base),
                ("Affixes and Ascended bonuses", &changes.gear_affixes),
                ("Components", &changes.components),
                ("Augments", &changes.augments),
                ("Skills and masteries", &changes.skills),
                ("Devotions", &changes.devotions),
                ("Attributes", &changes.attributes),
            ];
            for (label, entries) in changed {
                if !entries.is_empty() {
                    egui::CollapsingHeader::new(format!("{label} · {} changes", entries.len()))
                        .default_open(entries.len() <= 3).show(ui, |ui| {
                        for change in entries {
                            let name = change.path.split_once('.').map_or(change.path.as_str(), |(_, path)| path);
                            let name = self.localized_effect_name(name).unwrap_or_else(|| name.to_string());
                            let value = |text: &str| self.app.as_ref().map(|app| item_value_name(app.model(), text)).unwrap_or_else(|| text.into());
                            ui.label(format!("{name}: {} -> {}", value(&change.current), value(&change.candidate)));
                        }
                    });
                }
            }
            if changes.rotation.changed { ui.label("Execution setup changes. Review the rotation details below."); }
            ui.add_space(6.0);
            ui.strong("Item availability");
            if summary.physical.is_empty() { ui.label("No equipped physical item replacements are required by this recommendation."); }
            for physical in &summary.physical {
                let name = self.app.as_ref().map(|app| item_name(app.model(), &physical.base_record)).unwrap_or_else(|| physical.base_record.clone());
                let availability = match &physical.availability {
                    PhysicalAvailability::ExactOwned(_) => "verified owned copy",
                    PhysicalAvailability::Unknown => "ownership and acquisition not verified",
                };
                ui.label(format!("{}: {name} · {availability}", pretty_slot(physical.slot.name())));
            }
            ui.small("Currency and acquisition prices are not estimated.");
        });
    }
}
