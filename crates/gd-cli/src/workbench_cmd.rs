use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{ArgGroup, Args, ValueEnum, builder::NonEmptyStringValueParser};
use gd_app::workbench::{
    AddonUpgradeScan, BuildDiagnostics, CalcsBreakdown, ChangeMutation, ChangePreview,
    SkillPointScan, SlotUpgradeScan, StatWeightsReport, UpgradeFunnel,
};
use gd_app::{Application, LoadedModel, ProductImproveRequest};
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
    Ascendant,
}

impl From<DifficultyArg> for Difficulty {
    fn from(value: DifficultyArg) -> Self {
        match value {
            DifficultyArg::Normal => Self::Normal,
            DifficultyArg::Elite => Self::Elite,
            DifficultyArg::Ultimate => Self::Ultimate,
            DifficultyArg::Ascendant => Self::Ascendant,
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
    .args(["item_pool", "player", "transfer", "gdia", "vault", "addons"])))]
pub(crate) struct UpgradesArgs {
    #[command(flatten)]
    build: BuildArgs,
    /// Equipment slot to scan (for example, head, ring2, or main-hand).
    #[arg(long, value_parser = parse_slot)]
    slot: Slot,
    /// Physical item-pool JSON or inventory envelope.
    #[arg(long, conflicts_with_all = ["player", "transfer", "gdia", "vault"])]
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
    /// Read owned items directly from the native SQLite vault (default path if no value given).
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    vault: Option<PathBuf>,
    /// Scan components and augments from the game catalog.
    #[arg(long, conflicts_with_all = ["item_pool", "player", "transfer", "gdia", "vault"])]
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
        write_diagnostics(out, &report.diagnostics, Some(app.model()))?;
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
        let mut snapshot = if let Some(path) = self.item_pool.as_deref() {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("reading item pool {}", path.display()))?;
            gd_search::item_pool::resolve_physical_pool(&raw, items)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("resolving item pool {}", path.display()))?
                .into_inventory_snapshot()
        } else if self.player.is_some() || !self.transfer.is_empty() || self.gdia.is_some() {
            gd_app::collect_inventory(
                self.player.as_deref(),
                &self.transfer,
                self.gdia.as_deref(),
                Some(items),
            )?
            .0
        } else {
            InventorySnapshot::default()
        };
        if let Some(vault_arg) = self.vault.as_deref() {
            let vault_path = if vault_arg.as_os_str().is_empty() {
                gd_stash::default_vault_path()?
            } else {
                vault_arg.to_path_buf()
            };
            let vault = gd_stash::Vault::open(&vault_path)?;
            let vault_snap = vault.to_inventory_snapshot(items, None, None)?;
            snapshot
                .try_extend(&vault_snap)
                .map_err(anyhow::Error::msg)?;
        }
        if snapshot.items.iter().any(|item| !item.is_exact_physical()) {
            bail!(
                "upgrades requires physical inventory with per-copy IDs; supply an inventory envelope, native --vault, GDIA export with item IDs, or a save"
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

fn write_diagnostics(
    out: &mut impl Write,
    report: &BuildDiagnostics,
    model: Option<&LoadedModel>,
) -> io::Result<()> {
    if report.confidence.blocks_dps_ranking {
        writeln!(
            out,
            "Modeled DPS         {:.2} (incomplete — unsupported effects omitted)",
            report.practical_dps
        )?;
    } else {
        writeln!(out, "Practical DPS       {:.2}", report.practical_dps)?;
    }
    let db = &report.defense_breakdown;
    let worst_max_hit = db
        .max_hit_by_type
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f64::INFINITY, f64::min);
    writeln!(
        out,
        "Effective Hit Pool  {:.0} (lowest max hit {:.0})",
        db.ehp_reference,
        if worst_max_hit.is_finite() {
            worst_max_hit
        } else {
            0.0
        }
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
    let db = &report.defense_breakdown;
    writeln!(out, "\nDefense & Energy")?;
    writeln!(
        out,
        "Life {:.1} | EHP {:.0} | Recovery {:.1}/s (Regen {:.1}/s + Leech {:.1}/s)",
        d.life,
        db.ehp_reference,
        db.total_recovery_per_sec,
        db.life_regen_per_sec,
        db.leech_per_sec
    )?;
    writeln!(
        out,
        "OA {:.1} | DA {:.1} | Armor {:.1} | Absorption {:.1}% (gap {:.1} pp)",
        d.oa, d.da, d.armor, d.absorption, d.absorption_gap
    )?;
    writeln!(out, "Max Hit Taken (full life, unbuffed):")?;
    for (name, max_hit) in gd_survival::DEFENSE_DAMAGE_TYPES
        .iter()
        .zip(db.max_hit_by_type)
    {
        writeln!(out, "  {:<12} {:>10.0}", name, max_hit)?;
    }
    let burst = if d.energy_sustained_feasible && d.energy_burst_seconds == f32::INFINITY {
        "sustained".into()
    } else {
        energy_amount(d.energy_burst_seconds, " s")
    };
    let recovery = energy_amount(d.energy_recovery_seconds, " s");
    if d.energy_sustained_feasible {
        writeln!(
            out,
            "Sustain: sustainable | Burst {burst} | Recovery {recovery}"
        )?;
    } else {
        let drain = energy_amount(d.energy_net_deficit_per_sec, "/s");
        writeln!(
            out,
            "Sustain: unsustainable | Net drain {drain} | Burst {burst} | Recovery {recovery}"
        )?;
    }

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
        let record = diagnostic_name(model, &effect.record).map_or_else(
            || effect.record.clone(),
            |name| format!("{name} ({})", effect.record),
        );
        writeln!(
            out,
            "  {} ({}) {} — {}",
            effect.mechanic, effect.relevance, record, effect.reason
        )?;
    }
    writeln!(out)?;
    write_list(out, "Legality Errors", &report.legality_errors)?;
    writeln!(out, "\nCalcs — Main Skill Ledger")?;
    match &report.calcs {
        Some(calcs) => write_calcs(out, calcs, model),
        None => writeln!(out, "Ledger unavailable"),
    }
}

fn energy_amount(value: f32, unit: &str) -> String {
    if value.is_infinite() {
        "∞".into()
    } else if value.is_finite() {
        format!("{value:.2}{unit}")
    } else {
        "none".into()
    }
}

fn strip_markup(name: &str) -> String {
    let mut visible = String::with_capacity(name.len());
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 3 < bytes.len()
            && bytes[i] == b'{'
            && bytes[i + 1] == b'^'
            && bytes[i + 2].is_ascii_alphanumeric()
            && bytes[i + 3] == b'}'
        {
            i += 4;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'^' && bytes[i + 1].is_ascii_alphabetic() {
            i += 2;
            continue;
        }
        let ch = name[i..].chars().next().unwrap();
        visible.push(ch);
        i += ch.len_utf8();
    }
    visible.trim().to_owned()
}

fn diagnostic_name(model: Option<&LoadedModel>, path: &str) -> Option<String> {
    let model = model?;
    let clean = |name: &str| {
        let name = strip_markup(name);
        let stem = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".dbr");
        (!name.is_empty() && name != "?" && name != path && name != stem).then_some(name)
    };

    let items = &model.items;
    let skill = model
        .trees
        .iter()
        .flat_map(|tree| std::iter::once(&tree.mastery).chain(&tree.skills))
        .find(|skill| skill.path == path)
        .or_else(|| items.grants.skill(path))
        .or_else(|| {
            items
                .native_default_attack
                .as_ref()
                .filter(|skill| skill.path == path)
        });
    let item = items
        .by_path
        .get(path)
        .map(|&i| &items.items[i as usize])
        .or_else(|| {
            items
                .component_by_path
                .get(path)
                .map(|&i| &items.components[i as usize])
        })
        .or_else(|| {
            items
                .augment_by_path
                .get(path)
                .map(|&i| &items.augments[i as usize])
        })
        .or_else(|| {
            items.affix_by_path.get(path).map(|&(pool, i)| {
                let affixes = if pool == 0 {
                    &items.prefixes
                } else {
                    &items.suffixes
                };
                &affixes[i as usize]
            })
        })
        .or_else(|| items.relic_bonuses.iter().find(|item| item.path == path));
    let store = &model.store;
    let devotions = &model.devotions;
    let devotion_name = |name: &str| clean(store.display_name(name).unwrap_or(name));
    skill
        .and_then(|skill| clean(&skill.name))
        .or_else(|| item.and_then(|item| clean(&item.name)))
        .or_else(|| {
            [
                "skillDisplayName",
                "itemNameTag",
                "lootRandomizerName",
                "setName",
                "description",
                "skillName",
                "FileDescription",
            ]
            .into_iter()
            .filter_map(|field| store.string(path, field))
            .filter_map(|tag| store.display_name(tag))
            .find_map(clean)
        })
        .or_else(|| {
            devotions
                .names
                .get(path)
                .and_then(|name| devotion_name(name))
        })
        .or_else(|| {
            devotions
                .constellations
                .iter()
                .find_map(|(constellation, stars)| {
                    let index = stars.iter().position(|star| star == path)?;
                    let name = devotion_name(devotions.names.get(constellation)?)?;
                    Some(format!("{name} (star {})", index + 1))
                })
        })
}

