//! The restricted-optimization acceptance campaign
//! It runs the seven real archetype builds
//! through the improve pipeline in seven restriction modes and records
//! baseline, best candidate, front size, timing, change cost, predicted
//! gain, and confidence for every cell.

use crate::{ImproveOptions, RejectionReasonEntry, run_improve_with_profile};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Real imported builds (name -> spec path under the repository root).
/// The data/instances skeletons carry no invested points, so improve has
/// nothing to move; the acceptance campaign needs genuine character specs.
const BUILD_INSTANCES: &[(&str, &str)] = &[
    (
        "grenado-sorcerer",
        "fixtures/acceptance/sorcerer_ZP4m7YGZ.json",
    ),
    ("dervish", "fixtures/gt-builds/Dervish.json"),
    ("warder", "fixtures/gt-builds/Warder.json"),
    ("zealot", "fixtures/gt-builds/Zealot.json"),
    ("wps-dar", "fixtures/gt-builds/WpsDar.json"),
    ("channeler-aar", "fixtures/gt-builds/Channeler.json"),
    ("pet-necromancer", "fixtures/gt-builds/Pet.json"),
    ("retaliation-rata", "fixtures/gt-builds/Retaliation.json"),
    ("shapeshift", "fixtures/gt-builds/Shapeshift.json"),
    ("dot-cold", "fixtures/gt-builds/Dot.json"),
];

/// Restriction modes. Gear budgets use the spec policy; subsystem modes use
/// `--only` presets; unrestricted changes everything except masteries.
const MODES: &[&str] = &[
    "skills",
    "devotions",
    "skills-devotions",
    "components-augments",
    "gear-1",
    "gear-2",
    "unrestricted",
];

pub(crate) struct CampaignConfig {
    pub game_dir: PathBuf,
    pub out_dir: PathBuf,
    pub seconds: u64,
    pub builds: Vec<String>,
    pub modes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CellReport {
    pub build: String,
    pub mode: String,
    pub seconds: u64,
    pub baseline_dps: Option<f32>,
    pub best_dps: Option<f32>,
    pub gain_dps: Option<f32>,
    pub front_size: usize,
    pub filtered: usize,
    pub first_improvement_secs: Option<f32>,
    pub best_found_secs: Option<f32>,
    pub change_cost_total: Option<u32>,
    pub change_vector: Option<gd_model::build_policy::ChangeCounts>,
    pub confidence: Option<String>,
    pub evals: u64,
    pub cache_hit_rate: Option<f32>,
    pub first_feasible_secs: Option<f32>,
    /// Why candidates were rejected (capped, most frequent first). Empty
    /// when nothing was rejected; answers "why did this cell get nothing"
    /// from the checkpoint alone.
    #[serde(default)]
    pub rejections: Vec<RejectionReasonEntry>,
}

impl CellReport {
    fn markdown_row(&self) -> String {
        let pct = match (self.gain_dps, self.baseline_dps) {
            (Some(gain), Some(base)) if base > 0.0 => {
                format!("{:+.1}%", gain / base * 100.0)
            }
            _ => "-".to_string(),
        };
        let ttfi = self
            .first_improvement_secs
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "-".to_string());
        let ttcb = self
            .best_found_secs
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "-".to_string());
        let vector = match &self.change_vector {
            Some(v) => format!(
                "g{} c{} a{} s{} d{} b{}",
                v.gear_base_changes,
                v.component_changes,
                v.augment_changes,
                v.skill_points_moved,
                v.devotion_stars_different,
                v.added_buttons
            ),
            None => "-".to_string(),
        };
        format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} ({}) | {} |",
            self.build,
            self.mode,
            fmt_dps(self.baseline_dps),
            fmt_dps(self.best_dps),
            pct,
            self.front_size,
            ttfi,
            ttcb,
            self.change_cost_total
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".to_string()),
            vector,
            self.confidence.as_deref().unwrap_or("-"),
        )
    }
}

fn fmt_dps(value: Option<f32>) -> String {
    value
        .map(|v| format!("{v:.0}"))
        .unwrap_or_else(|| "-".to_string())
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("repo root resolves")
}

