//! Guided character intake and the player-facing improvement journey.

use super::*;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(230, 177, 93);

pub(super) struct DetectedCharacter {
    path: PathBuf,
    name: String,
    steam_account: String,
    folder: String,
    level: Option<u32>,
}

#[derive(Default)]
pub(super) enum WorkspaceIntake {
    #[default]
    Idle,
    InspectAfterLoad(PathBuf),
}

pub(super) const SURFACE: egui::Color32 = egui::Color32::from_rgb(23, 30, 40);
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
                        characters.push(DetectedCharacter {
                            path,
                            name,
                            steam_account: account.file_name().to_string_lossy().to_string(),
                            folder,
                            level,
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
        self.save_path = path.display().to_string();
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
        let previous = self.page;
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("gdmm")
                    .size(25.0)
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
        ui.add_space(10.0);
        let search_reason = self.search_disabled_reason();
        let step_width = ((ui.available_width() - 30.0) / 4.0).clamp(135.0, 290.0);
        ui.horizontal_wrapped(|ui| {
            for (page, label, enabled) in [
                (Page::Character, "01   Character", true),
                (Page::Changes, "02   Allowed changes", self.build.is_some()),
                (
                    Page::Search,
                    "03   Search",
                    search_reason.is_none() || self.pending_improvement.is_some(),
                ),
                (Page::Compare, "04   Compare", self.result.is_some()),
            ] {
                let selected = self.page == page;
                let button = egui::Button::new(egui::RichText::new(label).color(if selected {
                    ACCENT
                } else {
                    MUTED
                }))
                .min_size(egui::vec2(step_width, 42.0))
                .fill(if selected {
                    egui::Color32::from_rgb(61, 47, 31)
                } else {
                    SURFACE
                })
                .stroke(egui::Stroke::new(
                    1.0,
                    if selected { ACCENT } else { BORDER },
                ));
                if ui.add_enabled(enabled, button).clicked() {
                    self.navigate_to(page);
                }
            }
        });
        if let Some(build) = &self.build {
            let skill = self
                .localized_effect_name(self.main_skill.trim())
                .unwrap_or_else(|| "Choose a main attack".into());
            let caps = build.resolved_point_budgets();
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!(
                    "{}{} · {}",
                    if self.manual_build { "Edited · " } else { "" },
                    self.character_name,
                    build.level
                ));
                ui.label(egui::RichText::new(skill).color(MUTED));
                ui.label(
                    egui::RichText::new(if self.owned_sources {
                        "EXACT OWNED"
                    } else {
                        "HYPOTHETICAL"
                    })
                    .size(10.0)
                    .color(ACCENT),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} skill  /  {} attribute  /  {} devotion points",
                        caps.skills, caps.attributes, caps.devotions
                    ))
                    .size(12.0)
                    .color(MUTED),
                );
            });
        }
        if previous != self.page && self.allow_navigation_dismissal {
            self.clear_error();
        }
    }

    pub(super) fn draw_character_workspace(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
    ) {
        ui.label(
            egui::RichText::new("YOUR STARTING POINT")
                .size(11.0)
                .color(ACCENT),
        );
        ui.label(
            egui::RichText::new("Choose your character")
                .size(30.0)
                .strong(),
        );
        ui.label(
            "Choose a saved character and its main attack. Then decide what the search may change.",
        );
        ui.add_space(12.0);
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
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                    for character in &self.detected_characters {
                        let selected = Path::new(self.save_path.trim()) == character.path;
                        let mut label = character.name.clone();
                        if let Some(level) = character.level { label.push_str(&format!(" · {level}")); }
                        if self.detected_characters.iter().filter(|other| other.name == character.name && other.level == character.level).count() > 1 {
                            label.push_str(&format!(" · {} · Steam {}", character.folder, character.steam_account));
                        }
                        let button = egui::Button::new(egui::RichText::new(label).strong())
                            .min_size(egui::vec2(190.0, 52.0))
                            .fill(if selected { egui::Color32::from_rgb(61, 47, 31) } else { egui::Color32::from_rgb(29, 38, 51) })
                            .stroke(egui::Stroke::new(1.0, if selected { ACCENT } else { BORDER }));
                        if ui.add(button).on_hover_text(character.path.display().to_string()).clicked() { chosen = Some(character.path.clone()); }
                    }
                });
                if let Some(path) = chosen { self.open_character(path); }
                ui.horizontal(|ui| {
                    if ui.button("Choose another save…").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Character save", &["gdc"]).pick_file()
                    { self.open_character(path); }
                    if !self.save_path.trim().is_empty() && ui.button("Read selected save again").clicked() {
                        self.open_character(PathBuf::from(self.save_path.trim()));
                    }
                });
                ui.small("Saves are read only. Original game and character files stay untouched.");
            });
            ui.add_space(10.0);
            if let Some(inspected) = &self.inspection {
                ui.label(egui::RichText::new(format!("{} · level {}", inspected.character_name, inspected.build.level)).size(21.0).strong());
                let caps = inspected.build.resolved_point_budgets();
                ui.small(format!("Saved limits: {} skill points · {} attribute points · {} devotion points", caps.skills, caps.attributes, caps.devotions));
            }
            self.draw_main_skill_picker(ui);
            if self.build.is_some() {
                card_frame().show(ui, |ui| {
                    ui.strong(format!("{} is loaded", self.character_name));
                    if let Some(reason) = &self.import_stale_reason {
                        ui.colored_label(egui::Color32::YELLOW, reason);
                        ui.small("Read the updated save and choose its main attack again.");
                    } else if ui.add(primary_button("Continue to allowed changes")).clicked() {
                        self.navigate_to(Page::Changes);
                    }
                });
            }
            ui.add_space(10.0);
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
                    && let Some(storage) = frame.storage_mut()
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

    pub(super) fn draw_inventory_source(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.strong("Which items may the search use?");
            if ui.radio_value(&mut self.owned_sources, false, "Any legal item · hypothetical rolls").changed() {
                self.imported_rolls = false; self.settings_dirty = true;
            }
            if ui.radio_value(&mut self.owned_sources, true, "Only items I own · exact rolls").changed() {
                self.imported_rolls = true; self.settings_dirty = true;
            }
            if self.owned_sources {
                ui.small("The character, stash and configured exports must resolve to exact physical copies.");
                ui.collapsing("Additional inventory sources", |ui| {
                    self.settings_dirty |= Self::path_row(ui, "Transfer stash", &mut self.transfer_path, false, "gst");
                    self.settings_dirty |= Self::path_row(ui, "GD Item Assistant export", &mut self.gdia_path, false, "json");
                    self.settings_dirty |= Self::path_row(ui, "Inventory envelope", &mut self.envelope_path, false, "json");
                });
            }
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
