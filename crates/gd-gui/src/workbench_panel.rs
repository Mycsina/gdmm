use super::{
    Application, Gui, OwnedCatalogKey, Page, ProductImproveRequest, RollMode, SLOTS, Slot, egui,
    load_owned_inventory, owned_catalog_stamp, pretty_recommendation, pretty_scenario, workspace,
};
use gd_app::workbench::{
    AddonUpgradeScan, BuildDiagnostics, CalcsLine, DefensiveDiagnostics, ResistanceGap,
    SkillPointScan, SlotUpgradeScan, StatWeightsReport, UpgradeFunnel,
};
use std::collections::{BTreeMap, BTreeSet};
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

struct LabReport {
    diagnostics: BuildDiagnostics,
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
    diagnostics: RevisionJob<DiagnosticsKey, LabReport>,
    scan: RevisionJob<ScanKey, ScanResult>,
    slot: Slot,
    tab: Tab,
    stage: Option<String>,
    ledger_query: String,
}

impl Default for DiagnosticsLifecycle {
    fn default() -> Self {
        Self {
            build_revision: 0,
            inspected_action: None,
            diagnostics: RevisionJob::default(),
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
        self.scan.set_key(None);
    }

    pub(super) fn is_busy(&self) -> bool {
        self.diagnostics.pending.is_some() || self.scan.pending.is_some()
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
        if self.page == Page::Workbench
            && panel.diagnostics.pending.is_none()
            && panel.diagnostics.result.is_none()
            && let Some(key) = &key
            && let Some((app, request)) = self.workbench_request(key)
        {
            self.workbench.diagnostics.start(ctx, move || {
                let diagnostics = app.diagnose_build(&request, 25.0)?;
                let weights = app
                    .stat_weights(&request)
                    .map_err(|error| format!("{error:#}"));
                let skills = app
                    .scan_skill_point_upgrades(&request, 10)
                    .map_err(|error| format!("{error:#}"));
                Ok(LabReport {
                    diagnostics,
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
                .unwrap_or_else(|| super::readable_identifier(&key.main_skill));
            Some(format!(
                "{name} · lvl {level} · {}",
                super::strip_game_markup(&skill)
            ))
        });
        let search_reason = self.search_disabled_reason();
        ui.horizontal_wrapped(|ui| {
            ui.heading(title.as_deref().unwrap_or("Lab & Calcs"));
            ui.selectable_value(&mut self.workbench.tab, Tab::Lab, "Lab");
            ui.selectable_value(&mut self.workbench.tab, Tab::Calcs, "Calcs");
            ui.horizontal(|ui| {
                ui.label("Difficulty");
                self.draw_difficulty_choice(ui);
            });
            ui.horizontal(|ui| {
                ui.label("Encounter");
                self.draw_encounter_choice(ui);
            });
            let button = egui::Button::new("Configure Search >").min_size(egui::vec2(152.0, 0.0));
            let draw_search = |ui: &mut egui::Ui, gui: &mut Gui| {
                let enabled = search_reason.is_none() || gui.pending_improvement.is_some();
                let response = ui.add_enabled(enabled, button);
                let response = if let Some(reason) = search_reason.as_deref().filter(|_| !enabled) {
                    response.on_disabled_hover_text(reason)
                } else {
                    response
                };
                if response.clicked() {
                    gui.navigate_to(Page::Search);
                }
            };
            if ui.available_width() >= 152.0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_search(ui, self);
                });
            } else {
                draw_search(ui, self);
            }
        });
        self.draw_inspected_action_choice(ui);
        self.refresh_workbench(ui.ctx());

        let Some(key) = &self.workbench.diagnostics.key else {
            ui.label("Inspect a character save or apply a build with an available main attack.");
            return;
        };
        let rolls = if key.roll_mode == RollMode::Imported {
            "Imported item rolls"
        } else {
            "Nominal item rolls"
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
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                if ui.button("Retry diagnostics").clicked() {
                    self.workbench.diagnostics.invalidate();
                }
                return;
            }
        };
        let diagnostics = &report.diagnostics;
        let mut scan_action = None;
        match self.workbench.tab {
            Tab::Lab => {
                let encounter = pretty_scenario(&key.encounter);
                ui.small(rolls);
                draw_headline_metrics(ui, diagnostics);
                draw_confidence(ui, diagnostics, |record| self.localized_effect_name(record));
                let wide = ui.available_width() >= 900.0;
                let left = |ui: &mut egui::Ui| {
                    draw_resistances(ui, diagnostics);
                    draw_defenses(ui, diagnostics, &encounter);
                    draw_budgets(ui, diagnostics);
                };
                let mut right = |ui: &mut egui::Ui| {
                    draw_stat_weights(ui, report);
                    draw_skill_power(ui, &report.skills);
                    scan_action = draw_slot_scan(
                        ui,
                        &mut self.workbench.slot,
                        &mut self.workbench.scan,
                        inventory.is_some(),
                    );
                };
                if wide {
                    ui.columns(2, |columns| {
                        left(&mut columns[0]);
                        right(&mut columns[1]);
                    });
                } else {
                    left(ui);
                    right(ui);
                }
            }
            Tab::Calcs => {
                ui.small(rolls);
                draw_confidence(ui, diagnostics, |record| self.localized_effect_name(record));
                let mut names = BTreeMap::new();
                // Resolve each distinct record once while rendering and filtering the ledger.
                let mut display_name = |record: &str| {
                    names
                        .entry(record.to_string())
                        .or_insert_with(|| {
                            let name = self
                                .localized_effect_name(record)
                                .unwrap_or_else(|| super::readable_identifier(record));
                            super::strip_game_markup(&name)
                        })
                        .clone()
                };
                // The ledger controls are the only mutable state during this render.
                let mut stage = self.workbench.stage.clone();
                let mut query = self.workbench.ledger_query.clone();
                draw_calcs(ui, diagnostics, &mut stage, &mut query, &mut display_name);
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
            Some(SlotScanAction::ConfigureSources) => self.navigate_to(Page::Changes),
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
) -> Option<SlotScanAction> {
    let mut action = None;
    card(ui, "Instant Slot Upgrades", |ui| {
        let mut slot = *selected_slot;
        ui.horizontal_wrapped(|ui| {
            ui.label("Equipment slot");
            egui::ComboBox::from_id_salt("workbench_slot")
                .selected_text(super::pretty_slot(slot.name()))
                .show_ui(ui, |ui| {
                    for &candidate in SLOTS {
                        ui.selectable_value(
                            &mut slot,
                            candidate,
                            super::pretty_slot(candidate.name()),
                        );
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
                    "Configure an owned inventory source first."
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
            ui.small("Configure a character save, stash, or inventory export to scan your items.");
            if ui
                .link("Configure sources in 03 Gear & Changes >")
                .clicked()
            {
                action = Some(SlotScanAction::ConfigureSources);
            }
        }
        if scan.current_job_running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match scan.key.as_ref().map(|key| &key.source) {
                    Some(ScanSource::Addons) => "Evaluating components & augments…",
                    _ => "Evaluating owned copies…",
                });
                if ui.button("Cancel scan").clicked() {
                    scan.invalidate();
                }
            });
        } else if scan.pending.is_some() {
            ui.small("Finishing the previous scan. Its results will be discarded.");
        }
        match &scan.result {
            Some(Ok(ScanResult::Owned(result))) => draw_scan_result(ui, result),
            Some(Ok(ScanResult::Addons(result))) => draw_addon_scan_result(ui, result),
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            None => {}
        }
    });
    action
}

const AMBER: egui::Color32 = egui::Color32::from_rgb(230, 177, 93);
const RED: egui::Color32 = egui::Color32::from_rgb(245, 126, 126);
const GREEN: egui::Color32 = egui::Color32::from_rgb(125, 211, 161);

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    workspace::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.heading(title);
        ui.add_space(4.0);
        body(ui);
    });
    ui.add_space(8.0);
}

