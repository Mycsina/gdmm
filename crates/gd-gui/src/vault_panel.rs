use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use gd_app::workbench::{ChangeMutation, ChangePreview};
use gd_model::inventory::{InventorySource, OwnedItemInstance};
use gd_model::items::{Classification, item_fills_slot};
use gd_stash::{
    ItemState, MigrationReport, Vault, VaultFilter, VaultItem, VaultSummary, default_vault_path,
    discover_crossover_gdia_db, discover_game_transfer_stashes,
};

use super::*;

const REVIEW_HELP: &str = "Some items were imported without full stat rolls. Inspect them in-game or re-import to include them in upgrade searches.";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    All,
    Softcore,
    Hardcore,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Softcore => "Softcore",
            Self::Hardcore => "Hardcore",
        }
    }

    fn from_hardcore(hardcore: bool) -> Self {
        if hardcore {
            Self::Hardcore
        } else {
            Self::Softcore
        }
    }
}

pub(super) fn item_rarity_color(
    item: &Item,
    affixes: impl IntoIterator<Item = Classification>,
) -> egui::Color32 {
    affixes
        .into_iter()
        .map(palette::Rarity::from)
        .fold(palette::Rarity::for_item(item), palette::Rarity::max)
        .color()
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Sort {
    #[default]
    Name,
    Level,
    Rarity,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Level => "Level (High -> Low)",
            Self::Rarity => "Rarity",
        }
    }
}

const STAT_FILTERS: &[(&str, &[&str])] = &[
    ("Any stat", &[]),
    ("Fire", &["fire", "burn"]),
    ("Cold", &["cold", "frostburn", "freeze"]),
    ("Lightning", &["lightning", "electrocute"]),
    ("Physical", &["physical", "trauma"]),
    ("Pierce", &["pierce", "piercing"]),
    ("Acid / Poison", &["acid", "poison"]),
    ("Vitality", &["vitality"]),
    ("Aether", &["aether"]),
    ("Chaos", &["chaos"]),
    ("Bleeding", &["bleed"]),
    ("Resistances", &["resist", "defensive protection"]),
    (
        "+Skills",
        &["skill bonus", " to all skills", " to all mastery"],
    ),
    (
        "OA / DA",
        &["offensive ability", "defensive ability", " oa", " da"],
    ),
    (
        "Attack / Cast Speed",
        &[
            "attack speed",
            "cast speed",
            "spell cast speed",
            "total speed",
        ],
    ),
];

const BROWSER_SLOTS: &[(Slot, &str)] = &[
    (Slot::Head, "Head"),
    (Slot::Chest, "Chest"),
    (Slot::Legs, "Legs"),
    (Slot::Hands, "Hands"),
    (Slot::Feet, "Feet"),
    (Slot::Shoulders, "Shoulders"),
    (Slot::Waist, "Waist"),
    (Slot::Amulet, "Amulet"),
    (Slot::Ring1, "Ring"),
    (Slot::Medal, "Medal"),
    (Slot::MainHand, "Main Hand"),
    (Slot::OffHand, "Off Hand"),
    (Slot::Relic, "Relic"),
];

struct BrowserItem {
    item: VaultItem,
    title: String,
    search_text: String,
    stats: Vec<String>,
    source: String,
    nominal_stats: bool,
    tooltip: Vec<String>,
    rarity: palette::Rarity,
    level: Option<f64>,
    slots: Vec<Slot>,
}

struct VaultSnapshotData {
    vault_id: String,
    summary: VaultSummary,
    items: Vec<BrowserItem>,
    discovered_gdia: Option<PathBuf>,
    game_stashes: Vec<PathBuf>,
}

#[derive(Clone, PartialEq)]
struct PreviewContext {
    build: Build,
    difficulty: usize,
    encounter: String,
    aggregation: usize,
}

struct PreviewOutcome {
    context: PreviewContext,
    item_id: String,
    slot: Slot,
    result: Result<ChangePreview, ()>,
}

#[derive(Default)]
pub(super) struct VaultPanelState {
    initialized: bool,
    query: String,
    slot: Option<Slot>,
    mode: Mode,
    rarity: Option<palette::Rarity>,
    source: Option<String>,
    stat: usize,
    sort: Sort,
    min_level: String,
    max_level: String,
    equippable: bool,
    show_review: bool,
    refresh_pending: bool,
    data: Option<VaultSnapshotData>,
    load_failed: bool,
    load_rx: Option<Receiver<anyhow::Result<VaultSnapshotData>>>,
    migrate_rx: Option<Receiver<Result<MigrationReport, ()>>>,
    last_migration: Option<Result<MigrationReport, ()>>,
    stash_override: Option<PathBuf>,
    gdia_override: Option<PathBuf>,
    game_rx: Option<Receiver<Result<String, String>>>,
    game_status: Option<Result<String, String>>,
    selected_id: Option<String>,
    preview_rx: Option<Receiver<PreviewOutcome>>,
    preview: Option<PreviewOutcome>,
}

impl VaultPanelState {
    pub(super) fn summary_badge(&self) -> String {
        self.data.as_ref().map_or_else(
            || "Stash".into(),
            |data| format!("{} items in your Stash", data.summary.total_items),
        )
    }

