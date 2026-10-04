use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, TryRecvError},
};

use anyhow::{Context, Result, bail};
use eframe::egui;
use egui_plot::{Legend, Plot, Points};
use gd_app::{Application, ProductImproveRequest, ProductImproveResult, ProductOperationHandle};
use gd_model::build_policy::{
    LockSpec, MutablePart, SlotBaseState, SlotGearPolicy, SlotPartState, Subsystem, UserPolicy,
    parse_only_selectors,
};
use gd_model::build_spec::Build;
use gd_model::items::{Item, SLOTS, Slot};
use gd_model::rolls::RollMode;
use gd_survival::{SurvivalConfig, default_scenarios};

mod settings;
use settings::Settings;

const WIDE_BREAKPOINT: f32 = 1050.0;
const PAPERDOLL_LEFT: [Slot; 7] = [
    Slot::MainHand,
    Slot::Shoulders,
    Slot::Chest,
    Slot::Hands,
    Slot::Legs,
    Slot::Waist,
    Slot::Feet,
];
const PAPERDOLL_RIGHT: [Slot; 7] = [
    Slot::Head,
    Slot::OffHand,
    Slot::Amulet,
    Slot::Medal,
    Slot::Ring1,
    Slot::Ring2,
    Slot::Relic,
];
const PAPERDOLL_FRAME_SLOTS: [(Slot, [f32; 4]); 14] = [
    (Slot::MainHand, [27.0, 18.0, 99.0, 152.0]),
    (Slot::Chest, [27.0, 166.0, 99.0, 270.0]),
    (Slot::Legs, [27.0, 283.0, 99.0, 387.0]),
    (Slot::Ring1, [111.0, 13.0, 150.0, 52.0]),
    (Slot::Ring2, [111.0, 54.0, 150.0, 91.0]),
    (Slot::Head, [162.0, 13.0, 236.0, 86.0]),
    (Slot::Amulet, [250.0, 13.0, 289.0, 52.0]),
    (Slot::Medal, [250.0, 54.0, 289.0, 91.0]),
    (Slot::OffHand, [299.0, 18.0, 372.0, 152.0]),
    (Slot::Shoulders, [299.0, 158.0, 372.0, 230.0]),
    (Slot::Hands, [299.0, 237.0, 372.0, 309.0]),
    (Slot::Feet, [299.0, 315.0, 372.0, 387.0]),
    (Slot::Relic, [111.0, 373.0, 152.0, 412.0]),
    (Slot::Waist, [162.0, 373.0, 236.0, 412.0]),
];
const PARTS: [MutablePart; 7] = [
    MutablePart::Base,
    MutablePart::Prefix,
    MutablePart::Suffix,
    MutablePart::Ascended,
    MutablePart::Components,
    MutablePart::Augments,
    MutablePart::RelicBonus,
];

const EDIT_LAYERS: [ItemLayer; 7] = [
    ItemLayer::Base,
    ItemLayer::Prefix,
    ItemLayer::Suffix,
    ItemLayer::Ascended,
    ItemLayer::Component,
    ItemLayer::Augment,
    ItemLayer::RelicBonus,
];

const GLOBAL_PARTS: [MutablePart; 10] = [
    MutablePart::Base,
    MutablePart::Prefix,
    MutablePart::Suffix,
    MutablePart::Ascended,
    MutablePart::Components,
    MutablePart::Augments,
    MutablePart::RelicBonus,
    MutablePart::Attributes,
    MutablePart::Devotions,
    MutablePart::Skills,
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
    Build,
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

    fn summary(&self, locked_slots: &[String], item_locks: &[LockSpec]) -> Vec<String> {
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
            .zip(["skill points", "Devotions", "attribute points"])
            .filter_map(|(enabled, name)| enabled.then_some(name))
            .collect::<Vec<_>>();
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
        let mut summary = Vec::new();
        if systems.is_empty() && equipment.is_empty() {
            summary.push("No build parts are selected to change.".to_string());
        } else {
            let parts = systems.into_iter().chain(equipment).collect::<Vec<_>>();
            summary.push(format!(
                "This search may change the build's {}.",
                parts.join(", ")
            ));
        }
        if !locked_names.is_empty() {
            summary.push(format!(
                "Equipment slots kept unchanged: {}.",
                locked_names.join(", ")
            ));
        }
        if !item_locks.is_empty() {
            let required = item_locks
                .iter()
                .map(|lock| format!("{} × {}", lock.count, lock.fragment))
                .collect::<Vec<_>>();
            summary.push(format!(
                "Keep these items equipped: {}.",
                required.join(", ")
            ));
        }
        summary
    }
}

struct ImportedCharacter {
    character_name: String,
    source_metadata: serde_json::Value,
    build: Build,
    save_fingerprint: String,
    save_path: String,
    main_skills: Vec<MainSkillChoice>,
    decoded_icons: BTreeMap<String, Result<DecodedIcon, String>>,
}

