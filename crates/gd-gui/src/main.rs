use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use anyhow::{Context, Result, bail};
use eframe::egui;
use egui_plot::{Legend, Plot, Points};
use gd_app::{Application, ProductImproveRequest, ProductImproveResult, ProductOperationHandle};
use gd_model::build_policy::{
    LockSpec, MutablePart, SlotBaseState, SlotGearPolicy, SlotPartState, Subsystem, UserPolicy,
    parse_only_selectors,
};
use gd_model::build_spec::Build;
use gd_model::items::SLOTS;
use gd_model::rolls::RollMode;
use gd_survival::{SurvivalConfig, default_scenarios};

const SCENARIOS: [&str; 6] = [
    "trash-aoe",
    "fast-small-hits",
    "large-burst",
    "spell-burst",
    "sustained-boss",
    "celestial",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunState {
    Empty,
    Loading,
    Ready,
    Running,
    Complete,
    Canceled,
    Error,
}

struct ImportedCharacter {
    character_name: String,
    game_version: String,
    source_metadata: serde_json::Value,
    build: Build,
    main_skill: String,
}

enum BackgroundTask {
    Loading(Receiver<anyhow::Result<gd_app::LoadedModel>>),
    Importing(Receiver<anyhow::Result<ImportedCharacter>>),
}

impl Default for RunState {
    fn default() -> Self {
        Self::Empty
    }
}

struct Gui {
    app: Option<Application>,
    game_dir: String,
    save_path: String,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
    main_skill: String,
    character_name: String,
    build: Option<Build>,
    source_metadata: Option<serde_json::Value>,
    last_request_metadata: Option<serde_json::Value>,
    difficulty: usize,
    aggregation: usize,
    owned_sources: bool,
    imported_rolls: bool,
    encounter: String,
    floor: String,
    selector_text: String,
    domain_allowed: [bool; 7],
    locked_slots: Vec<String>,
    lock_fragments: String,
    budget_gear: String,
    budget_ascended: String,
    budget_skills: String,
    budget_attributes: String,
    budget_components: String,
    budget_augments: String,
    budget_devotions: String,
    budget_constellations: String,
    budget_buttons: String,
    budget: String,
    timeout: String,
    operation: Option<ProductOperationHandle>,
    background: Option<BackgroundTask>,
    progress: Option<gd_app::ProductTelemetry>,
    result: Option<ProductImproveResult>,
    selected: Option<usize>,
    state: RunState,
    error: Option<String>,
    status: String,
}

impl Default for Gui {
    fn default() -> Self {
        Self {
            encounter: "sustained-boss".into(),
            budget: "500".into(),
            timeout: "60".into(),
            ..Self::empty()
        }
    }
}

impl Gui {
    fn empty() -> Self {
        Self {
            app: None,
            game_dir: String::new(),
            save_path: String::new(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
            main_skill: String::new(),
            character_name: String::new(),
            build: None,
            source_metadata: None,
            last_request_metadata: None,
            difficulty: 0,
            aggregation: 0,
            owned_sources: false,
            imported_rolls: false,
            encounter: String::new(),
            floor: String::new(),
            selector_text: String::new(),
            domain_allowed: [false; 7],
            locked_slots: Vec::new(),
            lock_fragments: String::new(),
            budget_gear: String::new(),
            budget_ascended: String::new(),
            budget_skills: String::new(),
            budget_attributes: String::new(),
            budget_components: String::new(),
            budget_augments: String::new(),
            budget_devotions: String::new(),
            budget_constellations: String::new(),
            budget_buttons: String::new(),
            budget: String::new(),
            timeout: String::new(),
            operation: None,
            background: None,
            progress: None,
            result: None,
            selected: None,
            state: RunState::Empty,
            error: None,
            status: String::new(),
        }
    }
}

impl Gui {
    fn ensure_scenario(&mut self) {
        if self.encounter.is_empty() {
            self.encounter = "sustained-boss".to_string();
        }
    }

    fn invalidate_context(&mut self) {
        self.build = None;
        self.character_name.clear();
        self.source_metadata = None;
        self.clear_result_context();
        self.error = None;
        self.state = RunState::Empty;
        self.status.clear();
    }

    fn clear_result_context(&mut self) {
        self.last_request_metadata = None;
        self.progress = None;
        self.result = None;
        self.selected = None;
    }

    fn load_model(&mut self) {
        if self.operation.is_some() || self.background.is_some() {
            self.set_error(
                "Cancel the active search and wait for it to finish before loading data again."
                    .into(),
            );
            return;
        }
        self.app = None;
        self.invalidate_context();
        let game_dir = PathBuf::from(self.game_dir.trim());
        let (sender, receiver) = mpsc::channel();
        self.background = Some(BackgroundTask::Loading(receiver));
        self.state = RunState::Loading;
        self.error = None;
        self.status = "Loading game data in the background…".into();
        std::thread::spawn(move || {
            let result = gd_app::load_model(&game_dir);
            let _ = sender.send(result);
        });
    }

    fn import_character(&mut self) {
        if self.operation.is_some() || self.background.is_some() {
            self.set_error("Cancel the active search and wait for it to finish before importing another character.".into());
            return;
        }
        if self.app.is_none() {
            self.set_error("Load the Grim Dawn game data directory first.".into());
            return;
        }
        self.invalidate_context();
        let model = self.app.as_ref().expect("checked above").model_handle();
        let save_path = PathBuf::from(self.save_path.trim());
        let main_skill = self.main_skill.trim().to_string();
        let (sender, receiver) = mpsc::channel();
        self.background = Some(BackgroundTask::Importing(receiver));
        self.state = RunState::Loading;
        self.error = None;
        self.status = "Importing the character in the background…".into();
        std::thread::spawn(move || {
            let result = import_character_with_model(
                &model,
                &save_path,
                (!main_skill.is_empty()).then_some(main_skill.as_str()),
            );
            let _ = sender.send(result);
        });
    }

    fn poll_background(&mut self) {
        let Some(task) = self.background.take() else {
            return;
        };
        match task {
            BackgroundTask::Loading(receiver) => match receiver.try_recv() {
                Ok(Ok(model)) => {
                    self.app = Some(Application::new(model));
                    self.state = RunState::Empty;
                    self.error = None;
                    self.status = "Game data loaded. Import a player save.".into();
                }
                Ok(Err(error)) => {
                    self.set_error(format!("Could not load game data: {error:#}"));
                }
                Err(TryRecvError::Empty) => {
                    self.background = Some(BackgroundTask::Loading(receiver));
                }
                Err(TryRecvError::Disconnected) => {
                    self.set_error("Game-data loader stopped before returning a result.".into());
                }
            },
            BackgroundTask::Importing(receiver) => match receiver.try_recv() {
                Ok(Ok(imported)) => {
                    self.character_name = imported.character_name;
                    self.main_skill = imported.main_skill;
                    self.source_metadata = Some(imported.source_metadata);
                    self.build = Some(imported.build);
                    self.state = RunState::Ready;
                    self.error = None;
                    self.status = format!(
                        "Imported {} (game data {}).",
                        self.character_name, imported.game_version
                    );
                }
                Ok(Err(error)) => {
                    self.set_error(format!("Could not import player save: {error:#}"));
                }
                Err(TryRecvError::Empty) => {
                    self.background = Some(BackgroundTask::Importing(receiver));
                }
                Err(TryRecvError::Disconnected) => {
                    self.set_error("Character importer stopped before returning a result.".into());
                }
            },
        }
    }

    fn request(&self) -> Result<ProductImproveRequest> {
        if !roll_mode_matches_sources(self.owned_sources, self.imported_rolls) {
            bail!(
                "Owned inventory requires Imported exact rolls; Hypothetical mode requires nominal rolls."
            );
        }
        let mut build = self.build.clone().context("import a player save first")?;
        if build.main_skill.is_none() || self.main_skill.trim().is_empty() {
            bail!("choose a main skill before searching");
        }
        let model = self.app.as_ref().context("load game data first")?.model();
        let fragment = self.main_skill.trim();
        let resolved_skill = model
            .trees
            .iter()
            .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
            .flat_map(|tree| tree.skills.iter())
            .find(|skill| {
                skill.path == fragment
                    || skill
                        .name
                        .to_ascii_lowercase()
                        .contains(&fragment.to_ascii_lowercase())
            })
            .map(|skill| skill.path.clone())
            .ok_or_else(|| {
                anyhow::anyhow!("main skill does not match an imported skill: {fragment:?}")
            })?;
        build.main_skill = Some(resolved_skill);
        let budget = parse_u64(&self.budget, "evaluation budget")?;
        let timeout = parse_u64(&self.timeout, "timeout")?;
        let floor = if self.floor.trim().is_empty() {
            None
        } else {
            Some(
                self.floor
                    .trim()
                    .parse::<f32>()
                    .with_context(|| "survival floor must be a number")?,
            )
        };
        if floor.is_some_and(|value| !value.is_finite() || value < 0.0) {
            bail!("survival floor must be finite and non-negative");
        }
        let mut policy = UserPolicy::default();
        for slot in SLOTS {
            if self.locked_slots.iter().any(|name| name == slot.name()) {
                freeze_slot(&mut policy, slot.name());
            }
        }
        policy.gear.legacy_locks = self
            .lock_fragments
            .split(',')
            .map(str::trim)
            .filter(|fragment| !fragment.is_empty())
            .map(parse_lock)
            .collect::<Result<Vec<_>>>()?;
        let only = if !self.selector_text.trim().is_empty() {
            Some(self.selector_text.trim().to_string())
        } else {
            let selected: Vec<_> = Subsystem::ALL
                .iter()
                .zip(self.domain_allowed)
                .filter_map(|(subsystem, allowed)| allowed.then_some(subsystem.name()))
                .collect();
            (!selected.is_empty()).then_some(selected.join(","))
        };
        let selected_subsystems = selector_subsystems(only.as_deref())?;
        policy.change_budgets.max_gear_base_changes =
            parse_opt_u32(&self.budget_gear, "gear base changes")?;
        policy.change_budgets.max_ascended_changes =
            parse_opt_u32(&self.budget_ascended, "ascended changes")?;
        policy.change_budgets.max_skill_points_moved =
            parse_opt_u32(&self.budget_skills, "skill points moved")?;
        policy.change_budgets.max_attribute_points_moved =
            parse_opt_u32(&self.budget_attributes, "attribute points moved")?;
        policy.change_budgets.max_component_changes =
            parse_opt_u32(&self.budget_components, "component changes")?;
        policy.change_budgets.max_augment_changes =
            parse_opt_u32(&self.budget_augments, "augment changes")?;
        policy.change_budgets.max_devotion_stars_different =
            parse_opt_u32(&self.budget_devotions, "devotion changes")?;
        policy.change_budgets.max_constellations_different =
            parse_opt_u32(&self.budget_constellations, "constellation changes")?;
        policy.change_budgets.max_added_buttons =
            parse_opt_u32(&self.budget_buttons, "added buttons")?;
        let mut survival = SurvivalConfig {
            scenarios: default_scenarios(),
            primary: Some(self.encounter.clone()),
            difficulty: match self.difficulty {
                0 => gd_evaluator::quality::Difficulty::Ascendant,
                1 => gd_evaluator::quality::Difficulty::Ultimate,
                2 => gd_evaluator::quality::Difficulty::Elite,
                _ => gd_evaluator::quality::Difficulty::Normal,
            },
            aggregation: match self.aggregation {
                0 => gd_evaluator::ensemble::Aggregation::WorstProfile,
                1 => gd_evaluator::ensemble::Aggregation::WeightedAverage,
                2 => gd_evaluator::ensemble::Aggregation::GeometricMean,
                3 => gd_evaluator::ensemble::Aggregation::Cvar20,
                _ => gd_evaluator::ensemble::Aggregation::PrimaryWithFloor,
            },
            ..Default::default()
        };
        if let Some(floor) = floor {
            survival.floors.push((self.encounter.clone(), floor));
        }
        let owned = if self.owned_sources {
            let envelope = if self.envelope_path.trim().is_empty() {
                None
            } else {
                Some(
                    std::fs::read_to_string(self.envelope_path.trim())
                        .with_context(|| "could not read inventory envelope")?,
                )
            };
            Some(gd_app::OwnedSources {
                envelope,
                player: (!self.save_path.trim().is_empty())
                    .then(|| PathBuf::from(self.save_path.trim())),
                transfers: (!self.transfer_path.trim().is_empty())
                    .then(|| PathBuf::from(self.transfer_path.trim()))
                    .into_iter()
                    .collect(),
                gdia: (!self.gdia_path.trim().is_empty())
                    .then(|| PathBuf::from(self.gdia_path.trim())),
            })
        } else {
            None
        };
        let source_metadata = self.source_metadata_for_request(owned.as_ref(), model)?;
        let policy_metadata = serde_json::to_value(&policy)?;
        Ok(ProductImproveRequest {
            build,
            roll_mode: if self.imported_rolls {
                RollMode::Imported
            } else {
                RollMode::Nominal
            },
            policy,
            only,
            improve_subsystems: selected_subsystems,
            survival,
            selected_encounter: Some(self.encounter.clone()),
            owned,
            budget_evals: Some(budget),
            timeout: std::time::Duration::from_secs(timeout),
            source_metadata: Some(source_metadata),
            policy_metadata: Some(policy_metadata),
            ..Default::default()
        })
    }

    fn source_metadata_for_request(
        &self,
        owned: Option<&gd_app::OwnedSources>,
        model: &gd_app::LoadedModel,
    ) -> Result<serde_json::Value> {
        let character = self.source_metadata.clone();
        let owned_metadata = if let Some(sources) = owned {
            let (fingerprints, report) = if sources.player.is_some()
                || !sources.transfers.is_empty()
                || sources.gdia.is_some()
            {
                let (snapshot, report) = gd_app::collect_inventory(
                    sources.player.as_deref(),
                    &sources.transfers,
                    sources.gdia.as_deref(),
                    Some(&model.items),
                )?;
                (snapshot.source_fingerprints, Some(report))
            } else {
                (std::collections::BTreeMap::new(), None)
            };
            let envelope = sources.envelope.as_ref().map(|raw| {
                serde_json::json!({
                    "path": self.envelope_path.trim(),
                    "content_sha256": gd_data::provenance::sha256_hex(raw.as_bytes()),
                })
            });
            Some(serde_json::json!({
                "player": sources.player.as_ref().map(|path| path.display().to_string()),
                "transfers": sources.transfers.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                "gdia": sources.gdia.as_ref().map(|path| path.display().to_string()),
                "envelope": envelope,
                "source_fingerprints": fingerprints,
                "inventory_report": report.map(|report| serde_json::json!({
                    "input_sources": report.input_sources,
                    "source_fingerprints": report.source_fingerprints,
                    "items": report.items,
                    "unresolved": report.unresolved,
                    "deduplicated": report.deduplicated,
                })),
            }))
        } else {
            None
        };
        Ok(serde_json::json!({
            "character": character,
            "character_save": self.save_path.trim(),
            "owned_sources": owned_metadata,
        }))
    }

    fn start(&mut self) {
        self.clear_result_context();
        let Some(app) = &self.app else {
            self.set_error("Load game data first.".into());
            return;
        };
        let request = match self.request() {
            Ok(request) => request,
            Err(error) => {
                self.set_error(error.to_string());
                return;
            }
        };
        self.last_request_metadata = Some(serde_json::json!({
            "source": request.source_metadata.clone(),
            "policy": request.policy_metadata.clone(),
            "selectors": request.only.clone(),
            "improve_subsystems": request
                .improve_subsystems
                .as_ref()
                .map(|subsystems| subsystems.iter().map(|subsystem| subsystem.name()).collect::<Vec<_>>()),
            "locked_slots": self.locked_slots.clone(),
            "legacy_locks": self.lock_fragments.clone(),
            "budgets": {
                "evaluations": self.budget.clone(),
                "timeout_seconds": self.timeout.clone(),
                "gear": self.budget_gear.clone(),
                "ascended": self.budget_ascended.clone(),
                "skills": self.budget_skills.clone(),
                "attributes": self.budget_attributes.clone(),
                "components": self.budget_components.clone(),
                "augments": self.budget_augments.clone(),
                "devotions": self.budget_devotions.clone(),
                "constellations": self.budget_constellations.clone(),
                "added_buttons": self.budget_buttons.clone(),
            },
        }));
        match app.start_product_improve(request) {
            Ok(operation) => {
                self.operation = Some(operation);
                self.result = None;
                self.selected = None;
                self.progress = None;
                self.state = RunState::Running;
                self.error = None;
                self.status = "Searching the five bounded preferences…".into();
            }
            Err(error) => {
                self.clear_result_context();
                self.set_error(format!("Could not start search: {error:#}"));
            }
        }
    }

    fn poll_operation(&mut self) {
        let Some(operation) = &mut self.operation else {
            return;
        };
        self.progress = operation.progress();
        if let Some(done) = operation.try_join() {
            self.operation = None;
            match done {
                Ok(result) => {
                    self.state = match result.status {
                        gd_app::ProductRunStatus::Completed => RunState::Complete,
                        gd_app::ProductRunStatus::Canceled => RunState::Canceled,
                    };
                    self.status = if self.state == RunState::Complete {
                        "Search complete. Select an alternative to inspect it.".into()
                    } else {
                        "Search canceled. Only the verified baseline is shown.".into()
                    };
                    self.result = Some(result);
                }
                Err(error) => self.set_error(format!("Search failed: {error:#}")),
            }
        }
    }

    fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.state = RunState::Error;
        self.status = "No result was created.".into();
    }

    fn browse_file(current: &str, filter: &'static str) -> Option<String> {
        let mut dialog = rfd::FileDialog::new().add_filter(filter, &[filter]);
        if !current.is_empty() {
            dialog = dialog.set_directory(current);
        }
        dialog.pick_file().map(|path| path.display().to_string())
    }

    fn draw_import(&mut self, ui: &mut egui::Ui) {
        let idle = self.operation.is_none() && self.background.is_none();
        if self.background.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&self.status);
            });
        } else if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        ui.add_enabled_ui(idle, |ui| self.draw_import_fields(ui));
        if !idle {
            ui.small("Import and request controls are locked while the search is running.");
        }
    }

    fn draw_import_fields(&mut self, ui: &mut egui::Ui) {
        ui.heading("1. Import character and data");
        ui.horizontal(|ui| {
            ui.label("Game data directory");
            ui.text_edit_singleline(&mut self.game_dir);
            if ui.button("Choose…").clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                    self.game_dir = path.display().to_string();
                }
            }
            if ui.button("Load data").clicked() {
                self.load_model();
            }
        });
        ui.horizontal(|ui| {
            ui.label("player.gdc");
            ui.text_edit_singleline(&mut self.save_path);
            if ui.button("Choose…").clicked() {
                if let Some(path) = Self::browse_file(&self.save_path, "gdc") {
                    self.save_path = path;
                }
            }
            if ui.button("Import").clicked() {
                self.import_character();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Main skill");
            ui.text_edit_singleline(&mut self.main_skill);
            ui.label("(path or name fragment; required)");
        });
        if !self.character_name.is_empty() {
            ui.label(format!("Character: {}", self.character_name));
        }
        if ui
            .checkbox(&mut self.owned_sources, "Use exact owned inventory sources")
            .changed()
        {
            self.imported_rolls = self.owned_sources;
        }
        if self.owned_sources {
            ui.horizontal(|ui| {
                ui.label("Transfer stash");
                ui.text_edit_singleline(&mut self.transfer_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.transfer_path, "gst") {
                        self.transfer_path = path;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("GDIA export");
                ui.text_edit_singleline(&mut self.gdia_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.gdia_path, "json") {
                        self.gdia_path = path;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Inventory envelope");
                ui.text_edit_singleline(&mut self.envelope_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.envelope_path, "json") {
                        self.envelope_path = path;
                    }
                }
            });
        }
        egui::ComboBox::from_label("Roll/source mode")
            .selected_text(if self.imported_rolls {
                "Imported exact rolls"
            } else {
                "Hypothetical/nominal"
            })
            .show_ui(ui, |ui| {
                if ui
                    .add_enabled(
                        !self.owned_sources,
                        egui::SelectableLabel::new(!self.imported_rolls, "Hypothetical/nominal"),
                    )
                    .clicked()
                {
                    self.imported_rolls = false;
                }
                if ui
                    .add_enabled(
                        self.owned_sources,
                        egui::SelectableLabel::new(self.imported_rolls, "Imported exact rolls"),
                    )
                    .clicked()
                {
                    self.imported_rolls = true;
                }
            });
        if self.owned_sources {
            ui.small("Owned mode uses Imported exact rolls and every selected physical source.");
        } else {
            ui.small("Hypothetical mode uses nominal rolls and does not use owned inventory.");
        }
        if let Some(source) = &self.source_metadata {
            egui::CollapsingHeader::new("Imported source identity")
                .default_open(false)
                .show(ui, |ui| {
                    ui.monospace(
                        serde_json::to_string_pretty(source)
                            .unwrap_or_else(|_| "source metadata unavailable".into()),
                    );
                });
        }
    }

    fn draw_assumptions(&mut self, ui: &mut egui::Ui) {
        let idle = self.operation.is_none();
        ui.add_enabled_ui(idle, |ui| self.draw_assumptions_fields(ui));
        if !idle {
            ui.small(
                "Encounter and allowed-change controls are locked while the search is running.",
            );
        }
    }

    fn draw_assumptions_fields(&mut self, ui: &mut egui::Ui) {
        ui.heading("2. Encounter and allowed changes");
        self.ensure_scenario();
        egui::ComboBox::from_label("Selected encounter")
            .selected_text(&self.encounter)
            .show_ui(ui, |ui| {
                for scenario in SCENARIOS {
                    ui.selectable_value(&mut self.encounter, scenario.to_string(), scenario);
                }
            });
        ui.horizontal(|ui| {
            ui.label("Survival floor (seconds, optional)");
            ui.text_edit_singleline(&mut self.floor);
            ui.label("Execution: practical profile (shared evaluator default)");
        });
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("Difficulty")
                .selected_text(["Ascendant", "Ultimate", "Elite", "Normal"][self.difficulty.min(3)])
                .show_ui(ui, |ui| {
                    for (index, label) in ["Ascendant", "Ultimate", "Elite", "Normal"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.difficulty, index, *label);
                    }
                });
            egui::ComboBox::from_label("Scenario aggregation")
                .selected_text(
                    [
                        "Worst profile",
                        "Weighted average",
                        "Geometric mean",
                        "CVaR 20",
                        "Primary with floor",
                    ][self.aggregation.min(4)],
                )
                .show_ui(ui, |ui| {
                    for (index, label) in [
                        "Worst profile",
                        "Weighted average",
                        "Geometric mean",
                        "CVaR 20",
                        "Primary with floor",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.selectable_value(&mut self.aggregation, index, *label);
                    }
                });
        });
        ui.label("Allowed domains");
        ui.horizontal_wrapped(|ui| {
            for (index, subsystem) in Subsystem::ALL.iter().enumerate() {
                ui.checkbox(&mut self.domain_allowed[index], subsystem.name());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Arbitrary selectors");
            ui.text_edit_singleline(&mut self.selector_text);
        });
        ui.small(
            "Examples: base:Head,component:Ring1,skills. Leave empty to use the domain checkboxes.",
        );
        if let Ok(Some(warning)) = frozen_selector_warning(
            (!self.selector_text.trim().is_empty()).then_some(self.selector_text.trim()),
            &self.locked_slots,
        ) {
            ui.colored_label(egui::Color32::YELLOW, warning);
        }
        ui.label("Freeze individual slots");
        ui.horizontal_wrapped(|ui| {
            for slot in SLOTS {
                let name = slot.name().to_string();
                let mut frozen = self.locked_slots.iter().any(|current| current == &name);
                if ui.checkbox(&mut frozen, slot.name()).changed() {
                    if frozen {
                        self.locked_slots.push(name);
                    } else {
                        self.locked_slots.retain(|current| current != &name);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Required locked item fragments");
            ui.text_edit_singleline(&mut self.lock_fragments);
        });
        ui.small("Use fragment or fragment:count, separated by commas.");
        egui::Grid::new("change-budgets")
            .striped(true)
            .show(ui, |ui| {
                ui.label("Change budget (blank = unrestricted)");
                ui.label("Maximum");
                ui.end_row();
                budget_row(ui, "Gear base changes", &mut self.budget_gear);
                budget_row(ui, "Ascended changes", &mut self.budget_ascended);
                budget_row(ui, "Skill points moved", &mut self.budget_skills);
                budget_row(ui, "Attribute points moved", &mut self.budget_attributes);
                budget_row(ui, "Component changes", &mut self.budget_components);
                budget_row(ui, "Augment changes", &mut self.budget_augments);
                budget_row(ui, "Devotion stars different", &mut self.budget_devotions);
                budget_row(
                    ui,
                    "Constellations different",
                    &mut self.budget_constellations,
                );
                budget_row(ui, "Added buttons", &mut self.budget_buttons);
            });
        ui.horizontal(|ui| {
            ui.label("Search evaluations");
            ui.text_edit_singleline(&mut self.budget);
            ui.label("Timeout seconds");
            ui.text_edit_singleline(&mut self.timeout);
        });
    }

    fn draw_run(&mut self, ui: &mut egui::Ui) {
        ui.heading("3. Improve and compare");
        ui.horizontal(|ui| {
            if self.operation.is_some() {
                if ui.button("Cancel search").clicked() {
                    if let Some(operation) = &self.operation {
                        operation.cancel();
                    }
                    self.status =
                        "Cancellation requested; finishing the current search boundary…".into();
                }
            } else if self.background.is_none() && ui.button("Run improvement search").clicked() {
                self.start();
            }
            if let Some(progress) = &self.progress {
                ui.label(format!(
                    "{}: {} / {} chains, {} search evaluations, {} total evaluator requests",
                    progress.phase,
                    progress.chains_completed,
                    progress.chains_total,
                    progress.search_evals,
                    progress.total_evaluator_requests
                ));
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        ui.label(&self.status);
    }

    fn draw_results(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        ui.heading("Damage–survival front");
        ui.label(format!(
            "Baseline: {:.1} practical DPS, {:.1}s {} survival",
            result.baseline.metrics.practical_dps,
            result.baseline.metrics.selected_encounter_survival,
            result.product_assumptions.encounter
        ));
        egui::CollapsingHeader::new("Resolved assumptions and provenance")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(format!(
                    "Encounter: {}; difficulty: {:?}; aggregation: {:?}",
                    result.product_assumptions.encounter,
                    result.product_assumptions.difficulty,
                    result.product_assumptions.aggregation
                ));
                ui.label(format!(
                    "Roll mode: {:?}; roll identity: {}; data fingerprint: {}; evaluator identity: {}",
                    result.product_assumptions.roll_mode,
                    result.assumptions.roll_identity,
                    result.assumptions.data_fingerprint,
                    result.assumptions.evaluator_semantic_identity
                ));
                ui.label(format!(
                    "Execution profiles: {}; execution aggregation: {:?}; rotation: {}",
                    result.assumptions.execution_profiles.len(),
                    result.assumptions.execution_aggregation,
                    result.assumptions.rotation.is_some()
                ));
                if !result.assumptions.execution_profiles.is_empty() {
                    ui.monospace(format!(
                        "Execution profiles: {:?}",
                        result.assumptions.execution_profiles
                    ));
                }
                if let Some(rotation) = &result.assumptions.rotation {
                    ui.monospace(format!("Rotation configuration: {rotation:?}"));
                }
                ui.label(format!(
                    "Scenarios: {}; floors: {:?}",
                    result.product_assumptions.scenarios.join(", "),
                    result.product_assumptions.floors
                ));
                ui.label(format!(
                    "Source fingerprints: {:?}",
                    result.product_assumptions.source_fingerprints
                ));
                if let Some(metadata) = &self.last_request_metadata {
                    ui.monospace(
                        serde_json::to_string_pretty(metadata)
                            .unwrap_or_else(|_| "request metadata unavailable".into()),
                    );
                }
                if let Some(file) = &result.file {
                    ui.label("Persisted product assumptions (the values used for this result):");
                    if let Some(source) = &file.source {
                        ui.monospace(format!("source: {source}"));
                    }
                    if let Some(policy) = &file.policy {
                        ui.monospace(format!("policy: {policy}"));
                    }
                    if let Some(product) = &file.product {
                        ui.monospace(format!("product: {product}"));
                    }
                }
            });
        let baseline = Points::new(vec![[
            result.baseline.metrics.practical_dps as f64,
            result.baseline.metrics.selected_encounter_survival as f64,
        ]])
        .name("Baseline")
        .color(egui::Color32::WHITE)
        .radius(7.0);
        let plot_response = Plot::new("damage-survival")
            .legend(Legend::default())
            .x_axis_label("Practical DPS")
            .y_axis_label("Selected-encounter survival (seconds)")
            .height(280.0)
            .show(ui, |plot_ui| {
                plot_ui.points(baseline);
                for (index, alternative) in result.alternatives.iter().enumerate() {
                    let color = if self.selected == Some(index) {
                        egui::Color32::YELLOW
                    } else {
                        egui::Color32::from_rgb(80, 180, 255)
                    };
                    plot_ui.points(
                        Points::new(vec![[
                            alternative.inspection.metrics.practical_dps as f64,
                            alternative.inspection.metrics.selected_encounter_survival as f64,
                        ]])
                        .name(format!("Alternative {}", index + 1))
                        .color(color)
                        .highlight(self.selected == Some(index))
                        .radius(if self.selected == Some(index) {
                            7.0
                        } else {
                            4.0
                        }),
                    );
                }
                plot_ui.pointer_coordinate()
            });
        if plot_response.response.clicked()
            && let Some(pointer) = plot_response.inner
            && let Some(index) = nearest_alternative(&result.alternatives, pointer.x, pointer.y)
        {
            self.selected = Some(index);
        }
        ui.label("Select an alternative");
        for (index, alternative) in result.alternatives.iter().enumerate() {
            let label = format!(
                "Alternative {} — {:.1} DPS, {:.1}s survival",
                index + 1,
                alternative.inspection.metrics.practical_dps,
                alternative.inspection.metrics.selected_encounter_survival
            );
            if ui
                .selectable_label(self.selected == Some(index), label)
                .clicked()
            {
                self.selected = Some(index);
            }
        }
        if let Some(index) = self.selected {
            if let Some(alternative) = result.alternatives.get(index) {
                self.draw_inspection(ui, result, alternative);
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Save selected build JSON…").clicked() {
                self.save_selected_build();
            }
            if ui.button("Save complete front JSON…").clicked() {
                self.save_front();
            }
        });
    }

    fn draw_inspection(
        &self,
        ui: &mut egui::Ui,
        result: &ProductImproveResult,
        alternative: &gd_app::ProductAlternative,
    ) {
        ui.separator();
        ui.heading("Alternative inspection");
        ui.label(format!(
            "Identity {:016x}; canonical build {:016x}",
            alternative.identity_hash, alternative.inspection.canonical_build_hash
        ));
        ui.label(format!(
            "DPS {:.1} ({:+.1}), survival {:.1}s ({:+.1})",
            alternative.inspection.metrics.practical_dps,
            alternative.inspection.metrics.practical_dps - result.baseline.metrics.practical_dps,
            alternative.inspection.metrics.selected_encounter_survival,
            alternative.inspection.metrics.selected_encounter_survival
                - result.baseline.metrics.selected_encounter_survival
        ));
        egui::CollapsingHeader::new("Required changes and confidence")
            .default_open(true)
            .show(ui, |ui| {
                ui.monospace(alternative.delta.render_text());
                ui.monospace(alternative.inspection.confidence.render());
            });
        egui::CollapsingHeader::new("Burst and sustain by scenario")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("scenario-details")
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label("Scenario");
                        ui.label("TTW no sustain");
                        ui.label("TTW sustain");
                        ui.label("Sustain/s");
                        ui.label("Burst window");
                        ui.label("Burst p99");
                        ui.label("With CB");
                        ui.label("No CB");
                        ui.end_row();
                        for outcome in &alternative.inspection.survival.outcomes {
                            ui.label(&outcome.scenario);
                            ui.label(format!("{:.1}s", outcome.time_to_death_seconds));
                            ui.label(format!("{:.1}s", outcome.time_to_death_sustain_seconds));
                            ui.label(format!("{:.1}", outcome.sustain_per_sec));
                            ui.label(format!("{:.1}s", outcome.burst_window_seconds));
                            ui.label(format!("{:.1} dmg", outcome.burst_damage_percentile));
                            ui.label(if outcome.burst_survived {
                                "survives"
                            } else {
                                "fails"
                            });
                            ui.label(if outcome.burst_survived_no_cb {
                                "survives"
                            } else {
                                "fails"
                            });
                            ui.end_row();
                        }
                    });
            });
        egui::CollapsingHeader::new("Energy recovery and provenance").show(ui, |ui| {
            let energy = &alternative.inspection.constraint.energy;
            ui.label(format!(
                "Energy: {:.1}/s cost, {:.1}s recovery, sustained feasible={}",
                energy.sustained_cost_per_sec, energy.recovery_seconds, energy.sustained_feasible
            ));
            ui.monospace(
                serde_json::to_string_pretty(&alternative.inspection.provenance)
                    .unwrap_or_else(|_| "provenance unavailable".into()),
            );
            ui.label(format!(
                "Roll mode: {:?}; data fingerprints: {:?}",
                result.product_assumptions.roll_mode,
                result.product_assumptions.source_fingerprints
            ));
        });
    }

    fn save_front(&mut self) {
        let Some(result) = &self.result else { return };
        let Some(file) = &result.file else {
            self.set_error("Canceled runs cannot save a complete front.".into());
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("gdmm-improvement-front.json")
            .save_file()
        else {
            return;
        };
        match serde_json::to_string_pretty(file)
            .and_then(|json| std::fs::write(&path, json).map_err(serde_json::Error::io))
        {
            Ok(()) => self.status = format!("Saved front to {}", path.display()),
            Err(error) => self.set_error(format!("Could not save front: {error}")),
        }
    }

    fn save_selected_build(&mut self) {
        let Some(result) = &self.result else { return };
        let Some(index) = self.selected else {
            self.set_error("Select an alternative before saving a build.".into());
            return;
        };
        let Some(alternative) = result.alternatives.get(index) else {
            return;
        };
        let mut spec = gd_search::archive::build_spec_json(
            &alternative.inspection.build,
            &result.assumptions.target,
        );
        if !alternative.inspection.build.rolls.is_empty() {
            spec.as_object_mut().map(|object| {
                object.insert(
                    "rolls".into(),
                    serde_json::to_value(&alternative.inspection.build.rolls).unwrap_or_default(),
                )
            });
        }
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("gdmm-selected-build.json")
            .save_file()
        else {
            return;
        };
        match serde_json::to_string_pretty(&spec)
            .and_then(|json| std::fs::write(&path, json).map_err(serde_json::Error::io))
        {
            Ok(()) => self.status = format!("Saved selected build to {}", path.display()),
            Err(error) => self.set_error(format!("Could not save build: {error}")),
        }
    }
}

