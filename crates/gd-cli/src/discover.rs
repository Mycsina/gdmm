//! The production discovery command (`gdmm discover`).
//!
//! This module owns command parsing and delegates the operation to the
//! skeleton-discovery portfolio in gd-search. Developer funnel diagnostics
//! remain under `gdmm dev funnel`.
//!
//! Only filters the parsed data supports today are exposed: playstyle,
//! pet exclusion, and mastery pair. Damage types are not on
//! [`BuildSkeleton`] and button counts are unknown before a search runs,
//! so those flags do not exist yet; the command help says so.

use anyhow::{Result, bail};
use clap::ValueEnum;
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

pub(crate) struct DiscoverConfig {
    pub out_dir: PathBuf,
    pub style: Option<StyleFilter>,
    pub no_pets: bool,
    /// Restrict to one mastery pair, ascending.
    pub class_pair: Option<[u8; 2]>,
    pub evals: u64,
    pub allocator_diagnostic: u64,
    pub seconds: u64,
    pub portfolio_limit: Option<usize>,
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

/// The human-readable filter description used by the portfolio report.
pub(crate) fn describe(config: &DiscoverConfig) -> String {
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

pub(crate) fn run(config: &DiscoverConfig, game_dir: &std::path::Path) -> Result<()> {
    let model = crate::load_model(game_dir)?;
    crate::portfolio::run(config, &model)
}
