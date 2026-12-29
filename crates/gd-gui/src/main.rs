use std::collections::{BTreeMap, HashMap};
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

mod icons;
mod item_picker_state;
mod palette;
mod recommendations;
mod settings;
mod skills_devotions_panel;
mod vault_panel;
mod workbench_panel;
mod workspace;
use icons::DecodedIcon;
use item_picker_state::{ItemPickerChoice, ItemPickerFilters, ItemPickerState, ItemPickerView};
use settings::Settings;
use skills_devotions_panel::{BuildTab, SkillsDevotionsPanel};
use workspace::{DetectedCharacter, WorkspaceIntake};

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

const DIFFICULTIES: [&str; 4] = ["Ascendant", "Ultimate", "Elite", "Normal"];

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    Character,
    Workbench,
    Vault,
    Changes,
    Search,
    Compare,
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

    fn allowed_changes(&self, locked_slots: &[String]) -> String {
        let active = |parts: &[usize]| {
            self.cells.iter().zip(SLOTS).any(|(row, slot)| {
                !locked_slots
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(slot.name()))
                    && parts.iter().any(|&part| row[part])
            })
        };
        let labels = [
            (active(&[0]), "Gear"),
            (active(&[1, 2]), "affixes"),
            (active(&[3]), "Ascended bonuses"),
            (active(&[4]), "components"),
            (active(&[5]), "augments"),
            (self.non_slot[0], "skills"),
            (self.non_slot[1], "devotions"),
            (self.non_slot[2], "attributes"),
            (active(&[6]), "relic bonus"),
        ];
        let enabled = labels
            .into_iter()
            .filter_map(|(enabled, label)| enabled.then_some(label))
            .collect::<Vec<_>>();
        if enabled.is_empty() {
            "No changes allowed".into()
        } else {
            enabled.join(", ")
        }
    }
}

