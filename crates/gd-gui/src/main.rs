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

mod icons;
mod item_picker_state;
mod palette;
mod recommendations;
mod settings;
mod vault_panel;
mod workbench_panel;
mod workspace;
use icons::DecodedIcon;
use item_picker_state::{ItemPickerState, ItemPickerView};
use settings::Settings;
use workspace::{DetectedCharacter, WorkspaceIntake};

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

    fn summary(
        &self,
        locked_slots: &[String],
        item_locks: &[LockSpec],
    ) -> Vec<(&'static str, String)> {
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
        let mut summary = vec![(
            "Allowed changes",
            if systems.is_empty() && equipment.is_empty() {
                "None selected".into()
            } else {
                systems
                    .into_iter()
                    .chain(equipment)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        )];
        if !locked_names.is_empty() {
            summary.push(("Locked slots", locked_names.join(", ")));
        }
        if !item_locks.is_empty() {
            let required = item_locks
                .iter()
                .map(|lock| format!("{} × {}", lock.count, lock.fragment))
                .collect::<Vec<_>>();
            summary.push(("Required items", required.join(", ")));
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
    resists: Vec<(&'static str, f32, f32)>,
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
    selected_equipment_slot: Option<Slot>,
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
            selected_equipment_slot: None,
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
                "Fix {} build validation issue(s) in Gear & Changes first.",
                errors.len()
            ));
        }
        if build.main_skill.as_deref() != Some(self.main_skill.trim()) {
            return Some("Choose a valid main attack in Gear & Changes first.".into());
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
        let Some(path) = self.selected_main_skill.clone() else {
            self.inspection = Some(inspected);
            self.set_error("Choose an available main attack first.".into());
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
        self.difficulty = default_character_difficulty(inspected.build.level);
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
                    self.app = Some(Arc::new(Application::new(loaded.model)));
                    self.vault.refresh_items();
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
                    self.inspection = Some(imported);
                    self.state = RunState::Empty;
                    self.error = None;
                    if self.selected_main_skill.is_some() {
                        let destination = if self.page == Page::Vault {
                            Page::Vault
                        } else {
                            Page::Workbench
                        };
                        self.import_character(destination);
                    } else {
                        self.status = "Save read. Choose a main attack to open the build.".into();
                    }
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
        let record_name = model.store.get(record_path).and_then(|record| {
            [
                "skillDisplayName",
                "itemName",
                "displayName",
                "skillName",
                "FileDescription",
            ]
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
        });
        record_name.or_else(|| {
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

    fn lock_all_search_changes(&mut self) {
        self.apply_preset(ScopePreset::Clear);
        self.locked_slots.clear();
    }

    fn unlock_all_search_changes(&mut self) {
        self.apply_preset(ScopePreset::Everything);
        self.locked_slots.clear();
    }

    fn draw_build_editor(&mut self, ui: &mut egui::Ui, wide: bool) {
        let Some(model) = self.app.as_deref().map(Application::model_handle) else {
            ui.heading("Build");
            ui.label("Load Grim Dawn data in Character first.");
            return;
        };
        ui.heading("Build & Gear");
        ui.label("Set limits for the search, then review your current equipment. Build edits must be applied before searching.");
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
        self.draw_build_draft(ui, wide, draft, &model);
    }

    fn draw_build_draft(
        &mut self,
        ui: &mut egui::Ui,
        wide: bool,
        mut draft: BuildDraft,
        model: &Arc<gd_app::LoadedModel>,
    ) {
        if wide {
            ui.columns(2, |columns| {
                self.draw_manual_equipment(&mut columns[0], &mut draft, model, false);
                self.draw_scope(&mut columns[1]);
                columns[1].add_space(12.0);
                self.draw_inventory_source(&mut columns[1]);
                columns[1].add_space(12.0);
                self.draw_change_limits(&mut columns[1]);
            });
        } else {
            self.draw_scope(ui);
            self.draw_inventory_source(ui);
            self.draw_change_limits(ui);
            ui.add_space(12.0);
            self.draw_manual_equipment(ui, &mut draft, model, false);
        }
        egui::CollapsingHeader::new("Skills, masteries, attributes and devotions")
            .default_open(false)
            .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Character level");
            ui.add(egui::DragValue::new(&mut draft.build.level).range(1..=100));
            ui.label(format!(
                "{} skill/mastery points · {} attribute points",
                draft.build.resolved_point_budgets().skills,
                draft.build.resolved_point_budgets().attributes
            ));
        });
        ui.small(if draft.build.point_budgets.is_some() {
            "Explicit point limits are retained when you redistribute points."
        } else {
            "Maximum point limits assume all permanent quest rewards."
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
                            .unwrap_or("None"),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut draft.build.classes[class_slot], 0, "None");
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
                if draft.build.classes[0] == 0 && draft.build.classes[1] != 0 {
                    draft.build.classes = [draft.build.classes[1], 0];
                    draft.build.mastery = [draft.build.mastery[1], 0];
                }
                for slot in 0..2 {
                    if draft.build.classes[slot] == 0 {
                        draft.build.mastery[slot] = 0;
                    }
                }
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
        if draft.build.classes[0] != 0 && draft.build.classes[0] == draft.build.classes[1] {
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
                let budget = draft.build.resolved_point_budgets().attributes;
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
                    let devotion_points = if !draft.build.devotions.stars.is_empty() {
                        draft.build.devotions.stars.len() as u32
                    } else {
                        draft.build.devotions.constellations.iter()
                            .filter_map(|path| model.devotions.constellations.get(path))
                            .map(|stars| stars.len() as u32)
                            .sum::<u32>()
                            .max(draft.build.devotions.points_spent)
                    };
                    ui.label(format!("{devotion_points}/{} points", draft.build.resolved_point_budgets().devotions));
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
        if ui.is_enabled() {
            self.draw_item_picker(ui.ctx(), &mut draft, model);
        }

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
                apply = ui
                    .add_enabled(
                        can_apply && self.build.as_ref() != Some(&draft.build),
                        workspace::primary_button("Apply build edits"),
                    )
                    .clicked();
                discard = ui.button("Discard draft").clicked();
                if self.build.is_some() {
                    open_search = ui
                        .add_enabled(
                            can_apply && self.build.as_ref() == Some(&draft.build),
                            workspace::primary_button("Continue to search"),
                        )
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
        _wide: bool,
    ) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Equipped Gear & Slot Locks");
            ui.small("Select a slot to review its item and allowed changes.");
            ui.add_space(6.0);
            let selected_slot = *self.selected_equipment_slot.get_or_insert(Slot::Head);
            let columns = if ui.available_width() >= 470.0 { 7 } else { 4 };
            let tile_width =
                ((ui.available_width() - (columns - 1) as f32 * 6.0) / columns as f32).max(56.0);
            for row in SLOTS.chunks(columns) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for &slot in row {
                        let item = slot_base_item(model, &draft.build, slot);
                        let name = item
                            .map(|item| item_display_name(item, &item.path).0)
                            .unwrap_or_else(|| "Empty".into());
                        let selected = selected_slot == slot;
                        let response = egui::Frame::none()
                            .fill(if selected {
                                egui::Color32::from_rgb(61, 47, 31)
                            } else {
                                egui::Color32::from_rgb(17, 24, 33)
                            })
                            .stroke(egui::Stroke::new(
                                1.0,
                                if selected {
                                    egui::Color32::from_rgb(230, 177, 93)
                                } else {
                                    workspace::BORDER
                                },
                            ))
                            .rounding(7.0)
                            .inner_margin(6.0)
                            .show(ui, |ui| {
                                ui.set_width((tile_width - 12.0).max(40.0));
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        egui::RichText::new(pretty_slot(slot.name()))
                                            .size(10.0)
                                            .color(workspace::MUTED),
                                    );
                                    if let Some(item) = item {
                                        self.draw_item_icon(ui, model, item, 34.0);
                                    } else {
                                        self.draw_slot_placeholder(ui, slot, 34.0);
                                    }
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(&name).size(10.0))
                                            .truncate(),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                selected,
                                format!("{} slot: {name}", pretty_slot(slot.name())),
                            )
                        });
                        if response.clicked() {
                            self.selected_equipment_slot = Some(slot);
                        }
                        response.on_hover_text(format!("{}: {name}", pretty_slot(slot.name())));
                    }
                });
            }
            ui.add_space(10.0);
            ui.separator();
            self.draw_selected_equipment(ui, draft, model, selected_slot);
            egui::CollapsingHeader::new("Paper-doll layout").show(ui, |ui| {
                self.draw_paperdoll(ui, &draft.build, model, selected_slot)
            });
        });
        if self.scope.canonical().unwrap_or_default() != self.selector_text.trim() {
            self.sync_selector_from_scope();
        }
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
            workspace::card_frame()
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
            if response.on_hover_text(lock_tooltip(slot_locked)).changed() {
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
                            ui.weak("·");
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
                        if applicable {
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
                        }
                    });
                });
            }
        });
    }

    fn clear_error(&mut self) {
        self.error = None;
        self.technical_error = None;
    }

    fn draw_player_navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("gdmm")
                    .size(20.0)
                    .strong()
                    .color(workspace::ACCENT),
            );
            if let Some(search) = &self.pending_improvement {
                ui.spinner();
                if search.operation.is_cancelled() {
                    ui.small("Canceling search…");
                } else if search.operation.is_stopping() {
                    ui.small("Finishing best upgrades…");
                } else {
                    let elapsed = search.started_at.elapsed().as_secs();
                    let time_str = format!("{}:{:02}", elapsed / 60, elapsed % 60);
                    let progress_label = self.progress.as_ref().map_or_else(
                        || {
                            if search.unlimited {
                                format!("Brute-forcing… {time_str}")
                            } else {
                                format!("Optimizing… {time_str}")
                            }
                        },
                        |p| {
                            if search.unlimited {
                                format!("Brute-forcing · {} evals · {time_str}", p.evals)
                            } else if p.chains_total > 0 {
                                format!("Optimizing · {} evals · {time_str}", p.evals)
                            } else {
                                format!("Optimizing… {time_str}")
                            }
                        },
                    );
                    ui.colored_label(
                        workspace::ACCENT,
                        egui::RichText::new(progress_label).small().strong(),
                    );
                    if ui.small_button("Stop & Keep Best").clicked() {
                        search.operation.stop_and_keep_best();
                        self.status = "Finishing search and collecting best upgrades found…".into();
                    }
                    if ui.small_button("Cancel").clicked() {
                        search.operation.cancel();
                        self.status = "Canceling search…".into();
                    }
                }
            } else if self.background.is_some() || self.source_check.is_some() {
                ui.spinner();
                ui.small("Loading…");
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
        ui.add_space(4.0);
        let build = self.build.is_some();
        let ready = self.has_ready_character();
        let tabs = [
            (Page::Character, "Character", true),
            (
                Page::Workbench,
                "Lab & Calcs",
                build || self.workbench_save().is_some(),
            ),
            (Page::Vault, "Stash", true),
            (
                Page::Changes,
                "Build & Gear",
                build || self.draft.is_some() || ready,
            ),
            (
                Page::Search,
                "Optimize",
                build || ready || self.pending_improvement.is_some(),
            ),
            (Page::Compare, "Compare", self.result.is_some()),
        ];
        ui.columns(tabs.len(), |columns| {
            for (index, (page, label, enabled)) in tabs.into_iter().enumerate() {
                let ui = &mut columns[index];
                let selected = self.page == page;
                let button =
                    egui::Button::new(egui::RichText::new(label).strong().color(if selected {
                        workspace::ACCENT
                    } else {
                        workspace::TEXT
                    }))
                    .min_size(egui::vec2(ui.available_width(), 32.0))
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
                let response = ui.add_enabled(enabled, button).on_disabled_hover_text(
                    if page == Page::Compare {
                        "Run a search to compare upgrades."
                    } else {
                        "Load a character first."
                    },
                );
                if selected {
                    let rect = response.rect.shrink2(egui::vec2(10.0, 0.0));
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 2.0,
                        egui::Stroke::new(2.0, workspace::ACCENT),
                    );
                }
                if response.clicked() {
                    self.open_workspace_page(page);
                }
            }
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

    fn draw_build_hud(&mut self, ui: &mut egui::Ui) {
        let Some((build, app)) = self.build.as_ref().zip(self.app.as_ref()) else {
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
        if self.build_hud.key.as_ref() != Some(&key) && self.build_hud.pending.is_none() {
            let encounter = if key.encounter.is_empty() {
                "sustained-boss".into()
            } else {
                key.encounter.clone()
            };
            let survival = self.survival_config(&encounter);
            let difficulty = survival.difficulty;
            let request = ProductImproveRequest {
                build: build.clone(),
                roll_mode: if build.rolls.is_empty() {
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
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let stats = app.inspect_build(&request).ok().map(|inspection| {
                    let sheet = &inspection.result.sheet;
                    let resists = difficulty.sheet_resistances(sheet);
                    let resist_rows = gd_model::charsheet::CONSTRAINT_RESISTS
                        .into_iter()
                        .map(|kind| {
                            let label = match gd_model::damage::field_name(kind) {
                                "Life" => "Vitality",
                                "Poison" => "Acid",
                                "Lightning" => "Light.",
                                "Bleeding" => "Bleed",
                                other => other,
                            };
                            (
                                label,
                                resists.displayed[kind as usize],
                                resists.caps[kind as usize],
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
                                format!("{val:.0}%"),
                                gd_model::damage::type_name(kind).to_string(),
                                val < resists.caps[kind as usize] - 0.5,
                            )
                        },
                    );
                    HudStats {
                        dps: format!("{:.0}", inspection.metrics.practical_dps),
                        ehp: format!("{:.0}", inspection.metrics.ehp_reference),
                        worst_max_hit: format!("{:.0}", inspection.metrics.worst_max_hit),
                        life: format!("{:.0}", sheet.life),
                        recovery_per_sec: format!(
                            "{:.0}/s",
                            inspection.metrics.total_recovery_per_sec
                        ),
                        oa_da: format!("{:.0} / {:.0}", sheet.oa, sheet.da),
                        armor_absorb: format!("{:.0} ({:.0}%)", sheet.armor, sheet.absorption),
                        energy_regen: format!("{:.1}/s", sheet.energy_regen),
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
        workspace::card_frame()
            .inner_margin(egui::Margin::symmetric(12.0, 7.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · lvl {} · {name}",
                            self.character_name, build.level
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
        let Some((build, app)) = self.build.as_ref().zip(self.app.as_ref()) else {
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
        // Trigger background evaluation via the same HUD task if needed.
        if self.build_hud.key.as_ref() != Some(&key) && self.build_hud.pending.is_none() {
            let encounter = if key.encounter.is_empty() {
                "sustained-boss".into()
            } else {
                key.encounter.clone()
            };
            let survival = self.survival_config(&encounter);
            let difficulty = survival.difficulty;
            let request = ProductImproveRequest {
                build: build.clone(),
                roll_mode: if build.rolls.is_empty() {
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
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let stats = app.inspect_build(&request).ok().map(|inspection| {
                    let sheet = &inspection.result.sheet;
                    let resists = difficulty.sheet_resistances(sheet);
                    let resist_rows = gd_model::charsheet::CONSTRAINT_RESISTS
                        .into_iter()
                        .map(|kind| {
                            let label = match gd_model::damage::field_name(kind) {
                                "Life" => "Vitality",
                                "Poison" => "Acid",
                                "Lightning" => "Light.",
                                "Bleeding" => "Bleed",
                                other => other,
                            };
                            (
                                label,
                                resists.displayed[kind as usize],
                                resists.caps[kind as usize],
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
                                format!("{val:.0}%"),
                                gd_model::damage::type_name(kind).to_string(),
                                val < resists.caps[kind as usize] - 0.5,
                            )
                        },
                    );
                    HudStats {
                        dps: format!("{:.0}", inspection.metrics.practical_dps),
                        ehp: format!("{:.0}", inspection.metrics.ehp_reference),
                        worst_max_hit: format!("{:.0}", inspection.metrics.worst_max_hit),
                        life: format!("{:.0}", sheet.life),
                        recovery_per_sec: format!(
                            "{:.0}/s",
                            inspection.metrics.total_recovery_per_sec
                        ),
                        oa_da: format!("{:.0} / {:.0}", sheet.oa, sheet.da),
                        armor_absorb: format!("{:.0} ({:.0}%)", sheet.armor, sheet.absorption),
                        energy_regen: format!("{:.1}/s", sheet.energy_regen),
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
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(
            egui::RichText::new(&self.character_name)
                .size(16.0)
                .strong()
                .color(workspace::ACCENT),
        );
        ui.small(
            egui::RichText::new(format!("Level {} · {skill_name}", build.level))
                .color(workspace::MUTED),
        );
        ui.separator();
        let stats = self
            .build_hud
            .stats
            .as_ref()
            .filter(|_| self.build_hud.key.as_ref() == Some(&key));
        let Some(stats) = stats else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.small("Evaluating build…");
            });
            return;
        };
        egui::Grid::new("sidebar_hud_metrics")
            .num_columns(2)
            .spacing([10.0, 5.0])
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
            .num_columns(3)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for row in stats.resists.chunks(3) {
                    for &(label, val, cap) in row {
                        let color = palette::damage_color(match label {
                            "Acid" => "Poison & Acid",
                            "Light." => "Lightning",
                            "Bleed" => "Bleeding",
                            other => other,
                        });
                        let val_color = if val + 0.5 < cap {
                            palette::NEGATIVE
                        } else {
                            palette::POSITIVE
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.label(egui::RichText::new(label).small().color(color));
                            ui.label(
                                egui::RichText::new(format!("{val:.0}%"))
                                    .small()
                                    .strong()
                                    .color(val_color),
                            );
                        });
                    }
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
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            draft.picker = None;
            return;
        }
        let Some((slot, layer)) = draft.picker else {
            return;
        };
        let view = self.item_picker.ensure(model, &draft.build, slot, layer);
        let failed = matches!(view, ItemPickerView::Failed);
        let waiting_for_previous_scan = matches!(view, ItemPickerView::WaitingForPreviousScan);
        let choices = match view {
            ItemPickerView::Ready(choices) => Some(choices),
            _ => None,
        };
        let mut open = true;
        let mut close_picker = false;
        let mut retry_picker = false;
        let mut selected: Option<Option<String>> = None;
        egui::Window::new(format!(
            "Choose {} · {}",
            layer.label(),
            pretty_slot(slot.name())
        ))
        .id(egui::Id::new((
            "manual_item_picker",
            slot.name(),
            layer.label(),
        )))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(egui::vec2(680.0, 520.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.item_filter)
                        .hint_text("Search by item name or stat…")
                        .desired_width(ui.available_width() - 95.0),
                );
                if ui.button("Close").clicked() {
                    close_picker = true;
                }
            });
            let Some(choices) = choices.as_ref() else {
                if failed {
                    ui.label("Compatible items could not be loaded.");
                    if ui.button("Try again").clicked() {
                        retry_picker = true;
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if waiting_for_previous_scan {
                            "Refreshing compatible items…"
                        } else {
                            "Finding compatible items…"
                        });
                    });
                }
                return;
            };
            let items = choices
                .iter()
                .filter_map(|choice| item_picker_item(model, *choice))
                .collect::<Vec<_>>();
            let query = draft.item_filter.trim().to_ascii_lowercase();
            let all_matching = items
                .iter()
                .copied()
                .filter(|item| {
                    query.is_empty()
                        || item.name.to_ascii_lowercase().contains(&query)
                        || item.stats.iter().any(|(index, _)| {
                            readable_identifier(model.vocab.name(*index))
                                .to_ascii_lowercase()
                                .contains(&query)
                        })
                })
                .collect::<Vec<_>>();
            let total_matches = all_matching.len();
            let displayed = &all_matching[..total_matches.min(150)];
            ui.small(if total_matches > displayed.len() {
                format!(
                    "Showing {} of {total_matches} matching items — type to narrow results",
                    displayed.len()
                )
            } else {
                format!("{total_matches} matching items")
            });
            egui::ScrollArea::vertical()
                .id_salt(("manual_item_picker_results", slot.name(), layer.label()))
                .max_height(340.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Empty").clicked() {
                            selected = Some(None);
                        }
                        ui.small("Clear this slot");
                    });
                    for item in displayed {
                        ui.push_id(("item_choice", item.path.as_str()), |ui| {
                            let required_level = item.reqs[0];
                            let available_at_level =
                                item_available_at_build_level(item, &draft.build);
                            let rarity = palette::Rarity::for_item(item);
                            ui.horizontal(|ui| {
                                self.draw_item_icon(ui, model, item, 30.0);
                                let response = ui.add_enabled(
                                    available_at_level,
                                    egui::SelectableLabel::new(
                                        draft.preview_item.as_deref() == Some(item.path.as_str()),
                                        egui::RichText::new(item_display_name(item, &item.path).0)
                                            .color(rarity.color()),
                                    ),
                                );
                                if response.clicked() {
                                    draft.preview_item = Some(item.path.clone());
                                }
                                let level = if required_level > 0 {
                                    format!("Lvl {required_level}")
                                } else {
                                    "Any level".into()
                                };
                                let candidate_details = if layer == ItemLayer::Base {
                                    format!("{level} · {}", rarity.label())
                                } else {
                                    level
                                };
                                let level_response = ui.small(candidate_details);
                                if !available_at_level {
                                    level_response.on_hover_text(format!(
                                        "Requires level {required_level} (character is level {}).",
                                        draft.build.level
                                    ));
                                }
                            });
                        });
                    }
                    if displayed.is_empty() {
                        ui.label("No matching items found.");
                    }
                });
            ui.separator();
            if let Some(item) = draft
                .preview_item
                .as_deref()
                .and_then(|path| items.iter().copied().find(|item| item.path == path))
                .filter(|item| item_available_at_build_level(item, &draft.build))
            {
                draw_item_stats(ui, model, item);
                if ui
                    .add(workspace::primary_button("Equip Selected Item"))
                    .clicked()
                {
                    selected = Some(Some(item.path.clone()));
                }
            } else {
                ui.small("Select an item above to inspect its stats.");
            }
        });
        if !open || close_picker {
            draft.picker = None;
        }
        if retry_picker {
            self.item_picker.retry();
        }
        if let Some(value) = selected {
            set_build_layer(&mut draft.build, slot, layer, value.as_deref());
            draft.picker = None;
        }
    }

    fn poll_item_picker_candidates(&mut self) {
        let model = self.app.as_deref().map(Application::model_handle);
        let context = self.draft.as_ref().and_then(|draft| {
            let (slot, layer) = draft.picker?;
            Some((model.as_ref()?, &draft.build, slot, layer))
        });
        self.item_picker.poll(context);
    }

    fn draw_item_icon(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        item: &Item,
        size: f32,
    ) {
        ui.push_id(("item_icon", item.slot.name(), item.path.as_str()), |ui| {
            let texture = model.store.get(&item.path).and_then(|record| {
                let bitmap = icons::item_bitmaps(record).find(|bitmap| {
                    cached_icon_texture_id(
                        &mut self.icons,
                        ui.ctx(),
                        &self.item_archives,
                        bitmap,
                        "item-icon",
                        load_item_icon,
                    )
                    .is_some()
                })?;
                self.icons.get(bitmap)?.texture.as_ref()
            });
            icons::draw_item_tile(
                ui,
                texture,
                egui::vec2(size, size),
                palette::Rarity::for_item(item),
            )
            .on_hover_text(palette::slot_label(item.slot));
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
            ui.horizontal_wrapped(|ui| {
                for (label, seconds, unlimited) in [
                    ("Quick (15s)", "15", false),
                    ("Standard (60s)", "60", false),
                    ("Deep (3 min)", "180", false),
                    ("Unlimited", "0", true),
                ] {
                    let active = if unlimited {
                        self.unlimited
                    } else {
                        !self.unlimited && self.timeout == seconds
                    };
                    let btn =
                        egui::Button::new(egui::RichText::new(label).strong().color(if active {
                            workspace::ACCENT
                        } else {
                            workspace::TEXT
                        }))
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
                        .min_size(egui::vec2(118.0, 32.0));
                    if ui.add(btn).clicked() {
                        self.budget.clear();
                        self.timeout = seconds.into();
                        self.unlimited = unlimited;
                    }
                }
            });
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
            ui.heading("Search Rules & Item Source");
            ui.small("Unchecked systems and locked equipment stay fixed.");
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

    fn draw_search_summary(&mut self, ui: &mut egui::Ui) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Search summary");
            let (item_locks, item_lock_error) = match self.item_lock_specs() {
                Ok(locks) => (locks, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            let value_col_width = (ui.available_width() - 165.0).max(200.0);
            egui::Grid::new("search_summary_details")
                .num_columns(2)
                .max_col_width(value_col_width)
                .spacing([14.0, 5.0])
                .striped(true)
                .show(ui, |ui| {
                    let rows = [
                        ("Character", self.character_name.clone()),
                        ("Difficulty", DIFFICULTIES[self.difficulty.min(3)].into()),
                        (
                            "Search Effort",
                            if self.unlimited || self.timeout.trim() == "0" {
                                "Unlimited (until stopped)".into()
                            } else {
                                format!("{} seconds", self.timeout.trim())
                            },
                        ),
                        (
                            "Item Source",
                            if self.owned_sources {
                                format!("Owned ({})", self.vault.summary_badge())
                            } else {
                                "Any item in the game".into()
                            },
                        ),
                    ];
                    for (label, value) in rows
                        .into_iter()
                        .chain(self.scope.summary(&self.locked_slots, &item_locks))
                    {
                        ui.strong(label);
                        ui.add(egui::Label::new(value).wrap());
                        ui.end_row();
                    }
                    for (label, value) in [
                        ("Equipment replacements", &self.budget_gear),
                        ("Ascended bonuses", &self.budget_ascended),
                        ("Skill points moved", &self.budget_skills),
                        ("Attribute points moved", &self.budget_attributes),
                        ("Components changed", &self.budget_components),
                        ("Augments changed", &self.budget_augments),
                        ("Devotion points moved", &self.budget_devotions),
                        ("Constellations changed", &self.budget_constellations),
                        ("Buttons changed", &self.budget_buttons),
                    ] {
                        if !value.trim().is_empty() {
                            ui.strong(label);
                            ui.label(format!("At most {}", value.trim()));
                            ui.end_row();
                        }
                    }
                });

            if let Some(error) = &item_lock_error {
                ui.colored_label(
                    palette::NEGATIVE,
                    format!("Required items need attention: {error}"),
                );
            }
            if let Some(error) = self.owned_catalog_error() {
                ui.colored_label(palette::WARNING, error);
            }
            ui.add_space(6.0);
            if self.pending_improvement.is_none() {
                let enabled = self.search_disabled_reason().is_none()
                    && self.source_check.is_none()
                    && self.can_start_search();
                let mut start_clicked = false;
                ui.horizontal(|ui| {
                    start_clicked = ui
                        .add_enabled(
                            enabled,
                            workspace::primary_button("Find Upgrades")
                                .min_size(egui::vec2(170.0, 32.0)),
                        )
                        .clicked();
                });
                if start_clicked {
                    if self.owned_sources {
                        self.check_owned_catalog_then_start();
                    } else {
                        self.start();
                    }
                }
            } else if let Some(search) = &self.pending_improvement {
                let elapsed = search.started_at.elapsed().as_secs();
                let time_str = format!("{}:{:02}", elapsed / 60, elapsed % 60);
                let evals = self.progress.as_ref().map_or(0, |p| p.evals);
                if search.unlimited {
                    ui.colored_label(
                        workspace::ACCENT,
                        egui::RichText::new(format!(
                            "Unlimited brute-force · {evals} evaluations · {time_str} elapsed"
                        ))
                        .strong(),
                    );
                } else if let Some(progress) = &self.progress {
                    let target_secs = self.timeout.trim().parse::<f32>().unwrap_or(60.0).max(1.0);
                    let time_fraction =
                        (search.started_at.elapsed().as_secs_f32() / target_secs).clamp(0.0, 0.98);
                    let chain_fraction = if progress.chains_total == 0 {
                        0.0
                    } else {
                        progress.chains_completed as f32 / progress.chains_total as f32
                    };
                    let fraction = time_fraction.max(chain_fraction);
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .text(format!("{evals} evaluations · {time_str}")),
                    );
                }
                ui.horizontal(|ui| {
                    ui.spinner();
                    if search.operation.is_cancelled() {
                        ui.label("Canceling search…");
                    } else if search.operation.is_stopping() {
                        ui.label("Collecting the best upgrades found so far…");
                    } else {
                        ui.label("Exploring damage, defense, and resistance upgrades…");
                        if ui
                            .add(workspace::primary_button("Stop & Keep Best"))
                            .clicked()
                        {
                            search.operation.stop_and_keep_best();
                            self.status =
                                "Finishing search and collecting best upgrades found…".into();
                        }
                        if ui.button("Cancel").clicked() {
                            search.operation.cancel();
                            self.status = "Canceling search…".into();
                        }
                    }
                });
            }
            if self.scope.canonical().is_none() {
                ui.colored_label(egui::Color32::YELLOW, "Select at least one allowed change.");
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
        if self.pending_improvement.is_none()
            && let Some(reason) = self.search_disabled_reason()
        {
            ui.colored_label(workspace::ACCENT, reason);
        }
        ui.horizontal(|ui| {
            ui.heading("Optimize");
            ui.label(format!(
                "{} · {}",
                self.character_name,
                if self.owned_sources {
                    "Your stash & bags"
                } else {
                    "Any item"
                }
            ));
            if ui.button("Change character").clicked() {
                self.navigate_to(Page::Character);
            }
            if ui.button("Edit gear & changes").clicked() {
                self.navigate_to(Page::Changes);
            }
        });
        ui.add_space(8.0);
        if wide {
            ui.columns(2, |columns| {
                columns[0].vertical(|ui| {
                    self.draw_encounter(ui);
                    ui.add_space(8.0);
                    ui.collapsing("Advanced search settings", |ui| {
                        self.draw_advanced_search(ui)
                    });
                });
                self.draw_search_summary(&mut columns[1]);
            });
        } else {
            self.draw_encounter(ui);
            ui.add_space(8.0);
            ui.collapsing("Advanced search settings", |ui| {
                self.draw_advanced_search(ui)
            });
            ui.add_space(8.0);
            self.draw_search_summary(ui);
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
        egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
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
                .exact_width(256.0)
                .frame(
                    egui::Frame::none()
                        .fill(workspace::SURFACE)
                        .stroke(egui::Stroke::new(1.0, workspace::BORDER))
                        .inner_margin(egui::Margin::same(12.0)),
                )
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("hud_sidebar_scroll")
                        .show(ui, |ui| {
                            self.draw_build_hud_sidebar(ui);
                        });
                });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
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
                            Page::Changes => self.draw_build_editor(ui, wide),
                            Page::Search => self.draw_search(ui, wide),
                            Page::Compare => self.draw_results(ui, wide),
                            Page::Workbench => self.draw_workbench(ui),
                            Page::Vault => self.draw_vault(ui, wide),
                        }
                        ui.add_space(24.0);
                    });
                });
            });
        });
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
        (priority, choice.effective_rank)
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

