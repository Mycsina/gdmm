use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use gd_app::workbench::{ChangeMutation, ChangePreview};
use gd_model::inventory::{InventorySource, OwnedItemInstance};
use gd_model::items::{ItemDb, SLOTS, Slot, item_fills_slot};
use gd_stash::{
    ItemState, MigrationReport, Vault, VaultFilter, VaultItem, VaultSummary, default_vault_path,
    discover_crossover_gdia_db, discover_crossover_transfer_stashes,
};

use super::{Gui, Page, ProductImproveRequest, RollMode, egui, strip_game_markup, workspace};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ModeFilter {
    #[default]
    All,
    Softcore,
    Hardcore,
}

struct VaultSnapshotData {
    vault_id: String,
    summary: VaultSummary,
    items: Vec<VaultItem>,
    discovered_gdia: Vec<PathBuf>,
    discovered_stashes: Vec<PathBuf>,
}

struct SelectedDetails {
    item_id: String,
    replica_lines: Vec<String>,
}

struct PreviewOutcome {
    item_id: String,
    slot: Slot,
    result: Result<ChangePreview, String>,
}

pub(super) struct VaultPanelState {
    initialized: bool,
    query: String,
    slot: Option<Slot>,
    mode: ModeFilter,
    show_quarantined: bool,
    filter_dirty: bool,
    data: Option<VaultSnapshotData>,
    load_error: Option<String>,
    load_rx: Option<Receiver<Result<VaultSnapshotData, String>>>,
    migrate_rx: Option<Receiver<Result<MigrationReport, String>>>,
    last_migration: Option<Result<MigrationReport, String>>,
    selected_id: Option<String>,
    selected_details: Option<SelectedDetails>,
    details_rx: Option<Receiver<SelectedDetails>>,
    preview_rx: Option<Receiver<PreviewOutcome>>,
    preview: Option<PreviewOutcome>,
}

impl Default for VaultPanelState {
    fn default() -> Self {
        Self {
            initialized: false,
            query: String::new(),
            slot: None,
            mode: ModeFilter::All,
            show_quarantined: false,
            filter_dirty: false,
            data: None,
            load_error: None,
            load_rx: None,
            migrate_rx: None,
            last_migration: None,
            selected_id: None,
            selected_details: None,
            details_rx: None,
            preview_rx: None,
            preview: None,
        }
    }
}

impl VaultPanelState {
    pub(super) fn summary_badge(&self) -> String {
        let Some(data) = &self.data else {
            return "Native Vault: checking...".into();
        };
        let stash_note = if data.discovered_stashes.is_empty() {
            ""
        } else {
            " · Shared transfer stash detected"
        };
        if data.summary.total_items == 0 {
            if data.discovered_gdia.is_empty() {
                format!("Native Vault: 0 items{stash_note}")
            } else {
                format!(
                    "Native Vault: 0 items (GDIA database detected — import in 03 Vault){stash_note}"
                )
            }
        } else {
            format!(
                "Native Vault: {} available ({} SC / {} HC, {} quarantined){stash_note}",
                data.summary.available,
                data.summary.softcore,
                data.summary.hardcore,
                data.summary.quarantined,
            )
        }
    }

    pub(super) fn has_available_items(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|data| data.summary.available > 0)
    }

    pub(super) fn is_busy(&self) -> bool {
        self.load_rx.is_some()
            || self.migrate_rx.is_some()
            || self.details_rx.is_some()
            || self.preview_rx.is_some()
    }
}

