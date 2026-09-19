use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{collections::BTreeMap, fmt::Write as _};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RunState {
    #[default]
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

    fn summary(&self, locked_slots: &[String], item_locks: &[LockSpec]) -> String {
        let locked_names = SLOTS
            .iter()
            .filter(|slot| {
                locked_slots
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(slot.name()))
            })
            .map(|slot| pretty_slot(slot.name()))
            .collect::<Vec<_>>();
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
            .filter(|(_, slot)| {
                !locked_slots
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(slot.name()))
            })
            .map(|(row, _)| row.iter().filter(|enabled| **enabled).count())
            .sum::<usize>();
        let active = |indices: &[usize]| {
            self.cells.iter().zip(SLOTS).any(|(row, slot)| {
                !locked_slots
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(slot.name()))
                    && indices.iter().any(|index| row[*index])
            })
        };
        let mut equipment = Vec::new();
        if active(&[0]) {
            equipment.push("base items");
        }
        if active(&[1, 2]) {
            equipment.push("affixes");
        }
        if active(&[3]) {
            equipment.push("Ascended bonuses");
        }
        if active(&[4]) {
            equipment.push("components");
        }
        if active(&[5]) {
            equipment.push("augments");
        }
        if active(&[6]) {
            equipment.push("relic completion bonus");
        }
        let mut summary = String::new();
        if systems.is_empty() && equipment.is_empty() {
            summary.push_str("No changes selected");
        } else {
            summary.push_str("May change ");
            if !systems.is_empty() {
                summary.push_str(&systems.join(", "));
            }
            if !systems.is_empty() && !equipment.is_empty() {
                summary.push_str("; equipment: ");
            } else if !equipment.is_empty() {
                summary.push_str("equipment: ");
            }
            summary.push_str(&equipment.join(", "));
        }
        let _ = write!(
            summary,
            " ({editable} editable equipment layers; {} frozen slot{}).",
            locked_names.len(),
            if locked_names.len() == 1 { "" } else { "s" }
        );
        if !locked_names.is_empty() {
            let _ = write!(summary, " Whole-slot locks: {}.", locked_names.join(", "));
        }
        if !item_locks.is_empty() {
            let required = item_locks
                .iter()
                .map(|lock| format!("{} × {}", lock.fragment, lock.count))
                .collect::<Vec<_>>();
            let _ = write!(
                summary,
                " Required item fragments: {}.",
                required.join(", ")
            );
        }
        summary
    }
}

