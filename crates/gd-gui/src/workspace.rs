//! Guided character intake and the player-facing improvement journey.

use super::*;

pub(super) const ACCENT: egui::Color32 = egui::Color32::from_rgb(230, 177, 93);

pub(super) struct DetectedCharacter {
    path: PathBuf,
    name: String,
    steam_account: String,
    folder: String,
    level: Option<u32>,
    mastery_count: Option<u8>,
}

#[derive(Default)]
pub(super) enum WorkspaceIntake {
    #[default]
    Idle,
    InspectAfterLoad(PathBuf),
}

pub(super) const SURFACE: egui::Color32 = egui::Color32::from_rgb(23, 30, 40);
pub(super) const SELECTED: egui::Color32 = egui::Color32::from_rgb(61, 47, 31);
pub(super) const BORDER: egui::Color32 = egui::Color32::from_rgb(45, 57, 72);
pub(super) const TEXT: egui::Color32 = egui::Color32::from_rgb(225, 232, 241);
pub(super) const MUTED: egui::Color32 = egui::Color32::from_rgb(151, 165, 184);

pub(super) fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .rounding(10.0)
        .inner_margin(16.0)
}

pub(super) fn primary_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(label.to_string())
            .strong()
            .color(egui::Color32::from_rgb(20, 24, 30)),
    )
    .fill(ACCENT)
    .stroke(egui::Stroke::NONE)
    .min_size(egui::vec2(160.0, 38.0))
}

pub(super) fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 9.0);
    style.spacing.button_padding = egui::vec2(14.0, 9.0);
    style.spacing.window_margin = egui::Margin::same(18.0);
    for (text, size) in [
        (egui::TextStyle::Heading, 23.0),
        (egui::TextStyle::Body, 14.0),
        (egui::TextStyle::Button, 14.0),
        (egui::TextStyle::Small, 12.0),
    ] {
        style
            .text_styles
            .insert(text, egui::FontId::proportional(size));
    }
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = egui::Color32::from_rgb(14, 19, 27);
    style.visuals.window_fill = SURFACE;
    style.visuals.faint_bg_color = SURFACE;
    style.visuals.extreme_bg_color = egui::Color32::from_rgb(11, 16, 23);
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    style.visuals.selection.bg_fill = egui::Color32::from_rgb(100, 72, 33);
    style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widget.rounding = egui::Rounding::same(7.0);
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
        widget.bg_stroke = egui::Stroke::new(1.0, BORDER);
    }
    style.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(34, 44, 58);
    style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(47, 60, 77);
    style.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(100, 72, 33);
    style.visuals.hyperlink_color = ACCENT;
    ctx.set_style(style);
}

fn detected_game_directory() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home).join("Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn");
    path.join("database/database.arz").is_file().then_some(path)
}

pub(super) fn saved_mastery_count(class_info: &str) -> Option<u8> {
    let ids = class_info
        .strip_prefix("tagSkillClassName")
        .unwrap_or(class_info);
    if !ids.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let count = match ids.as_bytes() {
        [] => 0,
        [_, _] => u8::from(ids != "00"),
        [_, _, _, _] => {
            let (first, second) = ids.split_at(2);
            u8::from(first != "00") + u8::from(second != "00" && first != second)
        }
        _ => return None,
    };
    Some(count)
}