impl Gui {
    pub(super) fn poll_vault(&mut self, ctx: &egui::Context) {
        if !self.vault.initialized {
            self.vault.initialized = true;
            self.start_vault_load(ctx);
        }
        if let Some(rx) = &self.vault.load_rx {
            match rx.try_recv() {
                Ok(Ok(data)) => {
                    self.vault.data = Some(data);
                    self.vault.load_error = None;
                    self.vault.load_rx = None;
                }
                Ok(Err(error)) => {
                    self.vault.load_error = Some(error);
                    self.vault.load_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.vault.load_error = Some("Vault loader stopped unexpectedly.".into());
                    self.vault.load_rx = None;
                }
            }
        }
        if let Some(rx) = &self.vault.migrate_rx {
            match rx.try_recv() {
                Ok(result) => {
                    let ok = result.is_ok();
                    self.vault.last_migration = Some(result);
                    self.vault.migrate_rx = None;
                    if ok {
                        self.owned_catalog_dirty = true;
                        self.start_vault_load(ctx);
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.vault.last_migration = Some(Err("GDIA migration worker stopped.".into()));
                    self.vault.migrate_rx = None;
                }
            }
        }
        if let Some(rx) = &self.vault.details_rx {
            match rx.try_recv() {
                Ok(details) => {
                    if self.vault.selected_id.as_deref() == Some(details.item_id.as_str()) {
                        self.vault.selected_details = Some(details);
                    }
                    self.vault.details_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.vault.details_rx = None;
                }
            }
        }
        if let Some(rx) = &self.vault.preview_rx {
            match rx.try_recv() {
                Ok(outcome) => {
                    if self.vault.selected_id.as_deref() == Some(outcome.item_id.as_str()) {
                        self.vault.preview = Some(outcome);
                    }
                    self.vault.preview_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.vault.preview_rx = None;
                }
            }
        }
        if self.vault.filter_dirty && self.vault.load_rx.is_none() {
            self.vault.filter_dirty = false;
            self.start_vault_load(ctx);
        }
    }

    fn start_vault_load(&mut self, ctx: &egui::Context) {
        if self.vault.load_rx.is_some() {
            return;
        }
        let query = self.vault.query.clone();
        let slot = self.vault.slot;
        let mode = self.vault.mode;
        let show_quarantined = self.vault.show_quarantined;
        let model = self.app.as_ref().map(|app| app.model_handle());
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.load_rx = Some(rx);
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<VaultSnapshotData> {
                let vault_path = default_vault_path()?;
                let vault = Vault::open(&vault_path)?;
                let summary = vault.summary()?;
                let filter = VaultFilter {
                    text: (!query.trim().is_empty()).then_some(query.trim()),
                    hardcore: match mode {
                        ModeFilter::All => None,
                        ModeFilter::Softcore => Some(false),
                        ModeFilter::Hardcore => Some(true),
                    },
                    state: Some(if show_quarantined {
                        ItemState::Quarantined
                    } else {
                        ItemState::Available
                    }),
                    slot: if model.is_some() { slot } else { None },
                    item_db: model.as_deref().map(|m| &m.items),
                    limit: Some(200),
                    offset: 0,
                    ..Default::default()
                };
                let items = vault.query_items(&filter)?;
                Ok(VaultSnapshotData {
                    vault_id: vault.vault_id().to_string(),
                    summary,
                    items,
                    discovered_gdia: discover_crossover_gdia_db().unwrap_or_default(),
                    discovered_stashes: discover_crossover_transfer_stashes().unwrap_or_default(),
                })
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn start_gdia_migration(&mut self, ctx: &egui::Context, source_path: PathBuf) {
        if self.vault.migrate_rx.is_some() {
            return;
        }
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.migrate_rx = Some(rx);
        self.vault.last_migration = None;
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<MigrationReport> {
                let vault_path = default_vault_path()?;
                let mut vault = Vault::open(&vault_path)?;
                let journal_dir = source_path
                    .parent()
                    .and_then(|data| data.parent())
                    .map(|root| root.join("itemqueue"))
                    .filter(|dir| dir.is_dir());
                vault.migrate_gdia(&source_path, "gdia-local", journal_dir.as_deref())
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn select_vault_item(&mut self, ctx: &egui::Context, item_id: String) {
        if self.vault.selected_id.as_deref() == Some(item_id.as_str()) {
            return;
        }
        self.vault.selected_id = Some(item_id.clone());
        self.vault.selected_details = None;
        self.vault.preview = None;
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.vault.details_rx = Some(rx);
        std::thread::spawn(move || {
            let replica_lines = default_vault_path()
                .ok()
                .and_then(|path| Vault::open(path).ok())
                .and_then(|vault| vault.replica_lines(&item_id).ok())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(_, text)| text)
                .collect();
            let _ = tx.send(SelectedDetails {
                item_id,
                replica_lines,
            });
            ctx.request_repaint();
        });
    }

    fn start_vault_swap_preview(
        &mut self,
        ctx: &egui::Context,
        vault_id: &str,
        item: &VaultItem,
        slot: Slot,
    ) {
        let Some(app) = self.app.clone() else {
            return;
        };
        let Some(build) = self.build.clone() else {
            return;
        };
        let owned = vault_item_to_owned_instance(vault_id, item);
        let encounter = if self.encounter.is_empty() {
            "sustained-boss".to_string()
        } else {
            self.encounter.clone()
        };
        let request = ProductImproveRequest {
            build,
            roll_mode: if self.imported_rolls {
                RollMode::Imported
            } else {
                RollMode::Nominal
            },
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
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(PreviewOutcome {
                item_id,
                slot,
                result,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn draw_vault(&mut self, ui: &mut egui::Ui, wide: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("Native Stash Vault")
                    .size(22.0)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(self.vault.load_rx.is_none(), egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.start_vault_load(ui.ctx());
                }
                if ui
                    .add_enabled(
                        self.vault.migrate_rx.is_none(),
                        egui::Button::new("Choose userdata.db…"),
                    )
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("GDIA SQLite database", &["db", "sqlite", "sqlite3"])
                        .pick_file()
                {
                    self.start_gdia_migration(ui.ctx(), path);
                }
                let discovered = self
                    .vault
                    .data
                    .as_ref()
                    .and_then(|d| d.discovered_gdia.first().cloned());
                if let Some(source) = discovered
                    && ui
                        .add_enabled(
                            self.vault.migrate_rx.is_none(),
                            workspace::primary_button("Import from GDIA"),
                        )
                        .on_hover_text(format!(
                            "Losslessly copies items and tooltip lines from {} into gdmm's native SQLite vault. Original GDIA database stays read-only.",
                            source.display()
                        ))
                        .clicked()
                {
                    self.start_gdia_migration(ui.ctx(), source);
                }
            });
        });
        ui.small("Physical-copy inventory managed natively by gdmm. Legacy GDIA databases are imported read-only and never modified.");
        ui.add_space(6.0);

        if self.vault.migrate_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Importing items and tooltips from GDIA (read-only)…");
            });
        }
        if let Some(report) = &self.vault.last_migration {
            match report {
                Ok(r) => {
                    workspace::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.colored_label(
                            egui::Color32::from_rgb(125, 211, 161),
                            format!(
                                "GDIA import complete: {} available, {} quarantined, {} already imported ({} tooltip lines; journal: {})",
                                r.imported_available,
                                r.imported_quarantined,
                                r.already_migrated,
                                r.imported_replica_lines,
                                r.journal_classification
                            ),
                        );
                    });
                }
                Err(error) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        format!("GDIA import failed: {error}"),
                    );
                }
            }
            ui.add_space(4.0);
        }
        if let Some(error) = &self.vault.load_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        let Some(summary) = self.vault.data.as_ref().map(|d| d.summary.clone()) else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Opening native vault…");
            });
            return;
        };

        // Summary KPI strip
        ui.columns(4, |cols| {
            vault_metric(
                &mut cols[0],
                "Available",
                &summary.available.to_string(),
                "Ready for search & swaps",
            );
            vault_metric(
                &mut cols[1],
                "Softcore / Hardcore",
                &format!("{} / {}", summary.softcore, summary.hardcore),
                "Strict scope isolation",
            );
            vault_metric(
                &mut cols[2],
                "Quarantined",
                &summary.quarantined.to_string(),
                "Incomplete or pending review",
            );
            vault_metric(
                &mut cols[3],
                "Transfers",
                &format!("{} active", summary.active_transfers),
                &format!("{} reconciliations", summary.unresolved_reconciliations),
            );
        });
        ui.add_space(8.0);

        // Filter bar
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.label("Search");
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.vault.query)
                            .hint_text("Item name, affix, or tooltip stat…")
                            .desired_width(280.0),
                    )
                    .changed();
                ui.label("Slot");
                let slot_label = self.vault.slot.map(|s| s.name()).unwrap_or("All slots");
                egui::ComboBox::from_id_salt("vault_slot_filter")
                    .selected_text(slot_label)
                    .show_ui(ui, |ui| {
                        changed |= ui
                            .selectable_value(&mut self.vault.slot, None, "All slots")
                            .changed();
                        for &slot in SLOTS {
                            changed |= ui
                                .selectable_value(&mut self.vault.slot, Some(slot), slot.name())
                                .changed();
                        }
                    });
                ui.label("Mode");
                changed |= ui
                    .selectable_value(&mut self.vault.mode, ModeFilter::All, "All")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.vault.mode, ModeFilter::Softcore, "Softcore")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.vault.mode, ModeFilter::Hardcore, "Hardcore")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.vault.show_quarantined, "Show quarantined")
                    .changed();
            });
            if changed {
                self.vault.filter_dirty = true;
            }
        });
        ui.add_space(8.0);

        let vault_id = self
            .vault
            .data
            .as_ref()
            .map(|d| d.vault_id.clone())
            .unwrap_or_default();
        let items = self
            .vault
            .data
            .as_ref()
            .map(|d| d.items.clone())
            .unwrap_or_default();
        let selected_item = self
            .vault
            .selected_id
            .as_deref()
            .and_then(|id| items.iter().find(|it| it.item_id == id))
            .cloned();

        let mut newly_selected = None;
        let mut preview_request: Option<(VaultItem, Slot)> = None;
        let item_db = self.app.as_ref().map(|a| &a.model().items);
        let char_name = self.build.as_ref().map(|_| self.character_name.clone());

        let mut render_list = |ui: &mut egui::Ui| {
            workspace::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(format!("Physical copies ({} shown)", items.len()));
                    if self.vault.load_rx.is_some() {
                        ui.spinner();
                    }
                });
                if items.is_empty() {
                    ui.add_space(6.0);
                    if summary.total_items == 0 {
                        ui.label("Your native vault is empty. Click \"Import from GDIA\" above to copy your items read-only from GD Item Assistant.");
                    } else {
                        ui.label("No items match the current filters.");
                    }
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("vault_item_list")
                    .max_height(430.0)
                    .show(ui, |ui| {
                        for item in &items {
                            let is_selected =
                                self.vault.selected_id.as_deref() == Some(item.item_id.as_str());
                            let name = vault_item_title(item, item_db);
                            let mode = match item.descriptor.hardcore {
                                Some(true) => "HC",
                                Some(false) => "SC",
                                None => "?",
                            };
                            let seed = item
                                .descriptor
                                .item_seed
                                .map(|s| format!("seed {s}"))
                                .unwrap_or_else(|| "no seed".into());
                            let label = format!("{name}  ·  {mode}  ·  {seed}");
                            if ui.selectable_label(is_selected, label).clicked() {
                                newly_selected = Some(item.item_id.clone());
                            }
                        }
                    });
            });
        };

        let mut render_inspector = |ui: &mut egui::Ui| {
            workspace::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong("Selected physical copy");
                let Some(item) = &selected_item else {
                    ui.add_space(6.0);
                    ui.label("Select any item on the left to inspect its exact roll seed, affixes, tooltip lines, and build swap preview.");
                    return;
                };
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(vault_item_title(item, item_db))
                        .size(18.0)
                        .strong(),
                );
                let mode = match item.descriptor.hardcore {
                    Some(true) => "Hardcore",
                    Some(false) => "Softcore",
                    None => "Unknown mode",
                };
                let mod_label = item.descriptor.normalized_mod();
                let mod_display = if mod_label.is_empty() {
                    "Vanilla"
                } else {
                    &mod_label
                };
                ui.small(format!(
                    "{mode} · {mod_display} · state: {} · rev {}",
                    item.state.as_str(),
                    item.revision
                ));
                if let Some(reason) = &item.unresolved_reason {
                    ui.colored_label(
                        egui::Color32::from_rgb(230, 177, 93),
                        format!("Quarantine reason: {reason}"),
                    );
                }
                ui.separator();
                egui::Grid::new("vault_item_meta")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.strong("Base");
                        ui.label(item.descriptor.base_record.as_deref().unwrap_or("—"));
                        ui.end_row();
                        if let Some(prefix) = item.descriptor.prefix_record.as_deref().filter(|s| !s.is_empty()) {
                            ui.strong("Prefix");
                            ui.label(prefix);
                            ui.end_row();
                        }
                        if let Some(suffix) = item.descriptor.suffix_record.as_deref().filter(|s| !s.is_empty()) {
                            ui.strong("Suffix");
                            ui.label(suffix);
                            ui.end_row();
                        }
                        if let Some(comp) = item.descriptor.component_record.as_deref().filter(|s| !s.is_empty()) {
                            ui.strong("Component");
                            ui.label(comp);
                            ui.end_row();
                        }
                        if let Some(aug) = item.descriptor.augment_record.as_deref().filter(|s| !s.is_empty()) {
                            ui.strong("Augment");
                            ui.label(aug);
                            ui.end_row();
                        }
                        ui.strong("Roll seed");
                        ui.label(
                            item.descriptor
                                .item_seed
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| "Unavailable".into()),
                        );
                        ui.end_row();
                        ui.strong("UUID");
                        ui.small(&item.item_id);
                        ui.end_row();
                    });

                if let Some(details) = &self.vault.selected_details
                    && details.item_id == item.item_id
                    && !details.replica_lines.is_empty()
                {
                    ui.separator();
                    ui.strong("Captured game tooltip");
                    for line in &details.replica_lines {
                        ui.label(strip_game_markup(line));
                    }
                }

                // Build-relative swap preview
                if let (Some(char_name), Some(db)) = (&char_name, item_db) {
                    let base = item.descriptor.base_record.as_deref().unwrap_or("");
                    let target_slots = compatible_slots_for_base(db, base);
                    if !target_slots.is_empty() && item.state == ItemState::Available {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            for slot in target_slots {
                                let label = format!("Preview in {} on {char_name}", slot.name());
                                if ui
                                    .add_enabled(
                                        self.vault.preview_rx.is_none(),
                                        workspace::primary_button(&label),
                                    )
                                    .clicked()
                                {
                                    preview_request = Some((item.clone(), slot));
                                }
                            }
                        });
                    }
                } else if char_name.is_none() {
                    ui.separator();
                    if ui.link("Load a character in 01 Character to preview swaps >").clicked() {
                        self.page = Page::Character;
                    }
                }

                if self.vault.preview_rx.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Evaluating exact swap preview…");
                    });
                }
                if let Some(outcome) = &self.vault.preview
                    && outcome.item_id == item.item_id
                {
                    ui.add_space(6.0);
                    match &outcome.result {
                        Ok(p) => {
                            ui.strong(format!("Swap preview ({})", outcome.slot.name()));
                            ui.label(format!(
                                "DPS: {:+.1} ({:+.2}%) · Survival: {:+.1} s · Life: {:+.0} · OA: {:+.0} · DA: {:+.0}",
                                p.practical_dps_delta,
                                p.practical_dps_delta_pct,
                                p.survival_delta,
                                p.life_delta,
                                p.oa_delta,
                                p.da_delta,
                            ));
                            if p.fixes_resist_gap {
                                ui.colored_label(
                                    egui::Color32::from_rgb(125, 211, 161),
                                    "Reduces resistance cap gaps",
                                );
                            }
                            if !p.is_legal {
                                ui.colored_label(
                                    egui::Color32::from_rgb(245, 126, 126),
                                    format!("Legality issues: {}", p.legality_errors.join("; ")),
                                );
                            }
                        }
                        Err(error) => {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    }
                }
            });
        };

        if wide {
            ui.columns(2, |cols| {
                render_list(&mut cols[0]);
                render_inspector(&mut cols[1]);
            });
        } else {
            render_list(ui);
            ui.add_space(8.0);
            render_inspector(ui);
        }

        if let Some(id) = newly_selected {
            self.select_vault_item(ui.ctx(), id);
        }
        if let Some((item, slot)) = preview_request {
            self.start_vault_swap_preview(ui.ctx(), &vault_id, &item, slot);
        }
    }
}

