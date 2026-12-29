use super::{
    Application, Gui, OwnedCatalogKey, Page, ProductImproveRequest, RollMode, SLOTS, Slot, egui,
    load_owned_inventory, owned_catalog_stamp, palette, workspace,
};
use gd_app::workbench::{
    AddonUpgradeScan, AttributeValue, BuildDiagnostics, CalcsBreakdown, CalcsLine, ChangePreview,
    ConversionScope, DEFENSE_DAMAGE_TYPES, DamageConversion, DamageWalkthrough,
    DefensiveDiagnostics, ResistanceGap, ResistanceReduction, SkillPointScan, SlotUpgradeScan,
    StatWeightsReport, WorkbenchCoreDiagnostics,
};
use gd_model::{damage, items::ItemDb};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

type JobResult<T> = Result<T, String>;

struct Pending<T> {
    revision: u64,
    receiver: Receiver<JobResult<T>>,
}

struct RevisionJob<K, T> {
    key: Option<K>,
    revision: u64,
    pending: Option<Pending<T>>,
    result: Option<JobResult<T>>,
}

impl<K, T> Default for RevisionJob<K, T> {
    fn default() -> Self {
        Self {
            key: None,
            revision: 0,
            pending: None,
            result: None,
        }
    }
}

impl<K: PartialEq, T: Send + 'static> RevisionJob<K, T> {
    fn set_key(&mut self, key: Option<K>) {
        if self.key != key {
            self.key = key;
            self.invalidate();
        }
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.result = None;
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) {
        debug_assert!(self.pending.is_none());
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("workbench".into())
            .spawn(move || {
                let _ = sender.send(work().map_err(|error| format!("{error:#}")));
                ctx.request_repaint();
            });
        self.result = None;
        match spawn {
            Ok(_) => {
                self.pending = Some(Pending {
                    revision: self.revision,
                    receiver,
                })
            }
            Err(error) => {
                self.result = Some(Err(format!("Could not start background work: {error}")))
            }
        }
    }

    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        let result = match pending.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("Background work stopped before returning a result.".into())
            }
        };
        if pending.revision == self.revision {
            self.result = Some(result);
        }
        // Keep stale work in flight until it finishes so rapid edits cannot
        // start an unbounded number of evaluator threads.
        self.pending = None;
    }

    fn current_job_running(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.revision == self.revision)
    }
}

#[derive(Clone, PartialEq)]
struct DiagnosticsKey {
    build_revision: u64,
    inspected_save: Option<(String, String)>,
    main_skill: String,
    roll_mode: RollMode,
    encounter: String,
    difficulty: usize,
    aggregation: usize,
}

#[derive(Clone, PartialEq)]
struct ScanKey {
    diagnostics: DiagnosticsKey,
    slot: Slot,
    source: ScanSource,
}

#[derive(Clone, PartialEq)]
enum ScanSource {
    Owned(Box<OwnedCatalogKey>),
    Addons,
}

enum ScanResult {
    Owned(SlotUpgradeScan),
    Addons(AddonUpgradeScan),
}

struct LabAnalysis {
    attributes: JobResult<Vec<AttributeValue>>,
    weights: JobResult<StatWeightsReport>,
    skills: JobResult<SkillPointScan>,
}

#[derive(Default, PartialEq)]
enum Tab {
    #[default]
    Lab,
    Calcs,
}

pub(super) struct DiagnosticsLifecycle {
    build_revision: u64,
    inspected_action: Option<String>,
    diagnostics: RevisionJob<DiagnosticsKey, Arc<WorkbenchCoreDiagnostics>>,
    analysis: RevisionJob<DiagnosticsKey, LabAnalysis>,
    scan: RevisionJob<ScanKey, ScanResult>,
    slot: Slot,
    tab: Tab,
    stage: Option<LedgerStage>,
    ledger_query: String,
}

impl Default for DiagnosticsLifecycle {
    fn default() -> Self {
        Self {
            build_revision: 0,
            inspected_action: None,
            diagnostics: RevisionJob::default(),
            analysis: RevisionJob::default(),
            scan: RevisionJob::default(),
            slot: Slot::Head,
            tab: Tab::default(),
            stage: None,
            ledger_query: String::new(),
        }
    }
}

impl DiagnosticsLifecycle {
    pub(super) fn build_changed(&mut self) {
        self.build_revision = self.build_revision.wrapping_add(1);
        self.inspected_action = None;
        self.diagnostics.set_key(None);
        self.analysis.set_key(None);
        self.scan.set_key(None);
    }

    pub(super) fn is_busy(&self) -> bool {
        self.diagnostics.pending.is_some()
            || self.analysis.pending.is_some()
            || self.scan.pending.is_some()
    }
}

impl Gui {
    pub(super) fn workbench_save(&self) -> Option<&super::ImportedCharacter> {
        self.inspection
            .as_ref()
            .filter(|save| save.save_path == self.save_path.trim())
    }