fn discover_characters(game_dir: &Path) -> Vec<DetectedCharacter> {
    // The current character source is Steam Cloud, not the unrelated
    // Documents/My Games copy. Inspect/import still validates original bytes.
    let Some(steam) = game_dir
        .ancestors()
        .find(|path| path.join("userdata").is_dir())
    else {
        return Vec::new();
    };
    let mut characters = Vec::new();
    if let Ok(accounts) = std::fs::read_dir(steam.join("userdata")) {
        for account in accounts.flatten() {
            let saves = account.path().join("219990/remote/save/main");
            if let Ok(entries) = std::fs::read_dir(saves) {
                for entry in entries.flatten() {
                    let path = entry.path().join("player.gdc");
                    if path.is_file() {
                        let folder = entry.file_name().to_string_lossy().to_string();
                        let parsed = std::fs::read(&path)
                            .ok()
                            .and_then(|bytes| gd_model::save::parse_save(&bytes).ok());
                        let name = parsed
                            .as_ref()
                            .map(|save| save.name.clone())
                            .unwrap_or_else(|| {
                                folder.strip_prefix('_').unwrap_or(&folder).to_string()
                            });
                        let level = parsed.as_ref().map(|save| save.level);
                        let mastery_count = parsed
                            .as_ref()
                            .and_then(|save| saved_mastery_count(&save.class_info));
                        characters.push(DetectedCharacter {
                            path,
                            name,
                            steam_account: account.file_name().to_string_lossy().to_string(),
                            folder,
                            level,
                            mastery_count,
                        });
                    }
                }
            }
        }
    }
    characters.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.path.cmp(&b.path))
    });
    characters
}

impl Gui {
    pub(super) fn initialize_workspace(&mut self) {
        if self.game_dir.trim().is_empty()
            && let Some(path) = detected_game_directory()
        {
            self.game_dir = path.display().to_string();
        }
        self.detected_characters = discover_characters(Path::new(self.game_dir.trim()));
        if Path::new(self.game_dir.trim())
            .join("database/database.arz")
            .is_file()
        {
            if Path::new(self.save_path.trim()).is_file() {
                self.workspace_intake =
                    WorkspaceIntake::InspectAfterLoad(PathBuf::from(&self.save_path));
            }
            self.load_model();
        }
    }

    pub(super) fn poll_workspace_intake(&mut self) {
        if self.background.is_some() {
            return;
        }
        if let WorkspaceIntake::InspectAfterLoad(path) = std::mem::take(&mut self.workspace_intake)
            && self.app.is_some()
            && self.save_path.trim() == path.to_string_lossy()
        {
            self.inspect_save();
        }
    }

    fn open_character(&mut self, path: PathBuf) {
        let save_path = path.display().to_string();
        if self.import_identity.is_some() && self.save_path.trim() != save_path {
            self.invalidate_context();
        }
        self.save_path = save_path;
        self.settings_dirty = true;
        self.inspection = None;
        self.selected_main_skill = None;
        if self.app.is_some() && self.loaded_game_dir.as_deref() == Some(self.game_dir.trim()) {
            self.inspect_save();
        } else {
            self.workspace_intake = WorkspaceIntake::InspectAfterLoad(path);
            self.load_model();
        }
    }