#[derive(Debug, Clone)]
struct BuildDraft {
    build: Build,
    picker: Option<(gd_model::items::Slot, ItemLayer)>,
    item_filter: String,
    preview_item: Option<String>,
    devotion_filter: String,
    confirm_nominal_rolls: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemPickerPool {
    Base,
    Prefix,
    Suffix,
    Component,
    Augment,
    RelicBonus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ItemPickerLocator {
    pool: ItemPickerPool,
    index: u32,
}

struct ItemPickerTask {
    model: Arc<gd_app::LoadedModel>,
    build: Build,
    slot: Slot,
    layer: ItemLayer,
    receiver: Receiver<Result<Vec<ItemPickerLocator>, ()>>,
}

struct ItemPickerCache {
    model: Arc<gd_app::LoadedModel>,
    build: Build,
    slot: Slot,
    layer: ItemLayer,
    choices: Vec<ItemPickerLocator>,
}

struct ItemPickerFailure {
    model: Arc<gd_app::LoadedModel>,
    build: Build,
    slot: Slot,
    layer: ItemLayer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MainSkillChoice {
    path: String,
    name: String,
    mastery: String,
    hard_rank: u8,
    effective_rank: u8,
    hard_max: u8,
    bitmap: Option<String>,
    unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DecodedIcon {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

struct IconState {
    decoded: Option<DecodedIcon>,
    texture: Option<egui::TextureHandle>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ItemLockInput {
    item_path: Option<String>,
    query: String,
    count: String,
}

#[derive(Debug, Clone)]
struct ItemSuggestion {
    path: String,
    name: String,
    slot: String,
    level: u8,
    owned_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedCatalogKey {
    game_dir: String,
    player_path: String,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedCatalogStamp(BTreeMap<String, String>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnedCatalogStatus {
    Unchecked,
    Loading(OwnedCatalogKey),
    Checking(OwnedCatalogKey),
    Ready(OwnedCatalogKey, OwnedCatalogStamp),
    Stale(OwnedCatalogKey, String),
}

struct OwnedCatalogTask {
    key: OwnedCatalogKey,
    receiver: Receiver<Result<(Vec<ItemSuggestion>, OwnedCatalogStamp)>>,
}

struct OwnedCatalogCheckTask {
    key: OwnedCatalogKey,
    expected: OwnedCatalogStamp,
    receiver: Receiver<Result<OwnedCatalogStamp>>,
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
    import: Option<CharacterImportIdentity>,
    owned_sources: bool,
    player_path: String,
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

impl FreshnessCheckKey {
    fn checks_owned_sources(&self, action: FreshnessAction) -> bool {
        self.owned_sources
            && (action.checks_owned_sources()
                || (action == FreshnessAction::StartSearch && self.import.is_none()))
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
    Loading(Receiver<anyhow::Result<LoadedGameData>>),
    Inspecting(Receiver<anyhow::Result<ImportedCharacter>>),
}

struct LoadedGameData {
    model: gd_app::LoadedModel,
    ui_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_catalog: Vec<ItemSuggestion>,
}

struct Gui {
    page: Page,
    app: Option<Application>,
    ui_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    paperdoll_frame: Option<egui::TextureHandle>,
    paperdoll_frame_loaded: bool,
    item_catalog: Vec<ItemSuggestion>,
    owned_item_catalog: Vec<ItemSuggestion>,
    owned_catalog_status: OwnedCatalogStatus,
    owned_catalog_task: Option<OwnedCatalogTask>,
    owned_catalog_check_task: Option<OwnedCatalogCheckTask>,
    owned_catalog_dirty: bool,
    icons: BTreeMap<String, IconState>,
    loaded_game_dir: Option<String>,
    game_dir: String,
    save_path: String,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
    main_skill: String,
    inspection: Option<ImportedCharacter>,
    selected_main_skill: Option<String>,
    character_name: String,
    build: Option<Build>,
    draft: Option<BuildDraft>,
    item_picker_task: Option<ItemPickerTask>,
    item_picker_cache: Option<ItemPickerCache>,
    item_picker_failure: Option<ItemPickerFailure>,
    selected_equipment_slot: Option<Slot>,
    manual_build: bool,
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
    item_locks: Vec<ItemLockInput>,
    lock_editor_error: Option<String>,
    selector_suggestions_open: bool,
    selector_filter: String,
    start_after_owned_check: bool,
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
    technical_error: Option<String>,
    error_revision: u64,
    allow_navigation_dismissal: bool,
    status: String,
    settings_dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum SourceFreshness {
    #[default]
    Unchecked,
    Checking,
    Current,
    InputsChanged,
    OwnedFilesChanged,
    VerificationFailed(String),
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
            ui_archives: Vec::new(),
            item_archives: Vec::new(),
            paperdoll_frame: None,
            paperdoll_frame_loaded: false,
            item_catalog: Vec::new(),
            owned_item_catalog: Vec::new(),
            owned_catalog_status: OwnedCatalogStatus::Unchecked,
            owned_catalog_task: None,
            owned_catalog_check_task: None,
            owned_catalog_dirty: true,
            icons: BTreeMap::new(),
            loaded_game_dir: None,
            game_dir: String::new(),
            save_path: String::new(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
            main_skill: String::new(),
            inspection: None,
            selected_main_skill: None,
            character_name: String::new(),
            build: None,
            draft: None,
            item_picker_task: None,
            item_picker_cache: None,
            item_picker_failure: None,
            selected_equipment_slot: None,
            manual_build: false,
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
            item_locks: Vec::new(),
            lock_editor_error: None,
            selector_suggestions_open: false,
            selector_filter: String::new(),
            start_after_owned_check: false,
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
            technical_error: None,
            error_revision: 0,
            allow_navigation_dismissal: true,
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

    fn save_freshness_is_active(&self) -> bool {
        !self.manual_build || self.import_identity.is_some()
    }

    fn active_save_identity(&self) -> (&str, &str) {
        if self.save_freshness_is_active() {
            (
                self.save_path.trim(),
                self.imported_save_fingerprint.as_str(),
            )
        } else {
            ("", "")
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
        if self.build.is_none() {
            return Some(
                "Import a character or create a blank build in Configuration first.".into(),
            );
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| self.build.as_ref() != Some(&draft.build))
        {
            return Some("Apply or discard the edited build draft before searching.".into());
        }
        if !self.manual_build
            && (self.import_identity.is_none()
                || self.import_identity.as_ref() != Some(&self.current_import_identity()))
        {
            return Some("The character, save, chosen skill, or game-data path changed. Review the save in Configuration and import it again.".into());
        }
        let build = self.build.as_ref()?;
        if let Some(errors) = self.build_validation_errors(build)
            && !errors.is_empty()
        {
            return Some(format!(
                "Fix {} build validation issue(s) in Build first.",
                errors.len()
            ));
        }
        if build.main_skill.as_deref() != Some(self.main_skill.trim()) {
            return Some("Choose a valid main attack in Build first.".into());
        }
        None
    }

    fn build_validation_errors(&self, build: &Build) -> Option<Vec<String>> {
        let model = self.app.as_ref()?.model();
        let rules = gd_model::devotions::DevotionRules::new(
            &model.devotions.constellations,
            &model.devotions.affinity,
            &model.devotions.names,
        );
        let validator =
            gd_model::validation::BuildValidator::new(&model.trees, &model.items, rules);
        Some(
            validator
                .validate(build)
                .into_iter()
                .filter(|violation| violation.severity == gd_model::validation::Severity::Error)
                .map(|violation| violation.message)
                .collect(),
        )
    }

    fn current_freshness_key(&self) -> Option<FreshnessCheckKey> {
        let import = match self.import_identity.as_ref() {
            Some(import) if import == &self.current_import_identity() => Some(import.clone()),
            Some(_) => return None,
            None if self.manual_build => None,
            None => return None,
        };
        Some(FreshnessCheckKey {
            import,
            owned_sources: self.owned_sources,
            player_path: if self.manual_build && self.import_identity.is_none() {
                self.save_path.trim().to_string()
            } else {
                String::new()
            },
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
        let checks_owned_sources = key.checks_owned_sources(action);
        if key.import.is_none() && !checks_owned_sources {
            if action == FreshnessAction::StartSearch {
                self.start_after_freshness();
            }
            return;
        }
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
        self.status = if key.import.is_some() {
            "Checking the imported save and current sources…".into()
        } else {
            "Checking current owned inventory sources…".into()
        };
        self.source_check = Some(FreshnessCheckTask {
            receiver,
            key,
            actions: vec![action],
            checks_owned_sources,
        });
        self.source_freshness = SourceFreshness::Checking;
        self.error = None;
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
        self.error_revision = self.error_revision.wrapping_add(1);
        self.status = reason;
        self.state = RunState::Error;
        self.page = Page::Configuration;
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
            "The imported character context changed. Return to Configuration, inspect the current save, choose a main skill, and import again.".into()
        };
    }

    fn snapshot_for_request(&self, request: &ProductImproveRequest) -> Result<InputSnapshot> {
        let app = self.app.as_ref().context("load game data first")?;
        let (save_path, character_save_fingerprint) = self.active_save_identity();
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
            save_path: save_path.to_string(),
            character_save_fingerprint: character_save_fingerprint.to_string(),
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
            lock_fragments: self.lock_specs_for_summary(),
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
        let (save_path, character_save_fingerprint) = self.active_save_identity();
        let mut locked_slots = self.locked_slots.clone();
        locked_slots.sort();
        snapshot.game_dir == self.game_dir.trim()
            && snapshot.data_fingerprint == format!("{:016x}", app.model().data_fingerprint())
            && snapshot.character_name == self.character_name
            && snapshot.save_path == save_path
            && snapshot.character_save_fingerprint == character_save_fingerprint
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
            && snapshot.lock_fragments == self.lock_specs_for_summary()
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
                        .any(|action| task.key.checks_owned_sources(*action))
                {
                    for action in task
                        .actions
                        .iter()
                        .copied()
                        .filter(|action| task.key.checks_owned_sources(*action))
                    {
                        self.request_freshness_check(action);
                    }
                    for action in task
                        .actions
                        .iter()
                        .copied()
                        .filter(|action| !task.key.checks_owned_sources(*action))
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
                    SourceFreshness::VerificationFailed(
                        "Freshness check stopped before returning a result.".into(),
                    ),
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
        if key.import.is_some() && result.player_save_error.is_some() {
            self.invalidate_import_for_save(
                "The imported player save could not be read. Check the save path, inspect it in Configuration, then import again.".into(),
            );
            return;
        }
        if let Some(import) = &key.import
            && let Some(player_fingerprint) = result.player_save_fingerprint.as_deref()
        {
            if player_fingerprint != import.save_fingerprint {
                self.invalidate_import_for_save(
                    "Your player save changed after import. Open Configuration, inspect the updated save, choose a main skill, and import again.".into(),
                );
                return;
            }
        } else if key.import.is_some()
            && result.player_save_fingerprint.is_none()
            && result.source_error.is_none()
        {
            self.invalidate_import_for_save(
                "The imported player save could not be read. Check the save path, inspect it in Configuration, then import again.".into(),
            );
            return;
        }
        if let Some(error) = result.source_error {
            self.fail_freshness_check(SourceFreshness::VerificationFailed(error), actions);
            return;
        }
        if key.import.is_some() && result.player_save_fingerprint.is_none() {
            self.invalidate_import_for_save(
                "The imported player save could not be read. Check the save path, inspect it in Configuration, then import again.".into(),
            );
            return;
        }
        let requires_inventory_identity = actions
            .iter()
            .any(|action| key.checks_owned_sources(*action));
        if requires_inventory_identity && result.inventory_identity.is_none() {
            self.fail_freshness_check(
                SourceFreshness::VerificationFailed(
                    "Could not verify owned inventory sources.".into(),
                ),
                actions,
            );
            return;
        }

        for action in actions {
            match action {
                FreshnessAction::SearchPage => {
                    self.source_freshness = SourceFreshness::Current;
                    self.clear_freshness_status();
                }
                FreshnessAction::StartSearch => {
                    if key.checks_owned_sources(FreshnessAction::StartSearch) {
                        self.source_freshness = SourceFreshness::Current;
                        self.clear_freshness_status();
                    }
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
            self.fail_freshness_check(SourceFreshness::InputsChanged, Vec::new());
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
            self.source_freshness = SourceFreshness::OwnedFilesChanged;
            self.verified_save = None;
            self.error = Some("Owned inventory changed; result marked stale.".into());
            self.error_revision = self.error_revision.wrapping_add(1);
            self.status = "Owned inventory changed; result marked stale.".into();
            return false;
        }
        self.source_freshness = SourceFreshness::Current;
        self.clear_freshness_status();
        true
    }

    fn clear_freshness_status(&mut self) {
        if self.status.starts_with("Checking the imported save")
            || self.status.starts_with("Checking current owned inventory")
        {
            self.status.clear();
        }
    }

    fn fail_freshness_check(&mut self, failure: SourceFreshness, actions: Vec<FreshnessAction>) {
        if self.result.is_some() {
            self.result_stale = true;
        }
        if matches!(&failure, SourceFreshness::InputsChanged) {
            self.source_freshness = failure;
            self.error = None;
            self.status.clear();
            self.verified_save = None;
            if actions.contains(&FreshnessAction::StartSearch) {
                self.state = RunState::Error;
            }
            return;
        }
        let error = match &failure {
            SourceFreshness::InputsChanged => {
                "Search inputs changed. Run the search again before saving.".to_string()
            }
            SourceFreshness::OwnedFilesChanged => {
                "Owned inventory files changed since this search. Run it again.".to_string()
            }
            SourceFreshness::VerificationFailed(error) => error.clone(),
            SourceFreshness::Unchecked | SourceFreshness::Checking | SourceFreshness::Current => {
                "Could not verify current sources.".to_string()
            }
        };
        self.source_freshness = failure;
        self.error = Some(error.clone());
        self.error_revision = self.error_revision.wrapping_add(1);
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
    fn current_owned_catalog_key(&self) -> OwnedCatalogKey {
        OwnedCatalogKey {
            game_dir: self.game_dir.trim().to_string(),
            player_path: self.save_path.trim().to_string(),
            transfer_path: self.transfer_path.trim().to_string(),
            gdia_path: self.gdia_path.trim().to_string(),
            envelope_path: self.envelope_path.trim().to_string(),
        }
    }

    fn owned_catalog_error(&self) -> Option<String> {
        if !self.owned_sources {
            return None;
        }
        let current = self.current_owned_catalog_key();
        match &self.owned_catalog_status {
            OwnedCatalogStatus::Ready(key, _) if key == &current => None,
            OwnedCatalogStatus::Loading(key) if key == &current => Some(
                "Checking the selected owned inventory sources. Wait for this check to finish."
                    .into(),
            ),
            OwnedCatalogStatus::Checking(key) if key == &current => Some(
                "Confirming the selected owned inventory is current. Wait for this check to finish."
                    .into(),
            ),
            OwnedCatalogStatus::Stale(key, _) if key == &current => {
        Some("The selected inventory could not be confirmed. Check its files, then refresh the owned inventory.".into())
            }
            _ => Some("Selected owned inventory changed and is being checked.".into()),
        }
    }

    fn owned_catalog_technical_error(&self) -> Option<&str> {
        let current = self.current_owned_catalog_key();
        match &self.owned_catalog_status {
            OwnedCatalogStatus::Stale(key, reason) if key == &current => Some(reason),
            _ => None,
        }
    }

    fn poll_owned_catalog(&mut self) {
        let Some(task) = self.owned_catalog_task.take() else {
            return;
        };
        match task.receiver.try_recv() {
            Ok(Ok((items, stamp))) => {
                if self.owned_sources && task.key == self.current_owned_catalog_key() {
                    self.owned_item_catalog = items;
                    self.owned_catalog_status = OwnedCatalogStatus::Ready(task.key, stamp);
                }
            }
            Ok(Err(error)) => {
                if self.owned_sources && task.key == self.current_owned_catalog_key() {
                    self.owned_item_catalog.clear();
                    self.owned_catalog_status =
                        OwnedCatalogStatus::Stale(task.key, format!("{error:#}"));
                }
            }
            Err(TryRecvError::Empty) => self.owned_catalog_task = Some(task),
            Err(TryRecvError::Disconnected) => {
                if self.owned_sources && task.key == self.current_owned_catalog_key() {
                    self.owned_catalog_status = OwnedCatalogStatus::Stale(
                        task.key,
                        "Inventory check stopped before returning a result.".into(),
                    );
                }
            }
        }
    }

    fn poll_owned_catalog_check(&mut self) {
        let Some(task) = self.owned_catalog_check_task.take() else {
            return;
        };
        match task.receiver.try_recv() {
            Ok(Ok(stamp)) if self.owned_sources && task.key == self.current_owned_catalog_key() => {
                let unchanged = stamp == task.expected;
                if unchanged {
                    self.owned_catalog_status = OwnedCatalogStatus::Ready(task.key, stamp);
                    if self.start_after_owned_check && self.page == Page::Search {
                        self.start_after_owned_check = false;
                        self.status = "Owned inventory is current. Starting the search…".into();
                        self.start();
                    } else {
                        self.start_after_owned_check = false;
                    }
                } else {
                    self.owned_catalog_status = OwnedCatalogStatus::Stale(
                        task.key,
                        "The selected inventory changed. Refreshing suggestions and rechecking item locks.".into(),
                    );
                    self.owned_catalog_dirty = true;
                    self.start_after_owned_check = false;
                }
            }
            Ok(Ok(_)) => self.start_after_owned_check = false,
            Ok(Err(error)) => {
                if self.owned_sources && task.key == self.current_owned_catalog_key() {
                    self.owned_catalog_status = OwnedCatalogStatus::Stale(
                        task.key,
                        format!("could not confirm source freshness: {error:#}"),
                    );
                }
                self.start_after_owned_check = false;
            }
            Err(TryRecvError::Empty) => self.owned_catalog_check_task = Some(task),
            Err(TryRecvError::Disconnected) => {
                if self.owned_sources && task.key == self.current_owned_catalog_key() {
                    self.owned_catalog_status = OwnedCatalogStatus::Stale(
                        task.key,
                        "The source freshness check stopped before returning a result.".into(),
                    );
                }
                self.start_after_owned_check = false;
            }
        }
    }

    fn check_owned_catalog_then_start(&mut self) {
        let key = self.current_owned_catalog_key();
        let OwnedCatalogStatus::Ready(catalog_key, expected) = &self.owned_catalog_status else {
            return;
        };
        if catalog_key != &key || self.owned_catalog_check_task.is_some() {
            return;
        }
        let expected = expected.clone();
        let worker_key = key.clone();
        let (sender, receiver) = mpsc::channel();
        self.owned_catalog_status = OwnedCatalogStatus::Checking(key.clone());
        self.owned_catalog_check_task = Some(OwnedCatalogCheckTask {
            key,
            expected,
            receiver,
        });
        self.start_after_owned_check = true;
        self.status = "Confirming the selected owned inventory before searching…".into();
        std::thread::spawn(move || {
            let _ = sender.send(owned_catalog_stamp(&worker_key));
        });
    }

    fn sync_owned_catalog(&mut self) {
        if !self.owned_sources {
            self.owned_item_catalog.clear();
            self.owned_catalog_task = None;
            self.owned_catalog_check_task = None;
            self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
            self.owned_catalog_dirty = true;
            self.start_after_owned_check = false;
            return;
        }
        if self.page != Page::Search {
            self.owned_catalog_dirty = true;
            return;
        }
        if self.owned_catalog_task.is_some() {
            return;
        }
        if self.owned_catalog_check_task.is_some() {
            return;
        }
        let key = self.current_owned_catalog_key();
        if !self.owned_catalog_dirty
            && matches!(&self.owned_catalog_status,
                OwnedCatalogStatus::Loading(current) | OwnedCatalogStatus::Checking(current) | OwnedCatalogStatus::Ready(current, _) | OwnedCatalogStatus::Stale(current, _) if current == &key
            )
        {
            return;
        }
        self.owned_item_catalog.clear();
        if self.loaded_game_dir.as_deref() != Some(key.game_dir.as_str()) {
            self.owned_catalog_status = OwnedCatalogStatus::Stale(
                key,
                "Reload game data after changing the game-data path.".into(),
            );
            return;
        }
        let Some(app) = self.app.as_ref() else {
            self.owned_catalog_status = OwnedCatalogStatus::Stale(
                key,
                "Load game data before checking owned inventory.".into(),
            );
            return;
        };
        let model = app.model_handle();
        let worker_key = key.clone();
        let (sender, receiver) = mpsc::channel();
        self.owned_catalog_status = OwnedCatalogStatus::Loading(key.clone());
        self.owned_catalog_task = Some(OwnedCatalogTask { key, receiver });
        self.owned_catalog_dirty = false;
        std::thread::spawn(move || {
            let _ = sender.send(owned_item_catalog(&model, &worker_key));
        });
    }

    fn item_lock_specs(&self) -> Result<Vec<LockSpec>> {
        let Some(app) = self.app.as_ref() else {
            return if self
                .item_locks
                .iter()
                .all(|row| row.item_path.is_none() && row.query.is_empty())
            {
                Ok(Vec::new())
            } else {
                bail!("load game data before choosing required items")
            };
        };
        let mut totals = BTreeMap::<String, (String, u32)>::new();
        for row in &self.item_locks {
            if row.item_path.is_none() && row.query.trim().is_empty() && row.count.trim().is_empty()
            {
                bail!("choose an item and required copy count, or remove this row");
            }
            let path = row
                .item_path
                .as_deref()
                .context("choose an item from the suggestions")?;
            let item = app
                .model()
                .items
                .by_path
                .get(path)
                .and_then(|id| app.model().items.items.get(*id as usize))
                .filter(|item| app.model().items.is_player_usable(&item.path))
                .context("selected item is not a player-usable base item")?;
            if self.owned_sources {
                if let Some(error) = self.owned_catalog_error() {
                    bail!("{error}");
                }
                if !self
                    .owned_item_catalog
                    .iter()
                    .any(|candidate| candidate.path == item.path)
                {
                    bail!("selected item is not present in the selected owned inventory sources");
                }
            }
            let count = parse_u64(&row.count, "required item count")?;
            let count =
                u32::try_from(count).context("required item count must fit a 32-bit number")?;
            if count == 0 {
                bail!("required item count must be at least 1");
            }
            let key = item.name.to_ascii_lowercase();
            let entry = totals.entry(key).or_insert_with(|| (item.name.clone(), 0));
            entry.1 = entry
                .1
                .checked_add(count)
                .context("combined required item count is too large")?;
        }
        let locks = totals
            .into_values()
            .map(|(fragment, count)| LockSpec { fragment, count })
            .collect::<Vec<_>>();
        if self.owned_sources {
            for lock in &locks {
                let available = self.owned_item_match_count(&lock.fragment);
                if lock.count as usize > available {
                    bail!(
                        "selected owned sources contain {available} matching copies of {}; the lock requires {}",
                        lock.fragment,
                        lock.count
                    );
                }
            }
        }
        Ok(locks)
    }

    fn can_start_search(&self) -> bool {
        self.selector_error.is_none()
            && self.scope.canonical().is_some()
            && self.item_lock_specs().is_ok()
            && self.owned_catalog_error().is_none()
    }

    fn lock_specs_for_summary(&self) -> String {
        self.item_lock_specs()
            .map(|mut locks| {
                locks.sort_by(|a, b| a.fragment.cmp(&b.fragment));
                serde_json::to_string(&locks).unwrap_or_default()
            })
            .unwrap_or_else(|_| "invalid required items".into())
    }

    fn ensure_scenario(&mut self) {
        if self.encounter.is_empty() {
            self.encounter = "sustained-boss".to_string();
        }
    }

    fn invalidate_context(&mut self) {
        self.build = None;
        self.draft = None;
        self.manual_build = false;
        self.character_name.clear();
        self.main_skill.clear();
        self.inspection = None;
        self.selected_main_skill = None;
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
        self.ui_archives.clear();
        self.item_archives.clear();
        self.paperdoll_frame = None;
        self.paperdoll_frame_loaded = false;
        self.item_catalog.clear();
        self.owned_item_catalog.clear();
        self.owned_catalog_task = None;
        self.owned_catalog_check_task = None;
        self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
        self.owned_catalog_dirty = true;
        self.start_after_owned_check = false;
        self.icons.clear();
        self.loaded_game_dir = None;
        self.invalidate_context();
        let game_dir = PathBuf::from(self.game_dir.trim());
        let (sender, receiver) = mpsc::channel();
        self.background = Some(BackgroundTask::Loading(receiver));
        self.state = RunState::Loading;
        self.error = None;
        self.status = "Loading game data and skill icons in the background…".into();
        std::thread::spawn(move || {
            let result = gd_app::load_model(&game_dir).map(|model| {
                let ui_archives = open_ui_archives(&game_dir);
                let item_archives = open_item_archives(&game_dir);
                let item_catalog = player_item_catalog(&model);
                LoadedGameData {
                    model,
                    ui_archives,
                    item_archives,
                    item_catalog,
                }
            });
            let _ = sender.send(result);
        });
    }

    fn inspect_save(&mut self) {
        if self.operation.is_some() || self.background.is_some() {
            self.set_error(
                "Wait for the current operation to finish before inspecting another save.".into(),
            );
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
        self.inspection = None;
        self.selected_main_skill = None;
        let model = self.app.as_ref().expect("checked above").model_handle();
        let save_path = PathBuf::from(self.save_path.trim());
        let ui_archives = self.ui_archives.clone();
        let cached_icons = self
            .icons
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let (sender, receiver) = mpsc::channel();
        self.background = Some(BackgroundTask::Inspecting(receiver));
        self.state = RunState::Loading;
        self.error = None;
        self.status = "Reading the save and finding skills used by this character…".into();
        std::thread::spawn(move || {
            let result =
                inspect_character_with_model(&model, &save_path, &ui_archives, &cached_icons);
            let _ = sender.send(result);
        });
    }

    fn import_character(&mut self) {
        let Some(mut inspected) = self.inspection.take() else {
            self.set_error("Inspect the player save before importing the character.".into());
            return;
        };
        let Some(path) = self.selected_main_skill.clone() else {
            self.inspection = Some(inspected);
            self.set_error("Choose one of the character's invested skills first.".into());
            return;
        };
        if inspected.save_path != self.save_path.trim()
            || !inspected
                .main_skills
                .iter()
                .any(|choice| choice.path == path && choice.unavailable_reason.is_none())
        {
            self.inspection = Some(inspected);
            self.selected_main_skill = None;
            self.set_error("The save or selected skill changed. Inspect the save again.".into());
            return;
        }
        inspected.build.main_skill = Some(path.clone());
        self.invalidate_context();
        self.character_name = inspected.character_name;
        self.main_skill = path;
        self.source_metadata = Some(inspected.source_metadata);
        self.build = Some(inspected.build.clone());
        self.draft = Some(BuildDraft {
            build: inspected.build,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });
        self.manual_build = false;
        self.imported_save_fingerprint = inspected.save_fingerprint;
        self.import_identity = Some(self.current_import_identity());
        self.import_stale_reason = None;
        self.state = RunState::Ready;
        self.error = None;
        self.status = format!("{} is ready to improve.", self.character_name);
        self.page = Page::Build;
    }

    fn start_blank_build(&mut self) {
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            self.set_error("Load the current game-data path before starting a build.".into());
            return;
        }
        let Some(model) = self.app.as_ref().map(Application::model) else {
            self.set_error("Load Grim Dawn game data before starting a build.".into());
            return;
        };
        if model.trees.len() < 2 {
            self.set_error("The loaded game data does not contain two mastery trees.".into());
            return;
        }
        let mut build = Build {
            level: 100,
            classes: [model.trees[0].id, model.trees[1].id],
            ..Build::default()
        };
        build.gear = Default::default();
        self.invalidate_context();
        self.manual_build = true;
        self.owned_sources = false;
        self.imported_rolls = false;
        self.character_name = "Blank build".into();
        self.draft = Some(BuildDraft {
            build,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });
        self.scope = ScopeMatrix::preset(ScopePreset::Everything);
        self.locked_slots.clear();
        self.sync_selector_from_scope();
        self.page = Page::Build;
        self.status =
            "Blank build created. Choose masteries, allocate skills, then apply it.".into();
        self.error = None;
    }

    fn apply_build_draft(&mut self) {
        let Some(mut draft) = self.draft.take() else {
            return;
        };
        let Some(errors) = self.build_validation_errors(&draft.build) else {
            self.draft = Some(draft);
            self.set_error("Load Grim Dawn game data before applying this build.".into());
            return;
        };
        if !errors.is_empty() {
            self.draft = Some(draft);
            self.error = Some(format!(
                "Fix the build errors before applying: {}",
                errors.join("; ")
            ));
            self.error_revision = self.error_revision.wrapping_add(1);
            return;
        }
        let gear_changed = self
            .build
            .as_ref()
            .is_some_and(|baseline| baseline.gear != draft.build.gear);
        let used_imported_rolls = self.imported_rolls;
        if gear_changed && used_imported_rolls && !draft.confirm_nominal_rolls {
            self.draft = Some(draft);
            self.error = Some(
                "Confirm the roll change before applying edited equipment. Edited equipment cannot keep exact imported rolls.".into(),
            );
            self.error_revision = self.error_revision.wrapping_add(1);
            return;
        }
        if gear_changed {
            draft.build.rolls.clear();
            self.owned_sources = false;
            self.imported_rolls = false;
            self.import_identity = None;
        }
        self.main_skill = draft.build.main_skill.clone().unwrap_or_default();
        self.selected_main_skill = draft.build.main_skill.clone();
        self.build = Some(draft.build.clone());
        self.manual_build = true;
        self.clear_result_context();
        if self.import_identity.is_some() {
            self.import_identity = Some(self.current_import_identity());
        }
        self.draft = Some(draft);
        self.error = None;
        self.status = if gear_changed && self.source_metadata.is_some() {
            "Gear edits use hypothetical nominal rolls and clear imported seeds; exact-owned search is off. The source save stays as history and no longer gates Search.".into()
        } else if gear_changed && used_imported_rolls {
            "Build applied. Equipment changes use hypothetical nominal rolls; exact owned search is off.".into()
        } else if gear_changed {
            "Build applied. Previous item roll seeds were cleared because equipment changed.".into()
        } else {
            "Build applied as the new search baseline.".into()
        };
        self.state = RunState::Ready;
    }

    fn poll_background(&mut self) {
        let Some(task) = self.background.take() else {
            return;
        };
        match task {
            BackgroundTask::Loading(receiver) => match receiver.try_recv() {
                Ok(Ok(loaded)) => {
                    self.app = Some(Application::new(loaded.model));
                    self.ui_archives = loaded.ui_archives;
                    self.item_archives = loaded.item_archives;
                    self.item_catalog = loaded.item_catalog;
                    self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
                    self.loaded_game_dir = Some(self.game_dir.trim().to_string());
                    self.state = RunState::Empty;
                    self.error = None;
                    self.status = "Game data loaded. Import a player save.".into();
                }
                Ok(Err(error)) => {
                    self.set_error_with_details(
                        "Game data could not be loaded. Check the Configuration paths and try again.",
                        format!("{error:#}"),
                    );
                }
                Err(TryRecvError::Empty) => {
                    self.background = Some(BackgroundTask::Loading(receiver));
                }
                Err(TryRecvError::Disconnected) => {
                    self.set_error("Game-data loader stopped before returning a result.".into());
                }
            },
            BackgroundTask::Inspecting(receiver) => {
                match receiver.try_recv() {
                    Ok(Ok(imported)) => {
                        let mut imported = imported;
                        for (bitmap, decoded) in std::mem::take(&mut imported.decoded_icons) {
                            let decoded = decoded.ok();
                            self.icons.entry(bitmap).or_insert(IconState {
                                decoded,
                                texture: None,
                            });
                        }
                        self.selected_main_skill = None;
                        self.inspection = Some(imported);
                        self.state = RunState::Empty;
                        self.error = None;
                        self.status = "Save read. Choose a skill shown in the character's build, then import.".into();
                    }
                    Ok(Err(error)) => {
                        self.set_error_with_details(
                            player_save_recovery_message(&error),
                            format!("{error:#}"),
                        );
                    }
                    Err(TryRecvError::Empty) => {
                        self.background = Some(BackgroundTask::Inspecting(receiver));
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.set_error("Save reader stopped before returning a result.".into());
                    }
                }
            }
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
        let build = self.build.clone().context("import a player save first")?;
        if build.main_skill.is_none() || self.main_skill.trim().is_empty() {
            bail!("choose a main attack skill in Build first");
        }
        if let Some(errors) = self.build_validation_errors(&build)
            && !errors.is_empty()
        {
            bail!("build is invalid: {}", errors.join("; "));
        }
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
        policy.gear.legacy_locks = self.item_lock_specs()?;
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
                self.set_error_with_details(
                    "Search inputs could not be verified. Check the selected source files and try again.",
                    format!("{error:#}"),
                );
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
            "legacy_locks": request.policy.gear.legacy_locks.clone(),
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
                self.technical_error = None;
                self.status = "Searching for build improvements…".into();
            }
            Err(error) => {
                self.selected = self.selected_before_run.take().or(self.selected);
                self.set_error_with_details(
                    "Search could not start. Review the build, search scope, and source settings.",
                    format!("{error:#}"),
                );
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
                                self.source_freshness = SourceFreshness::OwnedFilesChanged;
                                self.selected = self.selected_before_run.take().or(self.selected);
                                self.error = Some(
                                    "Owned inventory changed during search; the new result was withheld.".into(),
                                );
                                self.error_revision = self.error_revision.wrapping_add(1);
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
                    self.selected = self.selected_before_run.take().or(self.selected);
                    self.result_stale = retained_result_is_stale(
                        self.result_stale,
                        self.completed_result_is_current(),
                    );
                    self.set_search_error(error);
                }
            }
        }
    }

    fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.error_revision = self.error_revision.wrapping_add(1);
        self.technical_error = None;
        self.state = RunState::Error;
        self.status = if self.result.is_some() {
            "The previous completed result is still available.".into()
        } else {
            "No result was created.".into()
        };
    }

    fn set_error_with_details(&mut self, message: &str, details: String) {
        self.set_error(message.to_string());
        self.technical_error = Some(details);
    }

    fn draw_error(&mut self, ui: &mut egui::Ui) {
        let Some(message) = self.error.as_deref() else {
            return;
        };
        let mut dismiss = false;
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(egui::Color32::LIGHT_RED, message);
            dismiss = ui.small_button("Dismiss").clicked();
        });
        if let Some(details) = &self.technical_error {
            egui::CollapsingHeader::new("Technical details")
                .default_open(false)
                .show(ui, |ui| {
                    ui.monospace(details);
                });
        }
        if dismiss {
            self.error = None;
            self.technical_error = None;
        }
    }

    fn set_search_error(&mut self, error: anyhow::Error) {
        self.error_revision = self.error_revision.wrapping_add(1);
        if let Some(gd_app::ProductError::BaselineUsesUnsupportedEffects { effects }) =
            error.downcast_ref::<gd_app::ProductError>()
        {
            let mut effects_text = effects
                .iter()
                .map(|effect| {
                    let name = self
                        .localized_effect_name(&effect.record)
                        .unwrap_or_else(|| "An effect on this character".into());
                    if effect.relevance == gd_evaluator::confidence::Relevance::Headline {
                        format!(
                            "{name} affects damage, but gdmm does not calculate this effect yet."
                        )
                    } else {
                        format!("{name} is not calculated by gdmm yet.")
                    }
                })
                .collect::<Vec<_>>();
            effects_text.sort();
            effects_text.dedup();
            let affected = if effects_text.is_empty() {
                "The character includes at least one effect gdmm cannot model yet.".to_string()
            } else {
                format!(
                    "Effects gdmm cannot model yet:\n• {}",
                    effects_text.join("\n• ")
                )
            };
            self.error = Some(format!(
                "gdmm could not calculate part of this character's effects, so it did not make recommendations.\n{affected}\nTry a different character/build or wait for support for the listed effect."
            ));
            self.technical_error = Some(
                effects
                    .iter()
                    .map(|effect| {
                        format!(
                            "{} | {} | {} | {}",
                            effect.record,
                            effect.mechanic,
                            effect.relevance.label(),
                            effect.reason,
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        } else {
            self.error = Some(
                "Search could not finish. Check the build and selected sources, then try again. No new recommendations were made.".into(),
            );
            self.technical_error = Some(format!("{error:#}"));
        }
        self.state = RunState::Error;
        self.status = if self.result.is_some() {
            "Your previous recommendations remain available. No new recommendations were made."
                .into()
        } else {
            "No recommendations were made.".into()
        };
    }

    fn localized_effect_name(&self, record_path: &str) -> Option<String> {
        let model = self.app.as_ref()?.model();
        if let Some(skill) = model
            .trees
            .iter()
            .flat_map(|tree| &tree.skills)
            .find(|skill| skill.path == record_path)
            && let Some(name) = skill
                .name_tag
                .as_deref()
                .and_then(|tag| model.store.display_name(tag))
        {
            return Some(name.to_string());
        }
        if let Some(item) = model
            .items
            .items
            .iter()
            .chain(&model.items.augments)
            .chain(&model.items.components)
            .chain(&model.items.prefixes)
            .chain(&model.items.suffixes)
            .chain(&model.items.relic_bonuses)
            .find(|item| item.path == record_path)
        {
            return Some(item.name.clone());
        }
        let record = model.store.get(record_path)?;
        ["skillDisplayName", "itemName", "displayName"]
            .iter()
            .find_map(|field_name| {
                record
                    .fields
                    .iter()
                    .find(|field| field.name == *field_name)
                    .and_then(|field| {
                        field.values.iter().find_map(|value| match value {
                            gd_data::record::FieldValue::Str(tag) => {
                                model.store.display_name(tag).map(str::to_string)
                            }
                            _ => None,
                        })
                    })
            })
    }

    fn confidence_player_summary(
        &self,
        report: &gd_evaluator::confidence::ConfidenceReport,
    ) -> (&'static str, String) {
        use gd_evaluator::confidence::Confidence;

        let confidence = report.absolute();
        let label = match confidence {
            Confidence::Unsupported => "Unable to verify",
            Confidence::Approximate => "Approximate",
            Confidence::CaptureValidated | Confidence::RuleValidated | Confidence::Modeled => {
                "Supported"
            }
        };
        let reason = match confidence {
            Confidence::Unsupported | Confidence::Approximate => report
                .components()
                .iter()
                .find(|component| component.confidence == confidence)
                .and_then(|component| self.localized_effect_name(&component.record))
                .map(|name| match confidence {
                    Confidence::Unsupported => format!(
                        "gdmm cannot calculate part of {name}'s effect yet, so this result may be incomplete."
                    ),
                    _ => format!(
                        "gdmm estimates part of {name}'s effect, so this result may differ from the game."
                    ),
                })
                .unwrap_or_else(|| match confidence {
                    Confidence::Unsupported => "gdmm cannot calculate part of this build's effects yet, so this result may be incomplete.".into(),
                    _ => "gdmm estimates part of this build's effects, so this result may differ from the game.".into(),
                }),
            _ => "No approximate or uncalculated effect was found for this result.".into(),
        };
        (label, reason)
    }

    fn draw_navigation(&mut self, ui: &mut egui::Ui) {
        let previous_page = self.page;
        let search_reason = self.search_disabled_reason();
        ui.horizontal(|ui| {
            ui.heading("gdmm");
            ui.add_space(16.0);
            ui.selectable_value(&mut self.page, Page::Configuration, "Configuration");
            ui.add_enabled_ui(self.app.is_some(), |ui| {
                ui.selectable_value(&mut self.page, Page::Build, "Build");
            });
            let search = ui.add_enabled(
                search_reason.is_none(),
                egui::SelectableLabel::new(self.page == Page::Search, "Search"),
            );
            if search.clicked() {
                self.navigate_to(Page::Search);
            }
            if let Some(reason) = &search_reason {
                search.on_disabled_hover_text(reason);
            }
            let results = ui.add_enabled(
                self.result.is_some(),
                egui::SelectableLabel::new(self.page == Page::Results, "Results"),
            );
            if results.clicked() {
                self.navigate_to(Page::Results);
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
        if previous_page != self.page && self.allow_navigation_dismissal {
            self.clear_error();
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

    fn draw_main_skill_picker(&mut self, ui: &mut egui::Ui) {
        let Some(inspection) = &self.inspection else {
            return;
        };
        if inspection.save_path != self.save_path.trim() {
            return;
        }
        ui.separator();
        ui.label("Choose a main action for evaluation");
        ui.small(format!(
            "{} · level {}",
            inspection.character_name, inspection.build.level
        ));
        let available = inspection
            .main_skills
            .iter()
            .filter(|choice| choice.unavailable_reason.is_none())
            .cloned()
            .collect::<Vec<_>>();
        let unavailable = inspection
            .main_skills
            .iter()
            .filter(|choice| choice.unavailable_reason.is_some())
            .cloned()
            .collect::<Vec<_>>();
        if available.is_empty() && unavailable.is_empty() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "No invested, unlocked damaging attack skills were found in this character's masteries.",
            );
            return;
        }
        let mut by_mastery = BTreeMap::<String, Vec<MainSkillChoice>>::new();
        for choice in available {
            by_mastery
                .entry(choice.mastery.clone())
                .or_default()
                .push(choice);
        }
        for (mastery, choices) in by_mastery {
            ui.group(|ui| {
                ui.strong(mastery);
                ui.horizontal_wrapped(|ui| {
                    for choice in choices {
                        self.draw_skill_icon(ui, choice.bitmap.as_deref());
                        let selected =
                            self.selected_main_skill.as_deref() == Some(choice.path.as_str());
                        let label = format!(
                            "{} · hard {} · effective {}/{}",
                            choice.name, choice.hard_rank, choice.effective_rank, choice.hard_max
                        );
                        if ui.selectable_label(selected, label).clicked() {
                            self.selected_main_skill = Some(choice.path.clone());
                        }
                    }
                });
            });
        }
        if !unavailable.is_empty() {
            ui.collapsing("Unavailable actions", |ui| {
                for choice in unavailable {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} · {}", choice.name, choice.mastery));
                        ui.colored_label(
                            egui::Color32::YELLOW,
                            choice.unavailable_reason.as_deref().unwrap_or_default(),
                        );
                    });
                }
            });
        }
        ui.horizontal(|ui| {
            let ready = self.selected_main_skill.as_deref().is_some_and(|path| {
                self.inspection.as_ref().is_some_and(|inspection| {
                    inspection
                        .main_skills
                        .iter()
                        .any(|skill| skill.path == path && skill.unavailable_reason.is_none())
                })
            });
            if ui
                .add_enabled(ready, egui::Button::new("Import character"))
                .clicked()
            {
                self.import_character();
            }
            ui.small(
                "Mastery skills must be invested and unlocked; item actions must be actively granted by equipped gear.",
            );
        });
    }

    fn draw_skill_icon(&mut self, ui: &mut egui::Ui, bitmap: Option<&str>) {
        const SIZE: f32 = 32.0;
        let Some(bitmap) = bitmap else {
            draw_missing_skill_icon(ui, SIZE);
            return;
        };
        if let Some(texture) = cached_icon_texture_id(
            &mut self.icons,
            ui.ctx(),
            &self.ui_archives,
            bitmap,
            "skill-icon",
            load_skill_icon,
        ) {
            ui.add(egui::Image::new((texture, egui::vec2(SIZE, SIZE))));
        } else {
            draw_missing_skill_icon(ui, SIZE);
        }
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
                if ui
                    .add_enabled(
                        self.app.is_some()
                            && self.loaded_game_dir.as_deref() == Some(self.game_dir.trim()),
                        egui::Button::new("Start blank build"),
                    )
                    .clicked()
                {
                    self.start_blank_build();
                }
            });
            ui.add_space(8.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Character");
                let save_changed = Self::path_row(ui, "Character save (player.gdc)", &mut self.save_path, false, "gdc");
                self.settings_dirty |= save_changed;
                if save_changed {
                    self.inspection = None;
                    self.selected_main_skill = None;
                }
                ui.horizontal(|ui| {
                    if ui.button("Inspect save").clicked() {
                        self.inspect_save();
                    }
                    if self.background.is_some() {
                        ui.spinner();
                    }
                });
                if let Some(reason) = &self.import_stale_reason {
                    ui.colored_label(egui::Color32::YELLOW, reason);
                    ui.small("Choose Inspect save to read the updated character, then choose its main skill and import again.");
                }
                self.draw_main_skill_picker(ui);
                if !self.character_name.is_empty() {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, format!("Ready to improve: {}", self.character_name));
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
        if self.error.is_some() {
            self.draw_error(ui);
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

    fn lock_all_search_changes(&mut self) {
        self.apply_preset(ScopePreset::Clear);
        self.locked_slots.clear();
    }

    fn unlock_all_search_changes(&mut self) {
        self.apply_preset(ScopePreset::Everything);
        self.locked_slots.clear();
    }

    fn draw_build_editor(&mut self, ui: &mut egui::Ui, wide: bool) {
        let Some(model) = self.app.as_ref().map(Application::model_handle) else {
            ui.heading("Build");
            ui.label("Load Grim Dawn data in Configuration first.");
            return;
        };
        ui.heading("Build editor");
        ui.label("Edit a draft, then apply it as the baseline used by Search.");
        if self.draft.is_none()
            && let Some(build) = self.build.clone()
        {
            self.draft = Some(BuildDraft {
                build,
                picker: None,
                item_filter: String::new(),
                preview_item: None,
                devotion_filter: String::new(),
                confirm_nominal_rolls: false,
            });
        }
        let Some(mut draft) = self.draft.take() else {
            ui.label("Start a blank build or import a character in Configuration.");
            return;
        };
        if self.operation.is_some() {
            ui.label("Build editing is paused until the current search finishes.");
            self.draft = Some(draft);
            return;
        }

        egui::Frame::group(ui.style()).show(ui, |ui| {
            self.draw_manual_equipment(ui, &mut draft, &model, wide);
        });
        ui.add_space(12.0);
        self.draw_scope(ui);
        egui::CollapsingHeader::new("Skills, masteries, attributes and devotions")
            .default_open(false)
            .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Character level");
            ui.add(egui::DragValue::new(&mut draft.build.level).range(1..=100));
            ui.label(format!(
                "{} skill/mastery points · {} attribute points",
                gd_model::charsheet::skill_points_total(draft.build.level),
                gd_model::charsheet::attribute_points_total(draft.build.level)
            ));
        });
        if let Some(source_level) = self
            .source_metadata
            .as_ref()
            .and_then(|source| source.get("level"))
            .and_then(serde_json::Value::as_u64)
            .filter(|level| *level != u64::from(draft.build.level))
        {
            ui.small(format!(
                "Imported save level {source_level}; current build level is {}.",
                draft.build.level
            ));
        }
        ui.horizontal_wrapped(|ui| {
            let original_classes = draft.build.classes;
            for class_slot in 0..2 {
                let other = draft.build.classes[1 - class_slot];
                ui.label(format!("Mastery {}", class_slot + 1));
                egui::ComboBox::from_id_salt(("mastery", class_slot))
                    .selected_text(
                        model
                            .trees
                            .iter()
                            .find(|tree| tree.id == draft.build.classes[class_slot])
                            .map(|tree| tree.name.as_str())
                            .unwrap_or("Choose mastery"),
                    )
                    .show_ui(ui, |ui| {
                        for tree in &model.trees {
                            ui.add_enabled_ui(tree.id != other, |ui| {
                                ui.selectable_value(
                                    &mut draft.build.classes[class_slot],
                                    tree.id,
                                    &tree.name,
                                );
                            });
                        }
                    });
            }
            if draft.build.classes != original_classes {
                let selectable = model
                    .trees
                    .iter()
                    .filter(|tree| draft.build.classes.contains(&tree.id))
                    .flat_map(|tree| tree.skills.iter().map(|skill| skill.path.as_str()))
                    .collect::<std::collections::HashSet<_>>();
                draft
                    .build
                    .skills
                    .points
                    .retain(|path, _| selectable.contains(path.as_str()));
                if draft
                    .build
                    .main_skill
                    .as_deref()
                    .is_some_and(|path| !selectable.contains(path))
                {
                    draft.build.main_skill = None;
                }
            }
        });
        if draft.build.classes[0] == draft.build.classes[1] {
            ui.colored_label(egui::Color32::LIGHT_RED, "Choose two different masteries.");
        } else {
            for class_slot in 0..2 {
                let Some(tree) = model
                    .trees
                    .iter()
                    .find(|tree| tree.id == draft.build.classes[class_slot])
                else {
                    continue;
                };
                egui::CollapsingHeader::new(format!("{} skills", tree.name))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Mastery points");
                            ui.add(
                                egui::DragValue::new(&mut draft.build.mastery[class_slot])
                                    .range(0..=50),
                            );
                        });
                        egui::Grid::new(("skill_points", tree.id))
                            .striped(true)
                            .show(ui, |ui| {
                                for skill in &tree.skills {
                                    let mut points = draft
                                        .build
                                        .skills
                                        .points
                                        .get(&skill.path)
                                        .copied()
                                        .unwrap_or_default();
                                    ui.label(&skill.name);
                                    ui.add(
                                        egui::DragValue::new(&mut points)
                                            .range(0..=skill.max_level),
                                    );
                                    ui.label(format!(
                                        "{}/{} · requires {} mastery",
                                        points, skill.max_level, skill.mastery_req
                                    ));
                                    if points == 0 {
                                        draft.build.skills.points.remove(&skill.path);
                                    } else {
                                        draft
                                            .build
                                            .skills
                                            .points
                                            .insert(skill.path.clone(), points);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
        }
        let choices = allocated_main_skills(&draft.build, &model.trees, &model);
        let chosen_name = draft
            .build
            .main_skill
            .as_deref()
            .and_then(|path| choices.iter().find(|choice| choice.path == path))
            .map(|choice| choice.name.as_str())
            .unwrap_or("Choose an invested attack skill");
        ui.label("Main attack used to score damage");
        egui::ComboBox::from_id_salt("build_main_skill")
            .selected_text(chosen_name)
            .show_ui(ui, |ui| {
                for choice in &choices {
                    ui.selectable_value(
                        &mut draft.build.main_skill,
                        Some(choice.path.clone()),
                        format!(
                            "{} · {} · {}/{}",
                            choice.name, choice.mastery, choice.hard_rank, choice.hard_max
                        ),
                    );
                }
            });
        if choices.is_empty() {
            ui.small("Invest in a verified damaging attack and meet its mastery requirement to select it.");
        }

        egui::CollapsingHeader::new("Attributes and devotions")
            .default_open(true)
            .show(ui, |ui| {
                ui.strong("Attributes");
                let names = ["Physique", "Cunning", "Spirit"];
                let budget = gd_model::charsheet::attribute_points_total(draft.build.level);
                let spent = draft.build.attributes.iter().map(|value| u32::from(*value)).sum::<u32>();
                ui.label(format!("{spent}/{budget} points allocated"));
                ui.horizontal_wrapped(|ui| {
                    for (index, name) in names.iter().enumerate() {
                        ui.label(*name);
                        ui.add(egui::DragValue::new(&mut draft.build.attributes[index]).range(0..=budget));
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong("Devotion stars");
                    let devotion_points = if draft.build.devotions.points_spent > 0 {
                        draft.build.devotions.points_spent
                    } else {
                        draft.build.devotions.stars.len() as u32
                    };
                    ui.label(format!("{devotion_points}/{} points", gd_model::devotions::DEVOTION_POINT_BUDGET));
                    ui.text_edit_singleline(&mut draft.devotion_filter);
                });
                if !draft.build.devotions.constellations.is_empty() {
                    ui.small("This build uses complete constellations. Select them below, or switch to exact stars.");
                    if ui.button("Switch to exact stars").clicked() {
                        draft.build.devotions.stars = draft
                            .build
                            .devotions
                            .constellations
                            .iter()
                            .filter_map(|path| model.devotions.constellations.get(path))
                            .flatten()
                            .cloned()
                            .collect();
                        draft.build.devotions.constellations.clear();
                        draft.build.devotions.points_spent = 0;
                    }
                } else {
                    ui.small("Exact star selection uses the shared devotion affinity and point-budget validator.");
                    egui::ScrollArea::vertical()
                        .id_salt("devotion_editor")
                        .max_height(240.0)
                        .show(ui, |ui| {
                            let query = draft.devotion_filter.trim().to_ascii_lowercase();
                            let mut constellations = model.devotions.names.iter().collect::<Vec<_>>();
                            constellations.sort_by(|left, right| left.1.cmp(right.1));
                            for (path, name) in constellations {
                                if !query.is_empty()
                                    && !name.to_ascii_lowercase().contains(&query)
                                    && !path.to_ascii_lowercase().contains(&query)
                                {
                                    continue;
                                }
                                let Some(stars) = model.devotions.constellations.get(path) else {
                                    continue;
                                };
                                ui.collapsing(name, |ui| {
                                    for star in stars {
                                        let mut selected = draft.build.devotions.stars.contains(star);
                                        let label = devotion_star_name(&model.store, star);
                                        if ui.checkbox(&mut selected, label).changed() {
                                            if selected {
                                                draft.build.devotions.stars.push(star.clone());
                                            } else {
                                                draft.build.devotions.stars.retain(|path| path != star);
                                            }
                                            draft.build.devotions.points_spent = 0;
                                        }
                                    }
                                });
                            }
                        });
                }
            });

            });
        let choices = allocated_main_skills(&draft.build, &model.trees, &model);
        self.draw_item_picker(ui.ctx(), &mut draft, &model);

        let errors = self
            .build_validation_errors(&draft.build)
            .unwrap_or_default();
        if !errors.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, "Build needs attention:");
            for error in errors.iter().take(8) {
                ui.small(format!("• {error}"));
            }
            if errors.len() > 8 {
                ui.small(format!("and {} more", errors.len() - 8));
            }
        }
        let gear_changed = self
            .build
            .as_ref()
            .is_some_and(|baseline| baseline.gear != draft.build.gear);
        if gear_changed && self.imported_rolls {
            ui.checkbox(
                &mut draft.confirm_nominal_rolls,
                "I understand edited equipment switches this build to hypothetical nominal rolls and clears its imported roll seeds.",
            );
        }
        let valid_main_skill = draft.build.main_skill.as_deref().is_some_and(|path| {
            choices
                .iter()
                .any(|choice| choice.path == path && choice.unavailable_reason.is_none())
        });
        let can_apply = errors.is_empty() && valid_main_skill;
        if errors.is_empty() && !valid_main_skill {
            ui.small("Choose an invested, verified attack before applying this build.");
        }
        let mut apply = false;
        let mut discard = false;
        let mut open_search = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.heading("Draft actions");
            ui.horizontal_wrapped(|ui| {
                apply = ui
                    .add_enabled(can_apply, egui::Button::new("Apply as search baseline"))
                    .clicked();
                discard = ui.button("Discard draft").clicked();
                if self.build.is_some() {
                    open_search = ui.button("Open Search").clicked();
                }
            });
        });
        if apply {
            self.draft = Some(draft);
            self.apply_build_draft();
        } else if discard {
            self.draft = self.build.clone().map(|build| BuildDraft {
                build,
                picker: None,
                item_filter: String::new(),
                preview_item: None,
                devotion_filter: String::new(),
                confirm_nominal_rolls: false,
            });
            self.error = None;
            self.status = "Draft changes discarded.".into();
        } else {
            self.draft = Some(draft);
            if open_search {
                self.navigate_to(Page::Search);
            }
        }
        if self.error.is_some() {
            self.draw_error(ui);
        } else if !self.status.is_empty() {
            ui.small(&self.status);
        }
    }

    fn draw_manual_equipment(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut BuildDraft,
        model: &gd_app::LoadedModel,
        wide: bool,
    ) {
        ui.heading("Equipment");
        ui.small("Select a slot to inspect its item and edit its layers.");
        let selected_slot = *self.selected_equipment_slot.get_or_insert(Slot::Head);
        if let Some(frame) = self.paperdoll_frame_texture(ui.ctx()) {
            self.draw_framed_paperdoll(ui, draft, model, selected_slot, frame);
        } else {
            let doll_width = ui.available_width() * if wide { 0.48 } else { 1.0 };
            if wide {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(doll_width, 450.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| self.draw_paperdoll(ui, &draft.build, model, selected_slot),
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        self.draw_selected_equipment(ui, draft, model, selected_slot);
                    });
                });
            } else {
                self.draw_paperdoll(ui, &draft.build, model, selected_slot);
                ui.separator();
                self.draw_selected_equipment(ui, draft, model, selected_slot);
            }
        }
        if self.scope.canonical().unwrap_or_default() != self.selector_text.trim() {
            self.sync_selector_from_scope();
        }
    }

    fn paperdoll_frame_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if !self.paperdoll_frame_loaded {
            self.paperdoll_frame_loaded = true;
            self.paperdoll_frame = load_equipment_frame(&self.ui_archives).ok().map(|frame| {
                ctx.load_texture(
                    "manual-equipment-frame",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [frame.width, frame.height],
                        &frame.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
        }
        self.paperdoll_frame.as_ref().map(egui::TextureHandle::id)
    }

    fn draw_framed_paperdoll(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut BuildDraft,
        model: &gd_app::LoadedModel,
        selected_slot: Slot,
        frame: egui::TextureId,
    ) {
        const FRAME_WIDTH: f32 = 664.0;
        const FRAME_HEIGHT: f32 = 428.0;
        let width = ui.available_width().min(960.0);
        let scale = width / FRAME_WIDTH;
        let size = egui::vec2(width, FRAME_HEIGHT * scale);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().image(
            frame,
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        for (slot, [left, top, right, bottom]) in PAPERDOLL_FRAME_SLOTS {
            let slot_rect = egui::Rect::from_min_max(
                rect.min + egui::vec2(left * scale, top * scale),
                rect.min + egui::vec2(right * scale, bottom * scale),
            );
            ui.push_id(("paperdoll_slot", slot.name()), |ui| {
                let item = slot_base_item(model, &draft.build, slot);
                let response = ui.put(
                    slot_rect,
                    egui::Button::new("")
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(egui::Stroke::new(
                            if selected_slot == slot { 3.0 } else { 2.0 },
                            item.map(|item| classification_color(item.classification))
                                .unwrap_or(egui::Color32::GRAY),
                        )),
                );
                let item_name = item
                    .map(|item| item_display_name(item, &item.path).0)
                    .unwrap_or_else(|| "Empty".into());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        selected_slot == slot,
                        format!("{} slot: {item_name}", pretty_slot(slot.name())),
                    )
                });
                let clicked = response.clicked();
                response.on_hover_text(format!("{} slot: {item_name}", pretty_slot(slot.name())));
                if clicked {
                    self.selected_equipment_slot = Some(slot);
                }
                let icon_size = slot_rect.width().min(slot_rect.height()) * 0.58;
                let icon_rect = egui::Rect::from_center_size(
                    slot_rect.center(),
                    egui::vec2(icon_size, icon_size),
                );
                if let Some(item) = item {
                    self.paint_item_icon(ui.ctx(), ui.painter(), model, item, icon_rect);
                } else {
                    self.paint_slot_placeholder(ui.ctx(), ui.painter(), slot, icon_rect);
                }
            });
        }
        let details_rect = egui::Rect::from_min_max(
            rect.min + egui::vec2(396.0 * scale, 44.0 * scale),
            rect.min + egui::vec2(643.0 * scale, 416.0 * scale),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(details_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_width(details_rect.width());
                egui::ScrollArea::vertical()
                    .id_salt(("paperdoll_details", selected_slot.name()))
                    .max_height(details_rect.height())
                    .show(ui, |ui| {
                        self.draw_selected_equipment(ui, draft, model, selected_slot);
                    });
            },
        );
    }

    fn draw_paperdoll(
        &mut self,
        ui: &mut egui::Ui,
        build: &Build,
        model: &gd_app::LoadedModel,
        selected_slot: Slot,
    ) {
        let width = ui.available_width();
        let side_width = ((width - 220.0) / 2.0).clamp(145.0, 220.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(side_width);
                for slot in PAPERDOLL_LEFT {
                    self.draw_paperdoll_slot(ui, build, model, slot, selected_slot);
                }
            });
            self.draw_character_silhouette(ui, (width - side_width * 2.0).max(180.0));
            ui.vertical(|ui| {
                ui.set_width(side_width);
                for slot in PAPERDOLL_RIGHT {
                    self.draw_paperdoll_slot(ui, build, model, slot, selected_slot);
                }
            });
        });
    }

    fn draw_paperdoll_slot(
        &mut self,
        ui: &mut egui::Ui,
        build: &Build,
        model: &gd_app::LoadedModel,
        slot: Slot,
        selected_slot: Slot,
    ) {
        ui.push_id(("equipment_slot", slot.name()), |ui| {
            let item = slot_base_item(model, build, slot);
            let color = item
                .map(|item| classification_color(item.classification))
                .unwrap_or(egui::Color32::DARK_GRAY);
            let selected = selected_slot == slot;
            egui::Frame::group(ui.style())
                .stroke(egui::Stroke::new(if selected { 2.0 } else { 1.0 }, color))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if let Some(item) = item {
                            self.draw_item_icon(ui, model, item, 36.0);
                        } else {
                            self.draw_slot_placeholder(ui, slot, 36.0);
                        }
                        ui.vertical(|ui| {
                            let name = item
                                .map(|item| item_display_name(item, &item.path).0)
                                .unwrap_or_else(|| "Empty".into());
                            if ui
                                .selectable_label(
                                    selected,
                                    format!("{}\n{name}", pretty_slot(slot.name())),
                                )
                                .clicked()
                            {
                                self.selected_equipment_slot = Some(slot);
                            }
                        });
                    });
                });
        });
    }

    fn draw_character_silhouette(&self, ui: &mut egui::Ui, width: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 420.0), egui::Sense::hover());
        let painter = ui.painter();
        let center = rect.center().x;
        let top = rect.top() + 10.0;
        let fill = egui::Color32::from_rgb(55, 59, 68);
        let outline = egui::Stroke::new(2.0, egui::Color32::from_rgb(100, 106, 118));
        painter.circle_filled(egui::pos2(center, top + 34.0), 25.0, fill);
        painter.circle_stroke(egui::pos2(center, top + 34.0), 25.0, outline);
        let torso =
            egui::Rect::from_center_size(egui::pos2(center, top + 137.0), egui::vec2(76.0, 150.0));
        painter.rect_filled(torso, 18.0, fill);
        painter.rect_stroke(torso, 18.0, outline);
        for (x, end_y) in [(-1.0, top + 284.0), (1.0, top + 284.0)] {
            let hip = egui::pos2(center + x * 22.0, top + 205.0);
            let knee = egui::pos2(center + x * 28.0, top + 300.0);
            let foot = egui::pos2(center + x * 32.0, end_y + 55.0);
            painter.line_segment([hip, knee], egui::Stroke::new(30.0, fill));
            painter.line_segment([knee, foot], egui::Stroke::new(26.0, fill));
        }
        for x in [-1.0, 1.0] {
            let shoulder = egui::pos2(center + x * 34.0, top + 86.0);
            let elbow = egui::pos2(center + x * 64.0, top + 158.0);
            let hand = egui::pos2(center + x * 72.0, top + 216.0);
            painter.line_segment([shoulder, elbow], egui::Stroke::new(23.0, fill));
            painter.line_segment([elbow, hand], egui::Stroke::new(19.0, fill));
        }
        painter.text(
            egui::pos2(center, rect.bottom() - 10.0),
            egui::Align2::CENTER_BOTTOM,
            "Character",
            egui::FontId::proportional(13.0),
            egui::Color32::GRAY,
        );
    }

    fn draw_selected_equipment(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut BuildDraft,
        model: &gd_app::LoadedModel,
        slot: Slot,
    ) {
        ui.push_id(("equipment_editor", slot.name()), |ui| {
            ui.heading(pretty_slot(slot.name()));
            if let Some(item) = slot_base_item(model, &draft.build, slot) {
                self.draw_item_icon(ui, model, item, 48.0);
                ui.label(item_display_name(item, &item.path).0);
                ui.small(format!("Level {} · {:?}", item.level, item.classification));
                draw_item_stats(ui, model, item);
            } else {
                ui.label("No base item equipped.");
            }
            let slot_index = SLOTS
                .iter()
                .position(|candidate| *candidate == slot)
                .unwrap_or(0);
            let mut slot_locked = self.locked_slots.iter().any(|name| name == slot.name());
            let response = ui.checkbox(&mut slot_locked, "Lock this slot in Search");
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    ui.is_enabled(),
                    slot_locked,
                    whole_slot_lock_accessible_name(slot.name()),
                )
            });
            if response.changed() {
                if slot_locked {
                    self.locked_slots.push(slot.name().to_string());
                } else {
                    self.locked_slots.retain(|name| name != slot.name());
                }
            }
            ui.separator();
            for (part_index, layer) in EDIT_LAYERS.iter().copied().enumerate() {
                if layer == ItemLayer::RelicBonus && slot != Slot::Relic {
                    continue;
                }
                let value = build_layer_path(&draft.build, slot, layer).map(str::to_string);
                let applicable = layer_picker_available(model, &draft.build, slot, layer);
                ui.push_id(layer.label(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(item) =
                            value.as_deref().and_then(|path| item_for_path(model, path))
                        {
                            self.draw_item_icon(ui, model, item, 24.0);
                        } else if layer == ItemLayer::Base {
                            self.draw_slot_placeholder(ui, slot, 24.0);
                        } else {
                            ui.weak("◇");
                        }
                        ui.label(layer.label());
                        let name = value
                            .as_deref()
                            .map(|path| item_value_name(model, path))
                            .unwrap_or_else(|| match (layer, applicable) {
                                (ItemLayer::Prefix, true) => "+ Prefix".into(),
                                (ItemLayer::Suffix, true) => "+ Suffix".into(),
                                (_, true) => "Empty".into(),
                                (_, false) => "Not available".into(),
                            });
                        let button = ui.add_enabled(applicable, egui::Button::new(name).wrap());
                        if button.clicked() {
                            draft.picker = Some((slot, layer));
                            draft.item_filter.clear();
                            draft.preview_item =
                                build_layer_path(&draft.build, slot, layer).map(str::to_string);
                        }
                        if let Some(path) = &value {
                            button.on_hover_text(item_preview(model, path, layer));
                        }
                        let cell = &mut self.scope.cells[slot_index][part_index];
                        let mut layer_locked = !*cell;
                        ui.add_enabled_ui(!slot_locked, |ui| {
                            if draw_lock_toggle(
                                ui,
                                &mut layer_locked,
                                &format!("{} {}", pretty_slot(slot.name()), layer.label()),
                            ) {
                                *cell = !layer_locked;
                            }
                        });
                    });
                });
            }
        });
    }

    fn clear_error(&mut self) {
        self.error = None;
        self.technical_error = None;
    }

    fn navigate_to(&mut self, page: Page) {
        self.page = page;
        if self.allow_navigation_dismissal {
            self.clear_error();
        }
    }

    fn draw_item_picker(
        &mut self,
        ctx: &egui::Context,
        draft: &mut BuildDraft,
        model: &Arc<gd_app::LoadedModel>,
    ) {
        let Some((slot, layer)) = draft.picker else {
            return;
        };
        let choices = self.ensure_item_picker_candidates(model, &draft.build, slot, layer);
        let failed = self.item_picker_failure.as_ref().is_some_and(|failure| {
            picker_context_matches(
                &failure.model,
                &failure.build,
                failure.slot,
                failure.layer,
                model,
                &draft.build,
                slot,
                layer,
            )
        });
        let waiting_for_previous_scan = self.item_picker_task.as_ref().is_some_and(|task| {
            !picker_context_matches(
                &task.model,
                &task.build,
                task.slot,
                task.layer,
                model,
                &draft.build,
                slot,
                layer,
            )
        });
        let mut open = true;
        let mut close_picker = false;
        let mut retry_picker = false;
        let mut selected: Option<Option<String>> = None;
        egui::Window::new(format!("Choose {} · {}", layer.label(), pretty_slot(slot.name())))
            .id(egui::Id::new(("manual_item_picker", slot.name(), layer.label())))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(680.0, 520.0))
            .show(ctx, |ui| {
                ui.label("Search by item name, stat, or record path");
                ui.small(format!(
                    "Target: {} · {}. Candidates are checked against this slot and its equipped base item.",
                    pretty_slot(slot.name()),
                    layer.label()
                ));
                let Some(choices) = choices.as_ref() else {
                    if failed {
                        ui.label("The compatible item list could not be prepared.");
                        if ui.button("Retry list preparation").clicked() {
                            retry_picker = true;
                        }
                    } else {
                        ui.label(if waiting_for_previous_scan {
                        "Updating the build context. The previous item scan will be discarded before this list is prepared."
                    } else {
                        "Finding compatible items… The picker remains open while the list is prepared."
                    });
                    }
                    if ui.button("Close picker").clicked() {
                        close_picker = true;
                    }
                    return;
                };
                let items = choices
                    .iter()
                    .filter_map(|choice| item_picker_item(model, *choice))
                    .collect::<Vec<_>>();
                ui.text_edit_singleline(&mut draft.item_filter);
                let query = draft.item_filter.trim().to_ascii_lowercase();
                let filtered = items
                    .iter()
                    .copied()
                    .filter(|item| {
                        query.is_empty()
                            || item.name.to_ascii_lowercase().contains(&query)
                            || item.path.to_ascii_lowercase().contains(&query)
                            || item.stats.iter().any(|(index, _)| model.vocab.name(*index).to_ascii_lowercase().contains(&query))
                    })
                    .take(100)
                    .collect::<Vec<_>>();
                ui.label(format!("{} matching items", filtered.len()));
                egui::ScrollArea::vertical()
                    .id_salt(("manual_item_picker_results", slot.name(), layer.label()))
                    .max_height(350.0)
                    .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Empty").clicked() {
                            selected = Some(None);
                        }
                        ui.small("No item in this layer");
                    });
                    for item in &filtered {
                        ui.push_id(("item_choice", item.path.as_str()), |ui| {
                            let required_level = item.reqs[0];
                            let available_at_level = item_available_at_build_level(item, &draft.build);
                            ui.horizontal(|ui| {
                                self.draw_item_icon(ui, model, item, 32.0);
                                let response = ui.add_enabled(
                                    available_at_level,
                                    egui::SelectableLabel::new(
                                        draft.preview_item.as_deref() == Some(item.path.as_str()),
                                        item_display_name(item, &item.path).0,
                                    ),
                                );
                                if response.clicked() {
                                    draft.preview_item = Some(item.path.clone());
                                }
                                let level = if required_level > 0 {
                                    format!("requires level {required_level}")
                                } else {
                                    "no level requirement".into()
                                };
                                let candidate_details = if layer == ItemLayer::Base {
                                    format!(
                                        "For {} · {level} · {:?}",
                                        pretty_slot(slot.name()),
                                        item.classification
                                    )
                                } else {
                                    format!("For {} · {level}", pretty_slot(slot.name()))
                                };
                                let level_response = ui.small(candidate_details);
                                if !available_at_level {
                                    level_response.on_hover_text(format!(
                                        "This item requires level {required_level}; the current build is level {}.",
                                        draft.build.level
                                    ));
                                }
                            });
                        });
                    }
                    if filtered.is_empty() {
                        ui.label("No legal item choices match this search.");
                    }
                    });
                ui.separator();
                ui.small("Item stats are record values; final build values can vary with level, attachments, and rolls.");
                if let Some(item) = draft.preview_item.as_deref()
                    .and_then(|path| items.iter().copied().find(|item| item.path == path))
                    .filter(|item| item_available_at_build_level(item, &draft.build))
                {
                    draw_item_stats(ui, model, item);
                    if ui.button("Equip selected item").clicked() {
                        selected = Some(Some(item.path.clone()));
                    }
                } else {
                    ui.small("Select a result to inspect its item stats.");
                }
            });
        if !open || close_picker {
            draft.picker = None;
        }
        if retry_picker {
            self.item_picker_failure = None;
        }
        if let Some(value) = selected {
            set_build_layer(&mut draft.build, slot, layer, value.as_deref());
            draft.picker = None;
        }
    }

    fn ensure_item_picker_candidates(
        &mut self,
        model: &Arc<gd_app::LoadedModel>,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
    ) -> Option<Vec<ItemPickerLocator>> {
        if self.item_picker_failure.as_ref().is_some_and(|failure| {
            !picker_context_matches(
                &failure.model,
                &failure.build,
                failure.slot,
                failure.layer,
                model,
                build,
                slot,
                layer,
            )
        }) {
            self.item_picker_failure = None;
        }
        if self.item_picker_failure.as_ref().is_some_and(|failure| {
            picker_context_matches(
                &failure.model,
                &failure.build,
                failure.slot,
                failure.layer,
                model,
                build,
                slot,
                layer,
            )
        }) {
            return None;
        }
        if let Some(cache) = &self.item_picker_cache
            && picker_context_matches(
                &cache.model,
                &cache.build,
                cache.slot,
                cache.layer,
                model,
                build,
                slot,
                layer,
            )
        {
            return Some(cache.choices.clone());
        }
        if self.item_picker_task.is_none() {
            let model = Arc::clone(model);
            let build = build.clone();
            let worker_model = Arc::clone(&model);
            let worker_build = build.clone();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let choices = item_picker_candidates(&worker_model, &worker_build, slot, layer);
                let _ = sender.send(Ok(choices));
            });
            self.item_picker_task = Some(ItemPickerTask {
                model,
                build,
                slot,
                layer,
                receiver,
            });
        }
        None
    }

    fn poll_item_picker_candidates(&mut self) {
        let Some(task) = self.item_picker_task.as_ref() else {
            return;
        };
        let received = match task.receiver.try_recv() {
            Ok(choices) => Some(choices),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(task) = self.item_picker_task.take() else {
            return;
        };
        let current_model = self.app.as_ref().map(Application::model_handle);
        let current_context = self.draft.as_ref().and_then(|draft| {
            let (slot, layer) = draft.picker?;
            let model = current_model.as_ref()?;
            Some((model, &draft.build, slot, layer))
        });
        let context_is_current = current_context.is_some_and(|(model, build, slot, layer)| {
            picker_context_matches(
                &task.model,
                &task.build,
                task.slot,
                task.layer,
                model,
                build,
                slot,
                layer,
            )
        });
        if context_is_current {
            if let Some(Ok(choices)) = received {
                self.item_picker_failure = None;
                self.item_picker_cache = Some(ItemPickerCache {
                    model: task.model,
                    build: task.build,
                    slot: task.slot,
                    layer: task.layer,
                    choices,
                });
            } else {
                self.item_picker_failure = Some(ItemPickerFailure {
                    model: task.model,
                    build: task.build,
                    slot: task.slot,
                    layer: task.layer,
                });
            }
        }
    }

    fn draw_item_icon(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        item: &Item,
        size: f32,
    ) {
        ui.push_id(("item_icon", item.slot.name(), item.path.as_str()), |ui| {
            let texture = item_bitmap(model, item).and_then(|bitmap| {
                cached_icon_texture_id(
                    &mut self.icons,
                    ui.ctx(),
                    &self.item_archives,
                    &bitmap,
                    "item-icon",
                    load_item_icon,
                )
            });
            if let Some(texture) = texture {
                ui.add(egui::Image::new((texture, egui::vec2(size, size))));
            } else {
                self.draw_slot_placeholder(ui, item.slot, size);
            }
        });
    }

    fn draw_slot_placeholder(&mut self, ui: &mut egui::Ui, slot: Slot, size: f32) {
        ui.push_id(("slot_placeholder", slot.name()), |ui| {
            let texture = slot_placeholder_bitmap(slot).and_then(|bitmap| {
                cached_icon_texture_id(
                    &mut self.icons,
                    ui.ctx(),
                    &self.ui_archives,
                    bitmap,
                    "slot-icon",
                    load_skill_icon,
                )
            });
            if let Some(texture) = texture {
                ui.add(egui::Image::new((texture, egui::vec2(size, size))));
            } else {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                paint_missing_icon(ui.painter(), rect, "+");
                response.on_hover_text(format!("{} slot", pretty_slot(slot.name())));
            }
        });
    }

    fn paint_item_icon(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        model: &gd_app::LoadedModel,
        item: &Item,
        rect: egui::Rect,
    ) {
        let texture = item_bitmap(model, item).and_then(|bitmap| {
            cached_icon_texture_id(
                &mut self.icons,
                ctx,
                &self.item_archives,
                &bitmap,
                "item-icon",
                load_item_icon,
            )
        });
        if let Some(texture) = texture {
            painter.image(
                texture,
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            self.paint_slot_placeholder(ctx, painter, item.slot, rect);
        }
    }

    fn paint_slot_placeholder(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        slot: Slot,
        rect: egui::Rect,
    ) {
        let texture = slot_placeholder_bitmap(slot).and_then(|bitmap| {
            cached_icon_texture_id(
                &mut self.icons,
                ctx,
                &self.ui_archives,
                bitmap,
                "slot-icon",
                load_skill_icon,
            )
        });
        if let Some(texture) = texture {
            painter.image(
                texture,
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            paint_missing_icon(painter, rect, "+");
        }
    }

    fn draw_encounter(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Encounter");
            self.ensure_scenario();
            ui.label("Selected encounter").on_hover_text(
                "This encounter provides the survival score. The optional minimum applies only to this encounter.",
            );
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
                ui.horizontal(|ui| {
                    ui.label("How survival across encounters is scored");
                    ui.button("?")
                        .on_hover_text(aggregation_description(self.aggregation));
                });
                egui::ComboBox::from_id_salt("aggregation")
                    .selected_text(aggregation_label(self.aggregation))
                    .show_ui(ui, |ui| {
                        for index in 0..5 {
                            ui.selectable_value(
                                &mut self.aggregation,
                                index,
                                aggregation_label(index),
                            );
                        }
                    });
                ui.small(format!(
                    "{}. The results plot shows the selected encounter individually: {}.",
                    aggregation_description(self.aggregation),
                    pretty_scenario(&self.encounter)
                ));
                ui.small("Damage execution uses the shared practical profile.");
            });
        });
    }

    fn draw_scope(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Search locks and allowed changes");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Lock all").clicked() {
                    self.lock_all_search_changes();
                }
                if ui.button("Unlock all").clicked() {
                    self.unlock_all_search_changes();
                }
            });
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

    fn draw_advanced_search(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Advanced selectors and item locks").show(ui, |ui| {
            ui.label("Advanced allowed-change selectors");
            let response = ui.add(
                egui::TextEdit::multiline(&mut self.selector_text)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            let request_suggestions = response.has_focus()
                && ui.input(|input| input.modifiers.ctrl && input.key_pressed(egui::Key::Space));
            if request_suggestions {
                self.selector_suggestions_open = true;
            }
            ui.horizontal(|ui| {
                if ui.button("Browse selectors").clicked() {
                    self.selector_suggestions_open = !self.selector_suggestions_open;
                }
                ui.small("Ctrl+Space opens selector suggestions while this field is focused.");
            });
            if response.changed() {
                self.selector_suggestions_open = false;
                match ScopeMatrix::parse(self.selector_text.trim()) {
                    Ok(scope) => {
                        self.scope = scope;
                        self.selector_error = None;
                    }
                    Err(error) => self.selector_error = Some(error.to_string()),
                }
            }
            let current_token = self.selector_text.rsplit(',').next().unwrap_or_default().trim();
            if response.has_focus() && !current_token.is_empty() {
                let suggestions = selector_suggestions(current_token, 8);
                if !suggestions.is_empty() {
                    ui.label("Suggestions");
                    for suggestion in suggestions {
                        ui.horizontal(|ui| {
                            let response = ui.button(&suggestion.value);
                            let response = response.on_hover_text(&suggestion.description);
                            if response.clicked() {
                                self.selector_text = replace_current_selector(
                                    &self.selector_text,
                                    &suggestion.value,
                                );
                                self.selector_suggestions_open = false;
                                self.apply_selector_text();
                            }
                            ui.small(&suggestion.description);
                        });
                    }
                } else {
                    ui.small("No matching selector. Check the part name or slot, or browse the selector list.");
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Apply selectors").clicked() {
                    self.apply_selector_text();
                }
                ui.small("Choose a suggestion or type comma-separated selectors.");
            });
            if let Some(error) = &self.selector_error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            if let Ok(Some(warning)) = frozen_selector_warning(
                (!self.selector_text.trim().is_empty()).then_some(self.selector_text.trim()),
                &self.locked_slots,
            ) {
                ui.colored_label(egui::Color32::YELLOW, warning);
            }
            self.draw_item_locks(ui);
        });
        if self.selector_suggestions_open {
            self.draw_selector_browser(ui.ctx());
        }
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

    fn draw_selector_browser(&mut self, ctx: &egui::Context) {
        let mut open = self.selector_suggestions_open;
        let mut selected = None;
        egui::Window::new("Browse allowed-change selectors")
            .id(egui::Id::new("selector_browser"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(560.0, 380.0))
            .show(ctx, |ui| {
                ui.label("Filter by selector or description");
                ui.text_edit_singleline(&mut self.selector_filter);
                let query = self.selector_filter.trim().to_ascii_lowercase();
                let choices = selector_catalog()
                    .into_iter()
                    .filter(|choice| {
                        query.is_empty()
                            || choice.value.to_ascii_lowercase().contains(&query)
                            || choice.description.to_ascii_lowercase().contains(&query)
                    })
                    .collect::<Vec<_>>();
                let has_choices = !choices.is_empty();
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for choice in choices {
                            ui.horizontal(|ui| {
                                if ui.button(&choice.value).clicked() {
                                    selected = Some(choice.value.clone());
                                }
                                ui.label(&choice.description);
                            });
                        }
                        if !has_choices {
                            ui.label("No matching selectors.");
                        }
                    });
            });
        self.selector_suggestions_open = open;
        if let Some(value) = selected {
            self.selector_text = replace_current_selector(&self.selector_text, &value);
            self.selector_suggestions_open = false;
            self.selector_filter.clear();
            self.apply_selector_text();
        }
    }

    fn draw_item_locks(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label("Keep specific equipment items equipped");
        ui.small(
            "Choose a name and set how many matching items must remain equipped. The item lock matches base items whose in-game name contains the selected name.",
        );
        let suggestions = if self.owned_sources {
            self.owned_item_catalog.clone()
        } else {
            self.item_catalog.clone()
        };
        if self.owned_sources {
            let refreshing =
                self.owned_catalog_task.is_some() || self.owned_catalog_check_task.is_some();
            if ui
                .add_enabled(!refreshing, egui::Button::new("Refresh owned inventory"))
                .clicked()
            {
                self.owned_catalog_dirty = true;
                self.status = "Refreshing the selected owned inventory…".into();
            }
        }
        if let Some(error) = self.owned_catalog_error() {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        let mut remove_row = None;
        for index in 0..self.item_locks.len() {
            let row = &self.item_locks[index];
            let matches = if row.item_path.is_some() {
                suggestions
                    .iter()
                    .find(|item| Some(item.path.as_str()) == row.item_path.as_deref())
                    .map(|item| {
                        if self.owned_sources {
                            self.owned_item_match_count(&item.name)
                        } else {
                            self.equipped_item_match_count(&item.name)
                        }
                    })
            } else {
                None
            };
            ui.group(|ui| {
                ui.label("Item name to match");
                let changed = ui.text_edit_singleline(&mut self.item_locks[index].query).changed();
                if changed {
                    self.item_locks[index].item_path = None;
                }
                ui.label("Minimum copies to keep equipped");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.item_locks[index].count).desired_width(64.0));
                    if ui.small_button("Remove").clicked() {
                        remove_row = Some(index);
                    }
                });
                let query = self.item_locks[index].query.trim().to_ascii_lowercase();
                if self.item_locks[index].item_path.is_none() && !query.is_empty() {
                    let hits = suggestions
                        .iter()
                        .filter(|item| item.name.to_ascii_lowercase().contains(&query))
                        .take(8)
                        .collect::<Vec<_>>();
                    for item in hits {
                        let owned_suffix = item
                            .owned_count
                            .map(|count| format!("  ·  {count} owned"))
                            .unwrap_or_default();
                        if ui
                            .button(format!("{}  ·  {}  ·  level {}{}", item.name, item.slot, item.level, owned_suffix))
                            .on_hover_text("Player-usable base item. Its name becomes the match used by the existing item-lock rule.")
                            .clicked()
                        {
                            self.item_locks[index].item_path = Some(item.path.clone());
                            self.item_locks[index].query = item.name.clone();
                        }
                    }
                }
                if let Some(equipped) = matches {
                    if let Ok(count) = self.item_locks[index].count.trim().parse::<u32>() {
                        ui.small(if self.owned_sources {
                            format!("Selected owned sources: {equipped} copies; required: {count}.")
                        } else {
                            format!("Current character: {equipped} name matches equipped; required: {count}.")
                        });
                        if count as usize > equipped {
                            ui.colored_label(egui::Color32::YELLOW, format!("Only {equipped} matching copies are available; the lock requires {count}."));
                        }
                    } else {
                        ui.small("Enter a whole number for the required copies.");
                    }
                } else if self.item_locks[index].item_path.is_none() {
                    ui.small("Choose a listed item name to use it as a requirement.");
                }
            });
        }
        if let Some(index) = remove_row {
            self.item_locks.remove(index);
        }
        if ui.button("Add required item").clicked() {
            self.item_locks.push(ItemLockInput {
                count: "1".into(),
                ..Default::default()
            });
        }
        match self.item_lock_specs() {
            Ok(_) => self.lock_editor_error = None,
            Err(error) => {
                self.lock_editor_error = Some(error.to_string());
            }
        }
        if let Some(error) = &self.lock_editor_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn equipped_item_match_count(&self, fragment: &str) -> usize {
        let Some(build) = &self.build else { return 0 };
        let Some(app) = &self.app else { return 0 };
        build
            .gear
            .items
            .values()
            .filter(|path| {
                app.model()
                    .items
                    .by_path
                    .get(*path)
                    .and_then(|id| app.model().items.items.get(*id as usize))
                    .is_some_and(|item| lock_name_matches(&item.name, fragment))
            })
            .count()
    }

    fn owned_item_match_count(&self, fragment: &str) -> usize {
        self.owned_item_catalog
            .iter()
            .filter(|item| lock_name_matches(&item.name, fragment))
            .map(|item| item.owned_count.unwrap_or_default())
            .sum()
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
            let (item_locks, item_lock_error) = match self.item_lock_specs() {
                Ok(locks) => (locks, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            for line in self.scope.summary(&self.locked_slots, &item_locks) {
                ui.label(line);
            }
            if let Some(error) = &item_lock_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("Required items need attention: {error}"),
                );
            }
            let owned_catalog_error = self.owned_catalog_error();
            if let Some(error) = &owned_catalog_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("Owned inventory needs attention: {error}"),
                );
                if let Some(details) = self.owned_catalog_technical_error() {
                    egui::CollapsingHeader::new("Inventory check details").show(ui, |ui| {
                        ui.monospace(details);
                    });
                }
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
                    self.can_start_search(),
                    egui::Button::new("Run improvement search"),
                )
                .clicked()
            {
                if self.owned_sources {
                    self.check_owned_catalog_then_start();
                } else {
                    self.start();
                }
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
                let label = match progress.total_evaluator_requests {
                    Some(requests) => format!(
                        "{} · {} candidate evaluations · {} full evaluator requests",
                        progress.phase, progress.search_evals, requests
                    ),
                    None => format!(
                        "{} · {} candidate evaluations",
                        progress.phase, progress.search_evals
                    ),
                };
                ui.label(label);
            }
            if self.error.is_some() {
                self.draw_error(ui);
            }
            if !self.status.is_empty() {
                ui.label(&self.status);
            }
        });
    }

    fn draw_search(&mut self, ui: &mut egui::Ui, wide: bool) {
        if let Some(reason) = self.search_disabled_reason() {
            ui.heading("Search");
            ui.label(reason);
            if self.app.is_some() && ui.button("Open Build").clicked() {
                self.navigate_to(Page::Build);
                return;
            }
            if ui.button("Open Configuration").clicked() {
                self.navigate_to(Page::Configuration);
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Improve this build");
            ui.label(format!(
                "{} · {}",
                self.character_name,
                if self.owned_sources {
                    "owned items"
                } else {
                    "hypothetical items"
                }
            ));
            if ui.button("Configuration…").clicked() {
                self.navigate_to(Page::Configuration);
            }
            if ui.button("Edit build and locks").clicked() {
                self.navigate_to(Page::Build);
            }
        });
        ui.add_space(8.0);
        let idle = self.operation.is_none();
        if wide {
            ui.columns(2, |columns| {
                columns[0].add_enabled_ui(idle, |ui| {
                    self.draw_encounter(ui);
                    ui.add_space(8.0);
                    self.draw_advanced_search(ui);
                });
                columns[1].add_enabled_ui(idle, |ui| {
                    self.draw_search_summary(ui);
                });
            });
        } else {
            ui.add_enabled_ui(idle, |ui| {
                self.draw_encounter(ui);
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
            if ui
                .selectable_label(
                    selected_identity.is_none(),
                    format!(
                        "Baseline\n{:.0} DPS\n{} survival",
                        baseline.practical_dps,
                        format_survival_seconds(baseline.selected_encounter_survival)
                    ),
                )
                .clicked()
            {
                self.selected = None;
            }
            for (name, identity, metrics) in cards {
                let selected = selected_identity == Some(identity);
                if ui
                    .selectable_label(
                        selected,
                        format!(
                            "{}\n{:.0} DPS\n{} survival",
                            pretty_recommendation(&name),
                            metrics.practical_dps,
                            format_survival_seconds(metrics.selected_encounter_survival)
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
        ui.heading(format!(
            "{} encounter",
            pretty_scenario(&result.product_assumptions.encounter)
        ));
        ui.small(format!(
            "Survival is capped at {:.0} seconds; ≥ {:.0} s means the cap was reached.",
            gd_survival::HORIZON_SECONDS,
            gd_survival::HORIZON_SECONDS
        ));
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
            .y_axis_label("Survival (s)")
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
                    ui.label(format_survival_seconds(
                        alternative.inspection.metrics.selected_encounter_survival,
                    ));
                    ui.end_row();
                }
            });
    }

    fn draw_inspection(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        let alternative = self
            .selected
            .and_then(|index| result.alternatives.get(index));
        let inspection = alternative
            .map(|alternative| &alternative.inspection)
            .unwrap_or(&result.baseline);
        ui.heading(
            alternative
                .map(|alternative| format!("Alternative {}", self.selected.unwrap_or_default() + 1))
                .unwrap_or_else(|| "Baseline".into()),
        );
        ui.horizontal_wrapped(|ui| {
            metric_card(
                ui,
                "Practical DPS",
                inspection.metrics.practical_dps,
                alternative.map(|alternative| {
                    alternative.inspection.metrics.practical_dps
                        - result.baseline.metrics.practical_dps
                }),
                "",
            );
            metric_survival_card(
                ui,
                inspection.metrics.selected_encounter_survival,
                alternative.map(|alternative| {
                    alternative.inspection.metrics.selected_encounter_survival
                        - result.baseline.metrics.selected_encounter_survival
                }),
            );
        });
        if let Some(alternative) = alternative {
            ui.separator();
            ui.heading("Required changes");
            let structural = &alternative.delta.structural;
            let model = self.app.as_ref().map(Application::model);
            if let Some(model) = model {
                item_change_group(
                    ui,
                    "Gear",
                    &structural.gear_base,
                    ItemChangeGroup::BaseGear,
                    model,
                    &result.baseline.build,
                    &alternative.inspection.build,
                );
                item_change_group(
                    ui,
                    "Affixes and Ascended bonuses",
                    &structural.gear_affixes,
                    ItemChangeGroup::Affixes,
                    model,
                    &result.baseline.build,
                    &alternative.inspection.build,
                );
                item_change_group(
                    ui,
                    "Components",
                    &structural.components,
                    ItemChangeGroup::Components,
                    model,
                    &result.baseline.build,
                    &alternative.inspection.build,
                );
                item_change_group(
                    ui,
                    "Augments",
                    &structural.augments,
                    ItemChangeGroup::Augments,
                    model,
                    &result.baseline.build,
                    &alternative.inspection.build,
                );
            } else {
                structural_change_group(ui, "Gear", &structural.gear_base);
                structural_change_group(
                    ui,
                    "Affixes and Ascended bonuses",
                    &structural.gear_affixes,
                );
                structural_change_group(ui, "Components", &structural.components);
                structural_change_group(ui, "Augments", &structural.augments);
            }
            structural_change_group(ui, "Skills", &structural.skills);
            structural_change_group(ui, "Devotions", &structural.devotions);
            structural_change_group(ui, "Attributes", &structural.attributes);
            if structural.rotation.changed {
                ui.label("• Rotation configuration changes");
            }
        }
        ui.heading("Burst tolerance and recovery");
        if let Some(primary) = inspection
            .survival
            .outcomes
            .iter()
            .find(|outcome| outcome.scenario == result.product_assumptions.encounter)
        {
            egui::Grid::new("primary_survival").show(ui, |ui| {
                ui.label("No-sustain tolerance");
                ui.strong(format_survival_seconds(primary.time_to_death_seconds));
                ui.end_row();
                ui.label("With-sustain tolerance");
                ui.strong(format_survival_seconds(
                    primary.time_to_death_sustain_seconds,
                ));
                ui.end_row();
                ui.label("Sustain per second");
                ui.strong(format!("{:.1}", primary.sustain_per_sec));
                ui.end_row();
                ui.label("Burst window");
                ui.strong(format!("{:.1}s", primary.burst_window_seconds));
                ui.end_row();
            });
        }
        let energy = &inspection.constraint.energy;
        let (sustain_status, energy_cost, recovery_time) = energy_player_copy(
            energy.sustained_feasible,
            energy.sustained_cost_per_sec,
            energy.recovery_seconds,
        );
        ui.strong(sustain_status);
        ui.label(energy_cost);
        ui.label(recovery_time);
        ui.heading("Confidence");
        let confidence = &inspection.confidence;
        let (reliability, reason) = self.confidence_player_summary(confidence);
        let reliability_color = match confidence.absolute() {
            gd_evaluator::confidence::Confidence::Unsupported => egui::Color32::LIGHT_RED,
            gd_evaluator::confidence::Confidence::Approximate => egui::Color32::YELLOW,
            _ => egui::Color32::LIGHT_GREEN,
        };
        ui.colored_label(reliability_color, reliability);
        ui.label(reason);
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
                        ui.label(format_survival_seconds(outcome.time_to_death_seconds));
                        ui.label(format_survival_seconds(
                            outcome.time_to_death_sustain_seconds,
                        ));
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
            if let Some(alternative) = alternative {
                ui.label(format!(
                    "Identity {:016x}; build {:016x}",
                    alternative.identity_hash, inspection.canonical_build_hash
                ));
            } else {
                ui.label(format!(
                    "Baseline build {:016x}",
                    inspection.canonical_build_hash
                ));
            }
            ui.label(format!(
                "Confidence: absolute {} / baseline-relative {}",
                confidence.absolute().label(),
                confidence.relative().label()
            ));
            ui.monospace(confidence.render());
            ui.monospace(serde_json::to_string_pretty(&inspection.provenance).unwrap_or_default());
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
                self.navigate_to(Page::Search);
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
        ui.small("These recommendations come from a bounded search across five damage and survival preferences. They are useful options, not a guarantee of the strongest possible build.");
        if !result_configuration_matches
            && !matches!(self.source_freshness, SourceFreshness::InputsChanged)
        {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Search inputs changed. Run Search again to refresh these results.",
            );
        }
        if self.error.is_some() {
            self.draw_error(ui);
        } else if !self.status.is_empty() {
            ui.label(&self.status);
        }
        match &self.source_freshness {
            SourceFreshness::Checking => {
                ui.label("Checking owned inventory sources in the background…");
            }
            SourceFreshness::InputsChanged => {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Search settings or build changed. Run Search again to refresh these results.",
                );
            }
            SourceFreshness::OwnedFilesChanged => {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Owned inventory files changed since this search. Refresh the inventory and run Search again.",
                );
            }
            SourceFreshness::VerificationFailed(reason) => {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Current sources could not be verified. Check the source paths and run Search again before saving.",
                );
                egui::CollapsingHeader::new("Source check details").show(ui, |ui| {
                    ui.monospace(reason);
                });
            }
            SourceFreshness::Unchecked if self.owned_sources && result_configuration_matches => {
                ui.label("Owned inventory sources have not been rechecked yet.");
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
        let owned_player_matches_import = owned_player_sources_match_snapshot(
            snapshot,
            &result.product_assumptions.source_fingerprints,
        );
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
            Err(error) => self.set_error_with_details(
                "The recommendation front could not be saved. Choose a writable destination and try again.",
                error.to_string(),
            ),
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
            Err(error) => self.set_error_with_details(
                "The selected build could not be saved. Choose a writable destination and try again.",
                error.to_string(),
            ),
        }
    }
}