    fn workbench_key(&self) -> Option<DiagnosticsKey> {
        self.app.as_ref()?;
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            return None;
        }
        let inspected = self.workbench_save().and_then(|save| {
            let path = self.workbench.inspected_action.as_ref().or_else(|| {
                self.selected_main_skill
                    .as_ref()
                    .filter(|_| self.build.is_none())
            })?;
            save.main_skills
                .iter()
                .find(|choice| &choice.path == path)
                .map(|choice| (save, &choice.path))
        });
        let (inspected_save, main_skill, imported_rolls) = match inspected {
            Some((save, path)) => (
                Some((save.save_path.clone(), save.save_fingerprint.clone())),
                path.clone(),
                !save.build.rolls.is_empty(),
            ),
            None => {
                let build = self.build.as_ref()?;
                (None, build.main_skill.clone()?, !build.rolls.is_empty())
            }
        };
        Some(DiagnosticsKey {
            build_revision: self.workbench.build_revision,
            inspected_save,
            main_skill,
            roll_mode: if imported_rolls {
                RollMode::Imported
            } else {
                RollMode::Nominal
            },
            encounter: if self.encounter.is_empty() {
                "sustained-boss".into()
            } else {
                self.encounter.clone()
            },
            difficulty: self.difficulty,
            aggregation: self.aggregation,
        })
    }

    fn workbench_request(
        &self,
        key: &DiagnosticsKey,
    ) -> Option<(std::sync::Arc<Application>, ProductImproveRequest)> {
        let (mut build, source_metadata) = if key.inspected_save.is_some() {
            let save = self.workbench_save()?;
            (save.build.clone(), Some(save.source_metadata.clone()))
        } else {
            (self.build.clone()?, self.source_metadata.clone())
        };
        build.main_skill = Some(key.main_skill.clone());
        Some((
            self.app.clone()?,
            ProductImproveRequest {
                build,
                roll_mode: key.roll_mode,
                survival: self.survival_config(&key.encounter),
                selected_encounter: Some(key.encounter.clone()),
                source_metadata,
                ..Default::default()
            },
        ))
    }

    fn workbench_inventory(&self) -> Option<OwnedCatalogKey> {
        let inventory = self.current_owned_catalog_key();
        let configured = self.vault.has_available_items()
            || [
                &inventory.player_path,
                &inventory.transfer_path,
                &inventory.gdia_path,
                &inventory.envelope_path,
            ]
            .into_iter()
            .any(|path| !path.is_empty());
        configured.then_some(inventory)
    }

    pub(super) fn refresh_workbench(&mut self, ctx: &egui::Context) {
        let key = self.workbench_key();
        let scan_key = self
            .workbench
            .scan
            .key
            .as_ref()
            .filter(|scan| {
                key.as_ref() == Some(&scan.diagnostics)
                    && self.workbench.slot == scan.slot
                    && match &scan.source {
                        ScanSource::Owned(inventory) => {
                            self.workbench_inventory().as_ref() == Some(inventory.as_ref())
                        }
                        ScanSource::Addons => true,
                    }
            })
            .cloned();
        let panel = &mut self.workbench;
        panel.scan.set_key(scan_key);
        panel.scan.poll();
        panel.diagnostics.set_key(key.clone());
        panel.diagnostics.poll();
        panel.analysis.set_key(key.clone());
        panel.analysis.poll();

        if self.page != Page::Workbench {
            return;
        }
        let Some(key) = &key else { return };
        // A stale analysis can finish while the new build's core loads.
        if panel.diagnostics.pending.is_none()
            && panel.diagnostics.result.is_none()
            && let Some((app, request)) = self.workbench_request(key)
        {
            self.workbench.diagnostics.start(ctx, move || {
                app.diagnose_workbench_core(&request, 25.0).map(Arc::new)
            });
        } else if let Some(Ok(core)) = &self.workbench.diagnostics.result
            && self.workbench.analysis.pending.is_none()
            && self.workbench.analysis.result.is_none()
            && let Some((app, request)) = self.workbench_request(key)
        {
            let core = Arc::clone(core);
            self.workbench.analysis.start(ctx, move || {
                let attributes = app
                    .workbench_attribute_values(&request, &core)
                    .map_err(|error| format!("{error:#}"));
                let weights = app
                    .workbench_stat_weights(&request, &core)
                    .map_err(|error| format!("{error:#}"));
                let skills = app
                    .scan_skill_point_upgrades(&request, 10)
                    .map_err(|error| format!("{error:#}"));
                Ok(LabAnalysis {
                    attributes,
                    weights,
                    skills,
                })
            });
        }
    }

    fn draw_inspected_action_choice(&mut self, ui: &mut egui::Ui) {
        let Some((save, app)) = self.workbench_save().zip(self.app.as_ref()) else {
            return;
        };
        let model = app.model();
        let choices = save
            .main_skills
            .iter()
            .filter(|choice| {
                choice.hard_rank > 0
                    && choice.unavailable_reason.is_some()
                    && model
                        .trees
                        .iter()
                        .filter(|tree| save.build.classes.contains(&tree.id))
                        .flat_map(|tree| &tree.skills)
                        .find(|skill| skill.path == choice.path)
                        .is_some_and(|skill| {
                            gd_app::parser::is_unmodeled_action(gd_model::skills::main_action_role(
                                skill,
                                &model.vocab,
                                choice.effective_rank,
                            ))
                        })
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            return;
        }
        let mut selected = self.workbench.inspected_action.clone();
        let label = choices
            .iter()
            .find(|choice| Some(choice.path.as_str()) == selected.as_deref())
            .map_or("Select an action", |choice| choice.name.as_str());
        ui.horizontal(|ui| {
            ui.label(format!("Inspect {} in the Lab", save.character_name));
            egui::ComboBox::from_id_salt("workbench_inspected_action")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, None, "Selected main attack");
                    for choice in choices {
                        ui.selectable_value(&mut selected, Some(choice.path.clone()), &choice.name);
                    }
                });
        });
        self.workbench.inspected_action = selected;
    }

    pub(super) fn draw_workbench(&mut self, ui: &mut egui::Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 8.0);
            let widgets = &mut ui.visuals_mut().widgets;
            for widget in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.open,
                &mut widgets.noninteractive,
            ] {
                widget.rounding = egui::Rounding::same(4.0);
            }
            self.draw_workbench_content(ui);
        });
    }

    fn draw_workbench_content(&mut self, ui: &mut egui::Ui) {
        let title = self.workbench.diagnostics.key.as_ref().and_then(|key| {
            let inspected = key
                .inspected_save
                .as_ref()
                .and_then(|_| self.workbench_save());
            let (name, level) = if let Some(save) = inspected {
                (save.character_name.as_str(), save.build.level)
            } else {
                (self.character_name.as_str(), self.build.as_ref()?.level)
            };
            let skill = self
                .localized_effect_name(&key.main_skill)
                .or_else(|| {
                    inspected?
                        .main_skills
                        .iter()
                        .find(|choice| choice.path == key.main_skill)
                        .map(|choice| choice.name.clone())
                })
                .filter(|name| !name.to_ascii_lowercase().contains(".dbr"))
                .unwrap_or_else(|| "Main attack".into());
            Some(format!(
                "{name} · lvl {level} · {}",
                super::strip_game_markup(&skill)
            ))
        });
        ui.horizontal_wrapped(|ui| {
            ui.heading(title.as_deref().unwrap_or("Lab & Calcs"));
            ui.selectable_value(&mut self.workbench.tab, Tab::Lab, "Lab");
            ui.selectable_value(&mut self.workbench.tab, Tab::Calcs, "Calcs");
            ui.horizontal(|ui| {
                ui.label("Difficulty");
                self.draw_difficulty_choice(ui);
            });
            if ui.button("Open Optimize").clicked() {
                self.open_workspace_page(Page::Search);
            }
        });
        self.draw_inspected_action_choice(ui);
        self.refresh_workbench(ui.ctx());

        let Some(key) = &self.workbench.diagnostics.key else {
            ui.label("Inspect a character save or apply a build with an available main attack.");
            return;
        };
        let rolls = if key.roll_mode == RollMode::Imported {
            "Using your saved item bonuses"
        } else {
            "Using default item bonuses"
        };
        let inventory = self.workbench_inventory();
        let Some(result) = &self.workbench.diagnostics.result else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Evaluating the current build…");
            });
            return;
        };
        let report = match result {
            Ok(report) => report,
            Err(_) => {
                ui.colored_label(
                    RED,
                    "Couldn’t calculate this build. Check your main attack and gear.",
                );
                if ui.button("Try again").clicked() {
                    self.workbench.diagnostics.invalidate();
                    self.workbench.analysis.invalidate();
                }
                return;
            }
        };
        let diagnostics = &report.build;
        let mut scan_action = None;
        match self.workbench.tab {
            Tab::Lab => {
                ui.small(rolls);
                draw_headline_metrics(ui, diagnostics);
                draw_confidence(ui, diagnostics);
                let left = |ui: &mut egui::Ui| {
                    draw_resistances(ui, diagnostics);
                    draw_defenses(ui, diagnostics);
                };
                let right = |ui: &mut egui::Ui| match &self.workbench.analysis.result {
                    Some(Ok(analysis)) => {
                        match &analysis.attributes {
                            Ok(values) => draw_attribute_values(ui, values),
                            Err(_) => card(ui, "Attribute Value", |ui| {
                                ui.label("Couldn’t estimate attribute changes for this build.");
                            }),
                        }
                        draw_stat_weights(ui, diagnostics, &analysis.weights);
                        draw_skill_power(ui, &analysis.skills);
                    }
                    Some(Err(_)) => {
                        ui.label("Couldn’t calculate build change estimates.");
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Estimating attribute, stat, and skill changes…");
                        });
                    }
                };
                if ui.available_width() >= 680.0 {
                    ui.columns(2, |columns| {
                        left(&mut columns[0]);
                        right(&mut columns[1]);
                    });
                } else {
                    left(ui);
                    right(ui);
                }
                scan_action = draw_slot_scan(
                    ui,
                    &mut self.workbench.slot,
                    &mut self.workbench.scan,
                    inventory.is_some(),
                    self.app.as_ref().map(|app| &app.model().items),
                );
            }
            Tab::Calcs => {
                ui.small(rolls);
                draw_confidence(ui, diagnostics);
                let mut names = BTreeMap::new();
                // Resolve each distinct record once while rendering and filtering the ledger.
                let mut display_name = |record: &str| {
                    names
                        .entry(record.to_string())
                        .or_insert_with(|| {
                            self.app
                                .as_ref()
                                .and_then(|app| app.model().items.sets.get(record))
                                .map(|set| set.name.clone())
                                .or_else(|| self.localized_effect_name(record))
                                .filter(|name| !name.to_ascii_lowercase().contains(".dbr"))
                                .map_or_else(String::new, |name| super::strip_game_markup(&name))
                        })
                        .clone()
                };
                // The ledger controls are the only mutable state during this render.
                let mut stage = self.workbench.stage;
                let mut query = self.workbench.ledger_query.clone();
                draw_calcs(
                    ui,
                    diagnostics,
                    report.damage_walkthrough.as_ref(),
                    &mut stage,
                    &mut query,
                    &mut display_name,
                );
                self.workbench.stage = stage;
                self.workbench.ledger_query = query;
            }
        }

        match scan_action {
            Some(SlotScanAction::ScanOwned) => {
                if let Some(inventory) = inventory {
                    self.start_slot_scan(ui.ctx(), ScanSource::Owned(Box::new(inventory)));
                }
            }
            Some(SlotScanAction::ScanAddons) => self.start_slot_scan(ui.ctx(), ScanSource::Addons),
            Some(SlotScanAction::ConfigureSources) => self.open_workspace_page(Page::Changes),
            None => {}
        }
    }

    fn start_slot_scan(&mut self, ctx: &egui::Context, source: ScanSource) {
        let Some(diagnostics) = self.workbench.diagnostics.key.clone() else {
            return;
        };
        let Some((app, request)) = self.workbench_request(&diagnostics) else {
            return;
        };
        let key = ScanKey {
            diagnostics,
            slot: self.workbench.slot,
            source,
        };
        self.workbench.scan.set_key(Some(key.clone()));
        self.workbench.scan.start(ctx, move || match key.source {
            ScanSource::Owned(inventory) => {
                let stamp = owned_catalog_stamp(&inventory)?;
                let rows = load_owned_inventory(app.model(), &inventory)?;
                let result = app.scan_owned_slot_upgrades(&request, key.slot, &rows, 10)?;
                anyhow::ensure!(
                    stamp == owned_catalog_stamp(&inventory)?,
                    "Owned inventory changed during the scan. Scan this slot again."
                );
                Ok(ScanResult::Owned(result))
            }
            ScanSource::Addons => app
                .scan_addon_upgrades(&request, key.slot, 10)
                .map(ScanResult::Addons),
        });
    }
}

enum SlotScanAction {
    ScanOwned,
    ScanAddons,
    ConfigureSources,
}

fn draw_slot_scan(
    ui: &mut egui::Ui,
    selected_slot: &mut Slot,
    scan: &mut RevisionJob<ScanKey, ScanResult>,
    inventory_configured: bool,
    items: Option<&ItemDb>,
) -> Option<SlotScanAction> {
    let mut action = None;
    egui::CollapsingHeader::new(egui::RichText::new("Slot Upgrades").strong()).show(ui, |ui| {
        let mut slot = *selected_slot;
        ui.horizontal_wrapped(|ui| {
            ui.label("Equipment slot");
            egui::ComboBox::from_id_salt("workbench_slot")
                .selected_text(palette::slot_label(slot))
                .show_ui(ui, |ui| {
                    for &candidate in SLOTS {
                        ui.selectable_value(&mut slot, candidate, palette::slot_label(candidate));
                    }
                });
        });
        if slot != *selected_slot {
            *selected_slot = slot;
            scan.set_key(None);
        }
        let ready = scan.pending.is_none();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    ready && inventory_configured,
                    egui::Button::new("Scan owned upgrades"),
                )
                .on_disabled_hover_text(if inventory_configured {
                    "Wait for the current scan to finish."
                } else {
                    "Add your stash or character save first."
                })
                .clicked()
            {
                action = Some(SlotScanAction::ScanOwned);
            }
            if ui
                .add_enabled(ready, egui::Button::new("Scan components & augments"))
                .on_disabled_hover_text("Wait for the current scan to finish.")
                .clicked()
            {
                action = Some(SlotScanAction::ScanAddons);
            }
        });
        if !inventory_configured {
            ui.small("Add a character save, stash, or inventory export to check your gear.");
            if ui.link("Change item sources in Build & Gear >").clicked() {
                action = Some(SlotScanAction::ConfigureSources);
            }
        }
        if scan.current_job_running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match scan.key.as_ref().map(|key| &key.source) {
                    Some(ScanSource::Addons) => "Evaluating components & augments…",
                    _ => "Checking your items…",
                });
                if ui.button("Cancel scan").clicked() {
                    scan.invalidate();
                }
            });
        } else if scan.pending.is_some() {
            ui.small("Finishing the previous scan…");
        }
        match &scan.result {
            Some(Ok(ScanResult::Owned(result))) => draw_scan_result(ui, result, items),
            Some(Ok(ScanResult::Addons(result))) => draw_addon_scan_result(ui, result),
            Some(Err(_)) => {
                ui.colored_label(
                    RED,
                    "Couldn’t check upgrades. Check your item sources and try again.",
                );
            }
            None => {}
        }
    });
    action
}

const AMBER: egui::Color32 = palette::WARNING;
const RED: egui::Color32 = palette::NEGATIVE;
const GREEN: egui::Color32 = palette::POSITIVE;

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    workspace::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.heading(title);
        body(ui);
    });
}