impl eframe::App for Gui {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background();
        self.poll_operation();
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("gdmm — improve an existing character");
            ui.label(
                "All values and recommendations come from the shared evaluator/search boundary.",
            );
            self.draw_import(ui);
            ui.separator();
            self.draw_assumptions(ui);
            ui.separator();
            self.draw_run(ui);
            ui.separator();
            self.draw_results(ui);
        });
        if self.operation.is_some() || self.background.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

fn import_character_with_model(
    model: &gd_app::LoadedModel,
    save_path: &Path,
    main_skill: Option<&str>,
) -> anyhow::Result<ImportedCharacter> {
    let data = std::fs::read(save_path)
        .with_context(|| format!("reading player save {}", save_path.display()))?;
    let imported = gd_app::import_save_spec(model, &data, save_path, main_skill)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let mut trees = model.trees.clone();
    let (build, parsed_skill, _, _) = gd_app::parse_build_spec(
        &imported.spec,
        &model.store,
        &mut vocab,
        &mut trees,
        &model.items,
        &model.devotions,
    )
    .context("parsing imported save as a usable build")?;
    Ok(ImportedCharacter {
        character_name: imported.character.name,
        game_version: imported.game_version,
        source_metadata: imported
            .spec
            .get("source")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        build,
        main_skill: parsed_skill.unwrap_or_default(),
    })
}