    pub(super) fn has_available_items(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|data| data.summary.available > 0)
    }

    pub(super) fn is_busy(&self) -> bool {
        self.load_rx.is_some()
            || self.migrate_rx.is_some()
            || self.preview_rx.is_some()
            || self.game_rx.is_some()
    }

    fn draw_filter_chips(&mut self, ui: &mut egui::Ui) {
        let mut chips: Vec<(String, fn(&mut Self))> = Vec::new();
        if !self.query.trim().is_empty() {
            chips.push((format!("Search · {}", self.query.trim()), |f| {
                f.query.clear()
            }));
        }
        if let Some(slot) = self.slot {
            let label = BROWSER_SLOTS
                .iter()
                .find(|(value, _)| *value == slot)
                .map_or(slot.name(), |(_, label)| label);
            chips.push((label.into(), |f| f.slot = None));
        }
        if let Some(rarity) = self.rarity {
            chips.push((rarity.label().into(), |f| f.rarity = None));
        }
        if self.stat != 0 {
            chips.push((STAT_FILTERS[self.stat].0.into(), |f| f.stat = 0));
        }
        if let Some(source) = &self.source {
            chips.push((source.clone(), |f| f.source = None));
        }
        if self.mode != Mode::All {
            chips.push((self.mode.label().into(), |f| f.mode = Mode::All));
        }
        if !self.min_level.trim().is_empty() {
            chips.push((format!("Min level {}", self.min_level), |f| {
                f.min_level.clear()
            }));
        }
        if !self.max_level.trim().is_empty() {
            chips.push((format!("Max level {}", self.max_level), |f| {
                f.max_level.clear()
            }));
        }
        if self.equippable {
            chips.push(("Usable by current character".into(), |f| {
                f.equippable = false
            }));
        }
        if self.show_review {
            chips.push(("Needs review".into(), |f| f.show_review = false));
        }
        if !chips.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let clear_all = ui.button("Clear all filters").clicked();
                for (label, clear) in chips {
                    if ui
                        .button(format!("{label} ×"))
                        .on_hover_text(format!("Clear {label} filter"))
                        .clicked()
                        || clear_all
                    {
                        clear(self);
                    }
                }
            });
        }
    }

    pub(super) fn refresh_items(&mut self) {
        self.refresh_pending = true;
        self.preview = None;
    }
}