struct ImportedCharacter {
    character_name: String,
    game_version: String,
    source_metadata: serde_json::Value,
    build: Build,
    main_skill: String,
    save_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CharacterImportIdentity {
    game_dir: String,
    data_fingerprint: String,
    save_path: String,
    save_fingerprint: String,
    main_skill: String,
    build_identity: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InventorySourceIdentity {
    source_fingerprints: BTreeMap<String, String>,
    envelope_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FreshnessCheckKey {
    import: CharacterImportIdentity,
    owned_sources: bool,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshnessAction {
    SearchPage,
    StartSearch,
    ResultsPage,
    Save(SaveAction),
}

impl FreshnessAction {
    fn checks_owned_sources(self) -> bool {
        matches!(self, Self::ResultsPage | Self::Save(_))
    }
}

#[derive(Default)]
struct FreshnessCheckResult {
    player_save_fingerprint: Option<String>,
    inventory_identity: Option<InventorySourceIdentity>,
    player_save_error: Option<String>,
    source_error: Option<String>,
}

struct FreshnessCheckTask {
    receiver: Receiver<FreshnessCheckResult>,
    key: FreshnessCheckKey,
    actions: Vec<FreshnessAction>,
    checks_owned_sources: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveAction {
    SelectedBuild,
    CompleteFront,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct InputSnapshot {
    game_dir: String,
    data_fingerprint: String,
    character_name: String,
    save_path: String,
    character_save_fingerprint: String,
    build_identity: String,
    main_skill: String,
    encounter: String,
    difficulty: usize,
    aggregation: usize,
    floor: String,
    owned_sources: bool,
    imported_rolls: bool,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
    source_fingerprints: BTreeMap<String, String>,
    source_metadata_fingerprint: String,
    envelope_fingerprint: String,
    selectors: String,
    locked_slots: Vec<String>,
    lock_fragments: String,
    change_budgets: [String; 9],
    evaluation_budget: String,
    timeout: String,
}

enum BackgroundTask {
    Loading(Receiver<anyhow::Result<gd_app::LoadedModel>>),
    Importing(Receiver<anyhow::Result<ImportedCharacter>>),
}

struct Gui {
    page: Page,
    app: Option<Application>,
    loaded_game_dir: Option<String>,
    game_dir: String,
    save_path: String,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
    main_skill: String,
    character_name: String,
    build: Option<Build>,
    imported_save_fingerprint: String,
    source_metadata: Option<serde_json::Value>,
    import_identity: Option<CharacterImportIdentity>,
    import_stale_reason: Option<String>,
    last_request_metadata: Option<serde_json::Value>,
    pending_request_metadata: Option<serde_json::Value>,
    completed_snapshot: Option<InputSnapshot>,
    pending_snapshot: Option<InputSnapshot>,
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
    result_stale: bool,
    selected: Option<usize>,
    selected_before_run: Option<usize>,
    source_check: Option<FreshnessCheckTask>,
    source_freshness: SourceFreshness,
    verified_save: Option<SaveAction>,
    state: RunState,
    error: Option<String>,
    status: String,
    settings_dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum SourceFreshness {
    #[default]
    Unchecked,
    Checking,
    Current,
    Stale(String),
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
            loaded_game_dir: None,
            game_dir: String::new(),
            save_path: String::new(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
            main_skill: String::new(),
            character_name: String::new(),
            build: None,
            imported_save_fingerprint: String::new(),
            source_metadata: None,
            import_identity: None,
            import_stale_reason: None,
            last_request_metadata: None,
            pending_request_metadata: None,
            completed_snapshot: None,
            pending_snapshot: None,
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
            result_stale: false,
            selected: None,
            selected_before_run: None,
            source_check: None,
            source_freshness: SourceFreshness::Unchecked,
            verified_save: None,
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

    fn current_import_identity(&self) -> CharacterImportIdentity {
        CharacterImportIdentity {
            game_dir: self.game_dir.trim().to_string(),
            data_fingerprint: self
                .app
                .as_ref()
                .map(|app| format!("{:016x}", app.model().data_fingerprint()))
                .unwrap_or_default(),
            save_path: self.save_path.trim().to_string(),
            save_fingerprint: self.imported_save_fingerprint.clone(),
            main_skill: self.main_skill.trim().to_string(),
            build_identity: self.build.as_ref().map(build_identity).unwrap_or_default(),
        }
    }

    fn search_disabled_reason(&self) -> Option<String> {
        if self.app.is_none() {
            return Some("Load Grim Dawn data in Configuration first.".into());
        }
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            return Some("The game-data path changed. Load game data again.".into());
        }
        if let Some(reason) = &self.import_stale_reason {
            return Some(reason.clone());
        }
        if self.build.is_none() || self.import_identity.is_none() {
            return Some("Import a character in Configuration first.".into());
        }
        if self.import_identity.as_ref() != Some(&self.current_import_identity()) {
            return Some("Character, save, main-skill, or game-data identity changed. Import the character again.".into());
        }
        None
    }

    fn current_freshness_key(&self) -> Option<FreshnessCheckKey> {
        let import = self.import_identity.clone()?;
        if import != self.current_import_identity() {
            return None;
        }
        Some(FreshnessCheckKey {
            import,
            owned_sources: self.owned_sources,
            transfer_path: self.transfer_path.trim().to_string(),
            gdia_path: self.gdia_path.trim().to_string(),
            envelope_path: self.envelope_path.trim().to_string(),
        })
    }

    fn request_freshness_check(&mut self, action: FreshnessAction) {
        let Some(key) = self.current_freshness_key() else {
            self.refresh_import_staleness();
            if action == FreshnessAction::StartSearch {
                self.set_error(
                    self.search_disabled_reason()
                        .unwrap_or_else(|| "Import a character before searching.".into()),
                );
            }
            return;
        };
        let checks_owned_sources = action.checks_owned_sources();
        let model = if key.owned_sources && checks_owned_sources {
            self.app.as_ref().map(Application::model_handle)
        } else {
            None
        };
        let worker_key = key.clone();
        self.schedule_freshness_work(action, key, checks_owned_sources, move || {
            run_freshness_check(
                &worker_key,
                model.as_deref(),
                checks_owned_sources,
                inventory_source_fingerprints,
            )
        });
    }

    fn schedule_freshness_work<F>(
        &mut self,
        action: FreshnessAction,
        key: FreshnessCheckKey,
        checks_owned_sources: bool,
        work: F,
    ) where
        F: FnOnce() -> FreshnessCheckResult + Send + 'static,
    {
        if let Some(task) = &mut self.source_check {
            if !task.actions.contains(&action) {
                task.actions.push(action);
            }
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.source_check = Some(FreshnessCheckTask {
            receiver,
            key,
            actions: vec![action],
            checks_owned_sources,
        });
        self.source_freshness = SourceFreshness::Checking;
        self.error = None;
        self.status = "Checking the imported save and current sources…".into();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
    }

    fn invalidate_import_for_save(&mut self, reason: String) {
        if let Some(operation) = &self.operation {
            operation.cancel();
        }
        self.invalidate_context();
        self.import_stale_reason = Some(reason.clone());
        self.error = Some(reason.clone());
        self.status = reason;
        self.state = RunState::Error;
    }

    fn refresh_import_staleness(&mut self) {
        if self.background.is_some() || self.operation.is_some() {
            return;
        }
        let game_path_changed =
            self.app.is_some() && self.loaded_game_dir.as_deref() != Some(self.game_dir.trim());
        let import_changed = self
            .import_identity
            .as_ref()
            .is_some_and(|identity| identity != &self.current_import_identity());
        if !game_path_changed && !import_changed {
            return;
        }
        if game_path_changed {
            self.app = None;
            self.loaded_game_dir = None;
        }
        self.invalidate_context();
        self.status = if game_path_changed {
            "Game-data path changed. Load data and import the character again.".into()
        } else {
            "Character, save, or main-skill inputs changed. Import the character again.".into()
        };
    }

    fn snapshot_for_request(&self, request: &ProductImproveRequest) -> Result<InputSnapshot> {
        let app = self.app.as_ref().context("load game data first")?;
        let source_metadata = request
            .source_metadata
            .as_ref()
            .cloned()
            .unwrap_or_default();
        let mut locked_slots = self.locked_slots.clone();
        locked_slots.sort();
        Ok(InputSnapshot {
            game_dir: self.game_dir.trim().to_string(),
            data_fingerprint: format!("{:016x}", app.model().data_fingerprint()),
            character_name: self.character_name.clone(),
            save_path: self.save_path.trim().to_string(),
            character_save_fingerprint: self.imported_save_fingerprint.clone(),
            build_identity: build_identity(&request.build),
            main_skill: request.build.main_skill.clone().unwrap_or_default(),
            encounter: self.encounter.clone(),
            difficulty: self.difficulty,
            aggregation: self.aggregation,
            floor: self.floor.trim().to_string(),
            owned_sources: self.owned_sources,
            imported_rolls: self.imported_rolls,
            transfer_path: self.transfer_path.trim().to_string(),
            gdia_path: self.gdia_path.trim().to_string(),
            envelope_path: self.envelope_path.trim().to_string(),
            source_fingerprints: BTreeMap::new(),
            source_metadata_fingerprint: gd_data::provenance::sha256_hex(&serde_json::to_vec(
                &source_metadata,
            )?),
            envelope_fingerprint: String::new(),
            selectors: request.only.clone().unwrap_or_default(),
            locked_slots,
            lock_fragments: self.lock_fragments.trim().to_string(),
            change_budgets: [
                self.budget_gear.clone(),
                self.budget_ascended.clone(),
                self.budget_skills.clone(),
                self.budget_attributes.clone(),
                self.budget_components.clone(),
                self.budget_augments.clone(),
                self.budget_devotions.clone(),
                self.budget_constellations.clone(),
                self.budget_buttons.clone(),
            ],
            evaluation_budget: self.budget.clone(),
            timeout: self.timeout.clone(),
        })
    }

    fn completed_result_is_current(&self) -> bool {
        let Some(snapshot) = &self.completed_snapshot else {
            return false;
        };
        if self.search_disabled_reason().is_some() {
            return false;
        }
        let Some(build) = &self.build else {
            return false;
        };
        let Some(app) = &self.app else { return false };
        let mut locked_slots = self.locked_slots.clone();
        locked_slots.sort();
        snapshot.game_dir == self.game_dir.trim()
            && snapshot.data_fingerprint == format!("{:016x}", app.model().data_fingerprint())
            && snapshot.character_name == self.character_name
            && snapshot.save_path == self.save_path.trim()
            && snapshot.character_save_fingerprint == self.imported_save_fingerprint
            && snapshot.build_identity == build_identity(build)
            && snapshot.main_skill == self.main_skill.trim()
            && snapshot.encounter == self.encounter
            && snapshot.difficulty == self.difficulty
            && snapshot.aggregation == self.aggregation
            && snapshot.floor == self.floor.trim()
            && snapshot.owned_sources == self.owned_sources
            && snapshot.imported_rolls == self.imported_rolls
            && snapshot.transfer_path == self.transfer_path.trim()
            && snapshot.gdia_path == self.gdia_path.trim()
            && snapshot.envelope_path == self.envelope_path.trim()
            && snapshot.selectors == self.selector_text.trim()
            && snapshot.locked_slots == locked_slots
            && snapshot.lock_fragments == self.lock_fragments.trim()
            && snapshot.change_budgets
                == [
                    self.budget_gear.clone(),
                    self.budget_ascended.clone(),
                    self.budget_skills.clone(),
                    self.budget_attributes.clone(),
                    self.budget_components.clone(),
                    self.budget_augments.clone(),
                    self.budget_devotions.clone(),
                    self.budget_constellations.clone(),
                    self.budget_buttons.clone(),
                ]
            && snapshot.evaluation_budget == self.budget
            && snapshot.timeout == self.timeout
    }

    fn poll_source_check(&mut self) {
        let Some(task) = self.source_check.take() else {
            return;
        };
        match task.receiver.try_recv() {
            Ok(result) => {
                let Some(current_key) = self.current_freshness_key() else {
                    self.refresh_import_staleness();
                    return;
                };
                if current_key != task.key {
                    for action in task.actions {
                        self.request_freshness_check(action);
                    }
                    return;
                }
                if task.key.owned_sources
                    && !task.checks_owned_sources
                    && task
                        .actions
                        .iter()
                        .any(|action| action.checks_owned_sources())
                {
                    for action in task
                        .actions
                        .iter()
                        .copied()
                        .filter(|action| action.checks_owned_sources())
                    {
                        self.request_freshness_check(action);
                    }
                    for action in task
                        .actions
                        .iter()
                        .copied()
                        .filter(|action| !action.checks_owned_sources())
                    {
                        self.request_freshness_check(action);
                    }
                    return;
                }
                self.apply_freshness_check_result(result, task.actions, &task.key);
            }
            Err(TryRecvError::Empty) => self.source_check = Some(task),
            Err(TryRecvError::Disconnected) => {
                self.fail_freshness_check(
                    "Freshness check stopped before returning a result.".into(),
                    task.actions,
                );
            }
        }
    }

    fn apply_freshness_check_result(
        &mut self,
        result: FreshnessCheckResult,
        actions: Vec<FreshnessAction>,
        key: &FreshnessCheckKey,
    ) {
        if let Some(reason) = result.player_save_error {
            self.invalidate_import_for_save(reason);
            return;
        }
        if let Some(player_fingerprint) = result.player_save_fingerprint.as_deref() {
            if player_fingerprint != key.import.save_fingerprint {
                self.invalidate_import_for_save(
                    "The player save changed since import. Re-import the character.".into(),
                );
                return;
            }
        } else if result.source_error.is_none() {
            self.invalidate_import_for_save(
                "Could not read or fingerprint the imported player save. Re-import the character after fixing the file.".into(),
            );
            return;
        }
        if let Some(error) = result.source_error {
            self.fail_freshness_check(error, actions);
            return;
        }
        if result.player_save_fingerprint.is_none() {
            self.invalidate_import_for_save(
                "Could not read or fingerprint the imported player save. Re-import the character after fixing the file.".into(),
            );
            return;
        }
        if key.owned_sources && result.inventory_identity.is_none() {
            self.fail_freshness_check("Could not verify owned inventory sources.".into(), actions);
            return;
        }

        for action in actions {
            match action {
                FreshnessAction::SearchPage => {
                    self.source_freshness = SourceFreshness::Current;
                    self.status = "Imported player save matches this character.".into();
                }
                FreshnessAction::StartSearch => {
                    self.start_after_freshness();
                }
                FreshnessAction::ResultsPage => {
                    self.accept_result_freshness(result.inventory_identity.as_ref());
                }
                FreshnessAction::Save(save) => {
                    if self.accept_result_freshness(result.inventory_identity.as_ref()) {
                        self.verified_save = Some(save);
                    }
                }
            }
        }
    }

    fn accept_result_freshness(&mut self, identity: Option<&InventorySourceIdentity>) -> bool {
        if !self.result_configuration_matches() {
            self.fail_freshness_check(
                "Search inputs changed. Run the search again before saving.".into(),
                Vec::new(),
            );
            return false;
        }
        let owned_sources_match = !self.owned_sources
            || (identity.is_some_and(|identity| {
                self.completed_snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.source_fingerprints == identity.source_fingerprints
                        && snapshot.envelope_fingerprint == identity.envelope_fingerprint
                }) && self.result.as_ref().is_some_and(|result| {
                    result.product_assumptions.source_fingerprints == identity.source_fingerprints
                })
            }));
        if !owned_sources_match {
            self.result_stale = true;
            self.source_freshness = SourceFreshness::Stale(
                "Owned inventory files changed since this search. Run it again.".into(),
            );
            self.verified_save = None;
            self.error = Some("Owned inventory changed; result marked stale.".into());
            self.status = "Owned inventory changed; result marked stale.".into();
            return false;
        }
        self.source_freshness = SourceFreshness::Current;
        self.status = if self.owned_sources {
            "Owned inventory sources match this result.".into()
        } else {
            "Imported player save matches this result.".into()
        };
        true
    }

    fn fail_freshness_check(&mut self, error: String, actions: Vec<FreshnessAction>) {
        if self.result.is_some() {
            self.result_stale = true;
        }
        self.source_freshness = SourceFreshness::Stale(error.clone());
        self.error = Some(error.clone());
        self.status = if self.result.is_some() {
            "Could not verify current sources; result marked stale.".into()
        } else {
            "Could not verify current sources.".into()
        };
        if actions.contains(&FreshnessAction::StartSearch) {
            self.state = RunState::Error;
        }
        self.verified_save = None;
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
        self.imported_save_fingerprint.clear();
        self.source_metadata = None;
        self.import_identity = None;
        self.import_stale_reason = None;
        self.clear_result_context();
        self.error = None;
        self.state = RunState::Empty;
        self.status.clear();
    }

    fn clear_result_context(&mut self) {
        self.last_request_metadata = None;
        self.pending_request_metadata = None;
        self.completed_snapshot = None;
        self.pending_snapshot = None;
        self.progress = None;
        self.result = None;
        self.result_stale = false;
        self.selected = None;
        self.selected_before_run = None;
        self.source_check = None;
        self.source_freshness = SourceFreshness::Unchecked;
        self.verified_save = None;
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
        self.loaded_game_dir = None;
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
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            self.set_error("The game-data path changed. Load game data again.".into());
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
                    self.loaded_game_dir = Some(self.game_dir.trim().to_string());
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
                    self.imported_save_fingerprint = imported.save_fingerprint;
                    self.import_identity = Some(self.current_import_identity());
                    self.import_stale_reason = None;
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
        if let Some(reason) = self.search_disabled_reason() {
            bail!(reason);
        }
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
            Some(gd_app::OwnedSources {
                envelope: None,
                envelope_path: (!self.envelope_path.trim().is_empty())
                    .then(|| PathBuf::from(self.envelope_path.trim())),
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
        // Import provenance is historical; the worker resolves current inventory.
        let source_metadata = self.source_metadata.clone();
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
            source_metadata,
            policy_metadata: Some(policy_metadata),
            ..Default::default()
        })
    }

    fn start(&mut self) {
        self.request_freshness_check(FreshnessAction::StartSearch);
    }

    fn start_after_freshness(&mut self) {
        if self.search_disabled_reason().is_some() {
            self.set_error(
                self.search_disabled_reason()
                    .unwrap_or_else(|| "Import a character before searching.".into()),
            );
            return;
        }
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
        let snapshot = match self.snapshot_for_request(&request) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.set_error(format!("Could not fingerprint search inputs: {error:#}"));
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
            "input_snapshot": snapshot,
        });
        match app.start_product_improve(request) {
            Ok(operation) => {
                self.selected_before_run = self.selected.take();
                if self
                    .completed_snapshot
                    .as_ref()
                    .is_some_and(|previous| previous != &snapshot)
                {
                    self.result_stale = true;
                }
                self.operation = Some(operation);
                self.pending_request_metadata = Some(request_metadata);
                self.pending_snapshot = Some(snapshot);
                self.progress = None;
                self.state = RunState::Running;
                self.error = None;
                self.status = "Searching the five bounded preferences…".into();
            }
            Err(error) => {
                self.selected = self.selected_before_run.take().or(self.selected);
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
            self.progress = None;
            match done {
                Ok(result) => {
                    if result.status == gd_app::ProductRunStatus::Completed {
                        let Some(mut snapshot) = self.pending_snapshot.take() else {
                            self.set_error(
                                "Search completed without its input snapshot; result withheld."
                                    .into(),
                            );
                            self.pending_request_metadata = None;
                            return;
                        };
                        let Some(mut metadata) = self.pending_request_metadata.take() else {
                            self.set_error(
                                "Search completed without its request metadata; result withheld."
                                    .into(),
                            );
                            return;
                        };
                        let envelope_fingerprint = result
                            .file
                            .as_ref()
                            .and_then(|file| file.source.as_ref())
                            .and_then(|source| {
                                source.pointer("/owned_sources/envelope/content_sha256")
                            })
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default();
                        match bind_resolved_sources_to_snapshot(
                            &mut snapshot,
                            &result.product_assumptions.source_fingerprints,
                            envelope_fingerprint,
                        ) {
                            Ok(()) => {}
                            Err(SourceBindingError::PlayerSaveMismatch) => {
                                self.invalidate_import_for_save(
                                    "The owned player save used by this search does not match the imported character save. Re-import the character.".into(),
                                );
                                return;
                            }
                            Err(SourceBindingError::OwnedSourcesChanged) => {
                                self.result_stale = true;
                                self.source_freshness = SourceFreshness::Stale(
                                    "Owned inventory changed during search. Run it again.".into(),
                                );
                                self.selected = self.selected_before_run.take().or(self.selected);
                                self.error = Some(
                                    "Owned inventory changed during search; the new result was withheld.".into(),
                                );
                                self.status =
                                    "Owned inventory changed during search; run it again.".into();
                                self.state = RunState::Error;
                                return;
                            }
                        }
                        metadata["input_snapshot"] =
                            serde_json::to_value(&snapshot).unwrap_or_default();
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
                        self.completed_snapshot = Some(snapshot);
                        self.last_request_metadata = Some(metadata);
                        self.result = Some(result);
                        self.state = RunState::Complete;
                        self.result_stale = false;
                        self.source_freshness = SourceFreshness::Unchecked;
                        self.selected_before_run = None;
                        self.status =
                            "Search complete. Select an alternative to inspect it.".into();
                    } else {
                        self.pending_snapshot = None;
                        self.pending_request_metadata = None;
                        let previous = self.result.take().map(|result| {
                            (
                                result,
                                self.completed_snapshot.take(),
                                self.last_request_metadata.take(),
                                self.selected_before_run.take(),
                            )
                        });
                        let canceled = (result, None, None, None);
                        let (retained, installed_canceled) =
                            retain_previous_after_cancel(previous, canceled);
                        self.result = Some(retained.0);
                        if installed_canceled {
                            self.selected = None;
                            self.state = RunState::Canceled;
                            self.result_stale = false;
                            self.status =
                                "Search canceled. Only the verified baseline is shown.".into();
                        } else {
                            self.completed_snapshot = retained.1;
                            self.last_request_metadata = retained.2;
                            self.selected = retained.3;
                            self.state = RunState::Complete;
                            self.result_stale = retained_result_is_stale(
                                self.result_stale,
                                self.completed_result_is_current(),
                            );
                            self.status = if self.result_stale {
                                "Search canceled. The previous result is retained but stale.".into()
                            } else {
                                "Search canceled. The previous completed result is retained.".into()
                            };
                            self.page = Page::Results;
                        }
                    }
                }
                Err(error) => {
                    self.pending_snapshot = None;
                    self.pending_request_metadata = None;
                    if self.result.is_some() {
                        self.selected = self.selected_before_run.take();
                        self.state = RunState::Complete;
                        self.result_stale = retained_result_is_stale(
                            self.result_stale,
                            self.completed_result_is_current(),
                        );
                        self.error = Some(format!("Search failed: {error:#}"));
                        self.status = if self.result_stale {
                            "The previous result is retained but stale.".into()
                        } else {
                            "The previous completed result is retained.".into()
                        };
                    } else {
                        self.selected = None;
                        self.set_error(format!("Search failed: {error:#}"));
                    }
                }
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
        let search_reason = self.search_disabled_reason();
        ui.horizontal(|ui| {
            ui.heading("gdmm");
            ui.add_space(16.0);
            ui.selectable_value(&mut self.page, Page::Configuration, "Configuration");
            let search = ui.add_enabled(
                search_reason.is_none(),
                egui::SelectableLabel::new(self.page == Page::Search, "Search"),
            );
            if search.clicked() {
                self.page = Page::Search;
            }
            if let Some(reason) = &search_reason {
                search.on_disabled_hover_text(reason);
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
            if self.background.is_some() || self.operation.is_some() || self.source_check.is_some()
            {
                ui.add_space(12.0);
                ui.spinner();
                ui.label(if self.operation.is_some() {
                    "Running"
                } else if self.source_check.is_some() {
                    "Checking"
                } else {
                    "Loading"
                });
            }
        });
        if let Some(reason) = search_reason {
            ui.small(format!("Search unavailable: {reason}"));
        }
        if self.result.is_none() {
            ui.small("Results unavailable: run an improvement search first.");
        }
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
                    ui.label(
                        if self.app.is_some()
                            && self.loaded_game_dir.as_deref() == Some(self.game_dir.trim())
                        {
                            "Loaded"
                        } else if self.app.is_some() {
                            "Path changed — load again"
                        } else {
                            "Not loaded"
                        },
                    );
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
                    for label in ["Slot", "Lock", "Base", "Pre", "Suf", "Asc", "Comp", "Aug", "Relic+"] {
                        ui.strong(label);
                    }
                    ui.end_row();
                    let mut matrix_changed = false;
                    for (slot_index, slot) in SLOTS.iter().enumerate() {
                        ui.label(pretty_slot(slot.name()));
                        let mut locked = self.locked_slots.iter().any(|name| name == slot.name());
                        let lock_accessible_name = whole_slot_lock_accessible_name(slot.name());
                        let lock_response = ui
                            .push_id((slot.name(), "whole-slot-lock"), |cell_ui| {
                                cell_ui.add(egui::Checkbox::new(&mut locked, ""))
                            })
                            .inner;
                        lock_response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                ui.is_enabled(),
                                locked,
                                &lock_accessible_name,
                            )
                        });
                        let lock_response = lock_response.on_hover_text(lock_accessible_name);
                        if lock_response.changed() {
                            if locked {
                                self.locked_slots.push(slot.name().to_string());
                            } else {
                                self.locked_slots.retain(|name| name != slot.name());
                            }
                        }
                        for (part_index, part) in PARTS.iter().copied().enumerate() {
                            let applicable = part_index != 6 || slot.name() == "Relic";
                            ui.add_enabled_ui(!locked && applicable, |cell_ui| {
                                let accessible_name =
                                    matrix_cell_accessible_name(part, slot.name());
                                let cell = &mut self.scope.cells[slot_index][part_index];
                                let response = cell_ui
                                    .push_id((slot.name(), part.name()), |cell_ui| {
                                        cell_ui.add(egui::Checkbox::new(cell, ""))
                                    })
                                    .inner;
                                let selected = *cell;
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::Checkbox,
                                        cell_ui.is_enabled(),
                                        selected,
                                        &accessible_name,
                                    )
                                });
                                matrix_changed |= response
                                    .on_hover_text(accessible_name)
                                    .changed();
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
            let item_locks = self
                .lock_fragments
                .split(',')
                .map(str::trim)
                .filter(|fragment| !fragment.is_empty())
                .filter_map(|fragment| parse_lock(fragment).ok())
                .collect::<Vec<_>>();
            ui.label(self.scope.summary(&self.locked_slots, &item_locks));
            if item_locks.len()
                != self
                    .lock_fragments
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .count()
            {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "One or more item locks are invalid; fix them before searching.",
                );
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
        if let Some(reason) = self.search_disabled_reason() {
            ui.heading("Search");
            ui.label(reason);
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
        if wide {
            ui.columns(2, |columns| {
                columns[0].add_enabled_ui(idle, |ui| {
                    self.draw_encounter(ui);
                    ui.add_space(8.0);
                    self.draw_scope(ui);
                    ui.add_space(8.0);
                    self.draw_advanced_search(ui);
                });
                columns[1].add_enabled_ui(idle, |ui| {
                    self.draw_matrix(ui);
                });
                columns[1].add_space(8.0);
                self.draw_search_summary(&mut columns[1]);
            });
        } else {
            ui.add_enabled_ui(idle, |ui| {
                self.draw_encounter(ui);
                ui.add_space(8.0);
                self.draw_scope(ui);
                ui.add_space(8.0);
                self.draw_matrix(ui);
                ui.add_space(8.0);
                self.draw_advanced_search(ui);
            });
            ui.add_space(8.0);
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
        let result_configuration_matches = self.result_configuration_matches();
        ui.horizontal(|ui| {
            ui.heading("Damage–survival alternatives");
            if ui
                .add_enabled(
                    self.selected.is_some()
                        && result_configuration_matches
                        && self.source_check.is_none(),
                    egui::Button::new("Save selected build…"),
                )
                .on_disabled_hover_text(if !result_configuration_matches {
                    "Search inputs changed; run a successful search first."
                } else if self.source_check.is_some() {
                    "Checking the imported save and current sources…"
                } else {
                    "Select an alternative first."
                })
                .clicked()
            {
                self.request_freshness_check(FreshnessAction::Save(SaveAction::SelectedBuild));
            }
            if ui
                .add_enabled(
                    result_configuration_matches && self.source_check.is_none(),
                    egui::Button::new("Save complete front…"),
                )
                .on_disabled_hover_text(if !result_configuration_matches {
                    "Search inputs changed; run a successful search first."
                } else if self.source_check.is_some() {
                    "Checking the imported save and current sources…"
                } else {
                    ""
                })
                .clicked()
            {
                self.request_freshness_check(FreshnessAction::Save(SaveAction::CompleteFront));
            }
        });
        if !result_configuration_matches
            && !matches!(self.source_freshness, SourceFreshness::Stale(_))
        {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Search inputs changed. Run Search again to refresh these results.",
            );
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        } else if !self.status.is_empty() {
            ui.label(&self.status);
        }
        match &self.source_freshness {
            SourceFreshness::Checking => {
                ui.label("Checking owned inventory sources in the background…");
            }
            SourceFreshness::Stale(reason) => {
                ui.colored_label(egui::Color32::YELLOW, reason);
            }
            SourceFreshness::Unchecked if self.owned_sources && result_configuration_matches => {
                ui.label("Owned inventory sources have not been rechecked yet.");
            }
            SourceFreshness::Current if self.owned_sources => {
                ui.label("Owned inventory sources verified against the completed search.");
            }
            _ => {}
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

    fn result_configuration_matches(&self) -> bool {
        if self.result_stale || !self.completed_result_is_current() {
            return false;
        }
        let (Some(result), Some(metadata), Some(snapshot)) = (
            &self.result,
            &self.last_request_metadata,
            &self.completed_snapshot,
        ) else {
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
        let owned_player_matches_import = !snapshot.owned_sources
            || (owned_player_fingerprint_matches_import(
                &snapshot.source_fingerprints,
                &snapshot.character_save_fingerprint,
            ) && owned_player_fingerprint_matches_import(
                &result.product_assumptions.source_fingerprints,
                &snapshot.character_save_fingerprint,
            ));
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
            && owned_player_matches_import
            && snapshot.source_fingerprints == result.product_assumptions.source_fingerprints
    }

    fn result_matches_current_inputs(&self) -> bool {
        self.result_configuration_matches()
            && (!self.owned_sources || self.source_freshness == SourceFreshness::Current)
    }

    fn save_front(&mut self) {
        if !self.result_matches_current_inputs() {
            self.set_error(
                "Results are stale or canceled; run a successful search before saving.".into(),
            );
            return;
        }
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
        if !self.result_matches_current_inputs() {
            self.set_error(
                "Results are stale or canceled; run a successful search before saving.".into(),
            );
            return;
        }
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
        let page_before_update = self.page;
        let operation_was_running = self.operation.is_some();
        self.poll_background();
        self.poll_operation();
        self.poll_source_check();
        self.refresh_import_staleness();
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
        if self.page == Page::Results
            && (page_before_update != Page::Results
                || (operation_was_running && self.operation.is_none() && self.result.is_some()))
        {
            self.request_freshness_check(FreshnessAction::ResultsPage);
        } else if page_before_update != self.page && self.page == Page::Search {
            self.request_freshness_check(FreshnessAction::SearchPage);
        }
        if let Some(save) = self.verified_save.take() {
            match save {
                SaveAction::SelectedBuild => self.save_selected_build(),
                SaveAction::CompleteFront => self.save_front(),
            }
        }
        if self.operation.is_some() || self.background.is_some() || self.source_check.is_some() {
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
        save_fingerprint: gd_data::provenance::sha256_hex(&data),
    })
}

fn inventory_source_identity(
    model: &gd_app::LoadedModel,
    sources: &gd_app::OwnedSources,
) -> Result<(
    InventorySourceIdentity,
    Option<gd_app::InventoryBuildReport>,
)> {
    let mut merged = gd_model::inventory::InventorySnapshot::default();
    let mut report = None;
    if sources.player.is_some() || !sources.transfers.is_empty() || sources.gdia.is_some() {
        let (snapshot, inventory_report) = gd_app::collect_inventory(
            sources.player.as_deref(),
            &sources.transfers,
            sources.gdia.as_deref(),
            Some(&model.items),
        )?;
        merged
            .try_extend(&snapshot)
            .map_err(|error| anyhow::anyhow!("merging owned sources: {error}"))?;
        report = Some(inventory_report);
    }
    let envelope_fingerprint = if let Some(envelope) = &sources.envelope {
        let physical = gd_search::item_pool::resolve_physical_pool(envelope, &model.items)
            .map_err(anyhow::Error::msg)?;
        if physical.source_fingerprints.is_empty() || !physical.unresolved.is_empty() {
            bail!(
                "owned search requires complete source fingerprints and zero unresolved inventory rows"
            );
        }
        if physical
            .items
            .iter()
            .all(|item| item.base_record.is_empty())
        {
            bail!("--item-pool resolves to zero owned base records; refusing empty pool");
        }
        merged
            .try_extend(&physical.into_inventory_snapshot())
            .map_err(|error| anyhow::anyhow!("merging owned sources: {error}"))?;
        gd_data::provenance::sha256_hex(envelope.as_bytes())
    } else {
        String::new()
    };
    Ok((
        InventorySourceIdentity {
            source_fingerprints: merged.source_fingerprints,
            envelope_fingerprint,
        },
        report,
    ))
}

fn inventory_source_fingerprints(
    model: &gd_app::LoadedModel,
    sources: &gd_app::OwnedSources,
) -> Result<InventorySourceIdentity> {
    inventory_source_identity(model, sources).map(|(identity, _)| identity)
}

fn run_freshness_check<F>(
    key: &FreshnessCheckKey,
    model: Option<&gd_app::LoadedModel>,
    checks_owned_sources: bool,
    resolve_sources: F,
) -> FreshnessCheckResult
where
    F: FnOnce(&gd_app::LoadedModel, &gd_app::OwnedSources) -> Result<InventorySourceIdentity>,
{
    let save_path = PathBuf::from(&key.import.save_path);
    let player_save_fingerprint = match std::fs::read(&save_path) {
        Ok(data) => gd_data::provenance::sha256_hex(&data),
        Err(error) => {
            return FreshnessCheckResult {
                player_save_error: Some(format!(
                    "Cannot read the imported player save at {}: {error}. Re-import the character after fixing the file.",
                    save_path.display()
                )),
                ..Default::default()
            };
        }
    };
    if !key.owned_sources || !checks_owned_sources {
        return FreshnessCheckResult {
            player_save_fingerprint: Some(player_save_fingerprint),
            ..Default::default()
        };
    }

    let Some(model) = model else {
        return FreshnessCheckResult {
            player_save_fingerprint: Some(player_save_fingerprint),
            source_error: Some("Game data is not loaded for owned-source verification.".into()),
            ..Default::default()
        };
    };
    let mut sources = gd_app::OwnedSources {
        envelope: None,
        envelope_path: None,
        player: None,
        transfers: (!key.transfer_path.is_empty())
            .then(|| PathBuf::from(&key.transfer_path))
            .into_iter()
            .collect(),
        gdia: (!key.gdia_path.is_empty()).then(|| PathBuf::from(&key.gdia_path)),
    };
    let mut source_error = None;
    if !key.envelope_path.is_empty() {
        match std::fs::read_to_string(&key.envelope_path) {
            Ok(envelope) => sources.envelope = Some(envelope),
            Err(error) => {
                source_error = Some(format!(
                    "reading inventory envelope {}: {error}",
                    key.envelope_path
                ));
            }
        }
    }

    match resolve_sources(model, &sources) {
        Ok(identity) => {
            let mut identity = identity;
            identity
                .source_fingerprints
                .insert("player.gdc".into(), player_save_fingerprint.clone());
            FreshnessCheckResult {
                player_save_fingerprint: Some(player_save_fingerprint),
                inventory_identity: Some(identity),
                player_save_error: None,
                source_error,
            }
        }
        Err(error) => {
            let formatted = format!("{error:#}");
            FreshnessCheckResult {
                player_save_fingerprint: Some(player_save_fingerprint),
                source_error: Some(match source_error {
                    Some(envelope_error) => format!("{envelope_error}; {formatted}"),
                    None => formatted,
                }),
                ..Default::default()
            }
        }
    }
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

fn build_identity(build: &Build) -> String {
    gd_data::provenance::sha256_hex(format!("{build:?}").as_bytes())
}

fn retain_previous_after_cancel<T>(previous: Option<T>, canceled: T) -> (T, bool) {
    previous.map_or((canceled, true), |previous| (previous, false))
}

fn retained_result_is_stale(already_stale: bool, previous_matches_current: bool) -> bool {
    already_stale || !previous_matches_current
}

fn matrix_cell_accessible_name(part: MutablePart, slot: &str) -> String {
    format!(
        "{} — {}: allow changes",
        pretty_part(part),
        pretty_slot(slot)
    )
}

fn pretty_part(part: MutablePart) -> &'static str {
    match part {
        MutablePart::Base => "Base",
        MutablePart::Prefix => "Prefix",
        MutablePart::Suffix => "Suffix",
        MutablePart::Ascended => "Ascended",
        MutablePart::Components => "Component",
        MutablePart::Augments => "Augment",
        MutablePart::RelicBonus => "Relic bonus",
        MutablePart::Attributes => "Attributes",
        MutablePart::Devotions => "Devotions",
        MutablePart::Skills => "Skills",
    }
}

fn whole_slot_lock_accessible_name(slot: &str) -> String {
    format!("{} — lock all layers", pretty_slot(slot))
}

fn owned_player_fingerprint_matches_import(
    source_fingerprints: &BTreeMap<String, String>,
    imported_save_fingerprint: &str,
) -> bool {
    source_fingerprints
        .get("player.gdc")
        .is_some_and(|fingerprint| fingerprint == imported_save_fingerprint)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceBindingError {
    PlayerSaveMismatch,
    OwnedSourcesChanged,
}

fn bind_resolved_sources_to_snapshot(
    snapshot: &mut InputSnapshot,
    source_fingerprints: &BTreeMap<String, String>,
    envelope_fingerprint: &str,
) -> Result<(), SourceBindingError> {
    if !snapshot.owned_sources {
        return Ok(());
    }
    if !owned_player_fingerprint_matches_import(
        source_fingerprints,
        &snapshot.character_save_fingerprint,
    ) {
        return Err(SourceBindingError::PlayerSaveMismatch);
    }
    if (!snapshot.source_fingerprints.is_empty()
        && snapshot.source_fingerprints != *source_fingerprints)
        || (!snapshot.envelope_fingerprint.is_empty()
            && snapshot.envelope_fingerprint != envelope_fingerprint)
    {
        return Err(SourceBindingError::OwnedSourcesChanged);
    }
    snapshot.source_fingerprints.clone_from(source_fingerprints);
    snapshot.envelope_fingerprint = envelope_fingerprint.to_string();
    Ok(())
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

    struct TempFile(PathBuf);

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn temp_save_path() -> (PathBuf, TempFile) {
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut path = std::env::temp_dir();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        path.push(format!("gdmm-gui-player-{unique}.gdc"));
        (path.clone(), TempFile(path))
    }

    fn set_test_imported_save(gui: &mut Gui, path: &Path, data: &[u8]) {
        std::fs::write(path, data).unwrap();
        gui.save_path = path.display().to_string();
        gui.imported_save_fingerprint = gd_data::provenance::sha256_hex(data);
        gui.import_identity = Some(gui.current_import_identity());
    }

    #[test]
    fn initial_state_requires_import_and_progress_is_empty() {
        let gui = Gui::default();
        assert_eq!(gui.state, RunState::Empty);
        assert!(gui.background.is_none());
        assert!(gui.operation.is_none());
        assert!(gui.result.is_none());
    }

    fn replaced_player_save_disables_import(owned: bool) {
        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        gui.owned_sources = owned;
        gui.imported_rolls = owned;
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        gui.last_request_metadata = Some(serde_json::json!({"previous": true}));

        std::fs::write(
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_v11_fixture.gdc"),
        )
        .unwrap();

        let key = gui.current_freshness_key().unwrap();
        let result = run_freshness_check(&key, None, false, inventory_source_fingerprints);
        gui.apply_freshness_check_result(result, vec![FreshnessAction::StartSearch], &key);
        assert!(gui.build.is_none());
        assert!(gui.import_identity.is_none());
        assert!(gui.last_request_metadata.is_none());
        assert!(gui.search_disabled_reason().is_some_and(|reason| {
            reason.contains("changed since import") && reason.contains("Re-import")
        }));
    }

    #[test]
    fn same_path_save_replacement_invalidates_hypothetical_import() {
        replaced_player_save_disables_import(false);
    }

    #[test]
    fn same_path_save_replacement_invalidates_owned_import() {
        replaced_player_save_disables_import(true);
    }

    #[test]
    fn unreadable_player_save_disables_import_with_reimport_reason() {
        let (path, cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        std::fs::remove_file(&path).unwrap();

        let key = gui.current_freshness_key().unwrap();
        let result = run_freshness_check(&key, None, false, inventory_source_fingerprints);
        gui.apply_freshness_check_result(result, vec![FreshnessAction::ResultsPage], &key);
        assert!(gui.search_disabled_reason().is_some_and(|reason| {
            reason.contains("Cannot read") && reason.contains("Re-import")
        }));
        drop(cleanup);
    }

    #[test]
    fn unchanged_player_save_check_keeps_imported_build() {
        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        let data = include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc");
        set_test_imported_save(&mut gui, &path, data);
        let key = gui.current_freshness_key().unwrap();

        let result = run_freshness_check(&key, None, false, inventory_source_fingerprints);
        assert_eq!(
            result.player_save_fingerprint.as_deref(),
            Some(key.import.save_fingerprint.as_str())
        );
        gui.apply_freshness_check_result(result, vec![FreshnessAction::SearchPage], &key);

        assert!(gui.build.is_some());
        assert!(gui.import_identity.is_some());
        assert!(gui.search_disabled_reason().is_none());
        assert_eq!(gui.source_freshness, SourceFreshness::Current);
    }

    #[test]
    fn freshness_requests_coalesce_and_run_on_a_worker_thread() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        let key = gui.current_freshness_key().unwrap();
        let caller = std::thread::current().id();
        let runs = std::sync::Arc::new(AtomicUsize::new(0));
        let first_runs = runs.clone();
        gui.schedule_freshness_work(FreshnessAction::SearchPage, key.clone(), false, move || {
            assert_ne!(std::thread::current().id(), caller);
            first_runs.fetch_add(1, Ordering::SeqCst);
            FreshnessCheckResult::default()
        });
        gui.schedule_freshness_work(FreshnessAction::StartSearch, key, false, || {
            panic!("coalesced freshness check must not spawn duplicate work");
        });

        let task = gui.source_check.take().unwrap();
        let result = task.receiver.recv().unwrap();
        assert!(result.player_save_fingerprint.is_none());
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(
            task.actions,
            vec![FreshnessAction::SearchPage, FreshnessAction::StartSearch]
        );
    }

    #[test]
    fn coalesced_results_check_upgrades_a_pending_search_check() {
        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.imported_rolls = true;
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        let key = gui.current_freshness_key().unwrap();
        let player_fingerprint = key.import.save_fingerprint.clone();
        gui.schedule_freshness_work(
            FreshnessAction::StartSearch,
            key.clone(),
            false,
            move || FreshnessCheckResult {
                player_save_fingerprint: Some(player_fingerprint),
                ..Default::default()
            },
        );
        gui.schedule_freshness_work(FreshnessAction::ResultsPage, key, true, || {
            panic!("stronger coalesced check is rescheduled after the pending digest")
        });

        for _ in 0..1_000 {
            gui.poll_source_check();
            if gui
                .source_check
                .as_ref()
                .is_some_and(|task| task.checks_owned_sources)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let task = gui.source_check.as_ref().unwrap();
        assert!(task.checks_owned_sources);
        assert_eq!(
            task.actions,
            vec![FreshnessAction::ResultsPage, FreshnessAction::StartSearch]
        );
    }

    #[test]
    fn owned_freshness_collects_sources_only_for_results_and_save() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.imported_rolls = true;
        gui.transfer_path = path
            .with_file_name("missing-transfer.gst")
            .display()
            .to_string();
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        let key = gui.current_freshness_key().unwrap();
        let model = gui.app.as_ref().unwrap().model_handle();
        let actions = [
            FreshnessAction::StartSearch,
            FreshnessAction::ResultsPage,
            FreshnessAction::Save(SaveAction::SelectedBuild),
            FreshnessAction::Save(SaveAction::CompleteFront),
        ];

        for action in actions {
            let calls = std::sync::Arc::new(AtomicUsize::new(0));
            let resolver_calls = calls.clone();
            let result = run_freshness_check(
                &key,
                Some(model.as_ref()),
                action.checks_owned_sources(),
                move |model, sources| {
                    resolver_calls.fetch_add(1, Ordering::SeqCst);
                    assert!(sources.player.is_none());
                    inventory_source_fingerprints(model, sources)
                },
            );

            let needs_owned_sources = action.checks_owned_sources();
            assert_eq!(
                calls.load(Ordering::SeqCst),
                usize::from(needs_owned_sources)
            );
            if needs_owned_sources {
                assert_eq!(
                    result.player_save_fingerprint.as_deref(),
                    Some(key.import.save_fingerprint.as_str())
                );
                assert!(result.player_save_error.is_none());
                assert!(result.source_error.is_some());
            } else {
                assert_eq!(
                    result.player_save_fingerprint.as_deref(),
                    Some(key.import.save_fingerprint.as_str())
                );
                assert!(result.source_error.is_none());
            }
        }
    }

    #[test]
    fn owned_player_source_fingerprint_is_bound_to_imported_save() {
        let expected = "imported-save";
        let mut fingerprints = BTreeMap::from([("player.gdc".into(), expected.into())]);
        assert!(owned_player_fingerprint_matches_import(
            &fingerprints,
            expected
        ));

        fingerprints.insert("player.gdc".into(), "replacement-save".into());
        assert!(!owned_player_fingerprint_matches_import(
            &fingerprints,
            expected
        ));
    }

    #[test]
    fn worker_resolved_owned_fingerprints_bind_snapshot_to_import_identity() {
        let (path, _cleanup) = temp_save_path();
        let mut gui = fixture_gui();
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        let request = gui.request().unwrap();
        let mut snapshot = gui.snapshot_for_request(&request).unwrap();
        snapshot.owned_sources = true;
        let player_fingerprint = snapshot.character_save_fingerprint.clone();
        let resolved = BTreeMap::from([
            ("player.gdc".into(), player_fingerprint),
            ("transfers/shared.gst".into(), "stash-digest".into()),
        ]);

        assert!(
            bind_resolved_sources_to_snapshot(&mut snapshot, &resolved, "envelope-digest").is_ok()
        );
        assert_eq!(snapshot.source_fingerprints, resolved);
        assert_eq!(snapshot.envelope_fingerprint, "envelope-digest");

        let mut stale_snapshot = snapshot.clone();
        stale_snapshot.source_fingerprints.clear();
        let stale = BTreeMap::from([("player.gdc".into(), "replacement-digest".into())]);
        assert!(
            bind_resolved_sources_to_snapshot(&mut stale_snapshot, &stale, "new-envelope-digest")
                .is_err()
        );
        assert!(stale_snapshot.source_fingerprints.is_empty());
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
                save_fingerprint: "save-hash".into(),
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
        gui.loaded_game_dir = Some(String::new());
        gui.import_identity = Some(gui.current_import_identity());
        gui
    }

    #[test]
    fn owned_request_only_captures_paths_and_original_import_provenance() {
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.imported_rolls = true;
        gui.envelope_path = "/nonexistent-gdmm-owned-source/inventory.json".into();
        gui.save_path = "/nonexistent-gdmm-owned-source/player.gdc".into();
        gui.transfer_path = "/nonexistent-gdmm-owned-source/transfer.gst".into();
        gui.gdia_path = "/nonexistent-gdmm-owned-source/gdia.json".into();
        let original = serde_json::json!({"source_fingerprints": {"player.gdc": "import-time"}});
        gui.source_metadata = Some(original.clone());
        gui.imported_save_fingerprint = "import-time".into();
        gui.import_identity = Some(gui.current_import_identity());
        // All source paths are nonexistent: any source read/parse here would fail.
        let request = gui
            .request()
            .expect("request construction performs no source I/O");
        let owned = request.owned.unwrap();
        assert!(owned.envelope.is_none());
        assert_eq!(owned.envelope_path, Some(PathBuf::from(&gui.envelope_path)));
        assert_eq!(owned.player, Some(PathBuf::from(&gui.save_path)));
        assert_eq!(owned.transfers, vec![PathBuf::from(&gui.transfer_path)]);
        assert_eq!(owned.gdia, Some(PathBuf::from(&gui.gdia_path)));
        assert_eq!(request.source_metadata, Some(original));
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
        assert!(everything.summary(&[], &[]).contains("equipment layers"));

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
    fn canceled_rerun_keeps_the_previous_result_bundle() {
        let previous = (
            "completed result",
            Some("input snapshot"),
            Some("metadata"),
            Some(2),
        );
        let canceled = ("canceled result", None, None, None);

        let (retained, installed_canceled) = retain_previous_after_cancel(Some(previous), canceled);

        assert_eq!(retained, previous);
        assert!(!installed_canceled);
        assert!(!retained_result_is_stale(false, true));
        assert!(retained_result_is_stale(false, false));
        assert!(retained_result_is_stale(true, true));
    }

    #[test]
    fn invalid_new_search_preserves_previous_selection_context() {
        let mut gui = fixture_gui();
        let (path, _cleanup) = temp_save_path();
        set_test_imported_save(
            &mut gui,
            &path,
            include_bytes!("../../../fixtures/import/sorcerer_fixture.gdc"),
        );
        gui.selected = Some(2);
        gui.selector_text.clear();
        gui.start();
        assert_eq!(gui.selected, Some(2));
        assert!(gui.operation.is_none());
        assert!(gui.source_check.is_some());
        for _ in 0..1_000 {
            gui.poll_source_check();
            if gui.source_check.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(gui.state, RunState::Error);
        assert!(
            gui.error
                .as_deref()
                .is_some_and(|error| error.contains("select at least one"))
        );
    }

    #[test]
    fn imported_input_edits_invalidate_build_and_disable_search() {
        let mut gui = fixture_gui();
        assert!(gui.search_disabled_reason().is_none());

        gui.main_skill = "a different skill".into();
        gui.refresh_import_staleness();

        assert!(gui.build.is_none());
        assert!(gui.import_identity.is_none());
        assert!(
            gui.search_disabled_reason()
                .is_some_and(|reason| { reason.contains("Import a character") })
        );
    }

    #[test]
    fn imported_build_identity_edits_invalidate_import_context() {
        let mut gui = fixture_gui();
        gui.build.as_mut().unwrap().level += 1;
        gui.refresh_import_staleness();

        assert!(gui.build.is_none());
        assert!(gui.import_identity.is_none());
    }

    #[test]
    fn game_path_edits_drop_loaded_runtime_and_require_reload() {
        let mut gui = fixture_gui();
        gui.game_dir = "/another/game".into();
        gui.refresh_import_staleness();

        assert!(gui.app.is_none());
        assert!(gui.loaded_game_dir.is_none());
        assert!(gui.build.is_none());
        assert!(
            gui.search_disabled_reason()
                .is_some_and(|reason| reason.contains("Load Grim Dawn data"))
        );
    }

    #[test]
    fn inventory_source_edits_do_not_require_character_reimport() {
        let mut gui = fixture_gui();
        let request = gui.request().unwrap();
        gui.completed_snapshot = Some(gui.snapshot_for_request(&request).unwrap());
        assert!(gui.completed_result_is_current());

        gui.owned_sources = true;
        gui.imported_rolls = true;
        gui.transfer_path = "/inventory/shared.gst".into();
        gui.refresh_import_staleness();

        assert!(gui.build.is_some());
        assert!(gui.import_identity.is_some());
        assert!(gui.search_disabled_reason().is_none());
        assert!(!gui.completed_result_is_current());
    }

    #[test]
    fn owned_source_identity_reloads_content_fingerprints() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let mut path = std::env::temp_dir();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        path.push(format!("gdmm-gui-source-{unique}.gdc"));
        struct TempFile(PathBuf);
        impl Drop for TempFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = TempFile(path.clone());
        let fixture = fixture_gui();
        let model = fixture.app.as_ref().unwrap().model();
        let sources = gd_app::OwnedSources {
            player: Some(path.clone()),
            ..Default::default()
        };

        std::fs::copy("../../fixtures/import/sorcerer_fixture.gdc", &path).unwrap();
        let first = inventory_source_identity(model, &sources).unwrap().0;
        std::fs::copy("../../fixtures/import/sorcerer_v11_fixture.gdc", &path).unwrap();
        let second = inventory_source_identity(model, &sources).unwrap().0;

        assert_ne!(first.source_fingerprints, second.source_fingerprints);
    }

    #[test]
    fn input_snapshot_contains_typed_run_identity_and_all_budgets() {
        let gui = fixture_gui();
        let request = gui.request().unwrap();
        let snapshot = gui.snapshot_for_request(&request).unwrap();
        assert_eq!(snapshot.character_name, gui.character_name);
        assert_eq!(snapshot.main_skill, gui.main_skill);
        assert_eq!(
            snapshot.character_save_fingerprint,
            gui.imported_save_fingerprint
        );
        assert_eq!(snapshot.selectors, "base:Head,component:Ring1");
        assert_eq!(snapshot.locked_slots, vec!["Head"]);
        assert_eq!(snapshot.change_budgets[0], "2");
        assert_eq!(snapshot.change_budgets[1], "3");
        assert_eq!(snapshot.change_budgets[7], "4");
        assert_eq!(snapshot.change_budgets[8], "5");
        assert!(!snapshot.build_identity.is_empty());
        assert!(!snapshot.data_fingerprint.is_empty());
        assert!(
            serde_json::to_value(snapshot)
                .unwrap()
                .get("source_metadata_fingerprint")
                .is_some()
        );
    }

    #[test]
    fn scope_summary_names_enabled_systems_and_effective_equipment_categories() {
        let scope = ScopeMatrix::preset(ScopePreset::Everything);
        let summary = scope.summary(&[], &[]);
        for label in [
            "skills",
            "devotions",
            "attributes",
            "base items",
            "affixes",
            "Ascended bonuses",
            "components",
            "augments",
            "relic completion bonus",
        ] {
            assert!(summary.contains(label), "missing {label} in {summary}");
        }
    }

    #[test]
    fn scope_summary_counts_effective_locks_and_required_item_fragments() {
        let scope = ScopeMatrix::preset(ScopePreset::Everything);
        let locks = vec!["Head".into(), "Head".into()];
        let item_locks = vec![parse_lock("Ring1:2").unwrap()];

        let summary = scope.summary(&locks, &item_locks);

        assert!(summary.contains("1 frozen slot"), "{summary}");
        assert!(summary.contains("Whole-slot locks: Head"), "{summary}");
        assert!(
            summary.contains("Required item fragments: Ring1 × 2"),
            "{summary}"
        );
    }

    #[test]
    fn matrix_accessibility_names_are_unique_per_slot_and_layer() {
        let names = SLOTS
            .iter()
            .flat_map(|slot| {
                PARTS
                    .iter()
                    .map(|part| matrix_cell_accessible_name(*part, slot.name()))
            })
            .collect::<std::collections::HashSet<_>>();

        assert_eq!(names.len(), SLOTS.len() * PARTS.len());
        assert!(names.contains("Base — Head: allow changes"));
        assert!(names.contains("Relic bonus — Relic: allow changes"));
    }

    #[test]
    fn whole_slot_lock_accessibility_names_are_unique_and_descriptive() {
        let names = SLOTS
            .iter()
            .map(|slot| whole_slot_lock_accessible_name(slot.name()))
            .collect::<std::collections::HashSet<_>>();

        assert_eq!(names.len(), SLOTS.len());
        assert!(names.contains("Head — lock all layers"));
        assert!(names.contains("Ring 1 — lock all layers"));
    }
}
