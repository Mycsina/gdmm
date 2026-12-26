use super::*;
use gd_app::product::{ProductAlternative, ProductInspection};
use gd_evaluator::quality::Difficulty;
use gd_model::charsheet::{CONSTRAINT_RESISTS, Sheet};
use gd_model::inventory::InventorySource;
use gd_search::delta::StructuralChange;

impl Gui {
    pub(super) fn draw_upgrade_options(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let mut options = Vec::new();
        for (key, title) in [
            ("balanced", "Balanced"),
            ("damage", "Highest Damage"),
            ("survival", "Toughest"),
        ] {
            if let Some((_, option)) = result
                .named_recommendations()
                .iter()
                .find(|(name, _)| name == key)
            {
                options.push((title, option));
            }
        }
        if let Some(option) = result.alternatives().iter().min_by_key(|option| {
            let changes = &option.delta.structural;
            changes.gear_base.len()
                + changes.gear_affixes.len()
                + changes.components.len()
                + changes.augments.len()
                + changes.skills.len()
                + changes.devotions.len()
                + changes.attributes.len()
        }) && !options
            .iter()
            .any(|(_, existing)| existing.identity_hash == option.identity_hash)
        {
            options.push(("Minimal Changes", option));
        }
        if let Some(selected) = self
            .selected
            .and_then(|index| result.alternatives().get(index))
            && !options
                .iter()
                .any(|(_, option)| option.identity_hash == selected.identity_hash)
        {
            options.push(("Chart Selection", selected));
        }
        let current = &result.baseline;
        let difficulty = result.product_assumptions.difficulty;
        let current_gaps = resist_gaps(difficulty, &current.result.sheet);
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            for (title, option) in options {
                let active = self
                    .selected
                    .and_then(|index| result.alternatives().get(index))
                    .is_some_and(|selected| selected.identity_hash == option.identity_hash);
                ui.push_id(option.identity_hash, |ui| {
                    let frame = workspace::card_frame().rounding(10.0).fill(if active {
                        workspace::SELECTED
                    } else {
                        workspace::SURFACE
                    });
                    let response = frame
                        .show(ui, |ui| {
                            ui.strong(title);
                            ui.horizontal(|ui| {
                                let next = &option.inspection;
                                let damage =
                                    next.metrics.practical_dps - current.metrics.practical_dps;
                                let dps = if current.metrics.practical_dps > 0.0 {
                                    format!(
                                        "{:+.1}% DPS",
                                        100.0 * damage / current.metrics.practical_dps
                                    )
                                } else {
                                    format!("{damage:+.0} DPS")
                                };
                                compare_badge(ui, dps, delta_color(damage));
                                let fixed = current_gaps
                                    .iter()
                                    .zip(resist_gaps(difficulty, &next.result.sheet))
                                    .filter(|(before, after)| **before && !after)
                                    .count();
                                let life = next.result.sheet.life - current.result.sheet.life;
                                if fixed > 0 {
                                    compare_badge(
                                        ui,
                                        format!("Fixes {fixed} resists"),
                                        delta_color(1.0),
                                    );
                                } else {
                                    compare_badge(
                                        ui,
                                        format!("{life:+.0} Life"),
                                        delta_color(life),
                                    );
                                }
                            });
                        })
                        .response;
                    if ui
                        .interact(response.rect, ui.id().with("choose"), egui::Sense::click())
                        .clicked()
                    {
                        clicked = Some(option.identity_hash);
                    }
                });
            }
        });
        if let Some(identity) = clicked {
            self.select_identity(identity);
        }
    }

    pub(super) fn draw_inspection(
        &mut self,
        ui: &mut egui::Ui,
        wide: bool,
        can_use_upgrade: bool,
    ) -> bool {
        let Some(result) = &self.result else {
            return false;
        };
        if result.completed().is_none() {
            ui.label("Search canceled. Run another search to find upgrades.");
            return false;
        }
        let Some(alternative) = self
            .selected
            .and_then(|index| result.alternatives().get(index))
        else {
            ui.label(if result.alternatives().is_empty() {
                "This search found no upgrades within your selected limits."
            } else {
                "Select an upgrade to see what changes."
            });
            if result.alternatives().is_empty() && ui.button("Review search settings").clicked() {
                self.navigate_to(Page::Search);
            }
            return false;
        };
        let difficulty = result.product_assumptions.difficulty;
        let identity = alternative.identity_hash;
        draw_stat_comparison(
            ui,
            wide,
            difficulty,
            &result.baseline,
            &alternative.inspection,
        );
        let (confidence, reason) =
            self.confidence_player_summary(&alternative.inspection.confidence);
        ui.small(format!("{confidence} · {reason}"));

        ui.add_space(8.0);
        let mut apply = false;
        let mut export = false;
        ui.horizontal_wrapped(|ui| {
            apply = ui.add_enabled(
                can_use_upgrade && self.pending_improvement.is_none(),
                workspace::primary_button("Apply Upgrade to Build"),
            ).on_disabled_hover_text("Wait for the current search or source check to finish, or run a new search if your inputs changed.").clicked();
            export = ui.add_enabled(can_use_upgrade, egui::Button::new("Export Build…")).clicked();
        });
        if apply {
            self.request_freshness_check(FreshnessAction::Save(SaveAction::ApplyUpgrade(identity)));
            return true;
        }
        if export {
            self.request_freshness_check(FreshnessAction::Save(SaveAction::SelectedBuild));
        }

        // Copy only the comparison data needed by rendering, which also updates the icon cache.
        if let Some(result) = &self.result
            && let Some(alternative) = self
                .selected
                .and_then(|index| result.alternatives().get(index))
        {
            let current = result.baseline.build.clone();
            let alternative = alternative.clone();
            self.draw_upgrade_changes(ui, &current, &alternative);
        }
        false
    }

    fn draw_upgrade_changes(
        &mut self,
        ui: &mut egui::Ui,
        current: &Build,
        upgrade: &ProductAlternative,
    ) {
        let Some(model) = self.app.as_ref().map(|app| app.model_handle()) else {
            return;
        };
        ui.add_space(10.0);
        ui.heading("Changes");
        let candidate = &upgrade.inspection.build;
        let equipment = [
            ItemLayer::Base,
            ItemLayer::Prefix,
            ItemLayer::Suffix,
            ItemLayer::Ascended,
            ItemLayer::RelicBonus,
        ];
        let changed_slots = SLOTS
            .iter()
            .copied()
            .filter(|&slot| {
                equipment.iter().any(|&layer| {
                    build_layer_path(current, slot, layer)
                        != build_layer_path(candidate, slot, layer)
                }) || current.rolls.get(slot.name()) != candidate.rolls.get(slot.name())
            })
            .collect::<Vec<_>>();
        if !changed_slots.is_empty() {
            ui.strong("Equipment");
            egui::Grid::new("upgrade_equipment")
                .striped(true)
                .spacing([12.0, 7.0])
                .show(ui, |ui| {
                    ui.small("Slot");
                    ui.small("Current");
                    ui.small("");
                    ui.small("Upgrade");
                    ui.end_row();
                    for slot in changed_slots {
                        let from_stash = upgrade
                            .inspection
                            .provenance
                            .owned_items
                            .get(slot.name())
                            .is_some_and(|item| {
                                matches!(
                                    item.source,
                                    InventorySource::Vault { .. }
                                        | InventorySource::SaveStash { .. }
                                        | InventorySource::SharedTransfer { .. }
                                )
                            });
                        ui.strong(slot.name());
                        ui.push_id((slot, "current"), |ui| {
                            self.draw_gear_change_side(ui, &model, current, slot, false);
                        });
                        ui.label("->");
                        ui.push_id((slot, "upgrade"), |ui| {
                            self.draw_gear_change_side(ui, &model, candidate, slot, from_stash);
                        });
                        ui.end_row();
                        for (layer, title) in [
                            (ItemLayer::Ascended, "Ascended bonus"),
                            (ItemLayer::RelicBonus, "Completion bonus"),
                        ] {
                            let before = build_layer_path(current, slot, layer);
                            let after = build_layer_path(candidate, slot, layer);
                            if before != after {
                                ui.small(title);
                                ui.label(
                                    before
                                        .map_or_else(|| "—".into(), |path| item_name(&model, path)),
                                );
                                ui.label("->");
                                ui.label(
                                    after
                                        .map_or_else(|| "—".into(), |path| item_name(&model, path)),
                                );
                                ui.end_row();
                            }
                        }
                    }
                });
        }
        let addons = SLOTS
            .iter()
            .copied()
            .flat_map(|slot| {
                [
                    (ItemLayer::Component, "Component"),
                    (ItemLayer::Augment, "Augment"),
                ]
                .into_iter()
                .filter_map(move |(layer, label)| {
                    let before = build_layer_path(current, slot, layer);
                    let after = build_layer_path(candidate, slot, layer);
                    (before != after).then_some((
                        format!("{} · {label}", slot.name()),
                        before,
                        after,
                    ))
                })
            })
            .map(|(label, before, after)| {
                let name = |path: Option<&str>| {
                    path.map_or_else(|| "—".into(), |path| item_name(&model, path))
                };
                ChangeRow {
                    label,
                    before: name(before),
                    after: name(after),
                    delta: None,
                }
            })
            .collect();
        draw_change_table(ui, "Components & Augments", addons);

        let changes = &upgrade.delta.structural;
        let skills = changes
            .skills
            .iter()
            .map(|change| {
                let (label, record) = change
                    .path
                    .split_once('.')
                    .map_or((change.path.as_str(), None), |(_, path)| {
                        ("Skill", Some(path))
                    });
                let name = record.map_or_else(
                    || match label {
                        "mastery[0]" => "First mastery".into(),
                        "mastery[1]" => "Second mastery".into(),
                        "main_skill" => "Main attack".into(),
                        _ => readable_identifier(label),
                    },
                    |path| self.compare_effect_name(path),
                );
                if label == "main_skill" {
                    ChangeRow {
                        label: name,
                        before: self.compare_effect_name(&change.current),
                        after: self.compare_effect_name(&change.candidate),
                        delta: None,
                    }
                } else {
                    ChangeRow::from_change(name, change)
                }
            })
            .collect();
        draw_change_table(ui, "Skills", skills);
        let devotions = changes
            .devotions
            .iter()
            .map(|change| {
                if let Some((kind, path)) = change.path.split_once('.') {
                    let label = if kind == "star" {
                        devotion_star_name(&model.store, path)
                    } else {
                        self.compare_effect_name(path)
                    };
                    let allocation = |value: &str| {
                        if value == "present" || value == "true" || value == path {
                            "Allocated"
                        } else {
                            "—"
                        }
                    };
                    ChangeRow {
                        label,
                        before: allocation(&change.current).into(),
                        after: allocation(&change.candidate).into(),
                        delta: None,
                    }
                } else {
                    ChangeRow::from_change("Devotion points".into(), change)
                }
            })
            .collect();
        draw_change_table(ui, "Devotions", devotions);
        draw_change_table(
            ui,
            "Attributes",
            changes
                .attributes
                .iter()
                .map(|change| ChangeRow::from_change(readable_identifier(&change.path), change))
                .collect(),
        );
        if changes.rotation.changed {
            ui.small("Your combat setup changes with this upgrade.");
        }
    }

    fn compare_effect_name(&self, path: &str) -> String {
        if is_empty_item(path) {
            "—".into()
        } else {
            self.localized_effect_name(path)
                .map(|name| strip_game_markup(&name))
                .filter(|name| !name.is_empty() && !name.contains(".dbr"))
                .unwrap_or_else(|| readable_identifier(path))
        }
    }

    fn draw_gear_change_side(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        build: &Build,
        slot: Slot,
        from_stash: bool,
    ) {
        let Some(path) = build_layer_path(build, slot, ItemLayer::Base) else {
            ui.label("Empty");
            return;
        };
        let affix_paths = [
            build_layer_path(build, slot, ItemLayer::Prefix),
            build_layer_path(build, slot, ItemLayer::Suffix),
        ];
        let name = full_item_name(model, path, affix_paths[0], affix_paths[1]);
        ui.horizontal(|ui| {
            let color = if let Some(item) = slot_base_item(model, build, slot) {
                self.draw_item_icon(ui, model, item, 28.0);
                vault_panel::item_rarity_color(
                    item,
                    affix_paths.into_iter().flatten().filter_map(|path| {
                        item_for_path(model, path).map(|item| item.classification)
                    }),
                )
            } else {
                workspace::TEXT
            };
            ui.vertical(|ui| {
                ui.set_max_width(235.0);
                ui.add(egui::Label::new(egui::RichText::new(name).color(color)).wrap());
                if from_stash {
                    compare_badge(ui, "In your Stash", delta_color(1.0));
                }
            });
        });
    }
}

