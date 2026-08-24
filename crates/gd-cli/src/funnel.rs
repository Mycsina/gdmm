//! Wave 7 F2: the staged discovery funnel over build skeletons
//! (tasks/m23.md section 11 F2). Each skeleton becomes a from-scratch
//! ALNS search with fixed masteries, a locked main skill, and an
//! evaluation-count budget. Cells checkpoint to disk, so an interrupted
//! run resumes where it stopped.

use crate::{LoadedModel, load_model};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) struct FunnelConfig {
    pub game_dir: PathBuf,
    pub out_dir: PathBuf,
    pub skeletons_path: PathBuf,
    pub sweep_evals: u64,
    pub survivor_evals: u64,
    pub final_evals: u64,
    pub top_survivors: usize,
    pub top_finalists: usize,
    pub seconds: Option<u64>,
    /// Skeleton indices to run (default: all).
    pub limit: Option<Vec<usize>>,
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

fn rank_cells(cells: &[(usize, FunnelCell)]) -> Vec<(usize, FunnelCell)> {
    let mut sorted = cells.to_vec();
    sorted.sort_by(|(_, a), (_, b)| {
        b.dps
            .partial_cmp(&a.dps)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    sorted
}

pub(crate) fn run(config: &FunnelConfig) -> Result<()> {
    let mut skeletons = load_skeletons(&config.skeletons_path)?;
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
    if skeletons.is_empty() {
        bail!("no skeletons to run");
    }
    std::fs::create_dir_all(config.out_dir.join("cells"))?;

    println!(
        "stage 1: sweep, {} skeletons x {} evals",
        skeletons.len(),
        config.sweep_evals
    );
    let model = load_model(&config.game_dir)?;
    let mut stage1 = Vec::new();
    for idx in 0..skeletons.len() {
        let cell = load_or_run_cell(config, &model, &skeletons, idx, "stage1")?;
        stage1.push((idx, cell));
    }
    let survivors_ranked = rank_cells(&stage1);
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
        let cell = load_or_run_cell(config, &model, &skeletons, idx, "stage3")?;
        stage3.push((idx, cell));
    }
    let finalists_ranked = rank_cells(&stage3);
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
        let cell = load_or_run_cell(config, &model, &skeletons, idx, "stage4")?;
        stage4.push((idx, cell));
    }

    write_summary(config, &stage1, &stage3, &stage4)?;
    Ok(())
}

fn write_summary(
    config: &FunnelConfig,
    stage1: &[(usize, FunnelCell)],
    stage3: &[(usize, FunnelCell)],
    stage4: &[(usize, FunnelCell)],
) -> Result<()> {
    let mut text = String::from(
        "# Wave 7 discovery funnel\n\n## Stage 4 finals\n\n\
         | pair | main skill | dps | survival | confidence |\n|---|---|---|---|---|\n",
    );
    for (_, cell) in stage4 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} | {:.0} | {} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps, cell.survival, cell.confidence
        ));
    }
    text.push_str("\n## Stage 3 survivors\n\n| pair | main skill | dps |\n|---|---|---|\n");
    for (_, cell) in stage3 {
        text.push_str(&format!(
            "| [{}, {}] | {} | {:.0} |\n",
            cell.pair[0], cell.pair[1], cell.main_skill, cell.dps
        ));
    }
    text.push_str(&format!("\nStage 1 swept {} skeletons.\n", stage1.len()));
    std::fs::write(config.out_dir.join("funnel.md"), text)?;
    Ok(())
}