fn select<'a>(filter: &'a [String], all: &[&'a str]) -> Result<Vec<&'a str>> {
    if filter.is_empty() {
        return Ok(all.to_vec());
    }
    for name in filter {
        if !all.contains(&name.as_str()) {
            bail!("unknown selection {name:?}; known: {}", all.join(", "));
        }
    }
    Ok(filter.iter().map(String::as_str).collect())
}

pub(crate) fn run(config: &CampaignConfig) -> Result<()> {
    let builds = select(
        &config.builds,
        &BUILD_INSTANCES.iter().map(|b| b.0).collect::<Vec<_>>(),
    )?;
    let modes = select(&config.modes, MODES)?;
    std::fs::create_dir_all(config.out_dir.join("cells"))?;
    std::fs::create_dir_all(config.out_dir.join("fronts"))?;

    let mut reports = Vec::new();
    for build in builds {
        let (_, file_name) = BUILD_INSTANCES
            .iter()
            .find(|(name, _)| *name == build)
            .expect("build name from the same table");
        let spec_path = repo_root().join(file_name);
        let raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&spec_path)
                .with_context(|| format!("read {}", spec_path.display()))?,
        )?;
        for mode in &modes {
            let cell_file = config
                .out_dir
                .join("cells")
                .join(format!("{build}-{mode}.json"));
            if let Ok(existing) = std::fs::read_to_string(&cell_file)
                && let Ok(report) = serde_json::from_str::<CellReport>(&existing)
            {
                println!("skip {build}/{mode}: checkpoint exists");
                reports.push(report);
                continue;
            }
            println!("run {build}/{mode} ({}s)", config.seconds);
            let report = run_cell(config, &raw, build, mode)?;
            std::fs::write(
                &cell_file,
                serde_json::to_string_pretty(&report).expect("cell report serializes"),
            )?;
            reports.push(report);
        }
    }

    write_markdown(&config.out_dir, &reports)?;
    Ok(())
}

fn apply_mode(raw: &serde_json::Value, mode: &str) -> Result<(serde_json::Value, Option<String>)> {
    let mut spec = raw.clone();
    let only = match mode {
        "unrestricted" => None,
        "gear-1" | "gear-2" => {
            let budget = if mode == "gear-1" { 1 } else { 2 };
            let object = spec
                .as_object_mut()
                .context("build spec must be a JSON object")?;
            let policy = object
                .entry("policy")
                .or_insert_with(|| serde_json::json!({}));
            policy["change_budgets"] = serde_json::json!({ "max_gear_base_changes": budget });
            Some("gear".to_string())
        }
        other => {
            let named = match other {
                "skills" => "skills",
                "devotions" => "devotions",
                "skills-devotions" => "skills,devotions",
                "components-augments" => "components,augments",
                _ => bail!("unknown mode {other:?}"),
            };
            Some(named.to_string())
        }
    };
    Ok((spec, only))
}

fn run_cell(
    config: &CampaignConfig,
    raw: &serde_json::Value,
    build: &str,
    mode: &str,
) -> Result<CellReport> {
    let (spec, only) = apply_mode(raw, mode)?;
    let front_path = config
        .out_dir
        .join("fronts")
        .join(format!("{build}-{mode}.json"));
    let model = crate::load_model(&config.game_dir)?;
    let run = run_improve_with_profile(
        spec,
        model,
        ImproveOptions {
            seconds: config.seconds,
            top: 1,
            only: only.as_deref(),
            save: None,
            archive_path: Some(&front_path),
            execution_profile: Some("practical"),
            frontier_axis: &[],
            change_cost: &[],
            budget_evals: None,
            no_proc_credit: false,
            item_pool_path: None,
        },
    )?;
    Ok(report_from_run(build, mode, config.seconds, &run))
}