fn draw_headline_metrics(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    ui.columns(2, |columns| {
        for (index, (title, value, color)) in [
            (
                "Practical DPS",
                diagnostics.practical_dps as f64,
                workspace::ACCENT,
            ),
            (
                "Effective Hit Pool",
                diagnostics.defense_breakdown.ehp_reference,
                GREEN,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            workspace::card_frame().show(&mut columns[index], |ui| {
                ui.set_width(ui.available_width());
                ui.small(title);
                ui.label(
                    egui::RichText::new(format!("{value:.1}"))
                        .size(22.0)
                        .strong()
                        .color(color),
                );
            });
        }
    });
}

fn resistance_summary(gaps: &[ResistanceGap]) -> (egui::Color32, String, String) {
    let Some(worst) = gaps.iter().max_by(|a, b| {
        a.cap_deficit
            .total_cmp(&b.cap_deficit)
            .then_with(|| a.overcap_deficit.total_cmp(&b.overcap_deficit))
    }) else {
        return (workspace::MUTED, "Unavailable".into(), String::new());
    };
    let damage = damage_label(&worst.damage_type);
    if worst.cap_deficit > 0.0 {
        let count = gaps.iter().filter(|gap| gap.cap_deficit > 0.0).count();
        (
            RED,
            format!("{count} below cap"),
            format!("Worst · {damage}, {:.1} pp short", worst.cap_deficit),
        )
    } else if worst.overcap_deficit > 0.0 {
        let count = gaps.iter().filter(|gap| gap.overcap_deficit > 0.0).count();
        (
            AMBER,
            "All capped".into(),
            format!("{count} below +{:.0}", worst.overcap_target),
        )
    } else {
        (
            GREEN,
            "All overcapped".into(),
            format!("+{:.0} target met", worst.overcap_target),
        )
    }
}

fn energy_status(defenses: &DefensiveDiagnostics) -> (egui::Color32, String) {
    if defenses.energy_sustained_feasible {
        (GREEN, "Sustainable".into())
    } else if defenses.energy_net_deficit_per_sec.is_finite()
        && defenses.energy_net_deficit_per_sec > 0.0
    {
        (
            AMBER,
            format!("Drains {:.1}/s", defenses.energy_net_deficit_per_sec),
        )
    } else {
        (AMBER, "Unsustainable".into())
    }
}

fn draw_confidence(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let confidence = &diagnostics.confidence;
    let incomplete = confidence.blocks_dps_ranking || !confidence.unsupported_effects.is_empty();
    let estimated =
        confidence.absolute_label == "approximate" || confidence.relative_label == "approximate";
    let build_issues = diagnostics.legality_errors.len();
    if !incomplete && !estimated && build_issues == 0 {
        return;
    }
    workspace::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.colored_label(AMBER, egui::RichText::new("Build notes").strong());
        if incomplete {
            ui.label("The DPS shown leaves out some skill or item effects. DPS ranking is unavailable for this build.");
        } else if estimated {
            ui.label("DPS is an estimate. Some effects may behave differently in combat.");
        }
        if build_issues > 0 {
            ui.label(format!("{build_issues} build issue(s). Check your gear requirements and spent points in Build & Gear."));
        }
    });
}

fn damage_label(field: &str) -> &str {
    match field {
        "Life" => "Vitality",
        "Poison" => "Poison & Acid",
        _ => field,
    }
}

fn resistance_status(gap: &ResistanceGap) -> (egui::Color32, String) {
    if gap.cap_deficit > 0.0 {
        (RED, format!("{:.1} pp to cap", gap.cap_deficit))
    } else if gap.overcap_deficit > 0.0 {
        (AMBER, format!("{:.1} pp to target", gap.overcap_deficit))
    } else {
        (GREEN, "Target met".into())
    }
}

fn draw_resistances(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    card(ui, "Resistances", |ui| {
        let (color, summary, detail) = resistance_summary(&diagnostics.resistance_gaps);
        ui.colored_label(color, egui::RichText::new(summary).strong())
            .on_hover_text(detail);
        ui.small(format!(
            "{} · +25 percentage points over cap target",
            diagnostics.difficulty
        ));
        egui::Grid::new("workbench_resistances")
            .num_columns(4)
            .spacing([6.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for header in ["Type", "Sheet", "Overcap", "Status"] {
                    ui.strong(header);
                }
                ui.end_row();
                for gap in &diagnostics.resistance_gaps {
                    let (color, status) = resistance_status(gap);
                    let name = damage_label(&gap.damage_type);
                    let type_color = palette::damage_color(name);
                    ui.colored_label(type_color, name);
                    ui.colored_label(
                        if gap.cap_deficit > 0.0 { RED } else { GREEN },
                        format!("{:.1}%", gap.displayed),
                    );
                    let overcap_color = if gap.overcap_deficit == 0.0 {
                        GREEN
                    } else if gap.overcap < 0.0 {
                        RED
                    } else {
                        AMBER
                    };
                    ui.colored_label(overcap_color, format!("{:+.1}%", gap.overcap))
                        .on_hover_text(format!(
                            "{:.1}% resistance before capping",
                            gap.effective_uncapped
                        ));
                    ui.colored_label(color, status);
                    ui.end_row();
                }
            });
    });
}

fn energy_time(seconds: f32, infinite_label: &str) -> String {
    if seconds == f32::INFINITY {
        infinite_label.to_string()
    } else if seconds.is_finite() {
        format!("{seconds:.1} s")
    } else {
        "Unavailable".into()
    }
}

fn draw_defenses(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let defenses = &diagnostics.defenses;
    let breakdown = &diagnostics.defense_breakdown;
    card(ui, "Defenses", |ui| {
        let (energy_color, energy) = energy_status(defenses);
        egui::Grid::new("workbench_defenses")
            .num_columns(2)
            .spacing([16.0, 5.0])
            .striped(true)
            .show(ui, |ui| {
                for (label, value, color) in [
                    (
                        "Effective Hit Pool (EHP)",
                        format!("{:.0}", breakdown.ehp_reference),
                        GREEN,
                    ),
                    (
                        "Life",
                        format!("{:.0}", defenses.life),
                        palette::damage_color("Vitality"),
                    ),
                    (
                        "Life Recovery / s",
                        format!(
                            "{:.0}/s  ({:.0} regen + {:.0} leech)",
                            breakdown.total_recovery_per_sec,
                            breakdown.life_regen_per_sec,
                            breakdown.leech_per_sec
                        ),
                        if breakdown.total_recovery_per_sec > 0.0 {
                            GREEN
                        } else {
                            workspace::MUTED
                        },
                    ),
                    (
                        "Offensive Ability (OA)",
                        format!("{:.0}", defenses.oa),
                        workspace::TEXT,
                    ),
                    (
                        "Defensive Ability (DA)",
                        format!("{:.0}", defenses.da),
                        workspace::TEXT,
                    ),
                    (
                        "Armor & Absorption",
                        format!("{:.0} · {:.0}%", defenses.armor, defenses.absorption),
                        if defenses.absorption_gap > 0.0 {
                            AMBER
                        } else {
                            GREEN
                        },
                    ),
                    ("Energy Sustain", energy, energy_color),
                ] {
                    ui.label(label);
                    ui.colored_label(color, egui::RichText::new(value).strong());
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        ui.separator();
        ui.strong("Max Hit Taken by Damage Type");
        ui.small("Largest single hit survived at full life without temporary buffs or shields. Physical includes your average armor.");
        let max_finite = breakdown
            .max_hit_by_type
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold(1.0f64, f64::max);
        let bar_width = (ui.available_width() - 206.0).clamp(20.0, 180.0);
        egui::Grid::new("workbench_one_shot")
            .num_columns(3)
            .spacing([10.0, 5.0])
            .striped(true)
            .show(ui, |ui| {
                for (&ty, threshold) in
                    DEFENSE_DAMAGE_TYPES.iter().zip(breakdown.max_hit_by_type)
                {
                    let name = damage_label(damage::type_name(ty));
                    let color = palette::damage_color(name);
                    ui.colored_label(color, name);
                    let fraction = if threshold.is_finite() {
                        (threshold / max_finite).clamp(0.0, 1.0) as f32
                    } else {
                        1.0
                    };
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(bar_width)
                            .desired_height(6.0)
                            .fill(color),
                    );
                    if !threshold.is_finite() {
                        ui.colored_label(color, "Immune");
                    } else if threshold <= f64::from(defenses.life) {
                        ui.colored_label(RED, format!("{threshold:.0} · Low"))
                            .on_hover_text(
                                "This damage type can one-shot you with a hit at or below your maximum life.",
                            );
                    } else {
                        ui.colored_label(color, egui::RichText::new(format!("{threshold:.0}")).strong());
                    }
                    ui.end_row();
                }
            });
    });
}

fn draw_attribute_values(ui: &mut egui::Ui, values: &[AttributeValue]) {
    card(ui, "Attribute Value (EV)", |ui| {
        ui.small("Change in practical DPS and effective hit pool (EHP) from adding points to this build.");
        egui::Grid::new("workbench_attribute_values")
            .num_columns(4)
            .spacing([10.0, 5.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Attribute", "Points", "DPS", "EHP"] {
                    ui.strong(heading);
                }
                ui.end_row();
                for value in values {
                    ui.label(value.attribute);
                    ui.label(format!("+{}", value.points));
                    if let Some(change) = &value.change {
                        ui.colored_label(
                            palette::delta_color(change.dps),
                            format!("{:+.3}", change.dps),
                        );
                        if let Some(ehp) = change.ehp {
                            ui.colored_label(
                                palette::delta_color(ehp as f32),
                                format!("{ehp:+.3}"),
                            );
                        } else {
                            ui.label("—");
                        }
                    } else {
                        ui.label("—")
                            .on_hover_text("Attribute allocation limit reached");
                        ui.label("—");
                    }
                    ui.end_row();
                }
            });
        ui.small("Each row adds points independently, even if all earned points are spent.");
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LedgerStage {
    Base,
    Multipliers,
    CritSpeed,
    Resistance,
    Final,
}

impl LedgerStage {
    const ALL: [Self; 5] = [
        Self::Base,
        Self::Multipliers,
        Self::Resistance,
        Self::CritSpeed,
        Self::Final,
    ];

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Base => ("Base", "Base Damage"),
            Self::Multipliers => ("Multipliers", "Damage Multipliers"),
            Self::CritSpeed => ("Crit & Speed", "Crit & Speed"),
            Self::Resistance => ("Resist Shred", "Resistance Shred"),
            Self::Final => ("Final", "Final Output"),
        }
    }

    fn includes(self, stage: &str) -> bool {
        match self {
            Self::Base => stage == "base",
            Self::Multipliers => stage == "pct",
            Self::CritSpeed => matches!(stage, "crit" | "rate"),
            Self::Resistance => stage == "resist",
            Self::Final => matches!(stage, "hit" | "mix" | "dot" | "dps"),
        }
    }
}

fn read_record(text: &str) -> Option<&str> {
    let start = text.find("records/")?;
    let end = text[start..].find(".dbr")?;
    Some(&text[start..start + end + 4])
}

fn ledger_source(line: &CalcsLine, display_name: &mut impl FnMut(&str) -> String) -> String {
    if let Some(record) = read_record(&line.key).or_else(|| read_record(&line.source)) {
        let name = display_name(record);
        if !name.is_empty() && !name.to_ascii_lowercase().contains(".dbr") {
            return name;
        }
    }
    let key = line.key.as_str();
    if let Some((_, name)) = key.split_once("mastery ") {
        return name.split(" @").next().unwrap_or(name).into();
    }
    if key.contains("character base") {
        return "Character".into();
    }
    let source = match line.stage.as_str() {
        "base" if key.contains(":weapon:") => "Weapon",
        "base" if key.contains(":itemmod:") => "Item bonus",
        "base" if key.contains(":global:") => "Gear & bonuses",
        "base" => "Main attack",
        "pct" => "Damage bonus",
        "hit" => "Hit damage",
        "resist" if key.ends_with(":effective") => "Enemy defenses",
        "resist" => "Resistance reduction",
        "crit" => "Critical hits",
        "rate" if key.ends_with(":cooldown") => "Cooldown",
        "rate" => "Attack / cast speed",
        "mix" => "Weapon attack",
        "dot" => "Damage over time",
        "dps" if key.starts_with("trigger-stream:") => "Triggered effect",
        "dps" => "Main attack total",
        _ => "Other effect",
    };
    source.into()
}

fn ledger_contribution(line: &CalcsLine) -> String {
    let value = line.value;
    let key = line.key.as_str();
    match line.stage.as_str() {
        "crit" => format!("×{value:.3}"),
        "pct" => format!("{value:+.1}%"),
        "rate" if key.ends_with(":cooldown") => format!("{value:.2} s"),
        "rate" => format!("{value:.2}/s"),
        "dot" | "dps" => format!("{value:.1} DPS"),
        "resist" if key.starts_with("resist:stack:") || key.starts_with("resist:flat:") => {
            format!("{:+.1} pp", -value)
        }
        "resist" if key.starts_with("resist:reduced:") => format!("{value:.1}%"),
        "base" => format!("{value:+.1}"),
        _ => format!("{value:.1}"),
    }
}

fn ledger_breakdown(line: &CalcsLine) -> String {
    let key = line.key.as_str();
    let note = match line.stage.as_str() {
        "base" if key.contains(":weapon:") => "Base weapon damage per hit",
        "base" if line.source.contains("1/3 each") => "One third of a flat elemental bonus",
        "base" => "Flat damage added per hit",
        "pct" if key.contains(":chance") => "Average bonus from an effect with a chance to trigger",
        "pct" if key.contains(":elemental:") => "Elemental damage bonus",
        "pct" => "Added to the total percent damage bonus",
        "crit" => "Average damage factor including critical hits",
        "rate" if key.ends_with(":cooldown") => "Time between uses after cooldown reduction",
        "rate" => "Effective uses per second",
        "resist" if key.ends_with(":effective") => "Damage per hit after enemy defenses",
        "resist" if key.starts_with("resist:stack:") => "Stacks with other resistance reductions",
        "resist" if key.starts_with("resist:reduced:") => "Strongest relative resistance reduction",
        "resist" => "Strongest flat resistance reduction",
        "hit" => "Damage per hit after conversion and bonuses",
        "mix" => "Average contribution from this weapon attack",
        "dot" => "Sustained damage after resistance, before crits",
        "dps" if key.starts_with("trigger-stream:") => "Average DPS from this triggered effect",
        "dps" => "Hit damage and damage over time after crits and speed",
        _ => "Changes damage dealt",
    };
    note.into()
}

fn draw_damage_split(ui: &mut egui::Ui, calcs: &gd_app::workbench::CalcsBreakdown) {
    let mut damage_by_type: BTreeMap<&str, f32> = calcs
        .final_by_type
        .iter()
        .map(|(name, hit)| (damage_label(name), hit * calcs.rate * calcs.crit_mult))
        .collect();
    for line in &calcs.lines {
        if line.stage == "dot"
            && let Some(name) = line.damage_type.as_deref()
        {
            *damage_by_type.entry(damage_label(name)).or_default() += line.value * calcs.crit_mult;
        }
        if line.key.starts_with("trigger-stream:") {
            *damage_by_type.entry("Triggered effects").or_default() += line.value;
        }
    }
    let mut rows: Vec<_> = damage_by_type
        .into_iter()
        .filter(|(_, dps)| *dps > 0.0)
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    ui.small("Shares for this attack and its triggered effects.");
    if rows.is_empty() || calcs.dps <= 0.0 {
        ui.small("No damage to split.");
        return;
    }
    let bar_width = (ui.available_width() - 310.0).clamp(50.0, 420.0);
    egui::Grid::new("workbench_damage_split")
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for (name, dps) in rows {
                let color = palette::damage_color(name);
                let share = dps / calcs.dps;
                ui.colored_label(color, name);
                ui.add(
                    egui::ProgressBar::new(share)
                        .desired_width(bar_width)
                        .desired_height(8.0)
                        .fill(color),
                );
                ui.label(format!("{dps:.1} DPS · {:.1}%", share * 100.0));
                ui.end_row();
            }
        });
}