fn whole_slot_lock_accessible_name(slot: &str) -> String {
    format!("{} — lock all equipment changes", pretty_slot(slot))
}

fn lock_tooltip(locked: bool) -> &'static str {
    if locked {
        "Locked: Search will keep this unchanged. Click to unlock."
    } else {
        "Unlocked: Search may change this. Click to lock."
    }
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
    let response = response.on_hover_text(lock_tooltip(*locked));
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
    let rarity = palette::Rarity::for_item(item);
    egui::CollapsingHeader::new("Item stats")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(item_display_name(item, &item.path).0)
                    .strong()
                    .color(rarity.color()),
            );
            ui.small(format!("Level {} · {}", item.level, rarity.label()));
            if item.reqs.iter().any(|value| *value > 0) {
                ui.small(format!(
                    "Requires: Level {} · Physique {} · Cunning {}",
                    item.reqs[0], item.reqs[1], item.reqs[2]
                ));
            }
            if item.stats.is_empty() {
                ui.small("No numeric stats listed.");
            } else {
                for (index, value) in &item.stats {
                    let label = readable_identifier(model.vocab.name(*index));
                    let color = palette::DamageKind::from_label(&label)
                        .map(|k| k.color())
                        .unwrap_or_else(|| {
                            let lower = label.to_ascii_lowercase();
                            if lower.contains("fire") || lower.contains("burn") {
                                palette::damage_color("Fire")
                            } else if lower.contains("cold") || lower.contains("frost") {
                                palette::damage_color("Cold")
                            } else if lower.contains("lightning") || lower.contains("electrocute") {
                                palette::damage_color("Lightning")
                            } else if lower.contains("acid") || lower.contains("poison") {
                                palette::damage_color("Acid")
                            } else if lower.contains("vitality") || lower.contains("life") {
                                palette::damage_color("Vitality")
                            } else if lower.contains("aether") {
                                palette::damage_color("Aether")
                            } else if lower.contains("chaos") {
                                palette::damage_color("Chaos")
                            } else if lower.contains("bleed") {
                                palette::damage_color("Bleeding")
                            } else if lower.contains("pierce") {
                                palette::damage_color("Pierce")
                            } else if lower.contains("resist") || lower.contains("armor") {
                                palette::POSITIVE
                            } else {
                                workspace::TEXT
                            }
                        });
                    ui.colored_label(color, format!("{label} {value:+.1}"));
                }
            }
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