fn localize_ledger_text(model: Option<&LoadedModel>, text: &str) -> String {
    let mut localized = String::new();
    let mut start = 0;
    // Ledger keys and explanations can embed several record paths in one line.
    for (end, _) in text.match_indices(".dbr") {
        let Some(path_start) = text[start..end]
            .rfind("records/")
            .map(|offset| start + offset)
        else {
            continue;
        };
        let path_end = end + ".dbr".len();
        if let Some(name) = diagnostic_name(model, &text[path_start..path_end]) {
            localized.push_str(&text[start..path_start]);
            localized.push_str(&name);
            start = path_end;
        }
    }
    localized.push_str(&text[start..]);
    localized
}

fn write_calcs(
    out: &mut impl Write,
    calcs: &CalcsBreakdown,
    model: Option<&LoadedModel>,
) -> io::Result<()> {
    const LINES_PER_STAGE: usize = 3;
    writeln!(
        out,
        "{} | Ledger DPS {:.2} | Rate {:.3}/s | Crit multiplier {:.3}",
        diagnostic_name(model, &calcs.main_skill)
            .as_deref()
            .unwrap_or(&calcs.main_skill),
        calcs.dps,
        calcs.rate,
        calcs.crit_mult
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
                line.value,
                localize_ledger_text(model, &line.key),
                damage_type,
                localize_ledger_text(model, &line.source)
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
        "Stat | Delta | DPS % | EHP delta | Local amount for +5% DPS"
    )?;
    for row in &report.entries {
        let threshold = row
            .amount_for_plus_5pct_dps
            .map_or_else(|| "—".into(), |amount| format!("{amount:+.2}"));
        writeln!(
            out,
            "{} | {:+.2} | {:+.2}% | {:+.0} | {threshold}",
            row.stat_label, row.delta_amount, row.dps_delta_pct, row.ehp_delta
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
    writeln!(out, "Skill | Points | DPS % | EHP delta")?;
    for row in &scan.candidates {
        writeln!(
            out,
            "{} | {} → {} | {:+.2}% | {:+.0}",
            strip_markup(&row.display_name),
            row.current_points,
            row.next_points,
            row.dps_delta_pct,
            row.ehp_delta
        )?;
    }
    Ok(())
}

fn write_addon_upgrades(out: &mut impl Write, report: &AddonUpgradeScan) -> io::Result<()> {
    writeln!(
        out,
        "{} | Baseline DPS {:.2} | Effective Hit Pool {:.0}",
        report.slot, report.baseline_dps, report.baseline_ehp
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
        "Rank | Kind | Addon | DPS % | EHP delta | Life delta | Fixes Resist Gap | DPS confidence"
    )?;
    for (index, row) in report.candidates.iter().enumerate() {
        let preview = &row.preview;
        writeln!(
            out,
            "{} | {} | {} | {:+.2}% | {:+.0} | {:+.1} | {} | {} → {}",
            index + 1,
            row.kind,
            strip_markup(&row.display_name),
            preview.practical_dps_delta_pct,
            preview.ehp_delta,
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
        "{} | Baseline DPS {:.2} | Effective Hit Pool {:.0}",
        report.slot, report.baseline_dps, report.baseline_ehp
    )?;
    write_upgrade_funnel(out, &report.funnel)?;
    if report.candidates.is_empty() {
        return writeln!(out, "\nNo legal candidates for {}.", report.slot);
    }
    writeln!(out, "\nRanked Candidates")?;
    writeln!(
        out,
        "Rank | Item | Instance ID | Seed | DPS delta (%) | EHP delta | Life delta | Fixes Resist Gap | Source"
    )?;
    for (index, row) in report.candidates.iter().enumerate() {
        writeln!(
            out,
            "{} | {} | {} | {} | {:+.2}% | {:+.0} | {:+.1} | {} | {}",
            index + 1,
            strip_markup(&row.display_name),
            row.instance_id,
            row.item_seed,
            row.preview.practical_dps_delta_pct,
            row.preview.ehp_delta,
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
        "{:<20} {:>13.0} {:>13.0} {:>+13.0}",
        "Effective Hit Pool", p.ehp_before, p.ehp_after, p.ehp_delta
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
    use gd_app::workbench::{
        CalcsLine, DefensiveDiagnostics, DiagnosticsConfidence, PointHeadroom, ResistDelta,
        SlotUpgradeCandidate, UnsupportedEffectSummary, UpgradeFunnel,
    };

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
            "ascendant",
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
        assert_eq!(
            args.build.difficulty.map(Difficulty::from),
            Some(Difficulty::Ascendant)
        );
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

    fn sample_diagnostics() -> BuildDiagnostics {
        BuildDiagnostics {
            canonical_build_hash: "test".into(),
            practical_dps: 125.5,
            selected_encounter_survival: 3.0,
            difficulty: "Ascendant".into(),
            resistance_gaps: Vec::new(),
            defenses: DefensiveDiagnostics {
                life: 500.0,
                oa: 250.0,
                da: 250.0,
                armor: 100.0,
                absorption: 70.0,
                absorption_gap: 30.0,
                weakest_scenario: None,
                weakest_scenario_score: 0.0,
                burst_failures: Vec::new(),
                energy_sustained_feasible: true,
                energy_burst_seconds: f32::INFINITY,
                energy_recovery_seconds: 10.0,
                energy_net_deficit_per_sec: 0.0,
            },
            defense_breakdown: gd_survival::DefenseBreakdown {
                max_hit_by_type: [500.0; gd_model::damage::N_TYPES],
                ehp_reference: 500.0,
                life_regen_per_sec: 10.0,
                leech_per_sec: 0.0,
                total_recovery_per_sec: 10.0,
            },
            point_headroom: PointHeadroom {
                skills_spent: 5,
                skills_budget: 10,
                skills_remaining: 5,
                attributes_spent: 0,
                attributes_budget: 5,
                attributes_remaining: 5,
                devotions_spent: 0,
                devotions_budget: 5,
                devotions_remaining: 5,
                from_save_ceilings: false,
            },
            confidence: DiagnosticsConfidence {
                absolute_label: "supported".into(),
                relative_label: "supported".into(),
                blocks_dps_ranking: false,
                sheet_and_resistances_available: true,
                unsupported_effects: Vec::new(),
            },
            legality_errors: Vec::new(),
            calcs: None,
        }
    }

    fn render_diagnostics(report: &BuildDiagnostics, model: Option<&LoadedModel>) -> String {
        let mut bytes = Vec::new();
        write_diagnostics(&mut bytes, report, model).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn labels_headline_dps_by_confidence() {
        let mut report = sample_diagnostics();
        assert!(render_diagnostics(&report, None).starts_with("Practical DPS       125.50\n"));
        report.confidence.blocks_dps_ranking = true;
        assert!(render_diagnostics(&report, None).starts_with(
            "Modeled DPS         125.50 (incomplete — unsupported effects omitted)\n"
        ));
    }

    #[test]
    fn renders_energy_sustain_from_feasibility_and_durations() {
        let mut report = sample_diagnostics();
        assert!(
            render_diagnostics(&report, None)
                .contains("Sustain: sustainable | Burst sustained | Recovery 10.00 s\n")
        );
        report.defenses.energy_burst_seconds = 20.0;
        report.defenses.energy_net_deficit_per_sec = 2.5;
        assert!(
            render_diagnostics(&report, None)
                .contains("Sustain: sustainable | Burst 20.00 s | Recovery 10.00 s\n")
        );
        report.defenses.energy_sustained_feasible = false;
        assert!(render_diagnostics(&report, None).contains(
            "Sustain: unsustainable | Net drain 2.50/s | Burst 20.00 s | Recovery 10.00 s\n"
        ));
        report.defenses.energy_burst_seconds = f32::NAN;
        report.defenses.energy_recovery_seconds = f32::INFINITY;
        assert!(
            render_diagnostics(&report, None)
                .contains("Sustain: unsustainable | Net drain 2.50/s | Burst none | Recovery ∞\n")
        );
    }

    #[test]
    fn localizes_diagnose_records_with_path_fallback() {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::{devotions, items, skills, store::Store, vocab::StatVocab};

        const GRENADO: &str = "records/skills/playerclass02/grenado1.dbr";
        const MINE: &str = "records/skills/playerclass02/thermitmine1.dbr";
        const ITEM: &str = "records/items/helm.dbr";
        const COMPONENT: &str = "records/items/component.dbr";
        const AUGMENT: &str = "records/items/augment.dbr";
        const AFFIX: &str = "records/items/prefix/affix.dbr";
        const STAR: &str = "records/skills/devotion/star.dbr";
        const CONSTELLATION: &str = "records/ui/skills/devotion/constellation.dbr";
        const UNKNOWN: &str = "records/unknown.dbr";
        let mut store = Store {
            records: Default::default(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        for (path, kind, field, tag, name) in [
            (
                GRENADO,
                "Skill_AttackSpell",
                "skillDisplayName",
                "tagGrenado",
                "{^y}Grenado",
            ),
            (
                MINE,
                "Skill_SpawnPet",
                "skillDisplayName",
                "tagMine",
                "{^r}Thermite Mine{^w}",
            ),
            (
                ITEM,
                "ArmorProtective_Head",
                "itemNameTag",
                "tagHelm",
                "Test Helm",
            ),
            (
                COMPONENT,
                "ItemRelic",
                "description",
                "tagComponent",
                "Test Component",
            ),
            (
                AUGMENT,
                "ItemEnchantment",
                "itemNameTag",
                "tagAugment",
                "Test Augment",
            ),
            (
                AFFIX,
                "LootRandomizer",
                "lootRandomizerName",
                "tagAffix",
                "Test Affix",
            ),
        ] {
            store.tags.insert(tag.into(), name.into());
            let mut fields = vec![Field {
                name: field.into(),
                values: vec![FieldValue::Str(tag.into())],
            }];
            if path == COMPONENT {
                fields.push(Field {
                    name: "craftingMaterial".into(),
                    values: vec![FieldValue::UInt(1)],
                });
            }
            store.records.insert(
                path.into(),
                Record {
                    path: path.into(),
                    type_name: kind.into(),
                    fields,
                },
            );
        }
        let mut vocab = StatVocab::new();
        let grenado = skills::parse_skill(store.get(GRENADO).unwrap(), &store, &mut vocab);
        let trees = vec![skills::ClassTree {
            id: 2,
            name: "Demolitionist".into(),
            mastery: grenado.clone(),
            skills: vec![grenado],
        }];
        store.records.remove(GRENADO);
        let items = items::build_item_db(&store, &mut vocab);
        for path in [ITEM, COMPONENT, AUGMENT, AFFIX] {
            store.records.remove(path);
        }
        let mut devotions = devotions::build_devotion_db(&store, &mut vocab);
        devotions
            .names
            .insert(CONSTELLATION.into(), "Test Constellation".into());
        devotions
            .constellations
            .insert(CONSTELLATION.into(), vec![STAR.into()]);
        let model = LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions,
        };

        let mut report = sample_diagnostics();
        report
            .confidence
            .unsupported_effects
            .push(UnsupportedEffectSummary {
                record: MINE.into(),
                mechanic: "Summon".into(),
                relevance: "headline".into(),
                reason: "Damage omitted".into(),
            });
        report.calcs = Some(CalcsBreakdown {
            main_skill: GRENADO.into(),
            dps: 125.5,
            rate: 1.0,
            crit_mult: 1.0,
            hit_by_type: BTreeMap::new(),
            final_by_type: BTreeMap::new(),
            lines: vec![CalcsLine {
                stage: "base".into(),
                stage_title: "Base Damage",
                unit: "flat",
                stage_subtotal: 125.5,
                damage_type: None,
                key: format!("base:{ITEM}"),
                source: format!("{ITEM} + {COMPONENT} + {AUGMENT} + {AFFIX} + {STAR} + {UNKNOWN}"),
                value: 125.5,
            }],
        });
        let text = render_diagnostics(&report, Some(&model));
        assert!(text.contains("Grenado | Ledger DPS 125.50"));
        assert!(text.contains(&format!("Thermite Mine ({MINE})")));
        assert!(text.contains(&format!(
            "base:Test Helm [all]  Test Helm + Test Component + Test Augment + Test Affix + Test Constellation (star 1) + {UNKNOWN}"
        )), "{text}");
        assert!(!text.contains("{^"));

        report.calcs.as_mut().unwrap().main_skill = UNKNOWN.into();
        report.confidence.unsupported_effects[0].record = UNKNOWN.into();
        let text = render_diagnostics(&report, Some(&model));
        assert!(text.contains(&format!("{UNKNOWN} | Ledger DPS 125.50")));
        assert!(text.contains(&format!("Summon (headline) {UNKNOWN} — Damage omitted")));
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
            ehp_before: 40000.0,
            ehp_after: 46000.0,
            ehp_delta: 6000.0,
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
            "Effective Hit Pool",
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
            baseline_ehp: 40000.0,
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
                "1 | Test Helm | gdia:test:4 | 123 | +20.00% | +6000 | +50.0 | yes | gdia"
            )
        );
    }
}