fn parse_u64(value: &str, label: &str) -> Result<u64> {
    value
        .trim()
        .parse()
        .with_context(|| format!("{label} must be a non-negative integer"))
}

fn parse_opt_u32(value: &str, label: &str) -> Result<Option<u32>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse()
        .with_context(|| format!("{label} must be a non-negative integer"))
        .map(Some)
}

fn parse_lock(value: &str) -> Result<LockSpec> {
    let (fragment, count) = value
        .rsplit_once(':')
        .map_or((value, "1"), |(fragment, count)| {
            if count.parse::<u32>().is_ok() {
                (fragment, count)
            } else {
                (value, "1")
            }
        });
    let fragment = fragment.trim();
    if fragment.is_empty() {
        bail!("item lock fragment cannot be empty");
    }
    Ok(LockSpec {
        fragment: fragment.to_string(),
        count: count
            .parse()
            .context("item lock count must be a non-negative integer")?,
    })
}

fn freeze_slot(policy: &mut UserPolicy, slot: &str) {
    policy.gear.slots.insert(
        slot.to_string(),
        SlotGearPolicy {
            base: SlotBaseState::Frozen,
            prefix: SlotPartState::Frozen,
            suffix: SlotPartState::Frozen,
            ascended: SlotPartState::Frozen,
            relic_bonus: SlotPartState::Frozen,
            ..Default::default()
        },
    );
    policy.components.frozen.push(slot.to_string());
    policy.augments.frozen.push(slot.to_string());
}