fn draw_headline_metrics(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let defenses = &diagnostics.defenses;
    let blocked = diagnostics.confidence.blocks_dps_ranking;
    let weakest = defenses.weakest_scenario.as_deref().map_or_else(
        || "Weakest encounter unavailable".into(),
        |name| format!("Weakest · {}", pretty_scenario(name)),
    );
    let (resist_color, resist_value, resist_note) =
        resistance_summary(&diagnostics.resistance_gaps);
    let (energy_color, energy_value) = energy_status(defenses);
    let cards = [
        (
            "Damage",
            format!("{:.1}", diagnostics.practical_dps),
            if blocked {
                "Modeled DPS · Incomplete".into()
            } else {
                "Practical DPS".into()
            },
            workspace::TEXT,
            if blocked { AMBER } else { workspace::MUTED },
        ),
        (
            "Survival",
            super::format_survival_seconds(diagnostics.selected_encounter_survival),
            weakest,
            workspace::TEXT,
            workspace::MUTED,
        ),
        (
            "Core Sheet",
            format!(
                "{:.0} · {:.0} · {:.0}",
                defenses.life, defenses.oa, defenses.da
            ),
            "Life · OA · DA".into(),
            workspace::TEXT,
            workspace::MUTED,
        ),
        (
            "Resistances",
            resist_value,
            resist_note,
            resist_color,
            workspace::MUTED,
        ),
        (
            "Energy",
            energy_value,
            if defenses.energy_sustained_feasible {
                "Sustained attack".into()
            } else {
                format!(
                    "Burst · {}",
                    energy_time(defenses.energy_burst_seconds, "Sustained")
                )
            },
            energy_color,
            workspace::MUTED,
        ),
    ];
    ui.columns(cards.len(), |columns| {
        for (ui, (title, value, note, color, note_color)) in columns.iter_mut().zip(cards) {
            workspace::card_frame().inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(76.0);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(
                    egui::RichText::new(title)
                        .small()
                        .strong()
                        .color(workspace::MUTED),
                );
                ui.label(egui::RichText::new(value).size(17.0).strong().color(color));
                if !note.is_empty() {
                    ui.label(egui::RichText::new(note).small().color(note_color));
                }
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

fn draw_confidence(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    effect_name: impl Fn(&str) -> Option<String>,
) {
    let confidence = &diagnostics.confidence;
    let status = format!(
        "Model confidence: Absolute {} · Relative {}",
        confidence.absolute_label, confidence.relative_label
    );
    if !confidence.blocks_dps_ranking
        && diagnostics.legality_errors.is_empty()
        && confidence.unsupported_effects.is_empty()
    {
        ui.small(status);
        return;
    }
    workspace::card_frame()
        .inner_margin(10.0)
        .fill(workspace::SELECTED)
        .stroke(egui::Stroke::new(1.0, AMBER))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.colored_label(AMBER, egui::RichText::new(status).strong());
            if confidence.blocks_dps_ranking {
                ui.label("Damage modeling is incomplete. Automated DPS ranking is unavailable.");
            }
            if !confidence.unsupported_effects.is_empty() {
                ui.collapsing(
                    format!(
                        "Unsupported effects · {}",
                        confidence.unsupported_effects.len()
                    ),
                    |ui| {
                        for effect in &confidence.unsupported_effects {
                            let name = effect_name(&effect.record)
                                .unwrap_or_else(|| effect.mechanic.clone());
                            ui.colored_label(AMBER, format!("{name} · {}", effect.relevance))
                                .on_hover_text(&effect.record);
                            ui.label(&effect.reason);
                        }
                    },
                );
            }
            if !diagnostics.legality_errors.is_empty() {
                ui.collapsing(
                    format!(
                        "Build legality issues · {}",
                        diagnostics.legality_errors.len()
                    ),
                    |ui| {
                        for issue in &diagnostics.legality_errors {
                            ui.label(issue);
                        }
                    },
                );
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
    card(ui, "Resistance Cap & Overcap Gaps", |ui| {
        ui.small(format!(
            "{} · +25 percentage points over cap target",
            diagnostics.difficulty
        ));
        egui::Grid::new("workbench_resistances")
            .num_columns(5)
            .min_col_width(((ui.available_width() - 24.0) / 5.0).min(64.0))
            .spacing([6.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for header in ["Resistance", "Sheet", "Cap", "Overcap", "Status"] {
                    ui.strong(header);
                }
                ui.end_row();
                for gap in &diagnostics.resistance_gaps {
                    let (color, status) = resistance_status(gap);
                    ui.label(damage_label(&gap.damage_type));
                    ui.label(format!("{:.1}%", gap.displayed));
                    ui.label(format!("{:.1}%", gap.cap));
                    ui.label(format!("{:+.1} pp", gap.overcap))
                        .on_hover_text(format!(
                            "{:.1}% effective before capping",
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

fn draw_defenses(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics, encounter: &str) {
    let defenses = &diagnostics.defenses;
    card(ui, "Defensive & Energy Bottlenecks", |ui| {
        egui::Grid::new("workbench_defenses")
            .num_columns(2)
            .min_col_width((ui.available_width() * 0.34).min(150.0))
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                let weakest = defenses.weakest_scenario.as_deref().map_or_else(
                    || "Unavailable".into(),
                    |scenario| {
                        format!(
                            "{} · {}",
                            pretty_scenario(scenario),
                            super::format_survival_seconds(defenses.weakest_scenario_score)
                        )
                    },
                );
                let burst_failures = if defenses.burst_failures.is_empty() {
                    "None".into()
                } else {
                    defenses
                        .burst_failures
                        .iter()
                        .map(|name| pretty_scenario(name))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                for (label, value) in [
                    ("Armor", format!("{:.0}", defenses.armor)),
                    (
                        "Armor absorption",
                        format!(
                            "{:.1}% · {:.1} pp to 100%",
                            defenses.absorption, defenses.absorption_gap
                        ),
                    ),
                    (
                        "Selected encounter",
                        format!(
                            "{encounter} · {}",
                            super::format_survival_seconds(diagnostics.selected_encounter_survival)
                        ),
                    ),
                    ("Weakest encounter", weakest),
                    ("Burst failures", burst_failures),
                    (
                        "Energy burst",
                        energy_time(defenses.energy_burst_seconds, "Sustained"),
                    ),
                    (
                        "Energy recovery",
                        energy_time(defenses.energy_recovery_seconds, "No regeneration"),
                    ),
                ] {
                    ui.label(label);
                    ui.label(value);
                    ui.end_row();
                }
                let (color, status) = energy_status(defenses);
                ui.label("Sustained energy");
                ui.colored_label(color, status);
                ui.end_row();
            });
    });
}

fn draw_budgets(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let points = &diagnostics.point_headroom;
    card(ui, "Point Budget Headroom", |ui| {
        ui.small(if points.from_save_ceilings {
            "Save-derived ceilings"
        } else {
            "Hypothetical ceilings · maximum modeled quest rewards"
        });
        egui::Grid::new("workbench_points")
            .num_columns(4)
            .min_col_width(((ui.available_width() - 24.0) / 4.0).min(93.0))
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for label in ["Points", "Spent", "Ceiling", "Remaining"] {
                    ui.strong(label);
                }
                ui.end_row();
                for (label, spent, ceiling, remaining) in [
                    (
                        "Skills",
                        points.skills_spent,
                        points.skills_budget,
                        points.skills_remaining,
                    ),
                    (
                        "Attributes",
                        points.attributes_spent,
                        points.attributes_budget,
                        points.attributes_remaining,
                    ),
                    (
                        "Devotions",
                        points.devotions_spent,
                        points.devotions_budget,
                        points.devotions_remaining,
                    ),
                ] {
                    ui.label(label);
                    ui.label(spent.to_string());
                    ui.label(ceiling.to_string());
                    ui.label(remaining.to_string());
                    ui.end_row();
                }
            });
    });
}

fn ledger_matches(line: &CalcsLine, stage: Option<&str>, query: &str) -> bool {
    stage.is_none_or(|stage| line.stage == stage)
        && (query.is_empty()
            || [
                line.stage.as_str(),
                line.damage_type
                    .as_deref()
                    .map(damage_label)
                    .unwrap_or_default(),
                &line.key,
                &line.source,
            ]
            .into_iter()
            .any(|value| value.to_ascii_lowercase().contains(query)))
}

fn localize_ledger_records(text: &str, display_name: &mut impl FnMut(&str) -> String) -> String {
    let mut remaining = text;
    let mut localized = String::new();
    while let Some(start) = remaining.find("records/") {
        let (prefix, path) = remaining.split_at(start);
        let Some(end) = path.find(".dbr") else { break };
        let (record, rest) = path.split_at(end + ".dbr".len());
        localized.push_str(prefix);
        localized.push_str(&display_name(record));
        remaining = rest;
    }
    localized.push_str(remaining);
    localized
}

fn draw_calcs(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    stage: &mut Option<String>,
    query: &mut String,
    display_name: &mut impl FnMut(&str) -> String,
) {
    card(ui, "Damage calculations", |ui| {
        let dps_label = if diagnostics.confidence.blocks_dps_ranking {
            "Modeled portion of practical DPS"
        } else {
            "Practical DPS"
        };
        ui.strong(format!("{dps_label} · {:.1}", diagnostics.practical_dps));
        let Some(calcs) = &diagnostics.calcs else {
            ui.label("A damage ledger is unavailable for this action.");
            return;
        };
        ui.small(display_name(&calcs.main_skill))
            .on_hover_text(&calcs.main_skill);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Crit multiplier · {:.3}×", calcs.crit_mult));
            ui.label(format!("Effective rate · {:.2}/s", calcs.rate));
            ui.label(format!("Ledger DPS · {:.1}", calcs.dps));
        });
        let types: BTreeSet<_> = calcs
            .hit_by_type
            .keys()
            .chain(calcs.final_by_type.keys())
            .collect();
        if !types.is_empty() {
            egui::Grid::new("workbench_hit")
                .striped(true)
                .show(ui, |ui| {
                    for header in ["Damage type", "Hit", "Final mitigated"] {
                        ui.strong(header);
                    }
                    ui.end_row();
                    for ty in types {
                        ui.label(damage_label(ty));
                        ui.label(format!(
                            "{:.2}",
                            calcs.hit_by_type.get(ty).copied().unwrap_or_default()
                        ));
                        ui.label(format!(
                            "{:.2}",
                            calcs.final_by_type.get(ty).copied().unwrap_or_default()
                        ));
                        ui.end_row();
                    }
                });
        }
    });

    let Some(calcs) = &diagnostics.calcs else {
        return;
    };
    card(ui, "Damage ledger", |ui| {
        let mut stages = Vec::new();
        for line in &calcs.lines {
            if !stages.contains(&line.stage.as_str()) {
                stages.push(line.stage.as_str());
            }
        }
        if stage
            .as_deref()
            .is_some_and(|stage| !stages.contains(&stage))
        {
            *stage = None;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Stage");
            egui::ComboBox::from_id_salt("workbench_ledger_stage")
                .selected_text(stage.as_deref().unwrap_or("All stages"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(stage, None, "All stages");
                    for &value in &stages {
                        ui.selectable_value(stage, Some(value.to_string()), value);
                    }
                });
            ui.label("Filter entries");
            ui.text_edit_singleline(query);
        });
        let query = query.trim().to_ascii_lowercase();
        let mut count = 0;
        for value in stages {
            if stage.as_deref().is_some_and(|stage| stage != value) {
                continue;
            }
            let lines = calcs
                .lines
                .iter()
                .filter(|line| {
                    line.stage == value
                        && (ledger_matches(line, None, &query)
                            || localize_ledger_records(&line.source, display_name)
                                .to_ascii_lowercase()
                                .contains(&query)
                            || localize_ledger_records(&line.key, display_name)
                                .to_ascii_lowercase()
                                .contains(&query))
                })
                .collect::<Vec<_>>();
            if lines.is_empty() {
                continue;
            }
            count += lines.len();
            egui::CollapsingHeader::new(format!("{value} · {}", lines.len()))
                .id_salt(value)
                .default_open(stage.is_some() || !query.is_empty() || value == "base")
                .show(ui, |ui| {
                    for line in lines {
                        let ty = line
                            .damage_type
                            .as_deref()
                            .map(damage_label)
                            .unwrap_or("All damage");
                        let key = localize_ledger_records(&line.key, display_name);
                        ui.label(format!("{ty} · {key} · {:+.3}", line.value))
                            .on_hover_text(&line.key);
                        if !line.source.is_empty() {
                            ui.small(localize_ledger_records(&line.source, display_name))
                                .on_hover_text(&line.source);
                        }
                    }
                });
        }
        if count == 0 {
            ui.label("No ledger entries match.");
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
        .filter(|entry| entry.dps_delta_pct.is_finite() && entry.dps_delta_pct >= 0.05)
        .max_by(|a, b| a.dps_delta_pct.total_cmp(&b.dps_delta_pct))?;
    Some(format!(
        "Strongest DPS lever: {} ({:+.1}% DPS)",
        entry.stat_label, entry.dps_delta_pct
    ))
}

fn draw_stat_weights(ui: &mut egui::Ui, report: &LabReport) {
    card(ui, "Stat Weights", |ui| {
        if report.diagnostics.confidence.blocks_dps_ranking {
            ui.colored_label(AMBER, "Modeled DPS comparisons are provisional.");
        }
        let weights = match &report.weights {
            Ok(weights) => weights,
            Err(error) => {
                ui.label(format!("Stat weights unavailable · {error}"));
                return;
            }
        };
        if let Some(takeaway) = strongest_dps_lever(weights) {
            ui.strong(takeaway);
        } else {
            ui.small("No tested stat bonus shows a measurable DPS gain.");
        }
        egui::Grid::new("workbench_stat_weights")
            .num_columns(5)
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Stat", "Test", "DPS Δ", "Survival Δ"] {
                    ui.strong(heading);
                }
                ui.strong("For +5% DPS").on_hover_text(
                    "Local tangent estimate in the stat’s units. It extrapolates from this one test and can change with your gear, breakpoints, or caps.",
                );
                ui.end_row();
                for entry in &weights.entries {
                    let (amount, stat) = entry.stat_label.split_once(' ')
                        .filter(|(amount, _)| amount.starts_with(['+', '-']))
                        .unwrap_or(("", entry.stat_label.as_str()));
                    ui.label(stat);
                    ui.label(if amount.is_empty() {
                        format!("{:+.2}", entry.delta_amount)
                    } else {
                        amount.into()
                    });
                    if weights.baseline_dps > 1e-4 && entry.dps_delta_pct.is_finite() {
                        ui.label(format!("{:+.1}%", entry.dps_delta_pct));
                    } else {
                        ui.label("—").on_hover_text("DPS percentage unavailable");
                    }
                    ui.label(format!("{:+.2} s", entry.survival_delta));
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
            Err(error) => {
                ui.label(format!("Skill power unavailable · {error}"));
                return;
            }
        };
        if scan.points_remaining == 0 {
            ui.small(if scan.candidates.is_empty() {
                "0 unspent points · +1 estimates are unavailable for this scan"
            } else {
                "0 unspent points · showing marginal +1 value for next level or respec"
            });
        } else {
            ui.small(format!("{} unspent skill points", scan.points_remaining));
        }
        if scan.candidates.is_empty() {
            if scan.points_remaining > 0 {
                ui.small("No legal one-point allocations.");
            }
            return;
        }
        egui::Grid::new("workbench_skill_power")
            .num_columns(4)
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Skill", "Rank", "DPS Δ", "Survival Δ"] {
                    ui.strong(heading);
                }
                ui.end_row();
                for row in &scan.candidates {
                    ui.label(super::strip_game_markup(&row.display_name));
                    ui.label(format!("{} -> {}", row.current_points, row.next_points));
                    ui.label(dps_delta_label(
                        row.dps_delta_pct,
                        row.preview.practical_dps_before,
                    ));
                    ui.label(format!("{:+.2} s", row.survival_delta));
                    ui.end_row();
                }
            });
    });
}

fn draw_upgrade_funnel(ui: &mut egui::Ui, funnel: &UpgradeFunnel) {
    ui.strong("Search funnel");
    ui.label(format!(
        "{} total -> {} compatible -> {} slot match -> {} legal -> {} modeled upgrades",
        funnel.total_inventory_rows,
        funnel.scope_compatible_rows,
        funnel.slot_matching_rows,
        funnel.legal_candidates,
        funnel.positive_upgrades,
    ));
    if !funnel.rejection_reasons.is_empty() {
        ui.collapsing("Rejection breakdown", |ui| {
            for (reason, count) in &funnel.rejection_reasons {
                ui.label(format!("{} · {count}", pretty_recommendation(reason)));
            }
        });
    }
}

fn draw_addon_scan_result(ui: &mut egui::Ui, scan: &AddonUpgradeScan) {
    draw_upgrade_funnel(ui, &scan.funnel);
    if scan.candidates.is_empty() {
        ui.label("No legal components or augments for this slot.");
        return;
    }
    ui.small("Scan order uses modeled DPS deltas and survival. Unsupported DPS comparisons are provisional.");
    for candidate in &scan.candidates {
        let preview = &candidate.preview;
        ui.separator();
        ui.strong(format!(
            "{} · {}",
            super::strip_game_markup(&candidate.display_name),
            candidate.kind,
        ));
        ui.label(format!(
            "{} · {:+.1} survival · {:+.0} life",
            dps_delta_label(
                preview.practical_dps_delta_pct,
                preview.practical_dps_before
            ),
            preview.survival_delta,
            preview.life_delta,
        ));
        if candidate.fixes_resist_gap {
            ui.small("Reduces resist gaps");
        }
        ui.small(format!(
            "Damage confidence · {} -> {}",
            preview.confidence_before, preview.confidence_after,
        ));
    }
}

fn draw_scan_result(ui: &mut egui::Ui, scan: &SlotUpgradeScan) {
    draw_upgrade_funnel(ui, &scan.funnel);
    if scan.funnel.positive_upgrades == 0 {
        ui.label("No modeled improvements for this slot.");
        return;
    }
    ui.small("Scan order uses modeled DPS deltas, followed by survival. Unsupported DPS comparisons are provisional.");
    for candidate in &scan.candidates {
        if !(candidate.improves_dps || candidate.improves_survival || candidate.fixes_resist_gap) {
            continue;
        }
        let preview = &candidate.preview;
        ui.separator();
        ui.strong(super::strip_game_markup(&candidate.display_name));
        ui.label(format!(
            "{} · {:+.1} s survival · {:+.0} life · {}",
            dps_delta_label(
                preview.practical_dps_delta_pct,
                preview.practical_dps_before
            ),
            preview.survival_delta,
            preview.life_delta,
            if preview.fixes_resist_gap {
                "Reduces resist gaps"
            } else {
                "Resist gaps unchanged or worse"
            },
        ));
        ui.small(format!(
            "Seed {} · Instance {} · {}",
            candidate.item_seed, candidate.instance_id, candidate.source_kind
        ));
        ui.small(format!(
            "Damage confidence · {} -> {}",
            preview.confidence_before, preview.confidence_after
        ));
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
            survival_delta: 0.0,
            life_delta: 0.0,
            amount_for_plus_5pct_dps: None,
        };
        let mut report = StatWeightsReport {
            baseline_dps: 100.0,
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
            Some("Strongest DPS lever: +10% Attack Speed (+8.5% DPS)")
        );
        report.entries.drain(..2);
        assert!(strongest_dps_lever(&report).is_none());
        report.entries.push(weight("+100 OA", 2.0));
        report.baseline_dps = 0.0;
        assert!(strongest_dps_lever(&report).is_none());
    }

    #[test]
    fn ledger_records_are_localized_without_losing_source_context() {
        let mut display_name = |path: &str| match path {
            "records/items/modifier.dbr" => "Item modifier".into(),
            "records/skills/firestrike.dbr" => "Fire Strike".into(),
            _ => panic!("unexpected source record {path}"),
        };
        assert_eq!(
            localize_ledger_records(
                "records/items/modifier.dbr -> records/skills/firestrike.dbr flat fire",
                &mut display_name,
            ),
            "Item modifier -> Fire Strike flat fire"
        );
        assert_eq!(
            localize_ledger_records("Damage converted from physical", &mut display_name),
            "Damage converted from physical"
        );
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
    fn ledger_filter_matches_source_and_displayed_type_with_stage_constraint() {
        let line = CalcsLine {
            stage: "conversion".into(),
            damage_type: Some("Life".into()),
            key: "conversionPercent".into(),
            source: "records/items/test.dbr".into(),
            value: 15.0,
        };
        assert!(ledger_matches(&line, None, "vitality"));
        assert!(ledger_matches(&line, Some("conversion"), "test.dbr"));
        assert!(!ledger_matches(&line, Some("base"), "test.dbr"));
        assert!(!ledger_matches(&line, None, "missing"));
    }
}
