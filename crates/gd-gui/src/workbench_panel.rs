use super::{
    Application, Gui, OwnedCatalogKey, Page, ProductImproveRequest, RollMode, SLOTS, Slot, egui,
    load_owned_inventory, owned_catalog_stamp, pretty_recommendation, pretty_scenario, workspace,
};
use gd_app::workbench::{BuildDiagnostics, CalcsLine, ResistanceGap, SlotUpgradeScan};
use std::collections::BTreeSet;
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
    inventory: OwnedCatalogKey,
}

#[derive(Default, PartialEq)]
enum Tab {
    #[default]
    Lab,
    Calcs,
}

pub(super) struct DiagnosticsLifecycle {
    build_revision: u64,
    diagnostics: RevisionJob<DiagnosticsKey, BuildDiagnostics>,
    scan: RevisionJob<ScanKey, SlotUpgradeScan>,
    slot: Slot,
    tab: Tab,
    stage: Option<String>,
    ledger_query: String,
}

impl Default for DiagnosticsLifecycle {
    fn default() -> Self {
        Self {
            build_revision: 0,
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
        self.diagnostics.set_key(None);
        self.scan.set_key(None);
    }

    pub(super) fn is_busy(&self) -> bool {
        self.diagnostics.pending.is_some() || self.scan.pending.is_some()
    }
}

impl Gui {
    fn workbench_key(&self) -> Option<DiagnosticsKey> {
        self.app.as_ref()?;
        if self.loaded_game_dir.as_deref() != Some(self.game_dir.trim()) {
            return None;
        }
        Some(DiagnosticsKey {
            build_revision: self.workbench.build_revision,
            main_skill: self.build.as_ref()?.main_skill.clone()?,
            roll_mode: if self.imported_rolls {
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
        Some((
            self.app.clone()?,
            ProductImproveRequest {
                build: self.build.clone()?,
                roll_mode: key.roll_mode,
                survival: self.survival_config(&key.encounter),
                selected_encounter: Some(key.encounter.clone()),
                source_metadata: self.source_metadata.clone(),
                ..Default::default()
            },
        ))
    }

    pub(super) fn refresh_workbench(&mut self, ctx: &egui::Context) {
        let key = self.workbench_key();
        let inventory = self.current_owned_catalog_key();
        let scan_key = key.as_ref().and_then(|key| {
            let configured = [
                &inventory.player_path,
                &inventory.transfer_path,
                &inventory.gdia_path,
                &inventory.envelope_path,
            ]
            .into_iter()
            .any(|path| !path.is_empty());
            configured.then(|| ScanKey {
                diagnostics: key.clone(),
                slot: self.workbench.slot,
                inventory,
            })
        });
        let panel = &mut self.workbench;
        panel.scan.set_key(scan_key);
        panel.scan.poll();
        panel.diagnostics.set_key(key.clone());
        panel.diagnostics.poll();
        if panel.diagnostics.pending.is_none()
            && panel.diagnostics.result.is_none()
            && let Some(key) = &key
            && let Some((app, request)) = self.workbench_request(key)
        {
            self.workbench
                .diagnostics
                .start(ctx, move || app.diagnose_build(&request, 25.0));
        }
    }

    pub(super) fn draw_workbench_navigation(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if ui
            .selectable_label(self.page == Page::Workbench, "Lab & Calcs")
            .clicked()
        {
            self.navigate_to(Page::Workbench);
        }
    }

    pub(super) fn draw_workbench(&mut self, ui: &mut egui::Ui) {
        ui.heading("Lab & Calcs");
        let Some(key) = &self.workbench.diagnostics.key else {
            ui.label("Import a character or apply a build with a main attack to open the Lab.");
            return;
        };
        let encounter = pretty_scenario(&key.encounter);
        let rolls = if key.roll_mode == RollMode::Imported {
            "Imported rolls"
        } else {
            "Nominal rolls"
        };
        ui.small(format!("{encounter} · {rolls}"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.workbench.tab, Tab::Lab, "Lab");
            ui.selectable_value(&mut self.workbench.tab, Tab::Calcs, "Calcs");
        });
        ui.add_space(8.0);
        let Some(result) = &self.workbench.diagnostics.result else {
            ui.spinner();
            ui.label("Evaluating the current build…");
            return;
        };
        let diagnostics = match result {
            Ok(diagnostics) => diagnostics,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                if ui.button("Retry diagnostics").clicked() {
                    self.workbench.diagnostics.invalidate();
                }
                return;
            }
        };
        draw_confidence(ui, diagnostics, |record| self.localized_effect_name(record));
        match self.workbench.tab {
            Tab::Lab => {
                draw_resistances(ui, diagnostics);
                draw_defenses(ui, diagnostics, &encounter);
                draw_budgets(ui, diagnostics);
                self.draw_slot_scan(ui);
            }
            Tab::Calcs => draw_calcs(
                ui,
                diagnostics,
                &mut self.workbench.stage,
                &mut self.workbench.ledger_query,
            ),
        }
    }

    fn draw_slot_scan(&mut self, ui: &mut egui::Ui) {
        card(ui, "Instant slot upgrades", |ui| {
            let mut slot = self.workbench.slot;
            ui.horizontal_wrapped(|ui| {
                ui.label("Equipment slot");
                egui::ComboBox::from_id_salt("workbench_slot")
                    .selected_text(slot.name())
                    .show_ui(ui, |ui| {
                        for &candidate in SLOTS {
                            ui.selectable_value(&mut slot, candidate, candidate.name());
                        }
                    });
            });
            if slot != self.workbench.slot {
                self.workbench.slot = slot;
                self.refresh_workbench(ui.ctx());
            }
            let scan = &mut self.workbench.scan;
            let response = ui.add_enabled(
                scan.key.is_some() && scan.pending.is_none(),
                workspace::primary_button("Scan owned upgrades for slot"),
            );
            if scan.key.is_none() {
                ui.small(
                    "Configure a character save, stash, or inventory export to scan your items.",
                );
            }
            if response.clicked()
                && let Some(key) = scan.key.clone()
                && let Some((app, request)) = self.workbench_request(&key.diagnostics)
            {
                self.workbench.scan.start(ui.ctx(), move || {
                    let before = owned_catalog_stamp(&key.inventory)?;
                    let inventory = load_owned_inventory(app.model(), &key.inventory)?;
                    let result =
                        app.scan_owned_slot_upgrades(&request, key.slot, &inventory, 10)?;
                    anyhow::ensure!(
                        before == owned_catalog_stamp(&key.inventory)?,
                        "Owned inventory changed during the scan. Scan this slot again."
                    );
                    Ok(result)
                });
            }
            let scan = &mut self.workbench.scan;
            if scan.current_job_running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Evaluating owned copies…");
                    if ui.button("Cancel scan").clicked() {
                        scan.invalidate();
                    }
                });
            } else if scan.pending.is_some() {
                ui.small("Finishing the previous scan. Its results will be discarded.");
            }
            match &scan.result {
                Some(Ok(result)) => draw_scan_result(ui, result),
                Some(Err(error)) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                None => {}
            }
        });
    }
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