fn selector_subsystems(only: Option<&str>) -> Result<Option<Vec<Subsystem>>> {
    only.map(parse_only_selectors)
        .transpose()
        .map_err(|error| anyhow::anyhow!(error))
        .map(|selection| selection.map(|selection| selection.subsystems.into_iter().collect()))
}

fn frozen_selector_warning(only: Option<&str>, locked_slots: &[String]) -> Result<Option<String>> {
    let Some(raw) = only else { return Ok(None) };
    let selection = parse_only_selectors(raw).map_err(|error| anyhow::anyhow!(error))?;
    let parts = [
        (MutablePart::Base, Subsystem::Gear),
        (MutablePart::Prefix, Subsystem::Gear),
        (MutablePart::Suffix, Subsystem::Gear),
        (MutablePart::Ascended, Subsystem::Ascended),
        (MutablePart::RelicBonus, Subsystem::Gear),
        (MutablePart::Components, Subsystem::Components),
        (MutablePart::Augments, Subsystem::Augments),
    ];
    let conflicts = locked_slots
        .iter()
        .filter_map(|locked| {
            SLOTS.iter().find(|slot| {
                slot.name().eq_ignore_ascii_case(locked)
                    && parts.iter().any(|(part, subsystem)| {
                        selection.subsystems.contains(subsystem)
                            && (selection.has_part(*part, Some(**slot))
                                || selection.has_global_part(*part))
                    })
            })
        })
        .map(|slot| slot.name())
        .collect::<Vec<_>>();
    if conflicts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(format!(
            "Selector includes frozen slot(s) {}. Frozen locks win; those layers stay unchanged.",
            conflicts.join(", ")
        )))
    }
}