fn format_stage_summary(stage: LedgerStage, lines: &[&CalcsLine]) -> String {
    match stage {
        LedgerStage::Base => {
            let total: f32 = lines.iter().map(|l| l.value).sum();
            format!("{total:+.0} flat · {} sources", lines.len())
        }
        LedgerStage::Multipliers => {
            let total: f32 = lines.iter().map(|l| l.value).sum();
            format!("{total:+.0}% total · {} sources", lines.len())
        }
        LedgerStage::Final => {
            let dps = lines
                .iter()
                .filter(|l| l.stage == "dps")
                .map(|l| l.value)
                .sum::<f32>();
            if dps > 0.0 {
                format!("{dps:.0} DPS · {} entries", lines.len())
            } else {
                format!("{} entries", lines.len())
            }
        }
        _ => format!("{} entries", lines.len()),
    }
}

fn damage_type_label(ty: usize) -> &'static str {
    damage_label(damage::type_name(ty as u8))
}

fn conversion_source(source: &str, display_name: &mut impl FnMut(&str) -> String) -> String {
    if let Some((record, tier)) = source
        .strip_prefix("set ")
        .and_then(|set| set.split_once(" ("))
    {
        return format!("{} ({tier}", conversion_source(record, display_name));
    }
    let name = display_name(source);
    if name.is_empty() {
        source.to_owned()
    } else {
        name
    }
}

struct ConversionDetails {
    total: f32,
    tooltip: String,
    source_summary: String,
}

impl ConversionDetails {
    fn new<'a>(
        conversions: impl Iterator<Item = &'a DamageConversion>,
        display_name: &mut impl FnMut(&str) -> String,
    ) -> Self {
        let mut total = 0.0;
        let mut contributors = BTreeMap::new();
        let mut names = BTreeMap::new();
        for term in conversions {
            let scope = match term.scope {
                ConversionScope::Weapon => "Weapon only, included in base",
                ConversionScope::Skill => "Skill conversion",
                ConversionScope::Gear => "Global gear conversion",
                ConversionScope::ArmorPiercing => "Armor piercing",
            };
            let source = term.source.as_deref();
            if let Some(path) = source {
                names
                    .entry(path)
                    .or_insert_with(|| conversion_source(path, display_name));
            }
            total += term.percent;
            *contributors
                .entry((source, scope, term.percent.to_bits()))
                .or_insert(0) += 1;
        }
        let source_summary = match names.len() {
            0 => String::new(),
            1 => names.values().next().unwrap().clone(),
            count => format!("{count} sources"),
        };
        let mut lines = Vec::new();
        for ((source, scope, percent), count) in contributors {
            let percent = f32::from_bits(percent);
            let multiplicity = if count > 1 {
                format!(" ×{count}")
            } else {
                String::new()
            };
            let attribution = match source {
                Some(path) => {
                    let name = &names[path];
                    if names.values().filter(|other| *other == name).count() > 1 {
                        format!("{name} [{path}] ({scope})")
                    } else {
                        format!("{name} ({scope})")
                    }
                }
                None => scope.to_owned(),
            };
            lines.push(format!("• {percent}%{multiplicity} — {attribution}"));
        }
        Self {
            total,
            tooltip: lines.join("\n"),
            source_summary,
        }
    }
}

fn draw_resistance_shred(ui: &mut egui::Ui, rows: &[ResistanceReduction]) {
    if rows.is_empty() {
        ui.small("This build applies no modeled resistance reduction.");
        return;
    }
    ui.small("Damage gain uses the build’s target settings and shows the effect of resistance reduction before armor.");
    let gain = |ui: &mut egui::Ui, row: &ResistanceReduction| {
        ui.colored_label(
            palette::delta_color(row.damage_gain_pct),
            format!("{:+.2}%", row.damage_gain_pct),
        )
        .on_hover_text(format!(
            "Target resistance: {:.2}% -> {:.2}%",
            row.target_resist, row.effective_resist,
        ));
    };
    let show_row = |ui: &mut egui::Ui, row: &ResistanceReduction| {
        let name = damage_type_label(usize::from(row.damage_type));
        ui.colored_label(
            palette::damage_color(name),
            egui::RichText::new(name).strong(),
        );
        ui.label(format!("{}", row.flat));
        let stacking = if row.stacking == 0.0 {
            0.0
        } else {
            -row.stacking
        };
        ui.label(format!("{stacking}%"));
        ui.label(format!("{}%", row.relative));
        gain(ui, row);
    };
    if ui.available_width() >= 525.0 {
        egui::Grid::new("workbench_resistance_shred")
            .num_columns(5)
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Damage type");
                ui.strong("Flat RR")
                    .on_hover_text("Strongest flat reduction in percentage points.");
                ui.strong("−X% RR")
                    .on_hover_text("Stacking reduction in percentage points.");
                ui.strong("% Reduced Target’s Resistances");
                ui.strong("Damage gain");
                ui.end_row();
                for row in rows {
                    show_row(ui, row);
                    ui.end_row();
                }
            });
    } else {
        for row in rows {
            let name = damage_type_label(usize::from(row.damage_type));
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    palette::damage_color(name),
                    egui::RichText::new(name).strong(),
                );
                ui.label(format!(
                    "{} flat · {}% stacking · {}% reduced",
                    row.flat,
                    if row.stacking == 0.0 {
                        0.0
                    } else {
                        -row.stacking
                    },
                    row.relative,
                ));
                ui.label("Damage gain");
                gain(ui, row);
            });
        }
    }
}

type DamageAmounts = [f32; damage::N_TYPES];
type DamageLinks = [DamageAmounts; damage::N_TYPES];
type FlowColumn = [Option<egui::Rect>; damage::N_TYPES];

