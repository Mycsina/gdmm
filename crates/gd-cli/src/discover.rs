//! The discovery policy command (`gdmm discover`,
//! One user workflow over the loaded model:
//! generate the build skeletons, filter them by playstyle and mastery pair,
//! and hand the matched list to the staged funnel as `gdmm dev funnel` —
//! this module owns no funnel logic of its own.
//!
//! Only filters the parsed data supports today are exposed: playstyle,
//! pet exclusion, and mastery pair. Damage types are not on
//! [`BuildSkeleton`] and button counts are unknown before a search runs,
//! so those flags do not exist yet; the command help says so.

use crate::funnel::{self, FunnelConfig};
use crate::load_model;
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use gd_model::skeleton::{BuildSkeleton, Playstyle, SkeletonFile};
use std::path::PathBuf;

/// The playstyles `--style` accepts. `unknown` is deliberately not a
/// choice: an unknown-playstyle skeleton has no evidence behind it, so it
/// only ever matches an unfiltered run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum StyleFilter {
    Attacker,
    Caster,
    Channel,
    Pet,
}

impl StyleFilter {
    fn playstyle(self) -> Playstyle {
        match self {
            Self::Attacker => Playstyle::Attacker,
            Self::Caster => Playstyle::Caster,
            Self::Channel => Playstyle::Channel,
            Self::Pet => Playstyle::Pet,
        }
    }
}

pub(crate) struct DiscoverConfig {
    pub game_dir: PathBuf,
    pub out_dir: PathBuf,
    pub style: Option<StyleFilter>,
    pub no_pets: bool,
    /// Restrict to one mastery pair, ascending.
    pub class_pair: Option<[u8; 2]>,
    pub sweep_evals: u64,
    pub survivor_evals: u64,
    pub final_evals: u64,
    pub top_survivors: usize,
    pub top_finalists: usize,
    pub seconds: Option<u64>,
    /// Confidence gate passthrough.
    pub allow_approximate: bool,
    pub telemetry: bool,
}

/// Parse `--class-pair <id,id>`: exactly two class ids, normalized to the
/// ascending order skeletons use.
pub(crate) fn parse_class_pair(raw: &[u8]) -> Result<Option<[u8; 2]>> {
    match raw {
        [] => Ok(None),
        [a, b] => Ok(Some([*a.min(b), *a.max(b)])),
        other => bail!(
            "--class-pair takes exactly two comma-separated class ids, got {}",
            other.len()
        ),
    }
}

fn matches(
    skeleton: &BuildSkeleton,
    style: Option<StyleFilter>,
    no_pets: bool,
    class_pair: Option<[u8; 2]>,
) -> bool {
    if let Some(want) = style
        && skeleton.playstyle != want.playstyle()
    {
        return false;
    }
    if no_pets && skeleton.playstyle == Playstyle::Pet {
        return false;
    }
    if let Some(pair) = class_pair
        && skeleton.mastery_pair != pair
    {
        return false;
    }
    true
}

/// The human-readable filter description used by both the stdout line and
/// the funnel.md preamble.
fn describe(config: &DiscoverConfig) -> String {
    let mut parts = Vec::new();
    match config.style {
        Some(style) => parts.push(format!(
            "style={}",
            style.to_possible_value().unwrap().get_name()
        )),
        None => parts.push("style=any".to_string()),
    }
    if config.no_pets {
        parts.push("no-pets".to_string());
    }
    if let Some([a, b]) = config.class_pair {
        parts.push(format!("class-pair={a},{b}"));
    }
    parts.join(", ")
}

pub(crate) fn run(config: &DiscoverConfig) -> Result<()> {
    let model = load_model(&config.game_dir)?;
    let all = gd_model::skeleton::generate_skeletons(&model.trees, &model.vocab);
    let matched: Vec<BuildSkeleton> = all
        .iter()
        .filter(|s| matches(s, config.style, config.no_pets, config.class_pair))
        .cloned()
        .collect();

    // The one plain-language line: how many skeletons passed the filters.
    println!(
        "discovery filters ({}) matched {} of {} generated skeletons",
        describe(config),
        matched.len(),
        all.len()
    );
    if matched.is_empty() {
        bail!("nothing to discover: no generated skeleton matches the requested filters");
    }

    // Provenance: the exact filtered candidate list the funnel ran over.
    std::fs::create_dir_all(&config.out_dir).context("create discovery output dir")?;
    let file = SkeletonFile::new(matched.clone());
    std::fs::write(
        config.out_dir.join("discovered-skeletons.json"),
        serde_json::to_string_pretty(&file)?,
    )?;

    let funnel_config = FunnelConfig {
        game_dir: config.game_dir.clone(),
        out_dir: config.out_dir.clone(),
        sweep_evals: config.sweep_evals,
        survivor_evals: config.survivor_evals,
        final_evals: config.final_evals,
        top_survivors: config.top_survivors,
        top_finalists: config.top_finalists,
        seconds: config.seconds,
        limit: None,
        allow_approximate: config.allow_approximate,
        telemetry: config.telemetry,
        preamble: Some(format!(
            "Filters: {}.\n\nMatched {} of {} generated skeletons \
             (full list: discovered-skeletons.json).\n\n",
            describe(config),
            matched.len(),
            all.len()
        )),
    };
    funnel::funnel_over(&funnel_config, &model, matched)?;
    println!(
        "wrote {}",
        funnel_config.out_dir.join("funnel.md").display()
    );
    Ok(())
}