fn roll_mode_matches_sources(owned_sources: bool, imported_rolls: bool) -> bool {
    owned_sources == imported_rolls
}

fn nearest_alternative(
    alternatives: &[gd_app::ProductAlternative],
    x: f64,
    y: f64,
) -> Option<usize> {
    let points = alternatives
        .iter()
        .map(|alternative| {
            (
                alternative.inspection.metrics.practical_dps as f64,
                alternative.inspection.metrics.selected_encounter_survival as f64,
            )
        })
        .collect::<Vec<_>>();
    nearest_plot_point(&points, x, y)
}

fn nearest_plot_point(points: &[(f64, f64)], x: f64, y: f64) -> Option<usize> {
    let x_tolerance = (x.abs() * 0.03).max(25.0);
    let y_tolerance = (y.abs() * 0.08).max(2.0);
    points
        .iter()
        .enumerate()
        .map(|(index, (point_x, point_y))| {
            let dx = (point_x - x) / x_tolerance;
            let dy = (point_y - y) / y_tolerance;
            (index, dx * dx + dy * dy)
        })
        .filter(|(_, distance)| *distance <= 1.0)
        .min_by(|(_, left), (_, right)| left.total_cmp(right))
        .map(|(index, _)| index)
}

fn budget_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.text_edit_singleline(value);
    ui.end_row();
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "gdmm improve",
        options,
        Box::new(|_cc| Ok(Box::<Gui>::default())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_requires_import_and_progress_is_empty() {
        let gui = Gui::default();
        assert_eq!(gui.state, RunState::Empty);
        assert!(gui.background.is_none());
        assert!(gui.operation.is_none());
        assert!(gui.result.is_none());
    }

    #[test]
    fn background_import_completion_preserves_paths_and_applies_result() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(Ok(ImportedCharacter {
                character_name: "Carlos".into(),
                game_version: "test".into(),
                source_metadata: serde_json::json!({"save": "fixture"}),
                build: Build::default(),
                main_skill: "records/skills/grenado.dbr".into(),
            }))
            .unwrap();
        let mut gui = Gui::default();
        gui.save_path = "/owned/player.gdc".into();
        gui.main_skill = "grenado".into();
        gui.background = Some(BackgroundTask::Importing(receiver));
        gui.state = RunState::Loading;

        gui.poll_background();

        assert!(gui.background.is_none());
        assert_eq!(gui.state, RunState::Ready);
        assert_eq!(gui.save_path, "/owned/player.gdc");
        assert_eq!(gui.main_skill, "records/skills/grenado.dbr");
        assert_eq!(gui.character_name, "Carlos");
        assert!(gui.build.is_some());
        assert!(gui.status.contains("Imported Carlos"));
    }

    #[test]
    fn background_import_error_is_visible_without_losing_input_paths() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(Err(anyhow::anyhow!("bad player save")))
            .unwrap();
        let mut gui = Gui::default();
        gui.save_path = "/owned/player.gdc".into();
        gui.main_skill = "grenado".into();
        gui.background = Some(BackgroundTask::Importing(receiver));
        gui.state = RunState::Loading;

        gui.poll_background();

        assert!(gui.background.is_none());
        assert_eq!(gui.state, RunState::Error);
        assert_eq!(gui.save_path, "/owned/player.gdc");
        assert_eq!(gui.main_skill, "grenado");
        assert!(gui.error.as_deref().unwrap().contains("bad player save"));
    }

    #[test]
    fn selector_and_budget_inputs_are_validated_before_start() {
        assert_eq!(parse_u64("50", "budget").unwrap(), 50);
        assert!(parse_u64("", "budget").is_err());
        assert!(parse_u64("-1", "budget").is_err());
        assert_eq!(parse_opt_u32("3", "changes").unwrap(), Some(3));
        assert_eq!(parse_lock("Ring:2").unwrap().count, 2);
        assert_eq!(parse_lock("Head").unwrap().fragment, "Head");
    }

    #[test]
    fn context_invalidation_discards_old_result_context() {
        let mut gui = Gui::default();
        gui.build = Some(Build::default());
        gui.character_name = "Old character".into();
        gui.source_metadata = Some(serde_json::json!({"fingerprint": "old"}));
        gui.last_request_metadata = Some(serde_json::json!({"encounter": "old"}));
        gui.selected = Some(2);
        gui.progress = Some(gd_app::ProductTelemetry {
            phase: "search".into(),
            search_evals: 3,
            total_evaluator_requests: 4,
            evals: 3,
            chains_completed: 1,
            chains_total: 5,
        });
        gui.state = RunState::Complete;
        gui.status = "old result".into();
        gui.error = Some("old error".into());

        gui.invalidate_context();

        assert!(gui.build.is_none());
        assert!(gui.source_metadata.is_none());
        assert!(gui.last_request_metadata.is_none());
        assert!(gui.progress.is_none());
        assert!(gui.result.is_none());
        assert!(gui.selected.is_none());
        assert!(gui.character_name.is_empty());
        assert_eq!(gui.state, RunState::Empty);
        assert!(gui.status.is_empty());
        assert!(gui.error.is_none());
    }

    #[test]
    fn freezing_a_slot_pins_every_gear_and_addon_layer() {
        let mut policy = UserPolicy::default();
        freeze_slot(&mut policy, "Ring1");
        let slot = policy.gear.slots.get("Ring1").unwrap();
        assert_eq!(slot.base, SlotBaseState::Frozen);
        assert_eq!(slot.prefix, SlotPartState::Frozen);
        assert_eq!(slot.suffix, SlotPartState::Frozen);
        assert_eq!(slot.ascended, SlotPartState::Frozen);
        assert_eq!(slot.relic_bonus, SlotPartState::Frozen);
        assert_eq!(policy.components.frozen, vec!["Ring1"]);
        assert_eq!(policy.augments.frozen, vec!["Ring1"]);
    }

    #[test]
    fn selectors_preserve_shared_cli_subsystem_derivation() {
        let selected = selector_subsystems(Some("base:Head,component:Ring1,devotions"))
            .unwrap()
            .unwrap();
        assert!(selected.contains(&Subsystem::Gear));
        assert!(selected.contains(&Subsystem::Components));
        assert!(selected.contains(&Subsystem::Devotions));
        assert_eq!(selector_subsystems(None).unwrap(), None);
        assert!(selector_subsystems(Some("loot")).is_err());
    }

    #[test]
    fn owned_and_hypothetical_roll_modes_are_coupled() {
        assert!(roll_mode_matches_sources(true, true));
        assert!(roll_mode_matches_sources(false, false));
        assert!(!roll_mode_matches_sources(true, false));
        assert!(!roll_mode_matches_sources(false, true));
    }

    #[test]
    fn plot_point_tolerance_rejects_distant_clicks() {
        let points = [(100.0, 10.0), (200.0, 20.0)];
        assert_eq!(nearest_plot_point(&points, 101.0, 10.1), Some(0));
        assert!(nearest_plot_point(&points, 160.0, 16.0).is_none());
    }

    fn fixture_gui() -> Gui {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::devotions::DevotionDb;
        use gd_model::skills::ClassTree;
        use gd_model::store::Store;

        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/acceptance/m33-ascended-live-baseline.json"
        ))
        .unwrap();
        let skill_path = fixture["main_skill"].as_str().unwrap().to_string();
        let mut vocab = gd_model::vocab::StatVocab::new();
        let store = Store {
            records: std::collections::HashMap::new(),
            tags: std::collections::HashMap::new(),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let record = Record {
            path: skill_path.clone(),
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
                    values: vec![FieldValue::Float(10.0)],
                },
                Field {
                    name: "offensivePhysicalMax".into(),
                    values: vec![FieldValue::Float(20.0)],
                },
            ],
        };
        let skill = gd_model::skills::parse_skill(&record, &store, &mut vocab);
        let model = gd_app::LoadedModel {
            store,
            vocab,
            trees: vec![
                ClassTree {
                    id: 2,
                    name: "Fixture class".into(),
                    mastery: skill.clone(),
                    skills: vec![skill.clone()],
                },
                ClassTree {
                    id: 5,
                    name: "Fixture class two".into(),
                    mastery: skill,
                    skills: Vec::new(),
                },
            ],
            items: Default::default(),
            devotions: DevotionDb {
                constellations: Default::default(),
                names: Default::default(),
                star_stats: Default::default(),
                affinity: Default::default(),
                procs: Default::default(),
            },
        };
        let mut build = Build::default();
        build.level = fixture["level"].as_u64().unwrap() as u32;
        build.classes = [
            fixture["classes"][0].as_u64().unwrap() as u8,
            fixture["classes"][1].as_u64().unwrap() as u8,
        ];
        build.main_skill = Some(skill_path.clone());
        let mut gui = Gui::default();
        gui.app = Some(Application::new(model));
        gui.build = Some(build);
        gui.main_skill = skill_path;
        gui.selector_text = "base:Head,component:Ring1".into();
        gui.locked_slots = vec!["Head".into()];
        gui.budget_gear = "2".into();
        gui.budget_ascended = "3".into();
        gui.budget_constellations = "4".into();
        gui.budget_buttons = "5".into();
        gui
    }

    #[test]
    fn fixture_request_preserves_shared_policy_mapping() {
        let gui = fixture_gui();
        let request = gui.request().unwrap();
        assert_eq!(request.only.as_deref(), Some("base:Head,component:Ring1"));
        let subsystems = request.improve_subsystems.unwrap();
        assert!(subsystems.contains(&Subsystem::Gear));
        assert!(subsystems.contains(&Subsystem::Components));
        assert_eq!(request.policy.change_budgets.max_gear_base_changes, Some(2));
        assert_eq!(request.policy.change_budgets.max_ascended_changes, Some(3));
        assert_eq!(
            request.policy.change_budgets.max_constellations_different,
            Some(4)
        );
        assert_eq!(request.policy.change_budgets.max_added_buttons, Some(5));
        let slot = request.policy.gear.slots.get("Head").unwrap();
        assert_eq!(slot.base, SlotBaseState::Frozen);
        assert_eq!(request.policy.components.frozen, vec!["Head"]);
        assert_eq!(request.policy.augments.frozen, vec!["Head"]);
    }

    #[test]
    fn selector_warning_explains_that_frozen_locks_win() {
        let warning = frozen_selector_warning(Some("base:Head,component:Ring1"), &["Head".into()])
            .unwrap()
            .unwrap();
        assert!(warning.contains("Frozen locks win"));
    }

    #[test]
    fn start_and_poll_cancellation_keeps_only_verified_baseline_state() {
        let mut gui = fixture_gui();
        gui.selector_text.clear();
        gui.locked_slots.clear();
        gui.budget = "100".into();
        gui.timeout = "5".into();
        gui.start();
        assert_eq!(gui.state, RunState::Running);
        if let Some(operation) = &gui.operation {
            operation.cancel();
        }
        while gui.operation.is_some() {
            gui.poll_operation();
            std::thread::yield_now();
        }
        assert_eq!(gui.state, RunState::Canceled);
        assert!(
            gui.result
                .as_ref()
                .is_some_and(|result| { result.alternatives.is_empty() && result.file.is_none() })
        );
        assert!(gui.selected.is_none());
    }
}