/// Build vertical stacked node rectangles inside one column of the horizontal
/// Sankey canvas. Zero/non-finite entries are skipped cleanly so ratios never
/// produce `NaN`.
fn layout_sankey_column(column_rect: egui::Rect, amounts: &DamageAmounts) -> FlowColumn {
    let active: Vec<(usize, f32)> = amounts
        .iter()
        .enumerate()
        .filter_map(|(ty, &v)| (v.is_finite() && v > 0.0).then_some((ty, v)))
        .collect();
    if active.is_empty() || column_rect.height() <= 1.0 {
        return [None; damage::N_TYPES];
    }
    let total: f32 = active.iter().map(|(_, v)| *v).sum();
    if !total.is_finite() || total <= 0.0 {
        return [None; damage::N_TYPES];
    }
    let count = active.len() as f32;
    let gap = 4.0_f32.min((column_rect.height() / (count.max(1.0) * 3.0)).max(1.0));
    let usable = (column_rect.height() - gap * (count - 1.0).max(0.0)).max(1.0);
    let min_bar = (6.0_f32).min(usable / count);

    // Reserve minimum height for every active lane, then distribute surplus proportionally.
    let surplus = (usable - min_bar * count).max(0.0);
    let mut y = column_rect.top();
    let mut rects = [None; damage::N_TYPES];
    for (ty, value) in active {
        let h = min_bar + surplus * (value / total);
        let rect = egui::Rect::from_min_size(
            egui::pos2(column_rect.left(), y),
            egui::vec2(column_rect.width(), h.max(1.0)),
        );
        rects[ty] = Some(rect);
        y += h + gap;
    }
    rects
}