fn vault_metric(ui: &mut egui::Ui, label: &str, value: &str, detail: &str) {
    workspace::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.small(label);
        ui.label(egui::RichText::new(value).size(19.0).strong());
        ui.small(detail);
    });
}

fn vault_item_title(item: &VaultItem, db: Option<&ItemDb>) -> String {
    if let Some(name) = item.display_name.as_deref().filter(|s| !s.is_empty()) {
        return strip_game_markup(name);
    }
    let base = item.descriptor.base_record.as_deref().unwrap_or("");
    if let Some(db) = db
        && let Some(&idx) = db.by_path.get(base)
        && let Some(entry) = db.items.get(idx as usize)
        && !entry.name.is_empty()
    {
        return strip_game_markup(&entry.name);
    }
    base.rsplit('/')
        .next()
        .unwrap_or(base)
        .trim_end_matches(".dbr")
        .to_string()
}

fn compatible_slots_for_base(db: &ItemDb, base_record: &str) -> Vec<Slot> {
    let Some(&idx) = db.by_path.get(base_record) else {
        return Vec::new();
    };
    let Some(item) = db.items.get(idx as usize) else {
        return Vec::new();
    };
    SLOTS
        .iter()
        .copied()
        .filter(|&slot| item_fills_slot(item, slot))
        .collect()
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
