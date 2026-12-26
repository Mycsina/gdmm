use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{ArgGroup, Args, ValueEnum, builder::NonEmptyStringValueParser};
use gd_app::workbench::{
    AddonUpgradeScan, BuildDiagnostics, CalcsBreakdown, ChangeMutation, ChangePreview,
    SkillPointScan, SlotUpgradeScan, StatWeightsReport, UpgradeFunnel,
};
use gd_app::{Application, ProductImproveRequest};
use gd_evaluator::quality::Difficulty;
use gd_model::inventory::InventorySnapshot;
use gd_model::items::{ItemDb, SLOTS, Slot};
use gd_model::rolls::RollMode;
use serde::Serialize;

#[derive(Clone, Copy, ValueEnum)]
enum DifficultyArg {
    Normal,
    Elite,
    Ultimate,
}

impl From<DifficultyArg> for Difficulty {
    fn from(value: DifficultyArg) -> Self {
        match value {
            DifficultyArg::Normal => Self::Normal,
            DifficultyArg::Elite => Self::Elite,
            DifficultyArg::Ultimate => Self::Ultimate,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum RollModeArg {
    Nominal,
    Imported,
}

impl From<RollModeArg> for RollMode {
    fn from(value: RollModeArg) -> Self {
        match value {
            RollModeArg::Nominal => Self::Nominal,
            RollModeArg::Imported => Self::Imported,
        }
    }
}

#[derive(Args)]
struct BuildArgs {
    /// Path to a JSON build spec.
    spec: PathBuf,
    /// Encounter used for the selected survival score.
    #[arg(long, default_value = "sustained-boss", value_parser = gd_survival::Scenario::PRESETS)]
    encounter: String,
    /// Override the build spec's difficulty.
    #[arg(long, value_enum)]
    difficulty: Option<DifficultyArg>,
    /// Emit the full workbench report as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub(crate) struct DiagnoseArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Target resistance overcap in percentage points.
    #[arg(long, default_value = "25", value_parser = parse_overcap)]
    overcap: f32,
    /// Override the roll mode inferred from the presence of saved roll seeds.
    #[arg(long, value_enum)]
    roll_mode: Option<RollModeArg>,
    /// Show local finite-difference stat weights.
    #[arg(long)]
    weights: bool,
    /// Show the top one-point skill upgrades.
    #[arg(long)]
    skills: bool,
}

#[derive(Args)]
#[command(group(ArgGroup::new("inventory").required(true).multiple(true)
    .args(["item_pool", "player", "transfer", "gdia", "addons"])))]
pub(crate) struct UpgradesArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Equipment slot to scan (for example, head, ring2, or main-hand).
    #[arg(long, value_parser = parse_slot)]
    slot: Slot,
    /// Physical item-pool JSON or inventory envelope.
    #[arg(long, conflicts_with_all = ["player", "transfer", "gdia"])]
    item_pool: Option<PathBuf>,
    /// Read owned items from a player.gdc save.
    #[arg(long)]
    player: Option<PathBuf>,
    /// Read owned items from a transfer stash. May be repeated.
    #[arg(long)]
    transfer: Vec<PathBuf>,
    /// Read owned items from a GDIA JSON export.
    #[arg(long)]
    gdia: Option<PathBuf>,
    /// Scan components and augments from the game catalog.
    #[arg(long, conflicts_with_all = ["item_pool", "player", "transfer", "gdia"])]
    addons: bool,
    /// Maximum ranked rows to return (0 returns all rows).
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