/// Paint a smooth horizontal left-to-right Sankey Bézier ribbon between two
/// vertical node sub-spans.
fn paint_horizontal_ribbon(
    painter: &egui::Painter,
    from: egui::Rect,
    to: egui::Rect,
    from_color: egui::Color32,
    to_color: egui::Color32,
    opacity: f32,
) {
    if !from.is_finite() || !to.is_finite() || from.height() <= 0.0 || to.height() <= 0.0 {
        return;
    }
    const SLICES: u32 = 20;
    let x0 = from.right();
    let x1 = to.left();
    if x1 <= x0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    for step in 0..=SLICES {
        let t = step as f32 / SLICES as f32;
        let x = egui::lerp(x0..=x1, t);
        let (y_top, y_bot) = ribbon_span(from, to, t).into_inner();
        let r = egui::lerp(f32::from(from_color.r())..=f32::from(to_color.r()), t).round() as u8;
        let g = egui::lerp(f32::from(from_color.g())..=f32::from(to_color.g()), t).round() as u8;
        let b = egui::lerp(f32::from(from_color.b())..=f32::from(to_color.b()), t).round() as u8;
        let color = egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
        mesh.colored_vertex(egui::pos2(x, y_top), color);
        mesh.colored_vertex(egui::pos2(x, y_bot), color);
        if step > 0 {
            let i = step * 2;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

struct SankeyRibbon {
    pair: (usize, usize),
    start: egui::Rect,
    end: egui::Rect,
}

impl SankeyRibbon {
    fn vertical_span(&self, x: f32) -> std::ops::RangeInclusive<f32> {
        ribbon_span(
            self.start,
            self.end,
            (x - self.start.right()) / (self.end.left() - self.start.right()),
        )
    }

    fn contains(&self, pos: egui::Pos2) -> bool {
        (self.start.right()..=self.end.left()).contains(&pos.x)
            && self.vertical_span(pos.x).contains(&pos.y)
    }

    fn paint(&self, painter: &egui::Painter, opacity: f32) {
        let (src, dst) = self.pair;
        paint_horizontal_ribbon(
            painter,
            self.start,
            self.end,
            palette::damage_color(damage_type_label(src)),
            palette::damage_color(damage_type_label(dst)),
            opacity,
        );
    }
}

fn ribbon_span(from: egui::Rect, to: egui::Rect, t: f32) -> std::ops::RangeInclusive<f32> {
    let s = t * t * (3.0 - 2.0 * t);
    egui::lerp(from.top()..=to.top(), s)..=egui::lerp(from.bottom()..=to.bottom(), s)
}

fn layout_sankey_ribbons(
    from: &FlowColumn,
    to: &FlowColumn,
    links: &DamageLinks,
) -> Vec<SankeyRibbon> {
    let mut ribbons = Vec::new();
    let mut incoming = [0.0f32; damage::N_TYPES];
    let mut target_offsets = [0.0f32; damage::N_TYPES];
    for (src, row) in links.iter().enumerate() {
        if from[src].is_none() {
            continue;
        }
        for (dst, &value) in row.iter().enumerate() {
            if to[dst].is_some() && value.is_finite() && value > 0.0 {
                incoming[dst] += value;
            }
        }
    }
    for (src, (from_rect, row)) in from.iter().zip(links).enumerate() {
        let Some(from_rect) = from_rect else {
            continue;
        };
        let outgoing: f32 = row
            .iter()
            .enumerate()
            .filter(|(dst, v)| to[*dst].is_some() && v.is_finite() && **v > 0.0)
            .map(|(_, v)| *v)
            .sum();
        if outgoing <= 0.0 {
            continue;
        }
        let mut source_offset = 0.0f32;
        for (dst, (&value, to_rect)) in row.iter().zip(to).enumerate() {
            let Some(to_rect) = to_rect else {
                continue;
            };
            if !value.is_finite() || value <= 0.0 || incoming[dst] <= 0.0 {
                continue;
            }
            let h_from = from_rect.height() * (value / outgoing);
            let h_to = to_rect.height() * (value / incoming[dst]);
            let start = egui::Rect::from_min_size(
                egui::pos2(from_rect.left(), from_rect.top() + source_offset),
                egui::vec2(from_rect.width(), h_from),
            );
            let end = egui::Rect::from_min_size(
                egui::pos2(to_rect.left(), to_rect.top() + target_offsets[dst]),
                egui::vec2(to_rect.width(), h_to),
            );
            if start.right() < end.left() {
                ribbons.push(SankeyRibbon {
                    pair: (src, dst),
                    start,
                    end,
                });
            }
            source_offset += h_from;
            target_offsets[dst] += h_to;
        }
    }
    ribbons
}

fn same_type_links(amounts: &DamageAmounts) -> DamageLinks {
    std::array::from_fn(|ty| {
        let mut row = [0.0; damage::N_TYPES];
        row[ty] = amounts[ty].max(0.0);
        row
    })
}

fn format_compact_num(v: f32) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    if v >= 1_000_000.0 {
        format!("{:.2}M", v / 1_000_000.0)
    } else if v >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if v >= 100.0 {
        format!("{:.0}", v)
    } else {
        format!("{:.1}", v)
    }
}

fn paint_conversion_label(
    painter: &egui::Painter,
    ribbon: &SankeyRibbon,
    details: &ConversionDetails,
    occupied: &[egui::Rect],
) -> Option<egui::Rect> {
    let left = ribbon.start.right();
    let right = ribbon.end.left();
    let x = (left + right) * 0.5;
    let (top, bottom) = ribbon.vertical_span(x).into_inner();
    let center = egui::pos2(x, (top + bottom) * 0.5);
    let percent = format!("{}%", details.total);
    for label in [format!("{percent} · {}", details.source_summary), percent] {
        let galley =
            painter.layout_no_wrap(label, egui::FontId::proportional(10.0), workspace::TEXT);
        let text_rect = egui::Rect::from_center_size(center, galley.size());
        let background = text_rect.expand2(egui::vec2(3.0, 1.0));
        if background.left() <= left
            || background.right() >= right
            || occupied.iter().any(|rect| rect.intersects(background))
            || [background.left(), background.right()]
                .into_iter()
                .any(|x| {
                    let span = ribbon.vertical_span(x);
                    !span.contains(&background.top()) || !span.contains(&background.bottom())
                })
        {
            continue;
        }
        painter.rect_filled(background, 3.0, egui::Color32::from_black_alpha(180));
        painter.galley(text_rect.min, galley, workspace::TEXT);
        return Some(background);
    }
    None
}

fn draw_damage_flow(
    ui: &mut egui::Ui,
    calcs: &CalcsBreakdown,
    walkthrough: &DamageWalkthrough,
    display_name: &mut impl FnMut(&str) -> String,
) {
    let by_type = |values: &BTreeMap<String, f32>| {
        std::array::from_fn(|ty| {
            values
                .get(damage::field_name(ty as u8))
                .copied()
                .unwrap_or_default()
                .max(0.0)
        })
    };
    let hit = by_type(&calcs.hit_by_type);
    let after_resist = by_type(&calcs.final_by_type);
    let hit_dps =
        after_resist.map(|amount| amount * calcs.rate.max(0.0) * calcs.crit_mult.max(0.0));

    // Fall back gracefully if flat base is empty (e.g. non-weapon DoT/proc skills)
    let base_stage = if walkthrough.base.iter().any(|&v| v > 0.0) {
        walkthrough.base
    } else {
        hit
    };
    let converted_stage = if walkthrough.converted.iter().any(|&v| v > 0.0) {
        walkthrough.converted
    } else {
        base_stage
    };
    let conv_links = if walkthrough
        .conversion_flow
        .iter()
        .flat_map(|r| r.iter())
        .any(|&v| v > 0.0)
    {
        walkthrough.conversion_flow
    } else {
        same_type_links(&converted_stage)
    };

    ui.small("Damage flow from flat base damage through conversions, % multipliers, resistance shred, and crit/speed.");

    let mut conversions_by_pair = BTreeMap::<_, Vec<_>>::new();
    for conversion in &walkthrough.conversions {
        if conversion.percent.is_finite() && conversion.percent > 0.0 {
            conversions_by_pair
                .entry((usize::from(conversion.from), usize::from(conversion.to)))
                .or_default()
                .push(conversion);
        }
    }
    let mut highlighted = None;
    let mut ribbon_details = BTreeMap::new();
    if !conversions_by_pair.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.small(egui::RichText::new("Conversions").strong());
            for (&pair @ (from, to), terms) in &conversions_by_pair {
                let from_name = damage_type_label(from);
                let to_name = damage_type_label(to);
                let applied = ConversionDetails::new(
                    terms
                        .iter()
                        .copied()
                        .filter(|term| term.scope != ConversionScope::Weapon),
                    display_name,
                );
                let weapon = ConversionDetails::new(
                    terms
                        .iter()
                        .copied()
                        .filter(|term| term.scope == ConversionScope::Weapon),
                    display_name,
                );
                let mut label = format!("{}% {from_name} -> {to_name}", applied.total);
                let mut tooltip = format!(
                    "{from_name} -> {to_name} · {}% listed total\n{}",
                    applied.total, applied.tooltip
                );
                if weapon.total > 0.0 {
                    if applied.total > 0.0 {
                        label.push_str(&format!(" · {}% weapon", weapon.total));
                        tooltip.push_str("\n");
                    } else {
                        label = format!("{}% {from_name} -> {to_name} (weapon)", weapon.total);
                        tooltip.clear();
                    }
                    tooltip.push_str(&weapon.tooltip);
                }
                let response = ui.colored_label(palette::damage_color(to_name), label);
                if applied.total > 0.0 {
                    if response.hovered() {
                        highlighted = Some(pair);
                    }
                    ribbon_details.insert(pair, applied);
                }
                response.on_hover_text(tooltip);
            }
        });
    }

    // Horizontal left-to-right Sankey diagram inside a dedicated framed canvas
    let avail_w = ui.available_width().max(260.0);
    let canvas_h = if avail_w < 540.0 { 190.0 } else { 225.0 };
    let (canvas_rect, response) =
        ui.allocate_exact_size(egui::vec2(avail_w, canvas_h), egui::Sense::hover());
    let painter = ui.painter().with_clip_rect(canvas_rect);

    painter.rect_filled(canvas_rect, 4.0, egui::Color32::from_rgb(19, 24, 33));
    painter.rect_stroke(canvas_rect, 4.0, egui::Stroke::new(1.0, workspace::BORDER));

    let pad_x = 12.0;
    let header_h = 34.0;
    let footer_h = 12.0;
    let inner = egui::Rect::from_min_max(
        egui::pos2(canvas_rect.left() + pad_x, canvas_rect.top() + header_h),
        egui::pos2(canvas_rect.right() - pad_x, canvas_rect.bottom() - footer_h),
    );

    let bar_w = (avail_w * 0.032).clamp(12.0, 22.0);
    let stage_count = 5usize;
    let step_x = if stage_count > 1 {
        ((inner.width() - bar_w).max(0.0)) / (stage_count - 1) as f32
    } else {
        0.0
    };
    let col_rect = |idx: usize| {
        let x = inner.left() + step_x * idx as f32;
        egui::Rect::from_min_size(
            egui::pos2(x, inner.top()),
            egui::vec2(bar_w, inner.height()),
        )
    };

    let c_base = layout_sankey_column(col_rect(0), &base_stage);
    let c_conv = layout_sankey_column(col_rect(1), &converted_stage);
    let c_mult = layout_sankey_column(col_rect(2), &hit);
    let c_rr = layout_sankey_column(col_rect(3), &after_resist);
    let sink_rect = col_rect(4);

    // Stage headers & subtotals along top of canvas
    let base_sum: f32 = base_stage.iter().sum();
    let conv_sum: f32 = converted_stage.iter().sum();
    let hit_sum: f32 = hit.iter().sum();
    let rr_sum: f32 = after_resist.iter().sum();
    let headers = [
        ("Base Flat", format_compact_num(base_sum)),
        ("Converted", format_compact_num(conv_sum)),
        ("After % Mult", format_compact_num(hit_sum)),
        ("After RR", format_compact_num(rr_sum)),
        ("Final DPS", format_compact_num(calcs.dps)),
    ];
    for (idx, (title, sub)) in headers.iter().enumerate() {
        let rect = col_rect(idx);
        let align = if idx == 0 {
            egui::Align2::LEFT_TOP
        } else if idx == stage_count - 1 {
            egui::Align2::RIGHT_TOP
        } else {
            egui::Align2::CENTER_TOP
        };
        let x = if idx == 0 {
            rect.left()
        } else if idx == stage_count - 1 {
            rect.right()
        } else {
            rect.center().x
        };
        painter.text(
            egui::pos2(x, canvas_rect.top() + 5.0),
            align,
            *title,
            egui::FontId::proportional(11.0),
            workspace::TEXT,
        );
        painter.text(
            egui::pos2(x, canvas_rect.top() + 18.0),
            align,
            sub,
            egui::FontId::proportional(10.5),
            if idx == stage_count - 1 {
                workspace::ACCENT
            } else {
                workspace::MUTED
            },
        );
    }

    // Check hovered node for interactive highlight + tooltip
    let hover_pos = response.hover_pos();
    let mut hover_tip: Option<String> = None;
    let stage_sets: [(&str, &FlowColumn, &DamageAmounts, f32); 4] = [
        ("Base Flat", &c_base, &base_stage, base_sum),
        ("Converted", &c_conv, &converted_stage, conv_sum),
        ("After % Multipliers", &c_mult, &hit, hit_sum),
        ("After Resist & RR", &c_rr, &after_resist, rr_sum),
    ];
    for (stage_name, col, amounts, total) in &stage_sets {
        for (ty, rect_opt) in col.iter().enumerate() {
            let Some(rect) = rect_opt else { continue };
            if hover_pos.is_some_and(|p| rect.expand(3.0).contains(p)) {
                let name = damage_type_label(ty);
                let pct = if *total > 0.0 {
                    amounts[ty] / *total * 100.0
                } else {
                    0.0
                };
                hover_tip = Some(format!(
                    "{stage_name} · {name}: {:.1} ({pct:.1}%)",
                    amounts[ty]
                ));
            }
        }
    }
    if hover_pos.is_some_and(|p| sink_rect.expand(3.0).contains(p)) {
        hover_tip = Some(format!(
            "Final Effective DPS: {:.1} (×{:.2} crit · {:.2} uses/s)",
            calcs.dps, calcs.crit_mult, calcs.rate
        ));
    }

    let ribbons = layout_sankey_ribbons(&c_base, &c_conv, &conv_links);
    if let Some(pos) = hover_pos
        && let Some(ribbon) = ribbons
            .iter()
            .rev()
            .find(|ribbon| ribbon.pair.0 != ribbon.pair.1 && ribbon.contains(pos))
    {
        let (from, to) = ribbon.pair;
        highlighted = Some(ribbon.pair);
        let route = format!("{} -> {}", damage_type_label(from), damage_type_label(to));
        let amount = conv_links[from][to];
        hover_tip = Some(match ribbon_details.get(&ribbon.pair) {
            Some(details) => format!(
                "{route} · {}% listed total\n{}\n{amount:.1} flat damage converted",
                details.total, details.tooltip
            ),
            None => format!("{route} · {amount:.1} flat damage converted"),
        });
    }
    for ribbon in &ribbons {
        if highlighted != Some(ribbon.pair) {
            let opacity = if highlighted.is_some() {
                0.14
            } else if ribbon.pair.0 == ribbon.pair.1 {
                0.30
            } else {
                0.62
            };
            ribbon.paint(&painter, opacity);
        }
    }
    if let Some(ribbon) = ribbons
        .iter()
        .find(|ribbon| highlighted == Some(ribbon.pair))
    {
        ribbon.paint(&painter, 0.88);
    }
    for ribbon in layout_sankey_ribbons(&c_conv, &c_mult, &same_type_links(&hit))
        .into_iter()
        .chain(layout_sankey_ribbons(
            &c_mult,
            &c_rr,
            &same_type_links(&after_resist),
        ))
    {
        ribbon.paint(&painter, 0.30);
    }

    let mut conversion_labels = Vec::new();
    for ribbon in &ribbons {
        let Some(details) = ribbon_details.get(&ribbon.pair) else {
            continue;
        };
        if highlighted.is_some() && highlighted != Some(ribbon.pair) {
            continue;
        }
        if let Some(rect) = paint_conversion_label(&painter, ribbon, details, &conversion_labels) {
            conversion_labels.push(rect);
        }
    }

    // Paint ribbons from column 3 (After RR) into column 4 (Final DPS sink)
    let hit_dps_total: f32 = hit_dps.iter().sum();
    if hit_dps_total > 0.0 {
        let mut y = sink_rect.top();
        let active_dps: Vec<(usize, egui::Rect, f32)> = c_rr
            .iter()
            .enumerate()
            .filter_map(|(ty, r)| {
                r.filter(|_| hit_dps[ty] > 0.0)
                    .map(|r| (ty, r, hit_dps[ty]))
            })
            .collect();
        let sink_total_h = sink_rect.height();
        for (ty, start, value) in active_dps {
            let h = sink_total_h * (value / hit_dps_total);
            let end = egui::Rect::from_min_size(
                egui::pos2(sink_rect.left(), y),
                egui::vec2(sink_rect.width(), h.max(1.0)),
            );
            paint_horizontal_ribbon(
                &painter,
                start,
                end,
                palette::damage_color(damage_type_label(ty)),
                workspace::ACCENT,
                0.42,
            );
            y += h;
        }
    }

    // Paint node bars + concise inline labels for larger slices
    for (stage_idx, (_, col, amounts, total)) in stage_sets.iter().enumerate() {
        for (ty, rect_opt) in col.iter().enumerate() {
            let Some(rect) = rect_opt else { continue };
            let name = damage_type_label(ty);
            let color = palette::damage_color(name);
            painter.rect_filled(*rect, 2.0, color);
            if rect.height() >= 15.0 && *total > 0.0 && avail_w >= 460.0 {
                let pct = amounts[ty] / *total * 100.0;
                if pct >= 8.0 {
                    let label = format!("{name} {pct:.0}%");
                    let (pos, align) = if stage_idx == 0 {
                        (
                            egui::pos2(rect.right() + 4.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                        )
                    } else {
                        (
                            egui::pos2(rect.left() - 4.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                        )
                    };
                    let galley = painter.layout_no_wrap(
                        label,
                        egui::FontId::proportional(10.0),
                        workspace::TEXT,
                    );
                    let bounds = align.anchor_size(pos, galley.size());
                    if conversion_labels
                        .iter()
                        .all(|rect| !rect.intersects(bounds))
                    {
                        painter.galley(bounds.min, galley, workspace::TEXT);
                    }
                }
            }
        }
    }
    painter.rect_filled(sink_rect, 2.0, workspace::ACCENT);

    if let Some(tip) = hover_tip {
        response.on_hover_text(tip);
    }

    // Compact summary strip beneath the Sankey canvas
    ui.horizontal_wrapped(|ui| {
        for (ty, &multiplier) in walkthrough
            .multipliers
            .iter()
            .enumerate()
            .filter(|(ty, _)| hit[*ty] > 0.0)
        {
            let name = damage_type_label(ty);
            ui.colored_label(
                palette::damage_color(name),
                format!("{name} ×{multiplier:.2}"),
            );
        }
        ui.small(format!(
            "· Crit ×{:.2} · {:.2} uses/s (ribbons track hit damage; Final DPS includes DoT & procs)",
            calcs.crit_mult, calcs.rate
        ));
    });
}

fn draw_calcs(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    walkthrough: Option<&DamageWalkthrough>,
    stage: &mut Option<LedgerStage>,
    query: &mut String,
    display_name: &mut impl FnMut(&str) -> String,
) {
    card(ui, "Damage Calculations", |ui| {
        let calcs = diagnostics.calcs.as_ref();
        let metrics = [
            ("Practical DPS", format!("{:.1}", diagnostics.practical_dps)),
            (
                "Attack / Cast Rate",
                calcs.map_or("—".into(), |calcs| format!("{:.2}/s", calcs.rate)),
            ),
            (
                "Crit Multiplier",
                calcs.map_or("—".into(), |calcs| format!("×{:.3}", calcs.crit_mult)),
            ),
        ];
        ui.columns(metrics.len(), |columns| {
            for (ui, (label, value)) in columns.iter_mut().zip(metrics) {
                ui.small(egui::RichText::new(label).color(workspace::MUTED));
                ui.label(egui::RichText::new(value).strong().size(21.0));
            }
        });
        if calcs.is_none() {
            ui.small("A damage breakdown is unavailable for this attack.");
        }
    });

    if let Some(walkthrough) = walkthrough {
        card(ui, "Resistance Shred (% RR)", |ui| {
            draw_resistance_shred(ui, &walkthrough.resistance_reductions);
        });
    }
    let Some(calcs) = &diagnostics.calcs else {
        return;
    };
    if let Some(walkthrough) = walkthrough {
        card(ui, "Damage Walkthrough", |ui| {
            draw_damage_flow(ui, calcs, walkthrough, display_name);
        });
    }
    card(ui, "Damage Sources", |ui| {
        egui::CollapsingHeader::new("Damage Split by Type").show(ui, |ui| {
            draw_damage_split(ui, calcs);
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(stage, None, "All Stages");
            for value in LedgerStage::ALL {
                ui.selectable_value(stage, Some(value), value.labels().0);
            }
            ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text("Filter damage type or source…")
                    .desired_width(190.0),
            );
        });
        ui.add_space(6.0);
        let query_lower = query.trim().to_ascii_lowercase();
        let mut found = false;
        for value in LedgerStage::ALL {
            if stage.is_some_and(|selected| selected != value) {
                continue;
            }
            let (_, title) = value.labels();
            let mut rows = calcs
                .lines
                .iter()
                .filter(|line| value.includes(&line.stage))
                .filter_map(|line| {
                    let name = line
                        .damage_type
                        .as_deref()
                        .map(damage_label)
                        .unwrap_or("All Damage");
                    let source = ledger_source(line, display_name);
                    let note = ledger_breakdown(line);
                    [title, line.stage_title, name, &source, &note]
                        .iter()
                        .any(|text| text.to_ascii_lowercase().contains(&query_lower))
                        .then_some((line, name, source, note))
                })
                .collect::<Vec<_>>();
            if rows.is_empty() {
                continue;
            }
            rows.sort_by(|a, b| b.0.value.abs().total_cmp(&a.0.value.abs()));
            found = true;
            let stage_lines: Vec<&CalcsLine> = rows.iter().map(|(line, ..)| *line).collect();
            let summary = format_stage_summary(value, &stage_lines);
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("{title}  ·  {summary}")).strong(),
            )
            .id_salt(("ledger_stage", title))
            .default_open(matches!(value, LedgerStage::Base | LedgerStage::Final))
            .open((stage.is_some() || !query_lower.is_empty()).then_some(true))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (index, (line, name, source, note)) in rows.into_iter().enumerate() {
                    let color = palette::damage_color(name);
                    let row_fill = if index % 2 == 0 {
                        egui::Color32::from_rgb(18, 24, 33)
                    } else {
                        egui::Color32::from_rgb(23, 30, 41)
                    };
                    let value_color = match line.stage.as_str() {
                        "base" | "pct" if line.value < 0.0 => RED,
                        "crit" | "rate" => workspace::ACCENT,
                        _ => color,
                    };
                    egui::Frame::none()
                        .fill(row_fill)
                        .rounding(6.0)
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                egui::Frame::none()
                                    .fill(color.gamma_multiply(0.16))
                                    .rounding(4.0)
                                    .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(name).small().strong().color(color),
                                        );
                                    });
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&source)
                                            .strong()
                                            .color(workspace::TEXT),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(ledger_contribution(line))
                                                .strong()
                                                .color(value_color),
                                        );
                                    },
                                );
                            });
                            let subtotal_note = if line.stage_subtotal.abs() > 1e-3
                                && !matches!(line.stage.as_str(), "crit" | "rate" | "dps")
                            {
                                format!(
                                    "{note}  ·  Stage total ({name}): {:.1} {}",
                                    line.stage_subtotal, line.unit
                                )
                            } else {
                                note
                            };
                            ui.label(
                                egui::RichText::new(subtotal_note)
                                    .small()
                                    .color(workspace::MUTED),
                            );
                        });
                }
            });
            ui.add_space(4.0);
        }
        if !found {
            ui.small("No matching damage entries.");
        }
    });
}

