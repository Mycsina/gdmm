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

mod settings;
use settings::Settings;

const WIDE_BREAKPOINT: f32 = 1050.0;
const PARTS: [MutablePart; 7] = [
    MutablePart::Base,
    MutablePart::Prefix,
    MutablePart::Suffix,
    MutablePart::Ascended,
    MutablePart::Components,
    MutablePart::Augments,
    MutablePart::RelicBonus,
];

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Configuration,
    Search,
    Results,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopePreset {
    Everything,
    GearAddons,
    Addons,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScopeMatrix {
    non_slot: [bool; 3], // skills, devotions, attributes
    cells: Vec<[bool; 7]>,
}

impl ScopeMatrix {
    fn preset(preset: ScopePreset) -> Self {
        let mut value = Self {
            non_slot: [false; 3],
            cells: vec![[false; 7]; SLOTS.len()],
        };
        match preset {
            ScopePreset::Everything => {
                value.non_slot.fill(true);
                for row in &mut value.cells {
                    row.fill(true);
                }
            }
            ScopePreset::GearAddons => {
                for row in &mut value.cells {
                    row.fill(true);
                }
            }
            ScopePreset::Addons => {
                for row in &mut value.cells {
                    row[4] = true;
                    row[5] = true;
                }
            }
            ScopePreset::Clear => {}
        }
        for (index, slot) in SLOTS.iter().enumerate() {
            if slot.name() != "Relic" {
                value.cells[index][6] = false;
            }
        }
        value
    }

    fn canonical(&self) -> Option<String> {
        let mut selectors = Vec::new();
        for (enabled, name) in self
            .non_slot
            .iter()
            .zip(["skills", "devotions", "attributes"])
        {
            if *enabled {
                selectors.push(name.to_string());
            }
        }
        for (part_index, part) in PARTS.iter().enumerate() {
            for (slot_index, slot) in SLOTS.iter().enumerate() {
                if *part == MutablePart::RelicBonus && slot.name() != "Relic" {
                    continue;
                }
                if self.cells[slot_index][part_index] {
                    selectors.push(format!("{}:{}", part.name(), slot.name()));
                }
            }
        }
        (!selectors.is_empty()).then(|| selectors.join(","))
    }

    fn parse(raw: &str) -> Result<Self> {
        let parsed = parse_only_selectors(raw).map_err(|error| anyhow::anyhow!(error))?;
        let mut value = Self::preset(ScopePreset::Clear);
        for (index, part) in [
            MutablePart::Skills,
            MutablePart::Devotions,
            MutablePart::Attributes,
        ]
        .iter()
        .enumerate()
        {
            value.non_slot[index] = parsed.has_global_part(*part);
        }
        for (part_index, part) in PARTS.iter().enumerate() {
            for (slot_index, slot) in SLOTS.iter().enumerate() {
                if *part == MutablePart::RelicBonus && slot.name() != "Relic" {
                    continue;
                }
                value.cells[slot_index][part_index] =
                    parsed.has_global_part(*part) || parsed.has_part(*part, Some(*slot));
            }
        }
        Ok(value)
    }

    fn summary(&self, locked_slots: &[String]) -> String {
        let systems = self
            .non_slot
            .iter()
            .zip(["skills", "devotions", "attributes"])
            .filter_map(|(enabled, name)| enabled.then_some(name))
            .collect::<Vec<_>>();
        let editable = self
            .cells
            .iter()
            .zip(SLOTS)
            .filter(|(_, slot)| !locked_slots.iter().any(|name| name == slot.name()))
            .map(|(row, _)| row.iter().filter(|enabled| **enabled).count())
            .sum::<usize>();
        let systems = if systems.is_empty() {
            "no non-equipment systems".to_string()
        } else {
            systems.join(", ")
        };
        format!(
            "May change {systems} and {editable} equipment layers; {} whole-slot locks override scope.",
            locked_slots.len()
        )
    }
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
    page: Page,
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
    selector_error: Option<String>,
    scope: ScopeMatrix,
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
    settings_dirty: bool,
}

impl Default for Gui {
    fn default() -> Self {
        let mut gui = Self {
            encounter: "sustained-boss".into(),
            budget: "500".into(),
            timeout: "60".into(),
            ..Self::empty()
        };
        gui.sync_selector_from_scope();
        gui
    }
}

impl Gui {
    fn empty() -> Self {
        Self {
            page: Page::Configuration,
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
            selector_error: None,
            scope: ScopeMatrix::preset(ScopePreset::Everything),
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
            settings_dirty: false,
        }
    }

    fn from_settings(settings: Settings) -> Self {
        let mut gui = Self {
            game_dir: settings.game_dir,
            save_path: settings.save_path,
            transfer_path: settings.transfer_path,
            gdia_path: settings.gdia_path,
            envelope_path: settings.envelope_path,
            owned_sources: settings.owned_sources,
            imported_rolls: settings.owned_sources,
            ..Self::default()
        };
        gui.sync_selector_from_scope();
        gui
    }

    fn settings(&self) -> Settings {
        Settings {
            game_dir: self.game_dir.clone(),
            save_path: self.save_path.clone(),
            transfer_path: self.transfer_path.clone(),
            gdia_path: self.gdia_path.clone(),
            envelope_path: self.envelope_path.clone(),
            owned_sources: self.owned_sources,
        }
    }

    fn sync_selector_from_scope(&mut self) {
        self.selector_text = self.scope.canonical().unwrap_or_default();
        self.selector_error = None;
    }

    fn apply_selector_text(&mut self) {
        match ScopeMatrix::parse(self.selector_text.trim()) {
            Ok(scope) => {
                self.scope = scope;
                self.sync_selector_from_scope();
            }
            Err(error) => self.selector_error = Some(error.to_string()),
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
                    self.page = Page::Search;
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
        let raw_only = self.selector_text.trim();
        if raw_only.is_empty() {
            bail!("select at least one allowed change before searching");
        }
        parse_only_selectors(raw_only).map_err(|error| {
            anyhow::anyhow!("fix the advanced selector before searching: {error}")
        })?;
        let only = Some(raw_only.to_string());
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
        let request_metadata = serde_json::json!({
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
        });
        match app.start_product_improve(request) {
            Ok(operation) => {
                self.operation = Some(operation);
                self.last_request_metadata = Some(request_metadata);
                self.progress = None;
                self.state = RunState::Running;
                self.error = None;
                self.status = "Searching the five bounded preferences…".into();
            }
            Err(error) => {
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
                    if self.state == RunState::Complete {
                        self.selected = result
                            .named_recommendations
                            .iter()
                            .find(|(name, _)| name.to_ascii_lowercase().contains("balanced"))
                            .and_then(|(_, chosen)| {
                                result.alternatives.iter().position(|candidate| {
                                    candidate.identity_hash == chosen.identity_hash
                                })
                            })
                            .or_else(|| (!result.alternatives.is_empty()).then_some(0));
                        self.page = Page::Results;
                    }
                    self.result = Some(result);
                }
                Err(error) => self.set_error(format!("Search failed: {error:#}")),
            }
        }
    }

    fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.state = RunState::Error;
        self.status = if self.result.is_some() {
            "The previous completed result is still available.".into()
        } else {
            "No result was created.".into()
        };
    }

    fn draw_navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("gdmm");
            ui.add_space(16.0);
            ui.selectable_value(&mut self.page, Page::Configuration, "Configuration");
            let search = ui.add_enabled(
                self.build.is_some(),
                egui::SelectableLabel::new(self.page == Page::Search, "Search"),
            );
            if search.clicked() {
                self.page = Page::Search;
            }
            if self.build.is_none() {
                search.on_disabled_hover_text("Import a character in Configuration first.");
            }
            let results = ui.add_enabled(
                self.result.is_some(),
                egui::SelectableLabel::new(self.page == Page::Results, "Results"),
            );
            if results.clicked() {
                self.page = Page::Results;
            }
            if self.result.is_none() {
                results.on_disabled_hover_text("Run an improvement search first.");
            }
            if self.background.is_some() || self.operation.is_some() {
                ui.add_space(12.0);
                ui.spinner();
                ui.label(&self.status);
            }
        });
    }

    fn path_row(
        ui: &mut egui::Ui,
        label: &str,
        value: &mut String,
        folder: bool,
        filter: &'static str,
    ) -> bool {
        let mut changed = false;
        ui.label(label);
        ui.horizontal(|ui| {
            let field_width = (ui.available_width() - 90.0).max(120.0);
            changed |= ui
                .add(egui::TextEdit::singleline(value).desired_width(field_width))
                .changed();
            if ui.button("Browse…").clicked() {
                let selected = if folder {
                    let mut dialog = rfd::FileDialog::new();
                    if !value.is_empty() {
                        dialog = dialog
                            .set_directory(Path::new(value).parent().unwrap_or(Path::new(value)));
                    }
                    dialog.pick_folder()
                } else {
                    let mut dialog = rfd::FileDialog::new().add_filter(filter, &[filter]);
                    if !value.is_empty() {
                        dialog = dialog
                            .set_directory(Path::new(value).parent().unwrap_or(Path::new(value)));
                    }
                    dialog.pick_file()
                };
                if let Some(path) = selected {
                    *value = path.display().to_string();
                    changed = true;
                }
            }
        });
        changed
    }

    fn draw_configuration(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        ui.heading("Configuration");
        ui.label(
            "Set up local game, character, and inventory paths. These paths are saved on this Mac.",
        );
        ui.add_space(8.0);
        let idle = self.operation.is_none() && self.background.is_none();
        ui.add_enabled_ui(idle, |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Grim Dawn data");
                self.settings_dirty |= Self::path_row(ui, "Game data folder", &mut self.game_dir, true, "");
                ui.horizontal(|ui| {
                    if ui.button("Load data").clicked() {
                        self.load_model();
                    }
                    ui.label(if self.app.is_some() { "Loaded" } else { "Not loaded" });
                });
            });
            ui.add_space(8.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Character");
                self.settings_dirty |= Self::path_row(ui, "Character save (player.gdc)", &mut self.save_path, false, "gdc");
                ui.label("Main skill");
                ui.horizontal(|ui| {
                    let field_width = (ui.available_width() - 130.0).max(120.0);
                    ui.add(egui::TextEdit::singleline(&mut self.main_skill).desired_width(field_width));
                    if ui.button("Import character").clicked() {
                        self.import_character();
                    }
                });
                ui.small("The imported build resolves the skill. This field is not saved as a preference.");
                if !self.character_name.is_empty() {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, format!("Imported: {}", self.character_name));
                }
            });
            ui.add_space(8.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Inventory used for recommendations");
                ui.label("Item source");
                ui.horizontal_wrapped(|ui| {
                    if ui.radio_value(&mut self.owned_sources, false, "Any legal item").changed() {
                        self.imported_rolls = false;
                        self.settings_dirty = true;
                    }
                    if ui.radio_value(&mut self.owned_sources, true, "Items I own").changed() {
                        self.imported_rolls = true;
                        self.settings_dirty = true;
                    }
                });
                ui.small(if self.owned_sources {
                    "Uses exact imported rolls from every configured physical source."
                } else {
                    "Uses hypothetical legal items with nominal rolls."
                });
                if self.owned_sources {
                    self.settings_dirty |= Self::path_row(ui, "Transfer stash", &mut self.transfer_path, false, "gst");
                    self.settings_dirty |= Self::path_row(ui, "GD Item Assistant export", &mut self.gdia_path, false, "json");
                    self.settings_dirty |= Self::path_row(ui, "Inventory envelope", &mut self.envelope_path, false, "json");
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(self.settings_dirty, egui::Button::new("Save settings")).clicked() {
                    if let Some(storage) = frame.storage_mut() {
                        self.settings().store(storage);
                        self.settings_dirty = false;
                        self.status = "Settings saved.".into();
                    } else {
                        self.set_error("Native settings storage is unavailable.".into());
                    }
                }
                ui.label(if self.settings_dirty { "Unsaved changes" } else { "Saved" });
            });
        });
        if !idle {
            ui.small("Configuration is locked until the current background operation finishes.");
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        } else if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if let Some(source) = &self.source_metadata {
            egui::CollapsingHeader::new("Technical details")
                .default_open(false)
                .show(ui, |ui| {
                    ui.monospace(serde_json::to_string_pretty(source).unwrap_or_default())
                });
        }
    }

    fn apply_preset(&mut self, preset: ScopePreset) {
        self.scope = ScopeMatrix::preset(preset);
        self.sync_selector_from_scope();
    }

    fn draw_encounter(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Encounter");
            self.ensure_scenario();
            ui.label("Selected encounter");
            egui::ComboBox::from_id_salt("encounter")
                .selected_text(pretty_scenario(&self.encounter))
                .show_ui(ui, |ui| {
                    for scenario in SCENARIOS {
                        ui.selectable_value(
                            &mut self.encounter,
                            scenario.to_string(),
                            pretty_scenario(scenario),
                        );
                    }
                });
            ui.label("Minimum survival (seconds, optional)");
            ui.text_edit_singleline(&mut self.floor);
            ui.label("Difficulty");
            egui::ComboBox::from_id_salt("difficulty")
                .selected_text(["Ascendant", "Ultimate", "Elite", "Normal"][self.difficulty.min(3)])
                .show_ui(ui, |ui| {
                    for (index, label) in ["Ascendant", "Ultimate", "Elite", "Normal"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.difficulty, index, *label);
                    }
                });
            egui::CollapsingHeader::new("Advanced encounter settings").show(ui, |ui| {
                ui.label("Scenario aggregation");
                egui::ComboBox::from_id_salt("aggregation")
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
                ui.small("Execution uses the shared practical profile.");
            });
        });
    }

    fn draw_scope(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Allowed changes");
            ui.label("Presets");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Everything").clicked() {
                    self.apply_preset(ScopePreset::Everything);
                }
                if ui.button("Gear + add-ons").clicked() {
                    self.apply_preset(ScopePreset::GearAddons);
                }
                if ui.button("Add-ons only").clicked() {
                    self.apply_preset(ScopePreset::Addons);
                }
                if ui.button("Clear").clicked() {
                    self.apply_preset(ScopePreset::Clear);
                }
            });
            ui.label("Character systems");
            ui.horizontal_wrapped(|ui| {
                let mut changed = false;
                changed |= ui.checkbox(&mut self.scope.non_slot[0], "Skills").changed();
                changed |= ui
                    .checkbox(&mut self.scope.non_slot[1], "Devotions")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.scope.non_slot[2], "Attributes")
                    .changed();
                if changed {
                    self.sync_selector_from_scope();
                }
            });
        });
    }

    fn draw_matrix(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Equipment locks and editable layers");
            ui.horizontal(|ui| {
                if ui.button("Lock all slots").clicked() {
                    self.locked_slots = SLOTS.iter().map(|slot| slot.name().to_string()).collect();
                }
                if ui.button("Unlock all slots").clicked() {
                    self.locked_slots.clear();
                }
            });
            egui::ScrollArea::horizontal().id_salt("scope_matrix_scroll").show(ui, |ui| {
                egui::Grid::new("scope_matrix").striped(true).show(ui, |ui| {
                    for label in ["Slot", "Lock", "Base", "Prefix", "Suffix", "Ascended", "Component", "Augment", "Relic bonus"] {
                        ui.strong(label);
                    }
                    ui.end_row();
                    let mut matrix_changed = false;
                    for (slot_index, slot) in SLOTS.iter().enumerate() {
                        ui.label(pretty_slot(slot.name()));
                        let mut locked = self.locked_slots.iter().any(|name| name == slot.name());
                        if ui.checkbox(&mut locked, "Locked").changed() {
                            if locked {
                                self.locked_slots.push(slot.name().to_string());
                            } else {
                                self.locked_slots.retain(|name| name != slot.name());
                            }
                        }
                        for part_index in 0..PARTS.len() {
                            let applicable = part_index != 6 || slot.name() == "Relic";
                            ui.add_enabled_ui(!locked && applicable, |ui| {
                                matrix_changed |= ui.checkbox(&mut self.scope.cells[slot_index][part_index], "").changed();
                            });
                        }
                        ui.end_row();
                    }
                    if matrix_changed { self.sync_selector_from_scope(); }
                });
            });
            ui.small("Checked layers may change. A whole-slot lock overrides every checked layer in that row.");
        });
    }

    fn draw_advanced_search(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Advanced selectors and item locks").show(ui, |ui| {
            ui.label("Canonical selectors");
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.selector_text)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    match ScopeMatrix::parse(self.selector_text.trim()) {
                        Ok(scope) => {
                            self.scope = scope;
                            self.selector_error = None;
                        }
                        Err(error) => self.selector_error = Some(error.to_string()),
                    }
                }
                if ui.button("Apply").clicked() {
                    self.apply_selector_text();
                }
            });
            ui.small(
                "Examples: base:Head, component:Ring1, skills. Invalid text cannot start a search.",
            );
            if let Some(error) = &self.selector_error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            if let Ok(Some(warning)) = frozen_selector_warning(
                (!self.selector_text.trim().is_empty()).then_some(self.selector_text.trim()),
                &self.locked_slots,
            ) {
                ui.colored_label(egui::Color32::YELLOW, warning);
            }
            ui.label("Required item fragments");
            ui.text_edit_singleline(&mut self.lock_fragments);
            ui.small("Use fragment or fragment:count, separated by commas.");
        });
        egui::CollapsingHeader::new("Change limits").show(ui, |ui| {
            ui.small("Leave a maximum blank for no limit.");
            egui::Grid::new("change_budgets")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Change type");
                    ui.strong("Maximum");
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
        });
        egui::CollapsingHeader::new("Search effort").show(ui, |ui| {
            ui.label("Preset");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Quick").clicked() {
                    self.budget = "500".into();
                    self.timeout = "60".into();
                }
                if ui.button("Thorough").clicked() {
                    self.budget = "5000".into();
                    self.timeout = "600".into();
                }
            });
            ui.label("Evaluation budget");
            ui.text_edit_singleline(&mut self.budget);
            ui.label("Timeout (seconds)");
            ui.text_edit_singleline(&mut self.timeout);
        });
    }

    fn draw_search_summary(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Search summary");
            ui.label(format!("Character: {}", self.character_name));
            ui.label(if self.owned_sources {
                "Source: items I own"
            } else {
                "Source: any legal item"
            });
            ui.label(format!("Encounter: {}", pretty_scenario(&self.encounter)));
            ui.separator();
            ui.label(self.scope.summary(&self.locked_slots));
            if !self.lock_fragments.trim().is_empty() {
                ui.label("Required item locks are also active.");
            }
            ui.add_space(8.0);
            if self.operation.is_some() {
                if ui.button("Cancel search").clicked() {
                    if let Some(operation) = &self.operation {
                        operation.cancel();
                    }
                    self.status =
                        "Cancellation requested; finishing the current search boundary…".into();
                }
            } else if ui
                .add_enabled(
                    self.selector_error.is_none() && self.scope.canonical().is_some(),
                    egui::Button::new("Run improvement search"),
                )
                .clicked()
            {
                self.start();
            }
            if self.scope.canonical().is_none() {
                ui.colored_label(egui::Color32::YELLOW, "Select at least one allowed change.");
            }
            if let Some(progress) = &self.progress {
                let fraction = if progress.chains_total == 0 {
                    0.0
                } else {
                    progress.chains_completed as f32 / progress.chains_total as f32
                };
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                ui.label(format!(
                    "{} · {} search evaluations · {} total evaluator requests",
                    progress.phase, progress.search_evals, progress.total_evaluator_requests
                ));
            }
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            if !self.status.is_empty() {
                ui.label(&self.status);
            }
            ui.small(
                "This is a bounded five-preference search. It does not claim a global optimum.",
            );
        });
    }

    fn draw_search(&mut self, ui: &mut egui::Ui, wide: bool) {
        if self.build.is_none() {
            ui.heading("Search");
            ui.label("Import a character in Configuration before setting search constraints.");
            if ui.button("Open Configuration").clicked() {
                self.page = Page::Configuration;
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Improve this character");
            ui.label(format!(
                "{} · {}",
                self.character_name,
                if self.owned_sources {
                    "owned items"
                } else {
                    "hypothetical items"
                }
            ));
            if ui.button("Change character…").clicked() {
                self.page = Page::Configuration;
            }
        });
        ui.add_space(8.0);
        let idle = self.operation.is_none();
        ui.add_enabled_ui(idle, |ui| {
            if wide {
                ui.columns(2, |columns| {
                    self.draw_encounter(&mut columns[0]);
                    columns[0].add_space(8.0);
                    self.draw_scope(&mut columns[0]);
                    columns[0].add_space(8.0);
                    self.draw_advanced_search(&mut columns[0]);
                    self.draw_matrix(&mut columns[1]);
                    columns[1].add_space(8.0);
                    self.draw_search_summary(&mut columns[1]);
                });
            } else {
                self.draw_encounter(ui);
                ui.add_space(8.0);
                self.draw_scope(ui);
                ui.add_space(8.0);
                self.draw_matrix(ui);
                ui.add_space(8.0);
                self.draw_advanced_search(ui);
                ui.add_space(8.0);
                self.draw_search_summary(ui);
            }
        });
        if !idle {
            self.draw_search_summary(ui);
        }
    }

    fn select_identity(&mut self, identity: u64) {
        if let Some(result) = &self.result {
            self.selected = result
                .alternatives
                .iter()
                .position(|candidate| candidate.identity_hash == identity);
        }
    }

    fn draw_recommendations(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let baseline = result.baseline.metrics.clone();
        let selected_identity = self
            .selected
            .and_then(|index| result.alternatives.get(index))
            .map(|candidate| candidate.identity_hash);
        let cards = result
            .named_recommendations
            .iter()
            .map(|(name, alternative)| {
                (
                    name.clone(),
                    alternative.identity_hash,
                    alternative.inspection.metrics.clone(),
                )
            })
            .collect::<Vec<_>>();
        ui.horizontal_wrapped(|ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.strong("Baseline");
                ui.label(format!("{:.0} DPS", baseline.practical_dps));
                ui.label(format!(
                    "{:.1}s survival",
                    baseline.selected_encounter_survival
                ));
            });
            for (name, identity, metrics) in cards {
                let selected = selected_identity == Some(identity);
                if ui
                    .selectable_label(
                        selected,
                        format!(
                            "{}\n{:.0} DPS\n{:.1}s survival",
                            pretty_recommendation(&name),
                            metrics.practical_dps,
                            metrics.selected_encounter_survival
                        ),
                    )
                    .clicked()
                {
                    self.select_identity(identity);
                }
            }
        });
    }

    fn draw_plot_and_choices(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let baseline_point = [
            result.baseline.metrics.practical_dps as f64,
            result.baseline.metrics.selected_encounter_survival as f64,
        ];
        let alternative_points = result
            .alternatives
            .iter()
            .enumerate()
            .filter(|(index, _)| self.selected != Some(*index))
            .map(|(_, candidate)| {
                [
                    candidate.inspection.metrics.practical_dps as f64,
                    candidate.inspection.metrics.selected_encounter_survival as f64,
                ]
            })
            .collect::<Vec<_>>();
        let selected_point = self
            .selected
            .and_then(|index| result.alternatives.get(index))
            .map(|candidate| {
                [
                    candidate.inspection.metrics.practical_dps as f64,
                    candidate.inspection.metrics.selected_encounter_survival as f64,
                ]
            });
        let plot_response = Plot::new("damage_survival")
            .legend(Legend::default())
            .x_axis_label("Practical DPS")
            .y_axis_label(format!(
                "{} survival (seconds)",
                pretty_scenario(&result.product_assumptions.encounter)
            ))
            .height(360.0)
            .show(ui, |plot_ui| {
                plot_ui.points(
                    Points::new(vec![baseline_point])
                        .name("Baseline")
                        .color(egui::Color32::WHITE)
                        .radius(7.0),
                );
                if !alternative_points.is_empty() {
                    plot_ui.points(
                        Points::new(alternative_points)
                            .name("Alternatives")
                            .color(egui::Color32::from_rgb(80, 180, 255))
                            .radius(5.0),
                    );
                }
                if let Some(point) = selected_point {
                    plot_ui.points(
                        Points::new(vec![point])
                            .name("Selected")
                            .color(egui::Color32::YELLOW)
                            .radius(8.0),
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
        ui.heading("All retained alternatives");
        egui::Grid::new("alternatives_table")
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Build");
                ui.strong("Practical DPS");
                ui.strong("Survival");
                ui.end_row();
                for (index, alternative) in result.alternatives.iter().enumerate() {
                    if ui
                        .selectable_label(
                            self.selected == Some(index),
                            format!("Alternative {}", index + 1),
                        )
                        .clicked()
                    {
                        self.selected = Some(index);
                    }
                    ui.label(format!(
                        "{:.0}",
                        alternative.inspection.metrics.practical_dps
                    ));
                    ui.label(format!(
                        "{:.1}s",
                        alternative.inspection.metrics.selected_encounter_survival
                    ));
                    ui.end_row();
                }
            });
    }

    fn draw_inspection(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let Some(index) = self.selected else {
            ui.heading("Inspect a build");
            ui.label("Select a recommendation, plot point, or table row.");
            return;
        };
        let Some(alternative) = result.alternatives.get(index) else {
            return;
        };
        ui.heading(format!("Alternative {}", index + 1));
        ui.horizontal_wrapped(|ui| {
            metric_card(
                ui,
                "Practical DPS",
                alternative.inspection.metrics.practical_dps,
                alternative.inspection.metrics.practical_dps
                    - result.baseline.metrics.practical_dps,
                "",
            );
            metric_card(
                ui,
                "Survival",
                alternative.inspection.metrics.selected_encounter_survival,
                alternative.inspection.metrics.selected_encounter_survival
                    - result.baseline.metrics.selected_encounter_survival,
                "s",
            );
        });
        ui.separator();
        ui.heading("Required changes");
        let structural = &alternative.delta.structural;
        structural_change_group(ui, "Gear", &structural.gear_base);
        structural_change_group(ui, "Affixes and Ascended bonuses", &structural.gear_affixes);
        structural_change_group(ui, "Components", &structural.components);
        structural_change_group(ui, "Augments", &structural.augments);
        structural_change_group(ui, "Skills", &structural.skills);
        structural_change_group(ui, "Devotions", &structural.devotions);
        structural_change_group(ui, "Attributes", &structural.attributes);
        if structural.rotation.changed {
            ui.label("• Rotation configuration changes");
        }
        ui.heading("Burst tolerance and recovery");
        if let Some(primary) = alternative
            .inspection
            .survival
            .outcomes
            .iter()
            .find(|outcome| outcome.scenario == result.product_assumptions.encounter)
        {
            egui::Grid::new("primary_survival").show(ui, |ui| {
                ui.label("No-sustain tolerance");
                ui.strong(format!("{:.1}s", primary.time_to_death_seconds));
                ui.end_row();
                ui.label("With-sustain tolerance");
                ui.strong(format!("{:.1}s", primary.time_to_death_sustain_seconds));
                ui.end_row();
                ui.label("Sustain per second");
                ui.strong(format!("{:.1}", primary.sustain_per_sec));
                ui.end_row();
                ui.label("Burst window");
                ui.strong(format!("{:.1}s", primary.burst_window_seconds));
                ui.end_row();
            });
        }
        let energy = &alternative.inspection.constraint.energy;
        ui.label(format!(
            "Energy recovery: {:.1}s · cost {:.1}/s · sustained feasible: {}",
            energy.recovery_seconds, energy.sustained_cost_per_sec, energy.sustained_feasible
        ));
        ui.heading("Confidence");
        let confidence = alternative.inspection.confidence.relative();
        let confidence_color = if confidence.is_blocking() {
            egui::Color32::LIGHT_RED
        } else if confidence.is_flagged() {
            egui::Color32::YELLOW
        } else {
            egui::Color32::LIGHT_GREEN
        };
        ui.colored_label(
            confidence_color,
            format!("Baseline-relative: {}", confidence.label()),
        );
        ui.label(alternative.inspection.confidence.render());
        egui::CollapsingHeader::new("All encounter scenarios").show(ui, |ui| {
            egui::Grid::new("scenario_details")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Scenario");
                    ui.strong("No sustain");
                    ui.strong("With sustain");
                    ui.strong("Burst");
                    ui.end_row();
                    for outcome in &alternative.inspection.survival.outcomes {
                        ui.label(pretty_scenario(&outcome.scenario));
                        ui.label(format!("{:.1}s", outcome.time_to_death_seconds));
                        ui.label(format!("{:.1}s", outcome.time_to_death_sustain_seconds));
                        ui.label(if outcome.burst_survived {
                            "Survives"
                        } else {
                            "Fails"
                        });
                        ui.end_row();
                    }
                });
        });
        egui::CollapsingHeader::new("Technical details").show(ui, |ui| {
            ui.label(format!(
                "Identity {:016x}; build {:016x}",
                alternative.identity_hash, alternative.inspection.canonical_build_hash
            ));
            ui.monospace(
                serde_json::to_string_pretty(&alternative.inspection.provenance)
                    .unwrap_or_default(),
            );
            ui.label(format!(
                "Roll mode: {:?}",
                result.product_assumptions.roll_mode
            ));
            ui.label(format!(
                "Source fingerprints: {:?}",
                result.product_assumptions.source_fingerprints
            ));
        });
    }

    fn draw_results(&mut self, ui: &mut egui::Ui, wide: bool) {
        if self.result.is_none() {
            ui.heading("Results");
            ui.label("Run an improvement search to compare alternatives.");
            if ui.button("Open Search").clicked() {
                self.page = Page::Search;
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Damage–survival alternatives");
            if ui
                .add_enabled(
                    self.selected.is_some(),
                    egui::Button::new("Save selected build…"),
                )
                .on_disabled_hover_text("Select an alternative first.")
                .clicked()
            {
                self.save_selected_build();
            }
            if ui.button("Save complete front…").clicked() {
                self.save_front();
            }
        });
        if !self.result_matches_current_inputs() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "These results use previous search settings. Run Search again to refresh them.",
            );
        }
        self.draw_recommendations(ui);
        ui.add_space(8.0);
        if wide {
            ui.columns(2, |columns| {
                self.draw_plot_and_choices(&mut columns[0]);
                self.draw_inspection(&mut columns[1]);
            });
        } else {
            self.draw_plot_and_choices(ui);
            ui.separator();
            self.draw_inspection(ui);
        }
    }

    fn result_matches_current_inputs(&self) -> bool {
        let (Some(result), Some(metadata)) = (&self.result, &self.last_request_metadata) else {
            return false;
        };
        let difficulty = match self.difficulty {
            0 => gd_evaluator::quality::Difficulty::Ascendant,
            1 => gd_evaluator::quality::Difficulty::Ultimate,
            2 => gd_evaluator::quality::Difficulty::Elite,
            _ => gd_evaluator::quality::Difficulty::Normal,
        };
        let aggregation = match self.aggregation {
            0 => gd_evaluator::ensemble::Aggregation::WorstProfile,
            1 => gd_evaluator::ensemble::Aggregation::WeightedAverage,
            2 => gd_evaluator::ensemble::Aggregation::GeometricMean,
            3 => gd_evaluator::ensemble::Aggregation::Cvar20,
            _ => gd_evaluator::ensemble::Aggregation::PrimaryWithFloor,
        };
        let selector_matches = metadata
            .get("selectors")
            .and_then(serde_json::Value::as_str)
            == Some(self.selector_text.trim());
        let locks_match = metadata.get("locked_slots")
            == Some(&serde_json::to_value(&self.locked_slots).unwrap_or_default());
        result.product_assumptions.encounter == self.encounter
            && result.product_assumptions.difficulty == difficulty
            && result.product_assumptions.aggregation == aggregation
            && result.product_assumptions.roll_mode
                == if self.owned_sources {
                    RollMode::Imported
                } else {
                    RollMode::Nominal
                }
            && selector_matches
            && locks_match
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
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.settings().store(storage);
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_background();
        self.poll_operation();
        egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
            ui.add_space(6.0);
            self.draw_navigation(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let wide = ui.available_width() >= WIDE_BREAKPOINT;
            egui::ScrollArea::vertical()
                .id_salt("page_scroll")
                .show(ui, |ui| match self.page {
                    Page::Configuration => {
                        let margin = ((ui.available_width() - 900.0) / 2.0).max(0.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(margin);
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().min(900.0));
                                self.draw_configuration(ui, frame);
                            });
                        });
                    }
                    Page::Search => self.draw_search(ui, wide),
                    Page::Results => self.draw_results(ui, wide),
                });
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