fn player_item_catalog(model: &gd_app::LoadedModel) -> Vec<ItemSuggestion> {
    let mut items = model
        .items
        .items
        .iter()
        .filter(|item| model.items.is_player_usable(&item.path))
        .map(|item| ItemSuggestion {
            path: item.path.clone(),
            name: item.name.clone(),
            slot: pretty_slot(item.slot.name()).to_string(),
            level: item.level,
            owned_count: None,
        })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.slot.cmp(&right.slot))
            .then(left.level.cmp(&right.level))
            .then(left.path.cmp(&right.path))
    });
    items
}

fn owned_item_catalog(
    model: &gd_app::LoadedModel,
    key: &OwnedCatalogKey,
) -> Result<(Vec<ItemSuggestion>, OwnedCatalogStamp)> {
    let initial_stamp = owned_catalog_stamp(key)?;
    let player = (!key.player_path.is_empty()).then(|| PathBuf::from(&key.player_path));
    let transfers = (!key.transfer_path.is_empty())
        .then(|| PathBuf::from(&key.transfer_path))
        .into_iter()
        .collect::<Vec<_>>();
    let gdia = (!key.gdia_path.is_empty()).then(|| PathBuf::from(&key.gdia_path));
    let mut snapshot = if player.is_some() || !transfers.is_empty() || gdia.is_some() {
        let (snapshot, report) = gd_app::collect_inventory(
            player.as_deref(),
            &transfers,
            gdia.as_deref(),
            Some(&model.items),
        )?;
        if report.unresolved > 0 || !snapshot.unresolved.is_empty() {
            bail!(
                "{} owned inventory row(s) could not be matched to a player-usable base item",
                report.unresolved.max(snapshot.unresolved.len())
            );
        }
        snapshot
    } else {
        gd_model::inventory::InventorySnapshot::default()
    };
    if !key.envelope_path.is_empty() {
        let envelope = std::fs::read_to_string(&key.envelope_path)
            .with_context(|| format!("reading inventory envelope {}", key.envelope_path))?;
        let physical = gd_search::item_pool::resolve_physical_pool(&envelope, &model.items)
            .map_err(anyhow::Error::msg)?;
        if physical.source_fingerprints.is_empty() || !physical.unresolved.is_empty() {
            bail!("inventory envelope has incomplete source fingerprints or unresolved rows");
        }
        if physical
            .items
            .iter()
            .all(|item| item.base_record.is_empty())
        {
            bail!("inventory envelope contains no owned base items");
        }
        snapshot
            .try_extend(&physical.into_inventory_snapshot())
            .map_err(|error| anyhow::anyhow!("merging owned inventory sources: {error}"))?;
    }
    if snapshot.items.is_empty() {
        bail!("selected inventory sources contain no owned items");
    }

    let mut owned_counts = BTreeMap::<String, usize>::new();
    for owned in &snapshot.items {
        if owned.base_record.is_empty() || !model.items.is_player_usable(&owned.base_record) {
            continue;
        }
        let copies = owned.stack_count.max(1) as usize;
        *owned_counts.entry(owned.base_record.clone()).or_default() += copies;
    }
    let mut items = model
        .items
        .items
        .iter()
        .filter(|item| model.items.is_player_usable(&item.path))
        .filter_map(|item| {
            let owned_count = owned_counts.get(&item.path).copied()?;
            Some(ItemSuggestion {
                path: item.path.clone(),
                name: item.name.clone(),
                slot: pretty_slot(item.slot.name()).to_string(),
                level: item.level,
                owned_count: Some(owned_count),
            })
        })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.slot.cmp(&right.slot))
            .then(left.level.cmp(&right.level))
            .then(left.path.cmp(&right.path))
    });
    if items.is_empty() {
        bail!("selected inventory sources contain no player-usable base items");
    }
    let final_stamp = owned_catalog_stamp(key)?;
    if initial_stamp != final_stamp {
        bail!("selected inventory sources changed while their suggestions were being refreshed");
    }
    Ok((items, final_stamp))
}