struct ImportedCharacter {
    character_name: String,
    source_metadata: serde_json::Value,
    transfer_path: Option<PathBuf>,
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

impl BuildDraft {
    fn from_build(build: Build) -> Self {
        Self {
            build,
            picker: None,
            item_filter: String::new(),
            preview_item: None,
            devotion_filter: String::new(),
            confirm_nominal_rolls: false,
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainSkillSource {
    Mastery,
    ItemGrant,
    WeaponAttack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MainSkillChoice {
    path: String,
    name: String,
    mastery: String,
    source: MainSkillSource,
    hard_rank: u8,
    effective_rank: u8,
    hard_max: u8,
    bitmap: Option<String>,
    unavailable_reason: Option<String>,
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
    ApplyUpgrade(u64),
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
    unlimited: bool,
}

enum BackgroundTask {
    Loading(Receiver<anyhow::Result<LoadedGameData>>),
    Inspecting(Receiver<anyhow::Result<ImportedCharacter>>),
}

/// One in-flight operation and all request identity needed to interpret its
/// eventual result. Keeping these together prevents a worker from outliving
/// the input snapshot and metadata that belong to it.
struct PendingImprovement {
    operation: ProductOperationHandle,
    snapshot: InputSnapshot,
    request_metadata: serde_json::Value,
    previous_selection: Option<usize>,
    identity_invalidated: bool,
    unlimited: bool,
    started_at: std::time::Instant,
    progress_high_water: f32,
}

struct LoadedGameData {
    model: gd_app::LoadedModel,
    ui_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_catalog: Vec<ItemSuggestion>,
}

#[derive(Clone, PartialEq)]
struct BuildHudKey {
    build: Build,
    difficulty: usize,
    aggregation: usize,
    encounter: String,
}

#[derive(Clone)]
struct HudStats {
    dps: String,
    ehp: String,
    worst_max_hit: String,
    life: String,
    recovery_per_sec: String,
    oa_da: String,
    armor_absorb: String,
    energy_regen: String,
    resists: Vec<(&'static str, f32, f32, f32)>,
    worst_resist_value: String,
    worst_resist_name: String,
    worst_resist_deficit: bool,
}

#[derive(Default)]
struct BuildHud {
    key: Option<BuildHudKey>,
    pending: Option<(BuildHudKey, Receiver<Option<HudStats>>)>,
    stats: Option<HudStats>,
}

struct Gui {
    page: Page,
    last_scrolled_page: Option<Page>,
    detected_characters: Vec<DetectedCharacter>,
    character_filter: String,
    workspace_intake: WorkspaceIntake,
    app: Option<Arc<Application>>,
    workbench: workbench_panel::DiagnosticsLifecycle,
    vault: vault_panel::VaultPanelState,
    build_hud: BuildHud,
    ui_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
    item_archives: Vec<Arc<Mutex<gd_data::arc::ArcIndex>>>,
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
    item_picker: ItemPickerState,
    picker_filters: ItemPickerFilters,
    layer_availability: HashMap<(Slot, u32, u32), [bool; EDIT_LAYERS.len()]>,
    relic_bonus_indices: Arc<HashMap<String, u32>>,
    skills_devotions: SkillsDevotionsPanel,
    build_tab: BuildTab,
    selected_equipment_slot: Option<Slot>,
    last_inspected_slot: Option<Slot>,
    manual_build: bool,
    imported_save_fingerprint: String,
    source_metadata: Option<serde_json::Value>,
    import_identity: Option<CharacterImportIdentity>,
    import_stale_reason: Option<String>,
    last_request_metadata: Option<serde_json::Value>,
    completed_snapshot: Option<InputSnapshot>,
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
    unlimited: bool,
    pending_improvement: Option<PendingImprovement>,
    background: Option<BackgroundTask>,
    progress: Option<gd_app::ProductTelemetry>,
    result: Option<ProductImproveResult>,
    result_stale: bool,
    selected: Option<usize>,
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
            budget: String::new(),
            timeout: "60".into(),
            unlimited: false,
            ..Self::empty()
        };
        gui.sync_selector_from_scope();
        gui
    }
}

impl Gui {
    fn empty() -> Self {
        Self {
            page: Page::Character,
            last_scrolled_page: None,
            detected_characters: Vec::new(),
            character_filter: String::new(),
            workspace_intake: WorkspaceIntake::Idle,
            app: None,
            workbench: workbench_panel::DiagnosticsLifecycle::default(),
            vault: vault_panel::VaultPanelState::default(),
            build_hud: BuildHud::default(),
            ui_archives: Vec::new(),
            item_archives: Vec::new(),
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
            item_picker: ItemPickerState::default(),
            picker_filters: ItemPickerFilters::default(),
            layer_availability: HashMap::new(),
            relic_bonus_indices: Arc::default(),
            skills_devotions: SkillsDevotionsPanel::default(),
            build_tab: BuildTab::Gear,
            selected_equipment_slot: None,
            last_inspected_slot: None,
            manual_build: false,
            imported_save_fingerprint: String::new(),
            source_metadata: None,
            import_identity: None,
            import_stale_reason: None,
            last_request_metadata: None,
            completed_snapshot: None,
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
            unlimited: false,
            pending_improvement: None,
            background: None,
            progress: None,
            result: None,
            result_stale: false,
            selected: None,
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
        gui.initialize_workspace();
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
            return Some("Load Grim Dawn data in Character first.".into());
        }
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            return Some("The game-data path changed. Load game data again.".into());
        }
        if let Some(reason) = &self.import_stale_reason {
            return Some(reason.clone());
        }
        if self.build.is_none() {
            return Some("Import a character or create a blank build in Character first.".into());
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
            return Some("The character, save, chosen skill, or game-data path changed. Review the save in Character and import it again.".into());
        }
        let build = self.build.as_ref()?;
        if let Some(errors) = self.build_validation_errors(build)
            && !errors.is_empty()
        {
            return Some(format!(
                "Fix {} build validation issue(s) in Build & Gear first.",
                errors.len()
            ));
        }
        if build.main_skill.as_deref() != Some(self.main_skill.trim()) {
            return Some("Choose a valid main attack in Build & Gear first.".into());
        }
        None
    }

    fn build_validation_errors(&self, build: &Build) -> Option<Vec<String>> {
        let model = self.app.as_ref()?.model();
        let validator = gd_model::validation::BuildValidator::from_devotion_db(
            &model.trees,
            &model.items,
            &model.devotions,
        );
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
            self.app.as_deref().map(Application::model_handle)
        } else {
            None
        };
        let worker_key = key.clone();
        let source_metadata = self.source_metadata.clone();
        self.schedule_freshness_work(action, key, checks_owned_sources, move || {
            run_freshness_check(
                &worker_key,
                model.as_deref(),
                checks_owned_sources,
                |model, sources| {
                    inventory_source_identity(model, sources, source_metadata.as_ref())
                        .map(|(identity, _)| identity)
                },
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
        if let Some(pending) = &self.pending_improvement {
            pending.operation.cancel();
        }
        self.invalidate_context();
        self.import_stale_reason = Some(reason.clone());
        self.error = Some(reason.clone());
        self.error_revision = self.error_revision.wrapping_add(1);
        self.status = reason;
        self.state = RunState::Error;
        self.page = Page::Character;
    }

    fn refresh_import_staleness(&mut self) {
        if self.background.is_some() || self.pending_improvement.is_some() {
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
            "Your character changed. Return to Character, inspect the save, choose a main attack, and load it again.".into()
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
            unlimited: self.unlimited,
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
            && snapshot.unlimited == self.unlimited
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
                "The imported player save could not be read. Check the save path, inspect it in Character, then import again.".into(),
            );
            return;
        }
        if let Some(import) = &key.import
            && let Some(player_fingerprint) = result.player_save_fingerprint.as_deref()
        {
            if player_fingerprint != import.save_fingerprint {
                self.invalidate_import_for_save(
                    "Your player save changed after import. Choose character, inspect the updated save, choose a main skill, and import again.".into(),
                );
                return;
            }
        } else if key.import.is_some()
            && result.player_save_fingerprint.is_none()
            && result.source_error.is_none()
        {
            self.invalidate_import_for_save(
                "The imported player save could not be read. Check the save path, inspect it in Character, then import again.".into(),
            );
            return;
        }
        if let Some(error) = result.source_error {
            self.fail_freshness_check(SourceFreshness::VerificationFailed(error), actions);
            return;
        }
        if key.import.is_some() && result.player_save_fingerprint.is_none() {
            self.invalidate_import_for_save(
                "The imported player save could not be read. Check the save path, inspect it in Character, then import again.".into(),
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
                if (self.owned_sources || self.base_picker_needs_inventory())
                    && task.key == self.current_owned_catalog_key()
                {
                    self.owned_item_catalog = items;
                    self.owned_catalog_status = OwnedCatalogStatus::Ready(task.key, stamp);
                }
            }
            Ok(Err(error)) => {
                if (self.owned_sources || self.base_picker_needs_inventory())
                    && task.key == self.current_owned_catalog_key()
                {
                    self.owned_item_catalog.clear();
                    self.owned_catalog_status =
                        OwnedCatalogStatus::Stale(task.key, format!("{error:#}"));
                }
            }
            Err(TryRecvError::Empty) => self.owned_catalog_task = Some(task),
            Err(TryRecvError::Disconnected) => {
                if (self.owned_sources || self.base_picker_needs_inventory())
                    && task.key == self.current_owned_catalog_key()
                {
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
        let picker_needs_inventory = self.base_picker_needs_inventory();
        if !self.owned_sources && !picker_needs_inventory {
            self.owned_item_catalog.clear();
            self.owned_catalog_task = None;
            self.owned_catalog_check_task = None;
            self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
            self.owned_catalog_dirty = true;
            self.start_after_owned_check = false;
            return;
        }
        if self.page != Page::Search && !picker_needs_inventory {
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
        self.workbench.build_changed();
        self.build_hud.key = None;
        self.build_hud.stats = None;
        self.last_request_metadata = None;
        self.completed_snapshot = None;
        self.progress = None;
        self.result = None;
        self.result_stale = false;
        self.selected = None;
        if let Some(pending) = &mut self.pending_improvement {
            pending.previous_selection = None;
            pending.identity_invalidated = true;
            pending.operation.cancel();
        }
        self.source_check = None;
        self.source_freshness = SourceFreshness::Unchecked;
        self.verified_save = None;
    }

    fn load_model(&mut self) {
        if self.pending_improvement.is_some() || self.background.is_some() {
            self.set_error(
                "Cancel the active search and wait for it to finish before loading data again."
                    .into(),
            );
            return;
        }
        self.app = None;
        self.ui_archives.clear();
        self.item_archives.clear();
        self.item_catalog.clear();
        self.owned_item_catalog.clear();
        self.owned_catalog_task = None;
        self.owned_catalog_check_task = None;
        self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
        self.owned_catalog_dirty = true;
        self.start_after_owned_check = false;
        self.icons.clear();
        self.item_picker = ItemPickerState::default();
        self.layer_availability.clear();
        self.skills_devotions = SkillsDevotionsPanel::default();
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
        if self.pending_improvement.is_some() || self.background.is_some() {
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

    fn import_character(&mut self, destination: Page) {
        let Some(mut inspected) = self.inspection.take() else {
            self.set_error("Inspect the player save before importing the character.".into());
            return;
        };
        if inspected.save_path != self.save_path.trim() {
            self.inspection = Some(inspected);
            self.selected_main_skill = None;
            self.set_error("The save path changed. Inspect the save again.".into());
            return;
        }
        let path = self
            .selected_main_skill
            .as_ref()
            .and_then(|path| {
                inspected
                    .main_skills
                    .iter()
                    .find(|choice| choice.path == *path && choice.unavailable_reason.is_none())
            })
            .or_else(|| best_main_skill(&inspected.main_skills))
            .map(|choice| choice.path.clone());
        inspected.build.main_skill = path.clone();
        self.invalidate_context();
        self.character_name = inspected.character_name;
        self.difficulty = default_character_difficulty(inspected.build.level);
        self.main_skill = path.clone().unwrap_or_default();
        self.selected_main_skill = path;
        self.source_metadata = Some(inspected.source_metadata);
        self.build_tab = BuildTab::Gear;
        self.selected_equipment_slot = None;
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
        self.page = destination;
    }

    fn start_blank_build(&mut self) {
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            self.set_error("Load the current game-data path before starting a build.".into());
            return;
        }
        let Some(model) = self.app.as_deref().map(Application::model) else {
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
        self.build_tab = BuildTab::Gear;
        self.selected_equipment_slot = None;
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
        self.page = Page::Changes;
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
            self.error = Some("Confirm that this edited build can use typical item stats.".into());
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
        self.status = "Build draft applied.".into();
        self.state = RunState::Ready;
    }

    fn poll_background(&mut self) {
        let Some(task) = self.background.take() else {
            return;
        };
        match task {
            BackgroundTask::Loading(receiver) => match receiver.try_recv() {
                Ok(Ok(loaded)) => {
                    self.vault.refresh_items();
                    self.ui_archives = loaded.ui_archives;
                    self.item_archives = loaded.item_archives;
                    self.relic_bonus_indices = Arc::new(
                        loaded
                            .model
                            .items
                            .relic_bonuses
                            .iter()
                            .enumerate()
                            .map(|(index, item)| (item.path.clone(), index as u32))
                            .collect(),
                    );
                    self.app = Some(Arc::new(Application::new(loaded.model)));
                    self.item_catalog = loaded.item_catalog;
                    self.owned_catalog_status = OwnedCatalogStatus::Unchecked;
                    self.loaded_game_dir = Some(self.game_dir.trim().to_string());
                    self.state = RunState::Empty;
                    self.error = None;
                    self.status = "Game data loaded. Import a player save.".into();
                }
                Ok(Err(error)) => {
                    self.set_error_with_details(
                        "Game data could not be loaded. Check your Grim Dawn installation path in Character and try again.",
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
            BackgroundTask::Inspecting(receiver) => match receiver.try_recv() {
                Ok(Ok(imported)) => {
                    let mut imported = imported;
                    for (bitmap, decoded) in std::mem::take(&mut imported.decoded_icons) {
                        let decoded = decoded.ok();
                        self.icons.entry(bitmap).or_insert(IconState {
                            decoded,
                            texture: None,
                        });
                    }
                    self.selected_main_skill =
                        best_main_skill(&imported.main_skills).map(|choice| choice.path.clone());
                    if self.build.is_none() {
                        self.difficulty = default_character_difficulty(imported.build.level);
                    }
                    self.transfer_path = imported
                        .transfer_path
                        .as_ref()
                        .map_or_else(String::new, |path| path.display().to_string());
                    self.settings_dirty = true;
                    self.inspection = Some(imported);
                    self.state = RunState::Empty;
                    self.error = None;
                    let destination = if self.page == Page::Vault {
                        Page::Vault
                    } else if self.selected_main_skill.is_some() {
                        Page::Workbench
                    } else {
                        Page::Changes
                    };
                    self.import_character(destination);
                }
                Ok(Err(error)) => {
                    let message = player_save_recovery_message(&error);
                    self.set_error_with_details(&message, format!("{error:#}"));
                }
                Err(TryRecvError::Empty) => {
                    self.background = Some(BackgroundTask::Inspecting(receiver));
                }
                Err(TryRecvError::Disconnected) => {
                    self.set_error("Save reader stopped before returning a result.".into());
                }
            },
        }
    }

    fn survival_config(&self, encounter: &str) -> SurvivalConfig {
        SurvivalConfig {
            scenarios: default_scenarios(),
            primary: Some(encounter.to_string()),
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
            bail!("choose a main attack skill in Allowed changes first");
        }
        if let Some(errors) = self.build_validation_errors(&build)
            && !errors.is_empty()
        {
            bail!("build is invalid: {}", errors.join("; "));
        }
        let budget = if self.unlimited || self.budget.trim().is_empty() {
            None
        } else {
            Some(parse_u64(&self.budget, "evaluation budget")?)
        };
        let timeout = if self.unlimited {
            0
        } else {
            parse_u64(&self.timeout, "timeout")?
        };
        let unlimited = self.unlimited || timeout == 0;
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
        let mut survival = self.survival_config(&self.encounter);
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
            budget_evals: budget,
            timeout: std::time::Duration::from_secs(timeout),
            unlimited,
            source_metadata,
            policy_metadata: Some(policy_metadata),
            ..Default::default()
        })
    }

    fn start(&mut self) {
        self.request_freshness_check(FreshnessAction::StartSearch);
    }

    fn start_after_freshness(&mut self) {
        if self.pending_improvement.is_some() || self.background.is_some() {
            return;
        }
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
        let vault_path = self
            .owned_sources
            .then(|| gd_stash::default_vault_path().ok())
            .flatten()
            .filter(|path| path.is_file());
        let started = match vault_path {
            Some(path) => app.start_product_improve_with_vault(request, path),
            None => app.start_product_improve(request),
        };
        match started {
            Ok(operation) => {
                let previous_selection = self.selected.take();
                if self
                    .completed_snapshot
                    .as_ref()
                    .is_some_and(|previous| previous != &snapshot)
                {
                    self.result_stale = true;
                }
                self.pending_improvement = Some(PendingImprovement {
                    operation,
                    snapshot,
                    request_metadata,
                    previous_selection,
                    identity_invalidated: false,
                    unlimited: self.unlimited || self.timeout.trim() == "0",
                    started_at: std::time::Instant::now(),
                    progress_high_water: 0.0,
                });
                self.progress = None;
                self.state = RunState::Running;
                self.error = None;
                self.technical_error = None;
                self.status = "Searching for build improvements…".into();
            }
            Err(error) => {
                self.set_error_with_details(
                    "Search could not start. Review the build, search scope, and source settings.",
                    format!("{error:#}"),
                );
            }
        }
    }

    fn poll_operation(&mut self) {
        let Some(pending) = &mut self.pending_improvement else {
            return;
        };
        self.progress = pending.operation.progress();
        if !pending.unlimited {
            let target_secs = pending
                .snapshot
                .timeout
                .parse::<f32>()
                .unwrap_or(60.0)
                .max(1.0);
            let time_fraction =
                (pending.started_at.elapsed().as_secs_f32() / target_secs).min(0.98);
            let chain_fraction = self
                .progress
                .as_ref()
                .filter(|progress| progress.chains_total > 0)
                .map_or(0.0, |progress| {
                    (progress.chains_completed as f32 / progress.chains_total as f32).min(1.0)
                });
            pending.progress_high_water = pending
                .progress_high_water
                .max(time_fraction.max(chain_fraction));
        }
        let Some(done) = pending.operation.try_join() else {
            return;
        };
        let Some(pending) = self.pending_improvement.take() else {
            self.set_error("Search completed without its pending request identity.".into());
            return;
        };
        let mut snapshot = pending.snapshot;
        let mut metadata = pending.request_metadata;
        let previous_selection = pending.previous_selection;
        let identity_invalidated = pending.identity_invalidated;
        self.progress = None;
        match done {
            Ok(result) => {
                if result.completed().is_some() {
                    if identity_invalidated {
                        self.set_error(
                            "Search completed without its input snapshot; result withheld.".into(),
                        );
                        return;
                    }
                    let envelope_fingerprint = result
                        .file()
                        .and_then(|file| file.source.as_ref())
                        .and_then(|source| source.pointer("/owned_sources/envelope/content_sha256"))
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
                            self.selected = previous_selection.or(self.selected);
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
                        .named_recommendations()
                        .iter()
                        .find(|(name, _)| name.to_ascii_lowercase().contains("balanced"))
                        .and_then(|(_, chosen)| {
                            result.alternatives().iter().position(|candidate| {
                                candidate.identity_hash == chosen.identity_hash
                            })
                        })
                        .or_else(|| (!result.alternatives().is_empty()).then_some(0));
                    if self.page == Page::Search {
                        self.page = Page::Compare;
                    }
                    self.completed_snapshot = Some(snapshot);
                    self.last_request_metadata = Some(metadata);
                    self.result = Some(result);
                    self.state = RunState::Complete;
                    self.result_stale = false;
                    self.source_freshness = SourceFreshness::Unchecked;
                    self.status = "Search complete. Select an alternative to inspect it.".into();
                } else {
                    let previous = self.result.take().map(|result| {
                        (
                            result,
                            self.completed_snapshot.take(),
                            self.last_request_metadata.take(),
                            previous_selection,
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
                        if self.page == Page::Search {
                            self.page = Page::Compare;
                        }
                    }
                }
            }
            Err(error) => {
                self.selected = previous_selection.or(self.selected);
                self.result_stale =
                    retained_result_is_stale(self.result_stale, self.completed_result_is_current());
                self.set_search_error(error);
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
                        .unwrap_or_else(|| effect.mechanic.clone());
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
                "Automated DPS ranking is withheld because this build uses unsupported effects.\n{affected}\nLab & Calcs still shows resistances, defenses, energy and point budgets."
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
        if let Some(name) = localized_skill_name(model, record_path) {
            return Some(name);
        }
        if let Some(name) = model.devotions.names.get(record_path) {
            return Some(name.clone());
        }
        if let Some(skill) = model.items.grants.skill(record_path).or_else(|| {
            model
                .items
                .native_default_attack
                .as_ref()
                .filter(|skill| skill.path == record_path)
        }) {
            return Some(skill.name.clone());
        }
        if let Some(item) = item_for_path(model, record_path) {
            return Some(strip_game_markup(&item.name));
        }
        ["itemName", "displayName", "skillName"]
            .into_iter()
            .find_map(|field| record_display_name(model, record_path, field))
            .or_else(|| {
                if !record_path.contains("/devotion/") {
                    return None;
                }
                model
                    .devotions
                    .constellations
                    .iter()
                    .filter_map(|(path, stars)| {
                        let index = stars.iter().position(|star| star == record_path)?;
                        let name = model.devotions.names.get(path)?;
                        Some((name, index))
                    })
                    .min()
                    .map(|(name, index)| format!("{name} · Star {}", index + 1))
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
        let Some(inspection) = self.workbench_save() else {
            return;
        };
        let choices = inspection.main_skills.clone();
        let available = choices
            .iter()
            .filter(|choice| choice.unavailable_reason.is_none())
            .collect::<Vec<_>>();
        let unavailable = choices
            .iter()
            .filter(|choice| choice.unavailable_reason.is_some())
            .collect::<Vec<_>>();
        if available.is_empty() && unavailable.is_empty() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "No supported main attacks were found for this character.",
            );
            return;
        }
        ui.strong("Main attack");
        self.draw_skill_cards(ui, &available);
        if !unavailable.is_empty() {
            ui.collapsing("Unavailable actions", |ui| {
                self.draw_skill_cards(ui, &unavailable);
            });
        }
    }

    fn draw_skill_cards(&mut self, ui: &mut egui::Ui, choices: &[&MainSkillChoice]) {
        let columns = ((ui.available_width() + ui.spacing().item_spacing.x) / 220.0)
            .floor()
            .max(1.0) as usize;
        for row in choices.chunks(columns) {
            ui.columns(columns, |columns| {
                for (ui, choice) in columns.iter_mut().zip(row) {
                    let selected =
                        self.selected_main_skill.as_deref() == Some(choice.path.as_str());
                    let label = format!(
                        "{}{} · rank {}",
                        if selected { "• " } else { "" },
                        strip_game_markup(&choice.name),
                        choice.effective_rank,
                    );
                    let icon = choice.bitmap.as_deref().and_then(|bitmap| {
                        cached_icon_texture_id(
                            &mut self.icons,
                            ui.ctx(),
                            &self.ui_archives,
                            bitmap,
                            "skill-icon",
                            load_skill_icon,
                        )
                    });
                    let button = egui::Button::opt_image_and_text(
                        icon.map(|texture| egui::Image::new((texture, egui::Vec2::splat(22.0)))),
                        Some(egui::RichText::new(label).strong().into()),
                    )
                    .truncate()
                    .min_size(egui::vec2(ui.available_width(), 40.0))
                    .fill(if selected {
                        workspace::SELECTED
                    } else {
                        workspace::SURFACE
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if selected {
                            workspace::ACCENT
                        } else {
                            workspace::BORDER
                        },
                    ));
                    let response = ui.add_enabled(choice.unavailable_reason.is_none(), button);
                    let response = if let Some(reason) = &choice.unavailable_reason {
                        response.on_disabled_hover_text(format!("{} · {reason}", choice.name))
                    } else {
                        response.on_hover_text(format!(
                            "{} · {} · effective rank {} · {} allocated (maximum {})",
                            choice.name,
                            choice.mastery,
                            choice.effective_rank,
                            choice.hard_rank,
                            choice.hard_max,
                        ))
                    };
                    if response.clicked() {
                        self.selected_main_skill = Some(choice.path.clone());
                    }
                }
            });
        }
    }

    fn draw_configuration(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.draw_character_workspace(ui, frame.storage_mut());
    }

    fn apply_preset(&mut self, preset: ScopePreset) {
        self.scope = ScopeMatrix::preset(preset);
        self.sync_selector_from_scope();
    }

    fn draw_build_editor(&mut self, ui: &mut egui::Ui) {
        let Some(model) = self.app.as_deref().map(Application::model_handle) else {
            ui.heading("Build");
            ui.label("Load Grim Dawn data in Character first.");
            return;
        };
        ui.heading("Build & Gear");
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
        let Some(draft) = self.draft.take() else {
            ui.label("Start a blank build or choose a character in Character.");
            return;
        };
        if self.pending_improvement.is_some() {
            ui.colored_label(
                workspace::ACCENT,
                "An upgrade search is running in the background. You can keep reviewing and editing your draft here.",
            );
        }
        self.draw_build_draft(ui, draft, &model);
    }

    fn draw_build_draft(
        &mut self,
        ui: &mut egui::Ui,
        mut draft: BuildDraft,
        model: &Arc<gd_app::LoadedModel>,
    ) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (BuildTab::Gear, "Gear"),
                (BuildTab::Skills, "Skills & Masteries"),
                (BuildTab::Devotions, "Devotions"),
            ] {
                ui.selectable_value(&mut self.build_tab, tab, label);
            }
        });
        match self.build_tab {
            BuildTab::Gear => self.draw_manual_equipment(ui, &mut draft, model),
            BuildTab::Skills => self.skills_devotions.draw_skills(
                ui,
                model,
                &mut draft.build,
                &mut self.icons,
                &self.ui_archives,
            ),
            BuildTab::Devotions => self.skills_devotions.draw_devotions(
                ui,
                model,
                &mut draft.build,
                &mut draft.devotion_filter,
            ),
        }
        let choices = allocated_main_skills(&draft.build, &model.trees, &model);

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
                "Use typical item stats for this edited build.",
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
        workspace::card_frame().show(ui, |ui| {
            ui.heading("Draft actions");
            ui.horizontal_wrapped(|ui| {
                let matches_applied = self.build.as_ref() == Some(&draft.build);
                let blocked = if !errors.is_empty() {
                    "Fix the build issues shown above."
                } else if !valid_main_skill {
                    "Choose an available skill under Skills & Masteries."
                } else if gear_changed && self.imported_rolls && !draft.confirm_nominal_rolls {
                    "Confirm the use of typical item stats for the edited gear."
                } else {
                    ""
                };
                apply = ui
                    .add_enabled(
                        can_apply && !matches_applied && blocked.is_empty(),
                        workspace::primary_button("Apply build edits"),
                    )
                    .on_hover_text("Use this draft as the build for calculations and search.")
                    .on_disabled_hover_text(if matches_applied { "These edits are already applied." } else { blocked })
                    .clicked();
                discard = ui.button("Discard draft")
                    .on_hover_text("Restore the applied build, or close the draft if no build has been applied.")
                    .clicked();
                if self.build.is_some() {
                    open_search = ui
                        .add_enabled(
                            can_apply && matches_applied,
                            workspace::primary_button("Continue to search"),
                        )
                        .on_hover_text("Open Optimize with the applied build and current search settings.")
                        .on_disabled_hover_text(if blocked.is_empty() { "Apply your build edits first." } else { blocked })
                        .clicked();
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
    ) {
        workspace::card_frame().show(ui, |ui| {
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let doll_width = (width * 0.46).min(400.0);
            let scale = doll_width / 320.0;
            let height = 360.0 * scale;
            ui.horizontal_top(|ui| {
                self.draw_paperdoll(ui, draft, model, scale);
                ui.allocate_ui_with_layout(
                    egui::vec2(width - doll_width - gap, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width - doll_width - gap);
                        let slot = self.selected_equipment_slot.unwrap_or(Slot::Head);
                        self.draw_selected_equipment(ui, draft, model, slot, height);
                    },
                );
            });
        });
    }

    fn draw_paperdoll(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut BuildDraft,
        model: &gd_app::LoadedModel,
        scale: f32,
    ) {
        use Slot::*;
        const RECTS: [(Slot, &str, [f32; 4]); 14] = [
            (MainHand, "Main Hand", [4., 4., 64., 120.]),
            (OffHand, "Off Hand", [252., 4., 64., 120.]),
            (Head, "Head", [128., 4., 64., 64.]),
            (Amulet, "Neck", [210., 4., 34., 32.]),
            (Ring1, "Ring 1", [76., 40., 34., 32.]),
            (Ring2, "Ring 2", [210., 40., 34., 32.]),
            (Chest, "Chest", [4., 136., 64., 94.]),
            (Legs, "Legs", [4., 240., 64., 94.]),
            (Shoulders, "Shoulders", [252., 130., 64., 64.]),
            (Hands, "Hands", [252., 200., 64., 64.]),
            (Feet, "Feet", [252., 270., 64., 64.]),
            (Relic, "Relic", [76., 320., 34., 34.]),
            (Waist, "Waist", [128., 320., 64., 34.]),
            (Medal, "Medal", [210., 320., 34., 34.]),
        ];
        let (canvas, _) =
            ui.allocate_exact_size(egui::vec2(320., 360.) * scale, egui::Sense::hover());
        let rect_at = |[x, y, w, h]: [f32; 4]| {
            egui::Rect::from_min_size(
                canvas.min + egui::vec2(x, y) * scale,
                egui::vec2(w, h) * scale,
            )
        };
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 5.0, ui.visuals().extreme_bg_color);
        let center = rect_at([76., 78., 168., 236.]);
        painter.rect(
            center,
            4.0,
            workspace::SURFACE,
            egui::Stroke::new(1.0, workspace::BORDER),
        );
        let emblem = center.center() - egui::vec2(0., 34.) * scale;
        let radius = 27.0 * scale;
        painter.add(egui::Shape::convex_polygon(
            vec![
                emblem - egui::vec2(0., radius),
                emblem + egui::vec2(radius, 0.),
                emblem + egui::vec2(0., radius),
                emblem - egui::vec2(radius, 0.),
            ],
            workspace::SELECTED,
            egui::Stroke::new(1.0, workspace::ACCENT.gamma_multiply(0.6)),
        ));
        let classes = draft
            .build
            .classes
            .into_iter()
            .filter(|&id| id != 0)
            .collect::<Vec<_>>();
        let class = workspace::combined_class_name(Some(&classes), Some(model));
        for (text, y, size, color) in [
            (
                format!("{}", draft.build.level),
                -34.,
                17.,
                workspace::ACCENT,
            ),
            (class, 19., 14., workspace::TEXT),
            (self.character_name.clone(), 42., 12., workspace::MUTED),
        ] {
            let galley = painter.layout(
                text,
                egui::FontId::proportional(size * scale),
                color,
                center.width() - 12. * scale,
            );
            painter.galley(
                egui::Align2::CENTER_CENTER
                    .anchor_size(center.center() + egui::vec2(0., y) * scale, galley.size())
                    .min,
                galley,
                color,
            );
        }

        for (slot, label, coords) in RECTS {
            let rect = rect_at(coords);
            let response = ui.interact(
                rect,
                ui.id().with(("paper_doll", slot)),
                egui::Sense::click(),
            );
            let item = slot_base_item(model, &draft.build, slot);
            let selected = self.selected_equipment_slot.unwrap_or(Head) == slot;
            let rarity = item.map_or(workspace::BORDER, |item| {
                palette::Rarity::for_item(item).color()
            });
            let fill = if response.hovered() || selected {
                workspace::SELECTED
            } else {
                workspace::SURFACE
            };
            painter.rect(rect, 3.0, fill, egui::Stroke::new(1.0, rarity));
            if let Some(item) = item {
                if let Some(texture) = self.item_icon_texture(ui.ctx(), model, item) {
                    let available = rect.shrink(4.0 * scale);
                    let size = texture.size_vec2();
                    let fit = (available.width() / size.x).min(available.height() / size.y);
                    painter.image(
                        texture.id(),
                        egui::Rect::from_center_size(rect.center(), size * fit),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                } else {
                    paint_missing_icon(&painter, rect.shrink(5.0 * scale), "?");
                }
            } else {
                let font_size = if coords[2] <= 34.0 { 9.0 } else { 10.0 };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(font_size * scale),
                    workspace::MUTED,
                );
            }
            if selected || response.has_focus() {
                painter.rect_stroke(
                    rect.expand(1.0),
                    3.0,
                    egui::Stroke::new(1.5, workspace::ACCENT),
                );
            }
            let tooltip = item.map_or_else(
                || format!("{label} · Empty"),
                |item| slot_preview(model, &draft.build, slot, &item.path),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    selected,
                    &tooltip,
                )
            });
            if response.clicked() || response.double_clicked() {
                self.selected_equipment_slot = Some(slot);
            }
            if response.double_clicked() {
                self.open_item_picker(draft, slot, ItemLayer::Base);
            }
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tooltip);
        }
    }

    fn open_item_picker(&mut self, draft: &mut BuildDraft, slot: Slot, layer: ItemLayer) {
        draft.picker = Some((slot, layer));
        draft.item_filter.clear();
        self.picker_filters = ItemPickerFilters::default();
        draft.preview_item = build_layer_path(&draft.build, slot, layer).map(str::to_string);
        self.item_picker.reset_scroll();
    }

    fn draw_selected_equipment(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut BuildDraft,
        model: &gd_app::LoadedModel,
        slot: Slot,
        height: f32,
    ) {
        let base = slot_base_item(model, &draft.build, slot);
        let mut pick = None;
        let top = ui.cursor().top();
        ui.horizontal(|ui| {
            ui.small(pretty_slot(slot.name()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(if base.is_some() {
                        "Replace"
                    } else {
                        "Choose item"
                    })
                    .clicked()
                {
                    pick = Some(ItemLayer::Base);
                }
            });
        });
        if let Some(item) = base {
            let name = full_item_name(
                model,
                &item.path,
                build_layer_path(&draft.build, slot, ItemLayer::Prefix),
                build_layer_path(&draft.build, slot, ItemLayer::Suffix),
            );
            self.draw_item_heading(ui, item, &name, ItemLayer::Base);
        }
        let available = base
            .and_then(|item| model.items.by_path.get(&item.path))
            .map(|&base_index| {
                *self
                    .layer_availability
                    .entry((slot, base_index, draft.build.level))
                    .or_insert_with(|| {
                        EDIT_LAYERS.map(|layer| {
                            layer_picker_available(
                                model,
                                &draft.build,
                                slot,
                                layer,
                                &self.relic_bonus_indices,
                            )
                        })
                    })
            })
            .unwrap_or_default();
        let show_layer = |layer: ItemLayer| {
            let index = EDIT_LAYERS
                .iter()
                .position(|&candidate| candidate == layer)
                .unwrap();
            available[index] || build_layer_path(&draft.build, slot, layer).is_some()
        };

        // Reserve the bottom controls first, then give the stats the space between them and the header.
        let header_bottom = ui.cursor().top();
        let width = ui.available_width();
        let body = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(width, (top + height - header_bottom).max(145.0)),
        );
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("equipment_footer")
                .max_rect(body)
                .layout(egui::Layout::bottom_up(egui::Align::Min)),
        );
        footer.horizontal_wrapped(|ui| {
            for (layer, label) in [
                (ItemLayer::Component, "Component"),
                (ItemLayer::Augment, "Augment"),
                (ItemLayer::Ascended, "Ascended Bonus"),
                (ItemLayer::RelicBonus, "Completion Bonus"),
            ] {
                if (layer == ItemLayer::Ascended && slot == Slot::Relic)
                    || (layer == ItemLayer::RelicBonus && slot != Slot::Relic)
                {
                    continue;
                }
                let response = ui.add_enabled(show_layer(layer), egui::Button::new(label));
                if response.clicked() {
                    pick = Some(layer);
                }
                if let Some(path) = build_layer_path(&draft.build, slot, layer) {
                    response.on_hover_text(item_preview(model, path, layer));
                }
            }
            if show_layer(ItemLayer::Prefix) || show_layer(ItemLayer::Suffix) {
                ui.menu_button("Affixes", |ui| {
                    for (layer, label) in
                        [(ItemLayer::Prefix, "Prefix"), (ItemLayer::Suffix, "Suffix")]
                    {
                        if ui
                            .add_enabled(show_layer(layer), egui::Button::new(label))
                            .clicked()
                        {
                            pick = Some(layer);
                            ui.close_menu();
                        }
                    }
                });
            }
        });
        let mut stats_rect = body;
        stats_rect.max.y = (footer.min_rect().top() - ui.spacing().item_spacing.y).max(body.top());
        let mut stats_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("equipment_stats")
                .max_rect(stats_rect),
        );
        stats_ui.set_clip_rect(stats_ui.clip_rect().intersect(stats_rect));
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(stats_rect.height())
            .auto_shrink([false, false]);
        if self.last_inspected_slot.replace(slot) != Some(slot) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(&mut stats_ui, |ui| {
            if let Some(item) = base {
                let mut layers = vec![item];
                layers.extend(EDIT_LAYERS[1..].iter().filter_map(|&layer| {
                    item_for_path(model, build_layer_path(&draft.build, slot, layer)?)
                }));
                draw_equipment_stats(ui, model, &layers);
            } else {
                ui.label("No item equipped.");
            }
        });
        ui.advance_cursor_after_rect(body);
        if let Some(layer) = pick {
            self.open_item_picker(draft, slot, layer);
        }
    }

    fn clear_error(&mut self) {
        self.error = None;
        self.technical_error = None;
    }

    fn draw_player_navigation(&mut self, ui: &mut egui::Ui) {
        let build = self.build.is_some();
        let ready = self.has_ready_character();
        let tabs = [
            (Page::Character, "Character", true),
            (
                Page::Changes,
                "Build & Gear",
                build || self.draft.is_some() || ready,
            ),
            (Page::Vault, "Stash", true),
            (
                Page::Workbench,
                "Lab & Calcs",
                build || self.workbench_save().is_some(),
            ),
            (
                Page::Search,
                "Optimize",
                build || ready || self.pending_improvement.is_some(),
            ),
            (Page::Compare, "Compare", self.result.is_some()),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for (page, label, enabled) in tabs {
                let selected = self.page == page;
                let response = ui.add_enabled(
                    enabled,
                    egui::Button::new(egui::RichText::new(label).strong().color(if selected {
                        workspace::ACCENT
                    } else {
                        workspace::TEXT
                    }))
                    .frame(false)
                    .min_size(egui::vec2(0., 36.)),
                );
                if selected || response.hovered() {
                    ui.painter().hline(
                        response.rect.shrink2(egui::vec2(6.0, 0.0)).x_range(),
                        response.rect.bottom() - 1.0,
                        egui::Stroke::new(
                            2.0,
                            if selected {
                                workspace::ACCENT
                            } else {
                                workspace::BORDER
                            },
                        ),
                    );
                }
                if response.clicked() {
                    self.open_workspace_page(page);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(search) = &self.pending_improvement {
                    let status = if search.operation.is_cancelled() {
                        "Canceling search…".into()
                    } else if search.operation.is_stopping() {
                        "Finishing best upgrades…".into()
                    } else {
                        if ui.small_button("Cancel").clicked() {
                            search.operation.cancel();
                            self.status = "Canceling search…".into();
                        }
                        if ui.small_button("Stop & Keep Best").clicked() {
                            search.operation.stop_and_keep_best();
                            self.status =
                                "Finishing search and collecting best upgrades found…".into();
                        }
                        let elapsed = search.started_at.elapsed().as_secs();
                        let time = format!("{}:{:02}", elapsed / 60, elapsed % 60);
                        self.progress.as_ref().map_or_else(
                            || format!("Searching · {time}"),
                            |progress| {
                                format!(
                                    "{} checked · {time}",
                                    grouped_number(progress.evals as f64, 0)
                                )
                            },
                        )
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(status).small().color(workspace::ACCENT),
                        )
                        .truncate(),
                    );
                    if ui.available_width() >= 20.0 {
                        ui.spinner();
                    }
                } else if self.background.is_some() || self.source_check.is_some() {
                    ui.small("Loading…");
                    ui.spinner();
                }
            });
        });
    }

    fn poll_build_hud(&mut self) {
        if let Some((key, receiver)) = &self.build_hud.pending {
            match receiver.try_recv() {
                Ok(stats) => {
                    if self.build_hud.key.as_ref() == Some(key) {
                        self.build_hud.stats = stats;
                    }
                    self.build_hud.pending = None;
                }
                Err(TryRecvError::Disconnected) => self.build_hud.pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn request_build_hud(&mut self, ctx: &egui::Context, key: &BuildHudKey) {
        if self.build_hud.key.as_ref() != Some(key)
            && self.build_hud.pending.is_none()
            && let Some(app) = &self.app
        {
            let encounter = if key.encounter.is_empty() {
                "sustained-boss".into()
            } else {
                key.encounter.clone()
            };
            let survival = self.survival_config(&encounter);
            let difficulty = survival.difficulty;
            let request = ProductImproveRequest {
                build: key.build.clone(),
                roll_mode: if key.build.rolls.is_empty() {
                    RollMode::Nominal
                } else {
                    RollMode::Imported
                },
                survival,
                selected_encounter: Some(encounter),
                source_metadata: self.source_metadata.clone(),
                ..Default::default()
            };
            let app = app.clone();
            let (sender, receiver) = mpsc::channel();
            self.build_hud.stats = None;
            self.build_hud.key = Some(key.clone());
            self.build_hud.pending = Some((key.clone(), receiver));
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let stats = app.inspect_build(&request).ok().map(|inspection| {
                    let sheet = &inspection.result.sheet;
                    let resists = difficulty.sheet_resistances(sheet);
                    let resist_rows = gd_model::charsheet::CONSTRAINT_RESISTS
                        .into_iter()
                        .chain([gd_model::damage::PHYS])
                        .map(|kind| {
                            let label = match gd_model::damage::type_name(kind) {
                                "Poison" => "Acid & Poison",
                                other => other,
                            };
                            (
                                label,
                                resists.displayed[kind as usize],
                                resists.caps[kind as usize],
                                resists.effective_uncapped[kind as usize]
                                    - resists.caps[kind as usize],
                            )
                        })
                        .collect::<Vec<_>>();
                    let worst =
                        gd_model::charsheet::CONSTRAINT_RESISTS
                            .into_iter()
                            .min_by(|a, b| {
                                resists.displayed[*a as usize]
                                    .total_cmp(&resists.displayed[*b as usize])
                            });
                    let (worst_value, worst_name, worst_deficit) = worst.map_or_else(
                        || ("—".into(), String::new(), false),
                        |kind| {
                            let val = resists.displayed[kind as usize];
                            (
                                format!("{}%", grouped_number(val as f64, 0)),
                                gd_model::damage::type_name(kind).to_string(),
                                val < resists.caps[kind as usize] - 0.5,
                            )
                        },
                    );
                    HudStats {
                        dps: grouped_number(inspection.metrics.practical_dps as f64, 0),
                        ehp: grouped_number(inspection.metrics.ehp_reference as f64, 0),
                        worst_max_hit: grouped_number(inspection.metrics.worst_max_hit as f64, 0),
                        life: grouped_number(sheet.life as f64, 0),
                        recovery_per_sec: format!(
                            "{}/s",
                            grouped_number(inspection.metrics.total_recovery_per_sec as f64, 0)
                        ),
                        oa_da: format!(
                            "{} / {}",
                            grouped_number(sheet.oa as f64, 0),
                            grouped_number(sheet.da as f64, 0)
                        ),
                        armor_absorb: format!(
                            "{} ({}%)",
                            grouped_number(sheet.armor as f64, 0),
                            grouped_number(sheet.absorption as f64, 0)
                        ),
                        energy_regen: format!("{}/s", grouped_number(sheet.energy_regen as f64, 1)),
                        resists: resist_rows,
                        worst_resist_value: worst_value,
                        worst_resist_name: worst_name,
                        worst_resist_deficit: worst_deficit,
                    }
                });
                let _ = sender.send(stats);
                ctx.request_repaint();
            });
        }
    }

    fn draw_build_hud(&mut self, ui: &mut egui::Ui) {
        let Some(build) = self.build.as_ref() else {
            return;
        };
        let Some(main_skill) = build.main_skill.as_deref() else {
            return;
        };
        let name = self
            .localized_effect_name(main_skill)
            .map(|name| strip_game_markup(&name))
            .unwrap_or_else(|| readable_identifier(main_skill));
        let key = BuildHudKey {
            build: build.clone(),
            difficulty: self.difficulty,
            aggregation: self.aggregation,
            encounter: self.encounter.clone(),
        };
        self.request_build_hud(ui.ctx(), &key);
        workspace::card_frame()
            .inner_margin(egui::Margin::symmetric(12.0, 7.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · lvl {} · {name}",
                            self.character_name, key.build.level
                        ))
                        .strong()
                        .color(workspace::TEXT),
                    );
                    let stats = self
                        .build_hud
                        .stats
                        .as_ref()
                        .filter(|_| self.build_hud.key.as_ref() == Some(&key));
                    if let Some(stats) = stats {
                        for (label, val, color) in [
                            ("DPS", stats.dps.as_str(), workspace::ACCENT),
                            ("EHP", stats.ehp.as_str(), palette::POSITIVE),
                            (
                                "Life",
                                stats.life.as_str(),
                                palette::damage_color("Vitality"),
                            ),
                            ("OA / DA", stats.oa_da.as_str(), workspace::TEXT),
                        ] {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(
                                    egui::RichText::new(label).small().color(workspace::MUTED),
                                );
                                ui.label(egui::RichText::new(val).strong().color(color));
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(
                                egui::RichText::new("Lowest Resist")
                                    .small()
                                    .color(workspace::MUTED),
                            );
                            ui.label(
                                egui::RichText::new(&stats.worst_resist_value)
                                    .strong()
                                    .color(if stats.worst_resist_deficit {
                                        palette::NEGATIVE
                                    } else {
                                        palette::POSITIVE
                                    }),
                            );
                            if !stats.worst_resist_name.is_empty() {
                                ui.label(
                                    egui::RichText::new(&stats.worst_resist_name)
                                        .strong()
                                        .color(palette::damage_color(&stats.worst_resist_name)),
                                );
                            }
                        });
                    } else if self.build_hud.pending.is_some() {
                        ui.spinner();
                        ui.small("Evaluating build…");
                    }
                });
            });
    }

