use super::{
    Application, Gui, OwnedCatalogKey, Page, ProductImproveRequest, RollMode, SLOTS, Slot, egui,
    load_owned_inventory, owned_catalog_stamp, palette, workspace,
};
use gd_app::workbench::{
    AddonUpgradeScan, BuildDiagnostics, CalcsLine, ChangePreview, DEFENSE_DAMAGE_TYPES,
    DefensiveDiagnostics, ResistanceGap, SkillPointScan, SlotUpgradeScan, StatWeightsReport,
};
use gd_model::{damage, items::ItemDb};
use std::collections::BTreeMap;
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
    stage: Option<LedgerStage>,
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
                }
                return;
            }
        };
        let diagnostics = &report.diagnostics;
        let mut scan_action = None;
        match self.workbench.tab {
            Tab::Lab => {
                ui.small(rolls);
                draw_headline_metrics(ui, diagnostics);
                draw_confidence(ui, diagnostics);
                let wide = ui.available_width() >= 900.0;
                let left = |ui: &mut egui::Ui| {
                    draw_resistances(ui, diagnostics);
                    draw_defenses(ui, diagnostics);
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
                        self.app.as_ref().map(|app| &app.model().items),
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
                draw_confidence(ui, diagnostics);
                let mut names = BTreeMap::new();
                // Resolve each distinct record once while rendering and filtering the ledger.
                let mut display_name = |record: &str| {
                    names
                        .entry(record.to_string())
                        .or_insert_with(|| {
                            self.localized_effect_name(record)
                                .filter(|name| !name.to_ascii_lowercase().contains(".dbr"))
                                .map_or_else(String::new, |name| super::strip_game_markup(&name))
                        })
                        .clone()
                };
                // The ledger controls are the only mutable state during this render.
                let mut stage = self.workbench.stage;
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
    card(ui, "Slot Upgrades", |ui| {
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
        ui.add_space(4.0);
        body(ui);
    });
    ui.add_space(8.0);
}

fn draw_headline_metrics(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let defenses = &diagnostics.defenses;
    let breakdown = &diagnostics.defense_breakdown;
    let blocked = diagnostics.confidence.blocks_dps_ranking;
    let (resist_color, resist_value, resist_note) =
        resistance_summary(&diagnostics.resistance_gaps);
    let (energy_color, energy_value) = energy_status(defenses);
    let worst_max_hit = DEFENSE_DAMAGE_TYPES
        .iter()
        .zip(breakdown.max_hit_by_type)
        .filter(|(_, value)| value.is_finite())
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let ehp_note = match worst_max_hit {
        Some((&ty, value)) => format!(
            "Lowest max hit · {:.0} ({})",
            value,
            damage_label(damage::type_name(ty))
        ),
        None => "Analytical defense pool".into(),
    };
    let ehp_color = if worst_max_hit.is_some_and(|(_, value)| value <= f64::from(defenses.life)) {
        AMBER
    } else {
        GREEN
    };
    let cards = [
        (
            "Damage",
            if diagnostics.practical_dps >= 1000.0 {
                format!("{:.0}", diagnostics.practical_dps)
            } else {
                format!("{:.1}", diagnostics.practical_dps)
            },
            if blocked {
                "Modeled DPS · Incomplete".into()
            } else {
                "Practical DPS".into()
            },
            workspace::ACCENT,
            if blocked { AMBER } else { workspace::MUTED },
        ),
        (
            "Effective Hit Pool",
            format!("{:.0}", breakdown.ehp_reference),
            ehp_note,
            ehp_color,
            workspace::MUTED,
        ),
        (
            "Life & Recovery",
            format!("{:.0}", defenses.life),
            format!(
                "{:.0}/s ({:.0} regen + {:.0} leech)",
                breakdown.total_recovery_per_sec,
                breakdown.life_regen_per_sec,
                breakdown.leech_per_sec
            ),
            palette::damage_color("Vitality"),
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
    let columns = if ui.available_width() >= 960.0 { 5 } else { 3 };
    for chunk in cards.chunks(columns) {
        ui.columns(chunk.len(), |cols| {
            for (ui, (title, value, note, color, note_color)) in cols.iter_mut().zip(chunk) {
                workspace::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(78.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(
                        egui::RichText::new(*title)
                            .small()
                            .strong()
                            .color(workspace::MUTED),
                    );
                    ui.label(egui::RichText::new(value).size(18.0).strong().color(*color));
                    if !note.is_empty() {
                        ui.label(egui::RichText::new(note).small().color(*note_color));
                    }
                });
            }
        });
        ui.add_space(4.0);
    }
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
                for header in ["Resistance", "Sheet", "To cap", "Overcap", "Status"] {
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
                    ui.add(
                        egui::ProgressBar::new((gap.displayed / gap.cap.max(1.0)).clamp(0.0, 1.0))
                            .desired_width(54.0)
                            .desired_height(5.0)
                            .fill(type_color),
                    )
                    .on_hover_text(format!("{:.1}% cap", gap.cap));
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
        let bar_width = (ui.available_width() - 220.0).clamp(60.0, 220.0);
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

fn draw_budgets(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let points = &diagnostics.point_headroom;
    card(ui, "Available Points", |ui| {
        ui.small(if points.from_save_ceilings {
            "Points earned by this character"
        } else {
            "Includes all quest reward points"
        });
        egui::Grid::new("workbench_points")
            .num_columns(4)
            .min_col_width(((ui.available_width() - 24.0) / 4.0).min(93.0))
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for label in ["Points", "Spent", "Total", "Remaining"] {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LedgerStage {
    Base,
    Conversions,
    Multipliers,
    CritSpeed,
    Resistance,
    Final,
}

impl LedgerStage {
    const ALL: [Self; 6] = [
        Self::Base,
        Self::Conversions,
        Self::Multipliers,
        Self::CritSpeed,
        Self::Resistance,
        Self::Final,
    ];

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Base => ("Base", "Base Damage"),
            Self::Conversions => ("Conversions", "Conversions"),
            Self::Multipliers => ("Multipliers", "Damage Multipliers"),
            Self::CritSpeed => ("Crit & Speed", "Crit & Speed"),
            Self::Resistance => ("Resist Shred", "Resistance Shred"),
            Self::Final => ("Final", "Final Output"),
        }
    }

    fn includes(self, stage: &str) -> bool {
        match self {
            Self::Base => stage == "base",
            Self::Conversions => stage == "conversion",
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
        "conversion" if key.ends_with(":armorpiercing") => "Armor piercing",
        "conversion" => "Conversion bonus",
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
        "base" | "conversion" => format!("{value:+.1}"),
        _ => format!("{value:.1}"),
    }
}

fn ledger_breakdown(line: &CalcsLine) -> String {
    let key = line.key.as_str();
    let note = match line.stage.as_str() {
        "base" if key.contains(":weapon:") => "Base weapon damage per hit",
        "base" if line.source.contains("1/3 each") => "One third of a flat elemental bonus",
        "base" => "Flat damage added per hit",
        "conversion" => {
            let from = line
                .damage_type
                .as_deref()
                .map(damage_label)
                .unwrap_or("damage");
            let to = key
                .split(':')
                .nth(2)
                .and_then(|part| part.parse::<usize>().ok())
                .and_then(|index| damage::TYPE_NAMES.get(index))
                .map_or("another type", |name| damage_label(name));
            let percent = line.source.split_whitespace().find_map(|part| {
                part.strip_suffix('%')
                    .and_then(|part| part.parse::<f32>().ok())
            });
            return match percent {
                Some(percent) => format!("{percent:.1}% of {from} becomes {to}"),
                None => format!("{from} becomes {to}"),
            };
        }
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
    ui.strong("Damage Split by Type");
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

fn draw_calcs(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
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
        if let Some(calcs) = calcs {
            ui.separator();
            draw_damage_split(ui, calcs);
        } else {
            ui.small("A damage breakdown is unavailable for this attack.");
        }
    });

    let Some(calcs) = &diagnostics.calcs else {
        return;
    };
    card(ui, "Damage Walkthrough", |ui| {
        ui.small("Step-by-step calculation from base damage through conversions, bonuses, crits, and enemy resistance.");
        ui.add_space(4.0);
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
        .filter(|entry| entry.dps_delta_pct.is_finite() && entry.dps_delta_pct >= 0.05)
        .max_by(|a, b| a.dps_delta_pct.total_cmp(&b.dps_delta_pct))?;
    Some(format!(
        "Largest DPS gain · {} ({:+.1}% DPS)",
        entry.stat_label, entry.dps_delta_pct
    ))
}

fn draw_stat_weights(ui: &mut egui::Ui, report: &LabReport) {
    card(ui, "Stat Weights", |ui| {
        if report.diagnostics.confidence.blocks_dps_ranking {
            ui.colored_label(AMBER, "DPS changes are estimates.");
        }
        let weights = match &report.weights {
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
            .num_columns(5)
            .spacing([8.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Stat", "Test", "DPS Δ", "EHP Δ"] {
                    ui.strong(heading);
                }
                ui.strong("For +5% DPS").on_hover_text(
                    "Estimated from a small change to this build. Actual gains can vary at caps and breakpoints.",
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