fn owned_catalog_stamp(key: &OwnedCatalogKey) -> Result<OwnedCatalogStamp> {
    let mut files = BTreeMap::new();
    for path in [
        key.player_path.as_str(),
        key.transfer_path.as_str(),
        key.gdia_path.as_str(),
        key.envelope_path.as_str(),
    ]
    .into_iter()
    .filter(|path| !path.is_empty())
    {
        let bytes =
            std::fs::read(path).with_context(|| format!("reading inventory source {path}"))?;
        files.insert(path.to_string(), gd_data::provenance::sha256_hex(&bytes));
    }
    Ok(OwnedCatalogStamp(files))
}

fn lock_name_matches(item_name: &str, fragment: &str) -> bool {
    item_name
        .to_ascii_lowercase()
        .contains(&fragment.to_ascii_lowercase())
}

impl eframe::App for Gui {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.settings().store(storage);
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let page_before_update = self.page;
        let operation_was_running = self.operation.is_some();
        let error_revision_before_update = self.error_revision;
        self.poll_background();
        self.poll_operation();
        self.poll_source_check();
        self.poll_owned_catalog();
        self.poll_owned_catalog_check();
        self.poll_item_picker_candidates();
        self.refresh_import_staleness();
        self.allow_navigation_dismissal = self.error_revision == error_revision_before_update;
        egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
            ui.add_space(6.0);
            self.draw_navigation(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let wide = ui.available_width() >= WIDE_BREAKPOINT;
            egui::ScrollArea::vertical()
                .id_salt("page_scroll")
                .auto_shrink([false, false])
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
                    Page::Build => self.draw_build_editor(ui, wide),
                    Page::Search => self.draw_search(ui, wide),
                    Page::Results => self.draw_results(ui, wide),
                });
        });
        self.sync_owned_catalog();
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
        if self.operation.is_some()
            || self.background.is_some()
            || self.source_check.is_some()
            || self.owned_catalog_task.is_some()
            || self.owned_catalog_check_task.is_some()
            || self.item_picker_task.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