impl Gui {
    pub(super) fn poll_vault(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.vault.load_rx {
            match rx.try_recv() {
                Ok(Ok(data)) => {
                    self.vault.data = Some(data);
                    self.vault.load_failed = false;
                    self.vault.load_rx = None;
                }
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    self.vault.load_failed = true;
                    self.vault.load_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.vault.migrate_rx {
            match rx.try_recv() {
                Ok(result) => {
                    if result.is_ok() {
                        self.owned_catalog_dirty = true;
                        self.vault.refresh_items();
                    }
                    self.vault.last_migration = Some(result);
                    self.vault.migrate_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.vault.last_migration = Some(Err(()));
                    self.vault.migrate_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.vault.game_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.vault.game_status = Some(result);
                    self.vault.game_rx = None;
                    self.owned_catalog_dirty = true;
                    self.vault.refresh_items();
                }
                Err(TryRecvError::Disconnected) => {
                    self.vault.game_status =
                        Some(Err("The game stash operation stopped unexpectedly.".into()));
                    self.vault.game_rx = None;
                    self.vault.refresh_items();
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.vault.preview_rx {
            match rx.try_recv() {
                Ok(outcome) => {
                    if self.vault.selected_id.as_deref() == Some(outcome.item_id.as_str())
                        && self.vault_preview_is_current(&outcome)
                        && !self.vault.refresh_pending
                        && self.vault.load_rx.is_none()
                    {
                        self.vault.preview = Some(outcome);
                    }
                    self.vault.preview_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.vault.preview_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.vault.load_rx.is_none()
            && self.vault.game_rx.is_none()
            && self.vault.migrate_rx.is_none()
            && (!self.vault.initialized || self.vault.refresh_pending)
        {
            self.vault.initialized = true;
            self.vault.refresh_pending = false;
            self.start_vault_load(ctx);
        }
    }

    fn start_vault_load(&mut self, ctx: &egui::Context) {
        let model = self.app.as_ref().map(|app| app.model_handle());
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.load_rx = Some(rx);
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<VaultSnapshotData> {
                let vault = Vault::open(&default_vault_path()?)?;
                let summary = vault.summary()?;
                let mut items = Vec::new();
                // Load every visible item so filters and sorting apply to the entire stash.
                for state in [
                    ItemState::Available,
                    ItemState::Quarantined,
                    ItemState::GameOwned,
                ] {
                    let mut offset = 0;
                    loop {
                        let page = vault.query_items(&VaultFilter {
                            state: Some(state),
                            limit: Some(1024),
                            offset,
                            ..Default::default()
                        })?;
                        let count = page.len();
                        for item in page {
                            let origin = vault.item_source(&item.item_id)?;
                            let from_game_stash = origin
                                .as_deref()
                                .is_some_and(|id| id.starts_with("game-stash:"));
                            if state == ItemState::GameOwned && !from_game_stash {
                                continue;
                            }
                            let source = if from_game_stash {
                                "Game Stash".into()
                            } else if origin.as_deref() == Some("gdia-local") {
                                "Item Assistant".into()
                            } else if origin.as_deref().is_some_and(|id| id.starts_with("game:")) {
                                "Grim Dawn".into()
                            } else {
                                origin.unwrap_or_else(|| "Vault".into())
                            };
                            let tooltip = vault
                                .replica_lines(&item.item_id)?
                                .into_iter()
                                .filter_map(|(_, text)| text.and_then(clean_tooltip_line))
                                .collect();
                            items.push(browser_item(item, source, tooltip, model.as_deref()));
                        }
                        if count < 1024 {
                            break;
                        }
                        offset += count as u32;
                    }
                }
                Ok(VaultSnapshotData {
                    vault_id: vault.vault_id().to_string(),
                    summary,
                    items,
                    discovered_gdia: discover_crossover_gdia_db()
                        .unwrap_or_default()
                        .into_iter()
                        .next(),
                    game_stashes: discover_game_transfer_stashes().unwrap_or_default(),
                })
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn start_gdia_migration(&mut self, ctx: &egui::Context, source_path: PathBuf) {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.migrate_rx = Some(rx);
        self.vault.last_migration = None;
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<MigrationReport> {
                let mut vault = Vault::open(&default_vault_path()?)?;
                let journal_dir = source_path
                    .parent()
                    .and_then(Path::parent)
                    .map(|root| root.join("itemqueue"))
                    .filter(|dir| dir.is_dir());
                vault.migrate_gdia(&source_path, "gdia-local", journal_dir.as_deref())
            })();
            let _ = tx.send(result.map_err(|_| ()));
            ctx.request_repaint();
        });
    }

    fn start_game_stash_operation(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        outgoing: Option<(String, String)>,
    ) {
        let model = self.app.as_ref().map(|app| app.model_handle());
        let archives = self.item_archives.clone();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.game_rx = Some(rx);
        self.vault.game_status = None;
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<String> {
                let mut vault = Vault::open(default_vault_path()?)?;
                if let Some((id, title)) = outgoing {
                    let mut sizes = HashMap::new();
                    let report = vault.transfer_item_to_game_stash(&id, &path, |record| {
                        *sizes.entry(record.to_owned()).or_insert_with(|| {
                            let record = model.as_ref()?.store.get(record)?;
                            let icon = icons::item_bitmaps(record)
                                .find_map(|bitmap| load_item_icon(&archives, bitmap).ok())?;
                            // Grim Dawn's unscaled inventory art uses 32 pixels per grid cell.
                            Some((
                                icon.width.div_ceil(32) as u32,
                                icon.height.div_ceil(32) as u32,
                            ))
                        })
                    })?;
                    Ok(format!(
                        "{title} sent to tab {}. A backup was saved beside the game stash.",
                        report.tab
                    ))
                } else {
                    let count = vault.import_game_stash(&path)?;
                    Ok(format!(
                        "{count} new game stash items added to the browser. The items stay in Grim Dawn."
                    ))
                }
            })();
            let _ = tx.send(result.map_err(|error| error.to_string()));
            ctx.request_repaint();
        });
    }

    fn game_stash_path(
        &self,
        data: &VaultSnapshotData,
        hardcore: bool,
        mod_name: &str,
    ) -> Option<PathBuf> {
        if let Some(path) = self.vault.stash_override.as_ref() {
            return Some(path.clone());
        }
        let name = if hardcore {
            "transfer.gsh"
        } else {
            "transfer.gst"
        };
        let save = Path::new(&self.save_path);
        let installation = Path::new(&self.game_dir);
        let bottle = installation
            .ancestors()
            .find(|ancestor| ancestor.ends_with("drive_c"));
        let mut candidates: Vec<_> = data
            .game_stashes
            .iter()
            .filter(|path| {
                let matches_name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case(name));
                let directory = path.parent();
                matches_name
                    && if mod_name.is_empty() {
                        !directory.is_some_and(|dir| {
                            dir.parent().is_some_and(|root| root.ends_with("mods"))
                        })
                    } else {
                        directory
                            .and_then(Path::file_name)
                            .and_then(|dir| dir.to_str())
                            .is_some_and(|dir| dir.eq_ignore_ascii_case(mod_name))
                    }
            })
            .map(|path| {
                let score = (
                    path.parent().is_some_and(|root| save.starts_with(root)),
                    bottle.is_some_and(|root| path.starts_with(root)),
                    path.components()
                        .any(|component| component.as_os_str() == "Bottles")
                        && path
                            .ancestors()
                            .any(|root| root.ends_with("Bottles/Steam/drive_c")),
                );
                (score, path)
            })
            .collect();
        candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let (best_score, path) = candidates.first()?;
        if candidates
            .get(1)
            .is_some_and(|(score, _)| score == best_score)
        {
            return None;
        }
        Some((*path).clone())
    }

    fn vault_preview_is_current(&self, outcome: &PreviewOutcome) -> bool {
        self.build.as_ref() == Some(&outcome.context.build)
            && self.difficulty == outcome.context.difficulty
            && self.encounter == outcome.context.encounter
            && self.aggregation == outcome.context.aggregation
    }

    fn start_vault_swap_preview(
        &mut self,
        ctx: &egui::Context,
        vault_id: &str,
        item: &VaultItem,
        slot: Slot,
    ) {
        let Some((app, build)) = self.app.clone().zip(self.build.clone()) else {
            return;
        };
        let owned = vault_item_to_owned_instance(vault_id, item);
        let context = PreviewContext {
            build: build.clone(),
            difficulty: self.difficulty,
            encounter: self.encounter.clone(),
            aggregation: self.aggregation,
        };
        let encounter = if self.encounter.is_empty() {
            "sustained-boss".into()
        } else {
            self.encounter.clone()
        };
        let request = ProductImproveRequest {
            roll_mode: if build.rolls.is_empty() {
                RollMode::Nominal
            } else {
                RollMode::Imported
            },
            build,
            survival: self.survival_config(&encounter),
            selected_encounter: Some(encounter),
            source_metadata: self.source_metadata.clone(),
            ..Default::default()
        };
        let item_id = item.item_id.clone();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.preview_rx = Some(rx);
        self.vault.preview = None;
        std::thread::spawn(move || {
            let result = app
                .preview_change(&request, &ChangeMutation::EquipOwned { slot, item: owned })
                .map_err(|_| ());
            let _ = tx.send(PreviewOutcome {
                context,
                item_id,
                slot,
                result,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn draw_vault(&mut self, ui: &mut egui::Ui, wide: bool) {
        ui.scope(|ui| {
            let visuals = ui.visuals_mut();
            for widgets in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
                &mut visuals.widgets.open,
                &mut visuals.widgets.noninteractive,
            ] {
                widgets.rounding = egui::Rounding::same(3.0);
            }
            self.draw_vault_contents(ui, wide);
        });
    }

    fn draw_vault_contents(&mut self, ui: &mut egui::Ui, wide: bool) {
        let busy = self.vault.is_busy();
        let mode = self
            .source_metadata
            .as_ref()
            .and_then(|source| source.get("hardcore"))
            .and_then(serde_json::Value::as_bool);
        let mod_name = self
            .source_metadata
            .as_ref()
            .and_then(|source| source.get("mod_name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let game_stash = self.vault.data.as_ref().and_then(|data| {
            self.game_stash_path(data, mode.unwrap_or(false), mod_name)
                .or_else(|| {
                    mode.is_none()
                        .then(|| self.game_stash_path(data, true, mod_name))
                        .flatten()
                })
        });
        let gdia = self.vault.gdia_override.clone().or_else(|| {
            self.vault
                .data
                .as_ref()
                .and_then(|data| data.discovered_gdia.clone())
        });
        ui.horizontal_wrapped(|ui| {
            ui.heading("Vault");
            if ui
                .add_enabled(
                    !busy && game_stash.is_some(),
                    workspace::primary_button("Import from Game Stash"),
                )
                .on_hover_text("Add game stash items to the browser. They stay in Grim Dawn.")
                .on_disabled_hover_text(
                    "If your game stash is missing, select it in Folder settings.",
                )
                .clicked()
                && let Some(path) = game_stash.clone()
            {
                self.start_game_stash_operation(ui.ctx(), path, None);
            }
            if ui
                .add_enabled(
                    !busy && gdia.is_some(),
                    egui::Button::new("Import from Item Assistant"),
                )
                .on_disabled_hover_text("Select the Item Assistant database in Folder settings.")
                .clicked()
                && let Some(path) = gdia.clone()
            {
                self.start_gdia_migration(ui.ctx(), path);
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Refresh"))
                .clicked()
            {
                self.vault.refresh_items();
            }
        });
        egui::CollapsingHeader::new("Folder settings").show(ui, |ui| {
            folder_setting(
                ui,
                "Game stash",
                game_stash.as_deref(),
                &mut self.vault.stash_override,
                &["gst", "gsh"],
            );
            folder_setting(
                ui,
                "Item Assistant database",
                gdia.as_deref(),
                &mut self.vault.gdia_override,
                &["db", "sqlite", "sqlite3"],
            );
        });
        if self.vault.game_rx.is_some()
            || self.vault.load_rx.is_some()
            || self.vault.migrate_rx.is_some()
        {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.vault.game_rx.is_some() {
                    "Working with the game stash…"
                } else if self.vault.migrate_rx.is_some() {
                    "Importing items…"
                } else {
                    "Reading the Vault…"
                });
            });
        }
        match &self.vault.game_status {
            Some(Ok(message)) => {
                ui.label(message);
            }
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            None => {}
        }
        match &self.vault.last_migration {
            Some(Ok(report)) => {
                let imported = report.imported_available + report.imported_quarantined;
                ui.label(format!(
                    "{imported} items imported · {} already in your Stash",
                    report.already_migrated
                ));
            }
            Some(Err(())) => {
                ui.colored_label(ui.visuals().error_fg_color, "The Item Assistant database could not be imported. Check the file in Folder settings.");
            }
            None => {}
        }
        if self.vault.load_failed {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "Your Stash could not be read. Try refreshing it.",
            );
        }

        // Temporarily move the snapshot out so the item rows can use the shared icon cache.
        if let Some(data) = self.vault.data.take() {
            self.draw_vault_items(ui, wide, &data);
            self.vault.data = Some(data);
        }
    }

    fn draw_vault_items(&mut self, ui: &mut egui::Ui, wide: bool, data: &VaultSnapshotData) {
        let character_mode = self
            .source_metadata
            .as_ref()
            .and_then(|source| source.get("hardcore"))
            .and_then(serde_json::Value::as_bool);
        let model = self.app.as_ref().map(|app| app.model_handle());
        let build = self.build.as_ref();
        ui.columns(if build.is_some() { 3 } else { 2 }, |columns| {
            vault_metric(
                &mut columns[0],
                "Total Items",
                &data.summary.total_items.to_string(),
            );
            vault_metric(
                &mut columns[1],
                "Softcore / Hardcore",
                &format!("{} / {}", data.summary.softcore, data.summary.hardcore),
            );
            if let Some(build) = build {
                let matches = data
                    .items
                    .iter()
                    .filter(|row| {
                        row.item.state == ItemState::Available
                            && player_mode_matches(row, character_mode)
                            && row
                                .slots
                                .iter()
                                .any(|slot| build.gear.items.contains_key(slot))
                    })
                    .count();
                vault_metric(&mut columns[2], "Fits Your Slots", &matches.to_string());
            }
        });
        ui.add_space(8.0);
        self.draw_stash_filters(ui, data);
        let build = self.build.as_ref();
        let query = self.vault.query.trim().to_lowercase();
        let min_level = self.vault.min_level.trim().parse::<f64>().ok();
        let max_level = self.vault.max_level.trim().parse::<f64>().ok();
        let mut items: Vec<_> = data
            .items
            .iter()
            .filter(|row| {
                let reviewed = row.item.state == ItemState::Quarantined;
                let mode = row.item.descriptor.hardcore.map(Mode::from_hardcore);
                let lvl = row.level.unwrap_or(0.0);
                reviewed == self.vault.show_review
                    && (self.vault.mode == Mode::All || mode == Some(self.vault.mode))
                    && self.vault.slot.is_none_or(|slot| row.slots.contains(&slot))
                    && self.vault.rarity.is_none_or(|rarity| row.rarity == rarity)
                    && self
                        .vault
                        .source
                        .as_ref()
                        .is_none_or(|source| &row.source == source)
                    && min_level.is_none_or(|min| lvl >= min)
                    && max_level.is_none_or(|max| lvl <= max)
                    && (query.is_empty() || row.search_text.contains(&query))
                    && matches_stat(row, self.vault.stat)
                    && (!self.vault.equippable
                        || build.is_none_or(|build| {
                            row.level
                                .is_none_or(|level| level <= f64::from(build.level))
                                && !row.slots.is_empty()
                                && player_mode_matches(row, character_mode)
                        }))
            })
            .collect();
        items.sort_by(|a, b| {
            let order = match self.vault.sort {
                Sort::Name => std::cmp::Ordering::Equal,
                Sort::Level => b.level.unwrap_or(-1.0).total_cmp(&a.level.unwrap_or(-1.0)),
                Sort::Rarity => b.rarity.cmp(&a.rarity),
            };
            order.then_with(|| a.title.cmp(&b.title))
        });
        let has_selected = self
            .vault
            .selected_id
            .as_deref()
            .is_some_and(|id| items.iter().any(|row| row.item.item_id == id));
        if !has_selected {
            self.vault.selected_id = items.first().map(|row| row.item.item_id.clone());
            self.vault.preview = None;
        }
        let mut render = |list: &mut egui::Ui, details: Option<&mut egui::Ui>| {
            if let Some(id) = self.draw_stash_list(list, &items, model.as_deref()) {
                if self.vault.selected_id.as_ref() != Some(&id) {
                    self.vault.selected_id = Some(id);
                    self.vault.preview = None;
                }
            }
            let selected = self
                .vault
                .selected_id
                .as_deref()
                .and_then(|id| items.iter().copied().find(|row| row.item.item_id == id));
            let details = if let Some(details) = details {
                details
            } else {
                list.add_space(8.0);
                list
            };
            self.draw_stash_inspector(details, selected, model.as_deref(), data, character_mode);
        };
        if wide {
            ui.columns(2, |cols| {
                let (left, right) = cols.split_at_mut(1);
                render(&mut left[0], Some(&mut right[0]));
            });
        } else {
            render(ui, None);
        }
    }

    fn draw_stash_filters(&mut self, ui: &mut egui::Ui, data: &VaultSnapshotData) {
        let needs_review = data.summary.quarantined;
        let sources: BTreeSet<_> = data.items.iter().map(|row| row.source.as_str()).collect();
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault.query)
                        .hint_text("Search names or stats…")
                        .desired_width(230.0),
                );
                egui::ComboBox::from_id_salt("stash_slot")
                    .selected_text(self.vault.slot.map_or("All Slots", |slot| {
                        if slot == Slot::Ring1 {
                            "Ring"
                        } else {
                            palette::slot_label(slot)
                        }
                    }))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.vault.slot, None, "All Slots");
                        for &(slot, label) in BROWSER_SLOTS {
                            ui.selectable_value(&mut self.vault.slot, Some(slot), label);
                        }
                    });
                egui::ComboBox::from_id_salt("stash_stat")
                    .selected_text(STAT_FILTERS[self.vault.stat].0)
                    .show_ui(ui, |ui| {
                        for (index, (label, _)) in STAT_FILTERS.iter().enumerate() {
                            ui.selectable_value(&mut self.vault.stat, index, *label);
                        }
                    });
                egui::ComboBox::from_id_salt("stash_source")
                    .selected_text(self.vault.source.as_deref().unwrap_or("All sources"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.vault.source, None, "All sources");
                        for source in sources {
                            ui.selectable_value(
                                &mut self.vault.source,
                                Some(source.into()),
                                source,
                            );
                        }
                    });
                egui::ComboBox::from_id_salt("stash_mode")
                    .selected_text(format!("Mode · {}", self.vault.mode.label()))
                    .show_ui(ui, |ui| {
                        for mode in [Mode::All, Mode::Softcore, Mode::Hardcore] {
                            ui.selectable_value(&mut self.vault.mode, mode, mode.label());
                        }
                    });
                egui::ComboBox::from_id_salt("stash_sort")
                    .selected_text(format!("Sort · {}", self.vault.sort.label()))
                    .show_ui(ui, |ui| {
                        for sort in [Sort::Name, Sort::Level, Sort::Rarity] {
                            ui.selectable_value(&mut self.vault.sort, sort, sort.label());
                        }
                    });
                ui.label(egui::RichText::new("Lvl").small().color(workspace::MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault.min_level)
                        .hint_text("Min")
                        .desired_width(42.0),
                );
                ui.label("–");
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault.max_level)
                        .hint_text("Max")
                        .desired_width(42.0),
                );
            });
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("stash_rarity")
                    .selected_text(
                        self.vault
                            .rarity
                            .map_or("All rarities", palette::Rarity::label),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.vault.rarity, None, "All rarities");
                        for rarity in [
                            palette::Rarity::Set,
                            palette::Rarity::Legendary,
                            palette::Rarity::Epic,
                            palette::Rarity::Rare,
                            palette::Rarity::Magical,
                            palette::Rarity::Common,
                        ] {
                            ui.selectable_value(
                                &mut self.vault.rarity,
                                Some(rarity),
                                egui::RichText::new(rarity.label()).color(rarity.color()),
                            );
                        }
                    });
                if self.build.is_some() {
                    ui.checkbox(&mut self.vault.equippable, "Usable by current character");
                }
                if needs_review > 0 || self.vault.show_review {
                    ui.checkbox(
                        &mut self.vault.show_review,
                        format!("Needs review ({needs_review})"),
                    )
                    .on_hover_text(REVIEW_HELP);
                }
            });
            self.vault.draw_filter_chips(ui);
        });
        ui.add_space(8.0);
    }

    fn draw_stash_list(
        &mut self,
        ui: &mut egui::Ui,
        items: &[&BrowserItem],
        model: Option<&gd_app::LoadedModel>,
    ) -> Option<String> {
        let mut selected = None;
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(format!("{} matching items", items.len()));
            if items.is_empty() {
                ui.label("No items match these filters.");
            }
            let list_height = (ui.available_height() - 48.0).clamp(380.0, 680.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            egui::ScrollArea::vertical()
                .id_salt("stash_items")
                .max_height(list_height)
                .show_rows(ui, 38.0, items.len(), |ui, range| {
                    for row in &items[range] {
                        let active =
                            self.vault.selected_id.as_deref() == Some(row.item.item_id.as_str());
                        ui.push_id(&row.item.item_id, |ui| {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 38.0),
                                egui::Sense::click(),
                            );
                            let fill = if active {
                                workspace::SELECTED
                            } else if response.hovered() {
                                egui::Color32::from_rgb(32, 42, 56)
                            } else {
                                egui::Color32::from_rgb(19, 25, 34)
                            };
                            let stroke = egui::Stroke::new(
                                1.0,
                                if active {
                                    workspace::ACCENT
                                } else if response.hovered() {
                                    workspace::BORDER
                                } else {
                                    egui::Color32::from_rgb(32, 41, 54)
                                },
                            );
                            ui.painter().rect(rect, 3.0, fill, stroke);
                            let inner = rect.shrink2(egui::vec2(8.0, 3.0));
                            ui.allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(inner)
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                |ui| {
                                    if let Some(item) = model.and_then(|m| base_item(m, &row.item))
                                    {
                                        self.draw_item_icon(
                                            ui,
                                            model.expect("item requires model"),
                                            item,
                                            26.0,
                                        );
                                    }
                                    let slot_label = row.slots.first().map_or("", |slot| {
                                        if *slot == Slot::Ring1 {
                                            "Ring"
                                        } else {
                                            palette::slot_label(*slot)
                                        }
                                    });
                                    let meta = match (
                                        row.level.filter(|level| *level > 0.0),
                                        slot_label,
                                    ) {
                                        (Some(lvl), "") => format!("Lvl {lvl:.0}"),
                                        (Some(lvl), s) => format!("Lvl {lvl:.0} · {s}"),
                                        (None, s) => s.to_string(),
                                    };
                                    let meta_width = if meta.is_empty() { 0.0 } else { 112.0 };
                                    let title_width = (ui.available_width() - meta_width).max(60.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(title_width, 26.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&row.title)
                                                        .color(row.rarity.color())
                                                        .strong(),
                                                )
                                                .truncate()
                                                .selectable(false),
                                            );
                                        },
                                    );
                                    if !meta.is_empty() {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(meta)
                                                            .small()
                                                            .color(workspace::MUTED),
                                                    )
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                    }
                                },
                            );
                            let response = response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(&row.title);
                            if response.clicked() {
                                selected = Some(row.item.item_id.clone());
                            }
                        });
                    }
                });
        });
        selected
    }

    fn draw_stash_inspector(
        &mut self,
        ui: &mut egui::Ui,
        row: Option<&BrowserItem>,
        model: Option<&gd_app::LoadedModel>,
        data: &VaultSnapshotData,
        character_mode: Option<bool>,
    ) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(row) = row else { ui.label("Select an item to see its stats and preview a swap."); return };
            let descriptor = &row.item.descriptor;
            ui.horizontal_top(|ui| {
                if let Some((model, item)) = model.and_then(|model| Some((model, base_item(model, &row.item)?))) {
                    self.draw_item_icon(ui, model, item, 44.0);
                }
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(&row.title).size(20.0).strong().color(row.rarity.color()));
                    let mut detail = Vec::new();
                    if let Some(level) = row.level.filter(|level| *level > 0.0) { detail.push(format!("Level {level:.0}")); }
                    detail.push(row.rarity.label().into());
                    if let Some(slot) = row.slots.first() {
                        detail.push(
                            if *slot == Slot::Ring1 {
                                "Ring"
                            } else {
                                palette::slot_label(*slot)
                            }
                            .into(),
                        );
                    }
                    ui.small(detail.join(" · "));
                    if let Some(mode) = descriptor.hardcore {
                        ui.label(egui::RichText::new(Mode::from_hardcore(mode).label()).small()
                            .background_color(workspace::SELECTED).color(workspace::ACCENT));
                    }
                });
            });
            ui.small(&row.source);
            if row.item.state == ItemState::Available {
                let path = descriptor.hardcore.and_then(|hardcore| {
                    self.game_stash_path(data, hardcore, &descriptor.normalized_mod())
                });
                if ui.add_enabled(
                    !self.vault.is_busy() && path.is_some(),
                    workspace::primary_button("Send to Game Stash"),
                )
                    .on_disabled_hover_text("Select a matching transfer.gst or transfer.gsh in Folder settings.")
                    .clicked() && let Some(path) = path
                {
                    self.start_game_stash_operation(ui.ctx(), path,
                        Some((row.item.item_id.clone(), row.title.clone())));
                }
            }
            ui.separator();
            if row.item.state == ItemState::Quarantined {
                ui.colored_label(workspace::ACCENT, "Needs review").on_hover_text(REVIEW_HELP);
            }
            if row.nominal_stats && !row.tooltip.is_empty() {
                ui.small("Base stat values");
            }
            for line in &row.tooltip {
                ui.colored_label(tooltip_color(line), line);
            }
            if row.tooltip.is_empty() {
                ui.small("Game tooltip unavailable for this item.");
            }

            ui.separator();
            if row.item.state == ItemState::GameOwned { return; }
            if self.build.is_none() {
                if ui.link("Load a character to preview swaps").clicked() { self.navigate_to(Page::Character); }
                return;
            }
            if row.item.state != ItemState::Available || row.slots.is_empty() { return; }
            if !player_mode_matches(row, character_mode) {
                ui.small("This item belongs to a different difficulty mode.");
                return;
            }
            if self.build.as_ref().is_some_and(|build| row.level.is_some_and(|level| level > f64::from(build.level))) {
                ui.small("Your character has not reached this item's required level.");
                return;
            }
            let enabled = self.vault.preview_rx.is_none() && self.vault.load_rx.is_none();
            if row.slots.len() == 1 {
                if ui.add_enabled(enabled, workspace::primary_button(&format!("Preview swap on {}", self.character_name))).clicked() {
                    self.start_vault_swap_preview(ui.ctx(), &data.vault_id, &row.item, row.slots[0]);
                }
            } else {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.menu_button(format!("Preview swap on {}", self.character_name), |ui| {
                        for &slot in &row.slots {
                            if ui.button(palette::slot_label(slot)).clicked() {
                                self.start_vault_swap_preview(ui.ctx(), &data.vault_id, &row.item, slot);
                                ui.close_menu();
                            }
                        }
                    });
                });
            }
            if self.vault.preview_rx.is_some() { ui.spinner(); }
            let Some(outcome) = self.vault.preview.as_ref().filter(|outcome|
                outcome.item_id == row.item.item_id && self.vault_preview_is_current(outcome)) else { return };
            let Ok(preview) = &outcome.result else {
                ui.label("This swap could not be previewed. Check that your character can use this item.");
                return;
            };
            let slot = outcome.slot;
            ui.strong(format!("Swap preview · {}", palette::slot_label(slot)));
            ui.columns(5, |cols| {
                for (col, (label, text, value)) in cols.iter_mut().zip([
                    (
                        "DPS",
                        format!("{:+.1}%", preview.practical_dps_delta_pct),
                        preview.practical_dps_delta,
                    ),
                    (
                        "EHP",
                        format!("{:+.0}", preview.ehp_delta),
                        preview.ehp_delta,
                    ),
                    (
                        "Life",
                        format!("{:+.0}", preview.life_delta),
                        preview.life_delta,
                    ),
                    (
                        "OA / DA",
                        format!("{:+.0} / {:+.0}", preview.oa_delta, preview.da_delta),
                        preview.oa_delta + preview.da_delta,
                    ),
                    (
                        "Resists",
                        format!(
                            "{:+.0}%",
                            preview.resist_deficit_before - preview.resist_deficit_after
                        ),
                        preview.resist_deficit_before - preview.resist_deficit_after,
                    ),
                ]) {
                    col.small(label);
                    col.colored_label(
                        palette::delta_color(value),
                        egui::RichText::new(text).strong(),
                    );
                }
            });
            if !preview.is_legal {
                ui.small("Your character cannot equip this item in the selected slot.");
            }
            let draft_ready = self
                .draft
                .as_ref()
                .is_none_or(|draft| Some(&draft.build) == self.build.as_ref());
            if ui
                .add_enabled(
                    preview.is_legal && draft_ready,
                    workspace::primary_button("Equip in Build Draft"),
                )
                .on_disabled_hover_text(if !draft_ready {
                    "Apply or discard your existing draft edits first."
                } else {
                    "This swap is unavailable."
                })
                .clicked()
            {
                self.equip_stash_draft(slot, &row.item);
            }
        });
    }

    fn equip_stash_draft(&mut self, slot: Slot, item: &VaultItem) {
        let Some(mut build) = self.build.clone() else {
            return;
        };
        let d = &item.descriptor;
        for (layer, value) in [
            (ItemLayer::Base, &d.base_record),
            (ItemLayer::Prefix, &d.prefix_record),
            (ItemLayer::Suffix, &d.suffix_record),
            (ItemLayer::Ascended, &d.ascendant_record),
            (ItemLayer::Component, &d.component_record),
            (ItemLayer::Augment, &d.augment_record),
            (ItemLayer::RelicBonus, &d.relic_completion_bonus_record),
        ] {
            set_build_layer(
                &mut build,
                slot,
                layer,
                value.as_deref().filter(|path| !path.is_empty()),
            );
        }
        self.draft = Some(BuildDraft::from_build(build));
        self.navigate_to(Page::Changes);
        self.status = format!(
            "{} swap added to your build draft.",
            palette::slot_label(slot)
        );
    }
}