#[derive(Args)]
#[command(
    group(ArgGroup::new("mutation").required(true).multiple(true)
        .args(["equip", "component", "augment", "skill", "physique", "cunning", "spirit", "devotion_star"])),
    group(ArgGroup::new("single_change").args(["equip", "component", "augment", "skill", "devotion_star"])
        .conflicts_with_all(["physique", "cunning", "spirit"])),
    group(ArgGroup::new("gear_change").args(["equip", "component", "augment"]))
)]
pub(crate) struct PreviewArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Equipment slot to change.
    #[arg(long, value_parser = parse_slot, requires = "gear_change")]
    slot: Option<Slot>,
    /// Equip a base item by its exact record path.
    #[arg(long, requires = "slot", value_parser = NonEmptyStringValueParser::new())]
    equip: Option<String>,
    /// Set a component by record path, or pass an empty string to remove it.
    #[arg(long, requires = "slot")]
    component: Option<String>,
    /// Set an augment by record path, or pass an empty string to remove it.
    #[arg(long, requires = "slot")]
    augment: Option<String>,
    /// Skill record path.
    #[arg(long, requires = "rank", value_parser = NonEmptyStringValueParser::new())]
    skill: Option<String>,
    /// New number of invested skill points (0 removes the allocation).
    #[arg(long, requires = "skill")]
    rank: Option<u8>,
    /// Physique point delta. Can be combined with cunning and spirit.
    #[arg(long, allow_negative_numbers = true)]
    physique: Option<i16>,
    /// Cunning point delta.
    #[arg(long, allow_negative_numbers = true)]
    cunning: Option<i16>,
    /// Spirit point delta.
    #[arg(long, allow_negative_numbers = true)]
    spirit: Option<i16>,
    /// Devotion star record path.
    #[arg(long, requires = "allocate", value_parser = NonEmptyStringValueParser::new())]
    devotion_star: Option<String>,
    /// Allocate (true) or remove (false) the devotion star.
    #[arg(long, requires = "devotion_star", action = clap::ArgAction::Set)]
    allocate: Option<bool>,
}

impl PreviewArgs {
    fn into_mutation(self) -> Result<(BuildArgs, ChangeMutation)> {
        let mutation = match (self.slot, self.equip, self.component, self.augment) {
            (Some(slot), Some(base_record), None, None) => {
                ChangeMutation::EquipBaseItem { slot, base_record }
            }
            (Some(slot), None, Some(record), None) => ChangeMutation::SetComponent {
                slot,
                component_record: (!record.is_empty()).then_some(record),
            },
            (Some(slot), None, None, Some(record)) => ChangeMutation::SetAugment {
                slot,
                augment_record: (!record.is_empty()).then_some(record),
            },
            _ => match (self.skill, self.rank, self.devotion_star, self.allocate) {
                (Some(skill_path), Some(points), None, None) => {
                    ChangeMutation::SetSkillRank { skill_path, points }
                }
                (None, None, Some(star_path), Some(allocated)) => {
                    ChangeMutation::ToggleDevotionStar {
                        star_path,
                        allocated,
                    }
                }
                _ if self.physique.is_some() || self.cunning.is_some() || self.spirit.is_some() => {
                    ChangeMutation::AdjustAttributes {
                        physique: self.physique.unwrap_or_default(),
                        cunning: self.cunning.unwrap_or_default(),
                        spirit: self.spirit.unwrap_or_default(),
                    }
                }
                _ => bail!("preview requires one complete build change"),
            },
        };
        Ok((self.build, mutation))
    }
}

fn parse_slot(value: &str) -> Result<Slot, String> {
    let compact = |name: &str| name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    let value = compact(value);
    SLOTS
        .iter()
        .copied()
        .find(|slot| compact(slot.name()) == value)
        .ok_or_else(|| {
            let names: Vec<_> = SLOTS.iter().map(Slot::name).collect();
            format!("expected one of {}", names.join(", "))
        })
}

fn parse_overcap(value: &str) -> Result<f32, String> {
    value
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| "overcap must be a finite nonnegative number".to_string())
}