    fn draw_build_hud_sidebar(&mut self, ui: &mut egui::Ui) {
        let Some(build) = self.build.as_ref() else {
            return;
        };
        let Some(main_skill) = build.main_skill.as_deref() else {
            return;
        };
        let skill_name = self
            .localized_effect_name(main_skill)
            .map(|name| strip_game_markup(&name))
            .unwrap_or_else(|| readable_identifier(main_skill));
        let key = BuildHudKey {
            build: build.clone(),
            difficulty: self.difficulty,
            aggregation: self.aggregation,
            encounter: self.encounter.clone(),
        };
        self.request_build_hud(ui.ctx(), &key);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.heading("Build Summary");
        ui.label(
            egui::RichText::new(&self.character_name)
                .size(16.0)
                .strong()
                .color(workspace::ACCENT),
        );
        ui.small(
            egui::RichText::new(format!("Level {} · {skill_name}", key.build.level))
                .color(workspace::MUTED),
        );
        ui.separator();
        let stats = self
            .build_hud
            .stats
            .as_ref()
            .filter(|_| self.build_hud.key.as_ref() == Some(&key));
        let Some(stats) = stats else {
            if self.build_hud.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.small("Evaluating build…");
                });
            } else {
                ui.small("Build stats unavailable.");
            }
            return;
        };
        egui::Grid::new("sidebar_hud_metrics")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .min_row_height(18.0)
            .show(ui, |ui| {
                for (label, value, color) in [
                    ("Practical DPS", stats.dps.as_str(), workspace::ACCENT),
                    ("Effective Hit Pool", stats.ehp.as_str(), palette::POSITIVE),
                    (
                        "Lowest Max Hit",
                        stats.worst_max_hit.as_str(),
                        workspace::TEXT,
                    ),
                    (
                        "Life",
                        stats.life.as_str(),
                        palette::damage_color("Vitality"),
                    ),
                    (
                        "Recovery / s",
                        stats.recovery_per_sec.as_str(),
                        palette::POSITIVE,
                    ),
                    ("OA / DA", stats.oa_da.as_str(), workspace::TEXT),
                    ("Armor", stats.armor_absorb.as_str(), workspace::TEXT),
                    (
                        "Energy Regen",
                        stats.energy_regen.as_str(),
                        palette::damage_color("Cold"),
                    ),
                ] {
                    ui.small(egui::RichText::new(label).color(workspace::MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(value).strong().color(color));
                    });
                    ui.end_row();
                }
            });
        ui.separator();
        ui.small(
            egui::RichText::new(format!(
                "Resistances · {}",
                DIFFICULTIES[self.difficulty.min(3)]
            ))
            .strong()
            .color(workspace::MUTED),
        );
        egui::Grid::new("sidebar_hud_resists")
            .num_columns(2)
            .min_row_height(18.0)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for &(label, value, cap, overcap) in &stats.resists {
                    ui.small(egui::RichText::new(label).color(palette::damage_color(
                        if label == "Acid & Poison" {
                            "Poison & Acid"
                        } else {
                            label
                        },
                    )));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if overcap >= 0.5 {
                            ui.small(
                                egui::RichText::new(format!(
                                    "+{}",
                                    grouped_number(overcap as f64, 0)
                                ))
                                .color(workspace::MUTED),
                            )
                            .on_hover_text("Resistance above the current cap");
                        }
                        let color = if label == "Physical" {
                            workspace::TEXT
                        } else if value + 0.5 < cap {
                            palette::NEGATIVE
                        } else {
                            palette::POSITIVE
                        };
                        ui.label(
                            egui::RichText::new(format!("{}%", grouped_number(value as f64, 0)))
                                .strong()
                                .color(color),
                        );
                    });
                    ui.end_row();
                }
            });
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
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            draft.picker = None;
            return;
        }
        let view =
            self.item_picker
                .ensure(model, &draft.build, slot, layer, &self.relic_bonus_indices);
        let mut close = false;
        let mut selected = None;
        let screen = ctx.screen_rect();
        let size = (screen.size() - egui::vec2(36.0, 36.0)).min(egui::vec2(900.0, 600.0));
        egui::Area::new(egui::Id::new("item_picker_overlay"))
            .fixed_pos(screen.min)
            .default_size(screen.size())
            .constrain(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.painter()
                    .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(155));
                let modal = egui::Rect::from_center_size(screen.center(), size);
                ui.painter().rect(
                    modal,
                    10.0,
                    workspace::SURFACE,
                    egui::Stroke::new(1.0, workspace::BORDER),
                );
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt((slot, layer.label()))
                        .max_rect(modal.shrink(16.0)),
                );
                ui.horizontal(|ui| {
                    let title = if layer == ItemLayer::Base {
                        format!("Choose {} Item", pretty_slot(slot.name()))
                    } else {
                        format!("Choose {} · {}", layer.label(), pretty_slot(slot.name()))
                    };
                    ui.heading(title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("×").on_hover_text("Close picker (Esc)").clicked();
                    });
                });
                ui.separator();

                let footer = egui::Rect::from_min_max(
                    egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 34.0),
                    ui.max_rect().right_bottom(),
                );
                let mut body = ui.available_rect_before_wrap();
                body.max.y = footer.top() - 12.0;
                let gap = 20.0;
                let middle = body.center().x;
                let left = egui::Rect::from_min_max(
                    body.min,
                    egui::pos2(middle - gap / 2.0, body.bottom()),
                );
                let right =
                    egui::Rect::from_min_max(egui::pos2(middle + gap / 2.0, body.top()), body.max);
                ui.painter().vline(
                    middle,
                    body.y_range(),
                    egui::Stroke::new(1.0, workspace::BORDER),
                );

                let catalog = self.item_picker.catalog();
                let mut preview = None;
                if let Some(catalog) = &catalog {
                    let mut list_ui =
                        ui.new_child(egui::UiBuilder::new().id_salt("choices").max_rect(left));
                    list_ui.set_clip_rect(left);
                    list_ui.add(
                        egui::TextEdit::singleline(&mut draft.item_filter)
                            .hint_text("Search by name, level, or stat…")
                            .desired_width(left.width()),
                    );
                    self.draw_item_picker_filters(&mut list_ui, layer, &catalog.types);
                    let indices = self
                        .item_picker
                        .filtered(&draft.item_filter, &self.picker_filters);
                    list_ui.small(format!(
                        "{} matches",
                        grouped_number(indices.len() as f64, 0)
                    ));
                    if draft
                        .preview_item
                        .as_ref()
                        .and_then(|path| catalog.by_path.get(path))
                        .is_none_or(|index| indices.binary_search(index).is_err())
                    {
                        draft.preview_item = indices
                            .first()
                            .map(|&index| catalog.choices[index].path.clone());
                    }
                    let mut scroll = egui::ScrollArea::vertical()
                        .max_height(list_ui.available_height())
                        .auto_shrink([false, false]);
                    if self.item_picker.take_scroll_reset() {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    list_ui.spacing_mut().item_spacing.y = 3.0;
                    scroll.show_rows(&mut list_ui, 34.0, indices.len(), |ui, rows| {
                        for row in rows {
                            let choice = &catalog.choices[indices[row]];
                            let Some(item) = item_picker_item(model, choice.locator) else {
                                continue;
                            };
                            let active =
                                draft.preview_item.as_deref() == Some(choice.path.as_str());
                            let ownership =
                                self.picker_ownership(&draft.build, slot, layer, &choice.path);
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 34.0),
                                egui::Sense::hover(),
                            );
                            let mut content = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt(&choice.path)
                                    .max_rect(rect.shrink2(egui::vec2(4., 1.)))
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            let response =
                                ui.interact(rect, content.id().with("row"), egui::Sense::click());
                            if active || response.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    4.0,
                                    if active {
                                        workspace::SELECTED
                                    } else {
                                        workspace::BORDER
                                    },
                                );
                            }
                            if active || response.has_focus() {
                                ui.painter().rect_stroke(
                                    rect,
                                    4.0,
                                    egui::Stroke::new(1.0, workspace::ACCENT),
                                );
                            }
                            self.draw_item_icon(&mut content, model, item, 30.0);
                            content.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if let Some(badge) = &ownership {
                                        ui.small(
                                            egui::RichText::new(badge).color(workspace::MUTED),
                                        );
                                    }
                                    ui.small(
                                        egui::RichText::new(format!(
                                            "Lvl {}",
                                            choice.required_level
                                        ))
                                        .color(workspace::MUTED),
                                    );
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&choice.label)
                                                        .color(choice.rarity.color()),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                },
                            );
                            let label = format!("{} · Lvl {}", choice.label, choice.required_level);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Button,
                                    true,
                                    active,
                                    &label,
                                )
                            });
                            if response.clicked() {
                                draft.preview_item = Some(choice.path.clone());
                            }
                            response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(label);
                        }
                    });

                    preview = draft
                        .preview_item
                        .as_ref()
                        .and_then(|path| catalog.by_path.get(path))
                        .map(|&index| &catalog.choices[index])
                        .and_then(|choice| {
                            item_picker_item(model, choice.locator).map(|item| (choice, item))
                        });
                    let mut detail =
                        ui.new_child(egui::UiBuilder::new().id_salt("details").max_rect(right));
                    detail.set_clip_rect(right);
                    if let Some((choice, item)) = preview {
                        egui::ScrollArea::vertical()
                            .id_salt(&choice.path)
                            .max_height(right.height())
                            .auto_shrink([false, false])
                            .show(&mut detail, |ui| {
                                ui.horizontal_top(|ui| {
                                    self.draw_item_icon(ui, model, item, 46.0);
                                    ui.vertical(|ui| {
                                        let name = match layer {
                                            ItemLayer::Ascended => "Ascended Bonus",
                                            ItemLayer::RelicBonus => "Completion Bonus",
                                            _ => &choice.label,
                                        };
                                        self.draw_item_heading(ui, item, name, layer);
                                    });
                                });
                                ui.separator();
                                draw_equipment_stats(ui, model, &[item]);
                            });
                    } else {
                        detail.label("No matching item to preview.");
                    }
                } else if matches!(view, ItemPickerView::Failed) {
                    ui.label("Compatible items could not be loaded.");
                    if ui.button("Try again").clicked() {
                        self.item_picker.retry();
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if matches!(view, ItemPickerView::WaitingForPreviousScan) {
                            "Refreshing compatible items…"
                        } else {
                            "Finding compatible items…"
                        });
                    });
                }

                ui.painter().hline(
                    footer.x_range(),
                    footer.top() - 6.0,
                    egui::Stroke::new(1.0, workspace::BORDER),
                );
                let mut footer_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("actions")
                        .max_rect(footer)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if footer_ui
                    .add_enabled(
                        build_layer_path(&draft.build, slot, layer).is_some(),
                        egui::Button::new("Unequip"),
                    )
                    .clicked()
                {
                    selected = Some(None);
                }
                footer_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let equip = ui.add_enabled(
                        preview.is_some_and(|(_, item)| {
                            item_available_at_build_level(item, &draft.build)
                        }),
                        workspace::primary_button("Equip").min_size(egui::vec2(92.0, 32.0)),
                    );
                    if let Some((choice, item)) = preview {
                        if equip.clicked() {
                            selected = Some(Some(item.path.clone()));
                        }
                        equip.on_disabled_hover_text(format!(
                            "Requires character level {}.",
                            choice.required_level
                        ));
                    }
                });
            });
        if let Some(value) = selected {
            set_build_layer(&mut draft.build, slot, layer, value.as_deref());
            close = true;
        }
        if close {
            draft.picker = None;
        }
    }

    fn draw_item_picker_filters(&mut self, ui: &mut egui::Ui, layer: ItemLayer, types: &[String]) {
        if layer == ItemLayer::Base {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("picker_rarity")
                    .selected_text(
                        self.picker_filters
                            .rarity
                            .map_or("Any rarity", |rarity| rarity.label()),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.picker_filters.rarity, None, "Any rarity");
                        for rarity in [
                            palette::Rarity::Common,
                            palette::Rarity::Magical,
                            palette::Rarity::Rare,
                            palette::Rarity::MonsterInfrequent,
                            palette::Rarity::Epic,
                            palette::Rarity::Legendary,
                            palette::Rarity::Set,
                        ] {
                            ui.selectable_value(
                                &mut self.picker_filters.rarity,
                                Some(rarity),
                                egui::RichText::new(rarity.label()).color(rarity.color()),
                            );
                        }
                    });
                egui::ComboBox::from_id_salt("picker_type")
                    .selected_text(
                        self.picker_filters
                            .item_type
                            .as_deref()
                            .unwrap_or("Any type"),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.picker_filters.item_type, None, "Any type");
                        for item_type in types {
                            ui.selectable_value(
                                &mut self.picker_filters.item_type,
                                Some(item_type.clone()),
                                item_type,
                            );
                        }
                    });
            });
        }
    }

    fn picker_ownership(
        &self,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
        path: &str,
    ) -> Option<String> {
        if build_layer_path(build, slot, layer) == Some(path) {
            return Some("Equipped".into());
        }
        if layer != ItemLayer::Base {
            return None;
        }
        if build.gear.items.values().any(|equipped| equipped == path) {
            return Some("Equipped".into());
        }
        if matches!(&self.owned_catalog_status, OwnedCatalogStatus::Ready(key, _)
            if *key == self.current_owned_catalog_key())
        {
            let count = self
                .owned_item_catalog
                .iter()
                .find(|item| item.path == path)
                .and_then(|item| item.owned_count);
            return Some(count.map_or_else(|| "Unowned".into(), |count| format!("Owned ×{count}")));
        }
        None
    }

    fn base_picker_needs_inventory(&self) -> bool {
        self.page == Page::Changes
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| matches!(draft.picker, Some((_, ItemLayer::Base))))
            && [
                &self.save_path,
                &self.transfer_path,
                &self.gdia_path,
                &self.envelope_path,
            ]
            .iter()
            .any(|path| !path.trim().is_empty())
    }

    fn poll_item_picker_candidates(&mut self) {
        let model = self.app.as_deref().map(Application::model_handle);
        let context = self.draft.as_ref().and_then(|draft| {
            let (slot, layer) = draft.picker?;
            Some((model.as_ref()?, &draft.build, slot, layer))
        });
        self.item_picker.poll(context);
    }

    fn draw_item_heading(&self, ui: &mut egui::Ui, item: &Item, name: &str, layer: ItemLayer) {
        let rarity = palette::Rarity::for_item(item);
        let (color, kind) = match layer {
            ItemLayer::Ascended | ItemLayer::RelicBonus => (workspace::ACCENT, String::new()),
            _ => (
                rarity.color(),
                format!("{} · {}", rarity.label(), item_type_label(item)),
            ),
        };
        ui.label(egui::RichText::new(name).strong().color(color));
        if !kind.is_empty() {
            ui.small(egui::RichText::new(kind).color(workspace::MUTED));
        }
        let requirements = item
            .reqs
            .into_iter()
            .zip(["Lvl", "Physique", "Cunning", "Spirit"])
            .filter(|&(value, _)| value > 0)
            .map(|(value, label)| format!("{label} {value}"))
            .collect::<Vec<_>>();
        if !requirements.is_empty() {
            ui.small(format!("Requires {}", requirements.join(" · ")));
        }
    }

    fn item_icon_texture(
        &mut self,
        ctx: &egui::Context,
        model: &gd_app::LoadedModel,
        item: &Item,
    ) -> Option<&egui::TextureHandle> {
        let record = model.store.get(&item.path)?;
        let bitmap = icons::item_bitmaps(record).find(|bitmap| {
            cached_icon_texture_id(
                &mut self.icons,
                ctx,
                &self.item_archives,
                bitmap,
                "item-icon",
                load_item_icon,
            )
            .is_some()
        })?;
        self.icons.get(bitmap)?.texture.as_ref()
    }

    fn draw_item_icon(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        item: &Item,
        size: f32,
    ) {
        let texture = self.item_icon_texture(ui.ctx(), model, item);
        icons::draw_item_tile(
            ui,
            texture,
            egui::vec2(size, size),
            palette::Rarity::for_item(item),
        )
        .on_hover_text(palette::slot_label(item.slot));
    }

    fn draw_difficulty_choice(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_id_salt("difficulty")
            .selected_text(DIFFICULTIES[self.difficulty.min(3)])
            .show_ui(ui, |ui| {
                for (index, label) in DIFFICULTIES.into_iter().enumerate() {
                    ui.selectable_value(&mut self.difficulty, index, label);
                }
            });
    }

    fn draw_encounter(&mut self, ui: &mut egui::Ui) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Search Setup");
            ui.horizontal(|ui| {
                ui.label("Difficulty");
                self.draw_difficulty_choice(ui);
            });
            ui.small("Resistance caps and defense calculations follow your chosen difficulty.");
            ui.add_space(8.0);
            ui.strong("Search Effort");
            ui.small(
                "Longer searches explore more combinations. Unlimited runs all CPU cores continuously until you click Stop & Keep Best.",
            );
            let effort_presets = [
                [("Quick (15s)", "15", false), ("Standard (60s)", "60", false)],
                [("Deep (3 min)", "180", false), ("Unlimited", "0", true)],
            ];
            let btn_width = ((ui.available_width() - 8.0) / 2.0).clamp(118.0, 210.0);
            for row in effort_presets {
                ui.horizontal(|ui| {
                    for (label, seconds, unlimited) in row {
                        let active = if unlimited {
                            self.unlimited
                        } else {
                            !self.unlimited && self.timeout == seconds
                        };
                        let btn = egui::Button::new(egui::RichText::new(label).strong().color(
                            if active {
                                workspace::ACCENT
                            } else {
                                workspace::TEXT
                            },
                        ))
                        .fill(if active {
                            workspace::SELECTED
                        } else {
                            workspace::SURFACE
                        })
                        .stroke(egui::Stroke::new(
                            1.0,
                            if active {
                                workspace::ACCENT
                            } else {
                                workspace::BORDER
                            },
                        ))
                        .min_size(egui::vec2(btn_width, 32.0));
                        if ui.add(btn).clicked() {
                            self.budget.clear();
                            self.timeout = seconds.into();
                            self.unlimited = unlimited;
                        }
                    }
                });
            }
            ui.add_space(6.0);
            self.draw_item_source_choice(ui);
            if self.owned_sources {
                ui.small(format!(
                    "Searching your bags and {}.",
                    self.vault.summary_badge()
                ));
            }
        });
    }

    fn draw_scope(&mut self, ui: &mut egui::Ui) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Search Rules");
            ui.strong("Allowed changes");
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                for (label, parts) in [
                    ("Equipment", &[0][..]),
                    ("Affixes", &[1, 2][..]),
                    ("Ascended bonuses", &[3][..]),
                    ("Components", &[4][..]),
                    ("Augments", &[5][..]),
                    ("Relic bonus", &[6][..]),
                ] {
                    let cells = self
                        .scope
                        .cells
                        .iter()
                        .zip(SLOTS)
                        .filter(|(_, slot)| parts != [6] || **slot == Slot::Relic)
                        .flat_map(|(row, _)| parts.iter().map(|&index| row[index]));
                    let any = cells.clone().any(|enabled| enabled);
                    let mut all = cells.clone().all(|enabled| enabled);
                    let mixed = any && !all;
                    if ui
                        .add(egui::Checkbox::new(&mut all, label).indeterminate(mixed))
                        .changed()
                    {
                        for (row, slot) in self.scope.cells.iter_mut().zip(SLOTS) {
                            if parts == [6] && *slot != Slot::Relic {
                                continue;
                            }
                            for &index in parts {
                                row[index] = all;
                            }
                        }
                        changed = true;
                    }
                }
                for (enabled, label) in
                    self.scope
                        .non_slot
                        .iter_mut()
                        .zip(["Skills", "Devotions", "Attributes"])
                {
                    changed |= ui.checkbox(enabled, label).changed();
                }
            });
            if changed {
                self.sync_selector_from_scope();
            }
            ui.menu_button("Presets", |ui| {
                for (preset, label) in [
                    (ScopePreset::Everything, "Everything"),
                    (ScopePreset::GearAddons, "Gear + add-ons"),
                    (ScopePreset::Addons, "Add-ons only"),
                    (ScopePreset::Clear, "Clear allowed changes"),
                ] {
                    if ui.button(label).clicked() {
                        self.apply_preset(preset);
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            egui::CollapsingHeader::new(format!("Slot Locks ({})", self.locked_slots.len()))
                .id_salt("search_slot_locks")
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for slot in SLOTS {
                            let mut locked =
                                self.locked_slots.iter().any(|name| name == slot.name());
                            if ui.checkbox(&mut locked, pretty_slot(slot.name())).changed() {
                                if locked {
                                    self.locked_slots.push(slot.name().into());
                                } else {
                                    self.locked_slots.retain(|name| name != slot.name());
                                }
                            }
                        }
                    });
                });
            egui::CollapsingHeader::new(format!("Item Locks ({})", self.item_locks.len()))
                .id_salt("search_item_locks")
                .show(ui, |ui| self.draw_item_locks(ui));
            if let Err(error) = self.item_lock_specs() {
                ui.colored_label(
                    palette::NEGATIVE,
                    format!("Required items need attention: {error}"),
                );
            }
            if self.scope.canonical().is_none() {
                ui.colored_label(palette::WARNING, "Select at least one allowed change.");
            }
        });
    }

    fn draw_advanced_search(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Advanced allowed-change selectors").show(ui, |ui| {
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
        egui::CollapsingHeader::new("Custom time limit").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Max search duration (seconds, 0 = unlimited)");
                if ui
                    .add(egui::TextEdit::singleline(&mut self.timeout).desired_width(80.0))
                    .changed()
                {
                    self.unlimited = self.timeout.trim() == "0";
                }
            });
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

    fn draw_search_action_bar(&mut self, ui: &mut egui::Ui) {
        let source = if self.owned_sources {
            "Owned items"
        } else {
            "Any item"
        };
        let effort = if self.unlimited || self.timeout.trim() == "0" {
            "Unlimited".into()
        } else {
            format!("{} s", self.timeout.trim())
        };
        let changes = self.scope.allowed_changes(&self.locked_slots);
        let lock_count = self.locked_slots.len() + self.item_locks.len();
        let summary = format!(
            "{} · {source} · {effort} · {lock_count} locks · {changes}",
            DIFFICULTIES[self.difficulty.min(3)],
        );
        let reason = self
            .search_disabled_reason()
            .or_else(|| self.owned_catalog_error());
        let enabled = self.pending_improvement.is_none()
            && self.source_check.is_none()
            && reason.is_none()
            && self.can_start_search();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let action = ui.add_enabled(enabled, workspace::primary_button("Find Upgrades"));
            if action.clicked() {
                if self.owned_sources {
                    self.check_owned_catalog_then_start();
                } else {
                    self.start();
                }
            }
            if let Some(reason) = reason {
                action.on_disabled_hover_text(reason);
            }
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&summary)
                        .small()
                        .color(workspace::MUTED),
                )
                .truncate(),
            )
            .on_hover_text(&summary);
        });
    }

    fn draw_search(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("Optimize");
            if ui.button("Change character").clicked() {
                self.navigate_to(Page::Character);
            }
            if ui.button("Edit build & gear").clicked() {
                self.navigate_to(Page::Changes);
            }
        });
        if self.pending_improvement.is_none()
            && let Some(reason) = self.search_disabled_reason()
        {
            ui.colored_label(workspace::ACCENT, reason);
        }
        let setup = |this: &mut Self, ui: &mut egui::Ui| {
            this.draw_encounter(ui);
            this.draw_advanced_search(ui);
        };
        if ui.available_width() >= 710.0 {
            ui.columns(2, |columns| {
                setup(self, &mut columns[0]);
                self.draw_scope(&mut columns[1]);
            });
        } else {
            setup(self, ui);
            self.draw_scope(ui);
        }
        if let Some(search) = &self.pending_improvement
            && !search.unlimited
        {
            ui.add(egui::ProgressBar::new(search.progress_high_water).show_percentage());
        }
        if let Some(error) = self.owned_catalog_error() {
            ui.colored_label(palette::WARNING, error);
        }
        if self.error.is_some() {
            self.draw_error(ui);
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }

    fn select_identity(&mut self, identity: u64) {
        if let Some(result) = &self.result {
            self.selected = result
                .alternatives()
                .iter()
                .position(|candidate| candidate.identity_hash == identity);
        }
    }

    fn draw_plot_and_choices(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        ui.small("Click any point to inspect that upgrade option.");
        let baseline_point = [
            result.baseline.metrics.practical_dps as f64,
            result.baseline.metrics.ehp_reference as f64,
        ];
        let alternative_points = result
            .alternatives()
            .iter()
            .enumerate()
            .filter(|(index, _)| self.selected != Some(*index))
            .map(|(_, candidate)| {
                [
                    candidate.inspection.metrics.practical_dps as f64,
                    candidate.inspection.metrics.ehp_reference as f64,
                ]
            })
            .collect::<Vec<_>>();
        let selected_point = self
            .selected
            .and_then(|index| result.alternatives().get(index))
            .map(|candidate| {
                [
                    candidate.inspection.metrics.practical_dps as f64,
                    candidate.inspection.metrics.ehp_reference as f64,
                ]
            });
        let plot_response = Plot::new("damage_ehp")
            .legend(Legend::default())
            .x_axis_label("Practical DPS")
            .y_axis_label("Effective Hit Pool (EHP)")
            .height(320.0)
            .show(ui, |plot_ui| {
                plot_ui.points(
                    Points::new(vec![baseline_point])
                        .name("Current Build")
                        .color(egui::Color32::WHITE)
                        .radius(7.0),
                );
                if !alternative_points.is_empty() {
                    plot_ui.points(
                        Points::new(alternative_points)
                            .name("Upgrades")
                            .color(egui::Color32::from_rgb(80, 180, 255))
                            .radius(5.0),
                    );
                }
                if let Some(point) = selected_point {
                    plot_ui.points(
                        Points::new(vec![point])
                            .name("Selected")
                            .color(workspace::ACCENT)
                            .radius(8.0),
                    );
                }
                plot_ui.pointer_coordinate()
            });
        if plot_response.response.clicked()
            && let Some(pointer) = plot_response.inner
            && let Some(index) = nearest_alternative(result.alternatives(), pointer.x, pointer.y)
        {
            self.selected = Some(index);
        }
    }

    fn draw_results(&mut self, ui: &mut egui::Ui, wide: bool) {
        ui.heading("Compare Upgrades");
        let Some(result) = &self.result else {
            ui.label("Run a search to find upgrades for your build.");
            if ui.button("Open Optimize").clicked() {
                self.navigate_to(Page::Search);
            }
            return;
        };
        ui.small(format!(
            "{} difficulty · {} upgrade{} found",
            palette::difficulty_label(result.product_assumptions.difficulty),
            result.alternatives().len(),
            if result.alternatives().len() == 1 {
                ""
            } else {
                "s"
            }
        ));
        let configuration_matches = self.result_configuration_matches();
        let can_use_upgrade = configuration_matches && self.source_check.is_none();
        if self.result_stale || !configuration_matches && result.completed().is_some() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Run a new search to refresh these upgrades.",
            );
        } else if self.source_check.is_some() {
            ui.small("Checking your character and item sources…");
        }
        self.draw_upgrade_options(ui);
        ui.add_space(8.0);
        if self.draw_inspection(ui, wide, can_use_upgrade) {
            return;
        }
        if self
            .result
            .as_ref()
            .is_some_and(|result| !result.alternatives().is_empty())
        {
            ui.add_space(8.0);
            egui::CollapsingHeader::new("Tradeoff chart").show(ui, |ui| {
                self.draw_plot_and_choices(ui);
                if ui
                    .add_enabled(can_use_upgrade, egui::Button::new("Export all upgrades…"))
                    .clicked()
                {
                    self.request_freshness_check(FreshnessAction::Save(SaveAction::CompleteFront));
                }
            });
        }
        if self.error.is_some() {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "The upgrade could not be exported. Check your sources and try again.",
            );
        }
    }

    fn apply_selected_upgrade(&mut self, identity: u64) {
        if self.pending_improvement.is_some() || !self.result_matches_current_inputs() {
            return;
        }
        let Some((result, alternative)) = self.result.as_ref().and_then(|result| {
            Some((
                result,
                result
                    .alternatives()
                    .iter()
                    .find(|candidate| candidate.identity_hash == identity)?,
            ))
        }) else {
            return;
        };
        let build = alternative.inspection.build.clone();
        let owned = result.product_assumptions.roll_mode == RollMode::Imported;
        self.main_skill = build.main_skill.clone().unwrap_or_default();
        self.selected_main_skill = build.main_skill.clone();
        self.draft = Some(BuildDraft::from_build(build.clone()));
        self.build = Some(build);
        self.manual_build = true;
        self.owned_sources = owned;
        self.imported_rolls = owned;
        // The original save remains a source of items for subsequent searches.
        if self.import_identity.is_some() {
            self.import_identity = Some(self.current_import_identity());
        }
        self.clear_result_context();
        self.clear_error();
        self.state = RunState::Ready;
        self.status = "Upgrade applied to your build.".into();
        self.navigate_to(Page::Workbench);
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
        let Some(file) = result.file() else {
            self.set_error("Canceled searches cannot be exported.".into());
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("gdmm-upgrades.json")
            .save_file()
        else {
            return;
        };
        match serde_json::to_string_pretty(file)
            .and_then(|json| std::fs::write(&path, json).map_err(serde_json::Error::io))
        {
            Ok(()) => self.status = format!("Exported upgrades to {}", path.display()),
            Err(error) => self.set_error_with_details(
                "Upgrades could not be exported. Choose a writable destination and try again.",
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
        let Some(alternative) = result.alternatives().get(index) else {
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
    let snapshot = load_owned_inventory(model, key)?;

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

fn load_owned_inventory(
    model: &gd_app::LoadedModel,
    key: &OwnedCatalogKey,
) -> Result<gd_model::inventory::InventorySnapshot> {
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
    if let Ok(vault_path) = gd_stash::default_vault_path()
        && vault_path.is_file()
        && let Ok(vault) = gd_stash::Vault::open(&vault_path)
        && let Ok(vault_snap) = vault.to_inventory_snapshot(&model.items, None, None)
        && !vault_snap.items.is_empty()
    {
        snapshot
            .try_extend(&vault_snap)
            .map_err(anyhow::Error::msg)?;
    }
    if snapshot.items.is_empty() {
        bail!("selected inventory sources contain no owned items");
    }

    Ok(snapshot)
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
    if let Ok(vault_path) = gd_stash::default_vault_path()
        && vault_path.is_file()
        && let Ok(vault) = gd_stash::Vault::open(&vault_path)
        && let Ok(summary) = vault.summary()
    {
        files.insert(
            "vault".to_string(),
            format!(
                "{}:{}:{}",
                vault.vault_id(),
                summary.total_items,
                summary.available
            ),
        );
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
        let operation_was_running = self.pending_improvement.is_some();
        let error_revision_before_update = self.error_revision;
        self.poll_background();
        self.poll_workspace_intake();
        self.poll_operation();
        self.poll_source_check();
        self.poll_owned_catalog();
        self.poll_owned_catalog_check();
        self.poll_item_picker_candidates();
        self.poll_vault(ctx);
        self.poll_build_hud();
        self.refresh_import_staleness();
        self.refresh_workbench(ctx);
        self.allow_navigation_dismissal = self.error_revision == error_revision_before_update;
        let picker_open = self.page == Page::Changes
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.picker.is_some());
        egui::TopBottomPanel::top("navigation")
            .exact_height(44.0)
            .show(ctx, |ui| {
                if picker_open {
                    ui.disable();
                }
                let width = ui.available_width().min(1220.0);
                let margin = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.add_space(3.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        self.draw_player_navigation(ui);
                    });
                });
                ui.add_space(3.0);
            });
        let show_sidebar = self.build.is_some()
            && self.page != Page::Character
            && ctx.screen_rect().width() >= 1140.0;
        if show_sidebar {
            egui::SidePanel::right("build_summary_hud")
                .resizable(false)
                .exact_width(228.0)
                .frame(
                    egui::Frame::none()
                        .fill(workspace::SURFACE)
                        .stroke(egui::Stroke::new(1.0, workspace::BORDER))
                        .inner_margin(egui::Margin::same(12.0)),
                )
                .show(ctx, |ui| {
                    if picker_open {
                        ui.disable();
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("hud_sidebar_scroll")
                        .show(ui, |ui| {
                            self.draw_build_hud_sidebar(ui);
                        });
                });
        }
        if self.page == Page::Search {
            egui::TopBottomPanel::bottom("optimize_action_bar").show(ctx, |ui| {
                self.draw_search_action_bar(ui);
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            if picker_open {
                ui.disable();
            }
            let width = (ui.available_width() - 32.0).min(1220.0).max(300.0);
            let margin = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    let wide = width >= 860.0;
                    if !show_sidebar
                        && (matches!(self.page, Page::Changes | Page::Vault | Page::Search)
                            || self.page == Page::Character && self.pending_improvement.is_some())
                    {
                        self.draw_build_hud(ui);
                    }
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt(("page_scroll", self.page))
                        .auto_shrink([false, false]);
                    if self.last_scrolled_page.replace(self.page) != Some(self.page) {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll.show(ui, |ui| {
                        ui.add_space(8.0);
                        match self.page {
                            Page::Character => self.draw_configuration(ui, frame),
                            Page::Changes => self.draw_build_editor(ui),
                            Page::Search => self.draw_search(ui),
                            Page::Compare => self.draw_results(ui, wide),
                            Page::Workbench => self.draw_workbench(ui),
                            Page::Vault => self.draw_vault(ui, wide),
                        }
                        ui.add_space(24.0);
                    });
                });
            });
        });
        if self.page == Page::Changes
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.picker.is_some())
            && let Some(model) = self.app.as_deref().map(Application::model_handle)
            && let Some(mut draft) = self.draft.take()
        {
            self.draw_item_picker(ctx, &mut draft, &model);
            self.draft = Some(draft);
        }
        self.sync_owned_catalog();
        self.refresh_workbench(ctx);
        if self.page == Page::Compare
            && (page_before_update != Page::Compare
                || (operation_was_running
                    && self.pending_improvement.is_none()
                    && self.result.is_some()))
        {
            self.request_freshness_check(FreshnessAction::ResultsPage);
        } else if page_before_update != self.page && self.page == Page::Search {
            self.request_freshness_check(FreshnessAction::SearchPage);
        }
        if let Some(save) = self.verified_save.take() {
            match save {
                SaveAction::SelectedBuild => self.save_selected_build(),
                SaveAction::CompleteFront => self.save_front(),
                SaveAction::ApplyUpgrade(identity) => self.apply_selected_upgrade(identity),
            }
        }
        if self.pending_improvement.is_some()
            || self.background.is_some()
            || self.source_check.is_some()
            || self.owned_catalog_task.is_some()
            || self.owned_catalog_check_task.is_some()
            || self.item_picker.is_loading()
            || self.workbench.is_busy()
            || self.vault.is_busy()
            || self.build_hud.pending.is_some()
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
    let imported = gd_app::import_save_spec(model, &data, save_path, None).map_err(|error| {
        if let Some(issue) = save_mastery_issue(&error, &data, save_path) {
            error.context(issue)
        } else {
            error
        }
    })?;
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
        transfer_path: matching_transfer_stash(save_path, imported.character.hardcore),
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

fn matching_transfer_stash(save_path: &Path, hardcore: bool) -> Option<PathBuf> {
    let save_path = save_path.canonicalize().ok()?;
    let character_scope = save_path.ancestors().nth(2)?;
    let stash_root = character_scope.parent()?;
    // Custom characters under save/user share that directory across mods.
    // Only a path with an explicit mod directory identifies its stash.
    let scope_name = character_scope.file_name()?.to_str()?;
    let in_mod = stash_root
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "mods");
    if scope_name != "main" && !(scope_name == "user" && in_mod) {
        return None;
    }
    let extensions = if hardcore {
        ["gsh", "dsh", "csh"]
    } else {
        ["gst", "dst", "cst"]
    };
    let discovered = gd_stash::discover_crossover_transfer_stashes().unwrap_or_default();
    let local = extensions
        .iter()
        .map(|ext| stash_root.join(format!("transfer.{ext}")));
    discovered
        .into_iter()
        .chain(local)
        .filter(|path| {
            path.parent() == Some(stash_root)
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| extensions.contains(&ext))
        })
        .filter_map(|path| {
            let time = path.metadata().ok()?.modified().ok()?;
            Some((time, path))
        })
        .max()
        .map(|(_, path)| path)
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
                source: MainSkillSource::Mastery,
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
            source: MainSkillSource::ItemGrant,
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
            mastery: "Weapon attacks".into(),
            source: MainSkillSource::WeaponAttack,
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