fn folder_setting(
    ui: &mut egui::Ui,
    label: &str,
    path: Option<&Path>,
    override_path: &mut Option<PathBuf>,
    extensions: &[&str],
) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(label);
        if ui.button("Browse…").clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter(label, extensions)
                .pick_file()
        {
            *override_path = Some(path);
        }
        if override_path.is_some() && ui.button("Use detected path").clicked() {
            *override_path = None;
        }
        if let Some(path) = path {
            ui.small(path.display().to_string());
        }
    });
}

fn base_item<'a>(model: &'a gd_app::LoadedModel, item: &VaultItem) -> Option<&'a Item> {
    let index = model
        .items
        .by_path
        .get(item.descriptor.base_record.as_deref()?)?;
    model.items.items.get(*index as usize)
}

fn player_mode_matches(row: &BrowserItem, character_mode: Option<bool>) -> bool {
    character_mode.is_none_or(|mode| row.item.descriptor.hardcore == Some(mode))
}

fn browser_item(
    item: VaultItem,
    source: String,
    mut tooltip: Vec<String>,
    model: Option<&gd_app::LoadedModel>,
) -> BrowserItem {
    let base = model.and_then(|m| base_item(m, &item));
    let d = &item.descriptor;
    let addons: Vec<_> = model
        .into_iter()
        .flat_map(|model| {
            [
                &d.prefix_record,
                &d.suffix_record,
                &d.component_record,
                &d.augment_record,
                &d.ascendant_record,
            ]
            .into_iter()
            .filter_map(|path| item_for_path(model, path.as_deref()?))
        })
        .collect();
    let title = model
        .zip(base)
        .filter(|_| {
            [d.prefix_record.as_deref(), d.suffix_record.as_deref()]
                .into_iter()
                .flatten()
                .any(|record| !record.is_empty())
        })
        .map(|(model, base)| {
            full_item_name(
                model,
                &base.path,
                d.prefix_record.as_deref(),
                d.suffix_record.as_deref(),
            )
        })
        .or_else(|| {
            item.display_name
                .as_deref()
                .map(strip_game_markup)
                .filter(|name| !name.is_empty() && !name.contains(".dbr"))
        })
        .or_else(|| {
            let model = model?;
            let base = base?;
            Some(full_item_name(
                model,
                &base.path,
                d.prefix_record.as_deref(),
                d.suffix_record.as_deref(),
            ))
        })
        .unwrap_or_else(|| "Unnamed item".into());
    let rarity = base
        .filter(|item| item.set.as_deref().is_some_and(|s| !s.trim().is_empty()))
        .map(|_| palette::Rarity::Set)
        .or_else(|| item.rarity.as_deref().and_then(palette::Rarity::from_label))
        .unwrap_or_else(|| {
            let base_rarity = base.map_or(palette::Rarity::Common, palette::Rarity::for_item);
            addons
                .iter()
                .filter(|item| {
                    d.prefix_record.as_deref() == Some(item.path.as_str())
                        || d.suffix_record.as_deref() == Some(item.path.as_str())
                })
                .map(|item| palette::Rarity::from(item.classification))
                .fold(base_rarity, palette::Rarity::max)
        });
    tooltip.retain(|line| !line.eq_ignore_ascii_case(&title));
    let nominal_stats = tooltip.is_empty();
    if nominal_stats && let Some(model) = model {
        let mut totals = BTreeMap::new();
        let mut skills = BTreeMap::new();
        for entry in base.into_iter().chain(addons.iter().copied()) {
            for &(index, value) in &entry.stats {
                *totals.entry(index).or_insert(0.0) += value;
            }
            for (path, rank) in &entry.skill_bonuses {
                *skills.entry(path).or_insert(0_u32) += u32::from(*rank);
            }
        }
        tooltip.extend(totals.into_iter().filter(|(_, value)| *value != 0.0).map(
            |(index, value)| {
                format!(
                    "{value:+.1} {}",
                    readable_identifier(model.vocab.name(index))
                )
            },
        ));
        tooltip.extend(
            skills.into_iter().map(|(path, rank)| {
                format!("+{rank} to {}", devotion_star_name(&model.store, path))
            }),
        );
    }
    let mut stats = tooltip
        .iter()
        .map(|line| line.to_lowercase())
        .collect::<Vec<_>>();
    if let Some(model) = model {
        for entry in base.into_iter().chain(addons.iter().copied()) {
            stats.extend(entry.stats.iter().map(|(index, _)| {
                let field = model.vocab.name(*index);
                let mut name = readable_identifier(field).to_lowercase();
                if field.starts_with("offensiveLife") && !field.starts_with("offensiveLifeLeech") {
                    name.push_str(" vitality");
                }
                name
            }));
            if !entry.skill_bonuses.is_empty() || !entry.mastery_bonuses.is_empty() {
                stats.push("skill bonus".into());
                stats.extend(entry.skill_bonuses.iter().filter_map(|(path, _)| {
                    model
                        .trees
                        .iter()
                        .flat_map(|tree| &tree.skills)
                        .find(|skill| skill.path == *path)
                        .and_then(|skill| skill.name_tag.as_deref())
                        .and_then(|tag| model.store.display_name(tag))
                        .map(str::to_lowercase)
                }));
            }
        }
    }
    let search_text = std::iter::once(title.to_lowercase())
        .chain(
            addons
                .iter()
                .map(|item| strip_game_markup(&item.name).to_lowercase()),
        )
        .chain(stats.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");
    let slots = base.map_or_else(Vec::new, |item| {
        SLOTS
            .iter()
            .copied()
            .filter(|&slot| item_fills_slot(item, slot))
            .collect()
    });
    let level = item
        .level_requirement
        .or_else(|| base.map(|item| f64::from(item.reqs[0])));
    BrowserItem {
        item,
        title,
        search_text,
        stats,
        source,
        nominal_stats,
        tooltip,
        rarity,
        level,
        slots,
    }
}

fn matches_stat(row: &BrowserItem, stat: usize) -> bool {
    let keywords = STAT_FILTERS[stat].1;
    keywords.is_empty()
        || row
            .stats
            .iter()
            .any(|line| keywords.iter().any(|keyword| line.contains(keyword)))
}

fn clean_tooltip_line(raw: String) -> Option<String> {
    let text = strip_game_markup(&raw);
    let lowered = text.to_ascii_lowercase();
    (!text.is_empty()
        && ![
            "release ctrl",
            "hold ctrl",
            "hide details",
            "show details",
            ".dbr",
        ]
        .iter()
        .any(|fragment| lowered.contains(fragment)))
    .then_some(text)
}

fn tooltip_color(line: &str) -> egui::Color32 {
    let lower = line.to_lowercase();
    if lower.contains("granted skill")
        || lower.contains("skill granted")
        || lower.contains("grants skill")
    {
        return workspace::ACCENT;
    }
    for (kind, keywords) in [
        (palette::DamageKind::Fire, &["fire", "burn"][..]),
        (
            palette::DamageKind::Cold,
            &["cold", "frostburn", "freeze"][..],
        ),
        (
            palette::DamageKind::Lightning,
            &["lightning", "electrocute"][..],
        ),
        (palette::DamageKind::Physical, &["physical", "trauma"][..]),
        (palette::DamageKind::Pierce, &["pierce", "piercing"][..]),
        (palette::DamageKind::Acid, &["acid", "poison"][..]),
        (palette::DamageKind::Vitality, &["vitality"][..]),
        (palette::DamageKind::Aether, &["aether"][..]),
        (palette::DamageKind::Chaos, &["chaos"][..]),
        (palette::DamageKind::Bleeding, &["bleed"][..]),
        (palette::DamageKind::Elemental, &["elemental"][..]),
    ] {
        if keywords.iter().any(|word| lower.contains(word)) {
            return palette::item_stat_color(Some(kind), palette::StatTone::Neutral);
        }
    }
    if lower.contains("resist") || lower.contains("armor") || lower.contains("health") {
        return palette::POSITIVE;
    }
    if lower.contains("offensive ability") || lower.contains("defensive ability") {
        return egui::Color32::from_rgb(135, 205, 255);
    }
    if lower.contains("speed") || lower.contains("skill") {
        return workspace::ACCENT;
    }
    workspace::TEXT
}

fn vault_metric(ui: &mut egui::Ui, label: &str, value: &str) {
    workspace::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.small(label);
        ui.label(egui::RichText::new(value).size(19.0).strong());
    });
}