impl BuildArgs {
    fn load(
        &self,
        game_dir: &Path,
        roll_mode: Option<RollModeArg>,
        for_inspection: bool,
    ) -> Result<(Application, ProductImproveRequest)> {
        let raw = std::fs::read(&self.spec)
            .with_context(|| format!("reading build spec {}", self.spec.display()))?;
        let spec: serde_json::Value = serde_json::from_slice(&raw)
            .with_context(|| format!("parsing build spec {}", self.spec.display()))?;
        let difficulty = match self.difficulty {
            Some(value) => value.into(),
            None => super::build_spec_difficulty(&spec)?,
        };
        let survival = super::tradeoff_survival_config(&self.encounter, &[], difficulty)?;
        let mut model = gd_app::load_model(game_dir)?;
        let parse = if for_inspection {
            |spec, store, vocab, trees, items, devotions| {
                gd_app::parser::parse_build_spec_for_inspection(
                    spec, store, vocab, trees, items, devotions,
                )
                .map(|(parsed, _warning)| parsed)
            }
        } else {
            gd_app::parse_build_spec
        };
        let (build, _, target, _) = parse(
            &spec,
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .with_context(|| format!("resolving build spec {}", self.spec.display()))?;
        let roll_mode = match roll_mode {
            Some(mode) => mode.into(),
            None if build.rolls.is_empty() => RollMode::Nominal,
            None => RollMode::Imported,
        };
        let rotation = super::rotation_config(
            spec.get("rotation").is_some(),
            Some(&spec),
            None,
            None,
            None,
            None,
            false,
        )?;
        let request = ProductImproveRequest {
            build,
            roll_mode,
            context: gd_session::SessionContext {
                target,
                rotation,
                ..Default::default()
            },
            survival,
            source_metadata: spec.get("source").cloned(),
            ..Default::default()
        };
        Ok((Application::new(model), request))
    }

    fn emit<T: Serialize>(
        &self,
        request: &ProductImproveRequest,
        report: &T,
        render: impl FnOnce(&mut io::StdoutLock<'static>, &T) -> io::Result<()>,
    ) -> Result<()> {
        let mut out = io::stdout().lock();
        emit(&mut out, self.json, report, |out, report| {
            writeln!(
                out,
                "Encounter: {} | Difficulty: {:?} | Baseline rolls: {}",
                self.encounter,
                request.survival.difficulty,
                request.roll_mode.label()
            )?;
            render(out, report)
        })
    }
}

#[derive(Serialize)]
struct DiagnoseReport {
    #[serde(flatten)]
    diagnostics: BuildDiagnostics,
    #[serde(skip_serializing_if = "Option::is_none")]
    stat_weights: Option<StatWeightsReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skill_point_upgrades: Option<SkillPointScan>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

pub(crate) fn diagnose(game_dir: &Path, args: DiagnoseArgs) -> Result<()> {
    let (app, request) = args.build.load(game_dir, args.roll_mode, true)?;
    let mut report = DiagnoseReport {
        diagnostics: app.diagnose_build(&request, args.overcap)?,
        stat_weights: None,
        skill_point_upgrades: None,
        warnings: Vec::new(),
    };
    if args.weights {
        match app.stat_weights(&request) {
            Ok(weights) => report.stat_weights = Some(weights),
            Err(error) => report
                .warnings
                .push(format!("Stat Weights unavailable: {error:#}")),
        }
    }
    if args.skills {
        match app.scan_skill_point_upgrades(&request, 10) {
            Ok(skills) => report.skill_point_upgrades = Some(skills),
            Err(error) => report
                .warnings
                .push(format!("Skill Point Power unavailable: {error:#}")),
        }
    }
    args.build.emit(&request, &report, |out, report| {
        write_diagnostics(out, &report.diagnostics)?;
        if let Some(weights) = &report.stat_weights {
            write_stat_weights(out, weights)?;
        }
        if let Some(skills) = &report.skill_point_upgrades {
            write_skill_power(
                out,
                skills,
                report.diagnostics.confidence.blocks_dps_ranking,
            )?;
        }
        for warning in &report.warnings {
            writeln!(out, "\n{warning}")?;
        }
        Ok(())
    })
}

pub(crate) fn upgrades(game_dir: &Path, args: UpgradesArgs) -> Result<()> {
    let (app, request) = args.build.load(game_dir, None, false)?;
    if args.addons {
        let report = app.scan_addon_upgrades(&request, args.slot, args.limit)?;
        return args.build.emit(&request, &report, write_addon_upgrades);
    }
    let snapshot = args.inventory(&app.model().items)?;
    let report = app.scan_owned_slot_upgrades(&request, args.slot, &snapshot, args.limit)?;
    args.build.emit(&request, &report, write_upgrades)
}

impl UpgradesArgs {
    fn inventory(&self, items: &ItemDb) -> Result<InventorySnapshot> {
        let snapshot = if let Some(path) = self.item_pool.as_deref() {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("reading item pool {}", path.display()))?;
            gd_search::item_pool::resolve_physical_pool(&raw, items)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("resolving item pool {}", path.display()))?
                .into_inventory_snapshot()
        } else {
            gd_app::collect_inventory(
                self.player.as_deref(),
                &self.transfer,
                self.gdia.as_deref(),
                Some(items),
            )?
            .0
        };
        if snapshot.items.iter().any(|item| !item.is_exact_physical()) {
            bail!(
                "upgrades requires physical inventory with per-copy IDs; supply an inventory envelope, a GDIA export with item IDs, or a save"
            );
        }
        Ok(snapshot)
    }
}

pub(crate) fn preview(game_dir: &Path, args: PreviewArgs) -> Result<()> {
    let (build, mutation) = args.into_mutation()?;
    let (app, request) = build.load(game_dir, None, false)?;
    let report = app.preview_change(&request, &mutation)?;
    build.emit(&request, &report, write_preview)
}

fn emit<W: Write, T: Serialize>(
    out: &mut W,
    json: bool,
    report: &T,
    render: impl FnOnce(&mut W, &T) -> io::Result<()>,
) -> Result<()> {
    if json {
        serde_json::to_writer_pretty(&mut *out, report)?;
        writeln!(out)?;
    } else {
        render(out, report)?;
    }
    Ok(())
}

fn write_diagnostics(out: &mut impl Write, report: &BuildDiagnostics) -> io::Result<()> {
    writeln!(out, "Practical DPS       {:.2}", report.practical_dps)?;
    writeln!(
        out,
        "Selected Survival  {:.2}",
        report.selected_encounter_survival
    )?;

    writeln!(out, "\nResistance Gaps (%)")?;
    writeln!(
        out,
        "{:<16} {:>10} {:>7} {:>9} {:>10} {:>10}",
        "Resistance", "Effective", "Cap", "Cap gap", "Overcap", "Buffer gap"
    )?;
    for gap in &report.resistance_gaps {
        writeln!(
            out,
            "{:<16} {:>10.1} {:>7.1} {:>9.1} {:>+10.1} {:>10.1}",
            gap.damage_type,
            gap.effective_uncapped,
            gap.cap,
            gap.cap_deficit,
            gap.overcap,
            gap.overcap_deficit
        )?;
    }
    if let Some(gap) = report.resistance_gaps.first() {
        writeln!(out, "Overcap target: {} pp", gap.overcap_target)?;
    }

    let d = &report.defenses;
    writeln!(out, "\nDefense & Energy")?;
    writeln!(
        out,
        "Life {:.1} | OA {:.1} | DA {:.1} | Armor {:.1} | Absorption {:.1}% (gap {:.1} pp)",
        d.life, d.oa, d.da, d.armor, d.absorption, d.absorption_gap
    )?;
    if let Some(weakest) = &d.weakest_scenario {
        writeln!(
            out,
            "Weakest scenario: {weakest} ({:.2})",
            d.weakest_scenario_score
        )?;
    }
    write_list(out, "Burst failures", &d.burst_failures)?;
    writeln!(
        out,
        "Sustain: {} | Net deficit {:.2}/s | Burst {:.2} s | Recovery {:.2} s",
        if d.energy_sustained_feasible {
            "feasible"
        } else {
            "insufficient"
        },
        d.energy_net_deficit_per_sec,
        d.energy_burst_seconds,
        d.energy_recovery_seconds
    )?;

    let p = &report.point_headroom;
    let budget_source = if p.from_save_ceilings {
        "save ceilings"
    } else {
        "maximum-point assumption"
    };
    writeln!(out, "\nPoint Headroom ({budget_source})")?;
    for (name, spent, budget, remaining) in [
        (
            "Skills",
            p.skills_spent,
            p.skills_budget,
            p.skills_remaining,
        ),
        (
            "Attributes",
            p.attributes_spent,
            p.attributes_budget,
            p.attributes_remaining,
        ),
        (
            "Devotions",
            p.devotions_spent,
            p.devotions_budget,
            p.devotions_remaining,
        ),
    ] {
        writeln!(
            out,
            "{name:<12} {spent:>3}/{budget:<3} spent | {remaining} remaining"
        )?;
    }

    let c = &report.confidence;
    writeln!(out, "\nConfidence & Unsupported Effects")?;
    writeln!(
        out,
        "Absolute: {} | Relative: {}",
        c.absolute_label, c.relative_label
    )?;
    if c.blocks_dps_ranking {
        writeln!(out, "Unsupported effects block DPS ranking.")?;
    }
    if c.unsupported_effects.is_empty() {
        writeln!(out, "Unsupported effects: none")?;
    }
    for effect in &c.unsupported_effects {
        writeln!(
            out,
            "  {} ({}) {} — {}",
            effect.mechanic, effect.relevance, effect.record, effect.reason
        )?;
    }
    writeln!(out)?;
    write_list(out, "Legality Errors", &report.legality_errors)?;
    writeln!(out, "\nCalcs — Main Skill Ledger")?;
    match &report.calcs {
        Some(calcs) => write_calcs(out, calcs),
        None => writeln!(out, "Ledger unavailable"),
    }
}

fn write_calcs(out: &mut impl Write, calcs: &CalcsBreakdown) -> io::Result<()> {
    const LINES_PER_STAGE: usize = 3;
    writeln!(
        out,
        "{} | Ledger DPS {:.2} | Rate {:.3}/s | Crit multiplier {:.3}",
        calcs.main_skill, calcs.dps, calcs.rate, calcs.crit_mult
    )?;
    let mut stages = BTreeMap::<_, Vec<_>>::new();
    for line in &calcs.lines {
        stages.entry(&line.stage).or_default().push(line);
    }
    for (stage, mut lines) in stages {
        lines.sort_by(|a, b| b.value.abs().total_cmp(&a.value.abs()));
        writeln!(out, "  {stage}")?;
        for line in lines.iter().take(LINES_PER_STAGE) {
            let damage_type = line.damage_type.as_deref().unwrap_or("all");
            writeln!(
                out,
                "    {:>+11.3}  {} [{}]  {}",
                line.value, line.key, damage_type, line.source
            )?;
        }
    }
    Ok(())
}

fn write_list(out: &mut impl Write, name: &str, lines: &[String]) -> io::Result<()> {
    if lines.is_empty() {
        writeln!(out, "{name}: none")?;
    } else {
        writeln!(out, "{name}")?;
        for line in lines {
            writeln!(out, "  - {line}")?;
        }
    }
    Ok(())
}

fn write_stat_weights(out: &mut impl Write, report: &StatWeightsReport) -> io::Result<()> {
    writeln!(
        out,
        "\nStat Weights (DPS confidence: {})",
        report.confidence
    )?;
    writeln!(
        out,
        "Stat | Delta | DPS % | Survival delta | Local amount for +5% DPS"
    )?;
    for row in &report.entries {
        let threshold = row
            .amount_for_plus_5pct_dps
            .map_or_else(|| "—".into(), |amount| format!("{amount:+.2}"));
        writeln!(
            out,
            "{} | {:+.2} | {:+.2}% | {:+.2} | {threshold}",
            row.stat_label, row.delta_amount, row.dps_delta_pct, row.survival_delta
        )?;
    }
    Ok(())
}

fn write_skill_power(
    out: &mut impl Write,
    scan: &SkillPointScan,
    provisional: bool,
) -> io::Result<()> {
    writeln!(
        out,
        "\nSkill Point Power (+1) | {} points remaining",
        scan.points_remaining
    )?;
    if scan.candidates.is_empty() {
        return writeln!(out, "No legal one-point allocations.");
    }
    if provisional {
        writeln!(out, "Modeled DPS comparisons are provisional.")?;
    }
    writeln!(out, "Skill | Points | DPS % | Survival delta")?;
    for row in &scan.candidates {
        writeln!(
            out,
            "{} | {} → {} | {:+.2}% | {:+.2}",
            row.display_name,
            row.current_points,
            row.next_points,
            row.dps_delta_pct,
            row.survival_delta
        )?;
    }
    Ok(())
}

fn write_addon_upgrades(out: &mut impl Write, report: &AddonUpgradeScan) -> io::Result<()> {
    writeln!(
        out,
        "{} | Baseline DPS {:.2} | Selected Survival {:.2}",
        report.slot, report.baseline_dps, report.baseline_survival
    )?;
    write_upgrade_funnel(out, &report.funnel)?;
    if report.candidates.is_empty() {
        return writeln!(
            out,
            "\nNo legal components or augments for {}.",
            report.slot
        );
    }
    writeln!(out, "\nRanked Components & Augments")?;
    writeln!(
        out,
        "Rank | Kind | Addon | DPS % | Survival delta | Life delta | Fixes Resist Gap | DPS confidence"
    )?;
    for (index, row) in report.candidates.iter().enumerate() {
        let preview = &row.preview;
        writeln!(
            out,
            "{} | {} | {} | {:+.2}% | {:+.2} | {:+.1} | {} | {} → {}",
            index + 1,
            row.kind,
            row.display_name,
            preview.practical_dps_delta_pct,
            preview.survival_delta,
            preview.life_delta,
            if row.fixes_resist_gap { "yes" } else { "no" },
            preview.confidence_before,
            preview.confidence_after,
        )?;
    }
    Ok(())
}

fn write_upgrade_funnel(out: &mut impl Write, f: &UpgradeFunnel) -> io::Result<()> {
    writeln!(out, "\nSearch Funnel")?;
    writeln!(
        out,
        "Total {} → Scope compatible {} → Slot matching {} → Legal {} → Positive upgrades {}",
        f.total_inventory_rows,
        f.scope_compatible_rows,
        f.slot_matching_rows,
        f.legal_candidates,
        f.positive_upgrades
    )?;
    if !f.rejection_reasons.is_empty() {
        writeln!(out, "Rejection reasons")?;
        for (reason, count) in &f.rejection_reasons {
            writeln!(out, "  {reason}: {count}")?;
        }
    }
    Ok(())
}

fn write_upgrades(out: &mut impl Write, report: &SlotUpgradeScan) -> io::Result<()> {
    writeln!(
        out,
        "{} | Baseline DPS {:.2} | Selected Survival {:.2}",
        report.slot, report.baseline_dps, report.baseline_survival
    )?;
    write_upgrade_funnel(out, &report.funnel)?;
    if report.candidates.is_empty() {
        return writeln!(out, "\nNo legal candidates for {}.", report.slot);
    }
    writeln!(out, "\nRanked Candidates")?;
    writeln!(
        out,
        "Rank | Item | Instance ID | Seed | DPS delta (%) | Survival delta | Life delta | Fixes Resist Gap | Source"
    )?;
    for (index, row) in report.candidates.iter().enumerate() {
        writeln!(
            out,
            "{} | {} | {} | {} | {:+.2}% | {:+.2} | {:+.1} | {} | {}",
            index + 1,
            row.display_name,
            row.instance_id,
            row.item_seed,
            row.preview.practical_dps_delta_pct,
            row.preview.survival_delta,
            row.preview.life_delta,
            if row.fixes_resist_gap { "yes" } else { "no" },
            row.source_kind
        )?;
    }
    Ok(())
}

fn write_preview(out: &mut impl Write, p: &ChangePreview) -> io::Result<()> {
    writeln!(
        out,
        "{:<20} {:>13} {:>13} {:>13}",
        "Metric", "Before", "After", "Delta"
    )?;
    writeln!(
        out,
        "{:<20} {:>13.3} {:>13.3} {:>+13.3} ({:+.2}%)",
        "Practical DPS",
        p.practical_dps_before,
        p.practical_dps_after,
        p.practical_dps_delta,
        p.practical_dps_delta_pct
    )?;
    writeln!(
        out,
        "{:<20} {:>13.3} {:>13.3} {:>+13.3}",
        "Selected Survival", p.survival_before, p.survival_after, p.survival_delta
    )?;
    writeln!(out, "\nSheet Changes")?;
    for (name, delta) in [
        ("Life", p.life_delta),
        ("OA", p.oa_delta),
        ("DA", p.da_delta),
        ("Armor", p.armor_delta),
        ("Absorption (pp)", p.absorption_delta),
    ] {
        writeln!(out, "{name:<20} {delta:+.3}")?;
    }
    writeln!(out, "\nResistance Changes (%)")?;
    if p.resist_deltas.is_empty() {
        writeln!(out, "None")?;
    } else {
        writeln!(
            out,
            "{:<20} {:>13} {:>13} {:>13}",
            "Resistance", "Before", "After", "Delta (pp)"
        )?;
        for r in &p.resist_deltas {
            writeln!(
                out,
                "{:<20} {:>13.3} {:>13.3} {:>+13.3}",
                r.damage_type, r.before, r.after, r.delta
            )?;
        }
    }
    writeln!(
        out,
        "Total cap deficit: {:.3} → {:.3} pp",
        p.resist_deficit_before, p.resist_deficit_after
    )?;
    writeln!(
        out,
        "\nConfidence: {} → {}",
        p.confidence_before, p.confidence_after
    )?;
    writeln!(
        out,
        "Legality: {}",
        if p.is_legal { "legal" } else { "illegal" }
    )?;
    if !p.legality_errors.is_empty() {
        write_list(out, "Legality Errors", &p.legality_errors)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    use gd_app::workbench::{ResistDelta, SlotUpgradeCandidate, UpgradeFunnel};

    fn parse_cli<'a>(args: impl IntoIterator<Item = &'a str>) -> Result<Cli, clap::Error> {
        let args: Vec<_> = args.into_iter().collect();
        // Building the full command tree in debug builds exceeds the default test-thread stack.
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || Cli::try_parse_from(args))
                .unwrap()
                .join()
                .unwrap()
        })
    }

    #[test]
    fn parses_diagnose_options() {
        let cli = parse_cli([
            "gdmm",
            "diagnose",
            "hero.json",
            "--overcap",
            "35",
            "--encounter",
            "celestial",
            "--difficulty",
            "elite",
            "--roll-mode",
            "imported",
            "--weights",
            "--skills",
            "--json",
        ])
        .unwrap();
        let Command::Diagnose(args) = cli.cmd else {
            panic!("expected diagnose");
        };
        assert_eq!(args.build.spec, Path::new("hero.json"));
        assert_eq!(args.overcap, 35.0);
        assert!(matches!(args.roll_mode, Some(RollModeArg::Imported)));
        assert!(matches!(args.build.difficulty, Some(DifficultyArg::Elite)));
        assert_eq!(args.build.encounter, "celestial");
        assert!(args.build.json);
        assert!(args.weights);
        assert!(args.skills);
        for (flag, value) in [
            ("--overcap", "NaN"),
            ("--encounter", "unknown"),
            ("--difficulty", "unknown"),
            ("--roll-mode", "min"),
        ] {
            assert!(parse_cli(["gdmm", "diagnose", "hero.json", flag, value]).is_err());
        }
    }

    #[test]
    fn parses_inventory_sources_and_requires_physical_input() {
        let cli = parse_cli([
            "gdmm",
            "upgrades",
            "hero.json",
            "--slot",
            "Ring 2",
            "--player",
            "player.gdc",
            "--transfer",
            "shared.gst",
            "--transfer",
            "another.gst",
            "--gdia",
            "stash.json",
        ])
        .unwrap();
        let Command::Upgrades(args) = cli.cmd else {
            panic!("expected upgrades");
        };
        assert_eq!(args.slot, Slot::Ring2);
        assert_eq!(args.limit, 10);
        assert_eq!(args.transfer.len(), 2);

        let base = ["gdmm", "upgrades", "hero.json", "--slot", "off-hand"];
        assert!(parse_cli(base).is_err());
        assert!(parse_cli([base.as_slice(), &["--item-pool", "pool.json"]].concat()).is_ok());
        assert!(
            parse_cli(
                [
                    base.as_slice(),
                    &["--item-pool", "pool.json", "--gdia", "stash.json"],
                ]
                .concat()
            )
            .is_err()
        );
    }

    #[test]
    fn addons_are_a_standalone_upgrade_source() {
        let base = [
            "gdmm",
            "upgrades",
            "hero.json",
            "--slot",
            "head",
            "--addons",
        ];
        let cli = parse_cli(base).unwrap();
        let Command::Upgrades(args) = cli.cmd else {
            panic!("expected upgrades");
        };
        assert!(args.addons);
        for source in ["--item-pool", "--gdia", "--player", "--transfer"] {
            assert!(parse_cli([base.as_slice(), &[source, "inventory"]].concat()).is_err());
        }
    }

    fn mutation(flags: &[&str]) -> ChangeMutation {
        let cli = parse_cli([&["gdmm", "preview", "hero.json"][..], flags].concat()).unwrap();
        let Command::Preview(args) = cli.cmd else {
            panic!("expected preview");
        };
        args.into_mutation().unwrap().1
    }

    #[test]
    fn builds_exact_preview_mutations() {
        assert!(matches!(
            mutation(&["--slot", "main-hand", "--equip", "records/item.dbr"]),
            ChangeMutation::EquipBaseItem { slot: Slot::MainHand, base_record }
                if base_record == "records/item.dbr"
        ));
        assert!(matches!(
            mutation(&["--slot", "head", "--component", ""]),
            ChangeMutation::SetComponent {
                slot: Slot::Head,
                component_record: None
            }
        ));
        assert!(matches!(
            mutation(&["--slot", "ring-1", "--augment", "records/augment.dbr"]),
            ChangeMutation::SetAugment { slot: Slot::Ring1, augment_record: Some(record) }
                if record == "records/augment.dbr"
        ));
        assert!(matches!(
            mutation(&["--skill", "records/skill.dbr", "--rank", "0"]),
            ChangeMutation::SetSkillRank { points: 0, skill_path }
                if skill_path == "records/skill.dbr"
        ));
        assert!(matches!(
            mutation(&["--physique", "-2", "--cunning", "1"]),
            ChangeMutation::AdjustAttributes {
                physique: -2,
                cunning: 1,
                spirit: 0
            }
        ));
        assert!(matches!(
            mutation(&["--devotion-star", "records/star.dbr", "--allocate", "false"]),
            ChangeMutation::ToggleDevotionStar { allocated: false, star_path }
                if star_path == "records/star.dbr"
        ));
    }

    #[test]
    fn rejects_incomplete_and_conflicting_preview_mutations() {
        for flags in [
            &[][..],
            &["--slot", "head", "--skill", "skill", "--rank", "1"],
            &["--equip", "item"],
            &["--skill", "skill"],
            &["--rank", "1"],
            &["--devotion-star", "star"],
            &["--allocate", "true"],
            &["--slot", "head", "--equip", "item", "--augment", "augment"],
            &["--skill", "skill", "--rank", "1", "--spirit", "1"],
            &["--spirit", "1", "--skill", "skill", "--rank", "1"],
        ] {
            assert!(
                parse_cli([&["gdmm", "preview", "hero.json"][..], flags].concat()).is_err(),
                "unexpectedly accepted {flags:?}"
            );
        }
    }

    #[test]
    fn accepts_canonical_slot_names_and_unambiguous_cli_aliases() {
        for &slot in SLOTS {
            assert_eq!(parse_slot(slot.name()).unwrap(), slot);
        }
        assert_eq!(parse_slot("OFF_HAND").unwrap(), Slot::OffHand);
        assert_eq!(parse_slot("ring1").unwrap(), Slot::Ring1);
        assert!(parse_slot("ring").is_err());
    }

    fn sample_preview() -> ChangePreview {
        ChangePreview {
            practical_dps_before: 100.0,
            practical_dps_after: 120.0,
            practical_dps_delta: 20.0,
            practical_dps_delta_pct: 20.0,
            survival_before: 3.0,
            survival_after: 4.0,
            survival_delta: 1.0,
            life_delta: 50.0,
            oa_delta: 1.0,
            da_delta: -1.0,
            armor_delta: 10.0,
            absorption_delta: 5.0,
            resist_deltas: vec![ResistDelta {
                damage_type: "fire".into(),
                before: 75.0,
                after: 80.0,
                delta: 5.0,
            }],
            resist_deficit_before: 5.0,
            resist_deficit_after: 0.0,
            fixes_resist_gap: true,
            legality_errors: vec!["Requires level 90".into()],
            is_legal: false,
            confidence_before: "supported".into(),
            confidence_after: "approximate".into(),
            confidence_changed: true,
        }
    }

    #[test]
    fn renders_preview_text_and_standalone_json() {
        let preview = sample_preview();
        let mut bytes = Vec::new();
        emit(&mut bytes, false, &preview, write_preview).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for field in [
            "100.000",
            "120.000",
            "+20.00%",
            "Selected Survival",
            "Absorption (pp)",
            "fire",
            "supported → approximate",
            "Legality: illegal",
            "Requires level 90",
        ] {
            assert!(text.contains(field), "missing {field:?} from {text}");
        }

        let mut bytes = Vec::new();
        emit(&mut bytes, true, &preview, |_, _| {
            panic!("text renderer called in JSON mode")
        })
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed, serde_json::to_value(&preview).unwrap());
    }

    #[test]
    fn renders_funnel_and_physical_candidate_identity() {
        let scan = SlotUpgradeScan {
            slot: "Head".into(),
            baseline_dps: 100.0,
            baseline_survival: 3.0,
            funnel: UpgradeFunnel {
                total_inventory_rows: 5,
                scope_compatible_rows: 4,
                slot_matching_rows: 3,
                legal_candidates: 2,
                positive_upgrades: 1,
                rejection_reasons: BTreeMap::from([("illegal_for_character".into(), 1)]),
            },
            candidates: vec![SlotUpgradeCandidate {
                slot: "Head".into(),
                instance_id: "gdia:test:4".into(),
                source_kind: "gdia".into(),
                base_record: "records/helm.dbr".into(),
                display_name: "Test Helm".into(),
                item_seed: 123,
                improves_dps: true,
                improves_survival: true,
                fixes_resist_gap: true,
                preview: sample_preview(),
            }],
        };
        let mut bytes = Vec::new();
        write_upgrades(&mut bytes, &scan).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains(
            "Total 5 → Scope compatible 4 → Slot matching 3 → Legal 2 → Positive upgrades 1"
        ));
        assert!(text.contains("illegal_for_character: 1"));
        assert!(
            text.contains(
                "1 | Test Helm | gdia:test:4 | 123 | +20.00% | +1.00 | +50.0 | yes | gdia"
            )
        );
    }
}