    pub(super) fn draw_workspace_navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("gdmm")
                    .size(20.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.label(
                egui::RichText::new("GRIM DAWN  /  BUILD WORKBENCH")
                    .size(11.0)
                    .color(MUTED),
            );
            if self.pending_improvement.is_some()
                || self.background.is_some()
                || self.source_check.is_some()
            {
                ui.spinner();
                ui.small(if self.pending_improvement.is_some() {
                    "Searching"
                } else {
                    "Preparing character"
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let compact = ui.ctx().screen_rect().width() < WIDE_BREAKPOINT;
                if ui
                    .small_button(if compact {
                        "Expand window"
                    } else {
                        "Compact window"
                    })
                    .clicked()
                {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::InnerSize(if compact {
                            egui::vec2(1280.0, 820.0)
                        } else {
                            egui::vec2(900.0, 760.0)
                        }));
                }
            });
        });
        let search_reason = self.search_disabled_reason();
        let has_build = self.build.is_some();
        let load_character = "Load a character in 01 Character first.";
        let step_width = ((ui.available_width() - 50.0) / 6.0).clamp(100.0, 195.0);
        ui.horizontal_wrapped(|ui| {
            for (page, label, disabled_reason) in [
                (Page::Character, "01   Character", None),
                (
                    Page::Workbench,
                    "02   Lab & Calcs",
                    (!(has_build || self.workbench_save().is_some())).then_some(load_character),
                ),
                (Page::Vault, "03   Vault", None),
                (
                    Page::Changes,
                    "04   Gear & Changes",
                    (!has_build).then_some(load_character),
                ),
                (
                    Page::Search,
                    "05   Search",
                    search_reason
                        .as_deref()
                        .filter(|_| self.pending_improvement.is_none()),
                ),
                (
                    Page::Compare,
                    "06   Compare",
                    self.result
                        .is_none()
                        .then_some("Run a search in 05 Search to compare builds."),
                ),
            ] {
                let selected = self.page == page;
                let button =
                    egui::Button::new(egui::RichText::new(label).strong().color(if selected {
                        ACCENT
                    } else {
                        TEXT
                    }))
                    .min_size(egui::vec2(step_width, 36.0))
                    .fill(if selected { SELECTED } else { SURFACE })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if selected { ACCENT } else { BORDER },
                    ));
                let response = ui.add_enabled(disabled_reason.is_none(), button);
                let response = if let Some(reason) = disabled_reason {
                    response.on_disabled_hover_text(reason)
                } else {
                    response
                };
                if response.clicked() {
                    self.navigate_to(page);
                }
            }
        });
    }

    pub(super) fn draw_character_workspace(
        &mut self,
        ui: &mut egui::Ui,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        ui.heading("Choose your character");
        ui.label("Pick a saved character to inspect its DPS, resistances, and upgrades, or optimize its gear.");
        let idle = self.pending_improvement.is_none() && self.background.is_none();
        if self.app.is_none() && self.background.is_none() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Choose your Grim Dawn installation to read characters.",
            );
            if ui.button("Choose installation…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.game_dir = path.display().to_string();
                self.settings_dirty = true;
                self.detected_characters = discover_characters(&path);
                self.load_model();
            }
        }
        ui.add_enabled_ui(idle, |ui| {
            card_frame().inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal(|ui| {
                    ui.strong("Your Steam Cloud characters");
                    if ui.small_button("Refresh").clicked() {
                        self.detected_characters = discover_characters(Path::new(self.game_dir.trim()));
                    }
                });
                if self.detected_characters.is_empty() {
                    ui.label("No Steam Cloud characters found at the selected installation. Choose a player.gdc save below.");
                }
                let mut chosen = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 5.0);
                    for character in &self.detected_characters {
                        let selected = Path::new(self.save_path.trim()) == character.path;
                        let mut label = character.name.clone();
                        if let Some(level) = character.level {
                            label.push_str(&format!(" · lvl {level}"));
                        }
                        if self.detected_characters.iter().filter(|other| other.name == character.name && other.level == character.level).count() > 1 {
                            label.push_str(&format!(" · {} · Steam {}", character.folder, character.steam_account));
                        }
                        match character.mastery_count {
                            Some(0) => label.push_str("
No mastery"),
                            Some(1) => label.push_str("
Single mastery"),
                            _ => {}
                        }
                        let button = egui::Button::new(egui::RichText::new(label).strong())
                            .min_size(egui::vec2(175.0, 44.0))
                            .fill(if selected { SELECTED } else { SURFACE })
                            .stroke(egui::Stroke::new(1.0, if selected { ACCENT } else { BORDER }));
                        if ui.add(button).on_hover_text(character.path.display().to_string()).clicked() {
                            chosen = Some(character.path.clone());
                        }
                    }
                });
                if let Some(path) = chosen {
                    self.open_character(path);
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Choose another save…").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Character save", &["gdc"]).pick_file()
                    {
                        self.open_character(path);
                    }
                    if !self.save_path.trim().is_empty() && ui.small_button("Read selected save again").clicked() {
                        self.open_character(PathBuf::from(self.save_path.trim()));
                    }
                    ui.small("Saves are read only.");
                });
            });
            if self.workbench_save().is_some() || self.build.is_some() {
                ui.add_space(4.0);
                self.draw_character_actions(ui);
            }
            ui.collapsing("Game data, file paths and manual builds", |ui| {
                ui.small("Game data is detected when available. Change the installation only when you need a different copy.");
                self.settings_dirty |= Self::path_row(ui, "Grim Dawn installation", &mut self.game_dir, true, "");
                if ui.button("Load this installation").clicked() {
                    self.detected_characters = discover_characters(Path::new(self.game_dir.trim()));
                    self.load_model();
                }
                self.settings_dirty |= Self::path_row(ui, "Character save", &mut self.save_path, false, "gdc");
                if ui.add_enabled(self.app.is_some(), egui::Button::new("Create a hypothetical build")).clicked() { self.start_blank_build(); }
                ui.small("A manual build assumes maximum quest rewards unless it has explicit point limits.");
                if ui.add_enabled(self.settings_dirty, egui::Button::new("Save preferences")).clicked()
                    && let Some(storage) = storage
                { self.settings().store(storage); self.settings_dirty = false; }
            });
        });
        if self.background.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&self.status);
            });
        }
        if self.error.is_some() {
            self.draw_error(ui);
        }
    }

    fn draw_character_actions(&mut self, ui: &mut egui::Ui) {
        let inspected = self.workbench_save();
        let importing = inspected.is_some();
        let Some((name, build)) = inspected
            .map(|save| (save.character_name.as_str(), &save.build))
            .or_else(|| {
                self.build
                    .as_ref()
                    .map(|build| (self.character_name.as_str(), build))
            })
        else {
            return;
        };
        let title = format!("{name} · level {}", build.level);
        let caps = build.resolved_point_budgets();
        let saved_limits = build.point_budgets.is_some();
        let ready = inspected.map_or(self.import_stale_reason.is_none(), |save| {
            save.main_skills.iter().any(|choice| {
                Some(choice.path.as_str()) == self.selected_main_skill.as_deref()
                    && choice.unavailable_reason.is_none()
            })
        });
        let mut destination = None;
        card_frame().inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal_wrapped(|ui| {
                ui.heading(title);
                let reason = if importing {
                    "Choose an available main attack first."
                } else {
                    "Read the updated save before continuing."
                };
                if ui
                    .add_enabled(ready, primary_button("Open in Lab & Calcs"))
                    .on_disabled_hover_text(reason)
                    .clicked()
                {
                    destination = Some(Page::Workbench);
                }
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new("Edit gear & search").min_size(egui::vec2(0.0, 38.0)),
                    )
                    .on_disabled_hover_text(reason)
                    .clicked()
                {
                    destination = Some(Page::Changes);
                }
            });
            ui.small(format!(
                "{} · {} skill · {} attribute · {} devotion points",
                if saved_limits {
                    "Saved limits"
                } else {
                    "Point limits"
                },
                caps.skills,
                caps.attributes,
                caps.devotions,
            ));
            if let Some(reason) = &self.import_stale_reason {
                ui.colored_label(egui::Color32::YELLOW, reason);
            }
            self.draw_main_skill_picker(ui);
        });
        if let Some(page) = destination {
            if importing {
                self.import_character(page);
            } else {
                self.navigate_to(page);
            }
        }
    }

    pub(super) fn draw_item_source_choice(&mut self, ui: &mut egui::Ui) {
        ui.strong("Item source");
        let hypothetical = ui
            .radio_value(
                &mut self.owned_sources,
                false,
                "Any legal item (hypothetical)",
            )
            .changed();
        let owned = ui
            .radio_value(
                &mut self.owned_sources,
                true,
                "Only items I own (exact rolls)",
            )
            .changed();
        if hypothetical || owned {
            self.imported_rolls = self.owned_sources;
            self.settings_dirty = true;
        }
        ui.horizontal_wrapped(|ui| {
            ui.small(self.vault.summary_badge());
            if !self.vault.has_available_items() && ui.small_button("Open 03 Vault").clicked() {
                self.navigate_to(Page::Vault);
            }
        });
    }

    pub(super) fn draw_inventory_source(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.draw_item_source_choice(ui);
            if self.owned_sources {
                ui.small("The character, stash and configured exports must resolve to exact physical copies.");
            }
            ui.collapsing("Additional inventory sources", |ui| {
                self.settings_dirty |= Self::path_row(ui, "Transfer stash", &mut self.transfer_path, false, "gst");
                self.settings_dirty |= Self::path_row(ui, "GD Item Assistant export", &mut self.gdia_path, false, "json");
                self.settings_dirty |= Self::path_row(ui, "Inventory envelope", &mut self.envelope_path, false, "json");
            });
        });
    }

    pub(super) fn draw_change_limits(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.strong("How much may change?");
            ui.small("Leave a limit empty to allow any amount within the character's point ceilings. Zero freezes that change type.");
            egui::Grid::new("change_limits").num_columns(2).show(ui, |ui| {
                for (name, value) in [
                    ("Equipment replacements", &mut self.budget_gear),
                    ("Skill points moved", &mut self.budget_skills),
                    ("Attribute points moved", &mut self.budget_attributes),
                    ("Devotion points moved", &mut self.budget_devotions),
                    ("Components changed", &mut self.budget_components),
                    ("Augments changed", &mut self.budget_augments),
                ] { ui.label(name); ui.add(egui::TextEdit::singleline(value).desired_width(80.0)); ui.end_row(); }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mastery_count_handles_single_dual_and_unselected_class_tags() {
        for (tag, count) in [
            ("", Some(0)),
            ("tagSkillClassName", Some(0)),
            ("tagSkillClassName00", Some(0)),
            ("tagSkillClassName0000", Some(0)),
            ("tagSkillClassName02", Some(1)),
            ("tagSkillClassName0200", Some(1)),
            ("tagSkillClassName0002", Some(1)),
            ("tagSkillClassName0202", Some(1)),
            ("tagSkillClassName0205", Some(2)),
            ("tagSkillClassNameÆÆ", None),
        ] {
            assert_eq!(saved_mastery_count(tag), count);
        }
    }

    #[test]
    fn character_cards_attack_choices_and_primary_action_fit_at_1280_by_852() {
        let mut gui = Gui::empty();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 852.0));
        gui.save_path = "/test/1/player.gdc".into();
        for index in 1..=9 {
            gui.detected_characters.push(DetectedCharacter {
                path: PathBuf::from(format!("/test/{index}/player.gdc")),
                name: format!("Cloud character {index}"),
                steam_account: "1234".into(),
                folder: format!("_{index}"),
                level: Some(42),
                mastery_count: Some(if index < 3 { 2 } else { 1 }),
            });
        }
        let skills = (1..=12)
            .map(|index| MainSkillChoice {
                path: format!("records/skills/attack{index}.dbr"),
                name: format!("Main attack {index}"),
                mastery: "Demolitionist".into(),
                source: MainSkillSource::Mastery,
                hard_rank: 5,
                effective_rank: 6,
                hard_max: 16,
                bitmap: None,
                unavailable_reason: None,
            })
            .collect::<Vec<_>>();
        gui.selected_main_skill = Some(skills[0].path.clone());
        gui.inspection = Some(ImportedCharacter {
            character_name: "Test character".into(),
            source_metadata: serde_json::Value::Null,
            build: Build {
                level: 42,
                ..Default::default()
            },
            save_fingerprint: "test".into(),
            save_path: gui.save_path.clone(),
            main_skills: skills,
            decoded_icons: BTreeMap::new(),
        });

        let ctx = egui::Context::default();
        configure_style(&ctx);
        let frame = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ctx| {
                egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
                    ui.set_width(1220.0);
                    gui.draw_workspace_navigation(ui);
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(1220.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        gui.draw_character_workspace(ui, None);
                    });
                });
            },
        );
        for label in [
            "Cloud character 9",
            "Test character · level 42",
            "Open in Lab & Calcs",
            "Edit gear & search",
            "Main attack 12",
        ] {
            assert!(
                frame.shapes.iter().any(|shape| {
                    let egui::Shape::Text(glyphs) = &shape.shape else {
                        return false;
                    };
                    glyphs.galley.text().contains(label)
                        && shape.clip_rect.contains_rect(glyphs.visual_bounding_rect())
                        && viewport.contains_rect(glyphs.visual_bounding_rect())
                }),
                "{label} should be visible"
            );
        }
    }
}