fn stat_weight_threshold(amount: Option<f32>) -> String {
    amount.map_or_else(|| "—".into(), |amount| format!("{amount:+.2}"))
}

fn strongest_dps_lever(weights: &StatWeightsReport) -> Option<String> {
    if !weights.baseline_dps.is_finite() || weights.baseline_dps <= 1e-4 {
        return None;
    }
    let entry = weights
        .entries
        .iter()
        .filter(|entry| {
            entry.delta_amount > 0.0
                && entry.dps_delta_pct.is_finite()
                && entry.dps_delta_pct >= 0.05
        })
        .max_by(|a, b| a.dps_delta_pct.total_cmp(&b.dps_delta_pct))?;
    Some(format!(
        "Largest DPS gain · {} ({:+.1}% DPS)",
        entry.stat_label, entry.dps_delta_pct
    ))
}

fn draw_stat_weights(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    result: &JobResult<StatWeightsReport>,
) {
    card(ui, "Stat Weights", |ui| {
        if diagnostics.confidence.blocks_dps_ranking {
            ui.colored_label(AMBER, "DPS changes are estimates.");
        }
        let weights = match result {
            Ok(weights) => weights,
            Err(_) => {
                ui.label("Couldn’t estimate stat changes for this build.");
                return;
            }
        };
        if let Some(takeaway) = strongest_dps_lever(weights) {
            ui.strong(takeaway);
        } else {
            ui.small("No tested stat bonus shows a measurable DPS gain.");
        }
        egui::Grid::new("workbench_stat_weights")
            .num_columns(4)
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Tested bonus", "DPS Δ", "EHP Δ"] {
                    ui.strong(heading);
                }
                ui.strong("For +5%").on_hover_text(
                    "Estimated from a small change to this build. Actual gains can vary at caps and breakpoints.",
                );
                ui.end_row();
                for entry in weights.entries.iter().filter(|entry| entry.delta_amount > 0.0) {
                    ui.label(&entry.stat_label);
                    if weights.baseline_dps > 1e-4 && entry.dps_delta_pct.is_finite() {
                        ui.colored_label(palette::delta_color(entry.dps_delta_pct), format!("{:+.1}%", entry.dps_delta_pct));
                    } else {
                        ui.label("—").on_hover_text("DPS percentage unavailable");
                    }
                    ui.colored_label(palette::delta_color(entry.ehp_delta), format!("{:+.0}", entry.ehp_delta));
                    ui.label(stat_weight_threshold(entry.amount_for_plus_5pct_dps));
                    ui.end_row();
                }
            });
    });
}

fn draw_skill_power(ui: &mut egui::Ui, result: &JobResult<SkillPointScan>) {
    card(ui, "Skill Point Power (+1)", |ui| {
        let scan = match result {
            Ok(scan) => scan,
            Err(_) => {
                ui.label("Couldn’t estimate skill point changes for this build.");
                return;
            }
        };
        if scan.points_remaining == 0 {
            ui.small(if scan.candidates.is_empty() {
                "No unspent points."
            } else {
                "No unspent points. These estimates show the value of your next point."
            });
        } else {
            ui.small(format!("{} unspent skill points", scan.points_remaining));
        }
        if scan.candidates.is_empty() {
            if scan.points_remaining > 0 {
                ui.small("No skills can take another point.");
            }
            return;
        }
        egui::Grid::new("workbench_skill_power")
            .num_columns(4)
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Skill", "Rank", "DPS Δ", "EHP Δ"] {
                    ui.strong(heading);
                }
                ui.end_row();
                for row in &scan.candidates {
                    ui.label(super::strip_game_markup(&row.display_name));
                    ui.label(format!("{} -> {}", row.current_points, row.next_points));
                    let dps_color = if row.preview.practical_dps_before > 1e-4 {
                        palette::delta_color(row.dps_delta_pct)
                    } else {
                        workspace::MUTED
                    };
                    ui.colored_label(
                        dps_color,
                        dps_delta_label(row.dps_delta_pct, row.preview.practical_dps_before),
                    );
                    ui.colored_label(
                        palette::delta_color(row.ehp_delta),
                        format!("{:+.0}", row.ehp_delta),
                    );
                    ui.end_row();
                }
            });
    });
}

fn draw_upgrade_badges(ui: &mut egui::Ui, preview: &ChangePreview) {
    ui.horizontal_wrapped(|ui| {
        if preview.practical_dps_before.abs() > 1e-4 && preview.practical_dps_delta_pct.is_finite()
        {
            ui.colored_label(
                palette::delta_color(preview.practical_dps_delta_pct),
                egui::RichText::new(dps_delta_label(
                    preview.practical_dps_delta_pct,
                    preview.practical_dps_before,
                ))
                .strong(),
            );
        }
        if preview.ehp_delta.is_finite() && preview.ehp_delta.abs() >= 1.0 {
            ui.colored_label(
                palette::delta_color(preview.ehp_delta),
                egui::RichText::new(format!("{:+.0} EHP", preview.ehp_delta)).strong(),
            );
        }
        if preview.life_delta.abs() >= 1.0 {
            ui.colored_label(
                palette::delta_color(preview.life_delta),
                egui::RichText::new(format!("{:+.0} Life", preview.life_delta)).strong(),
            );
        }
        if preview.fixes_resist_gap {
            ui.colored_label(
                GREEN,
                if preview.resist_deficit_after <= 1e-3 {
                    "Fixes resist gap"
                } else {
                    "Reduces resist gap"
                },
            );
        }
    });
}

fn upgrade_name(name: &str, fallback: &str) -> String {
    if name.is_empty() || name.to_ascii_lowercase().contains(".dbr") {
        fallback.into()
    } else {
        super::strip_game_markup(name)
    }
}

fn draw_addon_scan_result(ui: &mut egui::Ui, scan: &AddonUpgradeScan) {
    if scan.candidates.is_empty() {
        ui.small("No compatible components or augments for this slot.");
        return;
    }
    for candidate in &scan.candidates {
        ui.separator();
        let kind = if candidate.kind == "augment" {
            "Augment"
        } else {
            "Component"
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(upgrade_name(&candidate.display_name, kind));
            ui.small(egui::RichText::new(kind).color(workspace::MUTED));
        });
        draw_upgrade_badges(ui, &candidate.preview);
    }
}