fn pretty_scenario(value: &str) -> String {
    value
        .split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn pretty_slot(value: &str) -> &str {
    match value {
        "Ring1" => "Ring 1",
        "Ring2" => "Ring 2",
        "MainHand" => "Main Hand",
        "OffHand" => "Off Hand",
        other => other,
    }
}

fn pretty_recommendation(value: &str) -> String {
    pretty_scenario(&value.replace('_', "-"))
}

fn metric_card(ui: &mut egui::Ui, label: &str, value: f32, delta: f32, unit: &str) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(label);
        ui.strong(format!("{value:.1}{unit}"));
        ui.label(format!("{delta:+.1}{unit} vs baseline"));
    });
}

fn structural_change_group(
    ui: &mut egui::Ui,
    label: &str,
    changes: &[gd_search::delta::StructuralChange],
) {
    if changes.is_empty() {
        return;
    }
    ui.strong(label);
    for change in changes {
        ui.label(format!(
            "• {}: {} → {}",
            change.path, change.current, change.candidate
        ));
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "gdmm improve",
        options,
        Box::new(|cc| Ok(Box::new(Gui::from_settings(Settings::load(cc.storage))))),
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
        assert_eq!(gui.page, Page::Search);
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
    fn mixed_scope_matrix_round_trips_through_canonical_selectors() {
        let mut scope = ScopeMatrix::preset(ScopePreset::Clear);
        let index = |name: &str| SLOTS.iter().position(|slot| slot.name() == name).unwrap();
        scope.cells[index("Head")][0] = true;
        scope.cells[index("Ring 1")][4] = true;
        scope.cells[index("Main Hand")][1] = true;
        scope.cells[index("Chest")][3] = true;
        scope.cells[index("Relic")][6] = true;
        let raw = scope.canonical().unwrap();
        assert_eq!(ScopeMatrix::parse(&raw).unwrap(), scope);
        assert!(raw.contains("base:Head"));
        assert!(raw.contains("components:Ring 1"));
        assert!(raw.contains("prefix:Main Hand"));
        assert!(raw.contains("ascended:Chest"));
        assert!(raw.contains("relic-bonus:Relic"));
        assert!(
            scope
                .cells
                .iter()
                .enumerate()
                .all(|(index, row)| { SLOTS[index].name() == "Relic" || !row[6] })
        );
    }

    #[test]
    fn scope_presets_have_honest_domain_and_layer_sets() {
        let everything = ScopeMatrix::preset(ScopePreset::Everything);
        assert_eq!(everything.non_slot, [true; 3]);
        assert!(
            everything
                .cells
                .iter()
                .all(|row| row[..6].iter().all(|v| *v))
        );
        assert!(everything.summary(&[]).contains("equipment layers"));

        let gear = ScopeMatrix::preset(ScopePreset::GearAddons);
        assert_eq!(gear.non_slot, [false; 3]);
        assert!(gear.cells.iter().all(|row| row[..6].iter().all(|v| *v)));

        let addons = ScopeMatrix::preset(ScopePreset::Addons);
        assert!(addons.cells.iter().all(|row| row[4] && row[5]));
        assert!(addons.cells.iter().all(|row| !row[..4].iter().any(|v| *v)));

        let clear = ScopeMatrix::preset(ScopePreset::Clear);
        assert!(clear.canonical().is_none());
    }

    #[test]
    fn advanced_selector_updates_matrix_or_reports_a_blocking_error() {
        let mut gui = Gui::default();
        gui.selector_text = "base:Head,component:Ring1,skills".into();
        gui.apply_selector_text();
        assert!(gui.selector_error.is_none());
        assert!(gui.scope.non_slot[0]);
        assert!(gui.scope.cells[SLOTS.iter().position(|slot| slot.name() == "Head").unwrap()][0]);

        gui.selector_text = "loot".into();
        gui.apply_selector_text();
        assert!(
            gui.selector_error
                .as_deref()
                .is_some_and(|error| error.contains("unknown"))
        );
    }

    #[test]
    fn persisted_settings_exclude_character_runtime_state() {
        let mut gui = Gui::default();
        gui.game_dir = "/game".into();
        gui.save_path = "/save/player.gdc".into();
        gui.main_skill = "Grenado".into();
        gui.character_name = "Carlos".into();
        gui.build = Some(Build::default());
        let restored = Gui::from_settings(gui.settings());
        assert_eq!(restored.game_dir, "/game");
        assert_eq!(restored.save_path, "/save/player.gdc");
        assert!(restored.main_skill.is_empty());
        assert!(restored.character_name.is_empty());
        assert!(restored.build.is_none());
        assert_eq!(restored.page, Page::Configuration);
    }

    #[test]
    fn start_and_poll_cancellation_keeps_only_verified_baseline_state() {
        let mut gui = fixture_gui();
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

    #[test]
    fn invalid_new_search_keeps_previous_selection_context() {
        let mut gui = fixture_gui();
        gui.selected = Some(2);
        gui.selector_text.clear();
        gui.start();
        assert_eq!(gui.selected, Some(2));
        assert_eq!(gui.state, RunState::Error);
        assert!(
            gui.error
                .as_deref()
                .is_some_and(|error| error.contains("select at least one"))
        );
    }
}
