use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use eframe::egui;
use egui_plot::{Legend, Plot, Points};
use gd_app::{Application, ProductImproveRequest, ProductImproveResult, ProductOperationHandle};
use gd_model::build_policy::{LockSpec, SlotBaseState, SlotGearPolicy, Subsystem, UserPolicy};
use gd_model::build_spec::Build;
use gd_model::items::SLOTS;
use gd_model::rolls::RollMode;
use gd_survival::{SurvivalConfig, default_scenarios};

const SCENARIOS: [&str; 6] = [
    "trash-aoe",
    "fast-small-hits",
    "large-burst",
    "spell-burst",
    "sustained-boss",
    "celestial",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunState {
    Empty,
    Ready,
    Running,
    Complete,
    Canceled,
    Error,
}

impl Default for RunState {
    fn default() -> Self {
        Self::Empty
    }
}

struct Gui {
    app: Option<Application>,
    game_dir: String,
    save_path: String,
    transfer_path: String,
    gdia_path: String,
    envelope_path: String,
    main_skill: String,
    character_name: String,
    build: Option<Build>,
    source_metadata: Option<serde_json::Value>,
    difficulty: usize,
    aggregation: usize,
    owned_sources: bool,
    imported_rolls: bool,
    encounter: String,
    floor: String,
    selector_text: String,
    domain_allowed: [bool; 7],
    locked_slots: Vec<String>,
    lock_fragments: String,
    budget_gear: String,
    budget_skills: String,
    budget_attributes: String,
    budget_components: String,
    budget_augments: String,
    budget_devotions: String,
    budget: String,
    timeout: String,
    operation: Option<ProductOperationHandle>,
    progress: Option<gd_app::ProductTelemetry>,
    result: Option<ProductImproveResult>,
    selected: Option<usize>,
    state: RunState,
    error: Option<String>,
    status: String,
}

impl Default for Gui {
    fn default() -> Self {
        Self {
            encounter: "sustained-boss".into(),
            budget: "500".into(),
            timeout: "60".into(),
            ..Self::empty()
        }
    }
}

impl Gui {
    fn empty() -> Self {
        Self {
            app: None,
            game_dir: String::new(),
            save_path: String::new(),
            transfer_path: String::new(),
            gdia_path: String::new(),
            envelope_path: String::new(),
            main_skill: String::new(),
            character_name: String::new(),
            build: None,
            source_metadata: None,
            difficulty: 0,
            aggregation: 0,
            owned_sources: false,
            imported_rolls: false,
            encounter: String::new(),
            floor: String::new(),
            selector_text: String::new(),
            domain_allowed: [false; 7],
            locked_slots: Vec::new(),
            lock_fragments: String::new(),
            budget_gear: String::new(),
            budget_skills: String::new(),
            budget_attributes: String::new(),
            budget_components: String::new(),
            budget_augments: String::new(),
            budget_devotions: String::new(),
            budget: String::new(),
            timeout: String::new(),
            operation: None,
            progress: None,
            result: None,
            selected: None,
            state: RunState::Empty,
            error: None,
            status: String::new(),
        }
    }
}

impl Gui {
    fn ensure_scenario(&mut self) {
        if self.encounter.is_empty() {
            self.encounter = "sustained-boss".to_string();
        }
    }

    fn load_model(&mut self) {
        match gd_app::load_model(Path::new(self.game_dir.trim())) {
            Ok(model) => {
                self.app = Some(Application::new(model));
                self.status = "Game data loaded. Import a player save.".into();
                self.error = None;
            }
            Err(error) => self.set_error(format!("Could not load game data: {error:#}")),
        }
    }

    fn import_character(&mut self) {
        let Some(app) = &self.app else {
            self.set_error("Load the Grim Dawn game data directory first.".into());
            return;
        };
        let path = Path::new(self.save_path.trim());
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(error) => {
                self.set_error(format!("Could not read player save: {error}"));
                return;
            }
        };
        let main_skill = (!self.main_skill.trim().is_empty()).then_some(self.main_skill.trim());
        let imported = match gd_app::import_save_spec(app.model(), &data, path, main_skill) {
            Ok(imported) => imported,
            Err(error) => {
                self.set_error(format!("Could not import player save: {error:#}"));
                return;
            }
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let mut trees = app.model().trees.clone();
        let (build, parsed_skill, _, _) = match gd_app::parse_build_spec(
            &imported.spec,
            &app.model().store,
            &mut vocab,
            &mut trees,
            &app.model().items,
            &app.model().devotions,
        ) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.set_error(format!("Imported save is not a usable build: {error:#}"));
                return;
            }
        };
        self.character_name = imported.character.name.clone();
        self.main_skill = parsed_skill.unwrap_or_default();
        self.source_metadata = imported.spec.get("source").cloned();
        self.build = Some(build);
        self.state = RunState::Ready;
        self.error = None;
        self.status = format!(
            "Imported {} (game data {}).",
            self.character_name, imported.game_version
        );
    }

    fn request(&self) -> Result<ProductImproveRequest> {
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
                policy.gear.slots.insert(
                    slot.name().into(),
                    SlotGearPolicy {
                        base: SlotBaseState::Frozen,
                        ..Default::default()
                    },
                );
            }
        }
        policy.gear.legacy_locks = self
            .lock_fragments
            .split(',')
            .map(str::trim)
            .filter(|fragment| !fragment.is_empty())
            .map(parse_lock)
            .collect::<Result<Vec<_>>>()?;
        let only = if !self.selector_text.trim().is_empty() {
            Some(self.selector_text.trim().to_string())
        } else {
            let selected: Vec<_> = Subsystem::ALL
                .iter()
                .zip(self.domain_allowed)
                .filter_map(|(subsystem, allowed)| allowed.then_some(subsystem.name()))
                .collect();
            (!selected.is_empty()).then_some(selected.join(","))
        };
        let selected_subsystems = if self.selector_text.trim().is_empty() {
            Subsystem::ALL
                .iter()
                .zip(self.domain_allowed)
                .filter_map(|(subsystem, allowed)| allowed.then_some(*subsystem))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        policy.change_budgets.max_gear_base_changes =
            parse_opt_u32(&self.budget_gear, "gear base changes")?;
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
            let envelope = if self.envelope_path.trim().is_empty() {
                None
            } else {
                Some(
                    std::fs::read_to_string(self.envelope_path.trim())
                        .with_context(|| "could not read inventory envelope")?,
                )
            };
            Some(gd_app::OwnedSources {
                envelope,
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
        Ok(ProductImproveRequest {
            build,
            roll_mode: if self.imported_rolls {
                RollMode::Imported
            } else {
                RollMode::Nominal
            },
            policy,
            only,
            improve_subsystems: (!selected_subsystems.is_empty()).then_some(selected_subsystems),
            survival,
            selected_encounter: Some(self.encounter.clone()),
            owned,
            budget_evals: Some(budget),
            timeout: std::time::Duration::from_secs(timeout),
            source_metadata: self.source_metadata.clone(),
            policy_metadata: None,
            ..Default::default()
        })
    }

    fn start(&mut self) {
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
        match app.start_product_improve(request) {
            Ok(operation) => {
                self.operation = Some(operation);
                self.result = None;
                self.selected = None;
                self.progress = None;
                self.state = RunState::Running;
                self.error = None;
                self.status = "Searching the five bounded preferences…".into();
            }
            Err(error) => self.set_error(format!("Could not start search: {error:#}")),
        }
    }

    fn poll_operation(&mut self) {
        let Some(operation) = &mut self.operation else {
            return;
        };
        self.progress = operation.progress();
        if let Some(done) = operation.try_join() {
            self.operation = None;
            match done {
                Ok(result) => {
                    self.state = match result.status {
                        gd_app::ProductRunStatus::Completed => RunState::Complete,
                        gd_app::ProductRunStatus::Canceled => RunState::Canceled,
                    };
                    self.status = if self.state == RunState::Complete {
                        "Search complete. Select an alternative to inspect it.".into()
                    } else {
                        "Search canceled. Only the verified baseline is shown.".into()
                    };
                    self.result = Some(result);
                }
                Err(error) => self.set_error(format!("Search failed: {error:#}")),
            }
        }
    }

    fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.state = RunState::Error;
        self.status = "No result was created.".into();
    }

    fn browse_file(current: &str, filter: &'static str) -> Option<String> {
        let mut dialog = rfd::FileDialog::new().add_filter(filter, &[filter]);
        if !current.is_empty() {
            dialog = dialog.set_directory(current);
        }
        dialog.pick_file().map(|path| path.display().to_string())
    }

    fn draw_import(&mut self, ui: &mut egui::Ui) {
        ui.heading("1. Import character and data");
        ui.horizontal(|ui| {
            ui.label("Game data directory");
            ui.text_edit_singleline(&mut self.game_dir);
            if ui.button("Choose…").clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                    self.game_dir = path.display().to_string();
                }
            }
            if ui.button("Load data").clicked() {
                self.load_model();
            }
        });
        ui.horizontal(|ui| {
            ui.label("player.gdc");
            ui.text_edit_singleline(&mut self.save_path);
            if ui.button("Choose…").clicked() {
                if let Some(path) = Self::browse_file(&self.save_path, "gdc") {
                    self.save_path = path;
                }
            }
            if ui.button("Import").clicked() {
                self.import_character();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Main skill");
            ui.text_edit_singleline(&mut self.main_skill);
            ui.label("(path or name fragment; required)");
        });
        if !self.character_name.is_empty() {
            ui.label(format!("Character: {}", self.character_name));
        }
        ui.checkbox(&mut self.owned_sources, "Use exact owned inventory sources");
        if self.owned_sources {
            ui.horizontal(|ui| {
                ui.label("Transfer stash");
                ui.text_edit_singleline(&mut self.transfer_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.transfer_path, "gst") {
                        self.transfer_path = path;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("GDIA export");
                ui.text_edit_singleline(&mut self.gdia_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.gdia_path, "json") {
                        self.gdia_path = path;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Inventory envelope");
                ui.text_edit_singleline(&mut self.envelope_path);
                if ui.button("Choose…").clicked() {
                    if let Some(path) = Self::browse_file(&self.envelope_path, "json") {
                        self.envelope_path = path;
                    }
                }
            });
        }
        egui::ComboBox::from_label("Roll/source mode")
            .selected_text(if self.imported_rolls {
                "Imported exact rolls"
            } else {
                "Hypothetical/nominal"
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.imported_rolls, false, "Hypothetical/nominal");
                ui.selectable_value(&mut self.imported_rolls, true, "Imported exact rolls");
            });
    }

    fn draw_assumptions(&mut self, ui: &mut egui::Ui) {
        ui.heading("2. Encounter and allowed changes");
        self.ensure_scenario();
        egui::ComboBox::from_label("Selected encounter")
            .selected_text(&self.encounter)
            .show_ui(ui, |ui| {
                for scenario in SCENARIOS {
                    ui.selectable_value(&mut self.encounter, scenario.to_string(), scenario);
                }
            });
        ui.horizontal(|ui| {
            ui.label("Survival floor (seconds, optional)");
            ui.text_edit_singleline(&mut self.floor);
            ui.label("Execution: practical profile (shared evaluator default)");
        });
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("Difficulty")
                .selected_text(["Ascendant", "Ultimate", "Elite", "Normal"][self.difficulty.min(3)])
                .show_ui(ui, |ui| {
                    for (index, label) in ["Ascendant", "Ultimate", "Elite", "Normal"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.difficulty, index, *label);
                    }
                });
            egui::ComboBox::from_label("Scenario aggregation")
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
        });
        ui.label("Allowed domains");
        ui.horizontal_wrapped(|ui| {
            for (index, subsystem) in Subsystem::ALL.iter().enumerate() {
                ui.checkbox(&mut self.domain_allowed[index], subsystem.name());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Arbitrary selectors");
            ui.text_edit_singleline(&mut self.selector_text);
        });
        ui.small(
            "Examples: base:Head,component:Ring1,skills. Leave empty to use the domain checkboxes.",
        );
        ui.label("Freeze individual slots");
        ui.horizontal_wrapped(|ui| {
            for slot in SLOTS {
                let name = slot.name().to_string();
                let mut frozen = self.locked_slots.iter().any(|current| current == &name);
                if ui.checkbox(&mut frozen, slot.name()).changed() {
                    if frozen {
                        self.locked_slots.push(name);
                    } else {
                        self.locked_slots.retain(|current| current != &name);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Required locked item fragments");
            ui.text_edit_singleline(&mut self.lock_fragments);
        });
        ui.small("Use fragment or fragment:count, separated by commas.");
        egui::Grid::new("change-budgets")
            .striped(true)
            .show(ui, |ui| {
                ui.label("Change budget (blank = unrestricted)");
                ui.label("Maximum");
                ui.end_row();
                budget_row(ui, "Gear base changes", &mut self.budget_gear);
                budget_row(ui, "Skill points moved", &mut self.budget_skills);
                budget_row(ui, "Attribute points moved", &mut self.budget_attributes);
                budget_row(ui, "Component changes", &mut self.budget_components);
                budget_row(ui, "Augment changes", &mut self.budget_augments);
                budget_row(ui, "Devotion stars different", &mut self.budget_devotions);
            });
        ui.horizontal(|ui| {
            ui.label("Search evaluations");
            ui.text_edit_singleline(&mut self.budget);
            ui.label("Timeout seconds");
            ui.text_edit_singleline(&mut self.timeout);
        });
    }

    fn draw_run(&mut self, ui: &mut egui::Ui) {
        ui.heading("3. Improve and compare");
        ui.horizontal(|ui| {
            if self.operation.is_some() {
                if ui.button("Cancel search").clicked() {
                    if let Some(operation) = &self.operation {
                        operation.cancel();
                    }
                    self.status =
                        "Cancellation requested; finishing the current search boundary…".into();
                }
            } else if ui.button("Run improvement search").clicked() {
                self.start();
            }
            if let Some(progress) = &self.progress {
                ui.label(format!(
                    "{}: {} / {} chains, {} search evaluations",
                    progress.phase,
                    progress.chains_completed,
                    progress.chains_total,
                    progress.search_evals
                ));
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        ui.label(&self.status);
    }

    fn draw_results(&mut self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else { return };
        ui.heading("Damage–survival front");
        ui.label(format!(
            "Baseline: {:.1} practical DPS, {:.1}s {} survival",
            result.baseline.metrics.practical_dps,
            result.baseline.metrics.selected_encounter_survival,
            result.product_assumptions.encounter
        ));
        let baseline = Points::new(vec![[
            result.baseline.metrics.practical_dps as f64,
            result.baseline.metrics.selected_encounter_survival as f64,
        ]])
        .name("Baseline")
        .color(egui::Color32::WHITE)
        .radius(7.0);
        Plot::new("damage-survival")
            .legend(Legend::default())
            .x_axis_label("Practical DPS")
            .y_axis_label("Selected-encounter survival (seconds)")
            .height(280.0)
            .show(ui, |plot_ui| {
                plot_ui.points(baseline);
                for (index, alternative) in result.alternatives.iter().enumerate() {
                    let color = if self.selected == Some(index) {
                        egui::Color32::YELLOW
                    } else {
                        egui::Color32::from_rgb(80, 180, 255)
                    };
                    plot_ui.points(
                        Points::new(vec![[
                            alternative.inspection.metrics.practical_dps as f64,
                            alternative.inspection.metrics.selected_encounter_survival as f64,
                        ]])
                        .name(format!("Alternative {}", index + 1))
                        .color(color)
                        .radius(if self.selected == Some(index) {
                            7.0
                        } else {
                            4.0
                        }),
                    );
                }
            });
        ui.label("Select an alternative");
        for (index, alternative) in result.alternatives.iter().enumerate() {
            let label = format!(
                "Alternative {} — {:.1} DPS, {:.1}s survival",
                index + 1,
                alternative.inspection.metrics.practical_dps,
                alternative.inspection.metrics.selected_encounter_survival
            );
            if ui
                .selectable_label(self.selected == Some(index), label)
                .clicked()
            {
                self.selected = Some(index);
            }
        }
        if let Some(index) = self.selected {
            if let Some(alternative) = result.alternatives.get(index) {
                self.draw_inspection(ui, result, alternative);
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Save selected build JSON…").clicked() {
                self.save_selected_build();
            }
            if ui.button("Save complete front JSON…").clicked() {
                self.save_front();
            }
        });
    }

    fn draw_inspection(
        &self,
        ui: &mut egui::Ui,
        result: &ProductImproveResult,
        alternative: &gd_app::ProductAlternative,
    ) {
        ui.separator();
        ui.heading("Alternative inspection");
        ui.label(format!(
            "Identity {:016x}; canonical build {:016x}",
            alternative.identity_hash, alternative.inspection.canonical_build_hash
        ));
        ui.label(format!(
            "DPS {:.1} ({:+.1}), survival {:.1}s ({:+.1})",
            alternative.inspection.metrics.practical_dps,
            alternative.inspection.metrics.practical_dps - result.baseline.metrics.practical_dps,
            alternative.inspection.metrics.selected_encounter_survival,
            alternative.inspection.metrics.selected_encounter_survival
                - result.baseline.metrics.selected_encounter_survival
        ));
        egui::CollapsingHeader::new("Required changes and confidence")
            .default_open(true)
            .show(ui, |ui| {
                ui.monospace(alternative.delta.render_text());
                ui.monospace(alternative.inspection.confidence.render());
            });
        egui::CollapsingHeader::new("Burst and sustain by scenario")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("scenario-details")
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label("Scenario");
                        ui.label("TTW sustain");
                        ui.label("Sustain/s");
                        ui.label("Burst p99");
                        ui.label("With CB");
                        ui.label("No CB");
                        ui.end_row();
                        for outcome in &alternative.inspection.survival.outcomes {
                            ui.label(&outcome.scenario);
                            ui.label(format!("{:.1}s", outcome.time_to_death_sustain_seconds));
                            ui.label(format!("{:.1}", outcome.sustain_per_sec));
                            ui.label(format!("{:.1} dmg", outcome.burst_damage_percentile));
                            ui.label(if outcome.burst_survived {
                                "survives"
                            } else {
                                "fails"
                            });
                            ui.label(if outcome.burst_survived_no_cb {
                                "survives"
                            } else {
                                "fails"
                            });
                            ui.end_row();
                        }
                    });
            });
        egui::CollapsingHeader::new("Energy recovery and provenance").show(ui, |ui| {
            let energy = &alternative.inspection.constraint.energy;
            ui.label(format!(
                "Energy: {:.1}/s cost, {:.1}s recovery, sustained feasible={}",
                energy.sustained_cost_per_sec, energy.recovery_seconds, energy.sustained_feasible
            ));
            ui.monospace(
                serde_json::to_string_pretty(&alternative.inspection.provenance)
                    .unwrap_or_else(|_| "provenance unavailable".into()),
            );
            ui.label(format!(
                "Roll mode: {:?}; data fingerprints: {:?}",
                result.product_assumptions.roll_mode,
                result.product_assumptions.source_fingerprints
            ));
        });
    }

    fn save_front(&mut self) {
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
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_operation();
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("gdmm — improve an existing character");
            ui.label(
                "All values and recommendations come from the shared evaluator/search boundary.",
            );
            self.draw_import(ui);
            ui.separator();
            self.draw_assumptions(ui);
            ui.separator();
            self.draw_run(ui);
            ui.separator();
            self.draw_results(ui);
        });
        if self.operation.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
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

fn budget_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.text_edit_singleline(value);
    ui.end_row();
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "gdmm improve",
        options,
        Box::new(|_cc| Ok(Box::<Gui>::default())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_requires_import_and_progress_is_empty() {
        let gui = Gui::default();
        assert_eq!(gui.state, RunState::Empty);
        assert!(gui.operation.is_none());
        assert!(gui.result.is_none());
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
}