fn draw_confidence(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    effect_name: impl Fn(&str) -> Option<String>,
) {
    let confidence = &diagnostics.confidence;
    card(ui, "Confidence & unsupported effects", |ui| {
        if confidence.blocks_dps_ranking {
            ui.colored_label(AMBER, "Automated DPS ranking is withheld for this build.");
        }
        if confidence.sheet_and_resistances_available {
            ui.label("Sheet stats, resistances, defenses, energy and point budgets are available.");
        }
        ui.small(format!(
            "Damage confidence · Absolute {} · Relative {}",
            confidence.absolute_label, confidence.relative_label
        ));
        for effect in &confidence.unsupported_effects {
            let name = effect_name(&effect.record).unwrap_or_else(|| effect.mechanic.clone());
            ui.colored_label(AMBER, format!("{name} · {}", effect.relevance))
                .on_hover_text(&effect.record);
            ui.label(&effect.reason);
        }
        if !diagnostics.legality_errors.is_empty() {
            ui.collapsing("Build legality issues", |ui| {
                for issue in &diagnostics.legality_errors {
                    ui.label(issue);
                }
            });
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
    card(ui, "Resistance cap & overcap gaps", |ui| {
        ui.small(format!(
            "{} · +25 percentage points over cap target",
            diagnostics.difficulty
        ));
        egui::Grid::new("workbench_resistances")
            .striped(true)
            .show(ui, |ui| {
                for header in ["Resistance", "Sheet", "Cap", "Overcap", "Gap"] {
                    ui.strong(header);
                }
                ui.end_row();
                for gap in &diagnostics.resistance_gaps {
                    let (color, status) = resistance_status(gap);
                    ui.colored_label(color, damage_label(&gap.damage_type));
                    ui.label(format!("{:.1}%", gap.displayed));
                    ui.label(format!("{:.1}%", gap.cap));
                    ui.label(format!("{:+.1}", gap.overcap))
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
    card(ui, "Defensive & energy bottlenecks", |ui| {
        egui::Grid::new("workbench_defenses")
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
                    ("Life", format!("{:.0}", defenses.life)),
                    ("Offensive ability (OA)", format!("{:.0}", defenses.oa)),
                    ("Defensive ability (DA)", format!("{:.0}", defenses.da)),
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
                        "Sustained energy",
                        if defenses.energy_sustained_feasible {
                            "Sustainable".into()
                        } else {
                            format!("Deficit of {:.1}/s", defenses.energy_net_deficit_per_sec)
                        },
                    ),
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
            });
    });
}

fn draw_budgets(ui: &mut egui::Ui, diagnostics: &BuildDiagnostics) {
    let points = &diagnostics.point_headroom;
    card(ui, "Point budget headroom", |ui| {
        ui.small(if points.from_save_ceilings {
            "Save-derived ceilings"
        } else {
            "Hypothetical ceilings · maximum modeled quest rewards"
        });
        egui::Grid::new("workbench_points")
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

fn draw_calcs(
    ui: &mut egui::Ui,
    diagnostics: &BuildDiagnostics,
    stage: &mut Option<String>,
    query: &mut String,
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
        ui.small(&calcs.main_skill);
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
                .filter(|line| ledger_matches(line, Some(value), &query))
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
                        ui.label(format!("{ty} · {} · {:+.3}", line.key, line.value));
                        if !line.source.is_empty() {
                            ui.small(&line.source);
                        }
                    }
                });
        }
        if count == 0 {
            ui.label("No ledger entries match.");
        }
    });
}

fn draw_scan_result(ui: &mut egui::Ui, scan: &SlotUpgradeScan) {
    let funnel = &scan.funnel;
    ui.strong("Search funnel");
    ui.label(format!(
        "{} total → {} compatible → {} slot match → {} legal → {} modeled upgrades",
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
    if funnel.positive_upgrades == 0 {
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
            "Damage confidence · {} → {}",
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
        gap.cap_deficit = 0.0;
        gap.overcap_deficit = 3.5;
        assert_eq!(resistance_status(&gap), (AMBER, "3.5 pp to target".into()));
        gap.overcap_deficit = 0.0;
        assert_eq!(resistance_status(&gap), (GREEN, "Target met".into()));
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