fn draw_stat_comparison(
    ui: &mut egui::Ui,
    wide: bool,
    difficulty: Difficulty,
    current: &ProductInspection,
    upgrade: &ProductInspection,
) {
    ui.small("Current -> Selected upgrade");
    let before = &current.result.sheet;
    let after = &upgrade.result.sheet;
    let damage_before = current.metrics.practical_dps;
    let damage_after = upgrade.metrics.practical_dps;
    let damage_delta = damage_after - damage_before;
    let before_gaps = resist_gaps(difficulty, before)
        .into_iter()
        .filter(|gap| *gap)
        .count();
    let after_gaps = resist_gaps(difficulty, after)
        .into_iter()
        .filter(|gap| *gap)
        .count();
    let gap_delta = before_gaps as f32 - after_gaps as f32;
    let rows = [
        (
            "Damage (DPS)",
            vec![(
                String::new(),
                format!("{damage_before:.0} -> {damage_after:.0}"),
                if damage_before > 0.0 {
                    format!("{:+.1}%", 100.0 * damage_delta / damage_before)
                } else {
                    format!("{damage_delta:+.0}")
                },
                damage_delta,
            )],
        ),
        (
            "Life & Armor",
            vec![
                stat_line("Life", before.life, after.life),
                stat_line("Armor", before.armor, after.armor),
            ],
        ),
        (
            "OA / DA",
            vec![
                stat_line("OA", before.oa, after.oa),
                stat_line("DA", before.da, after.da),
            ],
        ),
        (
            "Resistances",
            vec![(
                "Below cap".into(),
                format!("{before_gaps} -> {after_gaps}"),
                format!("{gap_delta:+.0} capped"),
                gap_delta,
            )],
        ),
        (
            "Energy",
            vec![
                stat_line(
                    "Available",
                    current.constraint.energy.available_energy,
                    upgrade.constraint.energy.available_energy,
                ),
                stat_line("Regen / s", before.energy_regen, after.energy_regen),
            ],
        ),
    ];
    let columns = if wide { 5 } else { 3 };
    for row in rows.chunks(columns) {
        ui.columns(columns, |cols| {
            for (ui, (title, lines)) in cols.iter_mut().zip(row) {
                workspace::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(102.0);
                    ui.strong(*title);
                    for (label, value, delta, signed) in lines {
                        ui.horizontal_wrapped(|ui| {
                            if !label.is_empty() {
                                ui.small(label);
                            }
                            ui.strong(value);
                            ui.colored_label(
                                delta_color(*signed),
                                egui::RichText::new(delta).small(),
                            );
                        });
                    }
                });
            }
        });
        ui.add_space(4.0);
    }
}