fn open_ui_archives(game_dir: &Path) -> Vec<Arc<Mutex<gd_data::arc::ArcIndex>>> {
    let paths = [
        game_dir.join("gdx3/resources/UI.arc"),
        game_dir.join("gdx2/resources/UI.arc"),
        game_dir.join("gdx1/resources/UI.arc"),
        game_dir.join("resources/UI.arc"),
    ];
    paths
        .into_iter()
        .filter(|path| path.is_file())
        .filter_map(|path| gd_data::arc::ArcIndex::open(&path).ok())
        .map(|index| Arc::new(Mutex::new(index)))
        .collect()
}

fn open_item_archives(game_dir: &Path) -> Vec<Arc<Mutex<gd_data::arc::ArcIndex>>> {
    let paths = [
        game_dir.join("gdx3/resources/Items.arc"),
        game_dir.join("gdx2/resources/Items.arc"),
        game_dir.join("gdx1/resources/Items.arc"),
        game_dir.join("resources/Items.arc"),
    ];
    paths
        .into_iter()
        .filter(|path| path.is_file())
        .filter_map(|path| gd_data::arc::ArcIndex::open(&path).ok())
        .map(|index| Arc::new(Mutex::new(index)))
        .collect()
}

fn inspect_character_with_model(
    model: &gd_app::LoadedModel,
    save_path: &Path,
    ui_archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    cached_icons: &std::collections::BTreeSet<String>,
) -> anyhow::Result<ImportedCharacter> {
    let data = std::fs::read(save_path)
        .with_context(|| format!("reading player save {}", save_path.display()))?;
    let imported = gd_app::import_save_spec(model, &data, save_path, None)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let mut trees = model.trees.clone();
    let (build, _parsed_skill, _, _) = gd_app::parse_build_spec(
        &imported.spec,
        &model.store,
        &mut vocab,
        &mut trees,
        &model.items,
        &model.devotions,
    )
    .context("parsing imported save as a usable build")?;
    let main_skills = allocated_main_skills(&build, &model.trees, model);
    let mut decoded_icons = BTreeMap::new();
    for bitmap in main_skills
        .iter()
        .filter_map(|skill| skill.bitmap.as_ref())
        .filter(|bitmap| !cached_icons.contains(*bitmap))
    {
        if decoded_icons.contains_key(bitmap) {
            continue;
        }
        decoded_icons.insert(bitmap.clone(), load_skill_icon(ui_archives, bitmap));
    }
    Ok(ImportedCharacter {
        character_name: imported.character.name,
        source_metadata: imported
            .spec
            .get("source")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        build,
        save_fingerprint: gd_data::provenance::sha256_hex(&data),
        save_path: save_path.display().to_string(),
        main_skills,
        decoded_icons,
    })
}

fn allocated_main_skills(
    build: &Build,
    trees: &[gd_model::skills::ClassTree],
    model: &gd_app::LoadedModel,
) -> Vec<MainSkillChoice> {
    let evaluator = model.evaluator();
    let mut choices = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (class_slot, class_id) in build.classes.iter().enumerate() {
        let Some(tree) = trees.iter().find(|tree| tree.id == *class_id) else {
            continue;
        };
        for skill in &tree.skills {
            let hard_rank = build.skills.points.get(&skill.path).copied().unwrap_or(0);
            if skill.mastery_req > build.mastery[class_slot] as u8 {
                continue;
            }
            let admission =
                evaluator.main_action_role(Some(build), build.classes, &skill.path, true);
            if hard_rank == 0 && admission.is_err() {
                continue;
            }
            let unavailable_reason = admission.err();
            let effective_rank = evaluator
                .effective_skill_level(build, &skill.path)
                .unwrap_or(hard_rank);
            let bitmap = skill_up_bitmap_name(&model.store, &skill.path);
            choices.push(MainSkillChoice {
                path: skill.path.clone(),
                name: skill.name.clone(),
                mastery: tree.name.clone(),
                hard_rank,
                effective_rank,
                hard_max: skill.max_level,
                bitmap,
                unavailable_reason,
            });
            seen.insert(skill.path.clone());
        }
    }
    for grant in evaluator.resolved_grants(build) {
        if grant.class != gd_model::procs::GrantClass::Pressable || seen.contains(&grant.skill) {
            continue;
        }
        let Some(skill) = model.items.grants.skill(&grant.skill) else {
            continue;
        };
        let admission = evaluator.main_action_role(Some(build), build.classes, &grant.skill, true);
        let effective_rank = evaluator
            .effective_skill_level(build, &grant.skill)
            .unwrap_or(grant.level);
        choices.push(MainSkillChoice {
            path: grant.skill.clone(),
            name: skill.name.clone(),
            mastery: "Equipped item grants".into(),
            hard_rank: 0,
            effective_rank,
            hard_max: skill.max_level,
            bitmap: skill_up_bitmap_name(&model.store, &skill.path),
            unavailable_reason: admission.err(),
        });
        seen.insert(grant.skill);
    }
    if let Some(skill) = model.items.native_default_attack.as_ref()
        && !seen.contains(&skill.path)
        && evaluator
            .main_action_role(Some(build), build.classes, &skill.path, true)
            .is_ok()
    {
        choices.push(MainSkillChoice {
            path: skill.path.clone(),
            name: skill.name.clone(),
            mastery: "Native default stream".into(),
            hard_rank: 0,
            effective_rank: evaluator
                .effective_skill_level(build, &skill.path)
                .unwrap_or(1),
            hard_max: skill.max_level,
            bitmap: skill_up_bitmap_name(&model.store, &skill.path),
            unavailable_reason: None,
        });
        seen.insert(skill.path.clone());
    }
    choices.sort_by(|a, b| {
        a.mastery
            .cmp(&b.mastery)
            .then(
                a.unavailable_reason
                    .is_some()
                    .cmp(&b.unavailable_reason.is_some()),
            )
            .then(a.name.cmp(&b.name))
    });
    choices.dedup_by(|a, b| a.path == b.path);
    choices
}

fn skill_up_bitmap_name(store: &gd_model::store::Store, skill_path: &str) -> Option<String> {
    store
        .get(skill_path)
        .and_then(|record| {
            record
                .fields
                .iter()
                .find(|field| field.name == "skillUpBitmapName")
        })
        .and_then(|field| {
            field.values.iter().find_map(|value| match value {
                gd_data::record::FieldValue::Str(value) if !value.is_empty() => Some(value.clone()),
                _ => None,
            })
        })
}

fn load_skill_icon(
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    bitmap: &str,
) -> Result<DecodedIcon, String> {
    load_archive_icon(archives, bitmap, "ui/", "UI")
}

fn load_item_icon(
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    bitmap: &str,
) -> Result<DecodedIcon, String> {
    load_archive_icon(archives, bitmap, "items/", "item")
}

fn load_archive_icon(
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    bitmap: &str,
    strip_prefix: &str,
    archive_description: &str,
) -> Result<DecodedIcon, String> {
    let entry = archive_icon_entry(bitmap, strip_prefix);
    let bytes = archives
        .iter()
        .find_map(|archive| {
            let index = archive.lock().ok()?;
            index
                .contains(&entry)
                .then(|| index.get(&entry).ok())
                .flatten()
        })
        .ok_or_else(|| format!("not available in the installed {archive_description} archives"))?;
    decode_tex_v2_ddsr(&bytes)
}

fn load_equipment_frame(
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
) -> Result<DecodedIcon, String> {
    const ENTRY: &str = "character/inspectcharacterimage.tex";
    let bytes = archives
        .iter()
        .find_map(|archive| {
            let index = archive.lock().ok()?;
            index
                .contains(ENTRY)
                .then(|| index.get(ENTRY).ok())
                .flatten()
        })
        .ok_or_else(|| "paper-doll frame is missing from the installed UI archives".to_string())?;
    let image = decode_tex_v2_ddsr_with_dimension_limit(&bytes, 664)?;
    if (image.width, image.height) != (664, 428) {
        return Err("paper-doll frame dimensions do not match the verified asset".into());
    }
    Ok(image)
}

fn cached_icon_texture_id(
    cache: &mut BTreeMap<String, IconState>,
    ctx: &egui::Context,
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    bitmap: &str,
    texture_prefix: &str,
    load: fn(&[Arc<Mutex<gd_data::arc::ArcIndex>>], &str) -> Result<DecodedIcon, String>,
) -> Option<egui::TextureId> {
    if !cache.contains_key(bitmap) {
        let decoded = load(archives, bitmap);
        cache.insert(
            bitmap.to_string(),
            IconState {
                decoded: decoded.ok(),
                texture: None,
            },
        );
    }
    let state = cache.get_mut(bitmap)?;
    if state.texture.is_none()
        && let Some(decoded) = &state.decoded
    {
        state.texture = Some(ctx.load_texture(
            format!("{texture_prefix}:{bitmap}"),
            egui::ColorImage::from_rgba_unmultiplied(
                [decoded.width, decoded.height],
                &decoded.rgba,
            ),
            egui::TextureOptions::LINEAR,
        ));
    }
    state.texture.as_ref().map(egui::TextureHandle::id)
}

fn skill_icon_archive_entry(bitmap: &str) -> String {
    archive_icon_entry(bitmap, "ui/")
}

fn item_icon_archive_entry(bitmap: &str) -> String {
    archive_icon_entry(bitmap, "items/")
}

fn archive_icon_entry(bitmap: &str, strip_prefix: &str) -> String {
    let normalized = bitmap.replace('\\', "/").to_ascii_lowercase();
    normalized
        .strip_prefix(strip_prefix)
        .unwrap_or(&normalized)
        .to_string()
}

fn slot_placeholder_bitmap(slot: Slot) -> Option<&'static str> {
    Some(match slot {
        Slot::Head => "character/character_equipslothead.tex",
        Slot::Shoulders => "character/character_equipslotshoulders.tex",
        Slot::Chest => "character/character_equipslotchest.tex",
        Slot::Hands => "character/character_equipslothands.tex",
        Slot::Legs => "character/character_equipslotlegs.tex",
        Slot::Waist => "character/character_equipslotwaist.tex",
        Slot::Feet => "character/character_equipslotfeet.tex",
        Slot::Amulet => "character/character_equipslotneck.tex",
        Slot::Medal => "character/character_equipslotmedal.tex",
        Slot::Ring1 | Slot::Ring2 => "character/character_equipslotfingers.tex",
        Slot::Relic => "character/character_equipslotrelic.tex",
        Slot::MainHand | Slot::OffHand => return None,
    })
}

fn decode_tex_v2_ddsr(data: &[u8]) -> Result<DecodedIcon, String> {
    decode_tex_v2_ddsr_with_dimension_limit(data, 128)
}