fn vault_item_to_owned_instance(vault_id: &str, item: &VaultItem) -> OwnedItemInstance {
    let source = InventorySource::Vault {
        vault_id: vault_id.to_string(),
        item_id: item.item_id.clone(),
    };
    let d = &item.descriptor;
    OwnedItemInstance {
        instance_id: source.instance_id(),
        source,
        position: None,
        base_record: d.base_record.clone().unwrap_or_default(),
        prefix_record: d.prefix_record.clone().unwrap_or_default(),
        suffix_record: d.suffix_record.clone().unwrap_or_default(),
        modifier_record: d.modifier_record.clone().unwrap_or_default(),
        transmute_record: d.transmute_record.clone().unwrap_or_default(),
        component_record: d.component_record.clone().unwrap_or_default(),
        relic_completion_bonus_record: d.relic_completion_bonus_record.clone().unwrap_or_default(),
        augment_record: d.augment_record.clone().unwrap_or_default(),
        ascended_affix_record: d.ascendant_record.clone().unwrap_or_default(),
        ascended_affix_2h_record: d.ascendant_2h_record.clone().unwrap_or_default(),
        item_seed: d.item_seed.unwrap_or_default(),
        component_seed: d.component_seed.unwrap_or_default(),
        augment_seed: d.augment_seed.unwrap_or_default(),
        seed_rerolls: d.seed_rerolls.unwrap_or_default(),
        affix_rerolls: d.affix_rerolls.unwrap_or_default(),
        stack_count: d.stack_count.unwrap_or(1),
        is_hardcore: d.hardcore,
        mod_name: Some(d.normalized_mod()),
    }
}