fn default_character_difficulty(level: u32) -> usize {
    match level {
        ..=50 => 3,
        51..=75 => 2,
        _ => 0,
    }
}

fn best_main_skill(choices: &[MainSkillChoice]) -> Option<&MainSkillChoice> {
    let score = |choice: &MainSkillChoice| {
        let priority = match choice.source {
            MainSkillSource::Mastery if choice.hard_rank > 0 => 3,
            MainSkillSource::ItemGrant => 2,
            MainSkillSource::WeaponAttack => 1,
            MainSkillSource::Mastery => 0,
        };
        (priority, choice.effective_rank, choice.hard_rank)
    };
    choices
        .iter()
        .filter(|choice| choice.unavailable_reason.is_none())
        .max_by(|a, b| score(a).cmp(&score(b)).then_with(|| b.path.cmp(&a.path)))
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
    icons::decode_tex(&bytes)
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

fn inventory_source_identity(
    model: &gd_app::LoadedModel,
    sources: &gd_app::OwnedSources,
    source_metadata: Option<&serde_json::Value>,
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
    if let Ok(vault_path) = gd_stash::default_vault_path()
        && vault_path.is_file()
        && let Ok(resolved) = gd_app::resolve_owned_sources_with_vault(
            model,
            sources,
            Some(&vault_path),
            source_metadata,
        )
    {
        for (k, v) in resolved.snapshot.source_fingerprints {
            merged.source_fingerprints.entry(k).or_insert(v);
        }
    }
    Ok((
        InventorySourceIdentity {
            source_fingerprints: merged.source_fingerprints,
            envelope_fingerprint,
        },
        report,
    ))
}

#[cfg(test)]
fn inventory_source_fingerprints(
    model: &gd_app::LoadedModel,
    sources: &gd_app::OwnedSources,
) -> Result<InventorySourceIdentity> {
    inventory_source_identity(model, sources, None).map(|(identity, _)| identity)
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
                alternative.inspection.metrics.ehp_reference as f64,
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

fn grouped_number(value: f64, precision: usize) -> String {
    let formatted = format!("{value:.precision$}");
    let (whole, fraction) = formatted.split_once('.').unwrap_or((&formatted, ""));
    let digits = whole.trim_start_matches('-');
    if !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return formatted;
    }
    let mut grouped = String::new();
    if whole.starts_with('-') {
        grouped.push('-');
    }
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(char::from(digit));
    }
    if !fraction.is_empty() {
        grouped.push('.');
        grouped.push_str(fraction);
    }
    grouped
}

