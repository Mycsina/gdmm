//! Wave 7 F2: the staged discovery funnel over build skeletons
//! (tasks/m23.md section 11 F2). Each skeleton becomes a from-scratch
//! ALNS search with fixed masteries, a locked main skill, and an
//! evaluation-count budget. Cells checkpoint to disk, so an interrupted
//! run resumes where it stopped.
//!
//! Wave 7 F4 adds the confidence gate to every ranking decision
//! (survivor promotion, finalist promotion, and the final table): a cell
//! whose absolute confidence label is `unsupported` cannot rank above
//! validated or modelled cells unless `--allow-approximate` lifts the
//! gate. Labels stay visible in the summary either way.

use crate::{LoadedModel, load_model};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) struct FunnelConfig {
    pub game_dir: PathBuf,
    pub out_dir: PathBuf,
    pub sweep_evals: u64,
    pub survivor_evals: u64,
    pub final_evals: u64,
    pub top_survivors: usize,
    pub top_finalists: usize,
    pub seconds: Option<u64>,
    /// Skeleton indices to run (default: all). Only `dev funnel` reads a
    /// skeleton file, so only that entry point sets this.
    pub limit: Option<Vec<usize>>,
    /// Wave 7 F4 confidence gate: when false (the default), a cell whose
    /// absolute confidence label is `unsupported` cannot rank above
    /// validated or modelled cells. When true, unsupported cells rank by
    /// DPS like any other; either way the label stays visible in the
    /// summary.
    pub allow_approximate: bool,
    /// Optional markdown lines written right after the funnel.md title
    /// (`discover` records its filters and match count there).
    pub preamble: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FunnelCell {
    pub pair: [u8; 2],
    pub main_skill: String,
    pub skill_name: String,
    pub dps: f32,
    pub survival: f32,
    pub confidence: String,
    pub evals_used: u64,
}

fn load_skeletons(path: &Path) -> Result<Vec<gd_model::skeleton::BuildSkeleton>> {
    let raw: gd_model::skeleton::SkeletonFile = serde_json::from_str(
        &std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?,
    )?;
    if raw.format != gd_model::skeleton::SKELETONS_FORMAT {
        bail!(
            "{} has format {:?}; expected {:?}",
            path.display(),
            raw.format,
            gd_model::skeleton::SKELETONS_FORMAT
        );
    }
    Ok(raw.skeletons)
}

fn cell_path(out_dir: &Path, stage: &str, idx: usize) -> PathBuf {
    out_dir.join(stage).join(format!("skeleton-{idx}.json"))
}

fn load_or_run_cell(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeletons: &[gd_model::skeleton::BuildSkeleton],
    idx: usize,
    stage: &str,
) -> Result<FunnelCell> {
    let path = cell_path(&config.out_dir, stage, idx);
    if let Ok(existing) = std::fs::read_to_string(&path)
        && let Ok(cell) = serde_json::from_str::<FunnelCell>(&existing)
    {
        return Ok(cell);
    }
    let budget = match stage {
        "stage1" => config.sweep_evals,
        "stage3" => config.survivor_evals,
        "stage4" => config.final_evals,
        other => bail!("unknown stage {other:?}"),
    };
    let seed = 1_000 + idx as u64;
    let (cell, _) = run_skeleton_search(config, model, &skeletons[idx], budget, seed)?;
    checkpoint_cell(&path, &cell)?;
    Ok(cell)
}

/// One restricted from-scratch search for a skeleton: fixed mastery pair,
/// locked main skill, practical rotation, evaluation-count budget.
fn run_skeleton_search(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeleton: &gd_model::skeleton::BuildSkeleton,
    budget_evals: u64,
    seed: u64,
) -> Result<(FunnelCell, Vec<gd_search::archive::ArchiveEntry>)> {
    let [a, b] = skeleton.mastery_pair;
    let user = gd_model::build_policy::UserPolicy {
        masteries: gd_model::build_policy::MasteryPolicy::Fixed([a, b]),
        skills: gd_model::build_policy::SkillPolicy {
            pins: vec![gd_model::build_policy::SkillPin {
                skill: skeleton.main_skill.clone(),
                kind: gd_model::build_policy::SkillPinKind::Minimum(1),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let compiled = gd_model::build_policy::compile(
        &user,
        &gd_model::build_policy::PolicyCompile {
            baseline: None,
            trees: &model.trees,
            items: &model.items,
            devotions: &model.devotions,
        },
    )
    .map_err(|err| anyhow::anyhow!("policy compile failed: {err}"))?;

    let rotation = gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset("practical")
            .context("practical execution profile")?,
    );
    let cfg = crate::search_config_for_skeleton(
        model,
        [a, b],
        &skeleton.main_skill,
        compiled,
        budget_evals,
        seed,
        config.seconds.map(Duration::from_secs),
        rotation,
    );

    let mut engine = gd_search::search::SearchEngine::try_new(crate::evaluator_for(model)?, cfg)
        .map_err(anyhow::Error::msg)?;
    let outcome = engine.run(&model.items);

    let mut best_entry: Option<gd_search::archive::ArchiveEntry> = None;
    let mut best_dps = f32::NEG_INFINITY;
    for entry in &outcome.archive {
        if entry.point.dps() > best_dps {
            best_dps = entry.point.dps();
            best_entry = Some(entry.clone());
        }
    }
    let (point, build, result) = match &best_entry {
        Some(entry) => {
            let result = outcome
                .builds
                .iter()
                .find(|(_, b, _)| engine.ev.build_hash(b) == entry.hash)
                .map(|(_, _, r)| r.clone());
            (entry.point, entry.build.clone(), result)
        }
        None => {
            // A skeleton can legitimately produce nothing feasible within
            // its budget. Such cells report zero DPS and rank last instead
            // of aborting the funnel.
            let cell = FunnelCell {
                pair: skeleton.mastery_pair,
                main_skill: skeleton.main_skill.clone(),
                skill_name: skeleton.skill_name.clone(),
                dps: 0.0,
                survival: 0.0,
                confidence: String::new(),
                evals_used: engine.evals_used(),
            };
            return Ok((cell, Vec::new()));
        }
    };

    let confidence = result
        .map(|result| {
            let components = gd_evaluator::confidence::build_confidence_components(
                &engine.ev,
                &build,
                Some(&skeleton.main_skill),
                &result,
            );
            gd_evaluator::confidence::ConfidenceReport::new(components)
                .absolute()
                .label()
                .to_string()
        })
        .unwrap_or_default();

    let cell = FunnelCell {
        pair: skeleton.mastery_pair,
        main_skill: skeleton.main_skill.clone(),
        skill_name: skeleton.skill_name.clone(),
        dps: point.dps(),
        survival: point.values[2],
        confidence,
        evals_used: engine.evals_used(),
    };

    Ok((cell, outcome.archive))
}

fn checkpoint_cell(path: &Path, cell: &FunnelCell) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("cell path parent")?)?;
    std::fs::write(path, serde_json::to_string_pretty(cell)?)?;
    Ok(())
}

/// The Wave 7 F4 confidence gate as a rank key: `(demoted, dps)`. A cell
/// whose absolute confidence label is `unsupported` is demoted below every
/// trusted (capture-validated / rule-validated / modelled) cell when the
/// gate is active; `approximate` labels stay in place, ranked by DPS like
/// any other cell. With `demote_unsupported` false, ordering is DPS only.
fn demoted(demote_unsupported: bool, confidence: &str) -> bool {
    demote_unsupported && confidence == "unsupported"
}

/// Rank cells by the F4 rank key: non-empty results first, undemoted
/// before demoted within that group, then descending DPS. Stable, so
/// equal keys keep their input order.
fn rank_cells(cells: &[(usize, FunnelCell)], demote_unsupported: bool) -> Vec<(usize, FunnelCell)> {
    let mut sorted = cells.to_vec();
    sorted.sort_by(|(_, a), (_, b)| {
        let empty_a = a.dps <= 0.0 && a.confidence.is_empty();
        let empty_b = b.dps <= 0.0 && b.confidence.is_empty();
        empty_a
            .cmp(&empty_b)
            .then(
                demoted(demote_unsupported, &a.confidence)
                    .cmp(&demoted(demote_unsupported, &b.confidence)),
            )
            .then(
                b.dps
                    .partial_cmp(&a.dps)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    sorted
}

pub(crate) fn run(config: &FunnelConfig, skeletons_path: &Path) -> Result<()> {
    let mut skeletons = load_skeletons(skeletons_path)?;
    if let Some(indices) = &config.limit {
        let mut kept = Vec::new();
        for &i in indices {
            if i >= skeletons.len() {
                bail!("skeleton index {i} out of range (0..{})", skeletons.len());
            }
            kept.push(skeletons[i].clone());
        }
        skeletons = kept;
    }
    let model = load_model(&config.game_dir)?;
    funnel_over(config, &model, skeletons)
}

/// The staged funnel over an in-memory skeleton list: the single code path
/// behind `gdmm dev funnel` and `gdmm discover`.
pub(crate) fn funnel_over(
    config: &FunnelConfig,
    model: &LoadedModel,
    skeletons: Vec<gd_model::skeleton::BuildSkeleton>,
) -> Result<()> {
    if skeletons.is_empty() {
        bail!("no skeletons to run");
    }
    std::fs::create_dir_all(config.out_dir.join("cells"))?;
    let demote_unsupported = !config.allow_approximate;

    println!(
        "stage 1: sweep, {} skeletons x {} evals",
        skeletons.len(),
        config.sweep_evals
    );
    let mut stage1 = Vec::new();
    for idx in 0..skeletons.len() {
        let cell = load_or_run_cell(config, model, &skeletons, idx, "stage1")?;
        stage1.push((idx, cell));
    }
    let survivors_ranked = rank_cells(&stage1, demote_unsupported);
    let survivor_indices: Vec<usize> = survivors_ranked
        .iter()
        .take(config.top_survivors)
        .map(|(idx, _)| *idx)
        .collect();
    drop(survivors_ranked);

    println!(
        "stage 3: survivors, {} x {} evals",
        survivor_indices.len(),
        config.survivor_evals
    );
    let mut stage3 = Vec::new();
    for &idx in &survivor_indices {
        let cell = load_or_run_cell(config, model, &skeletons, idx, "stage3")?;
        stage3.push((idx, cell));
    }
    let finalists_ranked = rank_cells(&stage3, demote_unsupported);
    let finalist_indices: Vec<usize> = finalists_ranked
        .iter()
        .take(config.top_finalists)
        .map(|(idx, _)| *idx)
        .collect();
    drop(finalists_ranked);

    println!(
        "stage 4: finals, {} x {} evals",
        finalist_indices.len(),
        config.final_evals
    );
    let mut stage4 = Vec::new();
    for &idx in &finalist_indices {
        let cell = load_or_run_cell(config, model, &skeletons, idx, "stage4")?;
        stage4.push((idx, cell));
    }
    // The final table obeys the same confidence gate as every promotion:
    // the summary is ranked by the F4 rank key, not by stage-3 order.
    let finals_ranked = rank_cells(&stage4, demote_unsupported);
    write_summary(config, &stage1, &stage3, &finals_ranked)?;
    Ok(())
}

fn write_summary(
    config: &FunnelConfig,
    stage1: &[(usize, FunnelCell)],
    stage3: &[(usize, FunnelCell)],
    stage4: &[(usize, FunnelCell)],
) -> Result<()> {
    let preamble = config.preamble.as_deref().unwrap_or("");
    let mut text = format!(
        "# Wave 7 discovery funnel\n\n{preamble}## Stage 4 finals\n\n\
         | pair | main skill | dps | survival | confidence |\n|---|---|---|---|---|\n",
    );
    for (_, cell) in stage4 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} | {:.0} | {} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps, cell.survival, cell.confidence
        ));
    }
    // The confidence column keeps approximate/unsupported labels visible
    // at the survivor boundary too (F4: visibly flagged everywhere).
    text.push_str(
        "\n## Stage 3 survivors\n\n| pair | main skill | dps | confidence |\n|---|---|---|---|\n",
    );
    for (_, cell) in stage3 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} | {} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps, cell.confidence
        ));
    }
    text.push_str(&format!("\nStage 1 swept {} skeletons.\n", stage1.len()));
    std::fs::write(config.out_dir.join("funnel.md"), text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(confidence: &str, dps: f32) -> FunnelCell {
        FunnelCell {
            pair: [1, 2],
            main_skill: format!("skill-{confidence}-{dps}"),
            skill_name: String::new(),
            dps,
            survival: 0.0,
            confidence: confidence.to_string(),
            evals_used: 1,
        }
    }

    fn labels(ranked: &[(usize, FunnelCell)]) -> Vec<&str> {
        ranked.iter().map(|(_, c)| c.confidence.as_str()).collect()
    }

    /// The core F4 rule: an unsupported headline cannot outrank a
    /// capture-validated row, no matter how much higher its DPS is.
    #[test]
    fn unsupported_demotes_below_validated() {
        let cells = vec![
            (0, cell("unsupported", 900.0)),
            (1, cell("capture-validated", 100.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(labels(&ranked), ["capture-validated", "unsupported"]);
    }

    /// Approximate stays in place: it is visible, not demoted, so it
    /// keeps the top spot it earned on DPS.
    #[test]
    fn approximate_stays_in_place() {
        let cells = vec![
            (0, cell("approximate", 300.0)),
            (1, cell("capture-validated", 100.0)),
            (2, cell("modeled", 200.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(
            labels(&ranked),
            ["approximate", "modeled", "capture-validated"]
        );
    }

    /// --allow-approximate lifts the gate: unsupported ranks by DPS and
    /// only its label marks it.
    #[test]
    fn gate_off_ranks_purely_by_dps() {
        let cells = vec![
            (0, cell("unsupported", 900.0)),
            (1, cell("capture-validated", 100.0)),
        ];
        let ranked = rank_cells(&cells, false);
        assert_eq!(labels(&ranked), ["unsupported", "capture-validated"]);
    }

    /// Within a demotion class the order is descending DPS; every trusted
    /// label (modelled included) beats unsupported.
    #[test]
    fn within_class_order_is_dps_and_all_trusted_beat_unsupported() {
        let cells = vec![
            (0, cell("rule-validated", 50.0)),
            (1, cell("unsupported", 800.0)),
            (2, cell("modeled", 150.0)),
            (3, cell("capture-validated", 20.0)),
        ];
        let ranked = rank_cells(&cells, true);
        assert_eq!(
            labels(&ranked),
            [
                "modeled",
                "rule-validated",
                "capture-validated",
                "unsupported"
            ]
        );
    }

    /// Cells with no feasible build carry an empty label; they keep DPS
    /// ordering (0.0) inside the undemoted class, which naturally drops
    /// them below any productive row without special-casing.
    #[test]
    fn empty_label_is_not_demoted() {
        let cells = vec![(0, cell("", 0.0)), (1, cell("modeled", 10.0))];
        let ranked = rank_cells(&cells, true);
        assert_eq!(labels(&ranked), ["modeled", ""]);
    }
    #[test]
    fn empty_cells_rank_last_even_above_demotion() {
        let cells = vec![
            (0, cell("unsupported", 199_148.0)),
            (1, cell("", 0.0)),
            (2, cell("approximate", 41_799.0)),
        ];
        let ranked = rank_cells(&cells, true);
        let names: Vec<String> = ranked.into_iter().map(|(_, c)| c.main_skill).collect();
        assert!(names[0].contains("approximate-41799") || names[2].contains("unsupported-199148"));
        // The empty cell is always last.
        assert!(
            names[2].contains("skill--0"),
            "empty cell ranks last: {names:?}"
        );
    }
}