fn decode_tex_v2_ddsr_with_dimension_limit(
    data: &[u8],
    max_dimension: usize,
) -> Result<DecodedIcon, String> {
    const TEX_HEADER: usize = 12;
    const DDS_PAYLOAD: usize = TEX_HEADER + 128;
    if data.len() < DDS_PAYLOAD {
        return Err("truncated texture header".into());
    }
    if data.get(..3) != Some(b"TEX") || data[3] != 2 {
        return Err("unsupported TEX version".into());
    }
    if data.get(TEX_HEADER..TEX_HEADER + 4) != Some(b"DDSR")
        || read_u32_le(data, TEX_HEADER + 4) != Some(124)
    {
        return Err("unsupported DDSR header".into());
    }
    let declared_size = read_u32_le(data, 8).ok_or("missing TEX payload size")? as usize;
    if declared_size != data.len() - TEX_HEADER {
        return Err("TEX payload size does not match the file".into());
    }
    let height = read_u32_le(data, TEX_HEADER + 12).ok_or("missing texture height")? as usize;
    let width = read_u32_le(data, TEX_HEADER + 16).ok_or("missing texture width")? as usize;
    if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
        return Err("unsupported or excessive icon dimensions".into());
    }
    // Audited real 24-bit and 32-bit Grim Dawn icons both mark RGB with zero
    // channel masks; their pixel bytes are BGR and BGRA, respectively.
    let pixel_format = TEX_HEADER + 76;
    if read_u32_le(data, pixel_format) != Some(32)
        || read_u32_le(data, pixel_format + 4) != Some(0x40)
        || read_u32_le(data, pixel_format + 8) != Some(0)
        || [16, 20, 24, 28]
            .into_iter()
            .any(|offset| read_u32_le(data, pixel_format + offset) != Some(0))
    {
        return Err("unsupported or compressed DDSR pixel format".into());
    }
    let bits = read_u32_le(data, pixel_format + 12).ok_or("missing pixel format")?;
    let bytes_per_pixel = match bits {
        24 => 3,
        32 => 4,
        _ => return Err("unsupported DDSR pixel depth".into()),
    };
    let source_len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
        .ok_or("texture dimensions overflow")?;
    if data.len() != DDS_PAYLOAD + source_len {
        return Err("uncompressed pixel data has an invalid length".into());
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in data[DDS_PAYLOAD..].chunks_exact(bytes_per_pixel) {
        rgba.extend_from_slice(&[
            pixel[2],
            pixel[1],
            pixel[0],
            pixel.get(3).copied().unwrap_or(255),
        ]);
    }
    Ok(DecodedIcon {
        width,
        height,
        rgba,
    })
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn draw_missing_skill_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    paint_missing_icon(ui.painter(), rect, "?");
    response.on_hover_text("This installed icon is missing or uses an unsupported texture format.");
}

fn paint_missing_icon(painter: &egui::Painter, rect: egui::Rect, label: &str) {
    painter.rect_filled(rect, 4.0, egui::Color32::from_rgb(70, 74, 84));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(rect.width().min(rect.height()) * 0.6),
        egui::Color32::LIGHT_GRAY,
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectorSuggestion {
    value: String,
    description: String,
}

fn selector_catalog() -> Vec<SelectorSuggestion> {
    let mut options = Vec::new();
    for subsystem in Subsystem::ALL {
        let value = subsystem.name().to_string();
        if parse_only_selectors(&value).is_ok() {
            options.push(SelectorSuggestion {
                value,
                description: subsystem_description(subsystem).to_string(),
            });
        }
    }
    for part in GLOBAL_PARTS {
        let value = part.name().to_string();
        if parse_only_selectors(&value).is_ok() {
            options.push(SelectorSuggestion {
                value,
                description: part_description(part).to_string(),
            });
        }
    }
    for part in PARTS {
        for slot in SLOTS {
            if part == MutablePart::RelicBonus && slot.name() != "Relic" {
                continue;
            }
            let value = format!("{}:{}", part.name(), slot.name());
            if parse_only_selectors(&value).is_ok() {
                options.push(SelectorSuggestion {
                    value,
                    description: part_slot_description(part, *slot),
                });
            }
        }
    }
    for slot in SLOTS {
        let value = slot.name().to_string();
        if parse_only_selectors(&value).is_ok() {
            options.push(SelectorSuggestion {
                value,
                description: slot_selector_description(*slot).to_string(),
            });
        }
    }
    options.sort_by(|a, b| a.value.cmp(&b.value));
    options.dedup_by(|a, b| a.value.eq_ignore_ascii_case(&b.value));
    options
}

fn selector_suggestions(token: &str, limit: usize) -> Vec<SelectorSuggestion> {
    let token = canonical_selector_prefix(token.trim().to_ascii_lowercase());
    selector_catalog()
        .into_iter()
        .filter(|option| {
            let value = option.value.to_ascii_lowercase();
            token.is_empty() || value.starts_with(&token) || value.contains(&token)
        })
        .take(limit)
        .collect()
}

fn canonical_selector_prefix(token: String) -> String {
    let Some((domain, remainder)) = token.split_once(':') else {
        return token;
    };
    let canonical_domain = match domain.trim_end_matches('s') {
        "component" => "components",
        "augment" => "augments",
        "devotion" => "devotions",
        "skill" => "skills",
        "attribute" => "attributes",
        _ => domain,
    };
    format!("{canonical_domain}:{remainder}")
}

fn replace_current_selector(text: &str, value: &str) -> String {
    match text.rsplit_once(',') {
        Some((prefix, _)) if !prefix.trim().is_empty() => format!("{}, {value}", prefix.trim_end()),
        Some(_) | None => value.to_string(),
    }
}

fn subsystem_description(subsystem: Subsystem) -> &'static str {
    match subsystem {
        Subsystem::Skills => "Changes skill points.",
        Subsystem::Devotions => "Changes Devotion stars and constellations.",
        Subsystem::Attributes => "Changes attribute points.",
        Subsystem::Components => "Changes socketed components across equipment slots.",
        Subsystem::Augments => "Changes socketed augments across equipment slots.",
        Subsystem::Ascended => "Changes Ascended bonuses across equipment slots.",
        Subsystem::Gear => {
            "Changes base items, prefixes, and suffixes across equipment slots, plus the completion bonus on Relics; excludes Ascended bonuses, components, and augments."
        }
    }
}

fn part_description(part: MutablePart) -> &'static str {
    match part {
        MutablePart::Base => "Changes base items across all equipment slots.",
        MutablePart::Prefix => "Changes prefixes across all equipment slots.",
        MutablePart::Suffix => "Changes suffixes across all equipment slots.",
        MutablePart::Ascended => "Changes Ascended bonuses across all equipment slots.",
        MutablePart::Components => "Changes socketed components across equipment slots.",
        MutablePart::Augments => "Changes socketed augments across equipment slots.",
        MutablePart::RelicBonus => "Changes the optional completion bonus on Relics only.",
        MutablePart::Attributes => "Changes attribute points.",
        MutablePart::Devotions => "Changes Devotion stars and constellations.",
        MutablePart::Skills => "Changes skill points.",
    }
}

fn part_slot_description(part: MutablePart, slot: gd_model::items::Slot) -> String {
    if part == MutablePart::RelicBonus {
        return "Changes the optional completion bonus on Relics only.".into();
    }
    let layer = match part {
        MutablePart::Base => "base item",
        MutablePart::Prefix => "prefix",
        MutablePart::Suffix => "suffix",
        MutablePart::Ascended => "Ascended bonus",
        MutablePart::Components => "socketed component",
        MutablePart::Augments => "socketed augment",
        MutablePart::RelicBonus
        | MutablePart::Attributes
        | MutablePart::Devotions
        | MutablePart::Skills => unreachable!(),
    };
    format!(
        "Changes the {layer} in the {} slot only.",
        pretty_slot(slot.name())
    )
}

fn slot_selector_description(slot: gd_model::items::Slot) -> String {
    if slot == gd_model::items::Slot::Relic {
        "Changes the Relic base, prefix, suffix, Ascended bonus, and relic bonus; excludes components and augments.".into()
    } else {
        format!(
            "Changes the base item, prefix, suffix, and Ascended bonus in the {} slot; excludes components and augments.",
            pretty_slot(slot.name())
        )
    }
}

fn aggregation_label(index: usize) -> &'static str {
    match index {
        0 => "Toughest encounter",
        1 => "Weighted average",
        2 => "Geometric average",
        3 => "Worst 20%",
        _ => "Selected encounter only",
    }
}

fn aggregation_description(index: usize) -> &'static str {
    match index {
        0 => "Scores survival by the encounter where this build survives for the least time.",
        1 => {
            "Averages survival across encounters using their weights; the built-in encounters currently have equal weights."
        }
        2 => {
            "Uses a geometric average of survival across encounters, which penalizes a very low result."
        }
        3 => "Averages survival across the weakest 20% of weighted encounter results.",
        _ => "Scores survival in the selected encounter only.",
    }
}

fn energy_player_copy(
    can_sustain: bool,
    cost_per_second: f32,
    recovery_seconds: f32,
) -> (String, String, String) {
    (
        format!(
            "Can sustain this skill: {}",
            if can_sustain { "Yes" } else { "No" }
        ),
        format!("Energy cost: {cost_per_second:.1} energy per second"),
        format!("Energy recovery time: {recovery_seconds:.1} seconds"),
    )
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
    let player_save_fingerprint = if let Some(import) = &key.import {
        let save_path = PathBuf::from(&import.save_path);
        match std::fs::read(&save_path) {
            Ok(data) => Some(gd_data::provenance::sha256_hex(&data)),
            Err(error) => {
                return FreshnessCheckResult {
                    player_save_error: Some(format!(
                        "Cannot read the imported player save at {}: {error}. Re-import the character after fixing the file.",
                        save_path.display()
                    )),
                    ..Default::default()
                };
            }
        }
    } else {
        None
    };
    if !key.owned_sources || !checks_owned_sources {
        return FreshnessCheckResult {
            player_save_fingerprint,
            ..Default::default()
        };
    }

    let Some(model) = model else {
        return FreshnessCheckResult {
            player_save_fingerprint,
            source_error: Some("Game data is not loaded for owned-source verification.".into()),
            ..Default::default()
        };
    };
    let mut sources = gd_app::OwnedSources {
        envelope: None,
        envelope_path: None,
        player: (!key.player_path.is_empty()).then(|| PathBuf::from(&key.player_path)),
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
            if let Some(player_save_fingerprint) = &player_save_fingerprint {
                identity
                    .source_fingerprints
                    .insert("player.gdc".into(), player_save_fingerprint.clone());
            }
            FreshnessCheckResult {
                player_save_fingerprint,
                inventory_identity: Some(identity),
                player_save_error: None,
                source_error,
            }
        }
        Err(error) => {
            let formatted = format!("{error:#}");
            FreshnessCheckResult {
                player_save_fingerprint,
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
            "Your selectors include locked equipment slots: {}. Those slots stay unchanged.",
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

fn whole_slot_lock_accessible_name(slot: &str) -> String {
    format!("{} — lock all equipment changes", pretty_slot(slot))
}

fn draw_lock_toggle(ui: &mut egui::Ui, locked: &mut bool, target: &str) -> bool {
    let action = if *locked { "Unlock" } else { "Lock" };
    let label = format!("{action} {target}");
    let response = ui.small_button(if *locked { "🔒" } else { "🔓" });
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            *locked,
            label.clone(),
        )
    });
    let response = response.on_hover_text(&label);
    if response.clicked() {
        *locked = !*locked;
        true
    } else {
        false
    }
}

fn owned_player_fingerprint_matches_import(
    source_fingerprints: &BTreeMap<String, String>,
    imported_save_fingerprint: &str,
) -> bool {
    source_fingerprints
        .get("player.gdc")
        .is_some_and(|fingerprint| fingerprint == imported_save_fingerprint)
}

fn owned_player_fingerprint_matches_baseline(
    source_fingerprints: &BTreeMap<String, String>,
    baseline_save_fingerprint: &str,
) -> bool {
    baseline_save_fingerprint.is_empty()
        || owned_player_fingerprint_matches_import(source_fingerprints, baseline_save_fingerprint)
}

fn owned_player_sources_match_snapshot(
    snapshot: &InputSnapshot,
    result_source_fingerprints: &BTreeMap<String, String>,
) -> bool {
    !snapshot.owned_sources
        || (owned_player_fingerprint_matches_baseline(
            &snapshot.source_fingerprints,
            &snapshot.character_save_fingerprint,
        ) && owned_player_fingerprint_matches_baseline(
            result_source_fingerprints,
            &snapshot.character_save_fingerprint,
        ))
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
    if !owned_player_fingerprint_matches_baseline(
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

fn metric_card(ui: &mut egui::Ui, label: &str, value: f32, delta: Option<f32>, unit: &str) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(label);
        ui.strong(format!("{value:.1}{unit}"));
        if let Some(delta) = delta {
            ui.label(format!("{delta:+.1}{unit} vs baseline"));
        } else {
            ui.label("Baseline value");
        }
    });
}

fn metric_survival_card(ui: &mut egui::Ui, value: f32, delta: Option<f32>) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label("Survival");
        ui.strong(format_survival_seconds(value));
        if let Some(delta) = delta {
            ui.label(format!("{delta:+.1}s score change vs baseline"));
        } else {
            ui.label("Baseline value");
        }
        if value >= gd_survival::HORIZON_SECONDS {
            ui.small(format!(
                "At the {:.0} s scoring cap",
                gd_survival::HORIZON_SECONDS
            ));
        }
    });
}

fn format_survival_seconds(value: f32) -> String {
    if value >= gd_survival::HORIZON_SECONDS {
        format!("≥ {:.0} s", gd_survival::HORIZON_SECONDS)
    } else {
        format!("{value:.1} s")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemChangeGroup {
    BaseGear,
    Affixes,
    Components,
    Augments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemLayer {
    Base,
    Prefix,
    Suffix,
    Ascended,
    Component,
    Augment,
    RelicBonus,
}

impl ItemLayer {
    fn label(self) -> &'static str {
        match self {
            Self::Base => "base item",
            Self::Prefix => "prefix",
            Self::Suffix => "suffix",
            Self::Ascended => "Ascended bonus",
            Self::Component => "component",
            Self::Augment => "augment",
            Self::RelicBonus => "Relic completion bonus",
        }
    }
}

fn layer_selector_part(layer: ItemLayer) -> MutablePart {
    match layer {
        ItemLayer::Base => MutablePart::Base,
        ItemLayer::Prefix => MutablePart::Prefix,
        ItemLayer::Suffix => MutablePart::Suffix,
        ItemLayer::Ascended => MutablePart::Ascended,
        ItemLayer::Component => MutablePart::Components,
        ItemLayer::Augment => MutablePart::Augments,
        ItemLayer::RelicBonus => MutablePart::RelicBonus,
    }
}

fn build_layer_path(build: &Build, slot: gd_model::items::Slot, layer: ItemLayer) -> Option<&str> {
    match layer {
        ItemLayer::Base => build.gear.items.get(&slot).map(String::as_str),
        ItemLayer::Prefix => build.gear.prefix.get(&slot).map(String::as_str),
        ItemLayer::Suffix => build.gear.suffix.get(&slot).map(String::as_str),
        ItemLayer::Ascended => build.gear.ascended.get(&slot).map(String::as_str),
        ItemLayer::Component => build.gear.component.get(&slot).map(String::as_str),
        ItemLayer::Augment => build.gear.augment.get(&slot).map(String::as_str),
        ItemLayer::RelicBonus if slot == gd_model::items::Slot::Relic => {
            build.gear.relic_bonus.as_deref()
        }
        ItemLayer::RelicBonus => None,
    }
}

fn set_build_layer(
    build: &mut Build,
    slot: gd_model::items::Slot,
    layer: ItemLayer,
    path: Option<&str>,
) {
    if build_layer_path(build, slot, layer) == path {
        return;
    }
    let set_map = |map: &mut std::collections::HashMap<gd_model::items::Slot, String>| {
        if let Some(path) = path {
            map.insert(slot, path.to_string());
        } else {
            map.remove(&slot);
        }
    };
    match layer {
        ItemLayer::Base => {
            set_map(&mut build.gear.items);
            for map in [
                &mut build.gear.prefix,
                &mut build.gear.suffix,
                &mut build.gear.ascended,
                &mut build.gear.component,
                &mut build.gear.augment,
            ] {
                map.remove(&slot);
            }
            if slot == gd_model::items::Slot::Relic {
                build.gear.relic_bonus = None;
            }
            build.rolls.remove(slot.name());
        }
        ItemLayer::Prefix => {
            set_map(&mut build.gear.prefix);
            build.rolls.remove(slot.name());
        }
        ItemLayer::Suffix => {
            set_map(&mut build.gear.suffix);
            build.rolls.remove(slot.name());
        }
        ItemLayer::Ascended => {
            set_map(&mut build.gear.ascended);
            build.rolls.remove(slot.name());
        }
        ItemLayer::Component => {
            set_map(&mut build.gear.component);
            build.rolls.remove(slot.name());
        }
        ItemLayer::Augment => {
            set_map(&mut build.gear.augment);
            build.rolls.remove(slot.name());
        }
        ItemLayer::RelicBonus if slot == gd_model::items::Slot::Relic => {
            build.gear.relic_bonus = path.map(str::to_string);
            build.rolls.remove(slot.name());
        }
        ItemLayer::RelicBonus => {}
    }
}

fn slot_base_item<'a>(
    model: &'a gd_app::LoadedModel,
    build: &Build,
    slot: gd_model::items::Slot,
) -> Option<&'a Item> {
    let path = build.gear.items.get(&slot)?;
    let id = model.items.by_path.get(path)?;
    model.items.items.get(*id as usize)
}

fn item_bitmap(model: &gd_app::LoadedModel, item: &Item) -> Option<String> {
    model
        .store
        .get(&item.path)?
        .fields
        .iter()
        .find(|field| field.name == "bitmap")?
        .values
        .iter()
        .find_map(|value| match value {
            gd_data::record::FieldValue::Str(path) if !path.is_empty() => Some(path.clone()),
            _ => None,
        })
}

fn classification_color(classification: gd_model::items::Classification) -> egui::Color32 {
    use gd_model::items::Classification;
    match classification {
        Classification::Common => egui::Color32::LIGHT_GRAY,
        Classification::Magical => egui::Color32::from_rgb(255, 218, 90),
        Classification::Rare => egui::Color32::from_rgb(115, 220, 125),
        Classification::Epic => egui::Color32::from_rgb(90, 165, 255),
        Classification::Legendary => egui::Color32::from_rgb(180, 115, 255),
        Classification::Set => egui::Color32::LIGHT_GRAY,
        Classification::Other => egui::Color32::DARK_GRAY,
    }
}

fn item_picker_candidates(
    model: &gd_app::LoadedModel,
    build: &Build,
    slot: Slot,
    layer: ItemLayer,
) -> Vec<ItemPickerLocator> {
    let mut choices = Vec::new();
    visit_item_picker_candidates(model, build, slot, layer, |locator, item| {
        choices.push((
            item_display_name(item, &item.path).0,
            item.path.clone(),
            locator,
        ));
        true
    });
    choices.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    choices.dedup_by(|left, right| left.1 == right.1);
    choices.into_iter().map(|(_, _, locator)| locator).collect()
}

fn item_picker_item(model: &gd_app::LoadedModel, locator: ItemPickerLocator) -> Option<&Item> {
    let index = locator.index as usize;
    match locator.pool {
        ItemPickerPool::Base => model.items.items.get(index),
        ItemPickerPool::Prefix => model.items.prefixes.get(index),
        ItemPickerPool::Suffix => model.items.suffixes.get(index),
        ItemPickerPool::Component => model.items.components.get(index),
        ItemPickerPool::Augment => model.items.augments.get(index),
        ItemPickerPool::RelicBonus => model.items.relic_bonuses.get(index),
    }
}

fn picker_context_matches(
    cached_model: &Arc<gd_app::LoadedModel>,
    cached_build: &Build,
    cached_slot: Slot,
    cached_layer: ItemLayer,
    model: &Arc<gd_app::LoadedModel>,
    build: &Build,
    slot: Slot,
    layer: ItemLayer,
) -> bool {
    Arc::ptr_eq(cached_model, model)
        && cached_build == build
        && cached_slot == slot
        && cached_layer == layer
}

/// Visits candidates selected by the shared item predicates; `false` stops the scan.
fn visit_item_picker_candidates<'a>(
    model: &'a gd_app::LoadedModel,
    build: &Build,
    slot: gd_model::items::Slot,
    layer: ItemLayer,
    mut visit: impl FnMut(ItemPickerLocator, &'a Item) -> bool,
) -> bool {
    use gd_model::items::{Classification, affix_ascended_tier, ascended_affix_allowed_on};

    let base = slot_base_item(model, build, slot);
    match layer {
        ItemLayer::Base => {
            for id in &model.items.by_slot[gd_model::items::slot_index(slot)] {
                let Some(item) = model.items.items.get(*id as usize) else {
                    continue;
                };
                if model.items.is_player_usable(&item.path)
                    && gd_model::items::item_fills_slot(item, slot)
                    && !visit(
                        ItemPickerLocator {
                            pool: ItemPickerPool::Base,
                            index: *id,
                        },
                        item,
                    )
                {
                    return false;
                }
            }
        }
        ItemLayer::Prefix | ItemLayer::Suffix => {
            let Some(base) = base.filter(|base| {
                matches!(
                    base.classification,
                    Classification::Common | Classification::Magical | Classification::Rare
                )
            }) else {
                return true;
            };
            let prefix = layer == ItemLayer::Prefix;
            let pool = if prefix {
                &model.items.prefixes
            } else {
                &model.items.suffixes
            };
            for (index, item) in pool.iter().enumerate() {
                if affix_ascended_tier(&model.items, &item.path).is_none()
                    && gd_model::items::affix_reachable(&model.items, &item.path, prefix, base)
                    && !visit(
                        ItemPickerLocator {
                            pool: if prefix {
                                ItemPickerPool::Prefix
                            } else {
                                ItemPickerPool::Suffix
                            },
                            index: index as u32,
                        },
                        item,
                    )
                {
                    return false;
                }
            }
        }
        ItemLayer::Ascended => {
            let Some(base) = base else {
                return true;
            };
            for (pool, items) in [
                (ItemPickerPool::Prefix, &model.items.prefixes),
                (ItemPickerPool::Suffix, &model.items.suffixes),
            ] {
                for (index, item) in items.iter().enumerate() {
                    if affix_ascended_tier(&model.items, &item.path).is_some()
                        && ascended_affix_allowed_on(&model.items, &item.path, base)
                        && !visit(
                            ItemPickerLocator {
                                pool,
                                index: index as u32,
                            },
                            item,
                        )
                    {
                        return false;
                    }
                }
            }
        }
        ItemLayer::Component | ItemLayer::Augment => {
            let Some(base) = base else {
                return true;
            };
            let pool = if layer == ItemLayer::Component {
                &model.items.components
            } else {
                &model.items.augments
            };
            let pool_kind = if layer == ItemLayer::Component {
                ItemPickerPool::Component
            } else {
                ItemPickerPool::Augment
            };
            for (index, item) in pool.iter().enumerate() {
                if gd_model::items::addon_matches_item(item, base)
                    && !visit(
                        ItemPickerLocator {
                            pool: pool_kind,
                            index: index as u32,
                        },
                        item,
                    )
                {
                    return false;
                }
            }
        }
        ItemLayer::RelicBonus => {
            let Some(base) = base.filter(|_| slot == gd_model::items::Slot::Relic) else {
                return true;
            };
            for (index, item) in model.items.relic_bonuses.iter().enumerate() {
                if gd_model::items::relic_bonus_matches_item(&model.items, &item.path, base)
                    && !visit(
                        ItemPickerLocator {
                            pool: ItemPickerPool::RelicBonus,
                            index: index as u32,
                        },
                        item,
                    )
                {
                    return false;
                }
            }
        }
    }
    true
}