fn budget_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.text_edit_singleline(value);
    ui.end_row();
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

fn item_type_label(item: &Item) -> String {
    if item.slot == Slot::Relic && item.type_name != "LootRandomizer" {
        return "Relic".into();
    }
    let kind = item.type_name.rsplit('_').next().unwrap_or(&item.type_name);
    match kind {
        "LootRandomizer" => "Item bonus".into(),
        "ItemEnchantment" => "Augment".into(),
        "ItemArtifactFormula" => "Blueprint".into(),
        "ItemRelic" => "Component".into(),
        _ => readable_identifier(kind),
    }
}

fn item_picker_candidates(
    model: &gd_app::LoadedModel,
    build: &Build,
    slot: Slot,
    layer: ItemLayer,
    relic_bonus_indices: &HashMap<String, u32>,
) -> Vec<ItemPickerChoice> {
    let mut choices = Vec::new();
    visit_item_picker_candidates(
        model,
        build,
        slot,
        layer,
        relic_bonus_indices,
        |locator, item| {
            let label = if matches!(layer, ItemLayer::Ascended | ItemLayer::RelicBonus) {
                bonus_label(model, item)
            } else {
                item_display_name(item, &item.path).0
            };
            let rarity = palette::Rarity::for_item(item);
            let item_type = item_type_label(item);
            let mut search_text = format!(
                "{label} {} {item_type} lvl {} level {}",
                rarity.label(),
                item.reqs[0],
                item.reqs[0]
            );
            if !matches!(layer, ItemLayer::Ascended | ItemLayer::RelicBonus) {
                for (stat, _) in &item.stats {
                    search_text.push(' ');
                    search_text.push_str(&stat_display(model.vocab.name(*stat)).0);
                }
                for (skill, _) in &item.skill_bonuses {
                    search_text.push(' ');
                    search_text.push_str(&effect_name(model, skill));
                }
            }
            choices.push(ItemPickerChoice {
                locator,
                path: item.path.clone(),
                label,
                required_level: item.reqs[0],
                rarity,
                item_type,
                search_text: search_text.to_ascii_lowercase(),
            });
            true
        },
    );
    choices.sort_by(|left, right| {
        left.label
            .cmp(&right.label)
            .then(left.required_level.cmp(&right.required_level))
            .then(left.path.cmp(&right.path))
    });
    choices.dedup_by(|left, right| left.path == right.path);
    choices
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

fn visit_item_picker_candidates<'a>(
    model: &'a gd_app::LoadedModel,
    build: &Build,
    slot: gd_model::items::Slot,
    layer: ItemLayer,
    relic_bonus_indices: &HashMap<String, u32>,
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
            if slot == Slot::Relic {
                return true;
            }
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
            let leaves = base
                .links
                .iter()
                .filter(|(field, _)| field == "bonusTableName")
                .filter_map(|(_, table)| model.items.relic_bonus_tables.get(table))
                .flatten();
            for index in leaves.filter_map(|leaf| relic_bonus_indices.get(leaf).copied()) {
                let locator = ItemPickerLocator {
                    pool: ItemPickerPool::RelicBonus,
                    index,
                };
                if let Some(item) = item_picker_item(model, locator)
                    && !visit(locator, item)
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
    relic_bonus_indices: &HashMap<String, u32>,
) -> bool {
    if layer == ItemLayer::Ascended && slot == Slot::Relic {
        return false;
    }
    if layer == ItemLayer::Base {
        return true;
    }
    !visit_item_picker_candidates(model, build, slot, layer, relic_bonus_indices, |_, item| {
        !item_available_at_build_level(item, build)
    })
}

fn item_available_at_build_level(item: &Item, build: &Build) -> bool {
    item.reqs[0] <= build.level
}

fn record_display_name(model: &gd_app::LoadedModel, path: &str, field: &str) -> Option<String> {
    let value = model.store.string(path, field)?;
    let name = strip_game_markup(model.store.display_name(value).unwrap_or(value));
    palette::player_label(&name).map(str::to_string)
}

fn localized_skill_name(model: &gd_app::LoadedModel, path: &str) -> Option<String> {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    let bare_name = (!path.contains('/')).then(|| path.trim_end_matches(".dbr"));
    let tree_name = model
        .trees
        .iter()
        .flat_map(|tree| &tree.skills)
        .filter(|skill| {
            skill.path == path
                || bare_name.is_some_and(|name| {
                    skill
                        .path
                        .rsplit('/')
                        .next()
                        .is_some_and(|file| file.trim_end_matches(".dbr") == name)
                })
        })
        .filter_map(|skill| {
            let tag = skill.name_tag.as_deref()?;
            let name = strip_game_markup(model.store.display_name(tag).unwrap_or(tag));
            palette::player_label(&name).map(str::to_string)
        })
        .next();
    if tree_name.is_some() {
        return tree_name;
    }

    let mut pending = std::collections::VecDeque::from([path.clone()]);
    let mut visited = std::collections::HashSet::from([path.clone()]);
    while let Some(record) = pending.pop_front() {
        if let Some(name) = record_display_name(model, &record, "skillDisplayName") {
            return Some(name);
        }
        for field in ["buffSkillName", "petSkillName"] {
            if let Some(target) = model.store.string(&record, field) {
                let target = target.replace('\\', "/").to_ascii_lowercase();
                if visited.insert(target.clone()) {
                    pending.push_back(target);
                }
            }
        }
    }
    record_display_name(model, &path, "FileDescription")
}

fn effect_name(model: &gd_app::LoadedModel, path: &str) -> String {
    if let Some(class) = path
        .strip_prefix("records/skills/playerclass")
        .and_then(|path| path.get(..2))
        && path.contains("/_class")
        && let Ok(id) = class.parse::<u8>()
        && let Some(tree) = model.trees.iter().find(|tree| tree.id == id)
    {
        return format!("{} Skills", strip_game_markup(&tree.name));
    }
    localized_skill_name(model, path).unwrap_or_else(|| readable_identifier(path))
}

fn stat_display(field: &str) -> (String, bool) {
    let (field, percent) = field
        .strip_suffix("Modifier")
        .map_or((field, false), |field| (field, true));
    let label = match field {
        "characterOffensiveAbility" => "Offensive Ability",
        "characterDefensiveAbility" => "Defensive Ability",
        "characterStrength" => "Physique",
        "characterDexterity" => "Cunning",
        "characterIntelligence" => "Spirit",
        "characterLife" => "Health",
        "characterEnergy" => "Energy",
        "characterLifeRegen" => "Health Regeneration",
        "characterEnergyRegen" => "Energy Regeneration",
        "characterAttackSpeed" => "Attack Speed",
        "characterSpellCastSpeed" => "Casting Speed",
        "characterRunSpeed" => "Movement Speed",
        "characterTotalSpeed" => "Total Speed",
        "offensiveCritDamage" => "Critical Damage",
        "offensiveTotalDamage" => "All Damage",
        "defensiveProtection" => "Armor",
        "defensiveElementalResistance" => "Elemental Resistance",
        "attributeScalePercent" => "Armor/Attribute Req. Reduction",
        "refreshDurationAmount" => "Duration Refresh (s)",
        "refreshDurationChance" => "Chance to Refresh Duration",
        "refreshDurationMax" => "Max Duration Refreshes",
        "skillCooldownTime" => "Skill Cooldown",
        "skillActiveDuration" => "Skill Duration",
        "skillTargetRadius" => "Skill Radius",
        "skillProjectileNumber" => "Projectiles",
        "defensiveAbsorption" => "Armor Absorption",
        "skillCooldownReduction" => "Skill Cooldown Reduction",
        "skillManaCostReduction" => "Skill Energy Cost Reduction",
        _ => "",
    };
    let percent = percent
        || matches!(
            field,
            "characterAttackSpeed"
                | "characterSpellCastSpeed"
                | "characterRunSpeed"
                | "characterTotalSpeed"
                | "offensiveCritDamage"
                | "offensiveTotalDamage"
                | "defensiveAbsorption"
                | "defensiveElementalResistance"
                | "attributeScalePercent"
                | "refreshDurationChance"
                | "skillCooldownReduction"
                | "skillManaCostReduction"
        );
    if !label.is_empty() {
        return (label.into(), percent);
    }
    if let Some(kind) = field.strip_prefix("offensiveSlow") {
        let damage = kind
            .trim_end_matches("Min")
            .trim_end_matches("Max")
            .trim_end_matches("Duration")
            .trim_end_matches("Chance");
        let label = match damage {
            "Fire" => Some("Burn Damage"),
            "Cold" => Some("Frostburn Damage"),
            "Lightning" => Some("Electrocute Damage"),
            "Physical" => Some("Internal Trauma Damage"),
            "Poison" => Some("Poison Damage"),
            "Life" => Some("Vitality Decay"),
            "Bleeding" => Some("Bleeding Damage"),
            _ => None,
        };
        if let Some(label) = label {
            return match kind.strip_prefix(damage) {
                Some("Min") => (format!("{label} (min)"), percent),
                Some("Max") => (format!("{label} (max)"), percent),
                Some("Duration" | "DurationMin" | "DurationMax") => {
                    (format!("{label} Duration (s)"), percent)
                }
                Some("Chance") => (format!("Chance to Apply {label}"), true),
                _ => (label.into(), percent),
            };
        }
    }
    for (prefix, suffix) in [("offensive", "Damage"), ("defensive", "Resistance")] {
        if let Some(kind) = field.strip_prefix(prefix) {
            let raw_kind = kind.trim_end_matches("Min").trim_end_matches("Max");
            let display_kind = match raw_kind {
                "Life" => "Vitality",
                "Poison" if prefix == "defensive" => "Acid & Poison",
                _ => raw_kind,
            };
            if display_kind == "Acid & Poison"
                || palette::DamageKind::from_label(&readable_identifier(display_kind)).is_some()
            {
                let bound = match kind.strip_prefix(raw_kind) {
                    Some("Min") => " (min)",
                    Some("Max") => " (max)",
                    _ => "",
                };
                return (
                    format!("{} {suffix}{bound}", readable_identifier(display_kind)),
                    percent || prefix == "defensive",
                );
            }
        }
    }
    (
        readable_identifier(field),
        percent || field.ends_with("Percent") || field.ends_with("Percentage"),
    )
}

fn stat_line(field: &str, value: f32) -> String {
    let (label, percent) = stat_display(field);
    let precision = if (value - value.round()).abs() < 0.001 {
        0
    } else {
        2
    };
    format!(
        "{value:+.precision$}{} {label}",
        if percent { "%" } else { "" }
    )
}

fn stat_color(field: &str) -> egui::Color32 {
    let (label, _) = stat_display(field);
    label
        .split_whitespace()
        .find_map(palette::DamageKind::from_label)
        .map_or(workspace::TEXT, |damage| damage.color())
}

fn display_stat(field: &str) -> bool {
    !field.starts_with("augmentSkillLevel")
        && !field.starts_with("augmentMasteryLevel")
        && !field.starts_with("conversionPercentage")
        && !matches!(
            field,
            "defensiveProtection"
                | "defensiveBlock"
                | "defensiveBlockChance"
                | "blockRecoveryTime"
                | "characterBaseAttackSpeed"
                | "itemSkillLevel"
                | "lootRandomizerWeight"
                | "lootRandomizerMinLevel"
                | "lootRandomizerMaxLevel"
        )
}

fn sparse_stat_lines(
    model: &gd_app::LoadedModel,
    stats: &[(u16, f32)],
) -> impl Iterator<Item = (String, egui::Color32)> {
    stats.iter().filter_map(|&(index, value)| {
        let field = model.vocab.name(index);
        (value != 0.0 && display_stat(field)).then(|| (stat_line(field, value), stat_color(field)))
    })
}

fn conversion_line(from: u8, to: u8, percent: f32) -> String {
    use gd_model::damage::type_name;
    format!(
        "{percent:.0}% {} converted to {}",
        type_name(from),
        type_name(to)
    )
}

fn bonus_label(model: &gd_app::LoadedModel, item: &Item) -> String {
    let mut parts = item
        .skill_bonuses
        .iter()
        .chain(&item.mastery_bonuses)
        .filter(|(_, rank)| *rank > 0)
        .map(|(path, rank)| format!("+{rank} to {}", effect_name(model, path)))
        .collect::<Vec<_>>();
    parts.extend(sparse_stat_lines(model, &item.stats).map(|(text, _)| text));
    parts.extend(
        item.conversions
            .iter()
            .map(|&(from, to, percent)| conversion_line(from, to, percent)),
    );
    parts.extend(
        item.granted_skills
            .iter()
            .map(|grant| format!("Grants {}", effect_name(model, &grant.skill))),
    );
    for modifier in &item.skill_modifiers {
        let skill = effect_name(model, &modifier.modified_skill);
        parts.extend(
            sparse_stat_lines(model, &modifier.stats).map(|(text, _)| format!("{text} to {skill}")),
        );
        parts.extend(modifier.conversions.iter().map(|&(from, to, percent)| {
            format!("{} to {skill}", conversion_line(from, to, percent))
        }));
    }
    parts.extend(
        sparse_stat_lines(model, &item.pet_bonus).map(|(text, _)| format!("{text} to pets")),
    );
    if parts.is_empty() {
        "No listed effects".into()
    } else {
        parts.join(", ")
    }
}

fn format_bonus_label(model: &gd_app::LoadedModel, path: &str) -> String {
    item_for_path(model, path)
        .map_or_else(|| "Unknown bonus".into(), |item| bonus_label(model, item))
}

fn item_layer_name(model: &gd_app::LoadedModel, path: &str, layer: ItemLayer) -> String {
    if matches!(layer, ItemLayer::Ascended | ItemLayer::RelicBonus) {
        format_bonus_label(model, path)
    } else {
        item_name(model, path)
    }
}

fn draw_effects(
    ui: &mut egui::Ui,
    model: &gd_app::LoadedModel,
    stats: &[(u16, f32)],
    skill_bonuses: impl Iterator<Item = (String, u8)>,
    conversions: &[(u8, u8, f32)],
    grants: &[gd_model::items::ItemGrant],
    item_level: u8,
) {
    for (text, color) in sparse_stat_lines(model, stats) {
        ui.colored_label(color, text);
    }
    for (skill, rank) in skill_bonuses.filter(|(_, rank)| *rank > 0) {
        ui.colored_label(
            workspace::ACCENT,
            format!("+{rank} to {}", effect_name(model, &skill)),
        );
    }
    for &(from, to, percent) in conversions {
        ui.colored_label(
            palette::damage_color(gd_model::damage::type_name(to)),
            conversion_line(from, to, percent),
        );
    }
    for grant in grants {
        let name = effect_name(model, &grant.skill);
        let rank = if item_level == 0 {
            None
        } else {
            Some(grant.level.resolve(item_level))
        };
        ui.colored_label(
            workspace::ACCENT,
            match rank {
                Some(rank) => format!("Grants {name} (rank {rank})"),
                None => format!("Grants {name}"),
            },
        );
    }
}

fn draw_skill_modifiers(
    ui: &mut egui::Ui,
    model: &gd_app::LoadedModel,
    modifiers: &[gd_model::items::ItemSkillModifier],
) {
    for modifier in modifiers {
        ui.strong(effect_name(model, &modifier.modified_skill));
        draw_effects(
            ui,
            model,
            &modifier.stats,
            std::iter::empty(),
            &modifier.conversions,
            &[],
            0,
        );
    }
}

fn draw_equipment_stats(ui: &mut egui::Ui, model: &gd_app::LoadedModel, layers: &[&Item]) {
    let Some(&base) = layers.first() else { return };
    for (value, label, unit) in [
        (base.armor, "Armor", ""),
        (base.block, "Damage Blocked", ""),
        (base.block_chance, "Block Chance", "%"),
        (base.block_recovery_seconds, "Block Recovery", " s"),
        (base.pierce_ratio, "Armor Piercing", "%"),
        (base.base_attack_speed, "Base Attack Speed Bonus", "%"),
    ] {
        if value != 0.0 {
            ui.label(format!("{value}{unit} {label}"));
        }
    }
    if base.two_hand {
        ui.small("Two-handed");
    }
    let mut stats = BTreeMap::<u16, f32>::new();
    let mut bonuses = BTreeMap::<String, u8>::new();
    let mut conversions = Vec::new();
    let mut grants = Vec::new();
    let mut pet_stats = BTreeMap::<u16, f32>::new();
    for item in layers {
        for &(stat, value) in &item.stats {
            *stats.entry(stat).or_default() += value;
        }
        for (path, rank) in item.skill_bonuses.iter().chain(&item.mastery_bonuses) {
            let total = bonuses.entry(path.clone()).or_default();
            *total = total.saturating_add(*rank);
        }
        conversions.extend(item.conversions.iter().copied());
        grants.extend(item.granted_skills.iter().cloned());
        for &(stat, value) in &item.pet_bonus {
            *pet_stats.entry(stat).or_default() += value;
        }
    }
    draw_effects(
        ui,
        model,
        &stats.into_iter().collect::<Vec<_>>(),
        bonuses.into_iter(),
        &conversions,
        &grants,
        base.level,
    );
    for item in layers {
        draw_skill_modifiers(ui, model, &item.skill_modifiers);
    }
    if !pet_stats.is_empty() {
        ui.strong("Bonuses to pets");
        draw_effects(
            ui,
            model,
            &pet_stats.into_iter().collect::<Vec<_>>(),
            std::iter::empty(),
            &[],
            &[],
            0,
        );
    }
    if let Some(set) = base
        .set
        .as_deref()
        .and_then(|path| model.items.sets.get(path))
    {
        ui.separator();
        ui.strong(if palette::player_label(&set.name).is_some() {
            strip_game_markup(&set.name)
        } else {
            "Item set".into()
        });
        let tiers = set
            .stats
            .len()
            .max(set.skill_bonuses.len())
            .max(set.granted_skills.len())
            .max(set.mastery_bonuses.len())
            .max(set.skill_modifiers.len());
        for tier in 0..tiers {
            let stats = set.stats.get(tier).map_or(&[][..], Vec::as_slice);
            let modifiers = set.skill_modifiers.get(tier).map_or(&[][..], Vec::as_slice);
            let grants = set.granted_skills.get(tier).map_or(&[][..], Vec::as_slice);
            let bonuses = set
                .skill_bonuses
                .get(tier)
                .into_iter()
                .flatten()
                .chain(set.mastery_bonuses.get(tier).into_iter().flatten());
            if !stats.is_empty()
                || bonuses.clone().next().is_some()
                || !grants.is_empty()
                || !modifiers.is_empty()
            {
                ui.strong(format!("{} pieces", tier + 1));
                draw_effects(ui, model, stats, bonuses.cloned(), &[], grants, base.level);
                draw_skill_modifiers(ui, model, modifiers);
            }
        }
        for &(from, to, percent) in &set.conversions {
            ui.label(conversion_line(from, to, percent));
        }
    }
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

fn is_empty_item(value: &str) -> bool {
    value.is_empty() || value == "none" || value == "-"
}

fn delta_color(value: f32) -> egui::Color32 {
    if value > 0.0 {
        egui::Color32::from_rgb(125, 211, 161)
    } else if value < 0.0 {
        egui::Color32::from_rgb(245, 126, 126)
    } else {
        workspace::MUTED
    }
}

fn full_item_name(
    model: &gd_app::LoadedModel,
    base: &str,
    prefix: Option<&str>,
    suffix: Option<&str>,
) -> String {
    [prefix, Some(base), suffix]
        .into_iter()
        .flatten()
        .filter(|path| !path.is_empty())
        .map(|path| item_name(model, path))
        .collect::<Vec<_>>()
        .join(" ")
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
    let trimmed = if let Some(rest) = value.strip_prefix("[ms]") {
        rest.split("[fs]").next().unwrap_or(rest)
    } else if let Some(rest) = value.strip_prefix("[mp]") {
        rest.split("[fp]").next().unwrap_or(rest)
    } else {
        value
    };
    let mut chars = trimmed.chars().peekable();
    let mut visible = String::with_capacity(trimmed.len());
    while let Some(character) = chars.next() {
        if character == '^' && chars.peek().is_some_and(char::is_ascii_alphabetic) {
            chars.next();
        } else {
            visible.push(character);
        }
    }
    visible.trim().to_string()
}

#[derive(Debug)]
struct SaveMasteryIssue(String);

impl std::fmt::Display for SaveMasteryIssue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn save_mastery_issue(error: &anyhow::Error, data: &[u8], path: &Path) -> Option<SaveMasteryIssue> {
    let message = format!("{error:#}").to_ascii_lowercase();
    if !message.contains("classinfo") {
        return None;
    }
    let saved = gd_model::save::parse_save(data).ok();
    let name = saved
        .as_ref()
        .map(|save| format!("“{}”", save.name))
        .unwrap_or_else(|| format!("The save at {}", path.display()));
    Some(SaveMasteryIssue(format!(
        "{name} has unreadable mastery information. Re-save the character in Grim Dawn or choose another save."
    )))
}

fn player_save_recovery_message(error: &anyhow::Error) -> String {
    if let Some(issue) = error.downcast_ref::<SaveMasteryIssue>() {
        return issue.to_string();
    }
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
        }
        .into();
    }
    "The save could not be read or is not a supported Grim Dawn save. Choose a supported save and try again.".into()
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
    if matches!(layer, ItemLayer::Ascended | ItemLayer::RelicBonus) {
        return format_bonus_label(model, path);
    }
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
    let mut lines = vec![full_item_name(
        model,
        base,
        build_layer_path(build, slot, ItemLayer::Prefix),
        build_layer_path(build, slot, ItemLayer::Suffix),
    )];
    for layer in [
        ItemLayer::Ascended,
        ItemLayer::Component,
        ItemLayer::Augment,
        ItemLayer::RelicBonus,
    ] {
        if let Some(path) = build_layer_path(build, slot, layer) {
            lines.push(format!(
                "{} · {}",
                layer.label(),
                item_layer_name(model, path, layer)
            ));
        }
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
        return;
    };
    let (name, _) = item_display_name(item, path);
    lines.push(format!("{role}: {name}"));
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
            .with_min_inner_size([760.0, 600.0]),
        persistence_path,
        ..Default::default()
    };
    eframe::run_native(
        "gdmm — Grim Dawn Build Workbench",
        options,
        Box::new(|cc| {
            workspace::configure_style(&cc.egui_ctx);
            Ok(Box::new(Gui::from_settings(Settings::load(cc.storage))))
        }),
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

    #[test]
    fn imported_difficulty_follows_character_level() {
        for (level, difficulty) in [
            (1, "Normal"),
            (50, "Normal"),
            (51, "Elite"),
            (75, "Elite"),
            (76, "Ascendant"),
            (100, "Ascendant"),
        ] {
            assert_eq!(
                DIFFICULTIES[default_character_difficulty(level)],
                difficulty
            );
        }
    }

    #[test]
    fn automatic_main_attack_prefers_available_invested_mastery_skills() {
        let choice =
            |name: &str, source, hard_rank, effective_rank, unavailable: bool| MainSkillChoice {
                path: name.into(),
                name: name.into(),
                mastery: String::new(),
                source,
                hard_rank,
                effective_rank,
                hard_max: 16,
                bitmap: None,
                unavailable_reason: unavailable.then(|| "Action unavailable".into()),
            };
        use MainSkillSource::{ItemGrant, Mastery, WeaponAttack};
        let choices = [
            choice("weapon", WeaponAttack, 0, 1, false),
            choice("item", ItemGrant, 0, 24, false),
            choice("unsupported", Mastery, 16, 26, true),
            choice("lower", Mastery, 10, 10, false),
            choice("best", Mastery, 8, 12, false),
        ];
        for (count, expected) in [(1, "weapon"), (3, "item"), (4, "lower"), (5, "best")] {
            assert_eq!(best_main_skill(&choices[..count]).unwrap().path, expected);
        }
        assert!(best_main_skill(&choices[2..3]).is_none());
    }

    #[test]
    fn mastery_import_failure_reports_unreadable_class_info() {
        let error = anyhow::anyhow!("Unrecognized classInfo tag \"broken\"");
        let path = Path::new("/test/Example/player.gdc");
        let issue = save_mastery_issue(&error, &[], path).unwrap();
        assert_eq!(
            player_save_recovery_message(&error.context(issue)),
            "The save at /test/Example/player.gdc has unreadable mastery information. Re-save the character in Grim Dawn or choose another save.",
        );
    }

    #[test]
    fn unchanged_base_preserves_layers_and_item_level_gate_uses_build_level() {
        let mut build = Build {
            level: 50,
            ..Build::default()
        };
        let model = item_preview_model();
        let item = &model.items.items[0];
        assert!(!item_available_at_build_level(item, &build));
        build.level = 84;
        assert!(item_available_at_build_level(item, &build));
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
                star_links: Default::default(),
                names: Default::default(),
                star_stats: Default::default(),
                affinity: Default::default(),
                procs: Default::default(),
            },
        }
    }

    #[test]
    fn item_tooltip_resolves_linked_skill_names_and_normalizes_stat_labels() {
        use gd_data::record::{Field, FieldValue, Record};

        let mut model = item_preview_model();
        let wrapper = "records/skills/devotion/amatokpact1.dbr";
        let payload = "records/skills/devotion/blizzard.dbr";
        let field = |name: &str, value: &str| Field {
            name: name.into(),
            values: vec![FieldValue::Str(value.into())],
        };
        for (path, fields) in [
            (
                wrapper,
                vec![
                    field("buffSkillName", payload),
                    field("FileDescription", "Internal effect"),
                ],
            ),
            (
                payload,
                vec![
                    field("skillDisplayName", "tagBlizzard"),
                    field("buffSkillName", wrapper),
                ],
            ),
        ] {
            model.store.records.insert(
                path.into(),
                Record {
                    path: path.into(),
                    type_name: "SkillBuff".into(),
                    fields,
                },
            );
        }
        model
            .store
            .tags
            .insert("tagBlizzard".into(), "^Y^S^W^G^K^E^yBlizzard".into());
        assert_eq!(effect_name(&model, wrapper), "Blizzard");
        assert_eq!(strip_game_markup("^WPower ^2 ^"), "Power ^2 ^");
        assert_eq!(
            stat_line("offensiveSlowLightningModifier", 42.0),
            "+42% Electrocute Damage"
        );
        assert_eq!(
            stat_line("defensiveElementalResistance", 15.0),
            "+15% Elemental Resistance"
        );
        assert_eq!(
            stat_line("refreshDurationChance", 30.0),
            "+30% Chance to Refresh Duration"
        );
        assert_eq!(grouped_number(-200830.5, 1), "-200,830.5");
    }

    #[test]
    fn equipment_inspector_keeps_name_stats_and_layer_controls_visible() {
        let model = item_preview_model();
        let mut build = Build {
            level: 94,
            ..Default::default()
        };
        build
            .gear
            .items
            .insert(Slot::Head, model.items.items[0].path.clone());
        let mut draft = BuildDraft::from_build(build);
        let mut gui = Gui::empty();
        for width in [680.0, 1000.0] {
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 550.0));
            let ctx = egui::Context::default();
            workspace::configure_style(&ctx);
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| gui.draw_manual_equipment(ui, &mut draft, &model));
                },
            );
            let visible = |label| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        let egui::Shape::Text(glyphs) = &shape.shape else {
                            return None;
                        };
                        let rect = glyphs.visual_bounding_rect();
                        (glyphs.galley.text().contains(label)
                            && shape.clip_rect.contains_rect(rect))
                        .then_some(rect)
                    })
                    .unwrap_or_else(|| panic!("{label} should be visible at {width} points"))
            };
            assert!(visible("Dawnshard Helm").bottom() < visible("Fire Damage").top());
            assert!(visible("Fire Damage").bottom() < visible("Component").top());
        }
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
}