fn draw_scan_result(ui: &mut egui::Ui, scan: &SlotUpgradeScan, items: Option<&ItemDb>) {
    if scan.funnel.positive_upgrades == 0 {
        ui.small("No upgrades found for this slot among your items.");
        return;
    }
    for candidate in &scan.candidates {
        if !(candidate.improves_dps || candidate.improves_survival || candidate.fixes_resist_gap) {
            continue;
        }
        let color = items
            .and_then(|items| {
                items
                    .by_path
                    .get(&candidate.base_record)
                    .and_then(|&id| items.items.get(id as usize))
            })
            .map_or(workspace::TEXT, |item| {
                palette::Rarity::for_item(item).color()
            });
        ui.separator();
        ui.colored_label(
            color,
            egui::RichText::new(upgrade_name(&candidate.display_name, "Equipment upgrade"))
                .strong(),
        );
        draw_upgrade_badges(ui, &candidate.preview);
    }
}

fn dps_delta_label(percent: f32, baseline: f32) -> String {
    if baseline.abs() > 1e-4 && percent.is_finite() {
        format!("{percent:+.1}% DPS")
    } else {
        "DPS percentage unavailable".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Sender;

    fn start_test_job<K: PartialEq>(job: &mut RevisionJob<K, u32>) -> Sender<JobResult<u32>> {
        let (sender, receiver) = mpsc::channel();
        job.pending = Some(Pending {
            revision: job.revision,
            receiver,
        });
        sender
    }

    #[test]
    fn old_result_is_discarded_even_if_inputs_return_to_the_same_value() {
        let mut job = RevisionJob::default();
        job.set_key(Some("head"));
        let sender = start_test_job(&mut job);

        job.set_key(Some("chest"));
        job.set_key(Some("head"));
        sender.send(Ok(7)).unwrap();
        job.poll();
        assert!(job.result.is_none());

        let sender = start_test_job(&mut job);
        sender.send(Ok(11)).unwrap();
        job.set_key(Some("head"));
        job.poll();
        assert_eq!(job.result, Some(Ok(11)));
    }

    #[test]
    fn canceled_work_is_drained_without_publishing_its_result() {
        let mut job = RevisionJob::default();
        job.set_key(Some("scan"));
        let sender = start_test_job(&mut job);
        assert!(job.current_job_running());

        job.invalidate();
        assert!(!job.current_job_running());
        job.poll();
        assert!(job.pending.is_some());

        sender.send(Err("late scan error".into())).unwrap();
        job.poll();
        assert!(job.pending.is_none());
        assert!(job.result.is_none());
    }

    #[test]
    fn a_disconnected_current_worker_reports_an_error() {
        let mut job = RevisionJob::default();
        job.set_key(Some("diagnostics"));
        drop(start_test_job(&mut job));
        job.poll();
        assert!(matches!(job.result, Some(Err(_))));
        assert!(job.pending.is_none());
    }

    #[test]
    fn stat_weight_threshold_preserves_direction_and_missing_values() {
        assert_eq!(stat_weight_threshold(Some(12.346)), "+12.35");
        assert_eq!(stat_weight_threshold(Some(-8.124)), "-8.12");
        assert_eq!(stat_weight_threshold(None), "—");
    }

    #[test]
    fn strongest_dps_lever_uses_positive_finite_measured_gain() {
        let weight = |stat_label: &str, dps_delta_pct| gd_app::workbench::StatWeightEntry {
            stat_label: stat_label.into(),
            delta_amount: 10.0,
            dps_delta: 0.0,
            dps_delta_pct,
            ehp_delta: 0.0,
            survival_delta: 0.0,
            life_delta: 0.0,
            amount_for_plus_5pct_dps: None,
        };
        let mut report = StatWeightsReport {
            baseline_dps: 100.0,
            baseline_ehp: 20000.0,
            baseline_survival: 20.0,
            primary_damage_type: "Fire".into(),
            confidence: "Modeled".into(),
            entries: vec![
                weight("+100 OA", 2.0),
                weight("+10% Attack Speed", 8.5),
                weight("+10% Cast Speed", f32::NAN),
                weight("+500 Life", -1.0),
            ],
        };
        assert_eq!(
            strongest_dps_lever(&report).as_deref(),
            Some("Largest DPS gain · +10% Attack Speed (+8.5% DPS)")
        );
        report.entries.drain(..2);
        assert!(strongest_dps_lever(&report).is_none());
        report.entries.push(weight("+100 OA", 2.0));
        report.baseline_dps = 0.0;
        assert!(strongest_dps_lever(&report).is_none());
    }

    #[test]
    fn ledger_rows_use_player_facing_names_and_units() {
        let line = CalcsLine {
            stage: "base".into(),
            stage_title: "Base Damage",
            unit: "flat",
            stage_subtotal: 55.0,
            damage_type: Some("Fire".into()),
            key: "base:2:skill:records/skills/firestrike.dbr".into(),
            source: "records/skills/firestrike.dbr offensiveFireMin/Max".into(),
            value: 55.0,
        };
        let name = ledger_source(&line, &mut |path| {
            assert_eq!(path, "records/skills/firestrike.dbr");
            "Fire Strike".into()
        });
        assert_eq!(name, "Fire Strike");
        assert_eq!(ledger_contribution(&line), "+55.0");
        assert_eq!(ledger_breakdown(&line), "Flat damage added per hit");
        assert_eq!(ledger_source(&line, &mut str::to_owned), "Main attack");
    }

    #[test]
    fn damage_flow_keeps_conversion_labels_and_ribbons_inside_compact_and_wide_panels() {
        let calcs = CalcsBreakdown {
            main_skill: "Test attack".into(),
            dps: 610.0,
            crit_mult: 1.1,
            rate: 2.0,
            hit_by_type: BTreeMap::from([("Physical".into(), 179.0), ("Fire".into(), 181.0)]),
            final_by_type: BTreeMap::from([("Physical".into(), 149.0), ("Fire".into(), 121.0)]),
            lines: Vec::new(),
        };
        let phys = damage::PHYS as usize;
        let fire = damage::FIRE as usize;
        let mut walkthrough = DamageWalkthrough {
            base: [0.0; damage::N_TYPES],
            converted: [0.0; damage::N_TYPES],
            multipliers: [1.0; damage::N_TYPES],
            conversions: ["Item A", "Item B"]
                .map(|source| DamageConversion {
                    from: damage::PHYS,
                    to: damage::FIRE,
                    percent: 25.0,
                    scope: ConversionScope::Gear,
                    source: Some(source.into()),
                })
                .into(),
            conversion_flow: [[0.0; damage::N_TYPES]; damage::N_TYPES],
            resistance_reductions: Vec::new(),
        };
        walkthrough.base[phys] = 200.0;
        walkthrough.converted[phys] = 109.5;
        walkthrough.converted[fire] = 90.5;
        walkthrough.conversion_flow[phys][phys] = 109.5;
        walkthrough.conversion_flow[phys][fire] = 90.5;

        let details = ConversionDetails::new(walkthrough.conversions.iter(), &mut str::to_owned);
        assert_eq!(details.total, 50.0);
        assert!(details.tooltip.contains("25% — Item A"));
        assert!(details.tooltip.contains("25% — Item B"));

        for width in [460.0, 1100.0] {
            let ctx = egui::Context::default();
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 630.0));
            let render = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    card(ui, "Damage Walkthrough", |ui| {
                        draw_damage_flow(ui, &calcs, &walkthrough, &mut str::to_owned);
                    });
                });
            };
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                render,
            );
            for label in ["50% Physical -> Fire", "Final DPS"] {
                assert!(output.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Text(text)
                        if text.galley.text() == label && viewport.contains_rect(text.visual_bounding_rect()))
                }), "missing or clipped {label:?} at width {width}");
            }
            let ribbons: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .collect();
            assert!(
                ribbons.len() >= 8,
                "expected >= 8 Sankey ribbons, got {}",
                ribbons.len()
            );
            assert!(
                ribbons
                    .iter()
                    .all(|mesh| viewport.contains_rect(mesh.calc_bounds()))
            );
            let conversion = ribbons
                .iter()
                .find(|mesh| mesh.vertices[0].color.a() == 158)
                .unwrap();
            let bounds = conversion.calc_bounds();
            let mid = conversion.vertices.len() / 2;
            let center = conversion.vertices[mid]
                .pos
                .lerp(conversion.vertices[mid + 1].pos, 0.5);
            let hovered = ctx.run(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    events: vec![egui::Event::PointerMoved(center)],
                    ..Default::default()
                },
                render,
            );
            assert!(
                hovered.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Mesh(mesh)
                    if mesh.calc_bounds() == bounds && mesh.vertices[0].color.a() > 200)
                }),
                "hovering the ribbon should highlight it at width {width}"
            );
        }
    }

    #[test]
    fn resistance_status_distinguishes_uncapped_low_overcap_and_target() {
        let mut gap = ResistanceGap {
            damage_type: "Fire".into(),
            effective_uncapped: 76.0,
            displayed: 76.0,
            cap: 80.0,
            cap_deficit: 4.0,
            overcap: -4.0,
            overcap_target: 25.0,
            overcap_deficit: 29.0,
        };
        assert_eq!(resistance_status(&gap), (RED, "4.0 pp to cap".into()));
        let cut = |gap: &ResistanceGap| resistance_summary(std::slice::from_ref(gap));
        assert_eq!(
            cut(&gap),
            (
                RED,
                "1 below cap".into(),
                "Worst · Fire, 4.0 pp short".into()
            )
        );
        gap.cap_deficit = 0.0;
        gap.overcap_deficit = 3.5;
        assert_eq!(resistance_status(&gap), (AMBER, "3.5 pp to target".into()));
        assert_eq!(
            cut(&gap),
            (AMBER, "All capped".into(), "1 below +25".into())
        );
        gap.overcap_deficit = 0.0;
        assert_eq!(resistance_status(&gap), (GREEN, "Target met".into()));
        assert_eq!(
            cut(&gap),
            (GREEN, "All overcapped".into(), "+25 target met".into())
        );
    }

    #[test]
    fn formats_energy_and_signed_dps_without_infinite_or_undefined_values() {
        assert_eq!(energy_time(4.25, "Sustained"), "4.2 s");
        assert_eq!(energy_time(f32::INFINITY, "Sustained"), "Sustained");
        assert_eq!(
            energy_time(f32::INFINITY, "No regeneration"),
            "No regeneration"
        );
        assert_eq!(energy_time(f32::NAN, "Sustained"), "Unavailable");
        assert_eq!(dps_delta_label(2.5, 100.0), "+2.5% DPS");
        assert_eq!(dps_delta_label(-9.0, 100.0), "-9.0% DPS");
        assert_eq!(dps_delta_label(0.0, 0.0), "DPS percentage unavailable");
    }

    #[test]
    fn stage_chips_group_crits_speed_and_final_damage() {
        assert!(LedgerStage::CritSpeed.includes("crit"));
        assert!(LedgerStage::CritSpeed.includes("rate"));
        assert!(LedgerStage::Final.includes("dot"));
        assert!(LedgerStage::Final.includes("dps"));
        assert!(!LedgerStage::Base.includes("conversion"));
    }
}