/// The cell checkpoint for one improve run: scores, timing, change cost,
/// confidence, and the capped rejection-reason summary. Pure over the run
/// so checkpoints are testable without game data.
fn report_from_run(build: &str, mode: &str, seconds: u64, run: &crate::ImproveRun) -> CellReport {
    let candidates = run.front.ordered_candidates();
    let baseline_values = run.front.baseline.point.values;
    let mut report = CellReport {
        build: build.to_string(),
        mode: mode.to_string(),
        seconds,
        baseline_dps: Some(baseline_values[0]),
        best_dps: None,
        gain_dps: None,
        front_size: candidates.len(),
        filtered: run.filtered,
        first_improvement_secs: run.timing.map(|t| t.first_improvement_secs),
        best_found_secs: run.timing.map(|t| t.best_found_secs),
        change_cost_total: None,
        change_vector: None,
        confidence: None,
        evals: run.evals,
        cache_hit_rate: if run.cache_requests > 0 {
            Some(run.cache_hits as f32 / run.cache_requests as f32)
        } else {
            None
        },
        first_feasible_secs: run.first_feasible_secs,
        rejections: run.rejections.summary(),
    };
    if let Some(best) = candidates.first() {
        // The practical metric is authoritative when present; static DPS is
        // the fallback and keeps its own name.
        let (best_dps, baseline_dps) = run
            .deltas
            .get(&best.hash)
            .map(|delta| {
                (
                    delta.metrics.practical_dps.candidate,
                    delta.metrics.practical_dps.current,
                )
            })
            .unwrap_or((None, None));
        report.best_dps = best_dps.or(Some(best.point.values[0]));
        if let (Some(candidate), Some(current)) =
            (report.best_dps, baseline_dps.or(report.baseline_dps))
        {
            report.baseline_dps = Some(current);
            report.gain_dps = Some(candidate - current);
        }
        if let Some(delta) = run.deltas.get(&best.hash) {
            report.change_cost_total = delta.change_cost.total;
            report.change_vector = Some(delta.change_cost.vector);
            report.confidence = Some(delta.confidence.relative.clone());
        }
    } else {
        report.best_dps = None;
        report.gain_dps = None;
    }
    report
}

/// Four skills-only runs on the Grenado build with Ulzuin pinned at ranks
/// 0, 1, 14, and 15. The charge breakpoints must appear as discrete gains.
pub(crate) fn run_ulzuin_comparison(config: &CampaignConfig) -> Result<Vec<UlzuinRow>> {
    let spec_path = repo_root()
        .join("fixtures")
        .join("acceptance")
        .join("sorcerer_ZP4m7YGZ.json");
    let raw: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&spec_path)
            .with_context(|| format!("read {}", spec_path.display()))?,
    )?;
    let mut rows = Vec::new();
    for rank in [0u8, 1, 14, 15] {
        let label = format!("ulzuin-{rank}");
        let cell_file = config
            .out_dir
            .join("cells")
            .join(format!("grenado-{label}.json"));
        if let Ok(existing) = std::fs::read_to_string(&cell_file)
            && let Ok(row) = serde_json::from_str::<UlzuinRow>(&existing)
        {
            println!("skip grenado/{label}: checkpoint exists");
            rows.push(row);
            continue;
        }
        let mut spec = raw.clone();
        spec["policy"]["skills"]["pins"] = serde_json::json!([{
            "skill": "records/skills/playerclass02/passive2.dbr",
            "kind": { "exact": rank }
        }]);
        let model = crate::load_model(&config.game_dir)?;
        let run = run_improve_with_profile(
            spec,
            model,
            ImproveOptions {
                seconds: config.seconds,
                top: 1,
                only: Some("skills"),
                save: None,
                archive_path: None,
                execution_profile: Some("practical"),
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )?;
        let candidates = run.front.ordered_candidates();
        let row = UlzuinRow {
            pinned_rank: rank,
            best_practical_dps: candidates
                .first()
                .and_then(|best| run.deltas.get(&best.hash))
                .and_then(|delta| delta.metrics.practical_dps.candidate),
            front_size: candidates.len(),
        };
        std::fs::write(
            &cell_file,
            serde_json::to_string_pretty(&row).expect("ulzuin row serializes"),
        )?;
        rows.push(row);
    }
    Ok(rows)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct UlzuinRow {
    pub pinned_rank: u8,
    pub best_practical_dps: Option<f32>,
    pub front_size: usize,
}

fn write_markdown(out_dir: &Path, reports: &[CellReport]) -> Result<()> {
    let mut text = String::from(
        "# Restricted-optimization acceptance campaign\n\n\
         | build | mode | baseline dps | best dps | gain | front | ttfi s | ttcb s | cost total (vector) | confidence |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
    );
    for report in reports {
        text.push_str(&report.markdown_row());
        text.push('\n');
    }
    std::fs::write(out_dir.join("campaign.md"), text)?;
    Ok(())
}