fn stat_line(label: &str, before: f32, after: f32) -> (String, String, String, f32) {
    let delta = after - before;
    (
        label.into(),
        format!("{before:.0} -> {after:.0}"),
        format!("{delta:+.0}"),
        delta,
    )
}

fn resist_gaps(difficulty: Difficulty, sheet: &Sheet) -> [bool; CONSTRAINT_RESISTS.len()] {
    let resists = difficulty.sheet_resistances(sheet);
    CONSTRAINT_RESISTS.map(|kind| {
        let index = kind as usize;
        resists.displayed[index] < resists.caps[index]
    })
}

fn compare_badge(ui: &mut egui::Ui, label: impl Into<egui::RichText>, color: egui::Color32) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.13))
        .rounding(5.0)
        .inner_margin(4.0)
        .show(ui, |ui| {
            ui.label(label.into().small().color(color));
        });
}

struct ChangeRow {
    label: String,
    before: String,
    after: String,
    delta: Option<i32>,
}

impl ChangeRow {
    fn from_change(label: String, change: &StructuralChange) -> Self {
        let value = |text: &str| {
            if is_empty_item(text) {
                0
            } else {
                text.parse::<i32>().unwrap_or_default()
            }
        };
        let before = value(&change.current);
        let after = value(&change.candidate);
        Self {
            label,
            before: before.to_string(),
            after: after.to_string(),
            delta: Some(after - before),
        }
    }
}

fn draw_change_table(ui: &mut egui::Ui, title: &str, rows: Vec<ChangeRow>) {
    if rows.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.strong(title);
    egui::Grid::new(("upgrade_changes", title))
        .striped(true)
        .spacing([12.0, 5.0])
        .show(ui, |ui| {
            for row in rows {
                ui.label(row.label);
                ui.label(row.before);
                ui.label("->");
                ui.label(row.after);
                if let Some(delta) = row.delta {
                    ui.colored_label(delta_color(delta as f32), format!("{delta:+}"));
                }
                ui.end_row();
            }
        });
}