fn layer_picker_available(
    model: &gd_app::LoadedModel,
    build: &Build,
    slot: gd_model::items::Slot,
    layer: ItemLayer,
) -> bool {
    if layer == ItemLayer::Base || build_layer_path(build, slot, layer).is_some() {
        return true;
    }
    let mut available = false;
    visit_item_picker_candidates(model, build, slot, layer, |_, item| {
        available = item_available_at_build_level(item, build);
        !available
    });
    available
}

fn item_available_at_build_level(item: &Item, build: &Build) -> bool {
    item.reqs[0] <= build.level
}

fn draw_item_stats(ui: &mut egui::Ui, model: &gd_app::LoadedModel, item: &Item) {
    egui::CollapsingHeader::new("Item details and record stats")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(item_display_name(item, &item.path).0);
            ui.label(format!("Level {} · {:?}", item.level, item.classification));
            if item.reqs.iter().any(|value| *value > 0) {
                ui.label(format!("Requirements: level {}, physique {}, cunning {}", item.reqs[0], item.reqs[1], item.reqs[2]));
            }
            if item.stats.is_empty() {
                ui.small("No direct numeric stats in this record.");
            } else {
                for (index, value) in &item.stats {
                    ui.label(format!(
                        "{} {value:+.2}",
                        readable_identifier(model.vocab.name(*index))
                    ));
                }
            }
            ui.small("These are parsed record values. They do not include final scaling, attachments, or random rolls.");
            egui::CollapsingHeader::new("Technical details").show(ui, |ui| {
                ui.monospace(format!("Record: {}", item.path));
                ui.monospace(format!("Source slot: {}", pretty_slot(item.slot.name())));
                for (index, value) in &item.stats {
                    ui.monospace(format!("{} = {value:+.2}", model.vocab.name(*index)));
                }
            });
        });
}

fn devotion_star_name(store: &gd_model::store::Store, path: &str) -> String {
    let Some(record) = store.get(path) else {
        return readable_identifier(path);
    };
    for field_name in ["skillDisplayName", "skillName", "FileDescription"] {
        if let Some(name) = record
            .fields
            .iter()
            .find(|field| field.name == field_name)
            .and_then(|field| {
                field.values.iter().find_map(|value| match value {
                    gd_data::record::FieldValue::Str(value) => store
                        .display_name(value)
                        .map(str::to_string)
                        .or_else(|| Some(value.clone())),
                    _ => None,
                })
            })
            && !name.trim().is_empty()
        {
            return name;
        }
    }
    readable_identifier(path)
}

fn item_layer_for_change(
    group: ItemChangeGroup,
    path: &str,
) -> Option<(ItemLayer, Option<gd_model::items::Slot>)> {
    use gd_model::items::Slot;

    let slot = || {
        let (_, name) = path.split_once('.')?;
        SLOTS.iter().copied().find(|slot| slot.name() == name)
    };
    match group {
        ItemChangeGroup::BaseGear if path == "relic_bonus" => {
            Some((ItemLayer::RelicBonus, Some(Slot::Relic)))
        }
        ItemChangeGroup::BaseGear => Some((ItemLayer::Base, Some(slot()?))),
        ItemChangeGroup::Affixes => {
            let layer = match path.split_once('.')?.0 {
                "prefix" => ItemLayer::Prefix,
                "suffix" => ItemLayer::Suffix,
                "ascended" => ItemLayer::Ascended,
                _ => return None,
            };
            Some((layer, slot()))
        }
        ItemChangeGroup::Components => Some((ItemLayer::Component, Some(slot()?))),
        ItemChangeGroup::Augments => Some((ItemLayer::Augment, Some(slot()?))),
    }
}

fn item_change_group(
    ui: &mut egui::Ui,
    label: &str,
    changes: &[gd_search::delta::StructuralChange],
    group: ItemChangeGroup,
    model: &gd_app::LoadedModel,
    current_build: &Build,
    candidate_build: &Build,
) {
    if changes.is_empty() {
        return;
    }
    ui.strong(label);
    for change in changes {
        let Some((layer, slot)) = item_layer_for_change(group, &change.path) else {
            ui.label(format!(
                "• {}: {} → {}",
                readable_identifier(&change.path),
                item_value_name(model, &change.current),
                item_value_name(model, &change.candidate)
            ));
            continue;
        };
        let subject = match (layer, slot) {
            (ItemLayer::RelicBonus, _) => "Relic completion bonus".to_string(),
            (_, Some(slot)) => format!("{} {}", pretty_slot(slot.name()), layer.label()),
            (_, None) => layer.label().to_string(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("• {subject}:"));
            for (side, (value, build)) in [
                (&change.current, current_build),
                (&change.candidate, candidate_build),
            ]
            .into_iter()
            .enumerate()
            {
                let name = item_value_name(model, value);
                let response = ui.label(name);
                if !is_empty_item(value) {
                    let preview = if layer == ItemLayer::Base {
                        slot.map(|slot| slot_preview(model, build, slot, value))
                    } else {
                        Some(item_preview(model, value, layer))
                    };
                    if let Some(preview) = preview {
                        response.on_hover_text(preview);
                    }
                }
                if side == 0 {
                    ui.label("→");
                }
            }
        });
    }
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

fn is_empty_item(value: &str) -> bool {
    value.is_empty() || value == "none" || value == "-"
}

fn item_name(model: &gd_app::LoadedModel, path: &str) -> String {
    item_for_path(model, path)
        .map(|item| item_display_name(item, path).0)
        .unwrap_or_else(|| readable_identifier(path))
}

fn item_display_name(item: &gd_model::items::Item, path: &str) -> (String, bool) {
    let name = strip_game_markup(item.name.trim());
    let file_stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".dbr");
    let fallback = name.is_empty() || name == "?" || name == file_stem;
    (
        if fallback || name.trim().is_empty() {
            readable_identifier(path)
        } else {
            name
        },
        fallback,
    )
}

fn strip_game_markup(value: &str) -> String {
    let mut chars = value.chars().peekable();
    let mut visible = String::with_capacity(value.len());
    while let Some(character) = chars.next() {
        if character == '^' {
            if chars
                .peek()
                .is_some_and(|code| matches!(code, 'k' | 'w' | 'r' | 'g' | 'b' | 'y' | 'n' | 'o'))
            {
                chars.next();
                continue;
            }
            visible.push(character);
        } else {
            visible.push(character);
        }
    }
    visible.trim().to_string()
}

fn player_save_recovery_message(error: &anyhow::Error) -> &'static str {
    for cause in error.chain() {
        let Some(error) = cause.downcast_ref::<std::io::Error>() else {
            continue;
        };
        return match error.kind() {
            std::io::ErrorKind::NotFound => {
                "Character save not found. Check the selected file path and try again."
            }
            std::io::ErrorKind::PermissionDenied => {
                "Character save is not readable. Check file access and try again."
            }
            _ => "The character save could not be read. Check the selected file and try again.",
        };
    }
    "The save could not be read or is not a supported Grim Dawn save. Choose a supported save and try again."
}

fn item_value_name(model: &gd_app::LoadedModel, value: &str) -> String {
    if is_empty_item(value) {
        "Empty".into()
    } else {
        item_name(model, value)
    }
}

fn item_for_path<'a>(
    model: &'a gd_app::LoadedModel,
    path: &str,
) -> Option<&'a gd_model::items::Item> {
    model
        .items
        .items
        .iter()
        .chain(&model.items.prefixes)
        .chain(&model.items.suffixes)
        .chain(&model.items.components)
        .chain(&model.items.augments)
        .chain(&model.items.relic_bonuses)
        .find(|item| item.path == path)
}

fn readable_identifier(value: &str) -> String {
    let value = value
        .rsplit('/')
        .next()
        .unwrap_or(value)
        .trim_end_matches(".dbr")
        .replace(['_', '-'], " ");
    let mut readable = String::with_capacity(value.len() + 4);
    let mut previous_lower = false;
    for character in value.chars() {
        if character.is_ascii_uppercase() && previous_lower {
            readable.push(' ');
        }
        if character.is_ascii_alphanumeric() {
            if readable.is_empty() || readable.ends_with(' ') {
                readable.extend(character.to_uppercase());
            } else {
                readable.push(character);
            }
        } else if !readable.is_empty() && !readable.ends_with(' ') {
            readable.push(' ');
        }
        previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
    }
    readable.trim().to_string()
}

fn item_preview(model: &gd_app::LoadedModel, path: &str, layer: ItemLayer) -> String {
    let mut lines = Vec::new();
    append_item_preview(model, path, layer.label(), &mut lines);
    lines.join("\n")
}

fn slot_preview(
    model: &gd_app::LoadedModel,
    build: &Build,
    slot: gd_model::items::Slot,
    base: &str,
) -> String {
    let mut lines = vec![format!("{} equipment", pretty_slot(slot.name()))];
    append_item_preview(model, base, "Base", &mut lines);
    for (layer, path) in [
        (ItemLayer::Prefix, build.gear.prefix.get(&slot)),
        (ItemLayer::Suffix, build.gear.suffix.get(&slot)),
        (ItemLayer::Ascended, build.gear.ascended.get(&slot)),
        (ItemLayer::Component, build.gear.component.get(&slot)),
        (ItemLayer::Augment, build.gear.augment.get(&slot)),
    ] {
        if let Some(path) = path {
            append_item_preview(model, path, layer.label(), &mut lines);
        }
    }
    if slot == gd_model::items::Slot::Relic
        && let Some(path) = &build.gear.relic_bonus
    {
        append_item_preview(model, path, ItemLayer::RelicBonus.label(), &mut lines);
    }
    lines.join("\n")
}

fn append_item_preview(
    model: &gd_app::LoadedModel,
    path: &str,
    role: &str,
    lines: &mut Vec<String>,
) {
    let Some(item) = item_for_path(model, path) else {
        lines.push(format!("{role}: {}", readable_identifier(path)));
        lines.push(format!("Record: {path}"));
        return;
    };
    let (name, fallback) = item_display_name(item, path);
    lines.push(format!("{role}: {name}"));
    if fallback {
        lines.push(format!("Record: {path}"));
    }
    let mut details = Vec::new();
    if item.level > 0 {
        details.push(format!("Level {}", item.level));
    }
    if item.classification != gd_model::items::Classification::Other {
        details.push(format!("{:?}", item.classification));
    }
    if !details.is_empty() {
        lines.push(details.join(" · "));
    }
    let [level, physique, cunning, spirit] = item.reqs;
    let mut requirements = Vec::new();
    if level > 0 {
        requirements.push(format!("level {level}"));
    }
    for (value, label) in [
        (physique, "Physique"),
        (cunning, "Cunning"),
        (spirit, "Spirit"),
    ] {
        if value > 0 {
            requirements.push(format!("{value} {label}"));
        }
    }
    if !requirements.is_empty() {
        lines.push(format!("Requires {}", requirements.join(", ")));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let persistence_path = settings_path_from_args(std::env::args_os().skip(1))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([960.0, 640.0]),
        persistence_path,
        ..Default::default()
    };
    eframe::run_native(
        "gdmm improve",
        options,
        Box::new(|cc| Ok(Box::new(Gui::from_settings(Settings::load(cc.storage))))),
    )?;
    Ok(())
}

