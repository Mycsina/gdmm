use super::*;
use gd_app::product::{ProductAlternative, ProductInspection};
use gd_evaluator::quality::Difficulty;
use gd_model::charsheet::{CONSTRAINT_RESISTS, Sheet};
use gd_model::inventory::InventorySource;
use gd_search::delta::StructuralChange;

impl Gui {
    pub(super) fn draw_upgrade_options(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let current = &result.baseline;
        let difficulty = result.product_assumptions.difficulty;
        let current_gaps = resist_gaps(difficulty, &current.result.sheet);

        // Deduplicate by identity hash and merge role labels when one build wins multiple roles.
        let mut options: Vec<(Vec<&'static str>, &ProductAlternative)> = Vec::new();

        for (key, title) in [
            ("balanced", "Balanced"),
            ("damage", "Best Damage"),
            ("survival", "Best Defense"),
        ] {
            if let Some((_, option)) = result
                .named_recommendations()
                .iter()
                .find(|(name, _)| name == key)
            {
                if let Some((labels, _)) = options
                    .iter_mut()
                    .find(|(_, existing)| existing.identity_hash == option.identity_hash)
                {
                    if !labels.contains(&title) {
                        labels.push(title);
                    }
                } else {
                    options.push((vec![title], option));
                }
            }
        }
        if let Some(option) = result
            .alternatives()
            .iter()
            .min_by_key(|option| actual_change_count(&current.build, option))
        {
            if let Some((labels, _)) = options
                .iter_mut()
                .find(|(_, existing)| existing.identity_hash == option.identity_hash)
            {
                if !labels.contains(&"Fewest Changes") {
                    labels.push("Fewest Changes");
                }
            } else {
                options.push((vec!["Fewest Changes"], option));
            }
        }
        if let Some(selected) = self
            .selected
            .and_then(|index| result.alternatives().get(index))
            && !options
                .iter()
                .any(|(_, option)| option.identity_hash == selected.identity_hash)
        {
            options.push((vec!["Selected Option"], selected));
        }

        let mut clicked = None;
        let columns = options.len().clamp(1, 4);
        ui.columns(columns, |cols| {
            for (col, (labels, option)) in cols.iter_mut().zip(options.iter()) {
                let active = self
                    .selected
                    .and_then(|index| result.alternatives().get(index))
                    .is_some_and(|selected| selected.identity_hash == option.identity_hash);
                col.push_id(("upgrade_card", option.identity_hash), |ui| {
                    let frame = workspace::card_frame()
                        .rounding(10.0)
                        .fill(if active {
                            workspace::SELECTED
                        } else {
                            workspace::SURFACE
                        })
                        .stroke(egui::Stroke::new(
                            if active { 1.5 } else { 1.0 },
                            if active {
                                workspace::ACCENT
                            } else {
                                workspace::BORDER
                            },
                        ));
                    let response = frame
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(78.0);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.label(egui::RichText::new(labels.join(" · ")).strong().color(
                                if active {
                                    workspace::ACCENT
                                } else {
                                    workspace::TEXT
                                },
                            ));
                            let next = &option.inspection;
                            let damage = next.metrics.practical_dps - current.metrics.practical_dps;
                            let dps_text = if current.metrics.practical_dps > 1e-4 {
                                format!(
                                    "{:+.1}% DPS",
                                    100.0 * damage / current.metrics.practical_dps
                                )
                            } else {
                                format!("{damage:+.0} DPS")
                            };
                            let ehp_delta =
                                next.metrics.ehp_reference - current.metrics.ehp_reference;
                            let ehp_text = if current.metrics.ehp_reference > 1.0 {
                                format!(
                                    "{:+.1}% EHP",
                                    100.0 * ehp_delta / current.metrics.ehp_reference
                                )
                            } else {
                                format!("{ehp_delta:+.0} EHP")
                            };
                            let fixed = current_gaps
                                .iter()
                                .zip(resist_gaps(difficulty, &next.result.sheet))
                                .filter(|(before, after)| **before && !after)
                                .count();
                            let changes = actual_change_count(&current.build, option);
                            ui.horizontal_wrapped(|ui| {
                                compare_badge(ui, dps_text, palette::delta_color(damage));
                                compare_badge(ui, ehp_text, palette::delta_color(ehp_delta));
                                if fixed > 0 {
                                    compare_badge(
                                        ui,
                                        format!(
                                            "Caps {fixed} resist{}",
                                            if fixed == 1 { "" } else { "s" }
                                        ),
                                        palette::POSITIVE,
                                    );
                                }
                            });
                            ui.label(
                                egui::RichText::new(format!(
                                    "{changes} change{}",
                                    if changes == 1 { "" } else { "s" }
                                ))
                                .small()
                                .color(workspace::MUTED),
                            );
                        })
                        .response;
                    if ui
                        .interact(response.rect, ui.id().with("choose"), egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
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
                "Select an upgrade above to see what changes."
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
        ui.small(egui::RichText::new(format!("{confidence} · {reason}")).color(workspace::MUTED));

        ui.add_space(8.0);
        let mut apply = false;
        let mut export = false;
        ui.horizontal_wrapped(|ui| {
            apply = ui
                .add_enabled(
                    can_use_upgrade && self.pending_improvement.is_none(),
                    workspace::primary_button("Apply Upgrade to Build"),
                )
                .on_disabled_hover_text(
                    "Wait for the current search or source check to finish, or run a new search if your build changed.",
                )
                .clicked();
            export = ui
                .add_enabled(
                    can_use_upgrade,
                    egui::Button::new("Export Build…").min_size(egui::vec2(0.0, 32.0)),
                )
                .clicked();
        });
        if apply {
            self.request_freshness_check(FreshnessAction::Save(SaveAction::ApplyUpgrade(identity)));
            return true;
        }
        if export {
            self.request_freshness_check(FreshnessAction::Save(SaveAction::SelectedBuild));
        }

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
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("What Changes");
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
                ui.add_space(4.0);
                ui.strong("Equipment");
                egui::Grid::new("upgrade_equipment")
                    .striped(true)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.small(egui::RichText::new("Slot").strong().color(workspace::MUTED));
                        ui.small(
                            egui::RichText::new("Current")
                                .strong()
                                .color(workspace::MUTED),
                        );
                        ui.small("");
                        ui.small(
                            egui::RichText::new("Proposed")
                                .strong()
                                .color(workspace::MUTED),
                        );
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
                            let same_records = equipment.iter().all(|&layer| {
                                build_layer_path(current, slot, layer)
                                    == build_layer_path(candidate, slot, layer)
                            });
                            ui.strong(palette::slot_label(slot));
                            ui.push_id((slot, "current"), |ui| {
                                self.draw_gear_change_side(ui, &model, current, slot, false, false);
                            });
                            ui.label(egui::RichText::new("->").strong().color(workspace::ACCENT));
                            ui.push_id((slot, "upgrade"), |ui| {
                                self.draw_gear_change_side(
                                    ui,
                                    &model,
                                    candidate,
                                    slot,
                                    from_stash,
                                    same_records,
                                );
                            });
                            ui.end_row();
                            for (layer, title) in [
                                (ItemLayer::Ascended, "Ascended bonus"),
                                (ItemLayer::RelicBonus, "Completion bonus"),
                            ] {
                                let before = build_layer_path(current, slot, layer);
                                let after = build_layer_path(candidate, slot, layer);
                                if before != after {
                                    ui.small(format!("{} · {title}", palette::slot_label(slot)));
                                    ui.label(before.map_or_else(
                                        || "—".into(),
                                        |path| format_bonus_label(&model, path),
                                    ));
                                    ui.label("->");
                                    ui.label(after.map_or_else(
                                        || "—".into(),
                                        |path| format_bonus_label(&model, path),
                                    ));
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
                            format!("{} · {label}", palette::slot_label(slot)),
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
                            "mastery[0]" => "First mastery bar".into(),
                            "mastery[1]" => "Second mastery bar".into(),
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
                ui.add_space(4.0);
                ui.small("Active skill rotation adjusts with this upgrade.");
            }
        });
    }

    fn compare_effect_name(&self, path: &str) -> String {
        if is_empty_item(path) {
            "—".into()
        } else {
            self.localized_effect_name(path)
                .map(|name| strip_game_markup(&name))
                .filter(|name| !name.is_empty() && !name.to_ascii_lowercase().contains(".dbr"))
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
        same_records: bool,
    ) {
        let Some(path) = build_layer_path(build, slot, ItemLayer::Base) else {
            ui.label(egui::RichText::new("Empty").color(workspace::MUTED));
            return;
        };
        let affix_paths = [
            build_layer_path(build, slot, ItemLayer::Prefix),
            build_layer_path(build, slot, ItemLayer::Suffix),
        ];
        let name = full_item_name(model, path, affix_paths[0], affix_paths[1]);
        ui.horizontal(|ui| {
            let color = if let Some(item) = slot_base_item(model, build, slot) {
                self.draw_item_icon(ui, model, item, 32.0);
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
                ui.set_max_width(250.0);
                ui.add(egui::Label::new(egui::RichText::new(name).strong().color(color)).wrap());
                ui.horizontal_wrapped(|ui| {
                    if from_stash {
                        compare_badge(ui, "From Stash", palette::POSITIVE);
                    }
                    if same_records {
                        compare_badge(ui, "Different roll", workspace::ACCENT);
                    }
                });
            });
        });
    }
}

fn actual_change_count(current: &Build, option: &ProductAlternative) -> usize {
    let candidate = &option.inspection.build;
    let gear_slots = SLOTS
        .iter()
        .copied()
        .filter(|&slot| {
            [
                ItemLayer::Base,
                ItemLayer::Prefix,
                ItemLayer::Suffix,
                ItemLayer::Ascended,
                ItemLayer::RelicBonus,
                ItemLayer::Component,
                ItemLayer::Augment,
            ]
            .into_iter()
            .any(|layer| {
                build_layer_path(current, slot, layer) != build_layer_path(candidate, slot, layer)
            }) || current.rolls.get(slot.name()) != candidate.rolls.get(slot.name())
        })
        .count();
    let changes = &option.delta.structural;
    gear_slots + changes.skills.len() + changes.devotions.len() + changes.attributes.len()
}

fn draw_stat_comparison(
    ui: &mut egui::Ui,
    wide: bool,
    difficulty: Difficulty,
    current: &ProductInspection,
    upgrade: &ProductInspection,
) {
    let render_core = |ui: &mut egui::Ui| {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong("Core Stats");
            ui.add_space(4.0);
            let before = &current.result.sheet;
            let after = &upgrade.result.sheet;
            let dps_b = current.metrics.practical_dps;
            let dps_a = upgrade.metrics.practical_dps;
            let dps_d = dps_a - dps_b;
            let dps_delta_str = if dps_b > 1e-4 {
                format!("{dps_d:+.0} ({:+.1}%)", 100.0 * dps_d / dps_b)
            } else {
                format!("{dps_d:+.0}")
            };
            let ehp_b = current.metrics.ehp_reference;
            let ehp_a = upgrade.metrics.ehp_reference;
            let ehp_d = ehp_a - ehp_b;
            let ehp_delta_str = if ehp_b > 1.0 {
                format!("{ehp_d:+.0} ({:+.1}%)", 100.0 * ehp_d / ehp_b)
            } else {
                format!("{ehp_d:+.0}")
            };
            let rows = [
                (
                    "Practical DPS",
                    format!("{dps_b:.0}"),
                    format!("{dps_a:.0}"),
                    dps_delta_str,
                    dps_d,
                ),
                (
                    "Effective Hit Pool",
                    format!("{ehp_b:.0}"),
                    format!("{ehp_a:.0}"),
                    ehp_delta_str,
                    ehp_d,
                ),
                (
                    "Lowest Max Hit",
                    format!("{:.0}", current.metrics.worst_max_hit),
                    format!("{:.0}", upgrade.metrics.worst_max_hit),
                    format!(
                        "{:+.0}",
                        upgrade.metrics.worst_max_hit - current.metrics.worst_max_hit
                    ),
                    upgrade.metrics.worst_max_hit - current.metrics.worst_max_hit,
                ),
                (
                    "Life",
                    format!("{:.0}", before.life),
                    format!("{:.0}", after.life),
                    format!("{:+.0}", after.life - before.life),
                    after.life - before.life,
                ),
                (
                    "Life Recovery / s",
                    format!("{:.0}/s", current.metrics.total_recovery_per_sec),
                    format!("{:.0}/s", upgrade.metrics.total_recovery_per_sec),
                    format!(
                        "{:+.0}/s",
                        upgrade.metrics.total_recovery_per_sec
                            - current.metrics.total_recovery_per_sec
                    ),
                    upgrade.metrics.total_recovery_per_sec - current.metrics.total_recovery_per_sec,
                ),
                (
                    "Offensive Ability (OA)",
                    format!("{:.0}", before.oa),
                    format!("{:.0}", after.oa),
                    format!("{:+.0}", after.oa - before.oa),
                    after.oa - before.oa,
                ),
                (
                    "Defensive Ability (DA)",
                    format!("{:.0}", before.da),
                    format!("{:.0}", after.da),
                    format!("{:+.0}", after.da - before.da),
                    after.da - before.da,
                ),
                (
                    "Armor",
                    format!("{:.0}", before.armor),
                    format!("{:.0}", after.armor),
                    format!("{:+.0}", after.armor - before.armor),
                    after.armor - before.armor,
                ),
                (
                    "Armor Absorption",
                    format!("{:.0}%", before.absorption),
                    format!("{:.0}%", after.absorption),
                    format!("{:+.0}%", after.absorption - before.absorption),
                    after.absorption - before.absorption,
                ),
                (
                    "Energy Regen / s",
                    format!("{:.1}", before.energy_regen),
                    format!("{:.1}", after.energy_regen),
                    format!("{:+.1}", after.energy_regen - before.energy_regen),
                    after.energy_regen - before.energy_regen,
                ),
            ];
            egui::Grid::new("compare_core_stats")
                .num_columns(4)
                .striped(true)
                .spacing([14.0, 5.0])
                .show(ui, |ui| {
                    for h in ["Stat", "Current", "Proposed", "Change"] {
                        ui.small(egui::RichText::new(h).strong().color(workspace::MUTED));
                    }
                    ui.end_row();
                    for (label, before_s, after_s, delta_s, signed) in rows {
                        ui.label(label);
                        ui.label(egui::RichText::new(before_s).color(workspace::MUTED));
                        ui.strong(after_s);
                        ui.colored_label(
                            palette::delta_color(signed),
                            egui::RichText::new(delta_s).strong(),
                        );
                        ui.end_row();
                    }
                });
        });
    };

    let render_resists = |ui: &mut egui::Ui| {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(format!(
                "Resistances · {}",
                palette::difficulty_label(difficulty)
            ));
            ui.add_space(4.0);
            let before_res = difficulty.sheet_resistances(&current.result.sheet);
            let after_res = difficulty.sheet_resistances(&upgrade.result.sheet);
            egui::Grid::new("compare_resistances")
                .num_columns(4)
                .striped(true)
                .spacing([14.0, 5.0])
                .show(ui, |ui| {
                    for h in ["Resistance", "Current", "Proposed", "Change"] {
                        ui.small(egui::RichText::new(h).strong().color(workspace::MUTED));
                    }
                    ui.end_row();
                    for kind in CONSTRAINT_RESISTS {
                        let idx = kind as usize;
                        let name = match gd_model::damage::field_name(kind) {
                            "Life" => "Vitality",
                            "Poison" => "Poison & Acid",
                            other => other,
                        };
                        let color = palette::damage_color(name);
                        let b_disp = before_res.displayed[idx];
                        let a_disp = after_res.displayed[idx];
                        let b_eff = before_res.effective_uncapped[idx];
                        let a_eff = after_res.effective_uncapped[idx];
                        let cap = after_res.caps[idx];
                        let delta_eff = a_eff - b_eff;
                        ui.colored_label(color, name);
                        ui.label(egui::RichText::new(format!("{b_disp:.0}%")).color(
                            if b_disp + 0.5 < cap {
                                palette::NEGATIVE
                            } else {
                                workspace::MUTED
                            },
                        ))
                        .on_hover_text(format!("{b_eff:.1}% total before {cap:.0}% cap"));
                        ui.label(egui::RichText::new(format!("{a_disp:.0}%")).strong().color(
                            if a_disp + 0.5 < cap {
                                palette::NEGATIVE
                            } else {
                                palette::POSITIVE
                            },
                        ))
                        .on_hover_text(format!("{a_eff:.1}% total before {cap:.0}% cap"));
                        let delta_text = if delta_eff.abs() < 0.05 {
                            "—".into()
                        } else {
                            format!("{delta_eff:+.0}%")
                        };
                        ui.colored_label(
                            palette::delta_color(if delta_eff.abs() < 0.05 {
                                0.0
                            } else {
                                delta_eff
                            }),
                            egui::RichText::new(delta_text).strong(),
                        );
                        ui.end_row();
                    }
                });
        });
    };

    if wide {
        ui.columns(2, |cols| {
            render_core(&mut cols[0]);
            render_resists(&mut cols[1]);
        });
    } else {
        render_core(ui);
        ui.add_space(6.0);
        render_resists(ui);
    }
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
        .fill(color.gamma_multiply(0.14))
        .rounding(5.0)
        .inner_margin(egui::Margin::symmetric(6.0, 3.0))
        .show(ui, |ui| {
            ui.label(label.into().small().strong().color(color));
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
    ui.add_space(10.0);
    ui.strong(title);
    egui::Grid::new(("upgrade_changes", title))
        .striped(true)
        .spacing([12.0, 5.0])
        .show(ui, |ui| {
            for row in rows {
                ui.label(row.label);
                ui.label(egui::RichText::new(row.before).color(workspace::MUTED));
                ui.label("->");
                ui.strong(row.after);
                if let Some(delta) = row.delta {
                    ui.colored_label(palette::delta_color(delta as f32), format!("{delta:+}"));
                }
                ui.end_row();
            }
        });
}