fn settings_path_from_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> std::io::Result<Option<std::path::PathBuf>> {
    let mut args = args.into_iter();
    let mut path = None;
    while let Some(argument) = args.next() {
        if argument == "--settings-path" {
            if path.is_some() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "--settings-path can be specified only once",
                ));
            }
            let Some(value) = args.next() else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "--settings-path requires an absolute .ron file path",
                ));
            };
            let value = std::path::PathBuf::from(value);
            if !value.is_absolute()
                || value.file_name().is_none()
                || !value
                    .extension()
                    .is_some_and(|extension| extension == "ron")
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "--settings-path requires an absolute .ron file path",
                ));
            }
            path = Some(value);
        }
    }
    Ok(path)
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
        assert!(gui.search_disabled_reason().is_some());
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
        assert!(gui.search_disabled_reason().is_some());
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
            Some(key.import.as_ref().unwrap().save_fingerprint.as_str())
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
        let player_fingerprint = key.import.as_ref().unwrap().save_fingerprint.clone();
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
                    Some(key.import.as_ref().unwrap().save_fingerprint.as_str())
                );
                assert!(result.player_save_error.is_none());
                assert!(result.source_error.is_some());
            } else {
                assert_eq!(
                    result.player_save_fingerprint.as_deref(),
                    Some(key.import.as_ref().unwrap().save_fingerprint.as_str())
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
    fn detached_owned_result_matches_current_sources_without_import_save_binding() {
        let mut gui = fixture_gui();
        gui.manual_build = true;
        gui.import_identity = None;
        gui.owned_sources = true;
        gui.imported_rolls = true;
        gui.save_path.clear();
        let request = gui.request().unwrap();
        let mut snapshot = gui.snapshot_for_request(&request).unwrap();
        let source_fingerprints = BTreeMap::from([("transfer.gst".into(), "current".into())]);

        bind_resolved_sources_to_snapshot(&mut snapshot, &source_fingerprints, "envelope").unwrap();
        assert_eq!(snapshot.source_fingerprints, source_fingerprints);
        assert!(owned_player_sources_match_snapshot(
            &snapshot,
            &source_fingerprints
        ));

        snapshot.character_save_fingerprint = "imported-save".into();
        snapshot
            .source_fingerprints
            .insert("player.gdc".into(), "imported-save".into());
        let mut result_sources = snapshot.source_fingerprints.clone();
        assert!(owned_player_sources_match_snapshot(
            &snapshot,
            &result_sources
        ));
        result_sources.insert("player.gdc".into(), "replacement-save".into());
        assert!(!owned_player_sources_match_snapshot(
            &snapshot,
            &result_sources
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
    fn save_inspection_requires_a_skill_choice_before_import() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(Ok(ImportedCharacter {
                character_name: "Carlos".into(),
                source_metadata: serde_json::json!({"save": "fixture"}),
                build: Build::default(),
                save_fingerprint: "save-hash".into(),
                save_path: "/owned/player.gdc".into(),
                main_skills: vec![MainSkillChoice {
                    path: "records/skills/grenado.dbr".into(),
                    name: "Grenado".into(),
                    mastery: "Demolitionist".into(),
                    hard_rank: 3,
                    effective_rank: 3,
                    hard_max: 16,
                    bitmap: None,
                    unavailable_reason: None,
                }],
                decoded_icons: BTreeMap::new(),
            }))
            .unwrap();
        let mut gui = Gui::default();
        gui.save_path = "/owned/player.gdc".into();
        gui.background = Some(BackgroundTask::Inspecting(receiver));
        gui.state = RunState::Loading;

        gui.poll_background();

        assert!(gui.background.is_none());
        assert_eq!(gui.state, RunState::Empty);
        assert_eq!(gui.save_path, "/owned/player.gdc");
        assert!(gui.main_skill.is_empty());
        assert!(gui.build.is_none());
        assert!(gui.inspection.is_some());

        gui.selected_main_skill = Some("records/skills/grenado.dbr".into());
        gui.import_character();

        assert_eq!(gui.state, RunState::Ready);
        assert_eq!(gui.main_skill, "records/skills/grenado.dbr");
        assert_eq!(gui.character_name, "Carlos");
        assert_eq!(
            gui.build.as_ref().unwrap().main_skill.as_deref(),
            Some("records/skills/grenado.dbr")
        );
        assert!(gui.inspection.is_none());
        assert_eq!(gui.page, Page::Build);
    }

    #[test]
    fn save_inspection_error_is_visible_without_losing_input_paths() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(Err(anyhow::anyhow!("bad player save")))
            .unwrap();
        let mut gui = Gui::default();
        gui.save_path = "/owned/player.gdc".into();
        gui.background = Some(BackgroundTask::Inspecting(receiver));
        gui.state = RunState::Loading;

        gui.poll_background();

        assert!(gui.background.is_none());
        assert_eq!(gui.state, RunState::Error);
        assert_eq!(gui.save_path, "/owned/player.gdc");
    }

    #[test]
    fn selector_and_budget_inputs_are_validated_before_start() {
        assert_eq!(parse_u64("50", "budget").unwrap(), 50);
        assert!(parse_u64("", "budget").is_err());
        assert!(parse_u64("-1", "budget").is_err());
        assert_eq!(parse_opt_u32("3", "changes").unwrap(), Some(3));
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
            total_evaluator_requests: Some(4),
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
                    name: "skillDisplayName".into(),
                    values: vec![FieldValue::Str("TAG_TEST_GRENADE".into())],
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
        let store = Store {
            records: std::collections::HashMap::from([(skill_path.clone(), record.clone())]),
            tags: std::collections::HashMap::from([("TAG_TEST_GRENADE".into(), "Grenado".into())]),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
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
    fn lock_all_and_unlock_all_update_the_selector_state() {
        let mut gui = fixture_gui();
        gui.locked_slots = vec!["Head".into()];

        gui.lock_all_search_changes();
        assert!(gui.scope.canonical().is_none());
        assert!(gui.selector_text.is_empty());
        assert!(gui.locked_slots.is_empty());

        gui.unlock_all_search_changes();
        assert_eq!(gui.scope, ScopeMatrix::preset(ScopePreset::Everything));
        assert_eq!(ScopeMatrix::parse(&gui.selector_text).unwrap(), gui.scope);
        assert!(gui.locked_slots.is_empty());
    }

    #[test]
    fn applying_gear_edit_requires_nominal_confirmation_and_clears_owned_provenance() {
        use gd_model::items::Slot;

        let mut gui = fixture_gui();
        let (missing_save, _cleanup) = temp_save_path();
        let historical_metadata = serde_json::json!({"source": "original import"});
        gui.save_path = missing_save.display().to_string();
        gui.imported_save_fingerprint = "original-save-fingerprint".into();
        gui.source_metadata = Some(historical_metadata.clone());
        gui.owned_sources = true;
        gui.imported_rolls = true;
        let mut draft = {
            let baseline = gui.build.as_mut().unwrap();
            baseline
                .gear
                .items
                .insert(Slot::Head, "old_unmodeled_head".into());
            baseline.rolls.insert(
                "Head".into(),
                gd_model::build_spec::SlotRollSeeds {
                    item_seed: 42,
                    ..Default::default()
                },
            );
            baseline.clone()
        };
        gui.import_identity = Some(gui.current_import_identity());
        draft.gear = Default::default();
        gui.draft = Some(BuildDraft {
            build: draft,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });

        let original = gui.build.clone();
        gui.apply_build_draft();
        assert_eq!(gui.build, original);
        assert!(gui.imported_rolls && gui.owned_sources);

        gui.draft.as_mut().unwrap().confirm_nominal_rolls = true;
        gui.apply_build_draft();
        let committed = gui.build.as_ref().unwrap();
        assert!(committed.gear.items.is_empty());
        assert!(committed.rolls.is_empty());
        assert!(!gui.imported_rolls && !gui.owned_sources);
        assert!(gui.import_identity.is_none());
        assert_eq!(gui.source_metadata, Some(historical_metadata.clone()));
        assert!(!missing_save.exists());
        let request = gui.request().unwrap();
        assert_eq!(request.roll_mode, RollMode::Nominal);
        assert!(request.owned.is_none());
        assert!(request.build.gear.items.is_empty());
        assert_eq!(request.source_metadata, Some(historical_metadata));
        let snapshot = gui.snapshot_for_request(&request).unwrap();
        assert!(snapshot.save_path.is_empty());
        assert!(snapshot.character_save_fingerprint.is_empty());
        assert!(!gui.save_freshness_is_active());
        gui.request_freshness_check(FreshnessAction::SearchPage);
        assert!(gui.source_check.is_none());
        assert!(gui.build.is_some());
    }

    #[test]
    fn applying_non_gear_edit_preserves_imported_rolls_and_invalidates_results() {
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.imported_rolls = true;
        let baseline = gui.build.as_mut().unwrap();
        baseline.rolls.insert(
            "Head".into(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 42,
                ..Default::default()
            },
        );
        let mut draft = baseline.clone();
        draft.attributes[0] = 1;
        gui.draft = Some(BuildDraft {
            build: draft,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });
        gui.selected = Some(2);
        gui.last_request_metadata = Some(serde_json::json!({"previous": true}));

        gui.apply_build_draft();

        let committed = gui.build.as_ref().unwrap();
        assert_eq!(committed.attributes[0], 1);
        assert!(committed.gear.items.is_empty());
        assert_eq!(committed.rolls["Head"].item_seed, 42);
        assert!(gui.imported_rolls && gui.owned_sources);
        assert_eq!(gui.selected, None);
        assert_eq!(gui.last_request_metadata, None);
        assert_eq!(gui.draft.as_ref().unwrap().build, *committed);
        let request = gui.request().unwrap();
        assert_eq!(request.build.attributes[0], 1);
        assert_eq!(request.build.rolls["Head"].item_seed, 42);
        assert_eq!(request.roll_mode, RollMode::Imported);
        assert!(request.owned.is_some());
    }

    #[test]
    fn non_gear_edit_keeps_missing_imported_save_as_a_freshness_dependency() {
        let mut gui = fixture_gui();
        let (missing_save, _cleanup) = temp_save_path();
        gui.save_path = missing_save.display().to_string();
        gui.imported_save_fingerprint = "original-save-fingerprint".into();
        gui.import_identity = Some(gui.current_import_identity());
        let mut draft = gui.build.clone().unwrap();
        draft.attributes[0] = 1;
        gui.draft = Some(BuildDraft {
            build: draft,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });

        gui.apply_build_draft();
        assert!(gui.manual_build);
        assert!(gui.import_identity.is_some());
        assert!(gui.save_freshness_is_active());
        assert!(gui.request().is_ok());
        let key = gui.current_freshness_key().unwrap();
        let result = run_freshness_check(&key, None, false, inventory_source_fingerprints);
        assert!(result.player_save_error.is_some());

        gui.apply_freshness_check_result(result, vec![FreshnessAction::StartSearch], &key);
        assert!(gui.build.is_none());
        assert!(gui.search_disabled_reason().is_some());
    }

    #[test]
    fn detached_nominal_search_skips_old_save_but_owned_mode_checks_inventory() {
        let mut gui = fixture_gui();
        let (missing_save, _save_cleanup) = temp_save_path();
        gui.save_path = missing_save.display().to_string();
        gui.imported_save_fingerprint = "original-save-fingerprint".into();
        gui.source_metadata = Some(serde_json::json!({"source": "original import"}));
        gui.manual_build = true;
        gui.import_identity = None;

        let key = gui.current_freshness_key().unwrap();
        assert!(key.import.is_none());
        let nominal_freshness =
            run_freshness_check(&key, None, false, inventory_source_fingerprints);
        assert!(nominal_freshness.player_save_error.is_none());
        assert!(nominal_freshness.player_save_fingerprint.is_none());
        assert_eq!(gui.request().unwrap().roll_mode, RollMode::Nominal);
        let valid_budget = gui.budget.clone();
        gui.budget = "invalid".into();
        gui.request_freshness_check(FreshnessAction::StartSearch);
        assert!(gui.source_check.is_none());
        assert!(gui.error.is_some());
        gui.budget = valid_budget;
        gui.error = None;

        gui.save_path.clear();
        let (missing_transfer, _transfer_cleanup) = temp_save_path();
        gui.transfer_path = missing_transfer.display().to_string();
        gui.owned_sources = true;
        gui.imported_rolls = true;
        gui.request_freshness_check(FreshnessAction::StartSearch);

        let task = gui.source_check.take().unwrap();
        assert!(task.checks_owned_sources);
        assert!(task.key.import.is_none());
        let result = task.receiver.recv().unwrap();
        assert!(result.player_save_error.is_none());
        assert!(result.source_error.is_some());
        gui.apply_freshness_check_result(result, vec![FreshnessAction::StartSearch], &task.key);
        assert!(gui.error.is_some());
        assert!(matches!(
            gui.source_freshness,
            SourceFreshness::VerificationFailed(_)
        ));
        assert_eq!(gui.state, RunState::Error);
    }

    #[test]
    fn invalid_build_draft_cannot_apply_or_search() {
        let mut gui = fixture_gui();
        let baseline = gui.build.clone();
        let mut draft = baseline.clone().unwrap();
        draft.classes = [draft.classes[0], draft.classes[0]];
        gui.draft = Some(BuildDraft {
            build: draft,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        });

        assert!(gui.search_disabled_reason().is_some());
        assert!(gui.request().is_err());
        gui.apply_build_draft();

        assert_eq!(gui.build, baseline);
        assert!(gui.search_disabled_reason().is_some());
        assert!(gui.request().is_err());
    }

    #[test]
    fn replacing_base_clears_dependent_layers_and_imported_rolls() {
        use gd_model::items::Slot;

        let mut build = Build::default();
        build.gear.items.insert(Slot::Relic, "old_relic".into());
        build.gear.prefix.insert(Slot::Relic, "old_prefix".into());
        build.gear.suffix.insert(Slot::Relic, "old_suffix".into());
        build
            .gear
            .ascended
            .insert(Slot::Relic, "old_ascended".into());
        build
            .gear
            .component
            .insert(Slot::Relic, "old_component".into());
        build.gear.augment.insert(Slot::Relic, "old_augment".into());
        build.gear.relic_bonus = Some("old_completion".into());
        build.rolls.insert("Relic".into(), Default::default());

        set_build_layer(&mut build, Slot::Relic, ItemLayer::Base, Some("new_relic"));

        assert_eq!(
            build.gear.items.get(&Slot::Relic).map(String::as_str),
            Some("new_relic")
        );
        assert!(!build.gear.prefix.contains_key(&Slot::Relic));
        assert!(!build.gear.suffix.contains_key(&Slot::Relic));
        assert!(!build.gear.ascended.contains_key(&Slot::Relic));
        assert!(!build.gear.component.contains_key(&Slot::Relic));
        assert!(!build.gear.augment.contains_key(&Slot::Relic));
        assert_eq!(build.gear.relic_bonus, None);
        assert!(!build.rolls.contains_key("Relic"));
    }

    #[test]
    fn unchanged_base_preserves_layers_and_item_level_gate_uses_build_level() {
        use gd_model::items::Slot;

        let mut build = Build {
            level: 50,
            ..Build::default()
        };
        build.gear.items.insert(Slot::Head, "head".into());
        build.gear.prefix.insert(Slot::Head, "prefix".into());
        build.rolls.insert("Head".into(), Default::default());
        set_build_layer(&mut build, Slot::Head, ItemLayer::Base, Some("head"));
        assert_eq!(
            build.gear.prefix.get(&Slot::Head).map(String::as_str),
            Some("prefix")
        );
        assert!(build.rolls.contains_key("Head"));

        let model = item_preview_model();
        let item = &model.items.items[0];
        assert!(!item_available_at_build_level(item, &build));
        build.level = 84;
        assert!(item_available_at_build_level(item, &build));
    }

    #[test]
    fn layer_availability_uses_early_exit_predicates_and_keeps_clearable_layers_open() {
        use gd_model::items::Slot;

        let mut model = item_preview_model();
        let path = "records/items/gearhead/test_head.dbr";
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, path.into());

        assert!(!layer_picker_available(
            &model,
            &build,
            Slot::Head,
            ItemLayer::Prefix
        ));
        build
            .gear
            .prefix
            .insert(Slot::Head, "existing_prefix".into());
        assert!(layer_picker_available(
            &model,
            &build,
            Slot::Head,
            ItemLayer::Prefix
        ));

        model.items.by_slot[gd_model::items::slot_index(Slot::Head)] = vec![0; 1024];
        let mut visited = 0;
        let completed =
            visit_item_picker_candidates(&model, &build, Slot::Head, ItemLayer::Base, |_, _| {
                visited += 1;
                false
            });
        assert!(!completed);
        assert_eq!(visited, 1);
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
        assert!(gui.selector_error.as_deref().is_some());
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
    }

    #[test]
    fn imported_input_edits_invalidate_build_and_disable_search() {
        let mut gui = fixture_gui();
        assert!(gui.search_disabled_reason().is_none());

        gui.main_skill = "a different skill".into();
        gui.refresh_import_staleness();

        assert!(gui.build.is_none());
        assert!(gui.import_identity.is_none());
        assert!(gui.search_disabled_reason().is_some());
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
        assert!(gui.search_disabled_reason().is_some());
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
    fn required_item_preview_uses_the_existing_name_match_rule() {
        assert!(lock_name_matches("Barrelsmith's Salvo", "BARRELSMITH"));
        assert!(lock_name_matches("Barrelsmith's Salvo", "salvo"));
        assert!(!lock_name_matches("Barrelsmith's Salvo", "stormshroud"));
    }

    fn item_preview_model() -> gd_app::LoadedModel {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::devotions::DevotionDb;
        use gd_model::store::Store;

        let path = "records/items/gearhead/test_head.dbr";
        let record = Record {
            path: path.into(),
            type_name: "ArmorProtective_Head".into(),
            fields: vec![
                Field {
                    name: "itemNameTag".into(),
                    values: vec![FieldValue::Str("TAG_TEST_HEAD".into())],
                },
                Field {
                    name: "itemLevel".into(),
                    values: vec![FieldValue::Float(94.0)],
                },
                Field {
                    name: "itemClassification".into(),
                    values: vec![FieldValue::Str("Legendary".into())],
                },
                Field {
                    name: "levelRequirement".into(),
                    values: vec![FieldValue::Float(84.0)],
                },
                Field {
                    name: "offensiveFireModifier".into(),
                    values: vec![FieldValue::Float(12.0)],
                },
            ],
        };
        let store = Store {
            records: std::collections::HashMap::from([(path.into(), record.clone())]),
            tags: std::collections::HashMap::from([(
                "TAG_TEST_HEAD".into(),
                "Dawnshard Helm".into(),
            )]),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let base = gd_model::items::parse_item(&record, &store, &mut vocab).unwrap();
        let mut items = gd_model::items::ItemDb::default();
        items.by_path.insert(path.into(), 0);
        items.items.push(base.clone());
        for (pool, item_path, name) in [
            (0, "records/items/lootaffixes/prefix/test.dbr", "Stormrider"),
            (
                1,
                "records/items/lootaffixes/suffix/test.dbr",
                "of the Ashen Star",
            ),
            (
                2,
                "records/items/lootaffixes/ascended/test.dbr",
                "Ascended Might",
            ),
            (3, "records/items/components/test.dbr", "Scaled Hide"),
            (4, "records/items/augments/test.dbr", "Survivor's Ingenuity"),
            (
                5,
                "records/items/lootaffixes/completionrelics/test.dbr",
                "of the Wilds",
            ),
        ] {
            let mut item = base.clone();
            item.path = item_path.into();
            item.name = name.into();
            match pool {
                0 | 2 => items.prefixes.push(item),
                1 => items.suffixes.push(item),
                3 => items.components.push(item),
                4 => items.augments.push(item),
                5 => items.relic_bonuses.push(item),
                _ => unreachable!(),
            }
        }
        gd_app::LoadedModel {
            store,
            vocab,
            trees: Vec::new(),
            items,
            devotions: DevotionDb {
                constellations: Default::default(),
                names: Default::default(),
                star_stats: Default::default(),
                affinity: Default::default(),
                procs: Default::default(),
            },
        }
    }

    #[test]
    fn item_delta_changes_map_to_their_canonical_item_layers() {
        use gd_model::items::Slot;

        assert_eq!(
            item_layer_for_change(ItemChangeGroup::BaseGear, "slot.Head"),
            Some((ItemLayer::Base, Some(Slot::Head)))
        );
        assert_eq!(
            item_layer_for_change(ItemChangeGroup::Affixes, "ascended.Head"),
            Some((ItemLayer::Ascended, Some(Slot::Head)))
        );
        assert_eq!(
            item_layer_for_change(ItemChangeGroup::BaseGear, "relic_bonus"),
            Some((ItemLayer::RelicBonus, Some(Slot::Relic)))
        );
        assert_eq!(
            item_layer_for_change(ItemChangeGroup::Components, "slot.Head").map(|(layer, _)| layer),
            Some(ItemLayer::Component)
        );
        assert_eq!(
            item_layer_for_change(ItemChangeGroup::Augments, "slot.Head").map(|(layer, _)| layer),
            Some(ItemLayer::Augment)
        );
        assert_eq!(
            item_layer_for_change(ItemChangeGroup::BaseGear, "skill.test"),
            None
        );
    }

    fn tex_fixture(bits: u32, pixel: &[u8]) -> Vec<u8> {
        tex_fixture_with_size(bits, 32, 32, pixel)
    }

    fn tex_fixture_with_size(bits: u32, width: usize, height: usize, pixel: &[u8]) -> Vec<u8> {
        let bytes_per_pixel = (bits / 8) as usize;
        assert_eq!(pixel.len(), bytes_per_pixel);
        let payload_size = width * height * bytes_per_pixel;
        let mut data = vec![0; 140 + payload_size];
        data[..4].copy_from_slice(b"TEX\x02");
        data[12..16].copy_from_slice(b"DDSR");
        data[16..20].copy_from_slice(&124u32.to_le_bytes());
        data[20..24].copy_from_slice(&0x1007u32.to_le_bytes());
        data[24..28].copy_from_slice(&(height as u32).to_le_bytes());
        data[28..32].copy_from_slice(&(width as u32).to_le_bytes());
        data[88..92].copy_from_slice(&32u32.to_le_bytes());
        data[92..96].copy_from_slice(&0x40u32.to_le_bytes());
        data[100..104].copy_from_slice(&bits.to_le_bytes());
        let declared_size = (data.len() - 12) as u32;
        data[8..12].copy_from_slice(&declared_size.to_le_bytes());
        for chunk in data[140..].chunks_exact_mut(bytes_per_pixel) {
            chunk.copy_from_slice(pixel);
        }
        data
    }

    #[test]
    fn tex_decoder_converts_verified_uncompressed_channel_orders() {
        let bgra = decode_tex_v2_ddsr(&tex_fixture(32, &[10, 20, 30, 40])).unwrap();
        assert_eq!((bgra.width, bgra.height), (32, 32));
        assert_eq!(&bgra.rgba[..4], &[30, 20, 10, 40]);
        assert_eq!(bgra.rgba.len(), 32 * 32 * 4);

        let bgr = decode_tex_v2_ddsr(&tex_fixture(24, &[5, 10, 15])).unwrap();
        assert_eq!(&bgr.rgba[..4], &[15, 10, 5, 255]);
        assert_eq!(bgr.rgba.len(), 32 * 32 * 4);
    }

    #[test]
    fn paperdoll_frame_decode_is_bounded_and_keeps_ordinary_icon_limit() {
        let frame = tex_fixture_with_size(32, 664, 428, &[1, 2, 3, 4]);
        assert!(decode_tex_v2_ddsr(&frame).is_err());
        let decoded = decode_tex_v2_ddsr_with_dimension_limit(&frame, 664).unwrap();
        assert_eq!((decoded.width, decoded.height), (664, 428));
    }

    #[test]
    fn skill_icon_lookup_uses_the_raw_dbr_reference_and_normalizes_the_arc_entry() {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::store::Store;

        let skill = "records/skills/playerclass02/grenado1.dbr";
        let store = Store {
            records: [(
                skill.to_string(),
                Record {
                    path: skill.to_string(),
                    type_name: "Skill_AttackSpell".to_string(),
                    fields: vec![Field {
                        name: "skillUpBitmapName".to_string(),
                        values: vec![FieldValue::Str(
                            "ui/skills/icons/class02/skillicon_grenado1_up.tex".to_string(),
                        )],
                    }],
                },
            )]
            .into(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };

        let bitmap = skill_up_bitmap_name(&store, skill).unwrap();
        assert_eq!(
            skill_icon_archive_entry(&bitmap),
            "skills/icons/class02/skillicon_grenado1_up.tex"
        );
        assert_eq!(
            skill_icon_archive_entry(r"UI\Skills\Icons\Class02\Grenado1.tex"),
            "skills/icons/class02/grenado1.tex"
        );
    }

    #[test]
    fn item_icon_paths_match_items_archive_entries() {
        assert_eq!(
            item_icon_archive_entry(r"ITEMS\GearHead\Bitmaps\D004_Head.tex"),
            "gearhead/bitmaps/d004_head.tex"
        );
        assert_eq!(
            item_icon_archive_entry("items/items/gearhead/bitmaps/d004_head.tex"),
            "items/gearhead/bitmaps/d004_head.tex"
        );
    }

    #[test]
    fn paperdoll_positions_cover_each_equipment_slot_once() {
        let positioned = PAPERDOLL_FRAME_SLOTS
            .into_iter()
            .map(|(slot, _)| slot)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(positioned.len(), SLOTS.len());
        assert!(SLOTS.iter().all(|slot| positioned.contains(slot)));
    }

    #[test]
    fn whole_slot_lock_accessible_names_are_unique_and_nonempty() {
        let names = SLOTS
            .iter()
            .map(|slot| whole_slot_lock_accessible_name(slot.name()))
            .collect::<Vec<_>>();
        let unique = names.iter().collect::<std::collections::HashSet<_>>();

        assert_eq!(unique.len(), SLOTS.len());
        assert!(names.iter().all(|name| !name.trim().is_empty()));
    }

    #[test]
    fn tex_decoder_rejects_truncation_corruption_compression_and_unbounded_dimensions() {
        let valid = tex_fixture(32, &[1, 2, 3, 4]);
        for malformed in [
            valid[..100].to_vec(),
            {
                let mut value = valid.clone();
                value[3] = 1;
                value
            },
            {
                let mut value = valid.clone();
                value[12..16].copy_from_slice(b"DDS ");
                value
            },
            {
                let mut value = valid.clone();
                value[96..100].copy_from_slice(b"DXT1");
                value
            },
            {
                let mut value = valid.clone();
                value[92..96].copy_from_slice(&0x41u32.to_le_bytes());
                value
            },
            {
                let mut value = valid.clone();
                value[104..108].copy_from_slice(&0x00ff0000u32.to_le_bytes());
                value
            },
            {
                let mut value = valid.clone();
                value[100..104].copy_from_slice(&8u32.to_le_bytes());
                value
            },
            {
                let mut value = valid.clone();
                value[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
                value
            },
            {
                let mut value = valid.clone();
                value.pop();
                let size = (value.len() - 12) as u32;
                value[8..12].copy_from_slice(&size.to_le_bytes());
                value
            },
        ] {
            assert!(decode_tex_v2_ddsr(&malformed).is_err());
        }
    }

    #[test]
    fn selector_suggestions_are_valid_canonical_grammar_entries() {
        let options = selector_catalog();
        assert!(options.iter().any(|item| item.value == "base:Head"));
        assert!(options.iter().any(|item| item.value == "relic-bonus:Relic"));
        for selector in [
            "skills",
            "devotions",
            "attributes",
            "components",
            "augments",
            "ascended",
            "gear",
            "base",
            "prefix",
            "suffix",
            "relic-bonus",
        ] {
            assert!(
                options.iter().any(|item| item.value == selector),
                "missing {selector}"
            );
        }
        for slot in SLOTS {
            assert!(
                options.iter().any(|item| item.value == slot.name()),
                "missing slot selector {}",
                slot.name()
            );
            for part in PARTS {
                let selector = format!("{}:{}", part.name(), slot.name());
                if parse_only_selectors(&selector).is_ok() {
                    assert!(
                        options.iter().any(|item| item.value == selector),
                        "missing {selector}"
                    );
                }
            }
        }
        assert!(
            options
                .iter()
                .all(|item| parse_only_selectors(&item.value).is_ok())
        );
        assert!(
            selector_suggestions("component:ri", 8)
                .iter()
                .any(|item| item.value == "components:Ring 1")
        );
        assert_eq!(
            replace_current_selector("skills, component:Ri", "components:Ring 1"),
            "skills, components:Ring 1"
        );
        assert!(selector_catalog().len() > selector_suggestions("", 8).len());
    }

    #[test]
    fn allocated_skill_choices_require_points_and_mastery_unlock() {
        let gui = fixture_gui();
        let model = gui.app.as_ref().unwrap().model();
        let mut trees = model.trees.clone();
        let tree = trees.iter_mut().find(|tree| tree.id == 2).unwrap();
        tree.skills[0].mastery_req = 6;
        let path = tree.skills[0].path.clone();
        let mut build = gui.build.clone().unwrap();
        build.skills.points.insert(path.clone(), 3);
        build.mastery[0] = 5;
        assert!(allocated_main_skills(&build, &trees, model).is_empty());

        build.mastery[0] = 6;
        let choices = allocated_main_skills(&build, &trees, model);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].path, path);
        assert_eq!(choices[0].mastery, "Fixture class");
        assert_eq!((choices[0].hard_rank, choices[0].hard_max), (3, 16));
        assert_eq!(choices[0].effective_rank, 3);
    }

    #[test]
    fn main_skill_picker_uses_typed_main_action_roles() {
        let gui = fixture_gui();
        let model = gui.app.as_ref().unwrap().model();
        let mut trees = model.trees.clone();
        let tree = trees.iter_mut().find(|tree| tree.id == 2).unwrap();
        let base = tree.skills[0].clone();
        let mut passive = base.clone();
        passive.path = "records/skills/test/passive.dbr".into();
        passive.type_name = "Skill_Passive".into();
        tree.skills.push(passive.clone());
        let mut toggle = base.clone();
        toggle.path = "records/skills/test/toggle.dbr".into();
        toggle.type_name = "Skill_BuffSelfToggled".into();
        tree.skills.push(toggle.clone());
        let mut unknown = base.clone();
        unknown.path = "records/skills/test/unclassified_attack.dbr".into();
        unknown.level_stats = vec![vec![]];
        unknown.damage_payload_levels.clear();
        tree.skills.push(unknown.clone());

        let mut build = Build::default();
        build.classes[0] = tree.id;
        build.mastery[0] = 20;
        for skill in [&base, &passive, &toggle, &unknown] {
            build.skills.points.insert(skill.path.clone(), 1);
        }

        let choices = allocated_main_skills(&build, &trees, model);
        assert!(choices.iter().any(|choice| choice.path == base.path));
        assert!(
            choices.iter().any(|choice| {
                choice.path == passive.path && choice.unavailable_reason.is_some()
            })
        );
        assert!(
            choices.iter().any(|choice| {
                choice.path == toggle.path && choice.unavailable_reason.is_some()
            })
        );
        assert!(
            choices.iter().any(|choice| {
                choice.path == unknown.path && choice.unavailable_reason.is_some()
            })
        );
    }

    #[test]
    fn main_skill_payload_role_follows_the_parsed_buff_record_chain() {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::store::Store;

        let attack_path = "records/skills/test/attack_wrapper.dbr";
        let payload_path = "records/skills/test/attack_payload.dbr";
        let store = Store {
            records: std::collections::HashMap::from([
                (
                    attack_path.into(),
                    Record {
                        path: attack_path.into(),
                        type_name: "Skill_AttackSpell".into(),
                        fields: vec![Field {
                            name: "buffSkillName".into(),
                            values: vec![FieldValue::Str(payload_path.into())],
                        }],
                    },
                ),
                (
                    payload_path.into(),
                    Record {
                        path: payload_path.into(),
                        type_name: "SkillBuff".into(),
                        fields: vec![Field {
                            name: "offensivePhysicalMin".into(),
                            values: vec![FieldValue::Float(1.0)],
                        }],
                    },
                ),
            ]),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let skill =
            gd_model::skills::parse_skill(store.get(attack_path).unwrap(), &store, &mut vocab);
        assert_eq!(
            gd_model::skills::main_action_role(&skill, &vocab, 1),
            gd_model::skills::MainActionRole::DirectDamage
        );
    }

    #[test]
    fn invalid_item_lock_disables_search_and_owned_counts_use_owned_catalog() {
        let mut gui = fixture_gui();
        gui.item_locks.push(ItemLockInput {
            count: "1".into(),
            ..Default::default()
        });
        assert!(gui.item_lock_specs().is_err());
        assert!(!gui.can_start_search());
        gui.item_locks[0].count.clear();
        assert!(gui.item_lock_specs().is_err());

        gui.item_locks.clear();
        gui.owned_item_catalog = vec![
            ItemSuggestion {
                path: "records/items/gear/ring_a.dbr".into(),
                name: "Signet of the Ashen Grove".into(),
                slot: "Ring".into(),
                level: 50,
                owned_count: Some(2),
            },
            ItemSuggestion {
                path: "records/items/gear/ring_b.dbr".into(),
                name: "Signet of the Ashen Grove (Mythical)".into(),
                slot: "Ring".into(),
                level: 94,
                owned_count: Some(1),
            },
        ];
        gui.item_catalog.clear();
        assert_eq!(gui.owned_item_match_count("Signet of the Ashen Grove"), 3);
    }

    #[test]
    fn owned_catalog_loading_is_async_and_source_errors_become_validation() {
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.page = Page::Search;
        gui.sync_owned_catalog();
        assert!(matches!(
            gui.owned_catalog_status,
            OwnedCatalogStatus::Loading(_)
        ));
        assert!(gui.owned_catalog_task.is_some());

        for _ in 0..100 {
            gui.poll_owned_catalog();
            if !matches!(gui.owned_catalog_status, OwnedCatalogStatus::Loading(_)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(
            &gui.owned_catalog_status,
            OwnedCatalogStatus::Stale(_, _)
        ));
        assert!(gui.owned_catalog_error().is_some());
    }

    #[test]
    fn owned_source_stamp_detects_same_path_content_changes() {
        let (path, _cleanup) = temp_save_path();
        std::fs::write(&path, b"first inventory").unwrap();
        let key = OwnedCatalogKey {
            game_dir: String::new(),
            player_path: path.display().to_string(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
        };
        let first = owned_catalog_stamp(&key).unwrap();
        assert_eq!(first, owned_catalog_stamp(&key).unwrap());
        std::fs::write(&path, b"other inventory").unwrap();
        assert_ne!(first, owned_catalog_stamp(&key).unwrap());
    }

    #[test]
    fn unchanged_owned_source_check_keeps_catalog_without_reloading_it() {
        let (path, _cleanup) = temp_save_path();
        std::fs::write(&path, b"inventory").unwrap();
        let mut gui = fixture_gui();
        gui.owned_sources = true;
        gui.page = Page::Search;
        gui.owned_catalog_dirty = false;
        gui.owned_item_catalog = vec![ItemSuggestion {
            path: "records/items/gear/kept.dbr".into(),
            name: "Kept item".into(),
            slot: "Ring".into(),
            level: 1,
            owned_count: Some(1),
        }];
        let key = OwnedCatalogKey {
            game_dir: gui.game_dir.clone(),
            player_path: path.display().to_string(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
        };
        gui.save_path = key.player_path.clone();
        let stamp = owned_catalog_stamp(&key).unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(stamp.clone())).unwrap();
        gui.owned_catalog_status = OwnedCatalogStatus::Checking(key.clone());
        gui.owned_catalog_check_task = Some(OwnedCatalogCheckTask {
            key: key.clone(),
            expected: stamp.clone(),
            receiver,
        });

        gui.poll_owned_catalog_check();

        assert_eq!(
            gui.owned_catalog_status,
            OwnedCatalogStatus::Ready(key, stamp)
        );
        assert_eq!(gui.owned_item_catalog[0].name, "Kept item");
        assert!(gui.owned_catalog_task.is_none());
        assert!(!gui.owned_catalog_dirty);
    }
}
