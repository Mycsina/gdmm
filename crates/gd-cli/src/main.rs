use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use gd_cli::study;
use gd_data::{arc, arz, tags};
use gd_search::ablation::{DevotionAblation, MasteryAblation, SkillAblation, SlotAblation};
use gd_session::{EvaluationRuntime, EvaluationSession, SessionAssumptions, SessionContext};

mod archetypes;
pub(crate) mod campaign;
pub(crate) mod discover;
pub(crate) mod funnel;
mod gearswap;
mod inventory_build;
pub(crate) mod portfolio;

/// Evaluator over an already-loaded model, for harnesses that drive the
/// search engine directly.
pub(crate) fn evaluator_for(model: &LoadedModel) -> Result<gd_evaluator::build::Evaluator<'_>> {
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &model.store.provenance.fingerprint());
    let mut ev = gd_evaluator::build::Evaluator {
        trees: &model.trees,
        items: &model.items,
        vocab: &model.vocab,
        constellations: &model.devotions.constellations,
        star_stats: &model.devotions.star_stats,
        affinity: &model.devotions.affinity,
        devotion_names: &model.devotions.names,
        procs: &model.devotions.procs,
        sets: &model.items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&model.vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    Ok(ev)
}

#[cfg(test)]
mod m30_cli_portfolio_tests {
    use super::*;

    fn parse_cli(args: &[&str]) -> Result<Cli, clap::error::Error> {
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        std::thread::Builder::new()
            .name("cli-parse".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || Cli::try_parse_from(args))
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn discover_defaults_to_the_portfolio_route() {
        let cli = parse_cli(&["gdmm", "discover"]).unwrap();
        let Command::Discover {
            evals,
            allocator_diagnostic,
            seconds,
            out,
            ..
        } = cli.cmd
        else {
            panic!("expected discover command");
        };
        assert_eq!(evals, 2_000);
        assert_eq!(allocator_diagnostic, 20_000);
        assert_eq!(seconds, 60);
        assert_eq!(out, PathBuf::from("target/gdmm/discovery"));
    }

    #[test]
    fn discover_rejects_removed_staged_flags() {
        assert!(parse_cli(&["gdmm", "discover", "--sweep-evals", "8"]).is_err());
        assert!(parse_cli(&["gdmm", "discover", "--top-survivors", "1"]).is_err());
    }
}

/// Search configuration for one discovery skeleton: fixed mastery pair
/// via policy, locked main skill, practical rotation, evaluation budget.
pub(crate) fn search_config_for_skeleton(
    _model: &LoadedModel,
    classes: [u8; 2],
    main_skill: &str,
    policy: gd_model::build_policy::CompiledBuildPolicy,
    budget_evals: u64,
    seed: u64,
    seconds: Option<std::time::Duration>,
    rotation: gd_rotation::RotationConfig,
) -> gd_search::search::SearchConfig {
    gd_search::search::SearchConfig {
        classes,
        main_skill: Some(main_skill.to_string()),
        budget_evals: Some(budget_evals),
        objective: gd_search::search::Objective::Dps,
        baseline: Default::default(),
        constraints: Default::default(),
        level: 100,
        enemy_resist: [0.0; gd_model::damage::N_TYPES],
        enemy_da: 3000.0,
        enemy_armor: 4000.0,
        enemy_absorption: 100.0,
        enemy_freeze_eligible: false,
        enemy_pack_size: 1.0,
        enemy_pack_radius: 6.0,
        beam_width: 64,
        timeout: seconds.unwrap_or(std::time::Duration::from_secs(3600)),
        top_n: 1,
        seed,
        roll_mode: gd_model::rolls::RollMode::Nominal,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(rotation),
        execution_profiles: Vec::new(),
        execution_aggregation: None,
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        archive: Some(Default::default()),
        frontier_schema: None,
        search_mode: gd_search::alns::SearchMode::Alns,
        kernel_repair: None,
        policy: Some(policy),
        initial_build: None,
        initial_candidate: None,
        preserve_initial_build: false,
        init_budget_seconds: None,
        locked_items: Vec::new(),
        item_pool: None,
        search_source: gd_search::search::SearchSource::Hypothetical,
        improve_subsystems: None,
        optimize_replacements_only: false,
        diverse: None,
        frontier_baseline: None,
        frontier_cost_weights: None,
    }
}

#[cfg(test)]
mod fuzz;
mod mutate;

#[derive(Parser)]
#[command(name = "gdmm", about = "Grim Dawn minmaxer")]
struct Cli {
    /// Grim Dawn install directory (default: auto-discovered CrossOver bottle).
    #[arg(long)]
    game_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Evaluate an arbitrary build from a JSON spec file.
    Build {
        /// Path to a JSON build spec (see --help/README).
        spec: PathBuf,
        /// Stat roll mode: nominal, min, max, conservative-<percent>, or
        /// imported.
        #[arg(long, default_value = "nominal")]
        roll_mode: String,
        /// Evaluate with the rotation scheduler (action-stream DPS, action
        /// log, energy trace, rotation-aware proc binding) instead of the
        /// static per-skill rate model. The spec's optional `"rotation"`
        /// block (priority list, seconds, max actions per minute, movement
        /// uptime loss) is honored; the flags below override it.
        #[arg(long)]
        rotation: bool,
        /// Length of the simulated rotation window in seconds (default 30).
        #[arg(long)]
        rotation_seconds: Option<f64>,
        /// Maximum button presses per minute the rotation may execute.
        #[arg(long)]
        max_actions_per_minute: Option<f32>,
        /// Fraction of the timeline spent moving instead of casting (0..1,
        /// default 0).
        #[arg(long)]
        movement_uptime_loss: Option<f32>,
        /// Named execution profile for the rotation scheduler.
        #[arg(long)]
        execution_profile: Option<String>,
        /// Disable the default-attack filler stream: idle
        /// windows stay empty and granted weapon-pool attacks report
        /// unsupported, reproducing pre-filler evaluations byte-for-byte.
        #[arg(long)]
        no_filler: bool,
        /// Evaluate the scenario survival model and print the
        /// per-scenario outcome table. A comma-separated scenario list (one
        /// of trash-aoe, fast-small-hits, large-burst, spell-burst,
        /// sustained-boss, celestial) or "all".
        #[arg(long)]
        scenarios: Option<String>,
    },
    /// Find baseline-relative improvements for an existing build.
    Improve {
        /// Path to a JSON build spec.
        spec: PathBuf,
        /// Search budget in seconds (default 60).
        #[arg(long, default_value_t = 60)]
        seconds: u64,
        /// Number of improvements to show (default 3).
        #[arg(long, default_value_t = 3)]
        top: usize,
        /// Mutable parts to search. Repeat or comma-separate selectors:
        /// base, prefix, suffix, ascended, component(s), augment(s),
        /// relic-bonus, attributes, devotions, skills, or part:slot.
        #[arg(long, action = clap::ArgAction::Append)]
        only: Vec<String>,
        /// Write the selected improvement as a JSON build spec.
        #[arg(long)]
        save: Option<PathBuf>,
        /// Write the improvement front as a JSON archive.
        #[arg(long)]
        front: Option<PathBuf>,
        /// Named execution profile for improvement scoring.
        #[arg(long)]
        execution_profile: Option<String>,
        /// Frontier axes as metric:epsilon pairs, comma-separated
        /// (example: --axes practical_dps:500,survival:3).
        #[arg(long)]
        axes: Option<String>,
        /// Baseline change-cost weights as name=value (repeatable).
        #[arg(long = "change-cost")]
        change_cost: Vec<String>,
        /// Disable the score-path trigger-stream proc credit: scores
        /// revert to the pre-credit pipeline bit-for-bit.
        #[arg(long)]
        no_proc_credit: bool,
        /// Keep the legacy single-objective improve search instead of the
        /// default damage/survival tradeoff portfolio.
        #[arg(long)]
        single_objective: bool,
        /// Encounter scenario used as the primary survival signal in
        /// portfolio mode (for example: sustained-boss or celestial).
        #[arg(long)]
        encounter: Option<String>,
        /// Hard survival floor as scenario=seconds (repeatable) in portfolio
        /// mode.
        #[arg(long = "survival-floor")]
        survival_floor: Vec<String>,
        /// Optional total search evaluator-request budget for the five-chain
        /// portfolio. It is divided across preferences; baseline and
        /// post-processing work are reported separately in saved metadata.
        #[arg(long = "portfolio-candidate-evals", alias = "portfolio-evals")]
        portfolio_candidate_evals: Option<u64>,
        /// Minimum practical DPS as a percent of the baseline (0..=100).
        #[arg(long = "practical-dps-floor", alias = "minimum-dps-percent")]
        minimum_dps_percent: Option<f32>,
        /// Restrict mutable gear to exact owned rows from this pool.
        #[arg(long)]
        item_pool: Option<PathBuf>,
    },
    /// Deterministic per-slot gear-swap advice. Owned mode reads exact
    /// inventory rows and uses stash-and-gdia sources by default. The
    /// --ownership-scope all-owned mode also includes equipped and inventory
    /// rows. The --general flag scans player-usable bases as a separate mode.
    /// Repairs are local to the replacement and the affected slot.
    Swap {
        /// Path to a JSON build spec.
        spec: PathBuf,
        /// Path to an exact owned-inventory envelope from inventory-build.
        #[arg(long, conflicts_with = "general")]
        stash: Option<PathBuf>,
        /// Scan every player-usable base in the loaded ItemDb. This mode is
        /// not an ownership claim and is never selected implicitly.
        #[arg(long, conflicts_with = "stash")]
        general: bool,
        /// Owned source scope (default: stash-and-gdia).
        #[arg(long, value_enum, default_value_t = gearswap::OwnershipScope::StashAndGdia)]
        ownership_scope: gearswap::OwnershipScope,
        /// Also sweep the top-K × top-K grid across improving slot pairs.
        #[arg(long)]
        pairs: bool,
        /// Alternatives per slot feeding --pairs (default 6).
        #[arg(long, default_value_t = 6)]
        pair_top: usize,
        /// Evaluation cap for the --pairs pass (default 20000).
        #[arg(long, default_value_t = 20000)]
        max_evals: u64,
        /// Alternatives listed per slot (default 3).
        #[arg(long, default_value_t = 3)]
        top: usize,
        /// Number of exact Tier-0 candidates per slot sent to coupled repair
        /// (default 1). A bounded run reports skipped candidates explicitly.
        #[arg(long, default_value_t = gearswap::DEFAULT_REPAIR_BEAM)]
        repair_beam: usize,
        /// Named execution profile for scoring (default practical).
        #[arg(long)]
        execution_profile: Option<String>,
        /// Write the JSON report to this path.
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Re-score an existing build result (spec or search output) under
    /// another stat roll mode without re-running the search.
    Rerank {
        /// Path to a JSON build spec.
        spec: PathBuf,
        /// Stat roll mode: nominal, min, max, conservative-<percent>, or
        /// imported.
        #[arg(long)]
        roll_mode: String,
    },
    /// Import a Grim Dawn character save (player.gdc) into a build spec with
    /// the per-item roll seeds attached.
    ImportSave {
        /// Path to the save file (player.gdc).
        save: PathBuf,
        /// Write the produced spec to this path (default: print it).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Main skill for the spec: a skill name fragment or record path,
        /// resolved like the search --skill. Unset: the spec carries no main
        /// skill and `gdmm build` evaluates its dps as 0 (a warning prints).
        #[arg(long)]
        main_skill: Option<String>,
    },
    /// Merge player, shared-transfer, and GDIA owned-item sources into one
    /// versioned physical-inventory envelope.
    InventoryBuild {
        /// Path to a player.gdc save file.
        #[arg(long)]
        player: Option<PathBuf>,
        /// Path to a transfer.gst, transfer.dst, or transfer.cst file; repeatable.
        #[arg(long = "transfer")]
        transfers: Vec<PathBuf>,
        /// Path to a gdmm-item-pool-v2 GDIA export JSON.
        #[arg(long)]
        gdia: Option<PathBuf>,
        /// Output path for the gdmm-inventory-v1 envelope.
        #[arg(long)]
        output: PathBuf,
    },
    /// Print a devotion construction/respec sequence for a build spec's
    /// final devotion layout: an ordered allocation order from zero points
    /// (or from `--from-layout`) in which every prefix is legal under the
    /// shared DevotionRules, with star names, point costs, and running
    /// affinity. Unreachable layouts get a blocking-affinity report.
    Respec {
        /// Path to a JSON build spec whose devotion layout is the target.
        spec: PathBuf,
        /// Path to a JSON build spec whose devotion layout is the starting
        /// point (the user's current layout); a minimum-edit add/remove
        /// respec sequence is emitted instead of a pure construction.
        #[arg(long)]
        from_layout: Option<PathBuf>,
    },
    /// Answer `why is <stat> <value>?` for one folded stat of a build spec:
    /// every source (character base, gear piece + affix, set tier, skill at
    /// its effective level, mastery bar, devotion star) with its exact
    /// contribution, summing to the folded value.
    Why {
        /// Path to a JSON build spec (see --help/README).
        spec: PathBuf,
        /// Stat field name, e.g. `offensiveFireModifier`.
        stat: String,
    },
    /// The ablation report of a build spec — per
    /// gear slot (DPS/survival delta if the piece is removed, constraints
    /// repaired, set bonuses enabled, skill bonuses contributed, best
    /// alternative from the slot's searched candidates), per-skill per-point
    /// marginals with mastery unlock notes, and per-constellation devotion
    /// ablation (granted stats, affinity dependency chain, proc binding).
    /// Every reported delta is verified against a full re-evaluation
    /// (round-trip honesty); any inconsistency fails the run.
    Explain {
        /// Path to a JSON build spec (see --help/README).
        spec: PathBuf,
        /// Evaluate with the rotation scheduler so the proc bindings are
        /// stream-derived (the spec's optional `"rotation"` block and the
        /// flags below override each other exactly like `build`).
        #[arg(long)]
        rotation: bool,
        /// Length of the simulated rotation window in seconds (default 30).
        #[arg(long)]
        rotation_seconds: Option<f64>,
        /// Maximum button presses per minute the rotation may execute.
        #[arg(long)]
        max_actions_per_minute: Option<f32>,
        /// Fraction of the timeline spent moving instead of casting (0..1,
        /// default 0).
        #[arg(long)]
        movement_uptime_loss: Option<f32>,
        /// Named execution profile for the rotation scheduler.
        #[arg(long)]
        execution_profile: Option<String>,
        /// Disable the default-attack filler stream: idle
        /// windows stay empty and granted weapon-pool attacks report
        /// unsupported, reproducing pre-filler evaluations byte-for-byte.
        #[arg(long)]
        no_filler: bool,
    },
    /// Predict per-hit damage and DPS for a skill at each level (no gear).
    Tooltip {
        /// First mastery id (1-10) or name.
        class1: String,
        /// Second mastery id (1-10) or name.
        class2: String,
        /// Skill: name fragment or record path.
        skill: String,
        /// Weapon: name fragment or record path (empty = unarmed).
        #[arg(long)]
        weapon: Option<String>,
        /// Attacks-per-second assumption for the unarmed case (VALIDATED 1.5).
        #[arg(long, default_value = "1.5")]
        aps: f32,
        /// Target defensive ability for outgoing crit/hit rolls (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_da: f32,
        /// Target armor value for physical mitigation (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_armor: f32,
        /// Target absorption percent (0-100) for physical mitigation (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_absorption: f32,
    },
    /// Resolve record paths by tag/name fragment across item/skill/affix
    /// name fields (used to map GrimTools build links to local records).
    Resolve {
        /// Fragment to match against itemNameTag / skillName / affixNameTag.
        query: String,
        /// Only match this record type (e.g. WeaponMelee_Sword1h).
        #[arg(long)]
        type_name: Option<String>,
        /// Print the full field dump of exactly-matching records.
        #[arg(long)]
        show: bool,
        /// Max matches per field kind.
        #[arg(long, default_value = "20")]
        limit: usize,
    },
    /// Map GrimTools name tags (or exact record paths) to local records.
    /// Reads a JSON object {"tags": ["tagGDX2WeaponMelee2hD201", ...]} and
    /// writes {"tag": [{"path", "class", "fields"}]} candidates per tag,
    /// matching itemNameTag / affixNameTag / lootRandomizerName / skillName /
    /// skillDisplayName / description fields exactly (description carries the
    /// name tag of components, enchants and relics). An optional "queries"
    /// array of {"fields": {name: [values]}} runs a stat-field search (all
    /// listed fields must equal one of their values), for items whose name
    /// tag is not indexed by GrimTools.
    MapTags {
        /// JSON file with the tag list (see the command docs above).
        tags: PathBuf,
        /// Write the candidate map to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run the minmax search for a class combination and main skill.
    Search {
        /// First mastery id (1-10) or name.
        class1: String,
        /// Second mastery id (1-10) or name.
        class2: String,
        /// Main skill: name fragment or record path.
        #[arg(long)]
        skill: Option<String>,
        /// Damage objective optimized after build constraints are satisfied.
        /// "balanced" selects the archive's knee point: the weighted
        /// selection over the normalized archive dimensions (weights via
        /// --balanced-weight).
        #[arg(long, default_value = "dps")]
        objective: String,
        /// DPS weight of the balanced objective.
        #[arg(long, default_value_t = 1.0)]
        dps_weight: f32,
        /// Survivability weight of the balanced objective (life, DA, armor x
        /// absorption geometric mean).
        #[arg(long, default_value_t = 1.0)]
        survival_weight: f32,
        /// Baseline DPS for the balanced objective (default: the reference
        /// build's DPS).
        #[arg(long, default_value_t = 207_908.0)]
        baseline_dps: f32,
        /// Baseline life for the balanced objective.
        #[arg(long, default_value_t = 12_006.0)]
        baseline_life: f32,
        /// Baseline defensive ability for the balanced objective.
        #[arg(long, default_value_t = 2_446.0)]
        baseline_da: f32,
        /// Baseline armor for the balanced objective.
        #[arg(long, default_value_t = 1_779.0)]
        baseline_armor: f32,
        /// Baseline absorption percent for the balanced objective.
        #[arg(long, default_value_t = 78.0)]
        baseline_absorption: f32,
        /// Wall-clock budget in seconds.
        #[arg(long, default_value = "60")]
        seconds: u64,
        /// Enemy resists in percent, 10 comma-separated values (default all 0).
        #[arg(long)]
        enemy_resists: Option<String>,
        /// Number of builds to report.
        #[arg(long, default_value = "3")]
        top: usize,
        /// Beam-search width for gear and devotions (default 64).
        #[arg(long)]
        beam: Option<usize>,
        /// RNG seed for candidate generation (default 42).
        #[arg(long)]
        seed: Option<u64>,
        /// Write the best build as a JSON spec (for gdmm build).
        #[arg(long)]
        save: Option<PathBuf>,
        /// Target defensive ability for outgoing crit/hit rolls (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_da: f32,
        /// Target armor value for physical mitigation (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_armor: f32,
        /// Target absorption percent (0-100) for physical mitigation (default 0).
        #[arg(long, default_value_t = 0.0)]
        enemy_absorption: f32,
        /// Whether the target can be frozen. Freeze-bound debuffs (Olexra's
        /// Flash Freeze's fire-resist reduction) apply only if set.
        #[arg(long, default_value_t = false)]
        enemy_freeze_eligible: bool,
        /// Difficulty used for player resistance penalties.
        #[arg(long, default_value = "ascendant")]
        difficulty: String,
        /// Minimum effective value for each non-physical primary resistance.
        #[arg(long, default_value_t = 80.0)]
        min_resist: f32,
        /// Required uncapped resistance above each resistance's current cap.
        #[arg(long, default_value_t = 0.0)]
        min_overcap: f32,
        /// Maximum uncapped resistance above each resistance's current cap.
        /// Keeps gear from wasting resistance budget; components and augments
        /// then cover the required overcap instead.
        #[arg(long, default_value_t = 0.0)]
        max_overcap: f32,
        /// Maximum allocated rotation buttons (regular press-to-cast
        /// skills). Unset: enforced softly (the objective discounts
        /// complexity above the soft ceiling).
        #[arg(long)]
        max_rotation_buttons: Option<u16>,
        /// Maximum allocated ground-targeted buttons. Unset: soft only.
        #[arg(long)]
        max_ground_targeted: Option<u16>,
        /// Require at least one movement-classed skill (leap/charge/blink).
        #[arg(long, default_value_t = false)]
        require_movement_skill: bool,
        /// Maximum estimated button presses per minute. Unset: soft only.
        #[arg(long)]
        max_apm: Option<f32>,
        /// Minimum life for a feasible build (hard constraint).
        #[arg(long, default_value_t = 0.0)]
        min_life: f32,
        /// Minimum defensive ability for a feasible build (hard constraint).
        #[arg(long, default_value_t = 0.0)]
        min_da: f32,
        /// Minimum armor value for a feasible build (hard constraint).
        #[arg(long, default_value_t = 0.0)]
        min_armor: f32,
        /// Minimum armor absorption percent for a feasible build (hard
        /// constraint).
        #[arg(long, default_value_t = 0.0)]
        min_absorption: f32,
        /// Maximum skill energy use per second beyond passive regeneration.
        /// Gates the sustained energy verdict.
        #[arg(long)]
        max_energy_deficit: Option<f32>,
        /// Length of the burst window the rotation must survive before the
        /// available pool runs dry (used by --max-burst-deficit).
        #[arg(long, default_value_t = 14.0)]
        burst_window: f32,
        /// Maximum shortfall of the burst verdict below --burst-window, in
        /// seconds. When set, the full rotation must not run dry before the
        /// window minus this allowance. Unset disables the burst constraint.
        #[arg(long)]
        max_burst_deficit: Option<f32>,
        /// Maximum seconds to refill the available energy pool from dry to
        /// --recovery-floor at regeneration. Unset disables the constraint.
        #[arg(long)]
        max_recovery_time: Option<f32>,
        /// Fraction of the available pool the recovery verdict refills to.
        #[arg(long, default_value_t = 0.5)]
        recovery_floor: f32,
        /// Stat roll mode under which candidates are evaluated.
        #[arg(long, default_value = "nominal")]
        roll_mode: String,
        /// Ensemble aggregation mode (with --objective ensemble or clear):
        /// weighted (average), geometric (mean), worst (profile), cvar20
        /// (worst 20% mean), or primary (primary profile, robustness via
        /// --floor).
        #[arg(long, default_value = "weighted")]
        aggregation: String,
        /// Primary profile name for the primary aggregation and the
        /// robustness floor (one of boss, high-da-boss, high-armor-physical,
        /// high-resist, freeze-immune, celestial, trash-pack, sr-boss-room).
        #[arg(long)]
        primary: Option<String>,
        /// Robustness floor: with an ensemble/clear objective, a fraction
        /// (alias --no-profile-below) — every non-primary profile must score
        /// at least this fraction of the primary profile's score. With the
        /// robust/survival objective, a "scenario=seconds" pair (repeatable;
        /// same as --min-survival) — the scenario's TTW-with-sustain must
        /// reach the floor.
        #[arg(long, alias = "no-profile-below")]
        floor: Option<String>,
        /// Minimum aggregated clear score (0-1) over the clear profiles,
        /// enforced as a constraint.
        #[arg(long)]
        min_clear: Option<f32>,
        /// Absolute minimum DPS for one profile, "name=value" (repeatable),
        /// enforced as a constraint (e.g. --min-profile-dps boss=4000).
        #[arg(long)]
        min_profile_dps: Vec<String>,
        /// Minimum TTW-with-sustain seconds for one scenario,
        /// "scenario=seconds" (repeatable), enforced as a hard constraint
        /// under the robust/survival objective (e.g.
        /// --min-survival celestial=1.5).
        #[arg(long)]
        min_survival: Vec<String>,
        /// Override one profile's aggregation weight, "name=value"
        /// (repeatable).
        #[arg(long)]
        profile_weight: Vec<String>,
        /// Evaluate candidates with the rotation scheduler (the action
        /// stream replaces the static rate DPS in the objective).
        #[arg(long)]
        rotation: bool,
        /// Length of the simulated rotation window in seconds (default 30).
        #[arg(long)]
        rotation_seconds: Option<f64>,
        /// Maximum button presses per minute the rotation may execute.
        #[arg(long)]
        max_actions_per_minute: Option<f32>,
        /// Fraction of the timeline spent moving instead of casting (0..1,
        /// default 0).
        #[arg(long)]
        movement_uptime_loss: Option<f32>,
        /// Named execution profile for search evaluation.
        #[arg(long)]
        execution_profile: Option<String>,
        /// Disable the default-attack filler stream: idle
        /// windows stay empty and granted weapon-pool attacks report
        /// unsupported, reproducing pre-filler evaluations byte-for-byte.
        #[arg(long)]
        no_filler: bool,
        /// Execution profiles to aggregate, comma-separated.
        #[arg(long)]
        execution_profiles: Option<String>,
        /// Execution aggregation: weighted, geometric, worst, cvar20,
        /// or primary.
        #[arg(long)]
        execution_aggregation: Option<String>,
        /// Primary target name for the execution matrix.
        #[arg(long)]
        execution_primary_target: Option<String>,
        /// Primary execution profile name for the execution matrix.
        #[arg(long)]
        execution_primary: Option<String>,
        /// Minimum ratio for every non-primary execution-matrix cell.
        #[arg(long)]
        execution_floor: Option<f32>,
        /// Top-level search architecture. "coordinate" (default) is the
        /// phase pipeline; "alns" runs the destroy/repair loop with adaptive
        /// operator selection.
        #[arg(long, default_value = "coordinate")]
        search_mode: String,
        /// Write the Pareto archive (the full epsilon-nondominated
        /// front: builds + per-dimension scores over dps, clear, survival,
        /// burst, energy, buttons, apm, farm) to this JSON path.
        #[arg(long)]
        front: Option<PathBuf>,
        /// Report the archive selection of this preset as the headline
        /// build: dps (the dps extremum), balanced (the weighted knee),
        /// celestial-killer (max dps with worst-scenario survival >= 30 s),
        /// campaign-clear (max clear with worst-scenario survival >= 60 s),
        /// or survivalist (max survival).
        #[arg(long)]
        preset: Option<String>,
        /// Override one archive dimension's epsilon, "dim=value"
        /// (repeatable; defaults: dps 500, clear 0.05, survival 3 s,
        /// burst 0.25, energy 0.1, buttons 1, apm 10, farm 0.25).
        #[arg(long)]
        front_step: Vec<String>,
        /// Override one archive dimension's weight in the balanced
        /// selection, "dim=weight" (repeatable; default 1.0 per dimension).
        /// Each dimension's contribution is bounded (effective weight
        /// w / (normalized value + 0.1)), so no single dimension collapses
        /// another's influence below the smoothing floor.
        #[arg(long)]
        balanced_weight: Vec<String>,
        /// Select two to four frontier axes as metric:epsilon pairs,
        /// comma-separated (example: --axes practical_dps:500,survival:3).
        #[arg(long)]
        axes: Option<String>,
        /// Override baseline change-cost weights as "name=value"
        /// (repeatable).
        #[arg(long)]
        change_cost: Vec<String>,
        /// Objective-diverse mode's chain count. The nine
        /// canonical scalarizations run first (pure dps/clear/survival,
        /// floored dps/clear, low-complexity, low-farm, Dirichlet, and
        /// epsilon-constrained); extras are seeded Dirichlet draws.
        #[arg(long, default_value_t = 9)]
        chains: usize,
        /// Worker pool size for the chains (default
        /// min(10, cores - 2)).
        #[arg(long)]
        workers: Option<usize>,
        /// Hard cap on shared-archive entries (the discovered view
        /// evicts the weakest entry beyond the cap).
        #[arg(long, default_value_t = 1024)]
        front_cap: usize,
        /// Cap on the retained evicted history (the offline
        /// compaction's extra pool).
        #[arg(long, default_value_t = 512)]
        front_evicted_cap: usize,
        /// Wall-clock interval between archive checkpoint writes
        /// (never per-candidate).
        #[arg(long, default_value_t = 30)]
        front_checkpoint_secs: u64,
        /// Optional compressed event journal (one line per archive
        /// mutation).
        #[arg(long)]
        front_journal: Option<PathBuf>,
        /// Override one dimension's hypervolume reference,
        /// "dim=value" (repeatable; defaults: 0 for the maximized dims,
        /// buttons 10, apm 300, farm 10). Fixed before the run — never
        /// derived from the observed front.
        #[arg(long)]
        hv_reference: Vec<String>,
        /// The exact hypervolume's unique dimension subset (default
        /// dps,survival,clear; maximum 4 dimensions).
        #[arg(long, default_value = "dps,survival,clear")]
        hv_dims: String,
        /// User-named target dimensions for the target-cell repair,
        /// "dim=value" (repeatable; default picks the least-populated recent
        /// epsilon cell automatically).
        #[arg(long)]
        bias_dims: Vec<String>,
        /// The direction-bias strength (roulette multiplier
        /// 1 + strength x overlap).
        #[arg(long, default_value_t = 4.0)]
        bias_strength: f32,
        /// The target-cell repair cadence (ALNS iterations).
        #[arg(long, default_value_t = 32)]
        repair_interval: u64,
        /// Per-chain coordinate warm-up budget cap in seconds (ALNS
        /// only). When the cap expires mid-init, the chain proceeds to the
        /// destroy/repair loop with the partial build as its starting
        /// incumbent; unset keeps the whole budget available to init.
        #[arg(long)]
        init_budget: Option<f64>,
        /// Pin specific equipment. "fragment[:count]" (repeatable):
        /// a candidate build must equip at least `count` base items whose
        /// names contain the fragment (case-insensitive substring; count
        /// defaults to 1). Locked slots are never mutated by the search.
        #[arg(long)]
        lock_item: Vec<String>,
        /// Warm-start the search from a saved build spec (the JSON
        /// written by `search --save`). ALNS restart 0 seeds from this build
        /// instead of a coordinate warm-up; the build still passes
        /// spend/legalize and the full constraint report on entry. A spec
        /// that fails to parse is a hard error.
        #[arg(long)]
        init_build: Option<PathBuf>,
        /// Restrict candidates to exact owned-item rows from a GDIA or
        /// inventory JSON export. Every resolved mutable layer is constrained
        /// by those rows; unresolved rows are a hard error.
        #[arg(long)]
        item_pool: Option<PathBuf>,
    },
    /// Print a shell completion script for the given shell to stdout, for
    /// sourcing into the shell (see docs/user-guide.md "Shell completions").
    Completions {
        /// Shell to generate the completion script for.
        shell: ShellKind,
    },
    /// Print a section of the player guide (docs/user-guide.md). With no
    /// topic, print the topic list.
    Guide {
        /// Guide topic: optimize, stash, search, names, or results.
        topic: Option<String>,
    },
    /// Optimize selected domains of an existing build spec. Scope 1 searches
    /// components and augments; scope 2 adds attributes; scope 3 adds only
    /// Ring1/Ring2/Medal gear; scope 4 adds devotions with all gear fixed.
    /// Skills, mastery, rotation, and the relic completion bonus stay fixed;
    /// feasibility gates every candidate, so the build stays legal.
    Optimize {
        /// Path to a JSON build spec (e.g. `import-save --output`).
        spec: PathBuf,
        /// Wall-clock budget in seconds (default 60).
        #[arg(long, default_value = "60")]
        seconds: u64,
        /// Write the complete accepted candidate to this path: in-scope
        /// changes are applied, out-of-scope domains stay fixed, and imported
        /// roll seeds are normalized when a gear record changes.
        #[arg(long)]
        save: Option<PathBuf>,
        /// Stat roll mode: nominal, min, max, conservative-<percent>, or
        /// imported. Default: imported when the spec carries roll seeds (the
        /// user's real rolls), else nominal.
        #[arg(long)]
        roll_mode: Option<String>,
        /// Difficulty used for player resistance penalties.
        #[arg(long, default_value = "ultimate")]
        difficulty: String,
        /// Target defensive ability for outgoing crit/hit rolls (default 3000).
        #[arg(long, default_value_t = 3000.0)]
        enemy_da: f32,
        /// Target armor value for physical mitigation (default 4000).
        #[arg(long, default_value_t = 4000.0)]
        enemy_armor: f32,
        /// Target absorption percent (0-100) for physical mitigation (default 100).
        #[arg(long, default_value_t = 100.0)]
        enemy_absorption: f32,
        /// Enemy resists in percent, 10 comma-separated values (default all 60).
        #[arg(long)]
        enemy_resists: Option<String>,
        /// Minimum effective value for each non-physical primary resistance.
        #[arg(long, default_value_t = 80.0)]
        min_resist: f32,
        /// Optimize by DPS (default) or the six-scenario survival objective.
        #[arg(long, default_value = "dps")]
        objective: String,
        /// Mutable scope: 1 addons; 2 adds attributes; 3 adds only
        /// Ring1/Ring2/Medal gear; 4 adds devotions with all gear fixed.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=4))]
        scope: u8,
        /// Require at least one existing component or augment to be replaced.
        #[arg(long)]
        replacements_only: bool,
        /// Write the accepted-move optimization trace as JSON.
        #[arg(long)]
        trace: Option<PathBuf>,
    },
    /// Discover new builds from the bounded production portfolio:
    /// materialize canonical feasible starts, run independent uniform-LNS
    /// branches, and pool their ordinary archive entries.
    Discover {
        /// Filter by engine playstyle: attacker, caster, channel, or pet.
        #[arg(long)]
        style: Option<discover::StyleFilter>,
        /// Exclude pet-playstyle skeletons.
        #[arg(long)]
        no_pets: bool,
        /// Restrict to one mastery pair: two comma-separated class ids,
        /// e.g. 1,7.
        #[arg(long, value_delimiter = ',')]
        class_pair: Vec<u8>,
        /// Evaluator-request budget per local branch.
        #[arg(long, default_value = "2000")]
        evals: u64,
        /// Allocator diagnostic ceiling per local branch.
        #[arg(long, default_value = "20000")]
        allocator_diagnostic: u64,
        /// Wall-clock safety budget per local branch.
        #[arg(long, default_value = "60")]
        seconds: u64,
        /// Restrict the number of canonical portfolio skeletons.
        #[arg(long)]
        portfolio_limit: Option<usize>,
        /// Output directory for portfolio checkpoints and reports.
        #[arg(long, default_value = "target/gdmm/discovery")]
        out: PathBuf,
    },
    /// Render a front file (`search --front` or `improve --front`) as a table or
    /// CSV over a dimension subset. Reads the file only — no game data
    /// needed.
    Front {
        /// Path to the front file written by `search --front` or `improve --front`.
        path: PathBuf,
        /// Comma-separated dimension subset to render (default: all of
        /// dps, clear, survival, burst, energy, buttons, apm, farm).
        #[arg(long)]
        dimensions: Option<String>,
        /// Output format: table (default) or csv.
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Maintenance, benchmark, and corpus commands (not part of the
    /// user-facing build/search workflow).
    Dev {
        #[command(subcommand)]
        command: DevCommand,
    },
}

/// The `gdmm dev` group: data maintenance, corpora, benchmarks, and the
/// differential-mutation harness.
#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum DevCommand {
    /// Parse game databases and print a census of the data.
    Census,
    /// Build the typed model (class trees, items, devotions) and report.
    Index,
    /// Data provenance + schema-coverage report: skill-template support,
    /// stat-field support, and failed-normalization records.
    Coverage,
    /// Evaluate a demo build end-to-end (validation harness).
    Check,
    /// Reproduce a user-described character for validation against the
    /// in-game sheet.
    Validate {
        /// Optional build spec to evaluate (imported saves, reranked
        /// results). Without it, the bare acceptance character is reproduced.
        #[arg(long)]
        spec: Option<PathBuf>,
        /// Stat roll mode under which the spec is evaluated.
        #[arg(long)]
        roll_mode: Option<String>,
    },
    /// The archetype evaluator matrix: evaluate every fixture build,
    /// print the locked regression table, and verify each row against its
    /// reference capture. A later evaluator change that moves a row fails
    /// the regression test.
    Archetypes {
        /// Fixture directory (default: <repo>/fixtures/archetypes).
        #[arg(long)]
        fixtures: Option<PathBuf>,
    },
    /// Regenerate every locked live-data fixture against the installed game
    /// build: the archetype regression rows, the census counts, and the
    /// capture-manifest fingerprint/version pins. Writes the old-pinned vs
    /// new-value diff to fixtures/repin-diff.md, then applies the changes
    /// with `--yes` (or an interactive confirm). Rows marked unresolved in
    /// the fixtures abort the run loudly. The diff records every change.
    Repin {
        /// Apply the re-pin after writing the diff (non-interactive).
        #[arg(long)]
        yes: bool,
        /// Only write fixtures/repin-diff.md; change nothing.
        #[arg(long)]
        plan: bool,
        /// Re-pin even when the installed build is already pinned (repairs
        /// fixtures that drifted from the registry).
        #[arg(long)]
        force: bool,
    },
    /// The restricted-optimization acceptance campaign: run the real
    /// archetype builds through improve in every restriction mode and write
    /// per-cell reports plus a markdown summary. Cells checkpoint, so an
    /// interrupted run resumes where it stopped.
    Campaign {
        /// Per-cell search budget in seconds.
        #[arg(long, default_value = "60")]
        seconds: u64,
        /// Output directory for checkpoints and the markdown summary.
        #[arg(long, default_value = "target/gdmm/campaign")]
        out: PathBuf,
        /// Comma-separated build filter (default: all). Names: grenado,
        /// wps-dar, channeler-aar, pet, dot, retaliation-rata, shapeshift.
        #[arg(long, value_delimiter = ',')]
        builds: Vec<String>,
        /// Comma-separated mode filter (default: all). Names: skills,
        /// devotions, skills-devotions, components-augments, gear-1, gear-2,
        /// unrestricted.
        #[arg(long, value_delimiter = ',')]
        modes: Vec<String>,
        /// Also run the Grenado Ulzuin rank 0/1/14/15 comparison.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        ulzuin: bool,
    },
    /// The staged discovery funnel: sweep generated build skeletons
    /// under evaluation-count budgets, prune, and rerun survivors at
    /// deeper budgets into a global front.
    Funnel {
        /// Skeleton file (gdmm-skeletons-v1), from `gdmm dev skeletons --out`.
        #[arg(long)]
        skeletons: PathBuf,
        /// Stage 1 budget per skeleton, in evaluations.
        #[arg(long, default_value = "50000")]
        sweep_evals: u64,
        /// Stage 3 budget per survivor, in evaluations.
        #[arg(long, default_value = "250000")]
        survivor_evals: u64,
        /// Stage 4 budget per finalist, in evaluations.
        #[arg(long, default_value = "1000000")]
        final_evals: u64,
        /// Survivors promoted out of stage 1.
        #[arg(long, default_value = "12")]
        top_survivors: usize,
        /// Finalists promoted out of stage 3.
        #[arg(long, default_value = "6")]
        top_finalists: usize,
        /// Optional wall-clock cap per cell, on top of the eval budget.
        #[arg(long)]
        seconds: Option<u64>,
        /// Output directory (cells, specs, fronts, funnel.md).
        #[arg(long, default_value = "target/gdmm/funnel")]
        out: PathBuf,
        /// Comma-separated skeleton filter by index (default: all).
        #[arg(long, value_delimiter = ',')]
        limit: Vec<usize>,
        /// Lift the confidence gate: unsupported-confidence cells rank
        /// by DPS instead of last. Labels stay visible either way.
        #[arg(long)]
        allow_approximate: bool,
        /// Collect detailed initializer and search diagnostics per cell.
        #[arg(long)]
        telemetry: bool,
    },
    /// Exhaustively validate every owned two-slot replacement pair. This is
    /// a development oracle and does not change bounded gear advice.
    OwnerPairOracle {
        /// Path to the current JSON build spec.
        spec: PathBuf,
        /// Path to an exact owned-inventory envelope.
        #[arg(long)]
        stash: PathBuf,
        /// Directory for deterministic shard and aggregate JSON reports.
        #[arg(long)]
        out: PathBuf,
        /// Run one deterministic slot-pair shard (otherwise run all shards).
        #[arg(long)]
        shard: Option<usize>,
        /// Reuse completed shard files in the output directory.
        #[arg(long)]
        resume: bool,
        /// Production pair beam size used for the reachability comparison.
        #[arg(long, default_value_t = 6)]
        production_pair_top: usize,
        /// Production pair evaluation cap used for the reachability comparison.
        #[arg(long, default_value_t = 20_000)]
        production_max_evals: u64,
    },
    /// Collect the roll corpus: every jittered stat on every equipped
    /// item of the given saves, each pinned by the data fingerprint and
    /// carrying its data-defined roll range, plus the held-out distribution
    /// fit. With no save paths, every save in the auto-discovered CrossOver
    /// bottle is scanned.
    RollCorpus {
        /// Save files (player.gdc) to import (default: the bottle's saves).
        #[arg(value_name = "save")]
        saves: Vec<PathBuf>,
        /// Print the full per-triple listing in addition to the summary.
        #[arg(long)]
        report: bool,
    },
    /// Compare a capture manifest's per-state model terms against the
    /// recorded in-game reference values (docs/capture-protocol.md). For
    /// each state the save is imported, the ledger runs, and the per-term
    /// table renders
    /// with `game-derived` filled ONLY from the manifest's recorded values —
    /// unsupplied fields stay "pending", never inferred. The manifest must
    /// be schema gdmm-capture-set-v1, the fingerprint must match the loaded
    /// data, and every state must carry the state-discipline fields.
    CompareCapture {
        /// Path to the capture manifest (gdmm-capture-set-v1).
        manifest: PathBuf,
        /// Stat roll mode: nominal, min, max, conservative-<percent>, or
        /// imported (seed reconstruction from each state's save seeds).
        #[arg(long, default_value = "nominal")]
        roll_mode: String,
    },
    /// Ingest a manifest's `rolls_observed` into the roll corpus:
    /// every observation is attached to the matching corpus triple (same
    /// canonical slot/stat, range within half a unit of the data range) as
    /// `roll: Some(value)`, and the corpus stats report. Unmatched or
    /// ambiguous observations fail the run — nothing is dropped silently.
    /// With >= 100 observed rolls the four-question analysis (uniformity,
    /// quantization, same-item cross-stat correlation, seed-dependence)
    /// runs and writes the verdict document.
    CaptureRolls {
        /// Path to the capture manifest (gdmm-capture-set-v1).
        manifest: PathBuf,
        /// Verdict document path (written only when >= 100 observed rolls
        /// exist; with fewer the run reports the shortfall instead).
        #[arg(long, default_value = "docs/roll-analysis-verdict.md")]
        verdict: PathBuf,
    },
    /// Regenerate the mechanics/confidence matrix
    /// (docs/mechanics-matrix.md): one row per mechanic, with the source of
    /// truth per column (data rule, unit test, or in-game capture). Data-rule
    /// cells come from the coverage audit, unit-test cells from the
    /// repo's test names, and capture cells stay "pending capture" until the
    /// required captures exist.
    MechanicsMatrix {
        /// Output path (default: docs/mechanics-matrix.md).
        #[arg(long, default_value = "docs/mechanics-matrix.md")]
        output: PathBuf,
    },
    /// Walk Grim Dawn save files block by block and print the version/block
    /// dump: per save the header version, expansion bitset, archive
    /// version, and per block its kind, version, declared size, content
    /// offsets, and the decryption-state checksum verdict. With no save
    /// paths, every save in the auto-discovered CrossOver bottle is dumped.
    DumpSave {
        /// Save files (player.gdc) to dump (default: the bottle's saves).
        #[arg(value_name = "save")]
        saves: Vec<PathBuf>,
    },
    /// Corpus preservation: copy the ORIGINAL current-format
    /// (v11-layout) player.gdc files into <out>/v11-corpus/<character>/
    /// and write one decoded summary JSON per save (per-slot items, seeds,
    /// affixes, reroll counters, block versions — written from the parsed
    /// character and the block dump, independent of any serializer) plus a
    /// README. With no save paths, every save in the auto-discovered
    /// CrossOver bottle is collected.
    V11Corpus {
        /// Output directory; the corpus lands in <out>/v11-corpus/.
        out: PathBuf,
        /// Save files (player.gdc) to collect (default: the bottle's
        /// saves).
        #[arg(value_name = "save")]
        saves: Vec<PathBuf>,
    },
    /// Print the damage ledger of a build's main skill: every damage term
    /// with its source chain (record path + field + level/stack count), in
    /// the official order (base -> modifiers -> conversion -> % bonuses).
    /// Every line is attributable; the ledger must reconcile with the
    /// evaluator exactly (no residual terms).
    Ledger {
        /// Path to a JSON build spec (see --help/README).
        spec: PathBuf,
        /// Second spec for a controlled diff: one input changed, every
        /// ledger line's delta printed and checked for attribution.
        #[arg(long)]
        diff: Option<PathBuf>,
        /// Stat roll mode: nominal, min, max, conservative-<percent>, or
        /// imported (seed reconstruction for specs carrying roll seeds).
        #[arg(long, default_value = "nominal")]
        roll_mode: String,
        /// Run the 12 Grenado tooltip-audit experiments (naked rank sweep,
        /// % damage, conversions, item skill modifiers, % total damage, crit
        /// damage, Spirit/Cunning, cooldown/cast speed, direct vs DoT,
        /// weapon damage, life leech, multiple item modifiers).
        #[arg(long)]
        experiments: bool,
    },
    /// The differential mutation harness. Parses the build spec, runs
    /// the eight mutation classes (replace one item, remove one component,
    /// change one augment, move one skill point, remove one devotion, change
    /// one proc binding, toggle one buff, change one target profile), and
    /// writes a mutation-report JSON: per mutation the predicted delta
    /// (DPS, survival scalar), the predicted direction, the prediction
    /// category (Strict / Conditional / Numerical / Unknown) with its
    /// declared preconditions, and the source attribution (per-source folds
    /// plus the damage-ledger diff). Every Strict claim is verified against
    /// the model's own delta; a contradiction is a hard failure in the
    /// report.
    Mutate {
        /// Path to a JSON build spec (see --help/README).
        spec: PathBuf,
        /// Number of mutations to generate (each applied to the base spec
        /// independently).
        #[arg(long, default_value_t = 50)]
        mutations: usize,
        /// Path of the mutation-report JSON.
        #[arg(long)]
        out: PathBuf,
        /// Deterministic generation seed.
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// The search benchmark harness. Runs the current search pipeline on
    /// the instance library (restricted synthetic instances with exhaustive
    /// optima, reduced-scale archetype instances, and the full-scale
    /// real-data instance) and reports eight metrics: best
    /// objective at 1/10/60 s, optimality gap where known,
    /// feasible-solution time, feasibility rate, seed variance,
    /// unique nondominated solutions, evaluations per second, and cache hit
    /// rate.
    Bench {
        /// Instance name (restricted-*, archetype-*, full-scale-grenado) or
        /// "all".
        instance: Option<String>,
        /// Benchmark every known-optimum library instance.
        #[arg(long)]
        all: bool,
        /// Longest point of the time-quality curve; the curve runs at
        /// 1 s, 10 s, and this value.
        #[arg(long, default_value_t = 60)]
        seconds: u64,
        /// Seeds per curve point (variance stats are emitted when > 1).
        #[arg(long, default_value_t = 3)]
        seed_count: usize,
        /// Re-run the exhaustive solver instead of reading the stored
        /// optima table (with --write-table, persist the results).
        #[arg(long)]
        exhaustive: bool,
        /// Persist freshly solved optima to the fixture table.
        #[arg(long)]
        write_table: bool,
        /// Worker threads for the exhaustive solver (default: available
        /// parallelism).
        #[arg(long)]
        threads: Option<usize>,
        /// Optima table path (default: <repo>/fixtures/bench/optima.json).
        #[arg(long)]
        table: Option<PathBuf>,
        /// Run the search in rotation mode (the action stream replaces
        /// the static rate DPS) to verify the rotation evaluation against
        /// the instance floors.
        #[arg(long)]
        rotation: bool,
        /// Search architecture under benchmark ("coordinate" or
        /// "alns"; default coordinate).
        #[arg(long, default_value = "coordinate")]
        search_mode: String,
        /// Print the per-repair-class failure table (the ALNS
        /// measurement deliverable: per-class uses/improved rates plus the
        /// requirements-trap counters) after the benchmark report.
        #[arg(long)]
        report_failures: bool,
        /// Collect detailed initializer and search diagnostics per run.
        #[arg(long)]
        telemetry: bool,
    },
    /// Run the convergence study on one declared instance
    /// (`data/instances/<name>.json`, definition hash verified fail-closed).
    /// Warm-start chains follow the locked cumulative budget schedule
    /// (1, 5, 15, 60, 300, 900 s); every step checkpoints atomically with
    /// its lineage fingerprint and resumes only when every semantically
    /// relevant field matches (--resume).
    Study {
        /// Instance name (data/instances/<name>.json).
        instance: Option<String>,
        /// Cumulative warm-start budgets: a nonempty prefix of
        /// 1,5,15,60,300,900 (incremental stages of 1, 4, 10, 45, 240,
        /// 600 s).
        #[arg(long, default_value = "1,5,15,60,300,900")]
        budgets: String,
        /// Warm-start seeds to run (0..n).
        #[arg(long, default_value_t = 20)]
        seeds: usize,
        /// Study output root (default: results/).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Global worker budget (1-10; default 8; up to 2 seeds run at a
        /// time with the budget split between them).
        #[arg(long)]
        workers: Option<usize>,
        /// Cold-start control seeds (single-step lineages): seeds 0..n at
        /// 60 s and seeds n..2n at 900 s. A cold lineage is exactly one
        /// checkpoint, so one seed cannot carry both controls.
        #[arg(long, default_value_t = 0)]
        cold_seeds: usize,
        /// Collect the oracle-usefulness telemetry block and print it
        /// per seed and aggregated (carried in every run report).
        #[arg(long)]
        report_oracle: bool,
        /// Continue an existing study: every lineage fingerprint is
        /// validated before any checkpoint is resumed; invalidated lineages
        /// move to superseded-<ts>/ directories.
        #[arg(long)]
        resume: bool,
        #[command(subcommand)]
        command: Option<StudyCommand>,
    },
    /// Generate the build skeletons: every unordered mastery
    /// pair crossed with its offensive engine candidates, classified from
    /// the parsed skill templates. Writes format gdmm-skeletons-v1.
    Skeletons {
        /// Output path (default: stdout).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum StudyCommand {
    /// Parse and validate an instance file and print its recomputed
    /// definition hash (pin it in the file's declared definition_hash
    /// field).
    Hash {
        /// Path to the instance JSON file.
        path: PathBuf,
    },
}

/// The shells `gdmm completions` can generate a completion script for.
#[derive(clap::ValueEnum, Clone, Copy)]
enum ShellKind {
    Zsh,
    Bash,
    Fish,
}

impl ShellKind {
    fn complete(self) -> clap_complete::Shell {
        match self {
            Self::Zsh => clap_complete::Shell::Zsh,
            Self::Bash => clap_complete::Shell::Bash,
            Self::Fish => clap_complete::Shell::Fish,
        }
    }
}

/// Build a rotation configuration from the CLI flags plus the spec's
/// optional `"rotation"` block (the block is the base, flags override).
/// Returns `None` when rotation mode is disabled.
fn rotation_config(
    enabled: bool,
    spec: Option<&serde_json::Value>,
    seconds: Option<f64>,
    mapm: Option<f32>,
    movement: Option<f32>,
    execution_profile: Option<&str>,
    no_filler: bool,
) -> Result<Option<gd_rotation::RotationConfig>> {
    if !enabled {
        return Ok(None);
    }
    let mut cfg = gd_rotation::RotationConfig::default();
    let spec_no_filler = spec
        .and_then(|value| value.get("rotation"))
        .and_then(|value| value.get("no_filler"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let spec_profile = spec
        .and_then(|value| value.get("improve"))
        .and_then(|value| value.get("execution_profile"))
        .or_else(|| {
            spec.and_then(|value| value.get("rotation"))
                .and_then(|value| value.get("execution_profile"))
        })
        .and_then(serde_json::Value::as_str);
    if let Some(name) = execution_profile.or(spec_profile) {
        let profile = gd_model::execution::ExecutionProfile::preset(name).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown execution profile {name:?}; choose one of {}",
                gd_model::execution::ExecutionProfile::PRESETS.join(", ")
            )
        })?;
        cfg = gd_rotation::RotationConfig::for_profile(profile);
    }
    // Applied after the possible `for_profile` replacement above, which
    // resets every field to the preset defaults.
    cfg.use_filler = !(spec_no_filler || no_filler);
    if let Some(spec) = spec {
        let Some(block) = spec.get("rotation") else {
            return finish_rotation_config(cfg, seconds, mapm, movement);
        };
        if let Some(list) = block.get("skills").and_then(|v| v.as_array()) {
            let mut priority = Vec::new();
            for v in list {
                let p = v
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("rotation.skills entries must be strings"))?;
                priority.push(p.to_string());
            }
            cfg.priority = priority;
        }
        if let Some(s) = block.get("seconds").and_then(|v| v.as_f64()) {
            cfg.duration_seconds = s;
        }
        if let Some(m) = block.get("max_actions_per_minute").and_then(|v| v.as_f64()) {
            cfg.max_actions_per_minute = Some(m as f32);
        }
        if let Some(u) = block.get("movement_uptime_loss").and_then(|v| v.as_f64()) {
            cfg.movement_uptime_loss = u as f32;
        }
        // Energy accounting mode: "per_cast" (the default)
        // stutters at dry-out; "average_rate" reproduces the legacy
        // integral contract byte-for-byte.
        if let Some(m) = block.get("energy_model").and_then(|v| v.as_str()) {
            cfg.energy_model = match m {
                "per_cast" => gd_rotation::EnergyModel::PerCast,
                "average_rate" => gd_rotation::EnergyModel::AverageRate,
                other => {
                    bail!(
                        "rotation.energy_model {other:?} must be \"per_cast\" or \"average_rate\""
                    )
                }
            };
        }
        // Seed for the stochastic reset rolls. Same
        // seed, same schedule bytes.
        if let Some(seed) = block.get("rng_seed").and_then(|v| v.as_u64()) {
            cfg.rng_seed = seed;
        }
    }
    finish_rotation_config(cfg, seconds, mapm, movement)
}

/// Apply the CLI overrides and validate a parsed rotation configuration.
fn finish_rotation_config(
    mut cfg: gd_rotation::RotationConfig,
    seconds: Option<f64>,
    mapm: Option<f32>,
    movement: Option<f32>,
) -> Result<Option<gd_rotation::RotationConfig>> {
    if let Some(s) = seconds {
        cfg.duration_seconds = s;
    }
    if let Some(m) = mapm {
        cfg.max_actions_per_minute = Some(m);
    }
    if let Some(u) = movement {
        cfg.movement_uptime_loss = u;
    }
    if let Some(problem) = cfg.effective_execution_profile().validate().err() {
        bail!("invalid rotation configuration: {problem}");
    }
    Ok(Some(cfg))
}

/// Render the same build and target under every named execution profile.
/// Each row comes from the shared rotation scheduler.  The caller can print
/// the returned text and JSON, while tests can inspect both without capturing
/// process stdout.
struct ExecutionMatrixRender {
    text: String,
    json: serde_json::Value,
}

fn render_execution_matrix(
    ev: &gd_evaluator::build::Evaluator<'_>,
    build: &gd_model::build_spec::Build,
    main_skill: Option<&str>,
    target: &gd_model::damage::TargetProfile,
    cfg: &gd_model::charsheet::CharConfig,
    base_rotation: &gd_rotation::RotationConfig,
) -> ExecutionMatrixRender {
    let profiles: Vec<(String, gd_model::execution::ExecutionProfile)> =
        gd_model::execution::ExecutionProfile::PRESETS
            .iter()
            .filter_map(|name| {
                gd_model::execution::ExecutionProfile::preset(name)
                    .map(|profile| ((*name).to_string(), profile))
            })
            .collect();
    let values = gd_rotation::evaluate_rotation_execution_matrix(
        ev,
        build,
        main_skill,
        &[*target],
        &profiles
            .iter()
            .map(|(_, profile)| profile.clone())
            .collect::<Vec<_>>(),
        cfg,
        base_rotation,
    );
    let rows: Vec<serde_json::Value> = profiles
        .iter()
        .zip(values.iter())
        .map(|((name, profile), result)| {
            serde_json::json!({
                "execution_profile": name,
                "duration_seconds": profile.duration_seconds,
                "cooldown_utilization": profile.cooldown_utilization,
                "dps": result.dps_total(),
                "energy_cost_per_sec": result.energy_cost_per_sec,
            })
        })
        .collect();
    let mut text = String::from("== execution matrix (target-major, execution-minor) ==\n");
    text.push_str("  target  profile                 duration  utilization       DPS  energy/s\n");
    for row in &rows {
        text.push_str(&format!(
            "  primary {:<22} {:>8.1}s {:>11.0}% {:>10.0} {:>9.2}\n",
            row["execution_profile"].as_str().unwrap_or("?"),
            row["duration_seconds"].as_f64().unwrap_or(0.0),
            row["cooldown_utilization"].as_f64().unwrap_or(0.0) * 100.0,
            row["dps"].as_f64().unwrap_or(0.0),
            row["energy_cost_per_sec"].as_f64().unwrap_or(0.0),
        ));
    }
    let json = serde_json::json!({"target": "primary", "cells": rows});
    ExecutionMatrixRender { text, json }
}

/// Print the rendered execution matrix for the CLI.
fn print_execution_matrix(
    ev: &gd_evaluator::build::Evaluator<'_>,
    build: &gd_model::build_spec::Build,
    main_skill: Option<&str>,
    target: &gd_model::damage::TargetProfile,
    cfg: &gd_model::charsheet::CharConfig,
    base_rotation: &gd_rotation::RotationConfig,
) {
    let rendered = render_execution_matrix(ev, build, main_skill, target, cfg, base_rotation);
    print!("{}", rendered.text);
    println!("execution matrix json: {}", rendered.json);
}

fn default_game_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    p.join("database")
        .join("database.arz")
        .is_file()
        .then_some(p)
}

fn resolve_game_dir(cli: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(d) = cli {
        if d.join("database").join("database.arz").is_file() {
            return Ok(d);
        }
        bail!("game dir {} has no database/database.arz", d.display());
    }
    default_game_dir()
        .ok_or_else(|| anyhow::anyhow!("could not auto-discover Grim Dawn; pass --game-dir"))
}

/// The typed model: the loaded store, the stat vocabulary, and the three
/// model databases (class trees, items, devotions).
struct LoadedModel {
    store: gd_model::store::Store,
    vocab: gd_model::vocab::StatVocab,
    trees: Vec<gd_model::skills::ClassTree>,
    items: gd_model::items::ItemDb,
    devotions: gd_model::devotions::DevotionDb,
}

/// Run one loaded build workflow through the shared session contract.
///
/// The closure is deliberately the only presentation seam: model ownership
/// stays outside the session (avoiding a self-referential owner), while all
/// evaluator construction, imported-roll identity, and context validation
/// happen in one place. Operation-specific owners can still use the
/// session's evaluator view for reports without reimplementing evaluation.
fn with_evaluation_session<T, F>(
    model: LoadedModel,
    build: gd_model::build_spec::Build,
    roll_mode: gd_model::rolls::RollMode,
    context: SessionContext,
    policy: Option<gd_model::build_policy::CompiledBuildPolicy>,
    f: F,
) -> Result<T>
where
    F: for<'r, 'a> FnOnce(&mut EvaluationSession<'r, 'a>) -> Result<T>,
{
    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    } = model;
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    let mut session =
        EvaluationSession::new(&mut runtime, build, context, policy).map_err(anyhow::Error::msg)?;
    f(&mut session)
}

/// Render the shared semantic assumptions used by workflow commands. The
/// evaluator/result layers still own confidence and approximation detail;
/// this block names the target, execution, policy, roll identity, and data
/// provenance that surround those result-specific reports.
fn render_session_assumptions(assumptions: &SessionAssumptions) -> String {
    let execution = assumptions
        .execution
        .as_ref()
        .map(|profile| format!("profile {profile:?}"))
        .or_else(|| {
            assumptions
                .rotation
                .as_ref()
                .map(|rotation| format!("custom rotation {rotation:?}"))
        })
        .unwrap_or_else(|| "static".to_string());
    let policy = assumptions
        .policy_change_budgets
        .as_ref()
        .map(|budgets| {
            format!(
                "compiled identity {:?} (change budgets {budgets:?})",
                assumptions.compiled_policy
            )
        })
        .unwrap_or_else(|| "none".to_string());
    let matrix = if assumptions.execution_profiles.is_empty() {
        "none".to_string()
    } else {
        format!(
            "profiles {:?}, aggregation {:?}, primary target {:?}, primary execution {:?}, floor {:?}",
            assumptions.execution_profiles,
            assumptions.execution_aggregation,
            assumptions.execution_primary_target,
            assumptions.execution_primary,
            assumptions.execution_floor,
        )
    };
    format!(
        "session assumptions:\n  target: resists {:?}, DA {}, armor {}, absorption {}, freeze eligible {}, pack size {}, pack radius {}\n  execution: {execution}\n  execution matrix: {matrix}\n  policy: {policy}\n  roll mode: {} (identity {})\n  provenance: data fingerprint {} evaluator identity {}\n",
        assumptions.target.resists,
        assumptions.target.da,
        assumptions.target.armor,
        assumptions.target.absorption,
        assumptions.target.freeze_eligible,
        assumptions.target.pack_size,
        assumptions.target.pack_radius,
        assumptions.roll_mode.label(),
        assumptions.roll_identity,
        assumptions.data_fingerprint,
        assumptions.evaluator_semantic_identity,
    )
}

/// Serialize the session assumptions together with the actual evaluator
/// confidence. This is the one presentation contract shared by workflow
/// reports; semantic values remain owned by EvaluationSession/evaluator.
pub(crate) fn session_assumptions_json(
    assumptions: &SessionAssumptions,
    confidence: &gd_evaluator::confidence::ConfidenceReport,
) -> serde_json::Value {
    let rotation = assumptions.rotation.as_ref().map(|rotation| {
        serde_json::json!({
            "duration_seconds": rotation.duration_seconds,
            "max_actions_per_minute": rotation.max_actions_per_minute,
            "movement_uptime_loss": rotation.movement_uptime_loss,
            "movement_pause_seconds": rotation.movement_pause_seconds,
            "priority": rotation.priority,
            "execution_profile": rotation.execution_profile,
            "energy_model": format!("{:?}", rotation.energy_model),
            "rng_seed": rotation.rng_seed,
            "use_filler": rotation.use_filler,
        })
    });
    let execution_profiles = assumptions
        .execution_profiles
        .iter()
        .map(|profile| {
            serde_json::json!({
                "name": profile.name,
                "profile": profile.profile,
                "weight": profile.weight,
            })
        })
        .collect::<Vec<_>>();
    let target = serde_json::json!({
        "resists": assumptions.target.resists,
        "da": assumptions.target.da,
        "armor": assumptions.target.armor,
        "absorption": assumptions.target.absorption,
        "freeze_eligible": assumptions.target.freeze_eligible,
        "pack_size": assumptions.target.pack_size,
        "pack_radius": assumptions.target.pack_radius,
    });
    let policy_identity = assumptions
        .compiled_policy
        .as_ref()
        .map(|policy| gd_evaluator::hashes::hash_str(0, &format!("{policy:?}")));
    let components = confidence
        .components()
        .iter()
        .map(|component| {
            serde_json::json!({
                "record": component.record,
                "mechanic": component.mechanic,
                "relevance": component.relevance.label(),
                "confidence": component.confidence.label(),
                "reason": component.reason,
                "cancels_in_relative": component.cancels_in_relative,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "target": target,
        "execution": assumptions.execution,
        "rotation": rotation,
        "execution_profiles": execution_profiles,
        "execution_aggregation": assumptions.execution_aggregation.map(|value| value.name()),
        "execution_primary_target": assumptions.execution_primary_target,
        "execution_primary": assumptions.execution_primary,
        "execution_floor": assumptions.execution_floor,
        "policy": {
            "identity": policy_identity,
            "change_limits": assumptions.policy_change_budgets,
        },
        "roll": {
            "mode": assumptions.roll_mode.label(),
            "identity": assumptions.roll_identity,
        },
        "provenance": {
            "data_fingerprint": assumptions.data_fingerprint,
            "evaluator_semantic_identity": assumptions.evaluator_semantic_identity,
        },
        "confidence": {
            "absolute": confidence.absolute().label(),
            "relative": confidence.relative().label(),
            "components": components,
        },
        "approximation": confidence.policy_flags(),
    })
}

/// Clone the improve configuration for the operation-owned frontier
/// projection pass. SearchConfig intentionally has no blanket Clone because
/// diverse-search sinks carry live ownership; improve never supplies one.
fn projection_search_config(
    cfg: &gd_search::search::SearchConfig,
) -> Result<gd_search::search::SearchConfig> {
    if cfg.diverse.is_some() {
        bail!("frontier projection cannot clone a live diverse-search sink");
    }
    Ok(gd_search::search::SearchConfig {
        classes: cfg.classes,
        main_skill: cfg.main_skill.clone(),
        budget_evals: cfg.budget_evals,
        objective: cfg.objective.clone(),
        baseline: cfg.baseline,
        constraints: cfg.constraints.clone(),
        level: cfg.level,
        enemy_resist: cfg.enemy_resist,
        enemy_da: cfg.enemy_da,
        enemy_armor: cfg.enemy_armor,
        enemy_absorption: cfg.enemy_absorption,
        enemy_freeze_eligible: cfg.enemy_freeze_eligible,
        enemy_pack_size: cfg.enemy_pack_size,
        enemy_pack_radius: cfg.enemy_pack_radius,
        beam_width: cfg.beam_width,
        timeout: cfg.timeout,
        top_n: cfg.top_n,
        seed: cfg.seed,
        roll_mode: cfg.roll_mode,
        skill_budget: cfg.skill_budget,
        attribute_budget: cfg.attribute_budget,
        devotion_budget: cfg.devotion_budget,
        rotation: cfg.rotation.clone(),
        execution_profiles: cfg.execution_profiles.clone(),
        execution_aggregation: cfg.execution_aggregation,
        execution_primary_target: cfg.execution_primary_target.clone(),
        execution_primary: cfg.execution_primary.clone(),
        execution_floor: cfg.execution_floor,
        search_mode: cfg.search_mode,
        kernel_repair: cfg.kernel_repair.clone(),
        archive: cfg.archive.clone(),
        frontier_schema: cfg.frontier_schema,
        frontier_cost_weights: cfg.frontier_cost_weights.clone(),
        frontier_baseline: cfg.frontier_baseline.clone(),
        diverse: None,
        initial_build: cfg.initial_build.clone(),
        initial_candidate: cfg.initial_candidate.clone(),
        preserve_initial_build: cfg.preserve_initial_build,
        init_budget_seconds: cfg.init_budget_seconds,
        locked_items: cfg.locked_items.clone(),
        item_pool: cfg.item_pool.clone(),
        policy: cfg.policy.clone(),
        improve_subsystems: cfg.improve_subsystems.clone(),
        optimize_replacements_only: cfg.optimize_replacements_only,
        search_source: cfg.search_source.clone(),
    })
}

/// Render shared assumptions together with the actual confidence report for
/// one completed result. Confidence and approximation remain evaluator-owned
/// facts; this helper only makes them available at the common CLI boundary.
fn render_session_result_assumptions(
    assumptions: &SessionAssumptions,
    evaluator: &gd_evaluator::build::Evaluator<'_>,
    build: &gd_model::build_spec::Build,
    main_skill: Option<&str>,
    result: &gd_evaluator::build::BuildResult,
) -> String {
    let confidence = gd_evaluator::confidence::ConfidenceReport::new(
        gd_evaluator::confidence::build_confidence_components(evaluator, build, main_skill, result),
    );
    let mut out = render_session_assumptions(assumptions);
    out.push_str("confidence and approximation:\n");
    out.push_str(&confidence.render());
    out
}

/// Load the store (hashed for the provenance block) and build the typed
/// model, using the environment-configured on-disk store cache.
///
/// Fields on model-visited records with no disposition (not consumed, not
/// deliberately ignored, not explicitly unsupported) are a warning per record
/// path + field name in release mode and a hard failure in development
/// builds. Explicitly-unsupported fields are reported as debt in development
/// builds without failing them.
pub(crate) fn load_model(game_dir: &Path) -> Result<LoadedModel> {
    load_model_with_cache(game_dir, &gd_model::store_cache::CacheConfig::from_env())
}

/// [`load_model`] with an explicit cache configuration (tests pin a
/// temporary cache directory).
pub(crate) fn load_model_with_cache(
    game_dir: &Path,
    cache: &gd_model::store_cache::CacheConfig,
) -> Result<LoadedModel> {
    let t = std::time::Instant::now();
    let store = gd_model::store::load_store_cfg(game_dir, true, cache)?;
    print!("{}", store.provenance.render());
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    println!(
        "model built in {:.1}s (vocab {})",
        t.elapsed().as_secs_f64(),
        vocab.len()
    );
    #[cfg(debug_assertions)]
    gd_model::audit::reject_unknown(&store).map_err(anyhow::Error::msg)?;
    // The release-mode field audit is a dev-audit report (the same data the
    // `coverage` command prints), not a product-load step; opt in with
    // GDMM_AUDIT_FIELDS.
    #[cfg(not(debug_assertions))]
    if std::env::var("GDMM_AUDIT_FIELDS").is_ok() {
        warn_unknown_fields(&store);
    }
    Ok(LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    })
}

/// Release-mode warnings for fields with no disposition: one line per unique
/// field with its record count and example paths, covering both the
/// explicitly-unsupported debt fields and the unclassified fields. The full
/// per-record enumeration is available from the `coverage` command.
#[cfg(not(debug_assertions))]
fn warn_unknown_fields(store: &gd_model::store::Store) {
    let audit = gd_model::audit::audit_fields(store);
    let mut warned = 0usize;
    for (field, (support, records, _template)) in &audit.fields {
        if !matches!(
            support,
            gd_data::coverage::FieldSupport::Unsupported
                | gd_data::coverage::FieldSupport::Unclassified
        ) {
            continue;
        }
        warned += 1;
        if warned > 100 {
            continue;
        }
        let pairs = if *support == gd_data::coverage::FieldSupport::Unsupported {
            &audit.debt_records
        } else {
            &audit.unknown_records
        };
        eprintln!(
            "warning: unknown field {field} on {records} records, e.g. [{}]",
            pairs
                .iter()
                .filter(|(_, f)| f == field)
                .take(3)
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if warned > 100 {
        eprintln!(
            "warning: ... and {} more unknown fields (see `gdmm coverage`)",
            warned - 100
        );
    }
}

/// The `gdmm fixtures repin` implementation: regenerate every locked
/// live-data fixture against the installed game build and apply the changes
/// only after writing the diff.
///
/// Flow:
/// 1. The installed build's provenance is loaded and must NOT already be
///    pinned in the build registry (a pinned build is a no-op).
/// 2. Every locked value is regenerated: the archetype regression rows
///    (re-evaluated against the installed data), the ARZ census counts, and
///    the capture manifests' fingerprint/version pins.
/// 3. Rows marked `"status": "unresolved-on-<build>"` in the fixtures are a
///    known model gap, not a value: the run REFUSES them loudly and touches
///    nothing.
/// 4. The old-pinned vs new-value diff is written to
///    `fixtures/repin-diff.md` before any fixture changes are applied.
///    `--plan` stops here; `--yes` (or an interactive confirm) applies the
///    changes to the fixtures, the manifests, and the registry.
fn fixtures_repin(game_dir: &Path, yes: bool, plan: bool, force: bool) -> Result<()> {
    use std::io::{IsTerminal, Write};

    use gd_data::registry::{ArzCounts, BuildEntry, Registry};

    let fixtures_root = archetypes::fixtures_dir()?.parent().unwrap().to_path_buf();
    let archetype_dir = fixtures_root.join("archetypes");
    let registry_path = fixtures_root.join(gd_data::registry::REGISTRY_FILE);
    let diff_path = fixtures_root.join(gd_data::registry::REPIN_DIFF_FILE);

    // 1. Installed build + registry state.
    let store = gd_model::store::load_store(game_dir)?;
    let provenance = &store.provenance;
    let installed_build = provenance.game_version.clone();
    let fingerprint = provenance.fingerprint();
    let mut registry = match Registry::load(&registry_path) {
        Ok(r) => r,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
        {
            eprintln!(
                "no build registry at {}; starting an empty one",
                registry_path.display()
            );
            Registry {
                schema: gd_data::registry::REGISTRY_SCHEMA.to_string(),
                builds: Default::default(),
            }
        }
        Err(e) => return Err(e),
    };
    if let Some(entry) = registry.entry(&installed_build)
        && entry.data_fingerprint == fingerprint
        && !force
    {
        bail!(
            "installed build {installed_build} is already pinned in {} (fingerprint \
             {fingerprint}); nothing to re-pin (use --force to repair drifted fixtures)",
            registry_path.display()
        );
    }
    let old_pins: Vec<String> = registry.builds.keys().cloned().collect();
    let mut diff: Vec<String> = vec![
        "# gdmm fixtures repin diff (commit this file with the re-pin)".to_string(),
        String::new(),
        format!("installed build: {installed_build}"),
        format!("data fingerprint: {fingerprint}"),
        format!(
            "pinned builds before: {}",
            if old_pins.is_empty() {
                "(none)".to_string()
            } else {
                old_pins.join(", ")
            }
        ),
        String::new(),
    ];
    let mut archetype_diff_lines = 0usize;

    // 2a. Census: parse the four ARZ databases directly.
    let mut census: std::collections::BTreeMap<String, ArzCounts> = Default::default();
    for rel in [
        "database/database.arz",
        "gdx1/database/GDX1.arz",
        "gdx2/database/GDX2.arz",
        "gdx3/database/GDX3.arz",
    ] {
        let raw = std::fs::read(game_dir.join(rel))
            .with_context(|| format!("reading {}", game_dir.join(rel).display()))?;
        let db = gd_data::arz::parse_arz(&raw).map_err(anyhow::Error::msg)?;
        let counts = ArzCounts {
            records: db.records.len(),
            strings: db.stats.string_count,
        };
        census.insert(rel.to_string(), counts.clone());
        let old = registry
            .entry(&installed_build)
            .and_then(|e| e.census.get(rel))
            .or_else(|| {
                registry
                    .builds
                    .values()
                    .rfind(|e| e.census.contains_key(rel))
                    .and_then(|e| e.census.get(rel))
            });
        match old {
            Some(old) if old != &counts => {
                diff.push(format!(
                    "- census {rel}: records {} strings {}",
                    old.records, old.strings
                ));
                diff.push(format!(
                    "+ census {rel}: records {} strings {}",
                    counts.records, counts.strings
                ));
            }
            Some(_) => {}
            None => diff.push(format!(
                "+ census {rel} (new): records {} strings {}",
                counts.records, counts.strings
            )),
        }
    }

    // 2b. Capture manifests: fingerprint/version pins.
    let mut manifests: Vec<PathBuf> = Vec::new();
    let captures_dir = fixtures_root.join("captures");
    if captures_dir.is_dir() {
        for entry in std::fs::read_dir(&captures_dir)? {
            let entry = entry?;
            if !entry.path().is_dir() {
                continue;
            }
            for file in std::fs::read_dir(entry.path())? {
                let file = file?;
                let name = file.file_name().to_string_lossy().into_owned();
                if name.starts_with("manifest") && name.ends_with(".json") {
                    manifests.push(file.path());
                }
            }
        }
    }
    manifests.sort();
    for path in &manifests {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading manifest {}", path.display()))?;
        let manifest: serde_json::Value = serde_json::from_str(&raw)
            .with_context(|| format!("bad manifest {}", path.display()))?;
        if manifest.get("schema").and_then(|s| s.as_str())
            != Some(gd_model::capture::CAPTURE_SCHEMA)
        {
            bail!(
                "manifest {} is not schema {}",
                path.display(),
                gd_model::capture::CAPTURE_SCHEMA
            );
        }
        let old_fp = manifest
            .get("game_fingerprint")
            .and_then(|v| v.as_str())
            .unwrap_or("<none>")
            .to_string();
        let old_ver = manifest
            .get("game_version")
            .and_then(|v| v.as_str())
            .unwrap_or("<none>")
            .to_string();
        let short = path.file_name().unwrap().to_string_lossy().into_owned();
        if old_fp != fingerprint {
            diff.push(format!("- {short} game_fingerprint: {old_fp}"));
            diff.push(format!("+ {short} game_fingerprint: {fingerprint}"));
        }
        if old_ver != installed_build {
            diff.push(format!("- {short} game_version: {old_ver}"));
            diff.push(format!("+ {short} game_version: {installed_build}"));
        }
    }

    // 2c. Archetype rows: re-evaluate every fixture against the installed
    //     data; refuse unresolved rows before writing anything.
    let mut model = load_model(game_dir)?;
    let mut fixtures_updated: Vec<(PathBuf, serde_json::Value, Option<Vec<String>>, String)> =
        Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&archetype_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for file in &files {
        let fixture = archetypes::load_fixture(file)?;
        let mut new_rows = serde_json::Map::new();
        let rows = archetypes::evaluate_fixture_with_model(&mut model, &fixture)?;
        for row in &rows {
            new_rows.insert(
                row.label.clone(),
                serde_json::json!({
                    "per_hit": fixture_num(row.per_hit, 1),
                    "rate": fixture_num(row.rate, 3),
                    "dot_dps": fixture_num(row.dot_dps, 1),
                    "pet_dps": fixture_num(row.pet_dps, 1),
                    "retal_dps": fixture_num(row.retal_dps, 1),
                    "dps": fixture_num(row.dps, 1),
                }),
            );
        }
        let new_expected = serde_json::Value::Object(new_rows);
        let old_build = fixture
            .pinned_build
            .clone()
            .unwrap_or_else(|| "<pre-registry>".to_string());
        let old_expected = fixture
            .expected_by_build
            .get(&old_build)
            .cloned()
            .unwrap_or_else(|| fixture.expected.clone());
        for (label, new_row) in new_expected.as_object().unwrap() {
            let new_row = new_row.as_object().unwrap();
            let old_row = old_expected.get(label).and_then(|r| r.as_object());
            let name = &fixture.name;
            let Some(old_row) = old_row else {
                archetype_diff_lines += 1;
                diff.push(format!(
                    "+ {old_build} -> {installed_build} {name} [{label}]: new row"
                ));
                continue;
            };
            for (field, new_v) in new_row {
                match old_row.get(field) {
                    Some(old_v) if old_v != new_v => {
                        diff.push(format!("- {old_build} {name} [{label}] {field}: {old_v}"));
                        diff.push(format!(
                            "+ {installed_build} {name} [{label}] {field}: {new_v}"
                        ));
                    }
                    None => {
                        archetype_diff_lines += 1;
                        diff.push(format!(
                            "+ {installed_build} {name} [{label}] {field}: {new_v} (new)"
                        ));
                    }
                    _ => {}
                }
            }
        }
        // Unresolved scan AFTER evaluation (the evaluation must still be
        // seen to fail loudly if it is broken, but the re-pin refuses).
        for (label, row) in &fixture.expected {
            if archetypes::ArchetypeFixture::row_is_unresolved(row) {
                unresolved.push(format!("{} [{}]", fixture.name, label));
            }
        }
        let label_order: Vec<String> = fixture
            .evaluations
            .iter()
            .map(|e| e.label.clone())
            .collect();
        fixtures_updated.push((
            file.clone(),
            new_expected,
            Some(label_order),
            installed_build.clone(),
        ));
    }
    if !unresolved.is_empty() {
        bail!(
            "refusing to re-pin: the following rows are marked unresolved (a model gap, not a \
             value) and cannot be silently re-pinned:\n  {}\nResolve them (or leave them \
             marked) before re-pinning.",
            unresolved.join("\n  ")
        );
    }

    if archetype_diff_lines == 0 {
        diff.push(String::new());
        diff.push(
            "archetype rows: re-evaluated against the installed build, no value changes"
                .to_string(),
        );
    }

    // 3. Write the diff file before applying the re-pin.
    let diff_text = diff.join("\n");
    std::fs::write(&diff_path, format!("{diff_text}\n"))
        .with_context(|| format!("writing {}", diff_path.display()))?;
    println!("diff written to {}", diff_path.display());
    println!("{diff_text}");

    if plan {
        println!(
            "plan mode: no files changed. Review {}, then run `gdmm fixtures repin --yes`.",
            diff_path.display()
        );
        return Ok(());
    }

    // 4. Confirmation: explicit --yes, or an interactive prompt.
    if !yes {
        if std::io::stdin().is_terminal() {
            print!(
                "review {} and apply the re-pin? [y/N] ",
                diff_path.display()
            );
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            if !line.trim().eq_ignore_ascii_case("y") {
                bail!("re-pin declined; nothing was changed");
            }
        } else {
            bail!(
                "refusing to apply without confirmation; review {} then run `gdmm fixtures \
                 repin --yes`",
                diff_path.display()
            );
        }
    }

    // 5. Apply.
    let new_entry = BuildEntry {
        game_version: installed_build.clone(),
        data_fingerprint: fingerprint.clone(),
        records_total: provenance.total_records,
        census: census.clone(),
    };
    registry.builds.insert(installed_build.clone(), new_entry);
    for (path, new_expected, label_order, build) in &fixtures_updated {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading fixture {}", path.display()))?;
        let fixture = archetypes::load_fixture(path)?;
        let expected_by_build: std::collections::BTreeMap<String, serde_json::Value> = fixture
            .expected_by_build
            .iter()
            .map(|(b, rows)| {
                (
                    b.clone(),
                    serde_json::Value::Object(serde_json::Map::from_iter(rows.clone())),
                )
            })
            .chain(std::iter::once((
                installed_build.clone(),
                new_expected.clone(),
            )))
            .collect();
        let patched = patch_fixture_json(
            &raw,
            &fixture,
            new_expected,
            &expected_by_build,
            build,
            &fingerprint,
            label_order.as_deref(),
        )?;
        std::fs::write(path, patched)
            .with_context(|| format!("writing fixture {}", path.display()))?;
    }
    for path in &manifests {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading manifest {}", path.display()))?;
        let before: serde_json::Value = serde_json::from_str(&raw)
            .with_context(|| format!("bad manifest {}", path.display()))?;
        if before.get("schema").and_then(|s| s.as_str()) != Some(gd_model::capture::CAPTURE_SCHEMA)
        {
            bail!(
                "manifest {} is not schema {}",
                path.display(),
                gd_model::capture::CAPTURE_SCHEMA
            );
        }
        // Surgical line patch: only the fingerprint/version lines change,
        // leaving the capture content (screenshots, notes, form null vs
        // "Null") byte-identical.
        let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
        let mut replaced_fp = false;
        let mut replaced_ver = false;
        for line in lines.iter_mut() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("\"game_fingerprint\": ")
                && rest.starts_with('"')
            {
                let indent = &line[..line.len() - line.trim_start().len()];
                let comma = if trimmed.ends_with(',') { "," } else { "" };
                *line = format!("{indent}\"game_fingerprint\": \"{fingerprint}\"{comma}");
                replaced_fp = true;
            } else if let Some(rest) = trimmed.strip_prefix("\"game_version\": ")
                && rest.starts_with('"')
            {
                let indent = &line[..line.len() - line.trim_start().len()];
                let comma = if trimmed.ends_with(',') { "," } else { "" };
                *line = format!("{indent}\"game_version\": \"{installed_build}\"{comma}");
                replaced_ver = true;
            }
        }
        if !replaced_fp || !replaced_ver {
            bail!(
                "manifest {}: could not locate the fingerprint/version lines",
                path.display()
            );
        }
        let trailing = if raw.ends_with('\n') { "\n" } else { "" };
        let patched = format!("{}{}", lines.join("\n"), trailing);
        let after: serde_json::Value = serde_json::from_str(&patched)
            .with_context(|| format!("manifest {}: patched JSON does not parse", path.display()))?;
        if after.get("game_fingerprint").and_then(|s| s.as_str()) != Some(fingerprint.as_str())
            || after.get("game_version").and_then(|s| s.as_str()) != Some(installed_build.as_str())
        {
            bail!(
                "manifest {}: patched fingerprint/version are wrong",
                path.display()
            );
        }
        std::fs::write(path, patched)
            .with_context(|| format!("writing manifest {}", path.display()))?;
    }
    registry.save(&registry_path)?;
    println!(
        "re-pinned {installed_build} (fingerprint {fingerprint}): {} fixture(s), {} manifest(s), \
         registry updated. Commit {} with the changes.",
        fixtures_updated.len(),
        manifests.len(),
        diff_path.display()
    );
    Ok(())
}

/// Round a computed fixture value to the fixture-file decimals (1 decimal,
/// rates at 3) with ties-to-even — the same convention as the regression
/// table's `{:10.1}` formatting — so re-pins match the displayed rows.
fn fixture_num(v: f32, decimals: u32) -> f64 {
    let scale = 10f64.powi(decimals as i32);
    ((v as f64 * scale).round_ties_even()) / scale
}

/// The locked-row field order the fixtures use (semantic, matches the
/// regression table columns).
const ROW_FIELDS: [&str; 6] = ["per_hit", "rate", "dot_dps", "pet_dps", "retal_dps", "dps"];

/// Render one locked row `"label": { per_hit, rate, ... }` in the fixtures'
/// 1-space style with the canonical field order.
fn render_row(
    label: &str,
    row: &serde_json::Map<String, serde_json::Value>,
    indent: usize,
    comma: bool,
) -> Vec<String> {
    let pad = " ".repeat(indent);
    let mut out = vec![format!("{pad}\"{label}\": {{")];
    for (i, f) in ROW_FIELDS.iter().enumerate() {
        let v = row.get(*f).expect("locked row field");
        out.push(format!(
            "{pad} \"{f}\": {v}{}",
            if i + 1 == ROW_FIELDS.len() { "" } else { "," }
        ));
    }
    out.push(format!("{pad}}}{}", if comma { "," } else { "" }));
    out
}

/// Render `"key": {... }` (a value whose children are locked rows) in the
/// fixtures' 1-space pretty style, one line per element. `comma` marks
/// whether the key is followed by a sibling (its closing brace then gets a
/// trailing comma). `order` optionally fixes the child key order (the
/// fixture's evaluation order); without it the map's own order is used.
fn render_keyed_object(
    key: &str,
    v: &serde_json::Value,
    indent: usize,
    comma: bool,
    order: Option<&[String]>,
) -> Vec<String> {
    let pad = " ".repeat(indent);
    let map = v.as_object().unwrap();
    let keys: Vec<&String> = match order {
        Some(order) => order.iter().filter(|k| map.contains_key(*k)).collect(),
        None => map.keys().collect(),
    };
    let mut out = vec![format!("{pad}\"{key}\": {{")];
    for (i, k) in keys.iter().enumerate() {
        let Some(child) = map.get(*k) else {
            continue;
        };
        let child_comma = i + 1 < keys.len();
        match child {
            serde_json::Value::Object(row)
                if row.keys().all(|f| ROW_FIELDS.contains(&f.as_str())) =>
            {
                out.extend(render_row(k, row, indent + 1, child_comma));
            }
            serde_json::Value::Object(_) => {
                out.extend(render_keyed_object(k, child, indent + 1, child_comma, None));
            }
            _ => unreachable!("expected blocks contain only row objects"),
        }
    }
    out.push(format!("{pad}}}{}", if comma { "," } else { "" }));
    out
}

/// Surgical JSON patch of an archetype fixture: replace the `expected`
/// block with `new_expected` and the `expected_by_build`/`pinned_build`/
/// `pinned_fingerprint` fields (inserting them when absent), leaving every
/// other byte of the fixture untouched (minimal diffs). The
/// result is re-parsed and verified against the typed fixture before it is
/// written.
fn patch_fixture_json(
    raw: &str,
    fixture: &archetypes::ArchetypeFixture,
    new_expected: &serde_json::Value,
    expected_by_build: &std::collections::BTreeMap<String, serde_json::Value>,
    build: &str,
    fingerprint: &str,
    label_order: Option<&[String]>,
) -> Result<String> {
    let lines: Vec<&str> = raw.lines().collect();

    // Brace-match span of a top-level `"<key>": {` block (string contents
    // are skipped).
    let block_span = |start: usize| -> Result<usize> {
        let mut depth = 0usize;
        let mut end = start;
        let mut in_string = false;
        let mut string_escape = false;
        for (i, line) in lines.iter().enumerate().skip(start) {
            for ch in line.chars() {
                if in_string {
                    if string_escape {
                        string_escape = false;
                    } else if ch == '\\' {
                        string_escape = true;
                    } else if ch == '"' {
                        in_string = false;
                    }
                } else if ch == '"' {
                    in_string = true;
                } else if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            if depth == 0 {
                end = i;
                break;
            }
        }
        Ok(end)
    };

    let expected_idx = lines
        .iter()
        .position(|l| l.starts_with(" \"expected\": {"))
        .ok_or_else(|| anyhow::anyhow!("fixture {}: no expected block", fixture.name))?;
    let expected_end = block_span(expected_idx)?;
    let ebb_idx = lines
        .iter()
        .position(|l| l.starts_with(" \"expected_by_build\": {"));
    let ebb_end = match ebb_idx {
        Some(i) => Some(block_span(i)?),
        None => None,
    };
    let pinned_build_idx = lines
        .iter()
        .position(|l| l.starts_with(" \"pinned_build\":"));
    let pinned_fingerprint_idx = lines
        .iter()
        .position(|l| l.starts_with(" \"pinned_fingerprint\":"));

    // The replacement blocks in the fixture's 1-space style.
    let mut block = Vec::new();
    block.extend(render_keyed_object(
        "expected",
        new_expected,
        1,
        true,
        label_order,
    ));
    let ebb = serde_json::Value::Object(
        expected_by_build
            .iter()
            .map(|(b, rows)| (b.clone(), rows.clone()))
            .collect(),
    );
    block.extend(render_keyed_object(
        "expected_by_build",
        &ebb,
        1,
        true,
        None,
    ));
    block.push(format!(" \"pinned_build\": \"{build}\","));
    block.push(format!(" \"pinned_fingerprint\": \"{fingerprint}\","));

    // Splice: prefix, the fresh expected/ebb/pinned spans, then the suffix
    // with the old ebb span and old pinned lines dropped.
    let mut dropped: Vec<usize> = Vec::new();
    if let (Some(s), Some(e)) = (ebb_idx, ebb_end) {
        dropped.extend(s..=e);
    }
    for idx in [pinned_build_idx, pinned_fingerprint_idx]
        .into_iter()
        .flatten()
    {
        dropped.push(idx);
    }
    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + block.len());
    out.extend_from_slice(&lines[..expected_idx]);
    out.extend(block.iter().map(String::as_str));
    for (i, line) in lines.iter().enumerate().skip(expected_end + 1) {
        if !dropped.contains(&i) {
            out.push(line);
        }
    }
    let trailing = if raw.ends_with('\n') { "\n" } else { "" };
    let patched = format!("{}{}", out.join("\n"), trailing);

    // Verify: the patch must parse and agree with the typed fixture.
    let verified: serde_json::Value = serde_json::from_str(&patched)
        .with_context(|| format!("fixture {}: patched JSON does not parse", fixture.name))?;
    let check: archetypes::ArchetypeFixture = serde_json::from_value(verified)
        .with_context(|| format!("fixture {}: patched JSON lost a field", fixture.name))?;
    let verified_value =
        serde_json::Value::Object(serde_json::Map::from_iter(check.expected.clone()));
    if &verified_value != new_expected {
        bail!(
            "fixture {}: patched expected does not match the evaluated rows",
            fixture.name
        );
    }
    if check.pinned_build.as_deref() != Some(build)
        || check.pinned_fingerprint.as_deref() != Some(fingerprint)
    {
        bail!("fixture {}: patched pinned fields are wrong", fixture.name);
    }
    Ok(patched)
}

/// The skeleton discovery: generate the plausible build skeletons
/// over the loaded class trees and write them as gdmm-skeletons-v1 JSON
/// (default stdout).
fn skeletons(game_dir: &Path, out: Option<&Path>) -> Result<()> {
    let store = gd_model::store::load_store(game_dir)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let file = gd_model::skeleton::SkeletonFile::new(gd_model::skeleton::generate_skeletons(
        &trees, &vocab,
    ));
    let json = serde_json::to_string_pretty(&file)?;
    match out {
        Some(path) => {
            std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))?
        }
        None => println!("{json}"),
    }
    Ok(())
}

/// Data provenance + schema coverage: skill-template support per template,
/// stat-field support per field, and records that failed normalization.
fn coverage(game_dir: &Path) -> Result<()> {
    let model = load_model(game_dir)?;
    let audit = gd_model::audit::audit_fields(&model.store);

    println!("\n== skill template coverage ==");
    let mut templates: Vec<(&String, &usize)> = model
        .store
        .provenance
        .records_by_template
        .iter()
        .filter(|(t, _)| t.starts_with("Skill"))
        .collect();
    templates.sort();
    let mut status_counts = [0usize; 4];
    for (template, count) in &templates {
        let support = gd_model::audit::skill_template_support(template);
        status_counts[support as usize] += 1;
        println!("  {:<40} {:>6}  {}", template, count, support.label());
    }
    let (s, p, pa, u) = (
        status_counts[0],
        status_counts[1],
        status_counts[2],
        status_counts[3],
    );
    println!(
        "  --- {} templates: {s} supported, {p} parsed-eval-unsupported, {pa} partial, {u} unsupported",
        templates.len()
    );

    println!("\n== stat field coverage ==");
    let mut supported = 0usize;
    let mut ignored = 0usize;
    let mut unsupported = 0usize;
    let mut unclassified = 0usize;
    for (field, (support, records, template)) in &audit.fields {
        match support {
            gd_data::coverage::FieldSupport::Supported => supported += 1,
            gd_data::coverage::FieldSupport::Ignored => ignored += 1,
            gd_data::coverage::FieldSupport::Unsupported => unsupported += 1,
            gd_data::coverage::FieldSupport::Unclassified => unclassified += 1,
        }
        println!(
            "  {:<48} {:>11}  {:>6} records, e.g. {}",
            field,
            support.label(),
            records,
            template
        );
    }
    println!(
        "  --- {supported} supported, {ignored} ignored, {unsupported} unsupported, {unclassified} unclassified"
    );

    println!("\n== per-template field summary ==");
    for (template, summary) in &audit.templates {
        println!(
            "  {:<40} {:>6} records  {} supported / {} ignored / {} unsupported / {} unclassified",
            template,
            summary.records,
            summary.supported,
            summary.ignored,
            summary.unsupported,
            summary.unclassified
        );
    }

    println!("\n== failed normalization ==");
    if model.store.provenance.parse_errors.is_empty() {
        println!("  none");
    } else {
        for e in &model.store.provenance.parse_errors {
            println!("  {e}");
        }
    }
    Ok(())
}

fn census(game_dir: &Path) -> Result<()> {
    let arz_files = [
        ("root", game_dir.join("database/database.arz")),
        ("gdx1", game_dir.join("gdx1/database/GDX1.arz")),
        ("gdx2", game_dir.join("gdx2/database/GDX2.arz")),
        ("gdx3", game_dir.join("gdx3/database/GDX3.arz")),
    ];
    let text_arcs = [
        ("root", game_dir.join("resources/Text_EN.arc")),
        ("gdx1", game_dir.join("gdx1/resources/Text_EN.arc")),
        ("gdx2", game_dir.join("gdx2/resources/Text_EN.arc")),
        ("gdx3", game_dir.join("gdx3/resources/Text_EN.arc")),
    ];

    let mut provenance = gd_data::provenance::collect(game_dir, &arz_files, &text_arcs);
    let mut vocab: HashMap<String, u32> = HashMap::new();
    let mut total_records = 0usize;
    let mut total_errors = 0usize;
    let mut total_strings = 0usize;

    println!("== databases ==");
    for (tag, path) in &arz_files {
        if !path.is_file() {
            println!("{tag:6}: MISSING {}", path.display());
            continue;
        }
        let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let t = Instant::now();
        let db = arz::parse_arz(&raw)
            .map_err(|e| anyhow::anyhow!("parsing {}: {}", path.display(), e))?;
        let elapsed = t.elapsed();

        let mut by_type: HashMap<&str, usize> = HashMap::new();
        let mut by_prefix: HashMap<String, usize> = HashMap::new();
        for r in &db.records {
            *by_type.entry(r.type_name.as_str()).or_default() += 1;
            let prefix = r.path.split('/').take(3).collect::<Vec<_>>().join("/");
            *by_prefix.entry(prefix).or_default() += 1;
            for f in &r.fields {
                *vocab.entry(f.name.clone()).or_default() += 1;
            }
        }
        let mut types: Vec<_> = by_type.into_iter().collect();
        types.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), name.to_string()));
        let mut prefixes: Vec<_> = by_prefix.into_iter().collect();
        prefixes.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), name.to_string()));

        println!(
            "{tag:6}: {} records, {} strings, {:.1} MB uncompressed, parsed in {:.1}s{}",
            db.records.len(),
            db.stats.string_count,
            db.stats.decompressed_bytes as f64 / 1e6,
            elapsed.as_secs_f64(),
            if db.stats.errors.is_empty() {
                ""
            } else {
                " WARNINGS"
            },
        );
        for (name, count) in types.iter().take(12) {
            println!("      {name:30} {count}");
        }
        println!("      --- top path prefixes ---");
        for (prefix, count) in prefixes.iter().take(12) {
            println!("      {prefix:45} {count}");
        }
        total_records += db.records.len();
        total_errors += db.stats.errors.len();
        total_strings += db.stats.string_count;
        for e in db.stats.errors.iter().take(5) {
            println!("      warn: {e}");
        }
        for r in &db.records {
            *provenance
                .records_by_template
                .entry(r.type_name.clone())
                .or_default() += 1;
        }
        provenance.parse_errors.extend(db.stats.errors.clone());
    }

    println!("\n== localization ==");
    let mut total_tags = 0usize;
    for (tag, path) in &text_arcs {
        if !path.is_file() {
            println!("{tag:6}: MISSING {}", path.display());
            continue;
        }
        let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let t = Instant::now();
        let archive = arc::parse_arc(&raw)
            .map_err(|e| anyhow::anyhow!("parsing {}: {}", path.display(), e))?;
        let mut txt = 0usize;
        let mut tags = 0usize;
        for e in &archive.entries {
            if e.name.to_ascii_lowercase().ends_with(".txt") {
                txt += 1;
                let content = String::from_utf8_lossy(&e.data);
                tags += tags::parse_tags(&content).len();
            }
        }
        println!(
            "{tag:6}: {} files ({} .txt), {} tag lines, parsed in {:.1}s",
            archive.entries.len(),
            txt,
            tags,
            t.elapsed().as_secs_f64(),
        );
        total_tags += tags;
    }

    println!("\n== summary ==");
    println!("records: {total_records} (strings: {total_strings})");
    println!("distinct stat field names: {}", vocab.len());
    println!("tag lines: {total_tags}");
    if total_errors > 0 {
        println!("parse errors: {total_errors}");
    }
    provenance.total_records = total_records;
    print!("\n{}", provenance.render());
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // The archive render command reads a previously written file and never
    // touches the game data; skip the (potentially failing) discovery for
    // it. Same for the study-hash helper, which only parses an instance
    // file. Every other command resolves the install.
    let game_dir = match &cli.cmd {
        Command::Front { .. } => cli.game_dir.clone().unwrap_or_default(),
        Command::Dev {
            command:
                DevCommand::Study {
                    command: Some(StudyCommand::Hash { .. }),
                    ..
                },
        } => cli.game_dir.clone().unwrap_or_default(),
        Command::Completions { .. } | Command::Guide { .. } => {
            cli.game_dir.clone().unwrap_or_default()
        }
        Command::InventoryBuild { gdia: None, .. } => PathBuf::new(),
        _ => resolve_game_dir(cli.game_dir)?,
    };
    if !game_dir.as_os_str().is_empty() {
        println!("game dir: {}", game_dir.display());
    }
    match cli.cmd {
        Command::Completions { shell } => {
            let mut cmd = Cli::command();
            let mut buf: Vec<u8> = Vec::new();
            clap_complete::generate(shell.complete(), &mut cmd, "gdmm", &mut buf);
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(&buf);
            let _ = out.flush();
        }
        Command::Guide { topic } => match topic {
            Some(topic) => match gd_cli::guide::section(&topic) {
                Some(text) => print!("{text}"),
                None => {
                    bail!(
                        "unknown guide topic {topic:?} (topics: {})",
                        gd_cli::guide::topic_names().join(", ")
                    );
                }
            },
            None => print!("{}", gd_cli::guide::overview()),
        },
        Command::Dev { command } => dev_dispatch(command, &game_dir)?,
        Command::Build {
            spec,
            roll_mode,
            rotation,
            rotation_seconds,
            max_actions_per_minute,
            movement_uptime_loss,
            execution_profile,
            no_filler,
            scenarios,
        } => {
            let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&spec)?)
                .with_context(|| format!("bad build spec {}", spec.display()))?;
            let rot = rotation_config(
                rotation || execution_profile.is_some(),
                Some(&raw),
                rotation_seconds,
                max_actions_per_minute,
                movement_uptime_loss,
                execution_profile.as_deref(),
                no_filler,
            )?;
            evaluate_spec_file(
                &game_dir,
                &spec,
                parse_roll_mode(Some(&roll_mode))?,
                rot.as_ref(),
                scenarios.as_deref(),
            )?
        }
        Command::Improve {
            spec,
            seconds,
            top,
            only,
            save,
            front,
            execution_profile,
            axes,
            change_cost,
            no_proc_credit,
            single_objective,
            encounter,
            survival_floor,
            portfolio_candidate_evals,
            minimum_dps_percent,
            item_pool,
        } => {
            let only = (!only.is_empty()).then(|| only.join(","));
            improve(
                &game_dir,
                &spec,
                seconds,
                top,
                only.as_deref(),
                save.as_deref(),
                front.as_deref(),
                execution_profile.as_deref(),
                &split_axes(axes.as_deref()),
                &change_cost,
                no_proc_credit,
                single_objective,
                encounter.as_deref(),
                &survival_floor,
                minimum_dps_percent,
                portfolio_candidate_evals,
                item_pool.as_deref(),
            )?
        }
        Command::Swap {
            spec,
            stash,
            general,
            ownership_scope,
            pairs,
            pair_top,
            max_evals,
            top,
            repair_beam,
            execution_profile,
            save,
        } => {
            let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&spec)?)
                .with_context(|| format!("bad build spec {}", spec.display()))?;
            let model = load_model(&game_dir)?;
            let options = gearswap::SwapOptions {
                stash_path: stash.as_deref(),
                general,
                ownership_scope,
                execution_profile: execution_profile.as_deref(),
                pairs,
                pair_top,
                max_evals,
                top,
                repair_beam,
            };
            let report = gearswap::run_swap(&raw, model, &options)?;
            print!("{}", gearswap::render_markdown(&report));
            if let Some(path) = save {
                gearswap::save_report(&report, &path)?;
            }
        }
        Command::Why { spec, stat } => why_stat(&game_dir, &spec, &stat)?,
        Command::Explain {
            spec,
            rotation,
            rotation_seconds,
            max_actions_per_minute,
            movement_uptime_loss,
            execution_profile,
            no_filler,
        } => {
            let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&spec)?)
                .with_context(|| format!("bad build spec {}", spec.display()))?;
            let rot = rotation_config(
                rotation || execution_profile.is_some(),
                Some(&raw),
                rotation_seconds,
                max_actions_per_minute,
                movement_uptime_loss,
                execution_profile.as_deref(),
                no_filler,
            )?;
            explain(&game_dir, &spec, rot.as_ref())?;
        }
        Command::Rerank { spec, roll_mode } => evaluate_spec_file(
            &game_dir,
            &spec,
            parse_roll_mode(Some(&roll_mode))?,
            None,
            None,
        )?,
        Command::ImportSave {
            save,
            output,
            main_skill,
        } => import_save(&game_dir, &save, output.as_deref(), main_skill.as_deref())?,
        Command::InventoryBuild {
            player,
            transfers,
            gdia,
            output,
        } => inventory_build::run(
            &game_dir,
            player.as_deref(),
            &transfers,
            gdia.as_deref(),
            &output,
        )?,
        Command::Respec { spec, from_layout } => {
            devotion_path(&game_dir, &spec, from_layout.as_deref())?
        }
        Command::Tooltip {
            class1,
            class2,
            skill,
            weapon,
            aps,
            enemy_da,
            enemy_armor,
            enemy_absorption,
        } => tooltip(
            &game_dir,
            &class1,
            &class2,
            &skill,
            weapon.as_deref(),
            aps,
            enemy_da,
            enemy_armor,
            enemy_absorption,
        )?,
        Command::Resolve {
            query,
            type_name,
            limit,
            show,
        } => resolve(&game_dir, &query, type_name.as_deref(), limit, show)?,
        Command::MapTags { tags, out } => map_tags(&game_dir, &tags, out.as_deref())?,
        Command::Search {
            class1,
            class2,
            skill,
            objective,
            dps_weight,
            survival_weight,
            baseline_dps,
            baseline_life,
            baseline_da,
            baseline_armor,
            baseline_absorption,
            seconds,
            top,
            beam,
            seed,
            save,
            enemy_resists,
            enemy_da,
            enemy_armor,
            enemy_absorption,
            enemy_freeze_eligible,
            difficulty,
            min_resist,
            min_overcap,
            max_overcap,
            min_life,
            min_da,
            min_armor,
            min_absorption,
            max_energy_deficit,
            burst_window,
            max_burst_deficit,
            max_recovery_time,
            recovery_floor,
            max_rotation_buttons,
            max_ground_targeted,
            require_movement_skill,
            max_apm,
            roll_mode,
            aggregation,
            primary,
            floor,
            min_clear,
            min_profile_dps,
            profile_weight,
            min_survival,
            rotation,
            rotation_seconds,
            max_actions_per_minute,
            movement_uptime_loss,
            execution_profile,
            no_filler,
            execution_profiles,
            execution_aggregation,
            execution_primary_target,
            execution_primary,
            execution_floor,
            search_mode,
            front,
            preset,
            front_step,
            balanced_weight,
            axes,
            change_cost,
            chains,
            workers,
            front_cap,
            front_evicted_cap,
            front_checkpoint_secs,
            front_journal,
            hv_reference,
            hv_dims,
            bias_dims,
            bias_strength,
            repair_interval,
            init_budget,
            lock_item,
            init_build,
            item_pool,
        } => {
            let mut er = [0.0; gd_model::damage::N_TYPES];
            if let Some(s) = enemy_resists.as_deref() {
                let vals: Vec<f32> = s
                    .split(',')
                    .map(|v| {
                        v.trim()
                            .parse::<f32>()
                            .with_context(|| format!("invalid enemy resist {v:?}"))
                    })
                    .collect::<Result<_>>()?;
                if vals.len() != er.len() {
                    bail!(
                        "--enemy-resists requires exactly {} comma-separated values, got {}",
                        er.len(),
                        vals.len()
                    );
                }
                er.copy_from_slice(&vals);
            }
            let initial_build = init_build.as_deref().map(load_init_build).transpose()?;
            let (execution_profiles, execution_aggregation) = parse_execution_options(
                execution_profiles.as_deref(),
                execution_profile.as_deref(),
                execution_aggregation.as_deref(),
            )?;
            let execution_requested = rotation
                || execution_profile.is_some()
                || !execution_profiles.is_empty()
                || execution_aggregation.is_some()
                || execution_primary_target.is_some()
                || execution_primary.is_some()
                || execution_floor.is_some();
            search(
                &game_dir,
                &class1,
                &class2,
                skill.as_deref(),
                &objective,
                dps_weight,
                survival_weight,
                gd_search::search::Baseline {
                    dps: baseline_dps,
                    life: baseline_life,
                    da: baseline_da,
                    armor: baseline_armor,
                    absorption: baseline_absorption,
                },
                seconds,
                top,
                beam,
                seed,
                save.as_deref(),
                er,
                enemy_da,
                enemy_armor,
                enemy_absorption,
                enemy_freeze_eligible,
                &difficulty,
                min_resist,
                min_overcap,
                max_overcap,
                min_life,
                min_da,
                min_armor,
                min_absorption,
                max_energy_deficit,
                burst_window,
                max_burst_deficit,
                max_recovery_time,
                recovery_floor,
                max_rotation_buttons,
                max_ground_targeted,
                require_movement_skill,
                max_apm,
                parse_roll_mode(Some(&roll_mode))?,
                &aggregation,
                primary.as_deref(),
                floor.as_deref(),
                min_clear,
                &min_profile_dps,
                &profile_weight,
                &min_survival,
                rotation_config(
                    execution_requested,
                    None,
                    rotation_seconds,
                    max_actions_per_minute,
                    movement_uptime_loss,
                    execution_profile.as_deref(),
                    no_filler,
                )?,
                execution_profiles,
                execution_aggregation,
                execution_primary_target,
                execution_primary,
                execution_floor,
                &search_mode,
                front.as_deref(),
                preset.as_deref(),
                &front_step,
                &balanced_weight,
                &split_axes(axes.as_deref()),
                &change_cost,
                workers,
                chains,
                front_cap,
                front_evicted_cap,
                front_checkpoint_secs,
                front_journal.as_deref(),
                &hv_reference,
                &hv_dims,
                &bias_dims,
                bias_strength,
                repair_interval,
                init_budget,
                &lock_item,
                initial_build,
                item_pool.as_deref(),
            )?;
        }
        Command::Optimize {
            spec,
            seconds,
            save,
            roll_mode,
            difficulty,
            enemy_da,
            enemy_armor,
            enemy_absorption,
            enemy_resists,
            min_resist,
            objective,
            scope,
            replacements_only,
            trace,
        } => optimize(
            &game_dir,
            &spec,
            seconds,
            save.as_deref(),
            roll_mode.as_deref(),
            &difficulty,
            enemy_da,
            enemy_armor,
            enemy_absorption,
            enemy_resists.as_deref(),
            min_resist,
            &objective,
            scope,
            replacements_only,
            trace.as_deref(),
        )?,
        Command::Discover {
            style,
            no_pets,
            class_pair,
            evals,
            allocator_diagnostic,
            seconds,
            portfolio_limit,
            out,
        } => {
            let config = discover::DiscoverConfig {
                out_dir: out,
                style,
                no_pets,
                class_pair: discover::parse_class_pair(&class_pair)?,
                evals,
                allocator_diagnostic,
                seconds,
                portfolio_limit,
            };
            discover::run(&config, &game_dir)?;
        }
        Command::Front {
            path,
            dimensions,
            format,
        } => {
            print!(
                "{}",
                render_archive_command(&path, dimensions.as_deref(), &format)?
            );
        }
    }
    Ok(())
}

/// Dispatch the `gdmm dev` group: data maintenance, corpora, benchmarks,
/// and the differential-mutation harness.
fn dev_dispatch(command: DevCommand, game_dir: &std::path::Path) -> Result<()> {
    match command {
        DevCommand::Campaign {
            seconds,
            out,
            builds,
            modes,
            ulzuin,
        } => {
            let config = campaign::CampaignConfig {
                game_dir: game_dir.to_path_buf(),
                out_dir: out,
                seconds,
                builds,
                modes,
            };
            campaign::run(&config)?;
            if ulzuin {
                let rows = campaign::run_ulzuin_comparison(&config)?;
                for row in rows {
                    println!(
                        "ulzuin pinned rank {}: best practical dps {:?}, front {}",
                        row.pinned_rank, row.best_practical_dps, row.front_size
                    );
                }
            }
        }
        DevCommand::Skeletons { out } => skeletons(game_dir, out.as_deref())?,
        DevCommand::Funnel {
            skeletons,
            sweep_evals,
            survivor_evals,
            final_evals,
            top_survivors,
            top_finalists,
            seconds,
            out,
            limit,
            allow_approximate,
            telemetry,
        } => {
            let config = funnel::FunnelConfig {
                game_dir: game_dir.to_path_buf(),
                out_dir: out,
                sweep_evals,
                survivor_evals,
                final_evals,
                top_survivors,
                top_finalists,
                seconds,
                limit: (!limit.is_empty()).then_some(limit),
                allow_approximate,
                telemetry,
                preamble: None,
            };
            funnel::run(&config, &skeletons)?;
        }
        DevCommand::OwnerPairOracle {
            spec,
            stash,
            out,
            shard,
            resume,
            production_pair_top,
            production_max_evals,
        } => {
            gearswap::run_owner_pair_oracle(
                game_dir,
                &spec,
                &stash,
                &out,
                shard,
                resume,
                production_pair_top,
                production_max_evals,
            )?;
        }
        DevCommand::Census => census(game_dir)?,
        DevCommand::Index => {
            let t = std::time::Instant::now();
            let store = gd_model::store::load_store(game_dir)?;
            print!("{}", store.provenance.render());
            let report = gd_model::census::report(&store);
            println!("model built in {:.1}s", t.elapsed().as_secs_f64());
            print!("{report}");
            let problems = gd_model::census::validate(&store);
            println!("\n== validation ==");
            for p in problems.iter().take(20) {
                println!("  {p}");
            }
            println!("{} problems", problems.len());
        }
        DevCommand::Coverage => coverage(game_dir)?,
        DevCommand::Check => check(game_dir)?,
        DevCommand::Validate { spec, roll_mode } => match (spec, roll_mode) {
            (Some(spec), mode) => evaluate_spec_file(
                game_dir,
                &spec,
                parse_roll_mode(mode.as_deref())?,
                None,
                None,
            )?,
            (None, Some(mode)) => {
                if parse_roll_mode(Some(&mode))? != gd_model::rolls::RollMode::Nominal {
                    bail!(
                        "--roll-mode needs --spec; the bare validation character has no gear rolls"
                    );
                }
                validate(game_dir)?;
            }
            (None, None) => validate(game_dir)?,
        },
        DevCommand::Archetypes { fixtures } => {
            let dir = match fixtures {
                Some(d) => d,
                None => archetypes::fixtures_dir()?,
            };
            let problems = archetypes::run_archetypes(game_dir, &dir)?;
            if !problems.is_empty() {
                bail!("archetype regression failed:\n  {}", problems.join("\n  "));
            }
        }
        DevCommand::Repin { yes, plan, force } => fixtures_repin(game_dir, yes, plan, force)?,
        DevCommand::RollCorpus { saves, report } => roll_corpus(game_dir, &saves, report)?,
        DevCommand::CompareCapture {
            manifest,
            roll_mode,
        } => compare_capture(game_dir, &manifest, parse_roll_mode(Some(&roll_mode))?)?,
        DevCommand::CaptureRolls { manifest, verdict } => {
            capture_rolls_from_manifest(game_dir, &manifest, &verdict)?
        }
        DevCommand::MechanicsMatrix { output } => mechanics_matrix(game_dir, &output)?,
        DevCommand::DumpSave { saves } => dump_saves(game_dir, &saves)?,
        DevCommand::V11Corpus { saves, out } => v11_corpus(game_dir, &saves, &out)?,
        DevCommand::Ledger {
            spec,
            diff,
            roll_mode,
            experiments,
        } => ledger(
            game_dir,
            &spec,
            diff.as_deref(),
            parse_roll_mode(Some(&roll_mode))?,
            experiments,
        )?,
        DevCommand::Mutate {
            spec,
            mutations,
            out,
            seed,
        } => {
            let spec_value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&spec)?)
                    .with_context(|| format!("bad build spec {}", spec.display()))?;
            let LoadedModel {
                store,
                mut vocab,
                mut trees,
                items,
                devotions,
            } = load_model(game_dir)?;
            let report = mutate::run(
                &spec,
                &spec_value,
                &store,
                &mut vocab,
                &mut trees,
                &items,
                &devotions,
                mutations,
                &out,
                seed,
            )?;
            println!(
                "mutations: {} (strict {} / conditional {} / numerical {} / unknown {}; strict violations {})",
                report.summary.mutations,
                report.summary.strict,
                report.summary.conditional,
                report.summary.numerical,
                report.summary.unknown,
                report.summary.strict_violations
            );
        }
        DevCommand::Bench {
            instance,
            all,
            seconds,
            seed_count,
            exhaustive,
            write_table,
            threads,
            table,
            rotation,
            search_mode,
            report_failures,
            telemetry,
        } => {
            bench(
                game_dir,
                instance.as_deref(),
                all,
                seconds,
                seed_count,
                exhaustive,
                write_table,
                threads,
                table.as_deref(),
                rotation,
                &search_mode,
                report_failures,
                telemetry,
            )?;
        }
        DevCommand::Study {
            instance,
            budgets,
            seeds,
            out,
            workers,
            cold_seeds,
            report_oracle,
            resume,
            command,
        } => match command {
            Some(StudyCommand::Hash { path }) => {
                if instance.is_some() {
                    bail!("gdmm study hash takes an instance file path, not an instance name");
                }
                study::print_instance_hash(&path).map_err(anyhow::Error::msg)?;
            }
            None => {
                let name = instance.ok_or_else(|| {
                    anyhow::anyhow!(
                        "gdmm study needs an instance name (data/instances/<name>.json) or the \
                         hash subcommand"
                    )
                })?;
                let exit = study::run_study(
                    game_dir,
                    &name,
                    &budgets,
                    seeds,
                    cold_seeds,
                    &out.unwrap_or_else(|| PathBuf::from("results")),
                    workers,
                    report_oracle,
                    resume,
                )
                .map_err(anyhow::Error::msg)?;
                if exit == study::StudyExit::ShutdownRequested {
                    std::process::exit(study::GRACEFUL_SHUTDOWN_EXIT_CODE);
                }
            }
        },
    }
    Ok(())
}

/// Read and render the same archive file used by `gdmm archive`.
///
/// This seam keeps the command route testable without capturing process
/// stdout. It does not change the command's file format or rendering rules.
fn render_archive_command(
    path: &std::path::Path,
    dimensions: Option<&str>,
    format: &str,
) -> Result<String> {
    let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)
        .with_context(|| format!("bad front file {}", path.display()))?;
    if raw.get("format").and_then(serde_json::Value::as_str) != Some("gdmm-front-v1") {
        bail!(
            "{} is not a gdmm front file (write one with `search --front` or `improve --front`)",
            path.display()
        );
    }
    match raw.get("kind").and_then(serde_json::Value::as_str) {
        Some("improvement") => {
            let file: gd_search::archive::ImprovementFile =
                serde_json::from_value(raw).map_err(|e| {
                    anyhow::anyhow!("{} is not a valid improvement front: {e}", path.display())
                })?;
            match format {
                "table" => file
                    .render_front_query_table(dimensions)
                    .map_err(anyhow::Error::msg),
                "csv" => file
                    .render_front_query_csv(dimensions)
                    .map_err(anyhow::Error::msg),
                _ => bail!("--format must be table or csv"),
            }
        }
        Some("search") => {
            let file: gd_search::archive::ArchiveFile =
                serde_json::from_value(raw).map_err(|e| {
                    anyhow::anyhow!("{} is not a valid search front: {e}", path.display())
                })?;
            match format {
                "table" => file
                    .render_query_table(dimensions)
                    .map_err(anyhow::Error::msg),
                "csv" => file
                    .render_query_csv(dimensions)
                    .map_err(anyhow::Error::msg),
                _ => bail!("--format must be table or csv"),
            }
        }
        other => bail!(
            "{} has unknown front kind {:?}; expected \"improvement\" or \"search\"",
            path.display(),
            other
        ),
    }
}

pub(crate) fn parse_roll_mode(mode: Option<&str>) -> Result<gd_model::rolls::RollMode> {
    match mode {
        None => Ok(gd_model::rolls::RollMode::Nominal),
        Some(m) => gd_model::rolls::RollMode::parse(m).ok_or_else(|| {
            anyhow::anyhow!(
                "invalid --roll-mode {m:?}; expected one of: {}",
                gd_model::rolls::RollMode::ALL.join(", ")
            )
        }),
    }
}

fn parse_class(store: &gd_model::store::Store, arg: &str) -> Result<u8> {
    if let Ok(id) = arg.parse::<u8>()
        && (1..=10).contains(&id)
    {
        return Ok(id);
    }
    let lower = arg.to_ascii_lowercase();
    for id in 1..=10u8 {
        let tag = format!("tagSkillClassName{id:02}");
        if let Some(name) = store.display_name(&tag)
            && (name.to_ascii_lowercase() == lower || name.to_ascii_lowercase().starts_with(&lower))
        {
            return Ok(id);
        }
    }
    bail!("unknown class {arg:?} (use 1-10 or a name like Soldier)")
}

/// Parse a build spec's `classes` field: exactly two entries, each a valid
/// class name or id. Fails instead of silently falling back to a default class
/// or panicking on a short/empty array.
fn parse_classes(spec: &serde_json::Value, store: &gd_model::store::Store) -> Result<[u8; 2]> {
    if spec.get("classes").is_none() {
        return Ok([2, 5]);
    }
    let arr = spec["classes"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"classes\" must be an array of exactly 2 class names or ids")
    })?;
    if arr.len() != 2 {
        bail!(
            "build spec \"classes\" must have exactly 2 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u8; 2];
    for (i, v) in arr.iter().enumerate() {
        let arg = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => bail!("classes[{i}] must be a class name or id, got {v}"),
        };
        out[i] =
            parse_class(store, &arg).with_context(|| format!("bad build spec classes[{i}]"))?;
    }
    if out[0] == out[1] {
        bail!("build spec classes must be two distinct masteries");
    }
    Ok(out)
}

/// Parse a build spec's `mastery` field: exactly 2 integers in 0-50.
fn parse_mastery(spec: &serde_json::Value) -> Result<[u16; 2]> {
    if spec.get("mastery").is_none() {
        return Ok([50, 50]);
    }
    let arr = spec["mastery"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"mastery\" must be an array of 2 mastery points")
    })?;
    if arr.len() != 2 {
        bail!(
            "build spec \"mastery\" must have exactly 2 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u16; 2];
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("mastery[{i}] must be a number, got {v}"))?;
        if n.fract() != 0.0 || !(0.0..=50.0).contains(&n) {
            bail!("mastery[{i}] = {n} must be an integer in 0-50");
        }
        out[i] = n as u16;
    }
    Ok(out)
}

/// Parse a build spec's `attributes` field: exactly 3 non-negative integers
/// whose sum fits the attribute budget at the build's level.
fn parse_attributes(spec: &serde_json::Value) -> Result<[u16; 3]> {
    if spec.get("attributes").is_none() {
        return Ok([0, 0, 0]);
    }
    let arr = spec["attributes"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"attributes\" must be an array of 3 attribute points")
    })?;
    if arr.len() != 3 {
        bail!(
            "build spec \"attributes\" must have exactly 3 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u16; 3];
    let mut total = 0u64;
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("attributes[{i}] must be a number, got {v}"))?;
        if n.fract() != 0.0 || n < 0.0 {
            bail!("attributes[{i}] = {n} must be a non-negative integer");
        }
        out[i] = n as u16;
        total += n as u64;
    }
    let budget = gd_model::charsheet::attribute_points_total(100) as u64;
    if total > budget {
        bail!(
            "build spec \"attributes\" sum {total} exceeds the {budget} attribute points available at level 100"
        );
    }
    Ok(out)
}

fn optional_f32(spec: &serde_json::Value, key: &str) -> Result<f32> {
    match spec.get(key) {
        None => Ok(0.0),
        Some(value) => value
            .as_f64()
            .map(|number| number as f32)
            .ok_or_else(|| anyhow::anyhow!("build spec {key} must be a number")),
    }
}

fn build_spec_difficulty(spec: &serde_json::Value) -> Result<gd_evaluator::quality::Difficulty> {
    let Some(value) = spec.get("difficulty") else {
        return Ok(gd_evaluator::quality::Difficulty::Ascendant);
    };
    let name = value
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("build spec difficulty must be a string"))?;
    match name.to_ascii_lowercase().as_str() {
        "normal" => Ok(gd_evaluator::quality::Difficulty::Normal),
        "elite" => Ok(gd_evaluator::quality::Difficulty::Elite),
        "ultimate" => Ok(gd_evaluator::quality::Difficulty::Ultimate),
        "ascendant" => Ok(gd_evaluator::quality::Difficulty::Ascendant),
        _ => bail!("build spec difficulty must be normal, elite, ultimate, or ascendant"),
    }
}

/// Weapon-swap stance: the 14-slot model represents one active weapon
/// set; the game's secondary set is not modeled. The spec format carries an
/// explicit marker: `"weapon_swap": "single"` (the default and the only
/// supported value) or `"dual"`. A secondary set is "present" when the
/// marker says `dual` or a `secondary_gear` block exists; the validator
/// then emits `WeaponSwapUnsupported` and the build is evaluated with the
/// primary set only.
fn secondary_set_present(spec: &serde_json::Value) -> bool {
    if spec.get("secondary_gear").is_some_and(|v| !v.is_null()) {
        return true;
    }
    spec.get("weapon_swap")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.eq_ignore_ascii_case("single"))
}

/// Validate a full target profile (resists + DA + armor + absorption).
/// Absorption is a percent in 0-100; DA and armor must be non-negative.
pub(crate) fn make_target(
    resists: [f32; gd_model::damage::N_TYPES],
    da: f32,
    armor: f32,
    absorption: f32,
    freeze_eligible: bool,
) -> Result<gd_model::damage::TargetProfile> {
    if resists.iter().any(|value| !value.is_finite()) {
        bail!("enemy resists must all be finite numbers");
    }
    if !da.is_finite() || da < 0.0 {
        bail!("enemy DA must be >= 0 (got {da})");
    }
    if !armor.is_finite() || armor < 0.0 {
        bail!("enemy armor must be >= 0 (got {armor})");
    }
    if !absorption.is_finite() || !(0.0..=100.0).contains(&absorption) {
        bail!("enemy absorption must be in 0-100 (got {absorption})");
    }
    Ok(gd_model::damage::TargetProfile {
        resists,
        da,
        armor,
        absorption,
        freeze_eligible,
        ..Default::default()
    })
}

/// Parse the optional target-independent execution matrix selection used by
/// the search objective. A singular `--execution-profile` is accepted as a
/// one-cell selection; an aggregation without a list evaluates all presets.
fn parse_execution_options(
    names: Option<&str>,
    singular: Option<&str>,
    aggregation: Option<&str>,
) -> Result<(
    Vec<gd_evaluator::ensemble::ExecutionSpec>,
    Option<gd_evaluator::ensemble::Aggregation>,
)> {
    use gd_evaluator::ensemble::{Aggregation, ExecutionSpec};
    use gd_model::execution::ExecutionProfile;

    let aggregation = aggregation
        .map(|value| {
            Aggregation::parse(value).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown --execution-aggregation {value:?}; expected weighted, geometric, worst, cvar20, or primary"
                )
            })
        })
        .transpose()?;
    let aggregation = if aggregation.is_none() && (names.is_some() || singular.is_some()) {
        Some(Aggregation::WeightedAverage)
    } else {
        aggregation
    };
    let selected_names: Vec<String> = match names {
        Some(value) => value
            .split(',')
            .map(str::trim)
            .map(str::to_string)
            .collect(),
        None => match singular {
            Some(value) => vec![value.to_string()],
            None if aggregation.is_some() => ExecutionProfile::PRESETS
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            None => Vec::new(),
        },
    };
    if selected_names.iter().any(String::is_empty) {
        bail!("--execution-profiles must contain non-empty preset names");
    }
    let mut profiles = Vec::with_capacity(selected_names.len());
    for name in selected_names {
        if profiles
            .iter()
            .any(|profile: &ExecutionSpec| profile.name == name)
        {
            bail!("duplicate execution profile {name:?}");
        }
        let profile = ExecutionSpec::preset(&name).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown execution profile {name:?}; expected {}",
                ExecutionProfile::PRESETS.join(", ")
            )
        })?;
        profiles.push(profile);
    }
    if aggregation.is_some() && profiles.is_empty() {
        bail!("--execution-aggregation requires at least one execution profile");
    }
    Ok((profiles, aggregation))
}

/// Build the ensemble config from the CLI ensemble flags. Validates the
/// aggregation name, the primary profile, the floor/clear fractions, and the
/// per-profile name=value pairs.
fn make_ensemble(
    aggregation: &str,
    primary: Option<&str>,
    floor: Option<&str>,
    min_clear: Option<f32>,
    min_profile_dps: &[String],
    profile_weight: &[String],
) -> Result<gd_evaluator::ensemble::EnsembleConfig> {
    use gd_evaluator::ensemble::{Aggregation, EnsembleConfig, ProfileSpec};
    use gd_model::damage::TargetProfile;

    let aggregation = Aggregation::parse(aggregation)
        .ok_or_else(|| anyhow::anyhow!("unknown aggregation {aggregation:?}"))?;
    let presets = TargetProfile::PRESETS;
    if let Some(p) = primary
        && !presets.contains(&p)
    {
        bail!(
            "--primary must be one of {} (got {p:?})",
            presets.join(", ")
        );
    }
    let floor: Option<f32> = floor
        .map(|f| {
            if f.contains('=') {
                bail!(
                    "--floor name=value pairs belong to the robust/survival objective, not the ensemble objective"
                )
            }
            f.parse::<f32>()
                .map_err(|_| anyhow::anyhow!("--floor must be a fraction between 0 and 1"))
        })
        .transpose()?;
    if let Some(f) = floor {
        if !f.is_finite() || !(0.0..=1.0).contains(&f) {
            bail!("--floor must be a fraction between 0 and 1 (got {f})");
        }
        if primary.is_none() {
            bail!("--floor requires --primary (the floor is relative to the primary profile)");
        }
    }
    if let Some(c) = min_clear
        && (!c.is_finite() || !(0.0..=1.0).contains(&c))
    {
        bail!("--min-clear must be a fraction between 0 and 1 (got {c})");
    }
    let mut profiles: Vec<ProfileSpec> = presets
        .iter()
        .filter_map(|&name| ProfileSpec::preset(name))
        .collect();
    let mut min_dps: Vec<(String, f32)> = Vec::new();
    for spec in min_profile_dps {
        let (name, value) = parse_name_value(spec, "min-profile-dps")?;
        if !presets.contains(&name.as_str()) {
            bail!("--min-profile-dps name must be a profile name (got {name:?})");
        }
        if !value.is_finite() || value < 0.0 {
            bail!("--min-profile-dps {name} value must be a finite non-negative number");
        }
        min_dps.push((name, value));
    }
    for spec in profile_weight {
        let (name, value) = parse_name_value(spec, "profile-weight")?;
        let Some(i) = profiles.iter().position(|p| p.name == name) else {
            bail!("--profile-weight name must be a profile name (got {name:?})");
        };
        if !value.is_finite() || value < 0.0 {
            bail!("--profile-weight {name} value must be a finite non-negative number");
        }
        profiles[i].weight = value;
    }
    Ok(EnsembleConfig {
        profiles,
        aggregation,
        primary: primary.map(str::to_string),
        floor,
        min_profile_dps: min_dps,
        min_clear,
    })
}
/// Parse a "name=value" CLI pair.
fn parse_name_value(spec: &str, flag: &str) -> Result<(String, f32)> {
    let (name, value) = spec
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("--{flag} must be \"name=value\" (got {spec:?})"))?;
    let value: f32 = value
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("--{flag} value must be a number (got {spec:?})"))?;
    Ok((name.trim().to_string(), value))
}

/// parse one --lock-item "fragment[:count]" spec (count defaults to 1).
fn parse_lock_item(spec: &str) -> Result<gd_search::search::LockSpec> {
    let (fragment, count) = match spec.rsplit_once(':') {
        Some((fragment, count)) => (fragment.trim(), count.trim()),
        None => (spec.trim(), "1"),
    };
    if fragment.is_empty() {
        bail!("--lock-item fragment must not be empty (got {spec:?})");
    }
    let count: u32 = count.parse().map_err(|_| {
        anyhow::anyhow!("--lock-item count must be a positive integer (got {spec:?})")
    })?;
    if count == 0 {
        bail!("--lock-item count must be at least 1 (got {spec:?})");
    }
    Ok(gd_search::search::LockSpec {
        fragment: fragment.to_string(),
        count,
    })
}

/// warm-start CLI: parse a saved build spec into the search's
/// initial build. The study runner's inverse parser
/// (`gd_search::archive::build_from_spec_json`) is reused verbatim; a
/// spec it cannot turn into a build is a hard error, not a silent
/// archetype fallback.
fn load_init_build(path: &Path) -> Result<gd_evaluator::build::Build> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read --init-build spec {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("bad --init-build JSON {}", path.display()))?;
    gd_search::archive::build_from_spec_json(&value).ok_or_else(|| {
        anyhow::anyhow!(
            "{} is not a build spec (expected the JSON written by `search --save`): missing or \
             malformed classes/mastery/attributes/skills/devotions/gear",
            path.display()
        )
    })
}

/// Render one scenario's outcome table (shared by `build --scenarios` and
/// the robust/survival search results).
fn print_survival_scores(sv: &gd_survival::SurvivalScores) {
    println!("== per-scenario survival ==");
    println!(
        "  {:<15} {:>7} {:>7} {:>8} {:>8} {:>8} {:>8} {:>6} {:>7} {:>7} {:>6} {:>6} {:>6} {:>7}",
        "scenario",
        "hit%",
        "hits/s",
        "inc_dps",
        "inc_cov",
        "sustain",
        "ttw_no",
        "ttw_su",
        "burst99",
        "surv",
        "no_cb",
        "dot/s",
        "en/s",
        "score"
    );
    for o in &sv.outcomes {
        println!(
            "  {:<15} {:>6.0}% {:>7.2} {:>8.0} {:>8.0} {:>8.0} {:>8.0} {:>6.0} {:>7.0} {:>6} {:>6} {:>6.0} {:>6.0} {:>7.0}",
            o.scenario,
            o.hit_chance_pct,
            o.landed_hits_per_sec,
            o.incoming_dps_base,
            o.incoming_dps_coverage,
            o.sustain_per_sec,
            o.time_to_death_seconds,
            o.time_to_death_sustain_seconds,
            o.burst_damage_percentile,
            if o.burst_survived { "yes" } else { "no" },
            if o.burst_survived_no_cb { "yes" } else { "no" },
            o.dot_pressure_per_sec,
            o.energy_absorbed_per_sec,
            o.score,
        );
        for cb in &o.circuit_breakers {
            println!(
                "      cb {:<32} {:>24} triggers {:>5.1}/min  uptime {:>5.1}%  reduced {:>7.0} dps",
                cb.path,
                cb.trigger,
                cb.triggers_per_minute,
                cb.window_uptime * 100.0,
                cb.damage_reduced_per_sec
            );
        }
    }
    println!(
        "  aggregate {:.0}  primary {:.0}  worst {}  floor deficit {:.3}",
        sv.aggregate,
        sv.primary_score,
        sv.worst_scenario.as_deref().unwrap_or("-"),
        sv.floor_deficit
    );
}

/// Build the survival ensemble config from the CLI flags. `--floor` and
/// `--min-survival` both take `scenario=seconds` pairs (the floor is the
/// scenario's minimum TTW-with-sustain, a hard constraint); `--primary` and
/// `--aggregation` reuse the machinery over the scenario names.
fn make_survival(
    aggregation: &str,
    primary: Option<&str>,
    floor: Option<&str>,
    min_clear: Option<f32>,
    min_survival: &[String],
) -> Result<gd_survival::SurvivalConfig> {
    use gd_evaluator::ensemble::Aggregation;
    use gd_survival::{Scenario, SurvivalConfig};

    let aggregation = Aggregation::parse(aggregation)
        .ok_or_else(|| anyhow::anyhow!("unknown aggregation {aggregation:?}"))?;
    let presets = Scenario::PRESETS;
    if let Some(p) = primary
        && !presets.contains(&p)
    {
        bail!(
            "--primary must be one of the scenarios {} (got {p:?})",
            presets.join(", ")
        );
    }
    if min_clear.is_some() {
        eprintln!(
            "note: --min-clear applies to the clear objective only; ignored under robust/survival"
        );
    }
    let mut floors: Vec<(String, f32)> = Vec::new();
    let mut add_floor = |spec: &str, flag: &str| -> Result<()> {
        let (name, value) = parse_name_value(spec, flag)?;
        if !presets.contains(&name.as_str()) {
            bail!(
                "--{flag} name must be one of the scenarios {} (got {name:?})",
                presets.join(", ")
            );
        }
        if !value.is_finite() || value < 0.0 {
            bail!("--{flag} {name} value must be a finite non-negative number of seconds");
        }
        floors.push((name, value));
        Ok(())
    };
    if let Some(f) = floor {
        if !f.contains('=') {
            bail!(
                "--floor under the robust/survival objective takes \"scenario=seconds\" (e.g. --floor celestial=1.5); got {f:?}"
            );
        }
        add_floor(f, "floor")?;
    }
    for spec in min_survival {
        add_floor(spec, "min-survival")?;
    }
    Ok(SurvivalConfig {
        scenarios: gd_survival::default_scenarios(),
        aggregation,
        primary: primary.map(str::to_string),
        floors,
        difficulty: gd_evaluator::quality::Difficulty::Ascendant,
    })
}

/// the search benchmark harness. Resolves the instance list, ensures the
/// optima table is present (solving what is missing when --exhaustive or
/// --write-table is given), runs the search curve, and prints the metrics.
#[allow(clippy::too_many_arguments)]
fn bench(
    game_dir: &std::path::Path,
    instance: Option<&str>,
    all: bool,
    seconds: u64,
    seed_count: usize,
    exhaustive: bool,
    write_table: bool,
    threads: Option<usize>,
    table: Option<&std::path::Path>,
    rotation: bool,
    search_mode: &str,
    report_failures: bool,
    detailed_telemetry: bool,
) -> Result<()> {
    use gd_search::bench::BENCH_FINGERPRINT;

    if seconds == 0 {
        bail!("--seconds must be at least 1");
    }
    if seed_count == 0 {
        bail!("--seed-count must be at least 1");
    }
    let search_mode = gd_search::alns::SearchMode::parse(search_mode).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid --search-mode {search_mode:?}; expected \"coordinate\" or \"alns\""
        )
    })?;
    let mut timeouts: Vec<u64> = vec![1, 10, seconds];
    timeouts.sort_unstable();
    timeouts.dedup();
    let threads = threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    });
    let table_path = table
        .map(|p| p.to_path_buf())
        .unwrap_or_else(gd_search::bench::default_table_path);

    let all_synthetic = gd_search::bench::library();
    let requested: Vec<String> = if all || instance == Some("all") {
        all_synthetic.iter().map(|i| i.name.clone()).collect()
    } else {
        match instance {
            Some(name) => vec![name.to_string()],
            None => {
                bail!(
                    "bench requires an instance name or --all (instances: {}, full-scale-grenado)",
                    all_synthetic
                        .iter()
                        .map(|i| i.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    };

    // Load the optima table (missing entries are solved on demand; a table
    // computed under a different model fingerprint is stale and rebuilt).
    let mut table_entries = gd_search::bench::load_table(&table_path).unwrap_or_else(|e| {
        eprintln!("note: {e}");
        gd_search::bench::OptimaTable {
            fingerprint: BENCH_FINGERPRINT.to_string(),
            generated: today_string(),
            instances: Vec::new(),
        }
    });
    if table_entries.fingerprint != BENCH_FINGERPRINT {
        eprintln!(
            "note: optima table {} is stale (fingerprint {} != {}); regenerating",
            table_path.display(),
            table_entries.fingerprint,
            BENCH_FINGERPRINT
        );
        table_entries = gd_search::bench::OptimaTable {
            fingerprint: BENCH_FINGERPRINT.to_string(),
            generated: today_string(),
            instances: Vec::new(),
        };
    }
    let mut table_dirty = false;

    let mut rows: Vec<String> = Vec::new();
    for name in &requested {
        if name == "full-scale-grenado" {
            bench_full_scale(
                game_dir,
                seconds,
                seed_count,
                threads,
                &timeouts,
                rotation,
                search_mode,
                detailed_telemetry,
            )?;
            continue;
        }
        let inst = all_synthetic
            .iter()
            .find(|i| &i.name == name)
            .ok_or_else(|| anyhow::anyhow!("unknown instance {name:?}"))?;
        let optimum = if exhaustive
            || write_table
            || gd_search::bench::table_entry(&table_entries, name).is_none()
        {
            let solve_start = std::time::Instant::now();
            let solved = install_pool(threads, || {
                gd_search::bench::solve_exhaustive(inst, threads)
            });
            println!(
                "solved {} exhaustively in {:.1}s: score {:.2}, dps {:.2}, space {}, evals {}, feasible {}",
                inst.name,
                solved.elapsed.as_secs_f64(),
                solved.score,
                solved.dps,
                solved.space,
                solved.evals,
                solved.feasible,
            );
            if write_table || gd_search::bench::table_entry(&table_entries, name).is_none() {
                table_entries.instances.retain(|e| e.name != *name);
                table_entries
                    .instances
                    .push(gd_search::bench::OptimumEntry {
                        name: inst.name.clone(),
                        family: format!("{:?}", inst.family),
                        score: solved.score,
                        dps: solved.dps,
                        flag: solved.rank.0,
                        evals: solved.evals,
                        space: solved.space,
                        feasible: solved.feasible,
                        elapsed_ms: solved.elapsed.as_millis() as u64,
                    });
                table_dirty = true;
            }
            let _ = solve_start;
            solved
        } else {
            let entry = gd_search::bench::table_entry(&table_entries, name).expect("checked above");
            gd_search::bench::ExhaustiveResult {
                rank: (entry.flag, entry.score, 0.0, entry.dps),
                score: entry.score,
                dps: entry.dps,
                build: Default::default(),
                space: entry.space,
                evals: entry.evals,
                feasible: entry.feasible,
                elapsed: std::time::Duration::from_millis(entry.elapsed_ms),
            }
        };
        let report = install_pool(threads, || {
            gd_search::bench::run_bench(
                inst,
                &timeouts,
                seed_count,
                threads,
                Some(optimum),
                rotation,
                search_mode,
                detailed_telemetry,
            )
        });
        let rendered = render_report(&report);
        println!("description: {}", inst.description);
        print!("{rendered}");
        if report_failures && let Some(alns) = &report.alns {
            print!("{}", alns.render_failures());
        }
        rows.push(rendered);
    }

    if table_dirty {
        gd_search::bench::save_table(&table_entries, &table_path)?;
        println!("wrote optima table: {}", table_path.display());
    }

    let _ = rows;
    Ok(())
}

/// The full-scale real-data instance: time-quality curves only (no known
/// optimum).
fn bench_full_scale(
    game_dir: &std::path::Path,
    _seconds: u64,
    seed_count: usize,
    threads: usize,
    timeouts: &[u64],
    rotation: bool,
    search_mode: gd_search::alns::SearchMode,
    detailed_telemetry: bool,
) -> Result<()> {
    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
        ..
    } = load_model(game_dir)?;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let inst = gd_search::bench::full_scale_grenado_definition();
    if !trees
        .iter()
        .any(|t| t.skills.iter().any(|s| s.path == inst.main_skill))
    {
        bail!("the installed data has no Grenado record (main skill of full-scale-grenado)");
    }
    let mut ev = gd_evaluator::build::Evaluator {
        trees: &trees,
        items: &items,
        vocab: &vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    println!(
        "== full-scale-grenado ==  real data, full budgets, honest celestial target; no known optimum"
    );
    let report = install_pool(threads, || {
        gd_search::bench::run_bench_full(
            &inst,
            ev,
            &items,
            timeouts,
            seed_count,
            threads,
            rotation,
            search_mode,
            detailed_telemetry,
        )
    });
    print!("{}", render_report(&report));
    Ok(())
}

/// Run `f` inside a rayon pool of the requested size (the model's parallel
/// runners use the current pool).
fn install_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .expect("rayon pool");
    pool.install(f)
}

/// One instance's rendered metrics block.
fn render_report(report: &gd_search::bench::BenchReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "\n== {} ==  (search mode: {})\n",
        report.instance,
        report.search_mode.name()
    ));
    match &report.optimum {
        Some(opt) => out.push_str(&format!(
            "optimum: score {:.2} (dps {:.2}, feasible {}) | space {} candidates, {} evaluated, {} feasible | solver {:.1}s\n",
            opt.score,
            opt.dps,
            opt.rank.0 == 1,
            opt.space,
            opt.evals,
            opt.feasible,
            opt.elapsed.as_secs_f64(),
        )),
        None => out.push_str("optimum: none (full-scale instance)\n"),
    }
    out.push_str(&format!(
        "feasible-solution time: {}\n",
        report
            .first_feasible
            .map(|d| format!("{:.2}s", d.as_secs_f64()))
            .unwrap_or_else(|| "none".to_string())
    ));
    out.push_str(&format!(
        "feasibility rate: {:.1}% | unique nondominated solutions: {} | total evals: {} | cache hits: {}\n",
        report.feasibility_rate * 100.0,
        report.nondominated,
        report.total_evals,
        report.cache_hits,
    ));
    if let Some(stats) = &report.cache_breakdown {
        out.push_str(&format!(
            "cache: fold {}h/{}r, score {}h/{}r, ledger {}h/{}r, evicted {}\n",
            stats.fold_hits,
            stats.fold_requests,
            stats.score_hits,
            stats.score_requests,
            stats.ledger_hits,
            stats.ledger_requests,
            stats.evictions,
        ));
    }
    if let Some(alns) = &report.alns {
        out.push_str(&alns.render());
    }
    out.push_str("  t    best      mean      sd        min       max       gap      evals/s\n");
    for tp in &report.timepoints {
        let gap = tp
            .gap
            .map(|g| format!("{:.2}%", g * 100.0))
            .unwrap_or_else(|| "-".to_string());
        let fmt = |v: f32| {
            if v.is_finite() {
                format!("{v:>9.2}")
            } else {
                format!("{:>9}", "none")
            }
        };
        out.push_str(&format!(
            "  {:>2}s  {} {} {} {} {} {:>8} {:>9.0}\n",
            tp.timeout,
            fmt(tp.best),
            fmt(tp.mean),
            fmt(tp.stddev),
            fmt(tp.min),
            fmt(tp.max),
            gap,
            tp.evals_per_sec,
        ));
    }
    if !report.telemetry.is_empty() {
        out.push_str("telemetry:\n");
        for run in &report.telemetry {
            let telemetry = &run.telemetry;
            let first = telemetry
                .initializer_first_feasible
                .as_ref()
                .map(|event| format!("{:.2}s@{}", event.elapsed.as_secs_f64(), event.evaluation))
                .unwrap_or_else(|| "none".to_string());
            let phases = telemetry
                .initializer_phases
                .iter()
                .map(|(name, phase)| format!("{name}={:.2}s", phase.wall_time.as_secs_f64()))
                .collect::<Vec<_>>()
                .join(",");
            let failures = telemetry
                .initializer_failures
                .iter()
                .map(|(name, failure)| format!("{name}={}", failure.count))
                .chain(
                    telemetry
                        .initializer_stops
                        .iter()
                        .map(|(name, stop)| format!("stop:{name}={}", stop.count)),
                )
                .collect::<Vec<_>>()
                .join(",");
            let top_rejections = telemetry
                .pre_evaluation_rejections
                .iter()
                .map(|(name, count)| (count, name))
                .collect::<std::collections::BinaryHeap<_>>()
                .into_sorted_vec()
                .into_iter()
                .rev()
                .take(5)
                .map(|(count, name)| format!("{name}={count}"))
                .collect::<Vec<_>>()
                .join(",");
            let timing = telemetry.evaluator_timing;
            out.push_str(&format!(
                "  {}s seed {}: first {} | phases [{}] | outcomes [{}] | top-reject [{}] | unique {} | eval static-fold {:.2}s/{} static-score {:.2}s/{} rotation-fold {:.2}s/{} rotation-score {:.2}s/{} fast-score {:.2}s/{} | mutation {:.2}s repair {:.2}s hash {:.2}s archive {:.2}s | front {}\n",
                run.timeout,
                run.seed,
                first,
                phases,
                failures,
                top_rejections,
                telemetry.unique_proposal_hashes,
                timing.static_fold_ns as f64 / 1e9,
                timing.static_fold_calls,
                timing.static_score_ns as f64 / 1e9,
                timing.static_score_calls,
                timing.rotation_fold_ns as f64 / 1e9,
                timing.rotation_fold_calls,
                timing.rotation_score_ns as f64 / 1e9,
                timing.rotation_score_calls,
                timing.fast_score_ns as f64 / 1e9,
                timing.fast_score_calls,
                telemetry.mutation_wall_time.as_secs_f64(),
                telemetry.legality_repair_wall_time.as_secs_f64(),
                telemetry.hashing_wall_time.as_secs_f64(),
                telemetry.archive_wall_time.as_secs_f64(),
                telemetry.front_improvements.len(),
            ));
            let gates = telemetry.restart_gate_rejections;
            out.push_str(&format!(
                "    restart-final-gates constraint={} validator={} policy={}\n",
                gates.constraint_infeasible, gates.validator_invalid, gates.policy_invalid
            ));
        }
    }
    out
}

/// Return the exact optimize domains for one of the four user-facing scopes.
/// Scope 4 deliberately selects devotions instead of the scope-3 gear domain.
fn optimize_scope_subsystems(scope: u8) -> BTreeSet<gd_model::build_policy::Subsystem> {
    use gd_model::build_policy::Subsystem;

    match scope {
        1 => BTreeSet::from([Subsystem::Components, Subsystem::Augments]),
        2 => BTreeSet::from([
            Subsystem::Components,
            Subsystem::Augments,
            Subsystem::Attributes,
        ]),
        3 => BTreeSet::from([
            Subsystem::Components,
            Subsystem::Augments,
            Subsystem::Attributes,
            Subsystem::Gear,
        ]),
        4 => BTreeSet::from([
            Subsystem::Components,
            Subsystem::Augments,
            Subsystem::Attributes,
            Subsystem::Devotions,
        ]),
        _ => unreachable!("optimize scope is validated before domain selection"),
    }
}

/// Scope 3's gear domain is limited to the two rings and medal. Every other
/// scope keeps every gear base and affix frozen to the input build.
fn optimize_scope_free_gear_slots(scope: u8) -> BTreeSet<gd_model::items::Slot> {
    if scope == 3 {
        BTreeSet::from([
            gd_model::items::Slot::Ring1,
            gd_model::items::Slot::Ring2,
            gd_model::items::Slot::Medal,
        ])
    } else {
        BTreeSet::new()
    }
}

fn optimize_scope_user_policy(
    scope: u8,
    baseline: &gd_model::build_spec::Build,
) -> gd_model::build_policy::UserPolicy {
    use gd_model::build_policy::{SlotBaseState, SlotGearPolicy, Subsystem, subsystem_preset};

    // subsystem_preset treats a selected Gear domain as all gear being free.
    // Scope 3 is the only scope that selects Gear, so remove it while building
    // the frozen preset and then free its explicitly bounded slots below.
    let mut selected = optimize_scope_subsystems(scope);
    selected.remove(&Subsystem::Gear);
    let mut policy = subsystem_preset(&selected, baseline);
    for slot in optimize_scope_free_gear_slots(scope) {
        policy.gear.slots.insert(
            slot.name().to_string(),
            SlotGearPolicy {
                base: SlotBaseState::Free,
                required: None,
                ..Default::default()
            },
        );
    }
    policy
}

fn optimize_scope_label(scope: u8) -> &'static str {
    match scope {
        1 => "addons",
        2 => "addons+attributes",
        3 => "addons+attributes+ring1/ring2/medal-gear",
        4 => "addons+attributes+devotions",
        _ => unreachable!("optimize scope is validated before labeling"),
    }
}

/// `optimize`: fix the spec's build except for the domains selected by
/// `--scope`; skills, mastery, and rotation remain fixed. The spec's roll
/// seeds are honored under the imported roll mode; the report names the mode
/// it used.
#[allow(clippy::too_many_arguments)]
fn optimize(
    game_dir: &std::path::Path,
    spec_path: &std::path::Path,
    seconds: u64,
    save: Option<&std::path::Path>,
    roll_mode_flag: Option<&str>,
    difficulty: &str,
    enemy_da: f32,
    enemy_armor: f32,
    enemy_absorption: f32,
    enemy_resists: Option<&str>,
    min_resist: f32,
    objective_name: &str,
    scope: u8,
    replacements_only: bool,
    trace_path: Option<&std::path::Path>,
) -> Result<()> {
    use gd_search::search::{AddonKind, Objective, SearchConfig, SearchEngine};

    if seconds == 0 {
        bail!("optimize budget must be at least one second");
    }
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    // Roll mode: the explicit flag wins; without it a seeded spec evaluates
    // under `imported` (the user's real rolls), everything else nominal.
    let roll_mode = match roll_mode_flag {
        Some(m) => parse_roll_mode(Some(m))?,
        None => {
            if spec
                .get("rolls")
                .and_then(|v| v.as_object())
                .is_some_and(|r| !r.is_empty())
            {
                gd_model::rolls::RollMode::Imported
            } else {
                gd_model::rolls::RollMode::Nominal
            }
        }
    };
    let mut er = [0.0; gd_model::damage::N_TYPES];
    if let Some(s) = enemy_resists {
        let vals: Vec<f32> = s
            .split(',')
            .map(|v| {
                v.trim()
                    .parse::<f32>()
                    .with_context(|| format!("invalid enemy resist {v:?}"))
            })
            .collect::<Result<_>>()?;
        if vals.len() != er.len() {
            bail!(
                "--enemy-resists requires exactly {} comma-separated values, got {}",
                er.len(),
                vals.len()
            );
        }
        er.copy_from_slice(&vals);
    }
    let target = make_target(er, enemy_da, enemy_armor, enemy_absorption, false)?;
    let difficulty = match difficulty.to_ascii_lowercase().as_str() {
        "normal" => gd_evaluator::quality::Difficulty::Normal,
        "elite" => gd_evaluator::quality::Difficulty::Elite,
        "ultimate" => gd_evaluator::quality::Difficulty::Ultimate,
        "ascendant" => gd_evaluator::quality::Difficulty::Ascendant,
        _ => bail!("difficulty must be normal, elite, ultimate, or ascendant"),
    };
    let objective = match objective_name.to_ascii_lowercase().as_str() {
        "dps" => Objective::Dps,
        "survival" => Objective::Survival(gd_survival::SurvivalConfig {
            difficulty,
            ..gd_survival::SurvivalConfig::default()
        }),
        _ => bail!("--objective must be dps or survival (got {objective_name:?})"),
    };
    let mut constraints = gd_evaluator::quality::BuildConstraints::ascendant();
    constraints.difficulty = difficulty;
    constraints.min_resists = [0.0; gd_model::damage::N_TYPES];
    for &t in &gd_model::charsheet::CONSTRAINT_RESISTS {
        constraints.min_resists[t as usize] = min_resist;
    }
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let (build, spec_main, _spec_target, _char_cfg) =
        parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)?;
    let main_skill = build.main_skill.clone().or(spec_main);
    if !(1..=4).contains(&scope) {
        bail!("--scope must be 1, 2, 3, or 4");
    }
    use gd_model::build_policy::{PolicyCompile, compile};
    let policy_trees: Vec<_> = trees
        .iter()
        .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
        .cloned()
        .collect();
    let phase_selected = optimize_scope_subsystems(scope);
    let user_policy = optimize_scope_user_policy(scope, &build);
    let policy = compile(
        &user_policy,
        &PolicyCompile {
            baseline: Some(&build),
            trees: &policy_trees,
            items: &items,
            devotions: &devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("invalid optimize scope policy: {error}"))?;
    if main_skill.is_none() {
        eprintln!(
            "warning: the spec carries no main skill; dps evaluates to 0 (patch \"main_skill\" into the spec or re-import with --main-skill)"
        );
    }
    let context = SessionContext {
        target,
        ..SessionContext::default()
    };
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    let (baseline_result, assumptions, evaluator) = {
        let mut session = EvaluationSession::new(&mut runtime, build.clone(), context, None)
            .map_err(anyhow::Error::msg)?;
        let baseline_result = session.evaluate().map_err(anyhow::Error::msg)?;
        let assumptions = session.assumptions();
        let evaluator = session.runtime().fork_evaluator();
        (baseline_result, assumptions, evaluator)
    };
    // Survival's tie-break DPS is evaluated against the scenario ensemble's
    // outgoing target, so derive the same baseline used by SearchEngine.
    let objective_baseline_dps = if objective_name.eq_ignore_ascii_case("survival") {
        let char_cfg = gd_model::charsheet::CharConfig::from_allocations(
            build.level,
            build.attributes,
            build.mastery,
        );
        let survival_cfg = gd_survival::SurvivalConfig {
            difficulty,
            ..gd_survival::SurvivalConfig::default()
        };
        gd_survival::survival_primary_result(
            &evaluator,
            &build,
            main_skill.as_deref(),
            &char_cfg,
            &survival_cfg,
            None,
        )
        .dps_total()
    } else {
        baseline_result.dps_total()
    };
    let cfg = SearchConfig {
        classes: build.classes,
        main_skill: main_skill.clone(),
        budget_evals: None,
        objective,
        baseline: gd_search::search::Baseline::default(),
        constraints,
        level: 100,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: 1.0,
        enemy_pack_radius: 6.0,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(seconds),
        top_n: 1,
        seed: 42,
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: None,
        execution_profiles: Vec::new(),
        execution_aggregation: None,
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: gd_search::alns::SearchMode::Optimize,
        kernel_repair: None,
        archive: None,
        frontier_schema: None,
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: Some(build.clone()),
        initial_candidate: None,
        preserve_initial_build: roll_mode == gd_model::rolls::RollMode::Imported,
        init_budget_seconds: None,
        locked_items: Vec::new(),
        item_pool: None,
        policy: Some(policy),
        improve_subsystems: Some(phase_selected.into_iter().collect()),
        optimize_replacements_only: replacements_only,
        search_source: gd_search::search::SearchSource::Hypothetical,
    };
    let mut engine = SearchEngine::try_new(evaluator, cfg).map_err(anyhow::Error::msg)?;
    print!(
        "{}",
        render_session_result_assumptions(
            &assumptions,
            &engine.ev,
            &build,
            main_skill.as_deref(),
            &baseline_result,
        )
    );
    println!(
        "optimize {} (scope {}: {}; skills/mastery/rotation fixed) budget {}s",
        spec_path.display(),
        scope,
        optimize_scope_label(scope),
        seconds
    );
    println!(
        "slot rolls reconstructed: {}",
        engine.ev.imported_slot_rolls.len()
    );
    println!(
        "constraints: {:?}, effective resists >= {:.0}",
        engine.cfg.constraints.difficulty, min_resist
    );
    let outcome = engine.run(&items);
    if let Some(reason) = &outcome.rejection {
        bail!("optimize rejected the imported build: {reason}");
    }
    let Some(report) = &outcome.optimize else {
        bail!("optimize mode produced no report");
    };
    if (report.baseline_dps - objective_baseline_dps).abs() > 1e-3 {
        bail!(
            "session/optimize baseline disagreement: {} vs {}",
            objective_baseline_dps,
            report.baseline_dps
        );
    }
    let (_, final_build_raw, result) = &outcome.builds[0];
    // Search evaluation normalizes imported seeds per candidate. Apply the
    // same normalization to the returned build before reporting or saving so
    // changed gear cannot carry stale slot seeds into the next run.
    let final_build = engine.normalize_build_for_evaluation(final_build_raw);
    let final_survival = outcome.survival_scores.first().cloned().flatten();
    for (slot, path) in &report.unresolved_gear {
        eprintln!(
            "warning: spec gear {path:?} in slot {} does not resolve in the item db — left unequipped",
            slot.name()
        );
    }
    let out = gd_search::search::EvalOutcome {
        status: gd_search::search::EvaluationStatus::Valid,
        result: result.clone(),
        static_dps: None,
        ensemble: None,
        execution_aggregate: None,
        execution_floor_deficit: None,
        survival: final_survival,
        farm: None,
        hash: None,
        lock_violations: Vec::new(),
    };
    let cr = engine.constraint_report(&out);
    println!(
        "\n== before ==\ndps {:.0}  constraint violations {}  (spec as imported)",
        report.baseline_dps, report.baseline_violations
    );
    println!(
        "== after ==\ndps {:.0}  ({:+.0} vs before)",
        report.final_dps,
        report.final_dps - report.baseline_dps
    );
    println!(
        "done in {:.1}s, {} evals",
        outcome.elapsed.as_secs_f64(),
        outcome.evals
    );
    let gear_scope = if scope == 3 {
        "Ring1/Ring2/Medal bases and affixes mutable; other gear bases/affixes frozen"
    } else {
        "all gear bases/affixes frozen from the spec"
    };
    println!(
        "build_viable: {}  constraint_violations: {}  skills {}  devotions {}  gear slots {} ({})",
        cr.feasible,
        cr.violation_count,
        final_build.skills.points.len(),
        final_build.devotions.constellations.len() + final_build.devotions.stars.len(),
        final_build.gear.items.len(),
        gear_scope,
    );
    let effective: Vec<String> = gd_model::charsheet::CONSTRAINT_RESISTS
        .iter()
        .map(|&t| {
            format!(
                "{} {:.0}%",
                gd_model::damage::TYPE_NAMES[t as usize],
                cr.effective_resists[t as usize]
            )
        })
        .collect();
    println!("effective_resists: {}", effective.join(", "));
    if report.changes.is_empty() {
        println!("== addon changes ==\nnone: no addon changes were accepted");
    } else {
        println!("== addon changes ==");
        for change in &report.changes {
            let before = change
                .before
                .as_deref()
                .map(|p| addon_name(&items, p))
                .unwrap_or_else(|| "(none)".to_string());
            let after = change
                .after
                .as_deref()
                .map(|p| addon_name(&items, p))
                .unwrap_or_else(|| "(none)".to_string());
            let delta = if change.restored_dps.is_finite() {
                format!("{:+.0}", change.final_dps - change.restored_dps)
            } else {
                "n/a".to_string()
            };
            println!(
                "  {:<10} {:<10} {} -> {}  (dps {})",
                change.slot.name(),
                match change.kind {
                    AddonKind::Component => "component",
                    AddonKind::Augment => "augment",
                    AddonKind::RelicBonus => "relic bonus",
                },
                before,
                after,
                delta
            );
        }
    }
    if let Some(path) = save {
        let mut out_spec = spec;
        let generated = gd_search::archive::build_spec_json(&final_build, &target);
        let Some(generated_obj) = generated.as_object() else {
            bail!("cannot save: optimized candidate did not produce a build spec")
        };
        let Some(out_obj) = out_spec.as_object_mut() else {
            bail!("cannot save: input spec is not an object")
        };
        // Replace the complete build payload. This keeps attrs, skills,
        // devotions, every gear base/affix/addon, and relic bonus in sync with
        // the accepted candidate instead of patching only addon deltas.
        for key in [
            "level",
            "classes",
            "mastery",
            "attributes",
            "skills",
            "devotions",
            "devotion_stars",
            "devotion_points_spent",
            "gear",
            "main_skill",
        ] {
            if let Some(value) = generated_obj.get(key) {
                out_obj.insert(key.to_string(), value.clone());
            }
        }
        if final_build.rolls.is_empty() {
            out_obj.remove("rolls");
        } else {
            out_obj.insert(
                "rolls".to_string(),
                serde_json::to_value(&final_build.rolls).expect("roll seeds serialize"),
            );
        }
        std::fs::write(path, serde_json::to_string_pretty(&out_spec)?)?;
        println!("saved optimized spec to {}", path.display());
        println!("verify: gdmm build {}", path.display());
    }
    if let Some(path) = trace_path {
        std::fs::write(path, serde_json::to_string_pretty(&report.trace)?)?;
        println!("saved optimize trace to {}", path.display());
    }
    Ok(())
}

/// Run the C1 baseline-relative improve workflow.
#[allow(clippy::too_many_arguments)]
fn improve(
    game_dir: &std::path::Path,
    spec_path: &std::path::Path,
    seconds: u64,
    top: usize,
    only: Option<&str>,
    save: Option<&std::path::Path>,
    archive_path: Option<&std::path::Path>,
    execution_profile: Option<&str>,
    frontier_axis: &[String],
    change_cost: &[String],
    no_proc_credit: bool,
    single_objective: bool,
    encounter: Option<&str>,
    survival_floor: &[String],
    minimum_dps_percent: Option<f32>,
    portfolio_candidate_evals: Option<u64>,
    item_pool_path: Option<&std::path::Path>,
) -> Result<()> {
    // Product default: improve searches the practical execution profile.
    // Test seams can still pass an explicit profile or exercise legacy
    // static behavior through `run_improve_with_profile` directly.
    let execution_profile = effective_improve_execution_profile(execution_profile);
    let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    if single_objective
        && (encounter.is_some()
            || !survival_floor.is_empty()
            || minimum_dps_percent.is_some()
            || portfolio_candidate_evals.is_some())
    {
        bail!(
            "--encounter, --survival-floor, --practical-dps-floor, and --portfolio-candidate-evals require portfolio improve; remove --single-objective"
        );
    }
    let model = load_model(game_dir)?;
    if !single_objective {
        let run = run_tradeoff_improve(
            raw,
            model,
            seconds,
            top,
            only,
            save,
            archive_path,
            execution_profile,
            frontier_axis,
            change_cost,
            encounter,
            survival_floor,
            minimum_dps_percent,
            portfolio_candidate_evals,
            no_proc_credit,
            item_pool_path,
        )?;
        print_tradeoff_run(&run, top)?;
        return Ok(());
    }
    let run = run_improve_with_profile(
        raw,
        model,
        ImproveOptions {
            seconds,
            top,
            only,
            save,
            archive_path,
            execution_profile,
            frontier_axis,
            change_cost,
            budget_evals: None,
            no_proc_credit,
            item_pool_path,
        },
    )?;
    print_improve_run(&run, top)?;
    Ok(())
}

fn effective_improve_execution_profile(explicit: Option<&str>) -> Option<&str> {
    explicit.or(Some("practical"))
}

/// One distinct rejection reason in a persisted evidence summary: a stable
/// machine key, how many candidates hit it, and one representative detail
/// string when the rejection carries one. Summaries are capped so cell JSON
/// stays small; full candidate dumps are never written.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub(crate) struct RejectionReasonEntry {
    pub reason: String,
    pub count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Cap on distinct reasons in any persisted rejection summary (most
/// frequent first). Far above the number of real buckets today; guards
/// future reason sources from unbounded cell JSON.
const REJECTION_SUMMARY_CAP: usize = 32;

fn ranked_rejection_entries(mut entries: Vec<RejectionReasonEntry>) -> Vec<RejectionReasonEntry> {
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.count));
    entries.truncate(REJECTION_SUMMARY_CAP);
    entries
}

#[derive(Debug, Default)]
struct RejectionCounts {
    dominated: usize,
    baseline_cell: usize,
    primary_regression: usize,
    policy: usize,
    archive: usize,
    /// Candidates dropped because their archive point projection failed.
    /// Persisted in summaries only; deliberately absent from `describe`
    /// so the printed output stays unchanged.
    projection: usize,
    /// First observed detail per dynamic reason (representative, not exhaustive).
    first_policy_detail: Option<String>,
    first_archive_detail: Option<String>,
    first_projection_detail: Option<String>,
}

impl RejectionCounts {
    fn is_empty(&self) -> bool {
        self.dominated == 0
            && self.baseline_cell == 0
            && self.primary_regression == 0
            && self.policy == 0
            && self.archive == 0
    }

    fn push_entry(entries: &mut Vec<RejectionReasonEntry>, entry: RejectionReasonEntry) {
        if entry.count > 0 {
            entries.push(entry);
        }
    }

    fn static_entry(reason: &str, count: usize, explanation: &str) -> RejectionReasonEntry {
        RejectionReasonEntry {
            reason: reason.to_string(),
            count: count as u64,
            detail: Some(explanation.to_string()),
        }
    }

    /// Serialization-ready summary for evidence checkpoints: one entry per
    /// nonzero reason, most frequent first, capped at
    /// `REJECTION_SUMMARY_CAP`. Does not change how reasons print.
    fn summary(&self) -> Vec<RejectionReasonEntry> {
        let mut entries = Vec::new();
        Self::push_entry(
            &mut entries,
            Self::static_entry(
                "dominated",
                self.dominated,
                "candidate's epsilon cell is dominated by the baseline cell",
            ),
        );
        Self::push_entry(
            &mut entries,
            Self::static_entry(
                "primary-regression",
                self.primary_regression,
                "primary metric sits more than one epsilon step below the baseline",
            ),
        );
        Self::push_entry(
            &mut entries,
            Self::static_entry(
                "baseline-cell",
                self.baseline_cell,
                "candidate occupies the baseline epsilon cell",
            ),
        );
        Self::push_entry(
            &mut entries,
            RejectionReasonEntry {
                reason: "policy".to_string(),
                count: self.policy as u64,
                detail: self.first_policy_detail.clone(),
            },
        );
        Self::push_entry(
            &mut entries,
            RejectionReasonEntry {
                reason: "archive".to_string(),
                count: self.archive as u64,
                detail: self.first_archive_detail.clone(),
            },
        );
        Self::push_entry(
            &mut entries,
            RejectionReasonEntry {
                reason: "projection".to_string(),
                count: self.projection as u64,
                detail: self.first_projection_detail.clone(),
            },
        );
        ranked_rejection_entries(entries)
    }

    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.dominated > 0 {
            parts.push(format!("{} dominated by baseline", self.dominated));
        }
        if self.primary_regression > 0 {
            parts.push(format!(
                "{} worse on the primary metric",
                self.primary_regression
            ));
        }
        if self.baseline_cell > 0 {
            parts.push(format!("{} inside the baseline cell", self.baseline_cell));
        }
        if self.policy > 0 {
            parts.push(format!("{} policy-invalid", self.policy));
        }
        if self.archive > 0 {
            parts.push(format!("{} archive-rejected", self.archive));
        }
        parts.join(", ")
    }
}

#[derive(Debug)]
struct ImproveRun {
    front: gd_search::archive::ImprovementFront,
    filtered: usize,
    mixed_roll_warnings: usize,
    rejections: RejectionCounts,
    evals: u64,
    cache_hits: u64,
    cache_requests: u64,
    first_feasible_secs: Option<f32>,
    telemetry: gd_search::search::SearchTelemetry,
    deltas: std::collections::HashMap<u64, gd_search::delta::ActionableDelta>,
    timing: Option<gd_search::archive::FrontTiming>,
}

struct ImproveOptions<'a> {
    seconds: u64,
    top: usize,
    only: Option<&'a str>,
    save: Option<&'a std::path::Path>,
    archive_path: Option<&'a std::path::Path>,
    execution_profile: Option<&'a str>,
    frontier_axis: &'a [String],
    change_cost: &'a [String],
    budget_evals: Option<u64>,
    /// disable the score-path trigger-stream proc credit (scores fall
    /// back to the pre-credit pipeline bit-for-bit).
    no_proc_credit: bool,
    item_pool_path: Option<&'a std::path::Path>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImproveDispatch {
    SkillAllocator,
    DevotionFinalLayout,
    AttributeAllocator,
    AddonScan,
    Ascended,
    Alns,
}

impl ImproveDispatch {
    fn name(self) -> &'static str {
        match self {
            Self::SkillAllocator => "skill-allocator",
            Self::DevotionFinalLayout => "devotion-final-layout",
            Self::AttributeAllocator => "attribute-allocator",
            Self::AddonScan => "addon-scan",
            Self::Ascended => "ascended",
            Self::Alns => "alns",
        }
    }

    fn search_mode(self) -> gd_search::alns::SearchMode {
        match self {
            Self::AddonScan => gd_search::alns::SearchMode::Optimize,
            Self::Ascended => gd_search::alns::SearchMode::Subsystem,
            Self::SkillAllocator | Self::DevotionFinalLayout | Self::AttributeAllocator => {
                gd_search::alns::SearchMode::Subsystem
            }
            Self::Alns => gd_search::alns::SearchMode::Alns,
        }
    }
}

fn choose_improve_dispatch(
    selected: &std::collections::BTreeSet<gd_model::build_policy::Subsystem>,
) -> ImproveDispatch {
    use gd_model::build_policy::Subsystem;
    if selected.len() == 1 {
        return match selected.iter().next().copied().expect("one selector") {
            Subsystem::Skills => ImproveDispatch::SkillAllocator,
            Subsystem::Devotions => ImproveDispatch::DevotionFinalLayout,
            Subsystem::Attributes => ImproveDispatch::AttributeAllocator,
            Subsystem::Components | Subsystem::Augments => ImproveDispatch::AddonScan,
            Subsystem::Ascended => ImproveDispatch::Ascended,
            Subsystem::Gear => ImproveDispatch::Alns,
        };
    }
    if selected.iter().all(|subsystem| {
        matches!(
            subsystem,
            Subsystem::Components | Subsystem::Augments | Subsystem::Ascended
        )
    }) {
        ImproveDispatch::AddonScan
    } else {
        ImproveDispatch::Alns
    }
}

fn choose_only_dispatch(selection: &gd_model::build_policy::OnlySelection) -> ImproveDispatch {
    use gd_model::build_policy::MutablePart;
    if !selection.parts.is_empty() {
        let parts: BTreeSet<_> = selection.parts.keys().copied().collect();
        let addon_selected = selection.subsystems.iter().any(|subsystem| {
            matches!(
                subsystem,
                gd_model::build_policy::Subsystem::Components
                    | gd_model::build_policy::Subsystem::Augments
            )
        });
        if parts.iter().all(|part| *part == MutablePart::Ascended) && !addon_selected {
            return ImproveDispatch::Ascended;
        }
        if parts.iter().all(|part| {
            matches!(
                part,
                MutablePart::Components | MutablePart::Augments | MutablePart::Ascended
            )
        }) {
            return ImproveDispatch::AddonScan;
        }
        if parts.iter().all(|part| *part == MutablePart::Skills) {
            return ImproveDispatch::SkillAllocator;
        }
        if parts.iter().all(|part| *part == MutablePart::Devotions) {
            return ImproveDispatch::DevotionFinalLayout;
        }
        if parts.iter().all(|part| *part == MutablePart::Attributes) {
            return ImproveDispatch::AttributeAllocator;
        }
        return ImproveDispatch::Alns;
    }
    choose_improve_dispatch(&selection.subsystems)
}

fn compose_only_policy(
    raw: &serde_json::Value,
    inline: &gd_model::build_policy::UserPolicy,
    selection: &gd_model::build_policy::OnlySelection,
    baseline: &gd_model::build_spec::Build,
) -> Result<gd_model::build_policy::UserPolicy> {
    use gd_model::build_policy::{MutablePart, SlotBaseState, SlotPartState};
    if selection.parts.is_empty() {
        return compose_subsystem_policy(raw, inline, &selection.subsystems, baseline);
    }
    if let Some(slots) = raw
        .get("policy")
        .and_then(|policy| policy.get("gear"))
        .and_then(|gear| gear.get("slots"))
        .and_then(serde_json::Value::as_object)
    {
        let fields = [
            ("base", MutablePart::Base),
            ("prefix", MutablePart::Prefix),
            ("suffix", MutablePart::Suffix),
            ("ascended", MutablePart::Ascended),
            ("relic_bonus", MutablePart::RelicBonus),
        ];
        for (slot_name, slot_policy) in slots {
            let Some(slot) = gd_model::items::SLOTS
                .iter()
                .copied()
                .find(|slot| slot.name().eq_ignore_ascii_case(slot_name))
            else {
                continue;
            };
            for (field, part) in fields {
                if slot_policy.get(field).and_then(serde_json::Value::as_str) == Some("free")
                    && !selection.has_global_part(part)
                    && !selection.has_part(part, Some(slot))
                {
                    bail!("policy gear {field:?} for {slot_name:?} conflicts with --only");
                }
            }
        }
    }
    let mut policy = compose_subsystem_policy(raw, inline, &selection.subsystems, baseline)?;
    let gear_parts = [
        MutablePart::Base,
        MutablePart::Prefix,
        MutablePart::Suffix,
        MutablePart::Ascended,
        MutablePart::RelicBonus,
    ];
    if gear_parts
        .iter()
        .any(|part| selection.parts.contains_key(part))
    {
        for slot in gd_model::items::SLOTS {
            let slot_policy = policy
                .gear
                .slots
                .entry(slot.name().to_string())
                .or_default();
            if !selection.has_global_part(MutablePart::Base)
                && !selection.has_part(MutablePart::Base, Some(*slot))
            {
                // `Frozen` is a whole-slot freeze in BuildPolicy and also
                // pins addons. Preserve independent component/augment (and
                // relic-bonus) selectors with the narrower base state.
                let components_global = selection.has_global_part(MutablePart::Components);
                let augments_global = selection.has_global_part(MutablePart::Augments);
                let addons_mutable = components_global
                    || augments_global
                    || selection.has_part(MutablePart::Components, Some(*slot))
                    || selection.has_part(MutablePart::Augments, Some(*slot))
                    || selection.has_part(MutablePart::RelicBonus, Some(*slot));
                slot_policy.base = if addons_mutable {
                    SlotBaseState::BaseFrozen
                } else {
                    SlotBaseState::Frozen
                };
            }
            if !selection.has_global_part(MutablePart::Prefix)
                && !selection.has_part(MutablePart::Prefix, Some(*slot))
            {
                slot_policy.prefix = SlotPartState::Frozen;
            }
            if !selection.has_global_part(MutablePart::Suffix)
                && !selection.has_part(MutablePart::Suffix, Some(*slot))
            {
                slot_policy.suffix = SlotPartState::Frozen;
            }
            let ascended_selected = selection.has_global_part(MutablePart::Ascended)
                || selection.has_part(MutablePart::Ascended, Some(*slot));
            if !ascended_selected {
                slot_policy.ascended = SlotPartState::Frozen;
            }
            if !selection.has_global_part(MutablePart::RelicBonus)
                && !selection.has_part(MutablePart::RelicBonus, Some(*slot))
            {
                slot_policy.relic_bonus = SlotPartState::Frozen;
            }
        }
    }
    // BuildPolicy's whole-slot base freeze is deliberately independent from
    // addon policy. Explicitly anchor every omitted addon layer here so a
    // selected base/affix/Ascended layer cannot accidentally reopen it.
    for slot in gd_model::items::SLOTS {
        let components_global = selection.has_global_part(MutablePart::Components);
        let augments_global = selection.has_global_part(MutablePart::Augments);
        if !(components_global || selection.has_part(MutablePart::Components, Some(*slot))) {
            policy.components.frozen.push(slot.name().to_string());
        }
        if !(augments_global || selection.has_part(MutablePart::Augments, Some(*slot))) {
            policy.augments.frozen.push(slot.name().to_string());
        }
    }
    policy.components.frozen.sort();
    policy.components.frozen.dedup();
    policy.augments.frozen.sort();
    policy.augments.frozen.dedup();
    Ok(policy)
}

fn compose_subsystem_policy(
    raw: &serde_json::Value,
    inline: &gd_model::build_policy::UserPolicy,
    selected: &std::collections::BTreeSet<gd_model::build_policy::Subsystem>,
    baseline: &gd_model::build_spec::Build,
) -> Result<gd_model::build_policy::UserPolicy> {
    use gd_model::build_policy::Subsystem;
    let mut preset = gd_model::build_policy::subsystem_preset(selected, baseline);
    let policy_object = raw.get("policy").and_then(serde_json::Value::as_object);
    let domain_selected = |domain: Subsystem| selected.contains(&domain);
    let has_meaningful = |name: &str| {
        policy_object
            .and_then(|object| object.get(name))
            .is_some_and(|value| !value.as_object().is_some_and(serde_json::Map::is_empty))
    };
    for (name, domain) in [
        ("skills", Subsystem::Skills),
        ("devotions", Subsystem::Devotions),
        ("attributes", Subsystem::Attributes),
        ("components", Subsystem::Components),
        ("augments", Subsystem::Augments),
        ("ascended", Subsystem::Ascended),
        ("gear", Subsystem::Gear),
    ] {
        if !domain_selected(domain)
            && !(domain == Subsystem::Gear && domain_selected(Subsystem::Ascended))
            && has_meaningful(name)
        {
            bail!("policy domain {name:?} is frozen by --only; remove it or select {name}");
        }
    }
    if has_meaningful("masteries") {
        bail!("policy domain \"masteries\" is always frozen by --only");
    }
    if has_meaningful("rotation") {
        bail!("policy domain \"rotation\" is always frozen by --only");
    }
    if domain_selected(Subsystem::Skills) {
        preset.skills = inline.skills.clone();
    }
    if domain_selected(Subsystem::Devotions) {
        preset.devotions = inline.devotions.clone();
    }
    if domain_selected(Subsystem::Attributes) {
        preset.attributes = inline.attributes;
    }
    if domain_selected(Subsystem::Components) {
        preset.components = inline.components.clone();
    }
    if domain_selected(Subsystem::Augments) {
        preset.augments = inline.augments.clone();
    }
    if domain_selected(Subsystem::Gear) {
        preset.gear = inline.gear.clone();
    } else if domain_selected(Subsystem::Ascended) {
        for (slot, requested) in &inline.gear.slots {
            if requested.base != gd_model::build_policy::SlotBaseState::Free
                || requested.prefix != gd_model::build_policy::SlotPartState::Free
                || requested.suffix != gd_model::build_policy::SlotPartState::Free
                || requested.relic_bonus != gd_model::build_policy::SlotPartState::Free
                || requested.required.is_some()
            {
                bail!("--only ascended permits only the gear slot's ascended policy");
            }
            if let Some(target) = preset.gear.slots.get_mut(slot) {
                target.ascended = requested.ascended;
            }
        }
    }
    preset.change_budgets = inline.change_budgets.clone();
    Ok(preset)
}

fn resolve_owned_baseline_candidate(
    build: &gd_model::build_spec::Build,
    source_items: &[gd_model::inventory::OwnedItemInstance],
    source_fingerprints: &std::collections::BTreeMap<String, String>,
) -> Result<gd_model::build_spec::CandidateBuild> {
    let mut selected_rows = std::collections::BTreeMap::new();
    let mut used_instance_ids = std::collections::BTreeSet::new();
    for (slot, base) in &build.gear.items {
        let matches_layer = |actual: &str, expected: Option<&String>| {
            expected.map_or(actual.is_empty(), |expected| expected == actual)
        };
        let row = source_items.iter().find(|row| {
            row.base_record == *base
                && !used_instance_ids.contains(&row.instance_id)
                && build.rolls.get(slot.name()).is_none_or(|rolls| {
                    rolls.item_seed == row.item_seed
                        && rolls.component_seed == row.component_seed
                        && rolls.augment_seed == row.augment_seed
                        && rolls.seed_rerolls == row.seed_rerolls
                        && rolls.affix_rerolls == row.affix_rerolls
                })
                && matches_layer(row.prefix_record.as_str(), build.gear.prefix.get(slot))
                && matches_layer(row.suffix_record.as_str(), build.gear.suffix.get(slot))
                && matches_layer(
                    row.component_record.as_str(),
                    build.gear.component.get(slot),
                )
                && matches_layer(row.augment_record.as_str(), build.gear.augment.get(slot))
                && matches_layer(
                    row.ascended_affix_record.as_str(),
                    build.gear.ascended.get(slot),
                )
                && (*slot != gd_model::items::Slot::Relic
                    || matches_layer(
                        row.relic_completion_bonus_record.as_str(),
                        build.gear.relic_bonus.as_ref(),
                    ))
        });
        let Some(row) = row else {
            bail!(
                "--item-pool has no exact physical baseline row for {} ({})",
                slot.name(),
                base
            );
        };
        used_instance_ids.insert(row.instance_id.clone());
        selected_rows.insert(*slot, row.clone());
    }
    gd_model::build_spec::CandidateBuild::from_owned_complete(
        build.clone(),
        selected_rows,
        source_fingerprints.clone(),
    )
    .map_err(|error| anyhow::anyhow!("invalid owned baseline candidate: {error}"))
}

fn change_cost_weights_from_spec(
    raw: &serde_json::Value,
    overrides: &[String],
) -> Result<gd_model::build_policy::ChangeCostWeights> {
    let mut pairs = Vec::new();
    if raw
        .get("change_cost")
        .is_some_and(|value| !value.is_object())
    {
        bail!("top-level change_cost must be an object");
    }
    if let Some(object) = raw
        .get("change_cost")
        .and_then(serde_json::Value::as_object)
    {
        for (name, value) in object {
            let number = value.as_f64().ok_or_else(|| {
                anyhow::anyhow!("change_cost value for {name:?} must be a number")
            })?;
            pairs.push(format!("{name}={number}"));
        }
    }
    let mut weights =
        gd_model::build_policy::ChangeCostWeights::from_pairs(pairs).map_err(anyhow::Error::msg)?;
    let cli = gd_model::build_policy::ChangeCostWeights::from_pairs(overrides)
        .map_err(anyhow::Error::msg)?;
    // CLI values override the spec. The parser above still rejects duplicate
    // CLI keys and all unknown, negative, NaN, and infinite values.
    for key in overrides {
        let name = key
            .split_once('=')
            .map(|(name, _)| name.trim().to_ascii_lowercase())
            .unwrap_or_default();
        match name.as_str() {
            "gear" => weights.gear_replacement = cli.gear_replacement,
            "component" => weights.component = cli.component,
            "augment" => weights.augment = cli.augment,
            "skill" => weights.skill_point = cli.skill_point,
            "devotion" => weights.devotion_star = cli.devotion_star,
            "button" => weights.new_button = cli.new_button,
            "mastery" => weights.mastery = cli.mastery,
            "attribute" => weights.attribute = cli.attribute,
            "constellation" => weights.constellation = cli.constellation,
            _ => unreachable!("validated by from_pairs"),
        }
    }
    weights.validate().map_err(anyhow::Error::msg)?;
    Ok(weights)
}

fn split_axes(axes: Option<&str>) -> Vec<String> {
    axes.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn frontier_schema_from_args(axes: &[String]) -> Result<gd_search::archive::FrontierSchema> {
    let specs: Vec<String> = if axes.is_empty() {
        vec![
            "practical_dps:500".to_string(),
            "survival:3".to_string(),
            "change_cost:1".to_string(),
        ]
    } else {
        axes.to_vec()
    };
    let mut parsed = Vec::new();
    for spec in specs {
        let (name, epsilon) = spec.split_once(':').ok_or_else(|| {
            anyhow::anyhow!("--axes entries must be metric:epsilon, got {spec:?}")
        })?;
        let metric = gd_search::archive::FrontierMetric::parse(name)
            .ok_or_else(|| anyhow::anyhow!("unknown frontier metric {name:?}"))?;
        let epsilon: f32 = epsilon
            .parse()
            .map_err(|_| anyhow::anyhow!("frontier epsilon for {name:?} must be a number"))?;
        parsed.push(
            gd_search::archive::FrontierAxis::new(metric, metric.maximize(), epsilon)
                .map_err(anyhow::Error::msg)?,
        );
    }
    gd_search::archive::FrontierSchema::new(parsed).map_err(anyhow::Error::msg)
}

/// Execute the post-load improve command logic. Keeping this seam separate
/// from model loading lets the CLI acceptance tests use a strict tiny model.
#[cfg(test)]
fn run_improve(
    raw: serde_json::Value,
    model: LoadedModel,
    seconds: u64,
    top: usize,
    only: Option<&str>,
    save: Option<&std::path::Path>,
    archive_path: Option<&std::path::Path>,
) -> Result<ImproveRun> {
    run_improve_with_profile(
        raw,
        model,
        ImproveOptions {
            seconds,
            top,
            only,
            save,
            archive_path,
            execution_profile: None,
            frontier_axis: &[],
            change_cost: &[],
            budget_evals: None,
            no_proc_credit: false,
            item_pool_path: None,
        },
    )
}

fn run_improve_with_profile(
    raw: serde_json::Value,
    model: LoadedModel,
    options: ImproveOptions<'_>,
) -> Result<ImproveRun> {
    use gd_model::build_policy::{PolicyCompile, UserPolicy, compile, parse_only_selectors};
    use gd_search::archive::{ArchiveConfig, ArchiveEntry, ImprovementFile, ImprovementFront};
    use gd_search::search::{Objective, SearchConfig, SearchEngine};

    let ImproveOptions {
        seconds,
        top,
        only,
        save,
        archive_path,
        execution_profile,
        frontier_axis,
        change_cost,
        budget_evals,
        no_proc_credit,
        item_pool_path,
    } = options;
    if seconds == 0 {
        bail!("improve budget must be at least one second");
    }
    if top == 0 {
        bail!("--top must be at least 1");
    }
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = model;
    let (mut build, _spec_main, target, _char_cfg) =
        parse_build_spec(&raw, &store, &mut vocab, &mut trees, &items, &devotions)?;
    validate_improve_rolls(&raw, &build)?;
    let main_skill = build
        .main_skill
        .clone()
        .ok_or_else(|| anyhow::anyhow!("improve requires a top-level main_skill"))?;

    let devotion_rules = gd_model::devotions::DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let validator = gd_model::validation::BuildValidator::new(&trees, &items, devotion_rules);
    let violations = validator.validate(&build);
    for warning in violations
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Warning)
    {
        eprintln!("warning: {warning}");
    }
    for warning in validator.validate_weapon_swap(secondary_set_present(&raw)) {
        eprintln!("warning: {warning}");
    }
    let errors: Vec<String> = violations
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Error)
        .map(ToString::to_string)
        .collect();
    if !errors.is_empty() {
        bail!("invalid improve baseline:\n  {}", errors.join("\n  "));
    }

    let user_policy: UserPolicy = raw
        .get("policy")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("invalid top-level policy")?
        .unwrap_or_default();
    let selection = only
        .map(parse_only_selectors)
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let dispatch = selection
        .as_ref()
        .map_or(ImproveDispatch::Alns, choose_only_dispatch);
    let selected = selection.as_ref().map(|selection| &selection.subsystems);
    let canonical_selectors = selection
        .as_ref()
        .map(|selection| selection.canonical_selectors());
    let complete_baseline = gd_model::items::SLOTS
        .iter()
        .all(|slot| *slot == gd_model::items::Slot::OffHand || build.gear.items.contains_key(slot));
    let kernel_repair = (matches!(dispatch, ImproveDispatch::Alns) && complete_baseline).then_some(
        gd_search::alns::KernelRepairConfig {
            joint_actions: true,
            joint_selector: Some(gd_search::alns::JointActionSelector::Uniform),
            ..Default::default()
        },
    );
    let user_policy = if let Some(selection) = &selection {
        compose_only_policy(&raw, &user_policy, selection, &build)?
    } else {
        user_policy
    };
    let policy_trees: Vec<_> = trees
        .iter()
        .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
        .cloned()
        .collect();
    let policy = compile(
        &user_policy,
        &PolicyCompile {
            baseline: Some(&build),
            trees: &policy_trees,
            items: &items,
            devotions: &devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("invalid top-level policy: {error}"))?;

    // An owned improve uses the same exact physical source as portfolio
    // improve. Resolve it before constructing the engine so its baseline row
    // identity, rolls, and all mutable layers remain attached to the search.
    let (item_pool, search_source, mut initial_candidate) = match item_pool_path {
        None => (None, gd_search::search::SearchSource::Hypothetical, None),
        Some(path) => {
            let pool_raw = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read --item-pool {}", path.display()))?;
            let physical = gd_search::item_pool::resolve_physical_pool(&pool_raw, &items)
                .map_err(anyhow::Error::msg)?;
            if physical.source_fingerprints.is_empty()
                || physical.items.iter().any(|item| !item.is_exact_physical())
            {
                bail!(
                    "--item-pool requires exact physical rows with source fingerprints; use a GDIA or inventory envelope"
                );
            }
            if !physical.unresolved.is_empty() {
                bail!(
                    "--item-pool contains {} unresolved owned row(s); refusing a partial source",
                    physical.unresolved.len()
                );
            }
            let paths: std::collections::HashSet<_> = physical
                .items
                .iter()
                .map(|item| item.base_record.clone())
                .collect();
            if paths.is_empty() {
                bail!("--item-pool resolves to zero owned base records; refusing empty pool");
            }
            let initial_candidate = resolve_owned_baseline_candidate(
                &build,
                &physical.items,
                &physical.source_fingerprints,
            )?;
            println!(
                "item pool {}: {} entries, {} owned base records resolved",
                path.display(),
                physical.entries,
                physical.resolved
            );
            (
                Some(paths),
                gd_search::search::SearchSource::Owned {
                    items: physical.items,
                    source_fingerprints: physical.source_fingerprints,
                },
                Some(initial_candidate),
            )
        }
    };

    // The exact owned row is authoritative even when the input spec omitted
    // its roll table. Materialize those seeds before the session baseline,
    // comparisons, and SearchConfig are constructed.
    if let Some(candidate) = initial_candidate.as_mut() {
        build.rolls = candidate.roll_seeds();
        candidate.build = build.clone();
    }
    let roll_mode = if matches!(
        &search_source,
        gd_search::search::SearchSource::Owned { .. }
    ) || !build.rolls.is_empty()
    {
        gd_model::rolls::RollMode::Imported
    } else {
        gd_model::rolls::RollMode::Nominal
    };
    if roll_mode == gd_model::rolls::RollMode::Nominal
        && !build.gear.items.is_empty()
        && raw
            .get("rolls")
            .and_then(serde_json::Value::as_object)
            .is_none_or(|rolls| rolls.is_empty())
    {
        eprintln!(
            "warning: improve spec has no imported roll seeds; nominal values apply to equipped gear"
        );
    }
    let archive_config = ArchiveConfig::default();
    let effective_profile = execution_profile;
    let rotation = effective_profile
        .map(|name| {
            gd_model::execution::ExecutionProfile::preset(name)
                .ok_or_else(|| anyhow::anyhow!("unknown execution profile {name:?}"))
                .map(gd_rotation::RotationConfig::for_profile)
        })
        .transpose()?;
    let use_product_frontier = effective_profile == Some("practical") || !frontier_axis.is_empty();
    let frontier_schema = use_product_frontier
        .then(|| frontier_schema_from_args(frontier_axis))
        .transpose()?;
    let frontier_cost_weights = use_product_frontier
        .then(|| change_cost_weights_from_spec(&raw, change_cost))
        .transpose()?;
    let search_rotation = rotation.clone();
    let cfg = SearchConfig {
        classes: build.classes,
        main_skill: Some(main_skill.clone()),
        budget_evals,
        objective: Objective::Dps,
        baseline: gd_search::search::Baseline::default(),
        constraints: gd_evaluator::quality::BuildConstraints::default(),
        level: build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(seconds),
        top_n: top,
        seed: 42,
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: search_rotation.clone(),
        execution_profiles: effective_profile
            .map(|profile| {
                vec![
                    gd_evaluator::ensemble::ExecutionSpec::preset(profile)
                        .expect("validated improve execution profile"),
                ]
            })
            .unwrap_or_default(),
        execution_aggregation: effective_profile
            .map(|_| gd_evaluator::ensemble::Aggregation::WeightedAverage),
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: dispatch.search_mode(),
        // Complete constrained improve uses the accepted compatible-action
        // controller. Partial fixtures keep the legacy completion path.
        kernel_repair,
        archive: Some(archive_config.clone()),
        frontier_schema,
        frontier_cost_weights: frontier_cost_weights.clone(),
        frontier_baseline: use_product_frontier.then_some(build.clone()),
        diverse: None,
        initial_build: Some(build.clone()),
        initial_candidate,
        preserve_initial_build: true,
        init_budget_seconds: Some((seconds as f64 * 0.2).min(60.0)),
        locked_items: Vec::new(),
        item_pool,
        search_source,
        policy: Some(policy.clone()),
        improve_subsystems: selected.as_ref().map(|set| set.iter().copied().collect()),
        optimize_replacements_only: false,
    };
    cfg.validate_frontier().map_err(anyhow::Error::msg)?;
    // Keep the exact SearchEngine projection path for front points. The
    // session owns semantic evaluation and improve delegation; the
    // operation continues to own configured frontier schemas and weights.
    let projection_cfg = projection_search_config(&cfg)?;
    let context = gd_session::SessionContext {
        target,
        rotation: search_rotation.clone(),
        execution_profiles: cfg.execution_profiles.clone(),
        execution_aggregation: cfg.execution_aggregation,
        execution_primary_target: cfg.execution_primary_target.clone(),
        execution_primary: cfg.execution_primary.clone(),
        execution_floor: cfg.execution_floor,
        ..Default::default()
    };
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    runtime.set_proc_credit_enabled(!no_proc_credit);
    // The session owns the improve operation boundary. Front/archive state
    // remains below this point in the CLI, exactly as before.
    let (baseline_result, outcome, telemetry, assumptions) = {
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            context.clone(),
            Some(policy.clone()),
        )
        .map_err(anyhow::Error::msg)?;
        let baseline_result = session.evaluate().map_err(anyhow::Error::msg)?;
        let assumptions = session.assumptions();
        let outcome = session
            .improve_with_options(cfg, gd_session::ImproveOptions::default())
            .map_err(anyhow::Error::msg)?;
        let mut telemetry = session
            .last_improve_telemetry()
            .cloned()
            .unwrap_or_default();
        telemetry.dispatch_path = Some(dispatch.name().to_string());
        (baseline_result, outcome, telemetry, assumptions)
    };
    print!(
        "{}",
        render_session_result_assumptions(
            &assumptions,
            runtime.evaluator(),
            &build,
            Some(main_skill.as_str()),
            &baseline_result,
        )
    );
    let projection_engine = SearchEngine::try_new(runtime.fork_evaluator(), projection_cfg)
        .map_err(anyhow::Error::msg)?;
    let build = projection_engine.normalize_build_for_evaluation(&build);
    let baseline_outcome = projection_engine.evaluate_once(&build);
    let baseline_point = projection_engine
        .archive_point_for_build(&build, &baseline_outcome)
        .map_err(anyhow::Error::msg)?;
    let baseline_hash = baseline_outcome
        .hash
        .unwrap_or_else(|| projection_engine.ev.build_hash(&build));
    let baseline_entry = ArchiveEntry {
        hash: baseline_hash,
        build: build.clone(),
        point: baseline_point,
    };
    let mut front = ImprovementFront::new(archive_config, baseline_entry);
    // C3 practical DPS is a post-search diagnostic. It must be available
    // even when the search used static or another execution profile.
    let practical_rotation = gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset("practical").unwrap(),
    );
    let mut filtered = 0usize;
    let mut mixed_roll_warnings = 0usize;
    let mut deltas = std::collections::HashMap::new();
    let found_at = outcome.found_at.clone();
    let total_elapsed = outcome.elapsed;
    let mut stamps: std::collections::BTreeMap<u64, std::time::Duration> = Default::default();
    let mut rejections = RejectionCounts::default();
    let candidate_sources = outcome.candidate_builds.clone();
    let mut archive_entries = outcome.archive;
    let mut needs_projection = false;
    // Optimize mode has a narrow addon result and does not populate the
    // general archive. Convert its final build into the C1 front here.
    if archive_entries.is_empty() {
        needs_projection = true;
        archive_entries = outcome
            .builds
            .into_iter()
            .map(|(_, candidate, _)| ArchiveEntry {
                hash: 0,
                build: candidate,
                point: baseline_point.clone(),
            })
            .collect();
    }
    let candidate_builds: Vec<_> = archive_entries
        .iter()
        .map(|entry| {
            let build = projection_engine.normalize_build_for_evaluation(&entry.build);
            candidate_sources
                .get(&entry.hash)
                .map(|source| materialize_owned_candidate(source, build.clone()))
                .transpose()
                .map(|candidate| candidate.map_or(build, |candidate| candidate.build))
        })
        .collect::<Result<_, _>>()
        .map_err(anyhow::Error::msg)?;
    // Measure the existing post-search practical profile through a second
    // session context. This keeps the profile explicit while leaving the
    // search operation and front ownership outside the session.
    let practical_context = gd_session::SessionContext {
        target,
        rotation: Some(practical_rotation.clone()),
        ..Default::default()
    };
    let practical_pairs = {
        let mut practical_session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            practical_context,
            Some(policy.clone()),
        )
        .map_err(anyhow::Error::msg)?;
        let practical_baseline = practical_session
            .evaluate()
            .map_err(anyhow::Error::msg)?
            .dps_total();
        let mut pairs = std::collections::HashMap::new();
        for candidate in &candidate_builds {
            let hash = projection_engine.ev.build_hash(candidate);
            let name = format!("practical-{hash}");
            let comparison = practical_session
                .compare_named(name, candidate.clone())
                .map_err(anyhow::Error::msg)?
                .candidate
                .clone();
            pairs.insert(
                hash,
                gd_search::delta::PracticalDpsPair {
                    current: practical_baseline,
                    candidate: comparison.dps_total(),
                },
            );
        }
        pairs
    };
    let mut comparison_session =
        EvaluationSession::new(&mut runtime, build.clone(), context, Some(policy.clone()))
            .map_err(anyhow::Error::msg)?;
    for entry in archive_entries {
        let normalized = projection_engine.normalize_build_for_evaluation(&entry.build);
        let candidate_sidecar = candidate_sources
            .get(&entry.hash)
            .map(|source| materialize_owned_candidate(source, normalized.clone()))
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let candidate_sidecar = candidate_sidecar
            .unwrap_or_else(|| gd_model::build_spec::CandidateBuild::new(normalized.clone()));
        let candidate = candidate_sidecar.build.clone();
        let report = policy.validate(&candidate, &items, &trees, &devotions.constellations);
        if !report.is_ok() {
            filtered += 1;
            rejections.policy += 1;
            if rejections.first_policy_detail.is_none() {
                rejections.first_policy_detail = Some(
                    report
                        .violations
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "),
                );
            }
            continue;
        }
        let changed_roll_slots = changed_roll_slots(&build, &candidate);
        if !candidate_sidecar.is_owned() && !changed_roll_slots.is_empty() {
            mixed_roll_warnings += 1;
            eprintln!(
                "warning: {}",
                mixed_roll_warning(&changed_roll_slots, candidate.rolls.len())
            );
        }
        // Re-evaluate through the session before insertion. This keeps the
        // build, hash, point, and comparison from using different contexts.
        let hash = if candidate_sidecar.is_owned() {
            entry.hash
        } else {
            projection_engine.ev.build_hash(&candidate)
        };
        let name = format!("improve-{hash}");
        let practical = practical_pairs.get(&hash).copied();
        let comparison = comparison_session
            .compare_named_with_practical(name, candidate.clone(), practical)
            .map_err(anyhow::Error::msg)?
            .clone();
        let candidate_point = if !needs_projection && candidate == entry.build {
            entry.point
        } else {
            let projection_outcome = projection_engine.evaluate_once(&candidate);
            projection_engine
                .archive_point_for_build(&candidate, &projection_outcome)
                .map_err(anyhow::Error::msg)?
        };
        let entry = ArchiveEntry {
            hash,
            build: candidate.clone(),
            point: candidate_point,
        };
        let delta = comparison.delta;
        let hash = entry.hash;
        match if candidate_sidecar.is_owned() {
            front.insert_candidate(hash, candidate_sidecar, candidate_point)
        } else {
            front.insert(entry)
        } {
            Err(gd_search::archive::ImprovementRejection::BaselineDominated) => {
                filtered += 1;
                rejections.dominated += 1;
            }
            Err(gd_search::archive::ImprovementRejection::PrimaryRegression) => {
                filtered += 1;
                rejections.primary_regression += 1;
            }
            Err(gd_search::archive::ImprovementRejection::BaselineCell) => {
                filtered += 1;
                rejections.baseline_cell += 1;
            }
            Err(rejection) => {
                filtered += 1;
                rejections.archive += 1;
                if rejections.first_archive_detail.is_none() {
                    // Representative only: the first post-baseline rejection
                    // in its Debug form (BaselineDuplicate, Archive(..), ...).
                    rejections.first_archive_detail = Some(format!("{rejection:?}"));
                }
            }
            Ok(()) => {
                // Candidates produced without a stamp (addon-scan and
                // optimize paths) were present at run end; their discovery
                // time is the total run time.
                let stamp = found_at.get(&hash).copied().unwrap_or(total_elapsed);
                stamps.insert(hash, stamp);
                deltas.insert(hash, delta);
            }
        }
    }

    let candidates = front.ordered_candidates();
    let timing = candidates.first().and_then(|best| {
        let best_found = *stamps.get(&best.hash)?;
        let first = stamps.values().copied().min()?;
        Some(gd_search::archive::FrontTiming {
            first_improvement_secs: first.as_secs_f32(),
            best_found_secs: best_found.as_secs_f32(),
        })
    });
    if let (Some(path), Some(candidate)) = (save, candidates.first())
        && let Some(delta) = deltas.get_mut(&candidate.hash)
    {
        delta.set_saved_explain_path(path);
    }

    if let Some(path) = save {
        if let Some(candidate) = candidates.first() {
            let mut output = raw.clone();
            apply_candidate_to_spec(&mut output, &candidate.build, &target);
            apply_improve_metadata(
                &mut output,
                selected,
                canonical_selectors.as_deref(),
                candidates.first().and_then(|entry| deltas.get(&entry.hash)),
                effective_profile,
            );
            std::fs::write(path, serde_json::to_string_pretty(&output)?)?;
            println!("saved improvement to {}", path.display());
        } else {
            let mut output = raw.clone();
            apply_candidate_to_spec(&mut output, &build, &target);
            apply_improve_metadata(
                &mut output,
                selected,
                canonical_selectors.as_deref(),
                None,
                effective_profile,
            );
            std::fs::write(path, serde_json::to_string_pretty(&output)?)?;
            println!(
                "no improvement exists; saved the unchanged baseline to {}",
                path.display()
            );
        }
    }
    if let Some(path) = archive_path {
        let preset = selected.as_ref().map(|set| {
            gd_model::build_policy::Subsystem::ALL
                .iter()
                .filter(|subsystem| set.contains(subsystem))
                .map(|subsystem| subsystem.name().to_string())
                .collect()
        });
        let mut file = ImprovementFile::from_front_with_deltas_and_weights(
            &front,
            &target,
            today_string(),
            preset,
            raw.get("source").cloned(),
            raw.get("policy").cloned(),
            &deltas,
            frontier_cost_weights.clone(),
        );
        file.timing = timing;
        gd_search::durable_io::write_json_pretty(path, &file).map_err(anyhow::Error::msg)?;
        println!("wrote improvement front to {}", path.display());
    }
    Ok(ImproveRun {
        front,
        filtered,
        mixed_roll_warnings,
        rejections,
        evals: outcome.evals,
        cache_hits: outcome.cache_stats.total_hits(),
        cache_requests: outcome.cache_stats.total_requests(),
        first_feasible_secs: outcome.first_feasible.map(|d| d.as_secs_f32()),
        telemetry,
        deltas,
        timing,
    })
}

#[derive(Debug)]
struct TradeoffRun {
    front: gd_search::archive::ImprovementFront,
    deltas: std::collections::HashMap<u64, gd_search::delta::ActionableDelta>,
    diagnostics: std::collections::BTreeMap<String, std::collections::BTreeMap<String, f32>>,
    selected: Vec<(String, gd_search::archive::ArchiveEntry)>,
    encounter: String,
}

fn tradeoff_survival_config(
    encounter: &str,
    floors: &[String],
    difficulty: gd_evaluator::quality::Difficulty,
) -> Result<gd_survival::SurvivalConfig> {
    let mut config = make_survival("primary", Some(encounter), None, None, floors)?;
    config.difficulty = difficulty;
    Ok(config)
}

fn practical_dps(point: &gd_search::archive::ArchivePoint) -> f32 {
    point
        .frontier
        .and_then(|projection| {
            projection
                .schema
                .axes()
                .iter()
                .position(|axis| axis.metric == gd_search::archive::FrontierMetric::PracticalDps)
                .map(|index| projection.values[index])
        })
        .unwrap_or_else(|| point.dps())
}

fn tradeoff_dps_floor(
    baseline: &gd_search::archive::ArchivePoint,
    minimum_percent: Option<f32>,
) -> Option<f32> {
    minimum_percent.map(|percent| practical_dps(baseline) * (percent / 100.0))
}

/// Run the product's fixed five-preference improve portfolio. The search
/// archive is shared across chains; baseline-relative admission and the
/// diagnostic re-evaluation remain operation-owned here.
#[allow(clippy::too_many_arguments)]
fn run_tradeoff_improve(
    raw: serde_json::Value,
    model: LoadedModel,
    seconds: u64,
    top: usize,
    only: Option<&str>,
    save: Option<&std::path::Path>,
    archive_path: Option<&std::path::Path>,
    execution_profile: Option<&str>,
    frontier_axis: &[String],
    change_cost: &[String],
    encounter: Option<&str>,
    floor_specs: &[String],
    minimum_dps_percent: Option<f32>,
    portfolio_evals: Option<u64>,
    no_proc_credit: bool,
    item_pool_path: Option<&std::path::Path>,
) -> Result<TradeoffRun> {
    use gd_model::build_policy::{PolicyCompile, UserPolicy, compile, parse_only_selectors};
    use gd_search::archive::{
        ArchiveConfig, ArchiveEntry, FrontierAxis, FrontierMetric, FrontierSchema, ImprovementFile,
        ImprovementFront,
    };
    use gd_search::search::{DiverseScalar, Objective, SearchConfig, SearchEngine};

    if seconds == 0 {
        bail!("improve budget must be at least one second");
    }
    if top == 0 {
        bail!("--top must be at least 1");
    }
    if minimum_dps_percent
        .is_some_and(|value| !value.is_finite() || !(0.0..=100.0).contains(&value))
    {
        bail!("--practical-dps-floor must be finite and in 0-100");
    }
    if execution_profile.is_some_and(|profile| profile != "practical") {
        bail!("--portfolio currently requires --execution-profile practical");
    }
    if !frontier_axis.is_empty() {
        bail!("portfolio improve uses fixed axes practical_dps and survival; omit --axes");
    }
    if !change_cost.is_empty() {
        bail!("--change-cost requires --single-objective improve");
    }
    let encounter = encounter.unwrap_or("sustained-boss");
    let difficulty = build_spec_difficulty(&raw)?;
    let survival_config = tradeoff_survival_config(encounter, floor_specs, difficulty)?;
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = model;
    let (build, _spec_main, target, _char_cfg) =
        parse_build_spec(&raw, &store, &mut vocab, &mut trees, &items, &devotions)?;
    validate_improve_rolls(&raw, &build)?;
    let roll_mode = if item_pool_path.is_some() || !build.rolls.is_empty() {
        gd_model::rolls::RollMode::Imported
    } else {
        gd_model::rolls::RollMode::Nominal
    };
    let main_skill = build
        .main_skill
        .clone()
        .ok_or_else(|| anyhow::anyhow!("improve requires a top-level main_skill"))?;

    let devotion_rules = gd_model::devotions::DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let validator = gd_model::validation::BuildValidator::new(&trees, &items, devotion_rules);
    let errors: Vec<String> = validator
        .validate(&build)
        .into_iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Error)
        .map(|v| v.to_string())
        .collect();
    if !errors.is_empty() {
        bail!("invalid improve baseline:\n  {}", errors.join("\n  "));
    }
    let user_policy: UserPolicy = raw
        .get("policy")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("invalid top-level policy")?
        .unwrap_or_default();
    let selection = only
        .map(parse_only_selectors)
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let selected = selection.as_ref().map(|selection| &selection.subsystems);
    let canonical_selectors = selection
        .as_ref()
        .map(|selection| selection.canonical_selectors());
    let user_policy = if let Some(selection) = &selection {
        compose_only_policy(&raw, &user_policy, selection, &build)?
    } else {
        user_policy
    };
    let policy_trees: Vec<_> = trees
        .iter()
        .filter(|tree| tree.id == build.classes[0] || tree.id == build.classes[1])
        .cloned()
        .collect();
    let policy = compile(
        &user_policy,
        &PolicyCompile {
            baseline: Some(&build),
            trees: &policy_trees,
            items: &items,
            devotions: &devotions,
        },
    )
    .map_err(|error| anyhow::anyhow!("invalid top-level policy: {error}"))?;

    let (item_pool, item_pool_identity, search_source) = match item_pool_path {
        None => (
            None,
            serde_json::json!({"paths": [], "entries": 0, "resolved": 0}),
            gd_search::search::SearchSource::Hypothetical,
        ),
        Some(path) => {
            let pool_raw = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read --item-pool {}", path.display()))?;
            let pool_value: serde_json::Value = serde_json::from_str(&pool_raw)
                .with_context(|| format!("bad --item-pool JSON {}", path.display()))?;
            let physical = gd_search::item_pool::resolve_physical_pool(&pool_raw, &items)
                .map_err(anyhow::Error::msg)?;
            let entries = physical.entries;
            let resolved = physical.resolved;
            let unresolved = physical.unresolved.len();
            let source_fingerprints = physical.source_fingerprints.clone();
            let owned_items = physical.items.clone();
            let mut instance_ids: Vec<_> = physical
                .items
                .iter()
                .map(|item| item.instance_id.clone())
                .collect();
            instance_ids.sort();
            if source_fingerprints.is_empty() || unresolved != 0 {
                bail!(
                    "owned search requires complete source fingerprints and zero unresolved inventory rows"
                );
            }
            let paths_set: std::collections::HashSet<_> = physical
                .items
                .iter()
                .map(|item| item.base_record.clone())
                .collect();
            if paths_set.is_empty() {
                bail!("--item-pool resolves to zero owned base records; refusing empty pool");
            }
            let mut paths: Vec<_> = paths_set.iter().cloned().collect();
            paths.sort();
            println!(
                "item pool {}: {} entries, {} owned base records resolved ({} dropped)",
                path.display(),
                entries,
                resolved,
                unresolved
            );
            (
                Some(paths_set),
                serde_json::json!({
                    "path": path,
                    "content_sha256": gd_data::provenance::sha256_hex(pool_raw.as_bytes()),
                    "paths": paths,
                    "entries": entries,
                    "resolved": resolved,
                    "unresolved": unresolved,
                    "source_fingerprints": source_fingerprints,
                    "source_db_sha256": pool_value.get("source_db_sha256"),
                    "source_wal_sha256": pool_value.get("source_wal_sha256"),
                    "instance_ids": instance_ids,
                }),
                gd_search::search::SearchSource::Owned {
                    items: owned_items,
                    source_fingerprints,
                },
            )
        }
    };
    // Resolve the supplied baseline to distinct physical rows before any
    // owned portfolio chain starts. A path-only match can select the wrong
    // duplicate copy or silently lose imported rolls, so an incomplete
    // baseline is rejected at this boundary.
    let initial_candidate = match &search_source {
        gd_search::search::SearchSource::Owned {
            items: source_items,
            source_fingerprints,
        } => Some(resolve_owned_baseline_candidate(
            &build,
            source_items,
            source_fingerprints,
        )?),
        gd_search::search::SearchSource::Hypothetical => None,
    };

    let rotation = gd_rotation::RotationConfig::for_profile(
        gd_model::execution::ExecutionProfile::preset("practical").unwrap(),
    );
    let archive_config = ArchiveConfig::default();
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    runtime.set_proc_credit_enabled(!no_proc_credit);
    let baseline_cfg = gd_model::charsheet::CharConfig::from_allocations(
        build.level,
        build.attributes,
        build.mastery,
    );
    let baseline_result = gd_rotation::evaluate_rotation_targets(
        runtime.evaluator(),
        &build,
        Some(main_skill.as_str()),
        &[target],
        &baseline_cfg,
        &rotation,
    )
    .into_iter()
    .next()
    .expect("one practical baseline target");
    let baseline_confidence = gd_evaluator::confidence::ConfidenceReport::new(
        gd_evaluator::confidence::build_confidence_components(
            runtime.evaluator(),
            &build,
            Some(main_skill.as_str()),
            &baseline_result,
        ),
    );
    if baseline_confidence.absolute().is_blocking() {
        bail!(
            "tradeoff improve baseline has unsupported headline mechanics; refusing archive and recommendation"
        );
    }
    let baseline_survival_result = gd_survival::evaluate_survival(
        runtime.evaluator(),
        &build,
        Some(main_skill.as_str()),
        &baseline_cfg,
        &survival_config,
        Some(&rotation),
    );
    for (scenario, floor) in &survival_config.floors {
        let score = baseline_survival_result
            .scores
            .outcomes
            .iter()
            .find(|outcome| outcome.scenario == *scenario)
            .map(|outcome| outcome.score)
            .unwrap_or(0.0);
        if score < *floor {
            bail!("baseline violates --survival-floor {scenario}={floor}: {score:.3}");
        }
    }
    let baseline_survival = baseline_survival_result.scores.aggregate;
    let dps_scale = archive_config.epsilons[0]
        / baseline_result
            .dps_total()
            .abs()
            .max(archive_config.epsilons[0]);
    let survival_scale =
        archive_config.epsilons[2] / baseline_survival.abs().max(archive_config.epsilons[2]);
    let frontier_schema = FrontierSchema::new(vec![
        FrontierAxis::new(FrontierMetric::PracticalDps, true, 500.0).map_err(anyhow::Error::msg)?,
        FrontierAxis::new(FrontierMetric::Survival, true, 3.0).map_err(anyhow::Error::msg)?,
    ])
    .map_err(anyhow::Error::msg)?;
    let diverse_defaults = gd_search::diverse::DiverseConfig::default();
    let base_scalar = DiverseScalar {
        weights: [0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0],
        epsilons: archive_config.epsilons,
        reference: diverse_defaults.reference,
        survival_floor: None,
        clear_floor: None,
        max_buttons: None,
        max_apm: None,
        max_farm: None,
        survival_config: Some(survival_config.clone()),
    };
    let complete_baseline = gd_model::items::SLOTS
        .iter()
        .all(|slot| *slot == gd_model::items::Slot::OffHand || build.gear.items.contains_key(slot));
    let kernel_repair = complete_baseline.then_some(gd_search::alns::KernelRepairConfig {
        joint_actions: true,
        joint_selector: Some(gd_search::alns::JointActionSelector::Uniform),
        ..Default::default()
    });
    let constraints = gd_evaluator::quality::BuildConstraints {
        difficulty,
        ..Default::default()
    };
    let cfg = SearchConfig {
        classes: build.classes,
        main_skill: Some(main_skill.clone()),
        budget_evals: portfolio_evals,
        objective: Objective::Diverse(base_scalar),
        baseline: Default::default(),
        constraints,
        level: build.level.max(1),
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: target.pack_size,
        enemy_pack_radius: target.pack_radius,
        beam_width: 64,
        timeout: std::time::Duration::from_secs(seconds),
        top_n: top,
        seed: 42,
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation: Some(rotation.clone()),
        execution_profiles: vec![
            gd_evaluator::ensemble::ExecutionSpec::preset("practical")
                .expect("built-in practical execution profile"),
        ],
        execution_aggregation: Some(gd_evaluator::ensemble::Aggregation::WeightedAverage),
        execution_primary_target: None,
        execution_primary: None,
        execution_floor: None,
        search_mode: gd_search::alns::SearchMode::Alns,
        kernel_repair,
        archive: None,
        frontier_schema: Some(frontier_schema),
        frontier_cost_weights: None,
        frontier_baseline: None,
        diverse: None,
        initial_build: Some(build.clone()),
        initial_candidate,
        preserve_initial_build: true,
        init_budget_seconds: Some((seconds as f64 * 0.2).min(60.0)),
        locked_items: Vec::new(),
        item_pool: item_pool.clone(),
        search_source,
        policy: Some(policy.clone()),
        improve_subsystems: selected.as_ref().map(|set| set.iter().copied().collect()),
        optimize_replacements_only: false,
    };
    cfg.validate_frontier().map_err(anyhow::Error::msg)?;
    let chains = gd_search::diverse::tradeoff_chains_with_scales(
        survival_config.clone(),
        [dps_scale, survival_scale],
    );
    let chain_count = chains.len();
    if portfolio_evals.is_some_and(|budget| budget < chains.len() as u64) {
        bail!(
            "--portfolio-evals must allow at least one warm evaluation for each of the {} chains",
            chains.len()
        );
    }
    let chain_identity: Vec<_> = chains
        .iter()
        .map(|chain| {
            serde_json::json!({
                "name": chain.name,
                "weights": chain.weights,
                "survival_floor": chain.survival_floor,
                "clear_floor": chain.clear_floor,
                "max_buttons": chain.max_buttons,
                "max_apm": chain.max_apm,
                "max_farm": chain.max_farm,
            })
        })
        .collect();
    let scenario_identity: Vec<_> = survival_config
        .scenarios
        .iter()
        .map(|scenario| serde_json::json!({"name": scenario.name, "weight": scenario.weight}))
        .collect();
    let per_chain_evals = portfolio_evals.map(|budget| {
        let count = chains.len() as u64;
        let quotient = budget / count;
        let remainder = budget % count;
        chains
            .iter()
            .enumerate()
            .map(|(index, _)| quotient + u64::from((index as u64) < remainder))
            .collect::<Vec<_>>()
    });
    let context = gd_session::SessionContext {
        target,
        rotation: Some(rotation.clone()),
        execution_profiles: cfg.execution_profiles.clone(),
        execution_aggregation: cfg.execution_aggregation,
        ..Default::default()
    };
    let outcome = {
        let session =
            EvaluationSession::new(&mut runtime, build.clone(), context, Some(policy.clone()))
                .map_err(anyhow::Error::msg)?;
        session
            .discover_with_chains(&cfg, &diverse_defaults, chains)
            .map_err(anyhow::Error::msg)?
    };
    let actual_candidate_evals: u64 = outcome.chains.iter().map(|chain| chain.evals).sum();
    let chain_work = outcome
        .chains
        .iter()
        .map(|chain| {
            serde_json::json!({
                "name": chain.name,
                "evals": chain.evals,
                "work": chain.work,
                "timeout_seconds": seconds as f64 / chain_count as f64,
            })
        })
        .collect::<Vec<_>>();
    let candidate_eval_overrun =
        portfolio_evals.map(|target| actual_candidate_evals.saturating_sub(target));
    let projection_cfg = projection_search_config(&cfg)?;
    let owned_source = matches!(
        projection_cfg.search_source,
        gd_search::search::SearchSource::Owned { .. }
    );
    let projection_engine = SearchEngine::try_new(runtime.fork_evaluator(), projection_cfg)
        .map_err(anyhow::Error::msg)?;
    let build = projection_engine.normalize_build_for_evaluation(&build);
    let baseline_outcome = projection_engine.evaluate_once(&build);
    let baseline_point = projection_engine
        .archive_point_for_build(&build, &baseline_outcome)
        .map_err(anyhow::Error::msg)?;
    let baseline_hash = baseline_outcome
        .hash
        .unwrap_or_else(|| projection_engine.ev.build_hash(&build));
    let baseline_entry = ArchiveEntry {
        hash: baseline_hash,
        build: build.clone(),
        point: baseline_point,
    };
    let mut front = ImprovementFront::new_with_practical_dps_floor(
        archive_config,
        baseline_entry,
        tradeoff_dps_floor(&baseline_point, minimum_dps_percent),
    );
    let mut deltas = std::collections::HashMap::new();
    let mut diagnostics = std::collections::BTreeMap::new();
    diagnostics.insert(
        format!("{baseline_hash:016x}"),
        gd_survival::evaluate_survival(
            &projection_engine.ev,
            &build,
            Some(main_skill.as_str()),
            &gd_model::charsheet::CharConfig::from_allocations(
                build.level,
                build.attributes,
                build.mastery,
            ),
            &survival_config,
            Some(&rotation),
        )
        .scores
        .outcomes
        .iter()
        .map(|row| (row.scenario.clone(), row.score))
        .collect(),
    );
    for entry in outcome.compacted.entries().iter().cloned() {
        let candidate_build = projection_engine.normalize_build_for_evaluation(&entry.build);
        let candidate = outcome
            .compacted
            .candidate_for_entry(&entry)
            .map_err(anyhow::Error::msg)?;
        if owned_source && candidate.is_none() {
            bail!(
                "owned portfolio row {:016x} is missing its candidate provenance",
                entry.hash
            );
        }
        let candidate = candidate
            .unwrap_or_else(|| gd_model::build_spec::CandidateBuild::new(candidate_build.clone()));
        let (candidate, candidate_outcome, hash) = if candidate.is_owned() {
            let evaluated = projection_engine
                .evaluate_candidate_once(&candidate)
                .map_err(anyhow::Error::msg)?;
            (
                evaluated.candidate,
                evaluated.outcome,
                evaluated.identity_hash,
            )
        } else {
            (
                candidate,
                projection_engine.evaluate_once(&candidate_build),
                entry.hash,
            )
        };
        let candidate_owned = candidate.is_owned();
        let candidate_sidecar = candidate.clone();
        let candidate = candidate.build;
        let confidence = gd_evaluator::confidence::ConfidenceReport::new(
            gd_evaluator::confidence::build_confidence_components(
                &projection_engine.ev,
                &candidate,
                candidate
                    .main_skill
                    .as_deref()
                    .or(Some(main_skill.as_str())),
                &candidate_outcome.result,
            ),
        );
        if confidence.absolute().is_blocking() {
            eprintln!("tradeoff candidate {hash:016x} rejected: unsupported headline mechanic");
            continue;
        }
        let point = projection_engine
            .archive_point_for_build(&candidate, &candidate_outcome)
            .map_err(anyhow::Error::msg)?;
        let comparison = gd_search::delta::ActionableDelta::from_evaluated(
            &projection_engine.ev,
            &build,
            &baseline_outcome.result,
            baseline_point,
            &candidate,
            &candidate_outcome.result,
            point,
            Some(&rotation),
            Some(&rotation),
            Some(main_skill.as_str()),
            entry.build.main_skill.as_deref(),
        );
        let entry = ArchiveEntry {
            hash,
            build: candidate,
            point,
        };
        let scenario = gd_survival::evaluate_survival(
            &projection_engine.ev,
            &entry.build,
            entry.build.main_skill.as_deref(),
            &gd_model::charsheet::CharConfig::from_allocations(
                entry.build.level,
                entry.build.attributes,
                entry.build.mastery,
            ),
            &survival_config,
            Some(&rotation),
        );
        diagnostics.insert(
            format!("{hash:016x}"),
            scenario
                .scores
                .outcomes
                .iter()
                .map(|row| (row.scenario.clone(), row.score))
                .collect(),
        );
        let insertion = if candidate_owned {
            front
                .insert_candidate(hash, candidate_sidecar, entry.point)
                .map_err(|_| ())
        } else {
            front.insert(entry.clone()).map_err(|_| ())
        };
        if insertion.is_ok() {
            deltas.insert(hash, comparison);
        }
    }
    let candidates = front.ordered_candidates();
    let selected_subsystems = selected.clone();
    let selected = select_tradeoff_choices(&candidates);
    if let Some(path) = save {
        let choice = selected
            .iter()
            .find(|(name, _)| name == "balanced")
            .or_else(|| selected.first())
            .map(|(_, entry)| entry);
        let mut output = raw.clone();
        if let Some(choice) = choice {
            apply_candidate_to_spec(&mut output, &choice.build, &target);
            apply_improve_metadata(
                &mut output,
                selected_subsystems,
                canonical_selectors.as_deref(),
                deltas.get(&choice.hash),
                Some("practical"),
            );
        } else {
            apply_improve_metadata(
                &mut output,
                selected_subsystems,
                canonical_selectors.as_deref(),
                None,
                Some("practical"),
            );
        }
        apply_tradeoff_save_metadata(
            &mut output,
            selected.is_empty(),
            baseline_hash,
            difficulty,
            encounter,
            &diagnostics,
        );
        std::fs::write(path, serde_json::to_string_pretty(&output)?)?;
    }
    if let Some(path) = archive_path {
        let mut file = ImprovementFile::from_front_with_deltas(
            &front,
            &target,
            today_string(),
            None,
            raw.get("source").cloned(),
            raw.get("policy").cloned(),
            &deltas,
        );
        let mut product = serde_json::json!({
            "kind": "damage_survival_tradeoff",
            "status": if selected.is_empty() { "no_improvement" } else { "improvement_found" },
            "preferences": ["damage", "damage-lean", "balanced", "survival-lean", "survival"],
            "selected": selected.iter().map(|(name, entry)| serde_json::json!({
                "name": name,
                "hash": format!("{:016x}", entry.hash),
                "cell": entry.point.frontier.map(|projection| projection.schema.cell(&projection)),
            })).collect::<Vec<_>>(),
            "recommendation": if selected.is_empty() { "none" } else { "balanced" },
            "baseline": {
                "hash": format!("{baseline_hash:016x}"),
                "confidence": {
                    "absolute": baseline_confidence.absolute().label(),
                    "relative": baseline_confidence.relative().label(),
                    "flags": baseline_confidence.policy_flags(),
                },
                "practical_dps": baseline_point
                    .frontier
                    .and_then(|projection| {
                        projection
                            .schema
                            .axes()
                            .iter()
                            .position(|axis| axis.metric == FrontierMetric::PracticalDps)
                            .map(|index| projection.values[index])
                    }),
                "survival": baseline_survival,
            },
            "encounter": encounter,
            "survival": {
                "scenarios": scenario_identity,
                "aggregation": survival_config.aggregation.name(),
                "primary": survival_config.primary.clone(),
                "floors": survival_config.floors.clone(),
                "difficulty": format!("{:?}", survival_config.difficulty),
            },
            "execution": {
                "profile": "practical",
                "rotation": {
                    "duration_seconds": rotation.duration_seconds,
                    "max_actions_per_minute": rotation.max_actions_per_minute,
                    "movement_uptime_loss": rotation.movement_uptime_loss,
                    "use_filler": rotation.use_filler,
                },
                "aggregation": "weighted_average",
            },
            "constraints": {
                "difficulty": format!("{:?}", difficulty),
                "survival_floors": survival_config.floors.clone(),
                "policy": raw.get("policy").cloned().unwrap_or(serde_json::Value::Null),
                "selected_subsystems": selected_subsystems.as_ref().map(|set| {
                    gd_model::build_policy::Subsystem::ALL
                        .iter()
                        .filter(|subsystem| set.contains(subsystem))
                        .map(|subsystem| subsystem.name())
                        .collect::<Vec<_>>()
                }),
            },
            "ownership": {
                "item_pool": item_pool_identity,
                "source_mode": if item_pool_path.is_some() {
                    "owned"
                } else {
                    "hypothetical"
                },
                "mutable_gear_requires_pool": false,
            },
            "seed": 42,
            "timeout_seconds": seconds,
            "minimum_dps_percent": minimum_dps_percent,
            "portfolio_evals": portfolio_evals,
            "actual_candidate_evals": actual_candidate_evals,
            "candidate_eval_overrun": candidate_eval_overrun,
            "chain_work": chain_work,
            "per_chain_evals": per_chain_evals,
            "normalization": {"dps_scale": dps_scale, "survival_scale": survival_scale},
            "frontier_schema": frontier_schema,
            "chains": chain_identity,
            "evaluator": {
                "data_fingerprint": store.provenance.fingerprint(),
                "data_fingerprint_hash": fingerprint,
                "semantic_version": gd_evaluator::hashes::EVALUATOR_SEMANTIC_VERSION,
                "semantic_identity": gd_evaluator::hashes::semantics_identity_hash(fingerprint),
            },
            "scenario_diagnostics": diagnostics,
        });
        if let Some(selectors) = &canonical_selectors {
            product["constraints"]["selectors"] = serde_json::json!(selectors);
        }
        file.product = Some(product);
        gd_search::durable_io::write_json_pretty(path, &file).map_err(anyhow::Error::msg)?;
    }
    Ok(TradeoffRun {
        front,
        deltas,
        diagnostics,
        selected,
        encounter: encounter.to_string(),
    })
}

fn select_tradeoff_choices(
    candidates: &[gd_search::archive::ArchiveEntry],
) -> Vec<(String, gd_search::archive::ArchiveEntry)> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let best_damage = candidates
        .iter()
        .max_by(|a, b| a.point.primary_value().total_cmp(&b.point.primary_value()))
        .cloned();
    let best_survival = candidates
        .iter()
        .max_by(|a, b| {
            a.point.frontier.unwrap().values[1].total_cmp(&b.point.frontier.unwrap().values[1])
        })
        .cloned();
    let lo = candidates
        .iter()
        .map(|e| e.point.frontier.unwrap().values)
        .fold([f32::INFINITY; 4], |mut acc, values| {
            acc[0] = acc[0].min(values[0]);
            acc[1] = acc[1].min(values[1]);
            acc
        });
    let hi = candidates
        .iter()
        .map(|e| e.point.frontier.unwrap().values)
        .fold([f32::NEG_INFINITY; 4], |mut acc, values| {
            acc[0] = acc[0].max(values[0]);
            acc[1] = acc[1].max(values[1]);
            acc
        });
    let balanced = candidates
        .iter()
        .max_by(|a, b| {
            let score = |entry: &gd_search::archive::ArchiveEntry| {
                let values = entry.point.frontier.unwrap().values;
                let dps = if hi[0] > lo[0] {
                    (values[0] - lo[0]) / (hi[0] - lo[0])
                } else {
                    1.0
                };
                let survival = if hi[1] > lo[1] {
                    (values[1] - lo[1]) / (hi[1] - lo[1])
                } else {
                    1.0
                };
                dps + survival
            };
            score(a)
                .total_cmp(&score(b))
                .then_with(|| b.hash.cmp(&a.hash))
        })
        .cloned();
    let mut out = Vec::new();
    for (name, entry) in [
        ("damage", best_damage),
        ("balanced", balanced),
        ("survival", best_survival),
    ] {
        if let Some(entry) = entry
            && !out
                .iter()
                .any(|(_, prior): &(String, gd_search::archive::ArchiveEntry)| {
                    prior.hash == entry.hash
                })
        {
            out.push((name.to_string(), entry));
        }
    }
    out
}

fn print_tradeoff_run(run: &TradeoffRun, top: usize) -> Result<()> {
    println!("== improve portfolio ==");
    println!(
        "encounter: {}  improvements: {}",
        run.encounter,
        run.front.len()
    );
    println!("choices: damage, balanced (default), survival");
    for (name, entry) in run.selected.iter().take(top.max(3)) {
        let values = entry.point.frontier.map(|p| p.values).unwrap_or_default();
        println!(
            "{name}: hash {:016x}  practical_dps {:.1}  survival {:.1}s",
            entry.hash, values[0], values[1]
        );
        if let Some(delta) = run.deltas.get(&entry.hash) {
            print!("{}", delta.render_text());
        }
        if let Some(scenarios) = run.diagnostics.get(&format!("{:016x}", entry.hash)) {
            for (scenario, score) in scenarios {
                println!("  scenario {scenario}: {score:.1}s");
            }
        }
    }
    Ok(())
}

fn print_improve_run(run: &ImproveRun, top: usize) -> Result<()> {
    println!("== improve ==");
    let candidates = run.front.ordered_candidates();
    println!(
        "improvements: {} (filtered {})",
        candidates.len(),
        run.filtered
    );
    if candidates.is_empty() && !run.rejections.is_empty() {
        println!("no improvement found: {}", run.rejections.describe());
    } else if !run.rejections.is_empty() {
        println!("rejected: {}", run.rejections.describe());
    }
    println!(
        "telemetry: dispatch {:?}  baseline evaluation requests {}  warm-start identity {:?}",
        run.telemetry.dispatch_path,
        run.telemetry.baseline_evaluation_requests,
        run.telemetry.warm_start_identity
    );
    if let Some(timing) = run.timing {
        println!(
            "first improvement after {:.1}s; best after {:.1}s",
            timing.first_improvement_secs, timing.best_found_secs
        );
    }
    if run.mixed_roll_warnings > 0 {
        println!("mixed-roll warnings: {}", run.mixed_roll_warnings);
    }
    let file = gd_search::archive::ImprovementFile::from_front_with_deltas(
        &run.front,
        &gd_model::damage::TargetProfile::default(),
        "display".to_string(),
        None,
        None,
        None,
        &run.deltas,
    );
    println!("{}", file.render_front_table().map_err(anyhow::Error::msg)?);
    if top > 0 {
        for entry in candidates.iter().take(top) {
            if let Some(delta) = run.deltas.get(&entry.hash) {
                print!("{}", delta.render_text());
            }
        }
    }
    Ok(())
}

/// Remove imported seeds for slots whose base, prefix, or suffix changed.
fn changed_roll_slots(
    baseline: &gd_model::build_spec::Build,
    candidate: &gd_model::build_spec::Build,
) -> Vec<String> {
    let mut changed = Vec::new();
    for slot_name in baseline.rolls.keys() {
        let Some(slot) = gd_model::items::SLOTS
            .iter()
            .find(|slot| slot.name().eq_ignore_ascii_case(slot_name))
            .copied()
        else {
            continue;
        };
        let unchanged = baseline.gear.items.get(&slot) == candidate.gear.items.get(&slot)
            && baseline.gear.prefix.get(&slot) == candidate.gear.prefix.get(&slot)
            && baseline.gear.suffix.get(&slot) == candidate.gear.suffix.get(&slot);
        if !unchanged {
            changed.push(slot_name.clone());
        }
    }
    changed
}

fn mixed_roll_warning(changed_slots: &[String], unchanged_slots: usize) -> String {
    format!(
        "mixed rolls: candidate changes rolled records in {} slot(s); those slots use nominal values, while {} unchanged slot(s) keep imported rolls",
        changed_slots.len(),
        unchanged_slots
    )
}

/// Apply build fields to a source spec. Other top-level metadata stays
/// unchanged, except that an owned candidate's authoritative roll table is
/// written when the source spec did not carry one.
fn materialize_owned_candidate(
    source: &gd_model::build_spec::CandidateBuild,
    build: gd_model::build_spec::Build,
) -> Result<gd_model::build_spec::CandidateBuild, String> {
    let mut candidate = source.with_mutated_build(build)?;
    if candidate.is_owned() {
        candidate.build.rolls = candidate.roll_seeds();
    }
    Ok(candidate)
}

fn apply_candidate_to_spec(
    output: &mut serde_json::Value,
    candidate: &gd_model::build_spec::Build,
    target: &gd_model::damage::TargetProfile,
) {
    let generated = gd_search::archive::build_spec_json(candidate, target);
    let Some(out) = output.as_object_mut() else {
        return;
    };
    for key in [
        "level",
        "classes",
        "mastery",
        "attributes",
        "skills",
        "devotions",
        "devotion_stars",
        "devotion_points_spent",
        "gear",
        "main_skill",
    ] {
        if let Some(value) = generated.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    if !candidate.rolls.is_empty() {
        let mut rolls = out
            .remove("rolls")
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        rolls.retain(|slot, _| {
            candidate
                .rolls
                .keys()
                .any(|name| name.eq_ignore_ascii_case(slot))
        });
        for (slot, seeds) in &candidate.rolls {
            let key = rolls
                .keys()
                .find(|name| name.eq_ignore_ascii_case(slot))
                .cloned()
                .unwrap_or_else(|| slot.clone());
            let mut object = rolls
                .remove(&key)
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            object.insert("item_seed".to_string(), serde_json::json!(seeds.item_seed));
            object.insert(
                "seed_rerolls".to_string(),
                serde_json::json!(seeds.seed_rerolls),
            );
            object.insert(
                "affix_rerolls".to_string(),
                serde_json::json!(seeds.affix_rerolls),
            );
            rolls.insert(key, serde_json::Value::Object(object));
        }
        out.insert("rolls".to_string(), serde_json::Value::Object(rolls));
    } else if let Some(rolls) = out.get_mut("rolls").and_then(|v| v.as_object_mut()) {
        rolls.retain(|slot, _| {
            candidate
                .rolls
                .keys()
                .any(|name| name.eq_ignore_ascii_case(slot))
        });
    }
}

fn apply_improve_metadata(
    output: &mut serde_json::Value,
    selected: Option<&std::collections::BTreeSet<gd_model::build_policy::Subsystem>>,
    selectors: Option<&[String]>,
    delta: Option<&gd_search::delta::ActionableDelta>,
    execution_profile: Option<&str>,
) {
    if selected.is_none() && selectors.is_none() && delta.is_none() && execution_profile.is_none() {
        return;
    }
    let names: Vec<_> = selected
        .map(|selected| {
            gd_model::build_policy::Subsystem::ALL
                .iter()
                .filter(|subsystem| selected.contains(subsystem))
                .map(|subsystem| serde_json::Value::String(subsystem.name().to_string()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(object) = output.as_object_mut() {
        let mut improve = serde_json::Map::new();
        if selected.is_some() {
            improve.insert("subsystems".to_string(), serde_json::Value::Array(names));
        }
        if let Some(selectors) = selectors {
            improve.insert(
                "selectors".to_string(),
                serde_json::Value::Array(
                    selectors
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        if let Some(delta) = delta {
            improve.insert(
                "delta".to_string(),
                serde_json::to_value(delta).expect("improve delta serializes"),
            );
        }
        if let Some(profile) = execution_profile {
            improve.insert(
                "execution_profile".to_string(),
                serde_json::Value::String(profile.to_string()),
            );
        }
        object.insert("improve".to_string(), serde_json::Value::Object(improve));
    }
}

fn apply_tradeoff_save_metadata(
    output: &mut serde_json::Value,
    no_improvement: bool,
    baseline_hash: u64,
    difficulty: gd_evaluator::quality::Difficulty,
    encounter: &str,
    diagnostics: &std::collections::BTreeMap<String, std::collections::BTreeMap<String, f32>>,
) {
    let portfolio = serde_json::json!({
        "kind": "damage_survival_tradeoff",
        "status": if no_improvement { "no_improvement" } else { "improvement_found" },
        "baseline_hash": format!("{baseline_hash:016x}"),
        "difficulty": format!("{difficulty:?}"),
        "encounter": encounter,
        "diagnostics": diagnostics,
    });
    if let Some(object) = output.as_object_mut() {
        let improve = object
            .entry("improve".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if let Some(improve) = improve.as_object_mut() {
            improve.insert("portfolio".to_string(), portfolio);
        }
    }
}

/// Display name of an addon path (component, augment, or relic bonus), or
/// the raw path when the db does not know it.
fn addon_name(items: &gd_model::items::ItemDb, path: &str) -> String {
    for db in [&items.components, &items.augments, &items.relic_bonuses] {
        if let Some(it) = db.iter().find(|it| it.path == path) {
            return it.name.clone();
        }
    }
    path.to_string()
}

fn search(
    game_dir: &std::path::Path,
    class1: &str,
    class2: &str,
    skill: Option<&str>,
    objective: &str,
    _dps_weight: f32,
    _survival_weight: f32,
    baseline: gd_search::search::Baseline,
    seconds: u64,
    top: usize,
    beam: Option<usize>,
    seed: Option<u64>,
    save: Option<&std::path::Path>,
    enemy_resists: [f32; gd_model::damage::N_TYPES],
    enemy_da: f32,
    enemy_armor: f32,
    enemy_absorption: f32,
    enemy_freeze_eligible: bool,
    difficulty: &str,
    min_resist: f32,
    min_overcap: f32,
    max_overcap: f32,
    min_life: f32,
    min_da: f32,
    min_armor: f32,
    min_absorption: f32,
    max_energy_deficit: Option<f32>,
    burst_window: f32,
    max_burst_deficit: Option<f32>,
    max_recovery_time: Option<f32>,
    recovery_floor: f32,
    max_rotation_buttons: Option<u16>,
    max_ground_targeted: Option<u16>,
    require_movement_skill: bool,
    max_apm: Option<f32>,
    roll_mode: gd_model::rolls::RollMode,
    aggregation: &str,
    primary: Option<&str>,
    floor: Option<&str>,
    min_clear: Option<f32>,
    min_profile_dps: &[String],
    profile_weight: &[String],
    min_survival: &[String],
    rotation: Option<gd_rotation::RotationConfig>,
    execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    execution_primary_target: Option<String>,
    execution_primary: Option<String>,
    execution_floor: Option<f32>,
    search_mode: &str,
    archive: Option<&std::path::Path>,
    preset: Option<&str>,
    archive_eps: &[String],
    balanced_weight: &[String],
    frontier_axis: &[String],
    change_cost: &[String],
    workers: Option<usize>,
    chains: usize,
    archive_max_entries: usize,
    archive_evicted_cap: usize,
    archive_interval: u64,
    archive_journal: Option<&std::path::Path>,
    hv_reference: &[String],
    hv_dims: &str,
    bias_dims: &[String],
    bias_strength: f32,
    repair_interval: u64,
    init_budget: Option<f64>,
    lock_item: &[String],
    initial_build: Option<gd_evaluator::build::Build>,
    item_pool_path: Option<&std::path::Path>,
) -> Result<()> {
    use gd_search::archive::{ArchiveConfig, ArchiveFile, Preset, select_preset};
    use gd_search::search::{Objective, SearchConfig, SearchEngine};

    if seconds == 0 {
        bail!("search budget must be at least one second");
    }
    if top == 0 {
        bail!("--top must be at least 1");
    }
    if beam == Some(0) {
        bail!("--beam must be at least 1");
    }
    if init_budget.is_some_and(|cap| !cap.is_finite() || cap < 0.0) {
        bail!("--init-budget must be a finite non-negative number of seconds");
    }
    let search_mode = gd_search::alns::SearchMode::parse(search_mode).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid --search-mode {search_mode:?}; expected \"coordinate\" or \"alns\""
        )
    })?;
    let target = make_target(
        enemy_resists,
        enemy_da,
        enemy_armor,
        enemy_absorption,
        enemy_freeze_eligible,
    )?;

    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    // An item pool is an exact owned source. Keep the physical rows and their
    // source fingerprints beside the path restriction so candidate scoring
    // cannot reconstruct a first matching copy from a bare Build.
    let (item_pool, search_source) = match item_pool_path {
        None => (None, gd_search::search::SearchSource::Hypothetical),
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read --item-pool {}", path.display()))?;
            let pool = gd_search::item_pool::resolve_physical_pool(&raw, &items)
                .map_err(anyhow::Error::msg)?;
            if pool.source_fingerprints.is_empty()
                || pool.items.iter().any(|item| !item.is_exact_physical())
            {
                bail!(
                    "--item-pool requires exact physical rows with source fingerprints; use a GDIA or inventory envelope"
                );
            }
            if !pool.unresolved.is_empty() {
                bail!(
                    "--item-pool contains {} unresolved owned row(s); refusing a partial source",
                    pool.unresolved.len()
                );
            }
            let paths: std::collections::HashSet<_> = pool
                .items
                .iter()
                .map(|item| item.base_record.clone())
                .collect();
            println!(
                "item pool {}: {} entries, {} owned base records resolved ({} dropped)",
                path.display(),
                pool.entries,
                pool.resolved,
                pool.unresolved.len()
            );
            if paths.is_empty() {
                bail!("--item-pool resolves to zero owned base records; refusing empty pool");
            }
            let source_fingerprints = pool.source_fingerprints;
            (
                Some(paths),
                gd_search::search::SearchSource::Owned {
                    items: pool.items,
                    source_fingerprints,
                },
            )
        }
    };
    // a warm-started build is a starting point, not a candidate source,
    // so gear it carries that lies outside the pool is allowed to persist
    // until the search replaces it — but say so loudly.
    if let (Some(pool), Some(init)) = (&item_pool, &initial_build) {
        let outside: Vec<String> = init
            .gear
            .items
            .values()
            .filter(|path| !pool.contains(*path))
            .cloned()
            .collect();
        if !outside.is_empty() {
            bail!(
                "--init-build carries {} equipped item(s) outside the exact --item-pool (e.g. {})",
                outside.len(),
                outside
                    .first()
                    .map(|p| p.rsplit('/').next().unwrap_or(p))
                    .unwrap_or("?")
            );
        }
    }
    let c1 = parse_class(&store, class1)?;
    let c2 = parse_class(&store, class2)?;
    if c1 == c2 {
        bail!("search requires two distinct masteries");
    }

    // Resolve the main skill: exact path, or name/path fragment match.
    let main_skill = match skill {
        None => None,
        Some(s) => {
            let hit = trees
                .iter()
                .flat_map(|t| t.skills.iter())
                .find(|sk| {
                    sk.path == s
                        || sk
                            .name
                            .to_ascii_lowercase()
                            .contains(&s.to_ascii_lowercase())
                })
                .map(|sk| sk.path.clone());
            match hit {
                Some(p) => Some(p),
                None => {
                    let names: Vec<&str> = trees
                        .iter()
                        .flat_map(|t| t.skills.iter())
                        .map(|sk| sk.name.as_str())
                        .collect();
                    bail!(
                        "no skill matches {s:?}{} (use `gdmm resolve {}` to browse)",
                        gd_cli::suggest::suffix(s, names, 5),
                        s
                    );
                }
            }
        }
    };

    // the archive is enabled when the front is requested explicitly
    // (--front, --preset) or by the balanced objective's selection.
    let eps_overrides = ArchiveConfig::parse_overrides(archive_eps).map_err(anyhow::Error::msg)?;
    let archive_config = ArchiveConfig::default()
        .with_overrides(&eps_overrides)
        .map_err(anyhow::Error::msg)?;
    let weight_overrides =
        gd_search::archive::parse_weights(balanced_weight).map_err(anyhow::Error::msg)?;
    let balanced_weights = gd_search::archive::weights_with_overrides(&weight_overrides)
        .map_err(anyhow::Error::msg)?;
    let preset_enum = match preset {
        None => None,
        Some(name) => Some(Preset::parse(name).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown preset {name:?}{} (presets: {})",
                gd_cli::suggest::suffix(name, Preset::ALL, 5),
                Preset::ALL.join(", ")
            )
        })?),
    };
    let mut objective_preset: Option<Preset> = None;
    let mut diverse_requested = false;
    let objective_enum = match objective {
        "dps" => Objective::Dps,
        "diverse" => {
            // handled by the dedicated driver after the config is
            // built (the chains replace the objective with their own
            // scalarizations).
            diverse_requested = true;
            Objective::Dps
        }
        "balanced" => {
            eprintln!(
                "note: --objective balanced reports the archive's balanced selection: the \
                 entry maximizing the sum of the min-max-normalized archive dimensions, each \
                 dimension's contribution bounded (effective weight w / (norm + 0.1); equal \
                 weights, overridable via --balanced-weight). The scalar life/DA/armor \
                 compat mode is removed; --dps-weight/--survival-weight/--baseline-* \
                 are accepted but ignored"
            );
            objective_preset = Some(Preset::Balanced);
            Objective::Dps
        }
        "robust" | "survival" => Objective::Survival(make_survival(
            aggregation,
            primary,
            floor,
            min_clear,
            min_survival,
        )?),
        "ensemble" | "clear" => {
            let cfg = make_ensemble(
                aggregation,
                primary,
                floor,
                min_clear,
                min_profile_dps,
                profile_weight,
            )?;
            if objective == "clear" {
                Objective::Clear(cfg)
            } else {
                Objective::Ensemble(cfg)
            }
        }
        _ => {
            const OBJECTIVES: [&str; 7] = [
                "dps", "balanced", "diverse", "ensemble", "clear", "robust", "survival",
            ];
            bail!(
                "unknown objective {objective:?}{} (objectives: {})",
                gd_cli::suggest::suffix(objective, OBJECTIVES, 5),
                OBJECTIVES.join(", ")
            )
        }
    };
    for (name, value) in [
        ("baseline-dps", baseline.dps),
        ("baseline-life", baseline.life),
        ("baseline-da", baseline.da),
        ("baseline-armor", baseline.armor),
        ("baseline-absorption", baseline.absorption),
    ] {
        if !value.is_finite() || value < 0.0 {
            bail!("--{name} must be a finite non-negative number");
        }
    }
    for (name, value) in [
        ("min-resist", min_resist),
        ("min-overcap", min_overcap),
        ("max-overcap", max_overcap),
        ("min-life", min_life),
        ("min-da", min_da),
        ("min-armor", min_armor),
        ("min-absorption", min_absorption),
    ] {
        if !value.is_finite() || value < 0.0 {
            bail!("--{name} must be a finite non-negative number");
        }
    }
    if max_energy_deficit.is_some_and(|v| !v.is_finite() || v < 0.0) {
        bail!("--max-energy-deficit must be a finite non-negative number");
    }
    if !burst_window.is_finite() || burst_window <= 0.0 {
        bail!("--burst-window must be a finite positive number of seconds");
    }
    if max_burst_deficit.is_some_and(|v| !v.is_finite() || v < 0.0) {
        bail!("--max-burst-deficit must be a finite non-negative number of seconds");
    }
    if max_recovery_time.is_some_and(|v| !v.is_finite() || v < 0.0) {
        bail!("--max-recovery-time must be a finite non-negative number of seconds");
    }
    if !recovery_floor.is_finite() || !(0.0..=1.0).contains(&recovery_floor) {
        bail!("--recovery-floor must be a fraction between 0 and 1");
    }
    let difficulty = match difficulty.to_ascii_lowercase().as_str() {
        "normal" => gd_evaluator::quality::Difficulty::Normal,
        "elite" => gd_evaluator::quality::Difficulty::Elite,
        "ultimate" => gd_evaluator::quality::Difficulty::Ultimate,
        "ascendant" => gd_evaluator::quality::Difficulty::Ascendant,
        _ => bail!("difficulty must be normal, elite, ultimate, or ascendant"),
    };
    let mut constraints = gd_evaluator::quality::BuildConstraints::ascendant();
    constraints.difficulty = difficulty;
    constraints.min_resists = [0.0; gd_model::damage::N_TYPES];
    constraints.min_overcap = [0.0; gd_model::damage::N_TYPES];
    constraints.max_overcap = [0.0; gd_model::damage::N_TYPES];
    for &t in &gd_model::charsheet::CONSTRAINT_RESISTS {
        constraints.min_resists[t as usize] = min_resist;
        constraints.min_overcap[t as usize] = min_overcap;
        constraints.max_overcap[t as usize] = max_overcap;
    }
    constraints.min_life = min_life;
    constraints.min_da = min_da;
    constraints.min_armor = min_armor;
    constraints.min_absorption = min_absorption;
    constraints.max_energy_deficit_per_second = max_energy_deficit;
    constraints.burst_window_seconds = burst_window;
    constraints.max_burst_deficit_seconds = max_burst_deficit;
    constraints.max_recovery_seconds = max_recovery_time;
    constraints.recovery_floor = recovery_floor;
    constraints.max_rotation_buttons = max_rotation_buttons;
    constraints.max_ground_targeted = max_ground_targeted;
    constraints.require_movement_skill = require_movement_skill;
    constraints.max_apm = max_apm;
    if max_rotation_buttons == Some(0) {
        bail!("--max-rotation-buttons must be at least 1");
    }
    if max_ground_targeted == Some(0) {
        bail!("--max-ground-targeted must be at least 1");
    }
    if max_apm.is_some_and(|v| !v.is_finite() || v <= 0.0) {
        bail!("--max-apm must be a finite positive number of presses per minute");
    }
    let frontier_schema = if frontier_axis.is_empty() {
        None
    } else {
        Some(frontier_schema_from_args(frontier_axis)?)
    };
    let frontier_cost_weights = if frontier_schema.is_some_and(|schema| {
        schema
            .axes()
            .iter()
            .any(|axis| axis.metric == gd_search::archive::FrontierMetric::ChangeCost)
    }) {
        Some(
            gd_model::build_policy::ChangeCostWeights::from_pairs(change_cost)
                .map_err(anyhow::Error::msg)?,
        )
    } else {
        if !change_cost.is_empty() {
            bail!("--change-cost requires a selected change_cost frontier axis");
        }
        None
    };
    let frontier_baseline = if frontier_cost_weights.is_some() {
        Some(
            initial_build
                .clone()
                .ok_or_else(|| anyhow::anyhow!("--axes change_cost requires --init-build"))?,
        )
    } else {
        None
    };
    let archive_enabled = archive.is_some()
        || preset_enum.is_some()
        || objective_preset.is_some()
        || frontier_schema.is_some();
    let execution_requested = execution_aggregation.is_some()
        || !execution_profiles.is_empty()
        || execution_primary_target.is_some()
        || execution_primary.is_some()
        || execution_floor.is_some();
    if execution_requested && rotation.is_none() {
        bail!("execution profiles and matrix options require rotation evaluation; add --rotation");
    }
    if execution_requested && execution_profiles.is_empty() {
        bail!("execution matrix options require at least one execution profile");
    }
    if execution_floor.is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value)) {
        bail!("--execution-floor must be a finite fraction between 0 and 1");
    }
    if (execution_aggregation == Some(gd_evaluator::ensemble::Aggregation::PrimaryWithFloor)
        || execution_floor.is_some())
        && (execution_primary_target.is_none() || execution_primary.is_none())
    {
        bail!(
            "primary execution aggregation and execution floors require both --execution-primary-target and --execution-primary"
        );
    }
    if execution_primary_target.is_some() ^ execution_primary.is_some() {
        bail!("--execution-primary-target and --execution-primary must be provided together");
    }
    if let Some(primary) = execution_primary.as_deref()
        && !execution_profiles
            .iter()
            .any(|profile| profile.name == primary)
    {
        bail!("--execution-primary must name one of the selected execution profiles");
    }
    if let Some(primary_target) = execution_primary_target.as_deref() {
        let valid = match &objective_enum {
            Objective::Ensemble(config) | Objective::Clear(config) => config
                .profiles
                .iter()
                .any(|profile| profile.name == primary_target),
            _ => primary_target == "selected-target",
        };
        if !valid {
            bail!("--execution-primary-target must name an evaluated target profile");
        }
    }
    let locked_items: Vec<gd_search::search::LockSpec> = lock_item
        .iter()
        .map(|spec| parse_lock_item(spec))
        .collect::<Result<_>>()?;
    let policy = gd_model::build_policy::CompiledBuildPolicy {
        gear: gd_model::build_policy::CompiledGearPolicy {
            legacy_locks: locked_items.clone(),
            ..Default::default()
        },
        ..Default::default()
    };
    let cfg = SearchConfig {
        classes: [c1, c2],
        main_skill: main_skill.clone(),
        budget_evals: None,
        objective: objective_enum.clone(),
        baseline,
        constraints,
        level: 100,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        enemy_pack_size: 1.0,
        enemy_pack_radius: 6.0,
        timeout: std::time::Duration::from_secs(seconds),
        top_n: top,
        beam_width: beam.unwrap_or(64),
        seed: seed.unwrap_or(42),
        roll_mode,
        skill_budget: None,
        attribute_budget: None,
        devotion_budget: None,
        rotation,
        execution_profiles,
        execution_aggregation,
        execution_primary_target,
        execution_primary,
        execution_floor,
        search_mode,
        kernel_repair: None,
        archive: archive_enabled.then_some(archive_config.clone()),
        frontier_schema,
        frontier_cost_weights,
        frontier_baseline,
        diverse: None,
        initial_build,
        initial_candidate: None,
        preserve_initial_build: false,
        init_budget_seconds: init_budget,
        locked_items: Vec::new(),
        item_pool,
        policy: (!locked_items.is_empty()).then_some(policy),
        improve_subsystems: None,
        optimize_replacements_only: false,
        search_source,
    };
    let mut evaluator = gd_evaluator::build::Evaluator {
        trees: &trees,
        items: &items,
        vocab: &vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
        roll_mode,
        hash_values: std::collections::HashMap::new(),
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    evaluator.build_index();
    cfg.validate_frontier().map_err(anyhow::Error::msg)?;
    // fail-closed lock validation and the per-lock header lines (both
    // the diverse driver and the single-engine search share this path; the
    // item pool restricts the match set to the owned base records). A
    // lock that matches nothing fails with close-name suggestions.
    let policy_locks = cfg
        .policy
        .as_ref()
        .map(|policy| &policy.gear.legacy_locks)
        .filter(|locks| !locks.is_empty());
    if let Some(policy_locks) = policy_locks {
        let lock_matches =
            gd_search::search::validate_locks(policy_locks, &items, cfg.item_pool.as_ref())
                .map_err(|err| {
                    let in_scope = |i: &gd_model::items::Item| {
                        items.is_player_usable(&i.path)
                            && cfg.item_pool.as_ref().is_none_or(|p| p.contains(&i.path))
                    };
                    let failing = policy_locks.iter().find(|lock| {
                        let lower = lock.fragment.to_ascii_lowercase();
                        !items
                            .items
                            .iter()
                            .any(|i| in_scope(i) && i.name.to_ascii_lowercase().contains(&lower))
                    });
                    match failing {
                        Some(lock) => {
                            let names: Vec<&str> = items
                                .items
                                .iter()
                                .filter(|i| in_scope(i))
                                .map(|i| i.name.as_str())
                                .collect();
                            let hint = gd_cli::suggest::suffix(&lock.fragment, names, 5);
                            anyhow::anyhow!("{err}{hint}")
                        }
                        None => anyhow::anyhow!("{err}"),
                    }
                })?;
        for lock in &lock_matches {
            let preview: Vec<String> = lock
                .matched
                .iter()
                .take(3)
                .map(|(name, level, slot)| format!("{name} (lvl {level}, {})", slot.name()))
                .collect();
            println!(
                "lock {:?} (count {}): {} matching items, e.g. {}",
                lock.fragment,
                lock.count,
                lock.matched.len(),
                preview.join(", ")
            );
        }
    }
    if diverse_requested {
        return search_diverse(
            &cfg,
            &evaluator,
            &items,
            &target,
            chains,
            workers,
            archive_max_entries,
            archive_evicted_cap,
            archive_interval,
            archive_journal,
            hv_reference,
            hv_dims,
            bias_dims,
            bias_strength,
            repair_interval,
            archive,
            preset_enum,
            &balanced_weights,
            save,
            init_budget,
        );
    }
    let mut engine = SearchEngine::try_new(evaluator, cfg).map_err(anyhow::Error::msg)?;
    println!(
        "searching {}+{} main skill {:?} objective {} budget {}s beam {}",
        trees
            .iter()
            .find(|t| t.id == c1)
            .map(|t| t.name.as_str())
            .unwrap_or("?"),
        trees
            .iter()
            .find(|t| t.id == c2)
            .map(|t| t.name.as_str())
            .unwrap_or("?"),
        main_skill,
        objective,
        seconds,
        beam.unwrap_or(64),
    );
    if let Some(seed) = &engine.cfg.initial_build {
        println!(
            "warm start: seeded from the --init-build spec ({} skills, {} devotions, {} gear slots)",
            seed.skills.points.len(),
            seed.devotions.constellations.len() + seed.devotions.stars.len(),
            seed.gear.items.len(),
        );
    }
    if let Some(rot) = &engine.cfg.rotation {
        println!(
            "rotation mode: window {:.1}s, max_actions_per_minute {}, movement_uptime_loss {:.2}",
            rot.duration_seconds,
            rot.max_actions_per_minute
                .map(|m| format!("{m:.0}"))
                .unwrap_or_else(|| "unlimited".into()),
            rot.movement_uptime_loss
        );
    }
    if let Objective::Ensemble(cfg) | Objective::Clear(cfg) = &engine.cfg.objective {
        println!(
            "ensemble objective: {} over {} profiles ({}), primary {}, floor {}, min-clear {}, per-profile min {:?}",
            match &engine.cfg.objective {
                Objective::Clear(_) => "clear",
                _ => "dps",
            },
            cfg.profiles.len(),
            cfg.aggregation.name(),
            cfg.primary.as_deref().unwrap_or("none"),
            cfg.floor
                .map(|f| format!("{f:.2}"))
                .unwrap_or_else(|| "off".into()),
            cfg.min_clear
                .map(|c| format!("{c:.2}"))
                .unwrap_or_else(|| "off".into()),
            cfg.min_profile_dps
        );
        let weights: Vec<String> = cfg
            .profiles
            .iter()
            .filter(|p| p.weight != 1.0)
            .map(|p| format!("{}={}", p.name, p.weight))
            .collect();
        if !weights.is_empty() {
            println!("profile weights: {}", weights.join(", "));
        }
    }
    println!(
        "target: resists {:?}, DA {}, armor {}, absorption {}",
        target.resists, target.da, target.armor, target.absorption
    );
    println!(
        "constraints: {:?}, effective resists >= {:.0}, overcap >= {:.0}, overcap <= {:.0}, life >= {:.0}, DA >= {:.0}, armor >= {:.0}, absorption >= {:.0}, rotation buttons <= {}, ground-targeted <= {}, movement required {}, APM <= {:.0}, energy sustained deficit <= {:.1}/s, burst {}s window deficit <= {:.1}s, recovery <= {:.1}s (floor {:.0}%)",
        engine.cfg.constraints.difficulty,
        min_resist,
        min_overcap,
        max_overcap,
        min_life,
        min_da,
        min_armor,
        min_absorption,
        max_rotation_buttons
            .map(|v| v.to_string())
            .unwrap_or_else(|| "soft 4".into()),
        max_ground_targeted
            .map(|v| v.to_string())
            .unwrap_or_else(|| "soft 1".into()),
        if require_movement_skill { "yes" } else { "no" },
        max_apm.unwrap_or(gd_evaluator::quality::SOFT_APM),
        max_energy_deficit.unwrap_or(f32::INFINITY),
        burst_window,
        max_burst_deficit.unwrap_or(f32::INFINITY),
        max_recovery_time.unwrap_or(f32::INFINITY),
        recovery_floor * 100.0,
    );
    let outcome = engine.run(&items);
    println!(
        "search done in {:.1}s ({} evals)",
        outcome.elapsed.as_secs_f64(),
        outcome.evals
    );
    if let Some(alns) = &outcome.alns_stats {
        print!("{}", alns.render());
    }
    if let Some(path) = save {
        println!(
            "per-slot ablation report for the saved build: gdmm explain {}",
            path.display()
        );
    }
    for (rank, ((((f, build, result), ensemble), survival), slot_ups)) in outcome
        .builds
        .iter()
        .zip(outcome.ensemble_scores.iter())
        .zip(outcome.survival_scores.iter())
        .zip(outcome.slot_runner_ups.iter())
        .take(top)
        .enumerate()
    {
        // The search engine scored every candidate and evaluated each reported
        // build against the full target profile (resists + DA + armor +
        // absorption), so these results and their fitness are target-aware.
        let lock_violations = engine.lock_violations_for(&build.gear.items);
        if !lock_violations.is_empty() {
            println!(
                "lock violations: {} (infeasible until every lock is equipped)",
                lock_violations
                    .iter()
                    .map(|fragment| format!("{fragment:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        match &engine.cfg.objective {
            Objective::Balanced {
                dps_weight: _,
                survival_weight: _,
            } => {
                let surv = engine.survival_ratio(result);
                println!(
                    "\n===== build #{} score {f:.3} (DPS {:.0}, survival {:.3}) =====",
                    rank + 1,
                    result.dps_total(),
                    surv
                );
            }
            Objective::Dps => {
                println!("\n===== build #{} objective DPS {f:.0} =====", rank + 1);
            }
            Objective::Clear(_) => {
                let clear = ensemble.as_ref().map(|e| e.clear_aggregate).unwrap_or(0.0);
                println!(
                    "\n===== build #{} clear score {f:.3} (clear aggregate {clear:.3}) =====",
                    rank + 1
                );
            }
            Objective::Ensemble(cfg) => {
                let agg = ensemble
                    .as_ref()
                    .map(|e| e.aggregate)
                    .unwrap_or(result.dps_total());
                println!(
                    "\n===== build #{} ensemble score {f:.3} ({} aggregate {agg:.0}) =====",
                    rank + 1,
                    cfg.aggregation.name()
                );
            }
            Objective::Survival(cfg) => {
                let agg = survival.as_ref().map(|s| s.aggregate).unwrap_or(0.0);
                println!(
                    "\n===== build #{} survival score {f:.3} ({} scenario aggregate {agg:.0}s) =====",
                    rank + 1,
                    cfg.aggregation.name()
                );
            }
            Objective::Diverse(_) => {
                println!("\n===== build #{} scalarized score {f:.3} =====", rank + 1);
            }
        }
        if let Some(es) = ensemble {
            println!("== per-profile (ensemble) ==");
            let names: Vec<&str> = match &engine.cfg.objective {
                Objective::Ensemble(cfg) | Objective::Clear(cfg) => {
                    cfg.profiles.iter().map(|p| p.name).collect()
                }
                _ => Vec::new(),
            };
            for (i, name) in names.iter().enumerate() {
                println!(
                    "  {name:>18} dps {:>10.0}  clear {:.3}",
                    es.profile_dps.get(i).copied().unwrap_or(0.0),
                    es.profile_clear.get(i).copied().unwrap_or(0.0)
                );
            }
            println!(
                "  aggregate {:.0}  primary dps {:.0}  clear aggregate {:.3}  floor deficit {:.3}  min-dps deficit {:.3}  clear deficit {:.3}",
                es.aggregate,
                es.primary_dps,
                es.clear_aggregate,
                es.floor_deficit,
                es.min_dps_deficit,
                es.clear_deficit
            );
        }
        if let Some(sv) = survival {
            print_survival_scores(sv);
        }
        let tree_a = trees.iter().find(|t| t.id == build.classes[0]).unwrap();
        let tree_b = trees.iter().find(|t| t.id == build.classes[1]).unwrap();
        println!(
            "{} mastery {} | {} mastery {}",
            tree_a.name, build.mastery[0], tree_b.name, build.mastery[1]
        );
        let mut skills: Vec<_> = build.skills.points.iter().collect();
        skills.sort_by_key(|(_, v)| std::cmp::Reverse(**v));
        for (path, pts) in skills.iter().take(12) {
            let name = trees
                .iter()
                .flat_map(|t| t.skills.iter())
                .find(|s| &s.path == *path)
                .map(|s| s.name.as_str())
                .unwrap_or(path);
            println!("  {pts:2} {name}");
        }
        let mut devo: Vec<_> = build.devotions.constellations.iter().collect();
        devo.sort();
        let devo_names: Vec<&str> = devo
            .iter()
            .filter_map(|p| devotions.names.get(*p).map(|n| n.as_str()))
            .collect();
        if build.devotions.stars.is_empty() {
            println!("  devotions: {}", devo_names.join(", "));
        } else {
            println!(
                "  devotions: {} exact selected stars",
                build.devotions.stars.len()
            );
        }
        let mut gear: Vec<_> = build.gear.items.iter().collect();
        gear.sort_by_key(|(slot, _)| **slot as u8);
        for (slot, path) in gear {
            let name = items
                .by_path
                .get(path)
                .and_then(|&id| items.items.get(id as usize))
                .map(|i| i.name.as_str())
                .unwrap_or(path);
            let aug = build
                .gear
                .augment
                .get(slot)
                .and_then(|p| items.augments.iter().find(|a| a.path == *p))
                .map(|a| a.name.as_str());
            let comp = build
                .gear
                .component
                .get(slot)
                .and_then(|p| items.components.iter().find(|c| c.path == *p))
                .map(|c| c.name.as_str());
            println!(
                "  {:10} {}{}{}",
                slot.name(),
                name,
                aug.map(|a| format!("  [{a}]")).unwrap_or_default(),
                comp.map(|c| format!("  <{c}>")).unwrap_or_default(),
            );
        }
        gd_evaluator::build::print_result(&vocab, result);
        let out = gd_search::search::EvalOutcome {
            status: gd_search::search::EvaluationStatus::Valid,
            result: result.clone(),
            static_dps: None,
            ensemble: ensemble.clone(),
            execution_aggregate: None,
            execution_floor_deficit: None,
            survival: None,
            farm: None,
            hash: None,
            lock_violations: Vec::new(),
        };
        let report = engine.constraint_report(&out);
        let effective: Vec<String> = gd_model::charsheet::CONSTRAINT_RESISTS
            .iter()
            .map(|&t| {
                format!(
                    "{} {:.0}%",
                    gd_model::damage::TYPE_NAMES[t as usize],
                    report.effective_resists[t as usize]
                )
            })
            .collect();
        println!(
            "build_viable: {}  constraint_violations: {}  effective_resists: {}",
            report.feasible,
            report.violation_count,
            effective.join(", ")
        );
        let energy = &report.energy;
        let secs = |v: f32| {
            if v.is_infinite() {
                "inf".to_string()
            } else {
                format!("{v:.1}")
            }
        };
        println!(
            "energy: max {:.0}  reserved {:.0}  available {:.0}  regen {:.1}/s  sustained {:.1}/s {}  burst {}s (window {:.1}s, deficit {:.1}s)  recovery {}s (floor {:.0}%)",
            energy.max_energy,
            energy.reserved_energy,
            energy.available_energy,
            result.sheet.energy_regen,
            energy.sustained_cost_per_sec,
            if energy.sustained_feasible {
                "ok"
            } else {
                "FAIL"
            },
            secs(energy.burst_seconds),
            engine.cfg.constraints.burst_window_seconds,
            report.burst_deficit,
            secs(energy.recovery_seconds),
            engine.cfg.constraints.recovery_floor * 100.0,
        );
        // The retained per-slot runner-ups of the gear pass
        // that produced this build (best candidate, gap vs the chosen item).
        if !slot_ups.is_empty() {
            println!("== per-slot runner-ups (final gear pass) ==");
            for ups in slot_ups {
                let chosen_label = match &ups.chosen {
                    Some(c) => {
                        let name = items
                            .items
                            .get(c.item_id as usize)
                            .map(|i| i.name.as_str())
                            .unwrap_or("?");
                        let score = score_label(c.rank);
                        format!("{name} (score {score})")
                    }
                    None => "(chosen outside this scan — set repair)".to_string(),
                };
                let alts: Vec<String> = ups
                    .runner_ups
                    .iter()
                    .filter(|r| ups.chosen.as_ref().map(|c| c.item_id) != Some(r.item_id))
                    .take(3)
                    .map(|r| {
                        let name = items
                            .items
                            .get(r.item_id as usize)
                            .map(|i| i.name.as_str())
                            .unwrap_or("?");
                        let gap = match (&ups.chosen, r.rank.0) {
                            (Some(c), 1) if c.rank.0 == 1 => format!(
                                "{:+.2}%",
                                (r.rank.1 - c.rank.1) / c.rank.1.max(1.0) * 100.0
                            ),
                            _ => format!("score {}", score_label(r.rank)),
                        };
                        format!("{name} ({gap})")
                    })
                    .collect();
                println!(
                    "  {:<10} chosen: {}  runner-ups: {}",
                    ups.slot.name(),
                    chosen_label,
                    if alts.is_empty() {
                        "none".to_string()
                    } else {
                        alts.join(", ")
                    }
                );
            }
        }
    }
    if let Some(path) = save
        && let Some((_, build, _)) = outcome.builds.first()
    {
        let mut skills = serde_json::Map::new();
        for (p, pts) in &build.skills.points {
            skills.insert(p.clone(), serde_json::Value::from(*pts));
        }
        let devos: Vec<serde_json::Value> = build
            .devotions
            .constellations
            .iter()
            .map(|p| serde_json::Value::from(p.clone()))
            .collect();
        let devotion_stars: Vec<serde_json::Value> = build
            .devotions
            .stars
            .iter()
            .map(|p| serde_json::Value::from(p.clone()))
            .collect();
        let mut gear = serde_json::Map::new();
        for (slot, p) in &build.gear.items {
            let mut choice = serde_json::Map::new();
            choice.insert("item".to_string(), serde_json::Value::from(p.clone()));
            for (kind, selections) in [
                ("prefix", &build.gear.prefix),
                ("suffix", &build.gear.suffix),
                ("ascended", &build.gear.ascended),
                ("component", &build.gear.component),
                ("augment", &build.gear.augment),
            ] {
                if let Some(path) = selections.get(slot).filter(|path| !path.is_empty()) {
                    choice.insert(kind.to_string(), serde_json::Value::from(path.clone()));
                }
            }
            if *slot == gd_model::items::Slot::Relic
                && let Some(path) = build.gear.relic_bonus.as_deref()
            {
                choice.insert("relic_bonus".to_string(), serde_json::Value::from(path));
            }
            gear.insert(slot.name().to_string(), serde_json::Value::Object(choice));
        }
        let ms = build
            .main_skill
            .clone()
            .or_else(|| engine.cfg.main_skill.clone());
        let spec = serde_json::json!({
            "classes": build.classes,
            "mastery": build.mastery,
            "attributes": build.attributes,
            "skills": skills,
            "devotions": devos,
            "devotion_stars": devotion_stars,
            "devotion_points_spent": build.devotions.points_spent,
            "gear": gear,
            "main_skill": ms,
            "weapon_swap": "single",
            "enemy_resists": target.resists,
            "enemy_da": target.da,
            "enemy_armor": target.armor,
            "enemy_absorption": target.absorption,
        });
        std::fs::write(path, serde_json::to_string_pretty(&spec)?)?;
        println!("saved spec to {}", path.display());
        println!(
            "per-slot ablation report for this build: gdmm explain {}",
            path.display()
        );
    }
    // the Pareto archive — the full epsilon-nondominated front over the
    // objective dimensions, the preset selection, and the JSON file.
    if let Some(config) = engine.cfg.archive.as_ref() {
        let front = gd_search::archive::Archive::from_entries_with_schema(
            config.clone(),
            engine.cfg.frontier_schema,
            outcome.archive.clone(),
        )
        .map_err(anyhow::Error::msg)?;
        let file = ArchiveFile::from_archive(&front, &target, today_string());
        println!(
            "\n== Pareto archive: {} nondominated builds ==",
            front.len()
        );
        if let Some(schema) = front.schema {
            println!(
                "frontier: {}",
                schema
                    .axes()
                    .iter()
                    .map(|axis| format!(
                        "{}{}",
                        axis.metric.name(),
                        if axis.maximize { "↑" } else { "↓" }
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "epsilon: {}",
                schema
                    .axes()
                    .iter()
                    .map(|axis| format!("{}={}", axis.metric.name(), axis.epsilon))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        } else {
            println!(
                "dimensions: {}",
                gd_search::archive::DIMENSIONS
                    .iter()
                    .map(|d| d.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "epsilon: {}",
                gd_search::archive::DIMENSIONS
                    .iter()
                    .map(|d| format!("{}={}", d.name(), config.epsilon(*d)))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let chosen_preset = preset_enum.or(objective_preset).unwrap_or(Preset::Dps);
        match select_preset(&front, chosen_preset, &balanced_weights) {
            Some(idx) => {
                let e = &front.entries()[idx];
                if let Some(schema) = front.schema {
                    let values = e
                        .point
                        .frontier
                        .map(|projection| {
                            schema
                                .axes()
                                .iter()
                                .enumerate()
                                .map(|(axis, selected)| {
                                    format!(
                                        "{} {:.3}",
                                        selected.metric.name(),
                                        projection.values[axis]
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("  ")
                        })
                        .unwrap_or_else(|| "projection unavailable".to_string());
                    println!(
                        "selection ({}) = entry #{}  {}  hash {:016x}",
                        chosen_preset.name(),
                        idx + 1,
                        values,
                        e.hash
                    );
                } else {
                    println!(
                        "selection ({}) = entry #{}  dps {:.0}  clear {:.3}  survival {:.1}s  burst {:.2}  energy {:.2}  buttons {:.0}  apm {:.0}  farm {:.2}  hash {:016x}",
                        chosen_preset.name(),
                        idx + 1,
                        e.point.dps(),
                        e.point.value(gd_search::archive::Dimension::Clear),
                        e.point.value(gd_search::archive::Dimension::Survival),
                        e.point.value(gd_search::archive::Dimension::Burst),
                        e.point.value(gd_search::archive::Dimension::Energy),
                        e.point.value(gd_search::archive::Dimension::Buttons),
                        e.point.value(gd_search::archive::Dimension::Apm),
                        e.point.value(gd_search::archive::Dimension::Farm),
                        e.hash,
                    );
                }
            }
            None => {
                println!(
                    "selection ({}): no entry satisfies the rule (front empty or below its floor)",
                    chosen_preset.name()
                );
            }
        }
        let all_dims: Vec<gd_search::archive::Dimension> = gd_search::archive::DIMENSIONS.to_vec();
        print!("{}", file.render_table(&all_dims));
        if let Some(path) = archive {
            gd_search::durable_io::write_json_pretty(path, &file).map_err(anyhow::Error::msg)?;
            println!("wrote Pareto archive to {}", path.display());
            println!("render with: gdmm archive {}", path.display());
        }
    }
    Ok(())
}

/// the objective-diverse search driver — `--objective diverse` runs
/// the parallel scalarized chains into one shared archive, then reports the
/// three archive views (as-discovered, after offline epsilon-compaction,
/// preset-selected-from-archive) and the hypervolume against the fixed
/// reference, writes the compacted front to `--front`, and writes the
/// preset-selected headline build as a spec to `--save` (the same spec
/// shape the scalar search saves).
fn parse_hv_dimensions(raw: &str) -> Result<Vec<gd_search::archive::Dimension>> {
    use gd_search::archive::Dimension;
    let mut dims = Vec::new();
    for token in raw.split(',') {
        let token = token.trim();
        if token.is_empty() {
            bail!("--hv-dims must not contain an empty dimension");
        }
        dims.push(
            Dimension::parse(token)
                .ok_or_else(|| anyhow::anyhow!("unknown dimension {token:?} in --hv-dims"))?,
        );
    }
    gd_search::diverse::validate_hv_dims(&dims).map_err(anyhow::Error::msg)?;
    Ok(dims)
}

/// The `--save` spec JSON of one build — the same shape the scalar search
/// writes: the build's allocated points and gear plus the target profile.
fn search_spec_json(
    build: &gd_evaluator::build::Build,
    main_skill: Option<String>,
    target: &gd_model::damage::TargetProfile,
) -> serde_json::Value {
    let mut skills = serde_json::Map::new();
    for (p, pts) in &build.skills.points {
        skills.insert(p.clone(), serde_json::Value::from(*pts));
    }
    let devos: Vec<serde_json::Value> = build
        .devotions
        .constellations
        .iter()
        .map(|p| serde_json::Value::from(p.clone()))
        .collect();
    let devotion_stars: Vec<serde_json::Value> = build
        .devotions
        .stars
        .iter()
        .map(|p| serde_json::Value::from(p.clone()))
        .collect();
    let mut gear = serde_json::Map::new();
    for (slot, p) in &build.gear.items {
        let mut choice = serde_json::Map::new();
        choice.insert("item".to_string(), serde_json::Value::from(p.clone()));
        for (kind, selections) in [
            ("prefix", &build.gear.prefix),
            ("suffix", &build.gear.suffix),
            ("ascended", &build.gear.ascended),
            ("component", &build.gear.component),
            ("augment", &build.gear.augment),
        ] {
            if let Some(path) = selections.get(slot).filter(|path| !path.is_empty()) {
                choice.insert(kind.to_string(), serde_json::Value::from(path.clone()));
            }
        }
        if *slot == gd_model::items::Slot::Relic
            && let Some(path) = build.gear.relic_bonus.as_deref()
        {
            choice.insert("relic_bonus".to_string(), serde_json::Value::from(path));
        }
        gear.insert(slot.name().to_string(), serde_json::Value::Object(choice));
    }
    serde_json::json!({
        "classes": build.classes,
        "mastery": build.mastery,
        "attributes": build.attributes,
        "skills": skills,
        "devotions": devos,
        "devotion_stars": devotion_stars,
        "devotion_points_spent": build.devotions.points_spent,
        "gear": gear,
        "main_skill": main_skill,
        "weapon_swap": "single",
        "enemy_resists": target.resists,
        "enemy_da": target.da,
        "enemy_armor": target.armor,
        "enemy_absorption": target.absorption,
    })
}

#[allow(clippy::too_many_arguments)]
fn search_diverse(
    base: &gd_search::search::SearchConfig,
    ev: &gd_evaluator::build::Evaluator,
    items: &gd_model::items::ItemDb,
    target: &gd_model::damage::TargetProfile,
    chains: usize,
    workers: Option<usize>,
    max_entries: usize,
    evicted_cap: usize,
    interval_secs: u64,
    journal: Option<&std::path::Path>,
    hv_reference: &[String],
    hv_dims: &str,
    bias_dims: &[String],
    bias_strength: f32,
    repair_interval: u64,
    archive: Option<&std::path::Path>,
    preset_enum: Option<gd_search::archive::Preset>,
    balanced_weights: &[f32; 8],
    save: Option<&std::path::Path>,
    init_budget: Option<f64>,
) -> Result<()> {
    use gd_search::archive::{ArchiveFile, Dimension, Preset, select_preset};
    use gd_search::diverse::DiverseConfig;
    if chains == 0 {
        bail!("--chains must be at least 1");
    }
    if max_entries == 0 {
        bail!("--front-cap must be at least 1");
    }
    if !bias_strength.is_finite() || bias_strength < 0.0 {
        bail!("--bias-strength must be a finite non-negative number");
    }
    if repair_interval == 0 {
        bail!("--repair-interval must be at least 1");
    }
    if interval_secs == 0 {
        bail!("--front-checkpoint-secs must be at least 1 second");
    }
    // The fixed hypervolume reference: per-dimension overrides onto the
    // documented defaults, validated before the run.
    let mut reference = gd_search::diverse::default_reference();
    for item in hv_reference {
        let (name, value) = item.split_once('=').ok_or_else(|| {
            anyhow::anyhow!("--hv-reference entries must be \"dim=value\", got {item:?}")
        })?;
        let value: f32 = value.trim().parse().map_err(|_| {
            anyhow::anyhow!("--hv-reference value for {name:?} must be a number, got {value:?}")
        })?;
        if !value.is_finite() {
            bail!("--hv-reference for {name:?} must be finite");
        }
        let dim = Dimension::parse(name.trim())
            .ok_or_else(|| anyhow::anyhow!("unknown dimension {name:?} in --hv-reference"))?;
        reference[dim as usize] = value;
    }
    // The hypervolume's dimension subset.
    let hv_dim_list = parse_hv_dimensions(hv_dims)?;
    // The user-named target dimensions for the repair (raw weights).
    let bias_raw = if bias_dims.is_empty() {
        None
    } else {
        let mut raw = [0.0f32; 8];
        for item in bias_dims {
            let (name, value) = item.split_once('=').ok_or_else(|| {
                anyhow::anyhow!("--bias-dims entries must be \"dim=value\", got {item:?}")
            })?;
            let value: f32 = value.trim().parse().map_err(|_| {
                anyhow::anyhow!("--bias-dims value for {name:?} must be a number, got {value:?}")
            })?;
            if !value.is_finite() {
                bail!("--bias-dims for {name:?} must be finite");
            }
            let dim = Dimension::parse(name.trim())
                .ok_or_else(|| anyhow::anyhow!("unknown dimension {name:?} in --bias-dims"))?;
            raw[dim as usize] = value;
        }
        Some(raw)
    };
    let archive_config = base.archive.as_ref().cloned().unwrap_or_default();
    let cfg = DiverseConfig {
        chain_count: chains,
        workers: workers.unwrap_or_else(gd_search::diverse::default_workers),
        seed: base.seed,
        archive: archive_config,
        max_entries,
        evicted_cap,
        checkpoint: archive.map(|path| gd_search::diverse::CheckpointConfig {
            path: path.to_path_buf(),
            every: std::time::Duration::from_secs(interval_secs),
            target: *target,
            generated: today_string(),
        }),
        journal: journal.map(|p| p.to_path_buf()),
        reference,
        hv_dims: hv_dim_list,
        repair_interval,
        recent_window: gd_search::diverse::DEFAULT_RECENT_WINDOW,
        bias_strength,
        bias_dims: bias_raw,
        init_budget_seconds: init_budget,
    };
    let outcome = gd_search::diverse::run_diverse_search(base, ev, items, &cfg)
        .map_err(anyhow::Error::msg)?;
    let chains_report = outcome
        .chains
        .iter()
        .map(|c| {
            format!(
                "  {:<22} init {}/{} infeasible {:>2} ({:>6.2}s) candidates {:>7} infeasible {:>7} iters {:>7} accepted {:>7} projection-skips {:>7} inserts {:>6} search {:>6.2}s bias {:>4} reseeds {:>4} best {:.1}",
                c.name,
                c.initializations_completed,
                c.initializations_started,
                c.infeasible_initializations,
                c.initialization_runtime.as_secs_f64(),
                c.candidates_generated,
                c.infeasible_candidates,
                c.iterations,
                c.accepted,
                c.projection_skips,
                c.inserts,
                c.search_runtime.as_secs_f64(),
                c.bias_events,
                c.reseeds,
                c.best_fitness
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    println!("\n== objective-diverse search ==");
    println!(
        "chains: {} (workers {})",
        outcome.chains.len(),
        workers.unwrap_or_else(gd_search::diverse::default_workers)
    );
    println!("{chains_report}");
    let per_chain = outcome
        .shared_stats
        .per_chain_inserts
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{}={n}", outcome.chains[i].name))
        .collect::<Vec<_>>()
        .join(" ");
    println!(
        "shared archive: {} attempts, {} successes, {} rejected, {} evictions, {} entries, {} cells ({per_chain})",
        outcome.shared_stats.attempts,
        outcome.shared_stats.inserts,
        outcome.shared_stats.rejected,
        outcome.shared_stats.evictions,
        outcome.shared_stats.entries,
        outcome.shared_stats.cells
    );
    println!(
        "archive rejections: non-finite={} duplicate-hash={} cell-representative={} dominated={}",
        outcome.shared_stats.rejected_non_finite,
        outcome.shared_stats.rejected_duplicate_hash,
        outcome.shared_stats.rejected_cell_representative,
        outcome.shared_stats.rejected_dominated
    );
    println!(
        "archive accepted deltas: replacements={} dominance-removals={} capacity-evictions={}",
        outcome.shared_stats.replacements,
        outcome.shared_stats.dominance_removals,
        outcome.shared_stats.evictions
    );
    println!(
        "evicted history retained: {} (cap {})",
        outcome.shared_stats.evicted_retained, evicted_cap
    );
    // The three views.
    println!("\n== view 1: archive-as-discovered ==");
    print_archive_view(&outcome.discovered);
    println!("\n== view 2: archive-after-offline-epsilon-compaction ==");
    print_archive_view(&outcome.compacted);
    // Hypervolume against the fixed reference.
    println!(
        "\n== hypervolume ({} vs fixed reference {}) ==",
        outcome
            .hv_dims
            .iter()
            .map(|d| d.name())
            .collect::<Vec<_>>()
            .join(","),
        gd_search::archive::DIMENSIONS
            .iter()
            .map(|d| format!("{}={}", d.name(), outcome.hv_reference[*d as usize]))
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!("  as-discovered: {:.4}", outcome.hv_discovered);
    println!("  after compaction: {:.4}", outcome.hv_compacted);
    // View 3: the preset selection from the compacted front.
    let chosen_preset = preset_enum.unwrap_or(Preset::Balanced);
    println!("\n== view 3: preset-selected-from-archive (compacted front) ==");
    match select_preset(&outcome.compacted, chosen_preset, balanced_weights) {
        Some(idx) => {
            let e = &outcome.compacted.entries()[idx];
            if let Some(schema) = outcome.compacted.schema {
                let values = e
                    .point
                    .frontier
                    .map(|projection| {
                        schema
                            .axes()
                            .iter()
                            .enumerate()
                            .map(|(axis, selected)| {
                                format!("{} {:.3}", selected.metric.name(), projection.values[axis])
                            })
                            .collect::<Vec<_>>()
                            .join("  ")
                    })
                    .unwrap_or_else(|| "projection unavailable".to_string());
                println!(
                    "selection ({}) = entry #{}  {}  hash {:016x}",
                    chosen_preset.name(),
                    idx + 1,
                    values,
                    e.hash
                );
            } else {
                println!(
                    "selection ({}) = entry #{}  dps {:.0}  clear {:.3}  survival {:.1}s  burst {:.2}  energy {:.2}  buttons {:.0}  apm {:.0}  farm {:.2}  hash {:016x}",
                    chosen_preset.name(),
                    idx + 1,
                    e.point.dps(),
                    e.point.value(Dimension::Clear),
                    e.point.value(Dimension::Survival),
                    e.point.value(Dimension::Burst),
                    e.point.value(Dimension::Energy),
                    e.point.value(Dimension::Buttons),
                    e.point.value(Dimension::Apm),
                    e.point.value(Dimension::Farm),
                    e.hash,
                );
            }
            if let Some(path) = save {
                let spec = search_spec_json(
                    &e.build,
                    e.build
                        .main_skill
                        .clone()
                        .or_else(|| base.main_skill.clone()),
                    target,
                );
                std::fs::write(path, serde_json::to_string_pretty(&spec)?)?;
                println!("saved spec to {}", path.display());
            }
        }
        None => {
            println!(
                "selection ({}): no entry satisfies the rule (front empty or below its floor)",
                chosen_preset.name()
            );
            if save.is_some() {
                eprintln!(
                    "note: --save requested but the {} selection found no entry; nothing written",
                    chosen_preset.name()
                );
            }
        }
    }
    let all_dims: Vec<Dimension> = gd_search::archive::DIMENSIONS.to_vec();
    let compacted_file = ArchiveFile::from_archive(&outcome.compacted, target, today_string());
    if let Some(path) = archive {
        gd_search::durable_io::write_json_pretty(path, &compacted_file)
            .map_err(anyhow::Error::msg)?;
        println!("wrote compacted Pareto front to {}", path.display());
        println!("render with: gdmm archive {}", path.display());
    }
    print!("{}", compacted_file.render_table(&all_dims));
    Ok(())
}

/// Print one archive view's summary line (the shared print of the three
/// views' entry counts and cells).
fn print_archive_view(archive: &gd_search::archive::Archive) {
    let cells: std::collections::HashSet<Vec<i64>> = archive
        .entries()
        .iter()
        .map(|e| archive.config.cell(&e.point))
        .collect();
    println!("{} entries, {} cells", archive.len(), cells.len());
}

fn today_string() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Resolve record paths from name tags/fragments: itemNameTag, skillName,
/// affixNameTag — the bridge between GrimTools IDs and local records.
fn resolve(
    game_dir: &std::path::Path,
    query: &str,
    type_name: Option<&str>,
    limit: usize,
    show: bool,
) -> Result<()> {
    use gd_data::record::FieldValue;

    let store = gd_model::store::load_store(game_dir)?;
    print!("{}", store.provenance.render());
    let q = query.to_ascii_lowercase();
    let mut hits = 0usize;
    let mut exact = false;
    let mut by_field: std::collections::BTreeMap<String, Vec<(String, String)>> =
        Default::default();
    for rec in store.records.values() {
        if let Some(t) = type_name
            && t != rec.type_name
        {
            continue;
        }
        if rec.path.to_ascii_lowercase() == q {
            exact = true;
            println!("== {} ==", rec.path);
            for f in &rec.fields {
                let vals: Vec<String> = f
                    .values
                    .iter()
                    .map(|v| match v {
                        FieldValue::Str(s) => format!("\"{s}\""),
                        FieldValue::Float(x) => format!("{x}"),
                        FieldValue::UInt(u) => format!("{u}"),
                    })
                    .collect();
                println!("  {} = [{}]", f.name, vals.join(", "));
            }
            continue;
        }
        if rec.path.to_ascii_lowercase().contains(&q) {
            hits += 1;
            if show {
                println!("== {} ==", rec.path);
                for f in &rec.fields {
                    let vals: Vec<String> = f
                        .values
                        .iter()
                        .map(|v| match v {
                            FieldValue::Str(s) => format!("\"{s}\""),
                            FieldValue::Float(x) => format!("{x}"),
                            FieldValue::UInt(u) => format!("{u}"),
                        })
                        .collect();
                    println!("  {} = [{}]", f.name, vals.join(", "));
                }
                continue;
            }
            by_field
                .entry("path".to_string())
                .or_default()
                .push((rec.path.clone(), rec.type_name.clone()));
        }
        for f in &rec.fields {
            if !NAME_FIELDS.contains(&f.name.as_str()) {
                continue;
            }
            for v in &f.values {
                let FieldValue::Str(s) = v else { continue };
                if s.to_ascii_lowercase().contains(&q) {
                    hits += 1;
                    by_field.entry(f.name.clone()).or_default().push((
                        rec.path.clone(),
                        format!("{} [{}]", store.display_name(s).unwrap_or("?"), s),
                    ));
                }
            }
        }
    }
    for (field, field_hits) in by_field {
        println!("== {field} ({}) ==", field_hits.len());
        for (path, name) in field_hits.iter().take(limit) {
            println!("  {path}  # {name}");
        }
    }
    if hits == 0 && !exact {
        let mut names: Vec<String> = Vec::new();
        for rec in store.records.values() {
            if let Some(t) = type_name
                && t != rec.type_name
            {
                continue;
            }
            for f in &rec.fields {
                if !NAME_FIELDS.contains(&f.name.as_str()) {
                    continue;
                }
                for v in &f.values {
                    let FieldValue::Str(s) = v else { continue };
                    let Some(display) = store.display_name(s) else {
                        continue;
                    };
                    if display != "?" && !display.is_empty() {
                        names.push(format!("{display} ({})", rec.path));
                    }
                }
            }
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        bail!(
            "no matches for {query:?}{} (resolve searches record paths and raw name tags)",
            gd_cli::suggest::suffix(query, names, 3)
        );
    }
    Ok(())
}

/// The record fields that carry names `resolve` searches and suggests from:
/// the tag home of items, skills, affixes, and constellations.
const NAME_FIELDS: [&str; 6] = [
    "itemNameTag",
    "skillName",
    "skillDisplayName",
    "affixNameTag",
    "constellationDisplayTag",
    "lootRandomizerName",
];

/// The record fields that carry GrimTools name tags; `description` is the
/// name-tag home of components, enchants and relics (their DBRs have no
/// itemNameTag).
const TAG_FIELDS: [&str; 7] = [
    "itemNameTag",
    "affixNameTag",
    "lootRandomizerName",
    "skillName",
    "skillDisplayName",
    "description",
    "itemNameOnly",
];

/// Map GrimTools name tags to candidate local records (see [`Command::MapTags`]).
/// The output feeds the scripts/gt-builds-convert.py converter, which picks
/// the candidate whose numeric fields match the GrimTools entry.
fn map_tags(
    game_dir: &std::path::Path,
    tags_file: &std::path::Path,
    out: Option<&std::path::Path>,
) -> Result<()> {
    let store = gd_model::store::load_store(game_dir)?;
    eprint!("{}", store.provenance.render());
    let request: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(tags_file)?)
        .with_context(|| format!("bad tags file {}", tags_file.display()))?;
    let tags: Vec<String> = request["tags"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("tags file must be {{\"tags\": [...]}}"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow::anyhow!("every tag must be a string"))
        })
        .collect::<Result<_>>()?;
    let mut by_tag: std::collections::BTreeMap<String, Vec<serde_json::Value>> = Default::default();
    let exact_paths: std::collections::HashSet<&str> = tags
        .iter()
        .filter(|t| t.contains('/') && t.ends_with(".dbr"))
        .map(String::as_str)
        .collect();
    for rec in store.records.values() {
        if exact_paths.contains(rec.path.as_str()) {
            by_tag
                .entry(rec.path.clone())
                .or_default()
                .push(record_candidate(rec));
        }
        for f in &rec.fields {
            if !TAG_FIELDS.contains(&f.name.as_str()) {
                continue;
            }
            for v in &f.values {
                let gd_data::record::FieldValue::Str(s) = v else {
                    continue;
                };
                if tags.iter().any(|t| t == s) {
                    by_tag
                        .entry(s.clone())
                        .or_default()
                        .push(record_candidate(rec));
                }
            }
        }
    }
    let mut missing: Vec<&str> = tags
        .iter()
        .map(String::as_str)
        .filter(|t| !by_tag.contains_key(*t))
        .collect();
    missing.sort_unstable();
    let mut map = serde_json::Map::new();
    for tag in &tags {
        map.insert(
            tag.clone(),
            serde_json::Value::Array(by_tag.get(tag).cloned().unwrap_or_default()),
        );
    }
    let queries = request["queries"].as_array().cloned().unwrap_or_default();
    for (qi, query) in queries.iter().enumerate() {
        let fields = query["fields"].as_object().ok_or_else(|| {
            anyhow::anyhow!("every query must be {{\"fields\": {{name: [values]}}}}")
        })?;
        let mut hits: Vec<serde_json::Value> = Vec::new();
        for rec in store.records.values() {
            let mut ok = true;
            for (name, values) in fields {
                let wanted: Vec<&serde_json::Value> = values
                    .as_array()
                    .map(|v| v.iter().collect())
                    .unwrap_or_default();
                let Some(field) = rec.fields.iter().find(|f| &f.name == name) else {
                    ok = false;
                    break;
                };
                if !field.values.iter().any(|v| {
                    wanted.iter().any(|w| match (v, w) {
                        (gd_data::record::FieldValue::Float(x), serde_json::Value::Number(n)) => {
                            (x - n.as_f64().unwrap_or(f64::NAN) as f32).abs() < 0.51
                        }
                        (gd_data::record::FieldValue::UInt(x), serde_json::Value::Number(n)) => {
                            *x as f64 == n.as_f64().unwrap_or(f64::NAN)
                        }
                        (gd_data::record::FieldValue::Str(s), serde_json::Value::String(w)) => {
                            s == w
                        }
                        _ => false,
                    })
                }) {
                    ok = false;
                    break;
                }
            }
            if ok {
                hits.push(record_candidate(rec));
            }
        }
        map.insert(format!("_query{qi}"), serde_json::Value::Array(hits));
    }
    map.insert(
        "_missing".to_string(),
        serde_json::Value::Array(
            missing
                .iter()
                .map(|s| serde_json::Value::String(s.to_string()))
                .collect(),
        ),
    );
    let json = serde_json::Value::Object(map);
    match out {
        Some(path) => {
            std::fs::write(path, serde_json::to_string_pretty(&json)?)
                .with_context(|| format!("writing {}", path.display()))?;
        }
        None => println!("{json}"),
    }
    Ok(())
}

fn record_candidate(rec: &gd_data::record::Record) -> serde_json::Value {
    use gd_data::record::FieldValue;
    let fields: serde_json::Value = serde_json::Value::Object(
        rec.fields
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    serde_json::Value::Array(
                        f.values
                            .iter()
                            .map(|v| match v {
                                FieldValue::Float(x) => serde_json::json!(x),
                                FieldValue::UInt(u) => serde_json::json!(u),
                                FieldValue::Str(s) => serde_json::json!(s),
                            })
                            .collect(),
                    ),
                )
            })
            .collect(),
    );
    serde_json::json!({
        "path": rec.path,
        "class": rec.type_name,
        "fields": fields,
    })
}

/// Per-hit damage and DPS of a skill at every level, with no gear and no
/// other skills — the minimal setup for validating the damage pipeline
/// against in-game tooltips (level-100 char, both masteries maxed).
#[allow(clippy::too_many_arguments)]
fn tooltip(
    game_dir: &std::path::Path,
    class1: &str,
    class2: &str,
    skill: &str,
    weapon: Option<&str>,
    aps: f32,
    enemy_da: f32,
    enemy_armor: f32,
    enemy_absorption: f32,
) -> Result<()> {
    use gd_evaluator::build::{Build, Evaluator};
    use gd_model::charsheet::CharConfig;

    let target = make_target(
        [0.0; gd_model::damage::N_TYPES],
        enemy_da,
        enemy_armor,
        enemy_absorption,
        false,
    )?;
    if !aps.is_finite() || aps <= 0.0 {
        bail!("APS must be a positive finite number (got {aps})");
    }
    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let c1 = parse_class(&store, class1)?;
    let c2 = parse_class(&store, class2)?;
    if c1 == c2 {
        bail!("tooltip requires two distinct masteries");
    }

    let hit = trees
        .iter()
        .filter(|t| t.id == c1 || t.id == c2)
        .flat_map(|t| t.skills.iter())
        .find(|sk| {
            sk.path == skill
                || sk
                    .name
                    .to_ascii_lowercase()
                    .contains(&skill.to_ascii_lowercase())
        })
        .ok_or_else(|| anyhow::anyhow!("no skill matches {skill:?}"))?;
    let path = hit.path.clone();
    let max_level = hit.ultimate.max(hit.max_level);
    println!("skill path: {}", hit.path);
    if let Some(w) = weapon
        && let Some(it) = items.items.iter().find(|it| it.path.contains(w))
    {
        println!("DEBUG item {} conversions: {:?}", it.path, it.conversions);
    }
    let weapon_path = if let Some(w) = weapon {
        let wp = items
            .items
            .iter()
            .find(|it| it.path == w)
            .or_else(|| {
                items
                    .items
                    .iter()
                    .find(|it| it.path.ends_with(&format!("/{w}.dbr")))
            })
            .or_else(|| items.items.iter().find(|it| it.path.contains(w)))
            .or_else(|| {
                items.items.iter().find(|it| {
                    it.name
                        .to_ascii_lowercase()
                        .contains(&w.to_ascii_lowercase())
                })
            })
            .map(|it| it.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no weapon matches {w:?}"))?;
        println!("weapon: {wp}");
        Some(wp)
    } else {
        None
    };
    println!(
        "{} {} — {} levels 1..={max_level}, no gear, no other skills, target resists 0 DA {} armor {} absorption {}, unarmed APS {aps}",
        trees
            .iter()
            .find(|t| t.id == c1)
            .map(|t| t.name.as_str())
            .unwrap_or("?"),
        trees
            .iter()
            .find(|t| t.id == c2)
            .map(|t| t.name.as_str())
            .unwrap_or("?"),
        hit.name,
        target.da,
        target.armor,
        target.absorption
    );

    if std::env::var("GDMM_DEBUG").is_ok() {
        for it in items.items.iter().filter(|i| i.path.contains("d104_gun2h")) {
            println!("DEBUG item {} bonuses {:?}", it.path, it.skill_bonuses);
        }
    }
    let mut ev = Evaluator {
        trees: &trees,
        items: &items,
        vocab: &vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    let char_cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
    println!("{:<5} {:>10} {:>10}", "lvl", "per_hit", "dps");
    let mut first_breakdown = None;
    for level in 1..=max_level {
        let mut build = Build {
            classes: [c1, c2],
            mastery: [50, 50],
            ..Default::default()
        };
        build.skills.points.insert(path.clone(), level);
        if let Some(wp) = &weapon_path {
            build
                .gear
                .items
                .insert(gd_model::items::Slot::MainHand, wp.clone());
        }
        let res = ev.evaluate_target(&build, Some(&path), &target, &char_cfg);
        // dps = per_hit * crit_mult * rate. Recover per-hit damage using the
        // evaluator's modeled rate, then apply the caller's unarmed APS
        // override (equipped weapons continue to use their modeled base APS).
        // The crit multiplier is the OUTGOING one the evaluator applies to
        // the hit (character OA vs the target's DA) — never the sheet's
        // self-vs-self crit multiplier.
        let crit_mult =
            gd_model::damage::crit_mult(res.sheet.oa, target.da, res.sheet.crit_damage_pct);
        let per_hit = res.dps / (crit_mult * res.rate);
        let rate = if weapon_path.is_none() {
            aps * res.sheet.attack_speed_pct / 100.0
        } else {
            res.rate
        };
        println!(
            "{level:<5} {:>10.1} {:>10.1}  rate {rate:.2}",
            per_hit,
            per_hit * crit_mult * rate
        );
        if first_breakdown.is_none() {
            first_breakdown = Some(res.dmg_breakdown);
        }
    }
    if let Some(bd) = first_breakdown {
        use gd_model::damage::TYPE_NAMES;
        let parts: Vec<String> = bd
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 0.01)
            .map(|(t, v)| format!("{} {v:.1}", TYPE_NAMES[t]))
            .collect();
        println!("per-hit (level 1): {}", parts.join(" + "));
    }
    Ok(())
}

/// Evaluate an arbitrary build from a JSON spec:
/// {
///   "classes": ["demo", "arcanist"],
///   "mastery": [50, 50],
///   "attributes": [phys, cunning, spirit],
///   "skills": { "Grenado": 26, "High Impact": 22 },
///   "devotions": ["Bat", "Kraken"],
///   "gear": { "MainHand": "records/items/...dbr" },
///   "main_skill": "grenado",
///   "weapon_swap": "single",
///   "difficulty": "ascendant",
///   "enemy_resists": [0,0,0,0,0,0,0,0,0,0],
///   "enemy_da": 0, "enemy_armor": 0, "enemy_absorption": 0
/// }
///
/// The spec may carry a `"data_fingerprint"` (emitted by `import-save` and
/// by search `--save`); when it does not match the loaded data, the roll
/// interpretation is version-mismatched and this is reported loudly.
///
/// `"weapon_swap"` is the explicit weapon-swap marker: `"single"` (the
/// default; the only modeled configuration — the 14-slot model is one
/// active weapon set). Any other value, or a `"secondary_gear"` block,
/// declares a secondary set; the validator emits `WeaponSwapUnsupported`
/// and the build is evaluated with the primary set only.
fn evaluate_spec_file(
    game_dir: &std::path::Path,
    spec_path: &std::path::Path,
    roll_mode: gd_model::rolls::RollMode,
    rotation: Option<&gd_rotation::RotationConfig>,
    scenarios: Option<&str>,
) -> Result<()> {
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let difficulty = build_spec_difficulty(&spec)?;

    let mut model = load_model(game_dir)?;
    let loaded_fingerprint = model.store.provenance.fingerprint();

    // Version provenance: roll ranges and record values are only meaningful
    // against the data version that produced them. A spec whose fingerprint
    // differs from the loaded data is evaluated but flagged loudly.
    if let Some(fp) = spec.get("data_fingerprint").and_then(|v| v.as_str()) {
        if fp != loaded_fingerprint {
            eprintln!(
                "warning: spec {} carries data fingerprint {fp}, but the loaded data is \
                 {loaded_fingerprint}; roll ranges and record values are interpreted against the \
                 loaded version",
                spec_path.display()
            );
        } else {
            println!("spec fingerprint matches the loaded data ({fp})");
        }
    }
    if let Some(version) = spec.get("game_version").and_then(|v| v.as_str()) {
        println!(
            "spec game version: {version} (loaded: {})",
            model.store.provenance.game_version
        );
    }
    println!("roll mode: {}", roll_mode.label());

    let (build, main_skill, target, char_cfg) = parse_build_spec(
        &spec,
        &model.store,
        &mut model.vocab,
        &mut model.trees,
        &model.items,
        &model.devotions,
    )?;
    if roll_mode == gd_model::rolls::RollMode::Imported && build.rolls.is_empty() {
        eprintln!(
            "warning: roll mode imported, but the spec carries no per-slot roll seeds; evaluating at nominal values"
        );
    }
    let devotion_rules = gd_model::devotions::DevotionRules::new(
        &model.devotions.constellations,
        &model.devotions.affinity,
        &model.devotions.names,
    );
    let validator =
        gd_model::validation::BuildValidator::new(&model.trees, &model.items, devotion_rules);
    let violations = validator.validate(&build);
    let errors: Vec<String> = violations
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Error)
        .map(ToString::to_string)
        .collect();
    if !errors.is_empty() {
        bail!("invalid build:\n  {}", errors.join("\n  "));
    }
    // Warning-level spec checks: the weapon-swap stance (a secondary
    // weapon set is not modeled) and an unresolvable main skill.
    let mut warnings: Vec<String> = violations
        .iter()
        .filter(|v| v.severity == gd_model::validation::Severity::Warning)
        .map(ToString::to_string)
        .collect();
    warnings.extend(
        validator
            .validate_weapon_swap(secondary_set_present(&spec))
            .iter()
            .map(ToString::to_string),
    );
    for w in &warnings {
        eprintln!("warning: {w}");
    }

    if std::env::var("GDMM_DEBUG").is_ok() {
        for it in model
            .items
            .items
            .iter()
            .filter(|i| i.path.contains("d104_gun2h"))
        {
            println!("DEBUG item {} bonuses {:?}", it.path, it.skill_bonuses);
        }
    }
    let context = SessionContext {
        target,
        rotation: rotation.cloned(),
        ..SessionContext::default()
    };
    with_evaluation_session(model, build, roll_mode, context, None, |session| {
        let res = session.evaluate().map_err(anyhow::Error::msg)?;
        let build = session.current();
        let assumptions = session.assumptions();
        let ev = session.runtime().evaluator();
        let target = assumptions.target;
        if let Some(rot) = assumptions.rotation.as_ref() {
            print_execution_matrix(ev, build, main_skill.as_deref(), &target, &char_cfg, rot);
        }
        gd_evaluator::build::print_result(ev.vocab, &res);
        let resistance_sheet = difficulty.sheet_resistances(&res.sheet);
        println!("== resistance sheet ({difficulty:?}) ==");
        for t in 0..gd_model::damage::N_TYPES {
            println!(
                "  {:10} raw_uncapped {:>6.1}%  post_penalty_uncapped {:>6.1}%  displayed {:>5.1}% / cap {:.0}%",
                gd_model::damage::type_name(t as u8),
                resistance_sheet.raw_uncapped[t],
                resistance_sheet.effective_uncapped[t],
                resistance_sheet.displayed[t],
                resistance_sheet.caps[t]
            );
        }
        println!(
            "sheet_acceptance(primary resists capped after penalty): {}",
            resistance_sheet.primary_resists_capped
        );
        println!(
            "fitness(resists_ok, dps) = ({}, {:.0})",
            res.resists_ok, res.dps
        );
        if let Some(list) = scenarios {
            let scenarios = gd_survival::Scenario::parse_list(list).map_err(anyhow::Error::msg)?;
            let cfg = gd_survival::SurvivalConfig {
                scenarios: gd_survival::Scenario::PRESETS
                    .iter()
                    .filter(|n| scenarios.iter().any(|s| s.name == **n))
                    .filter_map(|n| gd_survival::ScenarioSpec::preset(n))
                    .collect(),
                difficulty,
                ..gd_survival::SurvivalConfig::default()
            };
            let report = gd_survival::evaluate_survival(
                ev,
                &build,
                main_skill.as_deref(),
                &char_cfg,
                &cfg,
                assumptions.rotation.as_ref(),
            );
            println!("== scenario survival ==");
            // CC resists are not part of the survival model because they are
            // opponent-dependent, so the defense line no
            // longer prints the generic/per-type resist segment — none of it
            // feeds any survival computation. The sheet (`gdmm sheet`) remains
            // the place to inspect those values.
            println!(
                "defense: life {:.0}  DA {:.0}  armor {:.0} ({:.1}% absorption)  leech {:.1}%  block {:.0} ({:.0}%, {:.2}s effective from {:.2}s at {:+.0}%)  dodge {:.1}%  absorbed {:.0} + {:.1}%",
                report.defense.life,
                report.defense.da,
                report.defense.armor,
                report.defense.absorption,
                report.defense.life_leech_pct,
                report.defense.block,
                report.defense.block_chance,
                report.defense.effective_block_recovery_seconds(),
                report.defense.block_recovery_seconds,
                report.defense.block_recovery_reduction_pct,
                report.defense.dodge_pct,
                report.defense.damage_absorbed,
                report.defense.damage_absorbed_pct,
            );
            // Energy absorption is energy
            // INCOME only (`AddManaSlow`), never mitigation; reported per
            // scenario below, never subtracted from incoming damage.
            if report.defense.energy_absorption_pct > 0.0 {
                let max_income = report
                    .scores
                    .outcomes
                    .iter()
                    .map(|o| o.energy_absorbed_per_sec)
                    .fold(0.0f32, f32::max);
                println!(
                    "energy absorb: +{:.0}% of attack magnitude -> ~{:.0} energy/s at worst-case incoming (report-only sustain; never reduces damage)",
                    report.defense.energy_absorption_pct, max_income
                );
            }
            if report.circuit_breakers.is_empty() {
                println!("circuit breakers: none allocated");
            } else {
                println!("circuit breakers:");
                for cb in &report.circuit_breakers {
                    println!(
                        "  {:<40} {:>14} window {:>4.1}s cooldown {:>5.1}s windows {}",
                        cb.path,
                        cb.trigger.label(),
                        cb.window_seconds.max(0.0),
                        cb.cooldown_seconds,
                        cb.schedule.len()
                    );
                }
            }
            print_survival_scores(&report.scores);
        }
        print!(
            "{}",
            render_session_result_assumptions(&assumptions, ev, build, main_skill.as_deref(), &res,)
        );
        Ok(())
    })
}

/// Resolve a devotion name fragment to a constellation path: an exact record
/// path, then a record-path suffix match, then display-name substring
/// matches (sorted deterministically — a unique match wins, an ambiguous
/// fragment is an error instead of an arbitrary pick).
fn resolve_devotion_fragment<'a>(
    devotions: &'a gd_model::devotions::DevotionDb,
    frag: &str,
) -> Result<&'a str> {
    if let Some(p) = devotions.constellations.keys().find(|p| p.as_str() == frag) {
        return Ok(p);
    }
    let frag = frag.to_ascii_lowercase();
    let exact_suffix: Vec<&'a str> = devotions
        .names
        .iter()
        .filter(|(p, _)| p.ends_with(&format!("/{frag}.dbr")))
        .map(|(p, _)| p.as_str())
        .collect();
    if exact_suffix.len() == 1 {
        return Ok(exact_suffix[0]);
    }
    let mut by_name: Vec<&'a str> = devotions
        .names
        .iter()
        .filter(|(_, n)| n.to_ascii_lowercase().contains(&frag))
        .map(|(p, _)| p.as_str())
        .collect();
    by_name.sort_unstable();
    let mut by_path: Vec<&'a str> = devotions
        .constellations
        .keys()
        .filter(|p| p.to_ascii_lowercase().contains(&frag))
        .map(String::as_str)
        .collect();
    by_path.sort_unstable();
    let mut all: Vec<&'a str> = by_name
        .into_iter()
        .chain(by_path)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    match all.len() {
        0 => Err(anyhow::anyhow!("no devotion matches {frag:?}")),
        1 => Ok(all[0]),
        _ => {
            all.truncate(8);
            Err(anyhow::anyhow!(
                "devotion fragment {frag:?} is ambiguous; matches: {}",
                all.join(", ")
            ))
        }
    }
}

/// The constellation layout of a build spec: either the `devotions` list
/// (name fragments resolved to constellation paths) or `devotion_stars`
/// (exact star paths grouped back into their complete constellations — a
/// partial selection is rejected because paths are constellation-
/// granular).
fn layout_from_spec(
    spec: &serde_json::Value,
    devotions: &gd_model::devotions::DevotionDb,
) -> Result<Vec<String>> {
    let mut layout: Vec<String> = Vec::new();
    if let Some(devotions_value) = spec.get("devotions") {
        let list = devotions_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotions must be an array"))?;
        for name in list {
            let frag = name
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion names must be strings"))?
                .to_ascii_lowercase();
            let path = resolve_devotion_fragment(devotions, &frag)?;
            if layout.iter().any(|p| p == path) {
                bail!("duplicate devotion {frag:?}");
            }
            layout.push(path.to_string());
        }
    }
    if let Some(stars_value) = spec.get("devotion_stars") {
        if !layout.is_empty() {
            bail!("build spec cannot contain both devotions and devotion_stars");
        }
        let list = stars_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotion_stars must be an array"))?;
        let mut star_constellation: std::collections::HashMap<&str, &str> =
            std::collections::HashMap::new();
        for (cpath, stars) in &devotions.constellations {
            for s in stars {
                if let Some(prev) = star_constellation.insert(s.as_str(), cpath.as_str())
                    && prev != cpath.as_str()
                {
                    bail!(
                        "devotion star {s:?} belongs to multiple constellations ({prev:?}, {cpath:?})"
                    );
                }
            }
        }
        let mut per_constellation: std::collections::BTreeMap<&str, Vec<&str>> =
            std::collections::BTreeMap::new();
        for value in list {
            let path = value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion star paths must be strings"))?;
            let cpath = star_constellation.get(path).ok_or_else(|| {
                anyhow::anyhow!("devotion star {path:?} is not part of any constellation")
            })?;
            per_constellation.entry(cpath).or_default().push(path);
        }
        for (cpath, stars) in &per_constellation {
            let full = devotions
                .constellations
                .get(*cpath)
                .ok_or_else(|| anyhow::anyhow!("constellation {cpath:?} vanished"))?;
            if stars.len() != full.len() {
                bail!(
                    "devotion star selection touches constellation {cpath:?} partially \
                     ({}/{} stars); devotion paths are constellation-granular — select whole \
                     constellations or use the devotions list",
                    stars.len(),
                    full.len()
                );
            }
            layout.push((*cpath).to_string());
        }
    }
    if layout.is_empty() {
        bail!("build spec has no devotions or devotion_stars layout");
    }
    layout.sort();
    Ok(layout)
}

/// The display name of a star skill: its skillDisplayName tag resolved
/// through the localization table, else the record basename.
fn star_name(store: &gd_model::store::Store, path: &str) -> String {
    store
        .get(path)
        .and_then(|rec| {
            rec.fields.iter().find_map(|f| {
                if f.name != "skillDisplayName" {
                    return None;
                }
                f.values.iter().find_map(|v| match v {
                    gd_data::record::FieldValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
            })
        })
        .and_then(|tag| store.display_name(tag))
        .map(str::to_string)
        .unwrap_or_else(|| {
            path.rsplit('/')
                .next()
                .unwrap_or(path)
                .trim_end_matches(".dbr")
                .to_string()
        })
}

/// `gdmm path`: print the devotion construction/respec sequence for a build
/// spec's final layout, walking every prefix through the shared
/// `DevotionRules`. Unreachable layouts get a blocking-affinity report, never
/// a silent "impossible".
fn devotion_path(game_dir: &Path, spec_path: &Path, from_path: Option<&Path>) -> Result<()> {
    use gd_model::devotions::AFFINITY_NAMES;
    use gd_model::devpath::{DevPathEdit, DevPathFailure, DevPathPlan};

    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let from_spec: Option<serde_json::Value> = match from_path {
        Some(p) => Some(
            serde_json::from_str(&std::fs::read_to_string(p)?)
                .with_context(|| format!("bad build spec {}", p.display()))?,
        ),
        None => None,
    };
    let LoadedModel {
        store, devotions, ..
    } = load_model(game_dir)?;
    let rules = gd_model::devotions::DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let to = layout_from_spec(&spec, &devotions)?;
    let from = match &from_spec {
        Some(fs) => layout_from_spec(fs, &devotions)?,
        None => Vec::new(),
    };

    let layout_cost = |layout: &[String]| -> u32 {
        layout
            .iter()
            .map(|p| {
                devotions
                    .constellations
                    .get(p)
                    .map_or(0, |s| s.len() as u32)
            })
            .sum()
    };
    let mut pool = [0.0f32; 5];
    let print_pool = |pool: &[f32; 5]| -> String {
        let parts: Vec<String> = (0..5)
            .filter(|&k| pool[k] > 0.0)
            .map(|k| format!("{} {:.1}", AFFINITY_NAMES[k], pool[k]))
            .collect();
        if parts.is_empty() {
            "none".to_string()
        } else {
            parts.join(", ")
        }
    };

    println!(
        "target layout: {} constellations, {} points ({} star(s))",
        to.len(),
        layout_cost(&to),
        to.iter()
            .map(|p| devotions.constellations.get(p).map_or(0, Vec::len))
            .sum::<usize>()
    );
    for p in &to {
        println!(
            "  {}  ({})",
            devotions.names.get(p).cloned().unwrap_or_else(|| p.clone()),
            p
        );
    }
    if from.is_empty() {
        println!("start layout: zero devotion points");
    } else {
        println!(
            "start layout: {} constellations, {} points",
            from.len(),
            layout_cost(&from)
        );
        for p in &from {
            println!(
                "  {}  ({})",
                devotions.names.get(p).cloned().unwrap_or_else(|| p.clone()),
                p
            );
        }
    }

    // The plan: pure construction from zero, or a minimum-edit respec from
    // the given current layout.
    let plan: Result<DevPathPlan, DevPathFailure> = if from.is_empty() {
        gd_model::devpath::construct(&rules, &from, &to).map(|order| DevPathPlan {
            edits: order.into_iter().map(DevPathEdit::Add).collect(),
        })
    } else {
        gd_model::devpath::respec(&rules, &from, &to)
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(DevPathFailure::IllegalTarget(violations)) => {
            println!("\n== target layout is NOT a legal final layout ==");
            for v in &violations {
                println!("  {v:?}");
            }
            bail!("target layout fails the shared DevotionRules");
        }
        Err(DevPathFailure::IllegalStart(violations)) => {
            println!("\n== start layout is NOT a legal final layout ==");
            for v in &violations {
                println!("  {v:?}");
            }
            bail!("start layout fails the shared DevotionRules");
        }
        Err(DevPathFailure::NotPureAdd) => {
            bail!(
                "the start layout contains constellations outside the target; use --from-layout with the respec path"
            );
        }
        Err(DevPathFailure::Unreachable(blockers)) => {
            print_blockers(&blockers);
            bail!("no legal devotion sequence reaches the target layout");
        }
        Err(DevPathFailure::SearchExhausted(blockers)) => {
            print_blockers(&blockers);
            bail!(
                "devotion path search exhausted its state budget; see the blocking affinities above"
            );
        }
    };

    // Walk the plan, printing every step and verifying every prefix.
    let mut state: Vec<String> = from.clone();
    let mut points = layout_cost(&state);
    for p in &from {
        if let Some(aff) = devotions.affinity.get(p) {
            for k in 0..5 {
                pool[k] += aff[k].0;
            }
        }
    }
    let mut total_added = 0u32;
    let mut total_removed = 0u32;
    let mut edits = 0usize;
    for edit in &plan.edits {
        edits += 1;
        let (path, dir) = match edit {
            DevPathEdit::Add(p) => {
                total_added += devotions
                    .constellations
                    .get(p)
                    .map_or(0, |s| s.len() as u32);
                (p, '+')
            }
            DevPathEdit::Remove(p) => {
                total_removed += devotions
                    .constellations
                    .get(p)
                    .map_or(0, |s| s.len() as u32);
                (p, '-')
            }
        };
        let name = devotions
            .names
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.clone());
        let stars = devotions
            .constellations
            .get(path)
            .cloned()
            .unwrap_or_default();
        let n = stars.len() as u32;
        println!(
            "\n{edits}. {} constellation {:?} ({} pt{}):",
            if dir == '+' { "complete" } else { "remove" },
            name,
            n,
            if n == 1 { "" } else { "s" }
        );
        if dir == '+' {
            for star in &stars {
                points += 1;
                println!(
                    "     {}  +1 pt   running points: {:>2}",
                    star_name(&store, star),
                    points
                );
            }
            if let Some(aff) = devotions.affinity.get(path) {
                for k in 0..5 {
                    pool[k] += aff[k].0;
                }
            }
        } else {
            for star in stars.iter().rev() {
                points -= 1;
                println!(
                    "     {}  -1 pt   running points: {:>2}",
                    star_name(&store, star),
                    points
                );
            }
            if let Some(aff) = devotions.affinity.get(path) {
                for k in 0..5 {
                    pool[k] -= aff[k].0;
                }
            }
        }
        if dir == '+' {
            let pos = state.binary_search(path).unwrap_err();
            state.insert(pos, path.clone());
        } else {
            let pos = state.binary_search(path).unwrap();
            state.remove(pos);
        }
        assert!(
            rules.legal(&state),
            "plan step {edits} produced an illegal prefix"
        );
        println!("     affinity pool: {}", print_pool(&pool));
    }
    assert_eq!(
        state, to,
        "plan must terminate exactly on the target layout"
    );
    println!(
        "\nsequence verified: {edits} edit(s), every prefix legal, ends exactly on the target ({} points, affinity {})",
        points,
        print_pool(&pool)
    );
    if !from.is_empty() {
        println!(
            "informational: the respec refunds {total_removed} devotion point(s) and spends \
             {total_added} (in-game cost: 1 Aether Crystal per refunded point, plus a respec \
             cooldown; neither is a search constraint)"
        );
    }
    Ok(())
}

/// Print a blocking-affinity report: which constellation needs which affinity
/// that the reachable pool cannot supply, and how layout search could
/// use it.
fn print_blockers(blockers: &[gd_model::devpath::BlockingAffinity]) {
    println!("\n== blocking affinity report (no legal sequence exists) ==");
    for b in blockers {
        println!(
            "  {:?} requires {:.1} {} affinity; the reachable pool supplies at most {:.1} (deficit {:.1})",
            b.constellation,
            b.required,
            gd_model::devotions::AFFINITY_NAMES[b.color],
            b.available,
            b.required - b.available
        );
    }
    if blockers.is_empty() {
        println!("  (no individual affinity deficit found — the layout is stuck as a set)");
    }
    println!(
        "  The layout is legal as a final layout but cannot be reached by pure \
         additions (a mutual-dependence stall); in-game it would need temporary \
         feeders and a respec. The layout search could prune or downgrade \
         layouts that fail the add-only closure check."
    );
}

/// Parse a build spec into an evaluated build: classes, mastery, attributes,
/// skills, devotions, gear, main skill, enemy target, and the character
/// config. Shared by `build` and `ledger`; strict structural validation is a
/// separate step that `ledger` intentionally skips (it is a diagnostic).
#[allow(clippy::ptr_arg)]
pub(crate) fn parse_build_spec(
    spec: &serde_json::Value,

    store: &gd_model::store::Store,
    vocab: &mut gd_model::vocab::StatVocab,
    trees: &mut Vec<gd_model::skills::ClassTree>,
    items: &gd_model::items::ItemDb,
    devotions: &gd_model::devotions::DevotionDb,
) -> Result<(
    gd_model::build_spec::Build,
    Option<String>,
    gd_model::damage::TargetProfile,
    gd_model::charsheet::CharConfig,
)> {
    use gd_model::build_spec::Build;
    use gd_model::charsheet::CharConfig;

    let [c1, c2] = parse_classes(spec, store)?;
    let mastery = parse_mastery(spec)?;
    let attributes = parse_attributes(spec)?;

    let mut build = Build {
        level: 100,
        classes: [c1, c2],
        mastery,
        attributes,
        ..Default::default()
    };

    let all_skills: Vec<&gd_model::skills::Skill> = trees
        .iter()
        .filter(|t| t.id == c1 || t.id == c2)
        .flat_map(|t| t.skills.iter())
        .collect();
    let resolve_skill = |frag: &str| {
        all_skills
            .iter()
            .find(|sk| {
                sk.path == frag
                    || sk.path.ends_with(&format!("/{frag}.dbr"))
                    || sk
                        .name
                        .to_ascii_lowercase()
                        .contains(&frag.to_ascii_lowercase())
            })
            .map(|sk| sk.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no skill matches {frag:?}"))
    };

    if let Some(skills_value) = spec.get("skills") {
        let skills = skills_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec skills must be an object"))?;
        for (name, lvl) in skills {
            let path = resolve_skill(name)?;
            let level = lvl
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("skill {name:?} points must be an integer"))?;
            let skill = all_skills
                .iter()
                .find(|skill| skill.path == path)
                .copied()
                .expect("resolved skill remains indexed");
            if level > u64::from(skill.max_level) {
                bail!(
                    "skill {:?} has {level} hard points, above its cap {}",
                    skill.name,
                    skill.max_level
                );
            }
            let skill_class = trees
                .iter()
                .filter(|tree| tree.id == c1 || tree.id == c2)
                .find(|tree| tree.skills.iter().any(|candidate| candidate.path == path))
                .map(|tree| tree.id)
                .expect("resolved skill belongs to a selected class");
            let class_index = usize::from(skill_class != c1);
            if mastery[class_index] < skill.mastery_req as u16 && level > 0 {
                bail!(
                    "skill {:?} requires mastery {}, but the build has {}",
                    skill.name,
                    skill.mastery_req,
                    mastery[class_index]
                );
            }
            build.skills.points.insert(path, level as u8);
        }
    }
    let skill_spend = build
        .mastery
        .iter()
        .map(|&points| u32::from(points))
        .sum::<u32>()
        + build
            .skills
            .points
            .values()
            .map(|&points| u32::from(points))
            .sum::<u32>();
    let skill_budget = gd_model::charsheet::skill_points_total(build.level);
    if skill_spend > skill_budget {
        bail!("build spends {skill_spend} skill points, above the {skill_budget}-point budget");
    }

    if let Some(devotions_value) = spec.get("devotions") {
        let list = devotions_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotions must be an array"))?;
        for name in list {
            let frag = name
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion names must be strings"))?
                .to_ascii_lowercase();
            let path = resolve_devotion_fragment(devotions, &frag)?.to_string();
            if build.devotions.constellations.contains(&path) {
                bail!("duplicate devotion {frag:?}");
            }
            build.devotions.constellations.push(path);
        }
        build.devotions.points_spent = 0;
        let devotion_spend: usize = build
            .devotions
            .constellations
            .iter()
            .filter_map(|path| devotions.constellations.get(path))
            .map(Vec::len)
            .sum();
        if devotion_spend > 55 {
            bail!("build spends {devotion_spend} devotion points, above the 55-point budget");
        }
    }

    if let Some(stars_value) = spec.get("devotion_stars") {
        let list = stars_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotion_stars must be an array"))?;
        if !build.devotions.constellations.is_empty() && !list.is_empty() {
            bail!("build spec cannot contain both devotions and devotion_stars");
        }
        let known_stars: std::collections::HashSet<&str> = devotions
            .constellations
            .values()
            .flat_map(|stars| stars.iter().map(String::as_str))
            .collect();
        for value in list {
            let path = value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion star paths must be strings"))?;
            if !known_stars.contains(path) {
                bail!("unknown devotion star path {path:?}");
            }
            if build
                .devotions
                .stars
                .iter()
                .any(|selected| selected == path)
            {
                bail!("duplicate devotion star {path:?}");
            }
            build.devotions.stars.push(path.to_string());
        }
    }
    if let Some(value) = spec.get("devotion_points_spent") {
        let points = value
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("devotion_points_spent must be an integer"))?;
        if points > u64::from(gd_model::validation::DEVOTION_POINT_BUDGET) {
            bail!(
                "build spends {points} devotion points, above the {}-point budget",
                gd_model::validation::DEVOTION_POINT_BUDGET
            );
        }
        build.devotions.points_spent = points as u32;
    } else if !build.devotions.stars.is_empty() {
        build.devotions.points_spent = build.devotions.stars.len() as u32;
    }

    if let Some(gear_value) = spec.get("gear") {
        let gear = gear_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec gear must be an object"))?;
        for (slot, val) in gear {
            let slot = gd_model::items::SLOTS
                .iter()
                .find(|s| s.name().eq_ignore_ascii_case(slot))
                .copied()
                .ok_or_else(|| anyhow::anyhow!("bad slot {slot}"))?;
            // Gear entries are either a plain item path or an object with
            // optional item/prefix/suffix/component/augment paths.
            let mut paths: Vec<(&str, String)> = Vec::new();
            match val {
                serde_json::Value::String(p) => paths.push(("item", p.clone())),
                serde_json::Value::Object(map) => {
                    for (k, v) in map {
                        let p = v.as_str().ok_or_else(|| {
                            anyhow::anyhow!("gear field {slot:?}.{k} must be a string")
                        })?;
                        paths.push((k.as_str(), p.to_string()));
                    }
                }
                _ => bail!("gear slot {slot:?} must be an item path or object"),
            }
            for (kind, p) in paths {
                if p.is_empty() {
                    continue;
                }
                let resolved = match kind {
                    "item" => items
                        .items
                        .iter()
                        .find(|it| it.path == p || it.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.items.iter().find(|it| {
                                it.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|it| it.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no item matches {p:?}"))?,
                    "prefix" => items
                        .prefixes
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.prefixes.iter().find(|a| {
                                a.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no prefix matches {p:?}"))?,
                    "suffix" => items
                        .suffixes
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.suffixes.iter().find(|a| {
                                a.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no suffix matches {p:?}"))?,
                    "ascended" => items
                        .prefixes
                        .iter()
                        .filter(|a| gd_model::items::affix_ascended_tier(items, &a.path).is_some())
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.prefixes.iter().find(|a| {
                                gd_model::items::affix_ascended_tier(items, &a.path).is_some()
                                    && a.name
                                        .to_ascii_lowercase()
                                        .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no Ascended bonus matches {p:?}"))?,
                    "component" => items
                        .components
                        .iter()
                        .find(|c| c.path == p || c.path.ends_with(&format!("/{p}.dbr")))
                        .map(|c| c.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no component matches {p:?}"))?,
                    "augment" => items
                        .augments
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no augment matches {p:?}"))?,
                    "relic_bonus" if slot == gd_model::items::Slot::Relic => items
                        .relic_bonuses
                        .iter()
                        .find(|bonus| bonus.path == p || bonus.path.ends_with(&format!("/{p}.dbr")))
                        .map(|bonus| bonus.path.clone())
                        .ok_or_else(|| {
                            anyhow::anyhow!("no relic completion bonus matches {p:?}")
                        })?,
                    _ => bail!("unknown gear field {kind}"),
                };
                match kind {
                    "item" => {
                        let item = items
                            .by_path
                            .get(&resolved)
                            .and_then(|&id| items.items.get(id as usize))
                            .expect("resolved item remains indexed");
                        if !gd_model::items::item_fills_slot(item, slot) {
                            bail!("item {:?} cannot be equipped in {}", item.name, slot.name());
                        }
                        build.gear.items.insert(slot, resolved);
                    }
                    "prefix" => {
                        build.gear.prefix.insert(slot, resolved);
                    }
                    "suffix" => {
                        build.gear.suffix.insert(slot, resolved);
                    }
                    "ascended" => {
                        build.gear.ascended.insert(slot, resolved);
                    }
                    "component" => {
                        build.gear.component.insert(slot, resolved);
                    }
                    "augment" => {
                        build.gear.augment.insert(slot, resolved);
                    }
                    "relic_bonus" => {
                        build.gear.relic_bonus = Some(resolved);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(main_hand) = build.gear.items.get(&gd_model::items::Slot::MainHand)
        && items
            .by_path
            .get(main_hand)
            .and_then(|&id| items.items.get(id as usize))
            .is_some_and(|item| item.two_hand)
        && build
            .gear
            .items
            .contains_key(&gd_model::items::Slot::OffHand)
    {
        bail!("a two-handed main-hand item cannot be combined with an offhand");
    }

    let main_skill = match spec["main_skill"].as_str() {
        Some(s) => match all_skills.iter().find(|sk| {
            sk.path == s
                || sk.path.ends_with(&format!("/{s}.dbr"))
                || sk
                    .name
                    .to_ascii_lowercase()
                    .contains(&s.to_ascii_lowercase())
        }) {
            Some(sk) => Some(sk.path.clone()),
            None => {
                // Non-tree record path (default attack, granted item skills):
                // synthesize a Skill from the store record so the build can
                // evaluate it like any other main skill.
                let rec = store
                    .records
                    .get(s)
                    .ok_or_else(|| anyhow::anyhow!("no skill matches {s:?}"))?;
                let skill = gd_model::skills::parse_skill(rec, store, vocab);
                let path = skill.path.clone();
                let tree = trees
                    .iter_mut()
                    .find(|t| t.id == c1)
                    .expect("selected class tree exists");
                tree.skills.push(skill);
                Some(path)
            }
        },
        None => None,
    };
    build.main_skill = main_skill.clone();
    let enemy_resists = if spec.get("enemy_resists").is_none() {
        [0.0; gd_model::damage::N_TYPES]
    } else {
        let values = spec["enemy_resists"].as_array().ok_or_else(|| {
            anyhow::anyhow!("build spec enemy_resists must be an array of 10 numbers")
        })?;
        if values.len() != gd_model::damage::N_TYPES {
            bail!(
                "build spec enemy_resists must have exactly {} entries, got {}",
                gd_model::damage::N_TYPES,
                values.len()
            );
        }
        let mut resists = [0.0; gd_model::damage::N_TYPES];
        for (index, value) in values.iter().enumerate() {
            resists[index] = value
                .as_f64()
                .ok_or_else(|| anyhow::anyhow!("enemy_resists[{index}] must be a number"))?
                as f32;
        }
        resists
    };
    let target = make_target(
        enemy_resists,
        optional_f32(spec, "enemy_da")?,
        optional_f32(spec, "enemy_armor")?,
        optional_f32(spec, "enemy_absorption")?,
        spec.get("enemy_freeze_eligible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    )?;

    // Character base attributes + invested attribute points only. The mastery
    // attribute bonuses come from the training records' cumulative per-point
    // arrays and are folded separately by the evaluator's `fold_skills`; adding
    // them to the CharConfig here (as this code previously did) double-counted
    // them against the sheet.
    let char_cfg = CharConfig::from_allocations(100, attributes, mastery);
    if let Some(rolls_value) = spec.get("rolls") {
        let rolls = rolls_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec rolls must be an object"))?;
        for (slot, value) in rolls {
            let map = value
                .as_object()
                .ok_or_else(|| anyhow::anyhow!("rolls[{slot:?}] must be an object"))?;
            let mut seeds = gd_model::build_spec::SlotRollSeeds::default();
            for (field, dst) in [
                ("item_seed", &mut seeds.item_seed),
                ("component_seed", &mut seeds.component_seed),
                ("augment_seed", &mut seeds.augment_seed),
                ("seed_rerolls", &mut seeds.seed_rerolls),
                ("affix_rerolls", &mut seeds.affix_rerolls),
            ] {
                if let Some(raw) = map.get(field) {
                    *dst = raw.as_u64().ok_or_else(|| {
                        anyhow::anyhow!("rolls[{slot:?}].{field} must be an integer")
                    })? as u32;
                }
            }
            build.rolls.insert(slot.clone(), seeds);
        }
    }
    let main_skill = build.main_skill.clone();
    Ok((build, main_skill, target, char_cfg))
}

/// Print a damage ledger with its source chains and the residual check
/// against the full evaluator.
fn print_ledger(
    ev: &gd_evaluator::build::Evaluator,
    build: &gd_model::build_spec::Build,
    skill_path: &str,
    target: &gd_model::damage::TargetProfile,
    cfg: &gd_model::charsheet::CharConfig,
) -> Result<()> {
    let ledger = gd_evaluator::ledger::build_ledger(ev, build, skill_path, target, &[], true, cfg)
        .map_err(anyhow::Error::msg)?;
    let res = ev.evaluate_target(build, Some(skill_path), target, cfg);
    if let Err(e) = gd_evaluator::ledger::verify_against_evaluator(
        ev,
        build,
        skill_path,
        target,
        &[],
        true,
        cfg,
    ) {
        bail!("ledger does not reconcile with the evaluator: {e}");
    }
    println!("== damage ledger: {skill_path} ==");
    println!(
        "main skill level: {} ({} pts + {} gear), target resists {:?}, DA {}, armor {}",
        build.skills.points.get(skill_path).copied().unwrap_or(0)
            + ev.gear_skill_bonus(build, skill_path),
        build.skills.points.get(skill_path).copied().unwrap_or(0),
        ev.gear_skill_bonus(build, skill_path),
        target.resists,
        target.da,
        target.armor
    );
    for stage in [
        "base",
        "conversion",
        "pct",
        "hit",
        "resist",
        "dot",
        "mix",
        "crit",
        "rate",
        "dps",
    ] {
        let stage_lines: Vec<&gd_evaluator::ledger::LedgerLine> =
            ledger.lines.iter().filter(|l| l.stage == stage).collect();
        if stage_lines.is_empty() {
            continue;
        }
        println!("== {stage} ==");
        for l in stage_lines {
            let tn = if l.dmg_type < gd_model::damage::N_TYPES as u8 {
                gd_model::damage::type_name(l.dmg_type)
            } else {
                "-"
            };
            println!("  {tn:10} {:>12.1}  {}", l.value, l.source);
        }
    }
    println!(
        "ledger dps {:.1}  evaluator dps {:.1}  residual {:.6}",
        ledger.dps,
        res.dps,
        ledger.dps - res.dps
    );
    if res.sheet_dps > 0.0 {
        println!(
            "SHEET-MODE dps {:.0}  per-hit {:.0} x rate {:.3}/s  (no crit, no enemy mitigation — verification mode, not the combat product)",
            res.sheet_dps, res.sheet_per_hit, res.rate
        );
    }
    Ok(())
}

/// Run the 12 Grenado tooltip-audit experiments on the installed data.
fn run_ledger_experiments(
    items: &gd_model::items::ItemDb,
    vocab: &mut gd_model::vocab::StatVocab,
    trees: &[gd_model::skills::ClassTree],
    devotions: &gd_model::devotions::DevotionDb,
) -> Result<()> {
    use gd_model::build_spec::Build;
    use gd_model::charsheet::CharConfig;
    use gd_model::items::{Classification, Item, ItemSkillModifier, Slot};

    let grenado = "records/skills/playerclass02/grenado1.dbr";
    let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
    let target = gd_model::damage::TargetProfile::from_resists(&[0.0; gd_model::damage::N_TYPES]);
    let naked = |level: u8| -> Build {
        let mut b = Build {
            level: 100,
            classes: [2, 5],
            mastery: [50, 50],
            ..Default::default()
        };
        b.skills.points.insert(grenado.to_string(), level);
        b
    };
    // Synthetic controlled inputs: one stat each, inserted into a scratch
    // copy of the item db so the installed data stays untouched.
    let mut scratch = gd_model::items::ItemDb {
        items: items.items.clone(),
        by_path: items.by_path.clone(),
        augments: items.augments.clone(),
        components: items.components.clone(),
        prefixes: items.prefixes.clone(),
        suffixes: items.suffixes.clone(),
        relic_bonuses: items.relic_bonuses.clone(),
        relic_bonus_tables: items.relic_bonus_tables.clone(),
        ascended_tables: std::collections::HashMap::new(),
        by_slot: items.by_slot.clone(),
        sets: items.sets.clone(),
        augment_by_path: items.augment_by_path.clone(),
        component_by_path: items.component_by_path.clone(),
        affix_by_path: items.affix_by_path.clone(),
        grants: gd_model::procs::GrantDb::default(),
        not_player_usable: std::collections::HashSet::new(),
    };
    let mut add = |name: &str, mut it: Item| -> String {
        it.path = name.to_string();
        it.name = name.to_string();
        scratch.items.push(it);
        scratch
            .by_path
            .insert(name.to_string(), scratch.items.len() as u32 - 1);
        name.to_string()
    };
    let magic = |path: &str, slot: Slot| -> Item {
        gd_model::items::Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Magical,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        }
    };
    let mut variants: Vec<(String, Build, Vec<String>, Vec<String>)> = Vec::new();
    let mut put = |name: &str, slot: Slot, it: Item, b: &mut Build| {
        let p = add(name, it);
        b.gear.items.insert(slot, p.clone());
        p
    };
    let mut item = |name: &str, slot: Slot, stats: Vec<(&str, f32)>| -> Item {
        let mut it = magic(name, slot);
        for (f, v) in stats {
            it.stats.push((vocab.intern(f), v));
        }
        it
    };

    // 2. % damage
    {
        let mut b = naked(16);
        let p = put(
            "experiment-pct",
            Slot::Head,
            item(
                "experiment-pct",
                Slot::Head,
                vec![
                    ("offensivePhysicalModifier", 100.0),
                    ("offensiveFireModifier", 100.0),
                ],
            ),
            &mut b,
        );
        variants.push((
            "2. pct damage +100% phys +100% fire".to_string(),
            b,
            vec![p],
            vec![
                "offensivePhysicalModifier".into(),
                "offensiveFireModifier".into(),
            ],
        ));
    }
    // 3. global conversion
    {
        let mut b = naked(16);
        let mut it = magic("experiment-conv", Slot::Head);
        it.conversions
            .push((gd_model::damage::PHYS, gd_model::damage::FIRE, 50.0));
        let p = put("experiment-conv", Slot::Head, it, &mut b);
        variants.push((
            "3. global conversion 50% phys->fire".to_string(),
            b,
            vec![p],
            vec!["conversionInType".into()],
        ));
    }
    // 4. flat item skill modifier +2 Grenado (naked 14 -> 16)
    {
        let mut b = naked(14);
        let mut it = magic("experiment-skillbonus", Slot::Head);
        it.skill_bonuses.push((grenado.to_string(), 2));
        let p = put("experiment-skillbonus", Slot::Head, it, &mut b);
        variants.push((
            "4. item +2 Grenado (level 14 -> 16)".to_string(),
            b,
            vec![p.clone(), grenado.to_string()],
            vec!["offensivePhysicalMin".into(), "offensivePhysicalMax".into()],
        ));
    }
    // 5. % total damage
    {
        let mut b = naked(16);
        let p = put(
            "experiment-total",
            Slot::Head,
            item(
                "experiment-total",
                Slot::Head,
                vec![("offensiveTotalDamageModifier", 50.0)],
            ),
            &mut b,
        );
        variants.push((
            "5. % total damage +50%".to_string(),
            b,
            vec![p],
            vec!["offensiveTotalDamageModifier".into()],
        ));
    }
    // 6. crit damage
    {
        let mut b = naked(16);
        let p = put(
            "experiment-crit",
            Slot::Head,
            item(
                "experiment-crit",
                Slot::Head,
                vec![("offensiveCritDamageModifier", 100.0)],
            ),
            &mut b,
        );
        variants.push((
            "6. crit damage +100%".to_string(),
            b,
            vec![p],
            vec!["offensiveCritDamageModifier".into()],
        ));
    }
    // 8. cooldown
    {
        let mut b = naked(16);
        let p = put(
            "experiment-cd",
            Slot::Head,
            item(
                "experiment-cd",
                Slot::Head,
                vec![("skillCooldownTime", -0.5)],
            ),
            &mut b,
        );
        variants.push((
            "8. cooldown -0.5s item".to_string(),
            b,
            vec![p],
            vec!["skillCooldownTime".into()],
        ));
    }
    // 11. life leech
    {
        let mut b = naked(16);
        let p = put(
            "experiment-leech",
            Slot::Head,
            item(
                "experiment-leech",
                Slot::Head,
                vec![("offensiveLifeLeechMin", 10.0)],
            ),
            &mut b,
        );
        variants.push((
            "11. life-leech +10%".to_string(),
            b,
            vec![p],
            vec!["offensiveLifeLeechMin".into()],
        ));
    }
    // 12. two item modifiers on the same skill
    {
        let mut b = naked(16);
        let mut it1 = magic("experiment-mod1", Slot::Head);
        it1.skill_modifiers.push(ItemSkillModifier {
            modified_skill: grenado.to_string(),
            modifier_skill: "experiment-mod1/mod.dbr".to_string(),
            stats: vec![(vocab.intern("offensiveLightningMin"), 30.0)],
            conversions: Vec::new(),
        });
        let p1 = put("experiment-mod1", Slot::Head, it1, &mut b);
        let mut it2 = magic("experiment-mod2", Slot::Shoulders);
        it2.skill_modifiers.push(ItemSkillModifier {
            modified_skill: grenado.to_string(),
            modifier_skill: "experiment-mod2/mod.dbr".to_string(),
            stats: vec![(vocab.intern("offensiveLightningMax"), 70.0)],
            conversions: Vec::new(),
        });
        let p2 = put("experiment-mod2", Slot::Shoulders, it2, &mut b);
        variants.push((
            "12. two item modifiers on Grenado".to_string(),
            b,
            vec![p1, p2],
            vec![
                "offensiveLightningMin".into(),
                "offensiveLightningMax".into(),
            ],
        ));
    }

    let mut ev2 = gd_evaluator::build::Evaluator {
        trees,
        items: &scratch,
        vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &scratch.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: 0,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev2.build_index();

    println!("== 12 Grenado controlled experiments ==");
    println!(
        "{:<42} {:>10} {:>10} {:>10}  attribution",
        "experiment", "from", "to", "delta"
    );
    let mut failures = 0usize;
    let print_report = |name: &str, rep: &gd_evaluator::ledger::ExperimentReport| {
        println!("-- {name}");
        if rep.problems.is_empty() {
            println!("   ok: all {} changed lines attributable", rep.deltas.len());
        }
        for (key, from, to, delta) in &rep.deltas {
            println!("   {key:44} {from:>10.1} {to:>10.1} {delta:>+10.1}");
        }
        for p in &rep.problems {
            println!("   PROBLEM: {p}");
        }
    };

    // 1. rank sweep
    for level in 1..16u8 {
        let a = naked(level);
        let b = naked(level + 1);
        let rep = gd_evaluator::ledger::run_controlled_experiment(
            &ev2,
            &a,
            &b,
            grenado,
            &target,
            &[],
            false,
            &cfg,
            &format!("naked rank {level} -> {}", level + 1),
            &[grenado],
            &["offensivePhysicalMin", "offensivePhysicalMax"],
        );
        print_report(&rep.name, &rep);
        if !rep.ok {
            failures += 1;
        }
    }
    // item variants
    for (name, b, records, fields) in &variants {
        let base_b = naked(if name.contains("+2 Grenado") { 14 } else { 16 });
        let rep = gd_evaluator::ledger::run_controlled_experiment(
            &ev2,
            &base_b,
            b,
            grenado,
            &target,
            &[],
            false,
            &cfg,
            name,
            &records.iter().map(String::as_str).collect::<Vec<_>>(),
            &fields.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        print_report(&rep.name, &rep);
        if !rep.ok {
            failures += 1;
        }
    }
    // 7. cunning
    {
        let mut a = naked(16);
        let mut b = naked(16);
        a.attributes = [0, 0, 0];
        b.attributes = [0, 10, 0];
        let rep = gd_evaluator::ledger::run_controlled_experiment(
            &ev2,
            &a,
            &b,
            grenado,
            &target,
            &[],
            false,
            &cfg,
            "7. cunning +10 (OA +5)",
            &["character base"],
            &["characterDexterity"],
        );
        print_report(&rep.name, &rep);
        if !rep.ok {
            failures += 1;
        }
    }
    // 9. direct vs DoT (no DoT terms on the Grenado ledger)
    {
        let ledger = gd_evaluator::ledger::build_ledger(
            &ev2,
            &naked(16),
            grenado,
            &target,
            &[],
            false,
            &cfg,
        )
        .map_err(anyhow::Error::msg)?;
        let dot: Vec<String> = ledger
            .lines
            .iter()
            .filter(|l| l.source.contains("Electrocute") || l.source.contains("offensiveLife"))
            .map(|l| l.key.clone())
            .collect();
        if dot.is_empty() {
            println!("-- 9. direct vs DoT");
            println!("   ok: no DoT terms on the direct-damage Grenado ledger");
        } else {
            println!("-- 9. direct vs DoT");
            println!("   PROBLEM: DoT terms present: {dot:?}");
            failures += 1;
        }
    }
    // 10. weapon on 0%-WD skill
    {
        let weapon_path = items
            .items
            .iter()
            .find(|i| i.slot == Slot::MainHand)
            .map(|i| i.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no weapon in the data"))?;
        let mut b = naked(16);
        b.gear.items.insert(Slot::MainHand, weapon_path.clone());
        let rep = gd_evaluator::ledger::run_controlled_experiment(
            &ev2,
            &naked(16),
            &b,
            grenado,
            &target,
            &[],
            false,
            &cfg,
            "10. equip weapon on 0%-WD skill",
            &[weapon_path.as_str()],
            &["offensivePhysicalMin"],
        );
        print_report(&rep.name, &rep);
        if !rep.ok {
            failures += 1;
        }
    }

    println!("experiments: {} failed, {} passed", failures, 16 - failures);
    if failures > 0 {
        bail!("{failures} experiment(s) failed");
    }
    Ok(())
}

/// Construct an evaluator over a loaded model (shared by the ledger paths).
/// Attach the reconstructed slot rolls to an evaluator running under
/// `RollMode::Imported`: the spec's per-slot seeds are replayed over the
/// slot records ([`gd_model::build_spec::imported_slot_rolls`]) and stored
/// on the evaluator, where `fold_gear` substitutes the exact values. A slot
/// the engine cannot model is refused (fail-closed, never silent nominal).
fn attach_imported_rolls(
    ev: &mut gd_evaluator::build::Evaluator<'_>,
    build: &gd_model::build_spec::Build,
    items: &gd_model::items::ItemDb,
    vocab: &gd_model::vocab::StatVocab,
) -> Result<()> {
    if ev.roll_mode != gd_model::rolls::RollMode::Imported {
        return Ok(());
    }
    if build.rolls.is_empty() {
        eprintln!(
            "warning: roll mode imported, but the spec carries no per-slot roll seeds; \
             evaluating at nominal values"
        );
        return Ok(());
    }
    match gd_model::build_spec::imported_slot_rolls(items, vocab, build) {
        Ok(maps) => {
            ev.imported_slot_rolls = Arc::new(maps);
            Ok(())
        }
        Err(problems) => {
            let rendered: Vec<String> = problems
                .iter()
                .map(|(slot, msg)| format!("{:?}: {msg}", slot))
                .collect();
            bail!(
                "imported roll reconstruction failed for {} slot(s):\n  {}",
                rendered.len(),
                rendered.join("\n  ")
            )
        }
    }
}

/// Validate the raw roll metadata used by `improve`.
///
/// The general build parser keeps compatibility with older specs. Improve is
/// stricter because a bad seed would make the displayed score misleading.
fn validate_improve_rolls(
    spec: &serde_json::Value,
    build: &gd_model::build_spec::Build,
) -> Result<()> {
    let Some(value) = spec.get("rolls") else {
        return Ok(());
    };
    let object = value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("invalid imported rolls: rolls must be an object"))?;
    let mut seen = std::collections::HashSet::new();
    const SEED_FIELDS: [&str; 5] = [
        "item_seed",
        "component_seed",
        "augment_seed",
        "seed_rerolls",
        "affix_rerolls",
    ];
    for (name, entry) in object {
        let slot = gd_model::items::SLOTS
            .iter()
            .find(|slot| slot.name().eq_ignore_ascii_case(name))
            .copied()
            .ok_or_else(|| anyhow::anyhow!("invalid imported rolls: unknown slot {name:?}"))?;
        if !seen.insert(slot) {
            bail!("invalid imported rolls: duplicate slot {name:?}");
        }
        if !build.gear.items.contains_key(&slot) {
            bail!(
                "invalid imported rolls: slot {} has seeds but no equipped item",
                slot.name()
            );
        }
        let map = entry.as_object().ok_or_else(|| {
            anyhow::anyhow!("invalid imported rolls: rolls[{name:?}] must be an object")
        })?;
        for field in map.keys() {
            if !SEED_FIELDS.contains(&field.as_str()) && field != "valid" {
                bail!("invalid imported rolls: unknown field rolls[{name:?}].{field}");
            }
        }
        if let Some(valid) = map.get("valid")
            && !valid.is_boolean()
        {
            bail!("invalid imported rolls: rolls[{name:?}].valid must be a boolean");
        }
        for field in SEED_FIELDS {
            let Some(raw) = map.get(field) else {
                continue;
            };
            let value = raw.as_u64().ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid imported rolls: rolls[{name:?}].{field} must be an unsigned 32-bit integer"
                )
            })?;
            if value > u64::from(u32::MAX) {
                bail!(
                    "invalid imported rolls: rolls[{name:?}].{field} is above the unsigned 32-bit range"
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn new_evaluator<'a>(
    trees: &'a [gd_model::skills::ClassTree],
    items: &'a gd_model::items::ItemDb,
    vocab: &'a gd_model::vocab::StatVocab,
    devotions: &'a gd_model::devotions::DevotionDb,
) -> gd_evaluator::build::Evaluator<'a> {
    let mut ev = gd_evaluator::build::Evaluator {
        trees,
        items,
        vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: 0,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

/// The `ledger` command: print the damage ledger of a spec's main skill,
/// optionally diff two specs (one input changed), and optionally run the 12
/// Grenado experiments.
fn ledger(
    game_dir: &std::path::Path,
    spec_path: &std::path::Path,
    diff_path: Option<&std::path::Path>,
    roll_mode: gd_model::rolls::RollMode,
    experiments: bool,
) -> Result<()> {
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let (build, main_skill, target, char_cfg) =
        parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)?;
    let main_skill = main_skill
        .ok_or_else(|| anyhow::anyhow!("build spec must set main_skill for the ledger"))?;

    // Phase 1: the spec's ledger, checked against the full evaluator.
    {
        let mut ev = new_evaluator(&trees, &items, &vocab, &devotions);
        ev.data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
        ev.roll_mode = roll_mode;
        attach_imported_rolls(&mut ev, &build, &items, &vocab)?;
        print_ledger(&ev, &build, &main_skill, &target, &char_cfg)?;
    }

    // Phase 2: controlled diff against a second spec (one input changed).
    if let Some(diff_path) = diff_path {
        let spec_b: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(diff_path)?)
            .with_context(|| format!("bad build spec {}", diff_path.display()))?;
        let (build_b, main_b, target_b, cfg_b) =
            parse_build_spec(&spec_b, &store, &mut vocab, &mut trees, &items, &devotions)?;
        let main_b = main_b
            .ok_or_else(|| anyhow::anyhow!("build spec must set main_skill for the ledger"))?;
        if main_b != main_skill {
            bail!("ledger --diff requires the same main skill in both specs");
        }
        let mut ev = new_evaluator(&trees, &items, &vocab, &devotions);
        ev.data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
        ev.roll_mode = roll_mode;
        attach_imported_rolls(&mut ev, &build, &items, &vocab)?;
        let ledger_a = gd_evaluator::ledger::build_ledger(
            &ev,
            &build,
            &main_skill,
            &target,
            &[],
            true,
            &char_cfg,
        )
        .map_err(anyhow::Error::msg)?;
        let ledger_b = gd_evaluator::ledger::build_ledger(
            &ev,
            &build_b,
            &main_b,
            &target_b,
            &[],
            true,
            &cfg_b,
        )
        .map_err(anyhow::Error::msg)?;
        let d = gd_evaluator::ledger::diff(&ledger_a, &ledger_b);
        println!(
            "== controlled diff: {} vs {} ==",
            spec_path.display(),
            diff_path.display()
        );
        for (key, from, to, delta) in &d.changed {
            println!("{key:48} {from:>12.1} -> {to:>12.1}  ({delta:+.1})");
        }
        for (key, value) in &d.added {
            println!("{key:48} +{value:>12.1} (added)");
        }
        for (key, value) in &d.removed {
            println!("{key:48} -{value:>12.1} (removed)");
        }
        println!(
            "diff: {} changed, {} added, {} removed",
            d.changed.len(),
            d.added.len(),
            d.removed.len()
        );
    }

    // Phase 3: the 12 Grenado tooltip-audit experiments.
    if experiments {
        run_ledger_experiments(&items, &mut vocab, &trees, &devotions)?;
    }
    Ok(())
}

/// Answer `why is <stat> <value>?` for one folded stat of a build spec:
/// the per-source contributions from `gd_evaluator::ledger::stat_provenance`,
/// rendered so the sources sum to the folded value.
fn why_stat(game_dir: &std::path::Path, spec_path: &std::path::Path, stat: &str) -> Result<()> {
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let (build, _main_skill, target, char_cfg) =
        parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)?;
    // `why` predates imported-roll workflow flags and has always reported
    // the nominal stat provenance. Keep that command contract explicit even
    // when the input spec carries physical roll metadata.
    let roll_mode = gd_model::rolls::RollMode::Nominal;
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        roll_mode,
        &build,
    )
    .map_err(anyhow::Error::msg)?;
    let (baseline, assumptions, provenance) = {
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target,
                ..SessionContext::default()
            },
            None,
        )
        .map_err(anyhow::Error::msg)?;
        let baseline = session.evaluate().map_err(anyhow::Error::msg)?;
        let assumptions = session.assumptions();
        let provenance = gd_evaluator::ledger::stat_provenance(
            session.runtime().evaluator(),
            &build,
            &char_cfg,
            stat,
        );
        (baseline, assumptions, provenance)
    };
    let mut output = render_session_result_assumptions(
        &assumptions,
        runtime.evaluator(),
        &build,
        _main_skill.as_deref(),
        &baseline,
    );
    output.push_str(&gd_evaluator::ledger::render_stat_provenance(&provenance));
    print!("{}", output);
    Ok(())
}

/// `gdmm explain <spec>` produces the three-section ablation report of
/// a fixed build spec. The report's numbers come from the exact
/// incremental path; the round-trip honesty check re-evaluates every state
/// through the full fold and fails the command on any disagreement.
fn explain(
    game_dir: &std::path::Path,
    spec_path: &std::path::Path,
    rotation: Option<&gd_rotation::RotationConfig>,
) -> Result<()> {
    use gd_search::search::{Objective, SearchConfig, SearchEngine};

    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(spec_path)?)
        .with_context(|| format!("bad build spec {}", spec_path.display()))?;
    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let (build, spec_main, target, char_cfg) =
        parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)?;
    // Explain's pre-M29 ablation contract is nominal. Imported build specs
    // remain valid inputs, but their seeds are not silently used by this
    // nominal diagnostic.
    let main_skill = gd_search::ablation::resolve_main_skill(&build, spec_main.as_deref());
    let mut ev = new_evaluator(&trees, &items, &vocab, &devotions);
    ev.data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    // The engine provides the slot candidate pools (the search's own
    // prefiltered pools), the search's feasibility-first rank, and the
    // default constraint surface for the "constraints repaired" analysis.
    let mut cfg = SearchConfig {
        classes: build.classes,
        main_skill: main_skill.clone(),
        budget_evals: None,
        objective: Objective::Dps,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        timeout: std::time::Duration::from_secs(1),
        search_source: gd_search::search::SearchSource::Hypothetical,
        ..Default::default()
    };
    cfg.constraints.difficulty = gd_evaluator::quality::Difficulty::Ascendant;
    ev.build_index();
    let engine = SearchEngine::try_new(ev, cfg).map_err(anyhow::Error::msg)?;

    // The ablation operation retains ownership of its candidate pools,
    // honesty checks, and report.  The user-facing baseline, however, must
    // use the same session contract as the other build workflows.  Resolve
    // the report's fallback main skill onto a session-local copy so the
    // comparison is exact even when the spec omitted `main_skill`.
    let mut session_build = build.clone();
    session_build.main_skill = main_skill.clone();
    let fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    let mut session_runtime = EvaluationRuntime::from_model(
        &trees,
        &items,
        &devotions,
        &vocab,
        fingerprint,
        gd_model::rolls::RollMode::Nominal,
        &session_build,
    )
    .map_err(anyhow::Error::msg)?;
    let session_context = SessionContext {
        target,
        rotation: rotation.cloned(),
        ..SessionContext::default()
    };
    let mut session =
        EvaluationSession::new(&mut session_runtime, session_build, session_context, None)
            .map_err(anyhow::Error::msg)?;
    let session_base = session.evaluate().map_err(anyhow::Error::msg)?;
    let report = gd_search::ablation::build_report(&gd_search::ablation::AblationContext {
        engine: &engine,
        build: &build,
        main_skill: main_skill.as_deref(),
        target: &target,
        cfg: &char_cfg,
        rotation,
    });
    if let Some(field) = gd_search::ablation::first_disagreement(&session_base, &report.base) {
        bail!("session/ablation baseline disagreement: {field}");
    }
    let assumptions = session.assumptions();
    if let Some(rot) = rotation {
        print_execution_matrix(
            &engine.ev,
            &build,
            main_skill.as_deref(),
            &target,
            &char_cfg,
            rot,
        );
    }
    let main_name = main_skill
        .as_deref()
        .and_then(|p| trees.iter().flat_map(|t| &t.skills).find(|s| s.path == *p))
        .map(|s| s.name.clone())
        .unwrap_or_else(|| main_skill.clone().unwrap_or_else(|| "(none)".to_string()));
    let render = render_explain(&engine.ev, &report, &main_name);
    print!("{render}");
    if report.honesty_violations.is_empty() {
        println!(
            "round-trip honesty: {} states verified against a full re-evaluation — all consistent",
            report.verified_states
        );
        print!(
            "{}",
            render_session_result_assumptions(
                &assumptions,
                session.runtime().evaluator(),
                session.current(),
                main_skill.as_deref(),
                &session_base,
            )
        );
        if main_skill.is_none() {
            eprintln!(
                "note: the spec has no main_skill; the report used the most-points allocated skill"
            );
        }
        Ok(())
    } else {
        bail!(
            "round-trip honesty FAILED ({} of {} states disagree with a full re-evaluation; \
             this is an evaluator bug, not a report issue):\n  {}",
            report.honesty_violations.len(),
            report.verified_states,
            report.honesty_violations.join("\n  ")
        );
    }
}

fn pct(x: f32) -> String {
    format!("{x:+.1}%", x = x * 100.0)
}

/// The score label of a retained runner-up rank key: the objective value for
/// feasible builds, the feasibility deficit otherwise.
fn score_label(rank: gd_search::search::RankKey) -> String {
    if rank.0 == 1 {
        format!("{:.0}", rank.1)
    } else {
        format!("infeasible ({} violations)", -rank.1 as i32)
    }
}

/// Render the three ablation sections plus the honesty summary.
fn render_explain(
    ev: &gd_evaluator::build::Evaluator,
    report: &gd_search::ablation::AblationReport,
    main_name: &str,
) -> String {
    let mut out = String::new();
    let base = &report.base;
    let base_dps = base.dps;
    let base_survival = report.base_survival;
    out.push_str(&format!(
        "== ablation report ==\nmain skill: {main_name}  dps {base_dps:.0}  survival {base_survival:.3}  objective {}\n",
        report.objective_label
    ));
    out.push_str(&format!(
        "  life {:.0}  da {:.0}  armor {:.0}  absorption {:.1}%  resists {:?}\n",
        base.sheet.life, base.sheet.da, base.sheet.armor, base.sheet.absorption, base.sheet.resists
    ));
    if let Some(rot) = &base.rotation {
        out.push_str(&format!(
            "  rotation mode: window {:.1}s, rotation dps {:.0}, proc bindings stream-derived\n",
            rot.window, rot.per_target_dps[0]
        ));
    }

    // The confidence block: the candidate's absolute and
    // baseline-relative confidence, plus every approximate/unsupported
    // mechanism the report's proposed improvements depend on.
    out.push_str("\n== confidence ==\n");
    out.push_str(&report.confidence.render());
    for flag in report.confidence.policy_flags() {
        out.push_str(&format!("  {flag}\n"));
    }

    // Section 1: per-item ablation.
    out.push_str("\n== per-item ablation ==\n");
    if report.items.is_empty() {
        out.push_str("  (no equipped gear)\n");
    }
    for slot in &report.items {
        render_slot_ablation(ev, slot, base_dps, base_survival, &mut out);
    }

    // Section 2: per-skill marginals + mastery unlock notes.
    out.push_str("\n== per-skill marginal report ==\n");
    for skill in &report.skills {
        render_skill_ablation(skill, base_survival, &mut out);
    }
    for mastery in &report.masteries {
        render_mastery_ablation(mastery, base_survival, &mut out);
    }

    // Section 3: devotion ablation.
    out.push_str("\n== devotion ablation ==\n");
    if report.devotions.is_empty() {
        out.push_str("  (no devotions)\n");
    }
    for devo in &report.devotions {
        render_devotion_ablation(devo, base_dps, base_survival, &mut out);
    }
    out
}

fn render_slot_ablation(
    _ev: &gd_evaluator::build::Evaluator,
    slot: &SlotAblation,
    base_dps: f32,
    base_survival: f32,
    out: &mut String,
) {
    out.push_str(&format!(
        "--- {}  {} ({}) ---\n",
        slot.slot.name(),
        slot.item_name,
        slot.item_path
    ));
    let w = &slot.whole;
    out.push_str(&format!(
        "  removing the item:   dps {:.0} -> {:.0} ({})  survival {}\n",
        base_dps,
        w.removed_dps,
        pct(-w.dps_frac),
        pct(-w.survival_delta / base_survival.max(1.0))
    ));
    for p in &slot.pieces {
        out.push_str(&format!(
            "  removing the {:<10} dps {:.0} -> {:.0} ({})  survival {}\n",
            p.label,
            base_dps,
            p.removed_dps,
            pct(-p.dps_frac),
            pct(-p.survival_delta / base_survival.max(1.0))
        ));
    }
    if !slot.set_bonuses.is_empty() {
        out.push_str("  set bonuses:\n");
        for s in &slot.set_bonuses {
            out.push_str(&format!(
                "    {} ({} pieces, {}-piece tier{}) — removing this piece: {}\n",
                s.set_name,
                s.piece_count,
                s.tier + 1,
                if s.has_tier_bonus { " active" } else { "" },
                if s.broken_by_removal {
                    " breaks the tier"
                } else {
                    " does not break the tier"
                }
            ));
        }
    }
    if !slot.skill_bonuses.is_empty() {
        out.push_str("  skill bonuses:\n");
        for b in &slot.skill_bonuses {
            out.push_str(&format!(
                "    {} +{} (via {})\n",
                b.skill_name, b.levels, b.via
            ));
        }
    }
    if !slot.skill_modifiers.is_empty() {
        out.push_str("  skill modifiers:\n");
        for m in &slot.skill_modifiers {
            out.push_str(&format!("    {} (via {})\n", m.modified_name, m.via));
        }
    }
    if !slot.constraints_repaired.is_empty() {
        out.push_str("  constraints this item repairs:\n");
        for c in &slot.constraints_repaired {
            out.push_str(&format!("    {c}\n"));
        }
    }
    let a = &slot.best_alternative;
    if a.item_name.is_empty() {
        out.push_str("  best alternative: none in the searched candidate pool\n");
    } else {
        out.push_str(&format!(
            "  best alternative: {} ({})  score {:.0} vs chosen {:.0} ({}){}{}\n",
            a.item_name,
            a.item_path,
            a.score,
            a.chosen_score,
            pct(-a.score_frac),
            if a.chosen_in_pool {
                ""
            } else {
                "  (the equipped item is not in the scanned pool)"
            },
            if a.honesty_ok {
                ""
            } else {
                "  [honesty FAILED]"
            }
        ));
    }
}

fn render_skill_ablation(skill: &SkillAblation, base_survival: f32, out: &mut String) {
    out.push_str(&format!(
        "--- {} ({} pts + {} gear = {} effective) ---\n",
        skill.name, skill.hard_points, skill.gear_bonus, skill.effective_level
    ));
    for st in &skill.steps {
        out.push_str(&format!(
            "  {} -> {}: {:.1}% dps{}  survival {}{}\n",
            st.from,
            st.to,
            st.dps_frac * 100.0,
            match st.dps_delta {
                d if d >= 0.0 => format!(" (+{d:.0})"),
                d => format!(" ({d:.0})"),
            },
            pct(st.survival_delta / base_survival.max(1.0)),
            if st.breakpoint { "  [breakpoint]" } else { "" }
        ));
    }
}

fn render_mastery_ablation(mastery: &MasteryAblation, base_survival: f32, out: &mut String) {
    out.push_str(&format!(
        "--- {} mastery ({} pts) ---\n",
        mastery.class_name, mastery.points
    ));
    for st in &mastery.steps {
        let unlock = if st.unlocks.is_empty() {
            String::new()
        } else {
            format!("  unlocks {} —", st.unlocks.join(", "))
        };
        out.push_str(&format!(
            "  {} -> {}:{} net {:.1}% dps{}  survival {}\n",
            st.from,
            st.to,
            unlock,
            st.dps_frac * 100.0,
            match st.dps_delta {
                d if d >= 0.0 => format!(" (+{d:.0})"),
                d => format!(" ({d:.0})"),
            },
            pct(st.survival_delta / base_survival.max(1.0))
        ));
    }
}

fn render_devotion_ablation(
    devo: &DevotionAblation,
    base_dps: f32,
    base_survival: f32,
    out: &mut String,
) {
    out.push_str(&format!("--- {} ({} pts) ---\n", devo.name, devo.points));
    if !devo.stats.is_empty() {
        out.push_str("  grants:");
        for (name, v) in devo.stats.iter().take(6) {
            out.push_str(&format!(" {name} {v:.1}"));
        }
        if devo.stats.len() > 6 {
            out.push_str(&format!(" (+{} more)", devo.stats.len() - 6));
        }
        out.push('\n');
    }
    if !devo.given_affinity.is_empty() {
        out.push_str(&format!(
            "  gives affinity: {}\n",
            devo.given_affinity
                .iter()
                .map(|(n, v)| format!("{n} {v:.1}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !devo.required_affinity.is_empty() {
        out.push_str(&format!(
            "  requires affinity: {}\n",
            devo.required_affinity
                .iter()
                .map(|(n, v)| format!("{n} {v:.1}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if devo.removable {
        out.push_str("  dependency chain: removable without breaking the layout (a temporary feeder or fully independent)\n");
    } else {
        out.push_str("  dependency chain: NOT removable — supports:\n");
        for (c, color, req, pool) in &devo.dependents {
            out.push_str(&format!(
                "    {c} ({color} requirement {req}, pool without this constellation {pool})\n"
            ));
        }
    }
    if let Some(p) = &devo.proc {
        out.push_str(&format!(
            "  proc {} ({}): {}% per trigger, ICD {:.1}s{}  bound to {}  expected {:.3}/s, uptime {:.1}%{}\n",
            p.star,
            p.trigger,
            p.chance,
            p.icd,
            if p.duration > 0.0 {
                format!(", window {:.1}s", p.duration)
            } else {
                String::new()
            },
            p.bound_to.as_deref().unwrap_or("(none — defensive trigger)"),
            p.trigger_rate,
            p.uptime * 100.0,
            if p.stream_derived { "  (stream-derived)" } else { "" }
        ));
        out.push_str(&format!("    rationale: {}\n", p.rationale));
    }
    out.push_str(&format!(
        "  removing the constellation: dps {:.0} -> {:.0} ({})  survival {}\n",
        base_dps,
        devo.removed_dps,
        pct(-devo.dps_frac),
        pct(-devo.survival_delta / base_survival.max(1.0))
    ));
}

/// Import a Grim Dawn character save (`player.gdc`) into a build spec with
/// the per-item roll seeds attached. The save stores record paths and the
/// roll seeds, not the rolled values; seeds ride along so the seed
/// reconstruction can recover the exact rolls, and the spec evaluates at the
/// nominal values (or under `--roll-mode min/max` envelopes) until then.
/// The save does not record the main attack skill: `--main-skill` resolves
/// one (name fragment or record path, like the search --skill); without it
/// the spec leaves `main_skill` unset and dps evaluates to 0.
fn import_save(
    game_dir: &std::path::Path,
    save_path: &std::path::Path,
    output: Option<&std::path::Path>,
    main_skill: Option<&str>,
) -> Result<()> {
    let data = std::fs::read(save_path)
        .with_context(|| format!("reading save {}", save_path.display()))?;
    let character = gd_model::save::parse_save(&data)
        .with_context(|| format!("parsing save {}", save_path.display()))?;

    let LoadedModel {
        store,
        trees,
        items,
        ..
    } = load_model(game_dir)?;
    let fingerprint = store.provenance.fingerprint();

    // Resolve the main skill like the search --skill: exact record path, or
    // a case-insensitive skill-name fragment.
    let main_skill = match main_skill {
        None => None,
        Some(s) => {
            let hit = trees
                .iter()
                .flat_map(|t| t.skills.iter())
                .find(|sk| {
                    sk.path == s
                        || sk
                            .name
                            .to_ascii_lowercase()
                            .contains(&s.to_ascii_lowercase())
                })
                .map(|sk| sk.path.clone());
            match hit {
                Some(p) => Some(p),
                None => bail!("--main-skill: no skill matches {s:?}"),
            }
        }
    };

    let mut spec = character_spec(
        &character,
        &items,
        save_path,
        &fingerprint,
        &store.provenance.game_version,
    )?;
    if let Some(path) = main_skill {
        spec.as_object_mut()
            .expect("character_spec returns an object")
            .insert("main_skill".to_string(), serde_json::Value::from(path));
    } else {
        eprintln!(
            "WARNING: the imported spec has no main skill; `gdmm build` evaluates its dps as 0. \
             Pass --main-skill <skill-name-or-record-path> (e.g. --main-skill grenado) to set it."
        );
    }
    // non-player-usable gear stays in the imported spec (preserved for
    // diagnosis), but the import says so; `gdmm build`/`gdmm validate` then
    // reject it with the NonPlayerItem diagnostic.
    if let Some(gear) = spec.get("gear").and_then(|g| g.as_object()) {
        for (slot, entry) in gear {
            let path = match entry {
                serde_json::Value::String(p) => Some(p.as_str()),
                serde_json::Value::Object(map) => map.get("item").and_then(|v| v.as_str()),
                _ => None,
            };
            if let Some(path) = path
                && !items.is_player_usable(path)
            {
                eprintln!(
                    "WARNING: {slot} uses {path:?}, which is not player-usable (actor/internal \
                     equipment). The imported spec keeps it for diagnosis, but validation \
                     rejects it and search never proposes it."
                );
            }
        }
    }
    let json = serde_json::to_string_pretty(&spec)?;
    match output {
        Some(path) => {
            std::fs::write(path, &json)
                .with_context(|| format!("writing spec {}", path.display()))?;
            println!("imported {} -> {}", character.name, path.display());
        }
        None => println!("{json}"),
    }
    Ok(())
}

/// Every `player.gdc` under the Steam userdata save dir of the
/// auto-discovered bottle (`<Steam>/userdata/*/219990/remote/save/main/*/
/// player.gdc`, where `<Steam>` is the ancestor of the game dir that owns a
/// `userdata` sibling), sorted for a stable report.
fn discovered_saves(game_dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(userdata) = game_dir
        .ancestors()
        .find(|a| a.join("userdata").is_dir())
        .map(|a| a.join("userdata"))
    else {
        return out;
    };
    let Ok(users) = std::fs::read_dir(&userdata) else {
        return out;
    };
    for user in users.flatten() {
        let remote = user.path().join("219990/remote/save/main");
        let Ok(characters) = std::fs::read_dir(&remote) else {
            continue;
        };
        for character in characters.flatten() {
            let save = character.path().join("player.gdc");
            if save.is_file() {
                out.push(save);
            }
        }
    }
    out.sort();
    out
}

/// corpus collection + distribution fit over the given saves. Every
/// equipped item's jittered stats become a (item instance, roll, data
/// min/max) triple pinned by the data fingerprint; the fit runs whenever
/// a source attaches observed rolls. Saves that do not parse (the v11
/// layout, single-mastery characters) are reported, not dropped silently.
fn roll_corpus(game_dir: &std::path::Path, saves: &[PathBuf], report: bool) -> Result<()> {
    let LoadedModel {
        store,
        vocab,
        items,
        ..
    } = load_model(game_dir)?;
    let fingerprint = store.provenance.fingerprint();
    let game_version = store.provenance.game_version.clone();

    let saves = if saves.is_empty() {
        let found = discovered_saves(game_dir);
        if found.is_empty() {
            println!(
                "roll-corpus: no save paths given and no player.gdc found under the bottle; pass save paths"
            );
        }
        found
    } else {
        saves.to_vec()
    };

    let mut all_triples: Vec<gd_model::rollcorpus::CorpusTriple> = Vec::new();
    let mut per_save: Vec<(String, String)> = Vec::new(); // label, status line
    for save in &saves {
        let label = save.display().to_string();
        let data = match std::fs::read(save) {
            Ok(d) => d,
            Err(e) => {
                per_save.push((label.clone(), format!("unreadable: {e}")));
                continue;
            }
        };
        let character = match gd_model::save::parse_save(&data) {
            Ok(c) => c,
            Err(e) => {
                per_save.push((label.clone(), format!("import rejected: {e}")));
                continue;
            }
        };
        // The corpus works on parsed save items; full import also
        // builds a spec, which some parses reject (single-mastery
        // characters). Note that so the report does not overstate coverage.
        let spec_status =
            match character_spec(&character, &items, save, &fingerprint, &game_version) {
                Ok(_) => String::new(),
                Err(e) => format!(" (spec import failed: {e})"),
            };
        let save_label = format!("{} ({})", character.name, label);
        let (triples, warnings) =
            gd_model::rollcorpus::collect_corpus(gd_model::rollcorpus::CorpusInput {
                save: &character,
                save_label: save_label.clone(),
                items: &items,
                vocab: &vocab,
                data_fingerprint: fingerprint.clone(),
                game_version: game_version.clone(),
            });
        if report {
            for triple in &triples {
                println!(
                    "  triple {:<18} {:<9} {:>6} {:<38} nominal {:<10} range [{:.1}, {:.1}] (jitter {:.0}%) seeds {:08x}/{:08x}/{:08x}",
                    triple.slot,
                    triple.source.label(),
                    triple.family.label(),
                    triple.stat,
                    triple.nominal,
                    triple.min,
                    triple.max,
                    triple.jitter_pct,
                    triple.seed,
                    triple.component_seed,
                    triple.augment_seed,
                );
            }
            for warning in &warnings {
                println!("  warn: {warning}");
            }
        }
        let n = triples.len();
        per_save.push((
            save_label,
            format!(
                "{n} jittered stats over {} equipped items{spec_status}",
                triples_n_items(&triples)
            ),
        ));
        all_triples.extend(triples);
    }

    let observed: Vec<&gd_model::rollcorpus::CorpusTriple> =
        all_triples.iter().filter(|t| t.roll.is_some()).collect();

    let fit = report_corpus(&all_triples, &per_save, &game_version, &items);

    println!("\n== seed reconstruction status ==");
    println!("  available seed fields per item: item_seed, component_seed, augment_seed");
    println!("  exact roll reproduction is not verifiable without observed values:");
    println!("  - neither the v4 nor the v11 inventory layout stores per-item rolled");
    println!("    values (v11 adds only the ascended affix record and reroll counters),");
    println!("    and no in-game tooltip captures exist in this repo");
    println!("  - the built-in roll engine predicts per-item values by");
    println!("    replaying the seeds through the game's MINSTD PRNG and the");
    println!("    per-store draw order; the damage and defense draw order is not");
    println!("    validated against fresh in-game captures");
    println!("  - still missing for exact reproduction: observed values and the value");
    println!("    quantization (grid/rounding) vs the game");

    if observed.is_empty() {
        println!("\nverdict: not enough evidence; staying with data-defined roll ranges");
        println!(
            "  (0 of {} corpus triples carry an observed rolled value)",
            all_triples.len()
        );
        println!("  The nominal/imported/min/max/conservative modes remain the roll model;");
        println!("  the roll ranges they use are data-defined (lootRandomizerJitter), not fitted.");
        println!("seed optimization: explicitly out of scope (brief non-goal); with no observed");
        println!("  values there is nothing to optimize against. Exact-seed search is");
        println!("  disabled, and robustness stays a rerank.");
    } else {
        let (_, p) = fit.ks_held_out.unwrap_or((f64::MAX, 0.0));
        if p >= 0.05 {
            println!("\nverdict: uniform over [min, max] matches the held-out corpus");
        } else {
            println!(
                "\nverdict: held-out fit rejects uniform; staying with data-defined roll ranges"
            );
        }
    }
    Ok(())
}

/// The shared corpus report (used by `roll-corpus` and `capture-rolls`):
/// per-save status, totals, per-family, per-version, the jitter census, and
/// the held-out distribution fit. Returns the fit so callers can render
/// their own verdict.
fn report_corpus(
    all_triples: &[gd_model::rollcorpus::CorpusTriple],
    per_save: &[(String, String)],
    game_version: &str,
    items: &gd_model::items::ItemDb,
) -> gd_model::rollcorpus::FitReport {
    println!("\n== roll corpus ==");
    for (label, status) in per_save {
        println!("  {label}: {status}");
    }
    println!("  ---");
    println!(
        "  total triples: {} (observed rolls: {})",
        all_triples.len(),
        all_triples.iter().filter(|t| t.roll.is_some()).count()
    );

    println!("\n== triples by stat family ==");
    let mut by_family: std::collections::BTreeMap<gd_model::rollcorpus::StatFamily, usize> =
        std::collections::BTreeMap::new();
    for triple in all_triples {
        *by_family.entry(triple.family).or_default() += 1;
    }
    for (family, count) in &by_family {
        println!("  {:<8} {count}", family.label());
    }

    println!("\n== triples by data version ==");
    let mut by_version: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for triple in all_triples {
        *by_version.entry(&triple.data_fingerprint).or_default() += 1;
    }
    for (fp, count) in &by_version {
        println!(
            "  {count} triples @ {} ({})",
            &fp[..12.min(fp.len())],
            game_version
        );
    }

    println!("\n== jitter census (data-defined roll ranges) ==");
    let census =
        gd_model::rollcorpus::jitter_census(&items.prefixes, &items.suffixes, &items.relic_bonuses);
    if census.is_empty() {
        println!("  no nonzero-lootRandomizerJitter affix records in the loaded data");
    } else {
        for (jitter, records) in &census {
            println!("  {jitter:>5.0}% jitter on {records} affix/relic-bonus records");
        }
    }

    let fit = gd_model::rollcorpus::fit_positions(all_triples);
    println!("\n== distribution fit (KS vs uniform over [min, max]) ==");
    if fit.n_observed == 0 {
        println!("  no observed rolls: the fit cannot run. Every save layout read so far");
        println!("  (inventory blocks v4 and v11, GDCX-documented) stores only the roll seeds");
        println!("  (`item_seed`/`component_seed`/`augment_seed`) plus reroll counters, never");
        println!("  rolled values, so every corpus triple's `roll` is unobserved. Observed");
        println!("  per-item values need in-game v1.3 tooltip captures of the");
        println!("  character's items from the owner.");
    } else {
        let p = |x: Option<(f64, f64)>| match x {
            Some((d, p)) => format!("D = {d:.4}, p = {p:.4}"),
            None => "n/a".to_string(),
        };
        println!("  observed triples: {}", fit.n_observed);
        println!(
            "  mean position: {:.4} (std {:.4}; uniform mean 0.5, std 0.2887)",
            fit.mean_position.unwrap_or(f64::NAN),
            fit.std_position.unwrap_or(f64::NAN)
        );
        println!("  KS all:       {}", p(fit.ks_all));
        println!("  KS fit half:  {}", p(fit.ks_fit));
        println!("  KS held-out:  {}", p(fit.ks_held_out));
    }
    fit
}

/// Number of distinct equipped items a triple set came from.
fn triples_n_items(triples: &[gd_model::rollcorpus::CorpusTriple]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for t in triples {
        seen.insert((t.slot.as_str(), t.base.as_str(), t.seed));
    }
    seen.len()
}

/// Resolve a manifest-relative path (absolute paths pass through).
fn manifest_path_resolve(manifest_dir: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        manifest_dir.join(path)
    }
}

/// `gdmm compare-capture <manifest.json>` — for every state, import
/// the save, run the ledger, and render the per-term model-vs-game table
/// exactly per docs/capture-protocol.md. `game-derived` is filled ONLY from
/// the manifest's recorded values; unsupplied fields render "pending" and
/// are never inferred. Exits nonzero on any validation failure.
fn compare_capture(
    game_dir: &Path,
    manifest_path: &Path,
    roll_mode: gd_model::rolls::RollMode,
) -> Result<()> {
    let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let raw = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("reading manifest {}", manifest_path.display()))?;
    let manifest = gd_model::capture::CaptureManifest::from_json(&raw).map_err(|problems| {
        anyhow::anyhow!(
            "manifest {} failed validation:\n  {}",
            manifest_path.display(),
            problems.join("\n  ")
        )
    })?;
    let main_skill = manifest.main_skill.clone().ok_or_else(|| {
        anyhow::anyhow!(
            "manifest {} sets no main_skill; compare-capture needs it to run the ledger \
             (add \"main_skill\": \"<record path or name fragment>\" to the manifest)",
            manifest_path.display()
        )
    })?;

    let LoadedModel {
        store,
        mut vocab,
        mut trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let fingerprint = store.provenance.fingerprint();
    if fingerprint != manifest.game_fingerprint {
        bail!(
            "manifest game_fingerprint {} does not match the loaded data fingerprint {}; \
             the capture was taken against different data and its terms are not comparable \
             (installed build {}, pinned build {} — run `gdmm fixtures repin` to re-pin the \
             manifest and review the diff)",
            manifest.game_fingerprint,
            fingerprint,
            store.provenance.game_version,
            manifest.game_version,
        );
    }
    let game_version = store.provenance.game_version.clone();

    println!(
        "== compare-capture: {} ({} states, level {}, {}) ==",
        manifest.character,
        manifest.states.len(),
        manifest.level,
        manifest.difficulty
    );
    let mut states_out: Vec<serde_json::Value> = Vec::new();
    let mut problems: Vec<String> = Vec::new();

    for state in &manifest.states {
        let save_path = manifest_path_resolve(manifest_dir, &state.save_path);
        let data = match std::fs::read(&save_path) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!(
                    "state {}: reading save {}: {e}",
                    state.name,
                    save_path.display()
                ));
                continue;
            }
        };
        let character = match gd_model::save::parse_save(&data) {
            Ok(c) => c,
            Err(e) => {
                problems.push(format!(
                    "state {}: importing save {}: {e}",
                    state.name,
                    save_path.display()
                ));
                continue;
            }
        };
        if character.level != manifest.level {
            problems.push(format!(
                "state {}: save {} holds level {}, but the manifest declares level {}",
                state.name,
                save_path.display(),
                character.level,
                manifest.level
            ));
            continue;
        }
        let mut spec =
            match character_spec(&character, &items, &save_path, &fingerprint, &game_version) {
                Ok(s) => s,
                Err(e) => {
                    problems.push(format!("state {}: building the spec: {e}", state.name));
                    continue;
                }
            };
        spec["main_skill"] = serde_json::Value::from(main_skill.clone());
        let (build, resolved_main, target, char_cfg) =
            match parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions) {
                Ok(v) => v,
                Err(e) => {
                    problems.push(format!(
                        "state {}: parsing the imported build (main_skill {main_skill:?}): {e}",
                        state.name
                    ));
                    continue;
                }
            };
        let Some(resolved_main) = resolved_main else {
            problems.push(format!(
                "state {}: main_skill {main_skill:?} did not resolve to a skill",
                state.name
            ));
            continue;
        };
        let mut ev = new_evaluator(&trees, &items, &vocab, &devotions);
        ev.data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
        ev.roll_mode = roll_mode;
        if let Err(e) = attach_imported_rolls(&mut ev, &build, &items, &vocab) {
            problems.push(format!("state {}: {e:#}", state.name));
            continue;
        }
        let ct = match gd_evaluator::ledger::capture_terms(
            &ev,
            &build,
            &resolved_main,
            &target,
            &char_cfg,
        ) {
            Ok(ct) => ct,
            Err(e) => {
                problems.push(format!("state {}: ledger failed: {e}", state.name));
                continue;
            }
        };

        // Merge the manifest's game-derived values: term keys first, then
        // ledger-line keys; anything else is an unmatched (typo) key.
        let mut key_set = std::collections::BTreeSet::new();
        let mut game_by_key: std::collections::BTreeMap<&str, f32> =
            std::collections::BTreeMap::new();
        for (k, v) in &state.game_derived {
            let Some(n) = v.as_f64() else {
                problems.push(format!(
                    "state {}: game_derived[{k:?}] must be a number",
                    state.name
                ));
                continue;
            };
            game_by_key.insert(k.as_str(), n as f32);
        }
        let mut terms_json: Vec<serde_json::Value> = Vec::new();
        for term in &ct.terms {
            key_set.insert(term.key.as_str());
            let game = game_by_key.get(term.key.as_str()).copied();
            let difference = game.map(|g| g - term.model);
            terms_json.push(serde_json::json!({
                "key": term.key,
                "label": term.label,
                "model": term.model,
                "game": game,
                "difference": difference,
            }));
        }
        let mut ledger_json: Vec<serde_json::Value> = Vec::new();
        for line in &ct.ledger.lines {
            key_set.insert(line.key.as_str());
            let game = game_by_key.get(line.key.as_str()).copied();
            let difference = game.map(|g| g - line.value);
            ledger_json.push(serde_json::json!({
                "key": line.key,
                "stage": line.stage,
                "type": if line.dmg_type < gd_model::damage::N_TYPES as u8 {
                    gd_model::damage::type_name(line.dmg_type)
                } else {
                    "-"
                },
                "source": line.source,
                "model": line.value,
                "game": game,
                "difference": difference,
            }));
        }
        let mut unused: Vec<&str> = state
            .game_derived
            .keys()
            .filter(|k| !key_set.contains(k.as_str()))
            .map(|k| k.as_str())
            .collect();
        unused.sort();
        for k in &unused {
            problems.push(format!(
                "state {}: game_derived[{k:?}] matches no term and no ledger line (typo, or the term does not exist for this skill)",
                state.name
            ));
        }

        println!("\n== state: {} ==", state.name);
        println!(
            "  save: {} (character {}, level {})",
            save_path.display(),
            character.name,
            character.level
        );
        println!(
            "  save base life/energy (BASE, pre-gear — the naked captures arbitrate the final sheet): {:.0} / {:.0}",
            character.health, character.energy
        );
        println!("  main skill: {resolved_main}");
        let form_label = match &state.form {
            gd_model::capture::FormState::Null => "null".to_string(),
            gd_model::capture::FormState::Value(v) => v.to_string(),
        };
        println!(
            "  toggles: {:?}  form: {}  notes: {:?}",
            state.toggles, form_label, state.notes
        );
        println!();
        println!(
            "{:<44} {:>12} {:>18} {:>12}",
            "term", "model", "game-derived", "difference"
        );
        for t in &terms_json {
            let game = match t["game"].as_f64() {
                Some(v) => format!("{v:>14.1}"),
                None => "          pending".to_string(),
            };
            let diff = match t["difference"].as_f64() {
                Some(v) => format!("{v:>+12.1}"),
                None => "           -".to_string(),
            };
            println!(
                "{:<44} {:>12.1} {} {}",
                t["label"].as_str().unwrap(),
                t["model"].as_f64().unwrap(),
                game,
                diff
            );
        }
        if !ledger_json.is_empty() {
            println!("  -- ledger terms --");
            for l in &ledger_json {
                let game = match l["game"].as_f64() {
                    Some(v) => format!("{v:>14.1}"),
                    None => "          pending".to_string(),
                };
                let diff = match l["difference"].as_f64() {
                    Some(v) => format!("{v:>+12.1}"),
                    None => "           -".to_string(),
                };
                println!(
                    "{:<44} {:>12.1} {} {}   {}",
                    format!(
                        "{} {}",
                        l["type"].as_str().unwrap(),
                        l["stage"].as_str().unwrap()
                    ),
                    l["model"].as_f64().unwrap(),
                    game,
                    diff,
                    l["source"].as_str().unwrap()
                );
            }
        }
        println!(
            "  ledger dps {:.1}  evaluator dps {:.1}  residual {:.6}",
            ct.ledger.dps,
            ct.ledger.dps - ct.dps_residual,
            ct.dps_residual
        );

        states_out.push(serde_json::json!({
            "state": state.name,
            "save_path": save_path.display().to_string(),
            "imported_character": character.name,
            "imported_level": character.level,
            "save_base_life": character.health,
            "save_base_energy": character.energy,
            "main_skill": resolved_main,
            "toggles": state.toggles,
            "form": match &state.form {
                gd_model::capture::FormState::Null => serde_json::Value::Null,
                gd_model::capture::FormState::Value(v) => v.clone(),
            },
            "notes": state.notes,
            "terms": terms_json,
            "ledger_lines": ledger_json,
            "dps": ct.ledger.dps,
            "dps_residual": ct.dps_residual,
        }));
    }

    let output = serde_json::json!({
        "schema": gd_model::capture::CAPTURE_SCHEMA,
        "character": manifest.character,
        "game_fingerprint": fingerprint,
        "game_version": game_version,
        "difficulty": manifest.difficulty,
        "level": manifest.level,
        "main_skill": main_skill,
        "states": states_out,
    });
    println!("\n== capture JSON ==");
    println!("{}", serde_json::to_string_pretty(&output)?);

    if problems.is_empty() {
        Ok(())
    } else {
        bail!(
            "compare-capture found {} problem(s):\n  {}",
            problems.len(),
            problems.join("\n  ")
        );
    }
}

/// `gdmm capture-rolls <manifest.json>` — ingest the manifest's
/// `rolls_observed` into the roll corpus (each observation attaches to the
/// corpus triple it uniquely describes, as `roll: Some(value)`), report the
/// corpus stats, and run the four-question roll analysis when >= 100
/// observed rolls exist. With fewer, the run reports the shortfall and
/// makes no inference.
fn capture_rolls_from_manifest(
    game_dir: &Path,
    manifest_path: &Path,
    verdict_path: &Path,
) -> Result<()> {
    let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let raw = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("reading manifest {}", manifest_path.display()))?;
    let manifest = gd_model::capture::CaptureManifest::from_json(&raw).map_err(|problems| {
        anyhow::anyhow!(
            "manifest {} failed validation:\n  {}",
            manifest_path.display(),
            problems.join("\n  ")
        )
    })?;

    let LoadedModel {
        store,
        vocab,
        items,
        ..
    } = load_model(game_dir)?;
    let fingerprint = store.provenance.fingerprint();
    if fingerprint != manifest.game_fingerprint {
        bail!(
            "manifest game_fingerprint {} does not match the loaded data fingerprint {}; \
             the observed rolls were taken against different data and cannot be ingested \
             (installed build {}, pinned build {} — run `gdmm fixtures repin` to re-pin the \
             manifest and review the diff)",
            manifest.game_fingerprint,
            fingerprint,
            store.provenance.game_version,
            manifest.game_version,
        );
    }
    let game_version = store.provenance.game_version.clone();

    // Collect the corpus over every state save of the manifest.
    let mut all_triples: Vec<gd_model::rollcorpus::CorpusTriple> = Vec::new();
    let mut per_save: Vec<(String, String)> = Vec::new();
    for state in &manifest.states {
        let save_path = manifest_path_resolve(manifest_dir, &state.save_path);
        let data = std::fs::read(&save_path).with_context(|| {
            format!("state {}: reading save {}", state.name, save_path.display())
        })?;
        let character = gd_model::save::parse_save(&data).with_context(|| {
            format!(
                "state {}: importing save {}",
                state.name,
                save_path.display()
            )
        })?;
        let save_label = format!("{} ({})", character.name, save_path.display());
        let (triples, warnings) =
            gd_model::rollcorpus::collect_corpus(gd_model::rollcorpus::CorpusInput {
                save: &character,
                save_label: save_label.clone(),
                items: &items,
                vocab: &vocab,
                data_fingerprint: fingerprint.clone(),
                game_version: game_version.clone(),
            });
        for warning in &warnings {
            println!("  warn: {warning}");
        }
        let n = triples.len();
        per_save.push((save_label, format!("{n} jittered stats")));
        all_triples.extend(triples);
    }

    // Attach every observation; unmatched or ambiguous ones fail the run.
    let mut matched: Vec<String> = Vec::new();
    let mut unmatched: Vec<String> = Vec::new();
    let mut ambiguous: Vec<String> = Vec::new();
    for obs in &manifest.rolls_observed {
        let outcome = gd_model::capture::match_observation(obs, &all_triples);
        match outcome {
            gd_model::capture::ObservedMatch::Matched { triple } => {
                let idx = all_triples
                    .iter()
                    .position(|t| std::ptr::eq(t, triple))
                    .expect("matched triple is in the corpus");
                all_triples[idx].roll = Some(obs.observed);
                let t = &all_triples[idx];
                matched.push(format!(
                    "  {} {} {} = {} (range [{}, {}], nominal {})",
                    t.save_label, t.slot, t.stat, obs.observed, obs.min, obs.max, obs.nominal
                ));
            }
            gd_model::capture::ObservedMatch::Unmatched { reason } => unmatched.push(format!(
                "  {} ({} {}): {reason}",
                obs.item, obs.slot, obs.stat
            )),
            gd_model::capture::ObservedMatch::Ambiguous { candidates } => {
                let c: Vec<String> = candidates
                    .iter()
                    .map(|t| format!("{} {} {}", t.save_label, t.slot, t.stat))
                    .collect();
                ambiguous.push(format!(
                    "  {} ({} {}): {} candidate triples — {}",
                    obs.item,
                    obs.slot,
                    obs.stat,
                    c.len(),
                    c.join("; ")
                ));
            }
        }
    }
    if !unmatched.is_empty() || !ambiguous.is_empty() {
        bail!(
            "capture-rolls: {} observations matched, {} unmatched, {} ambiguous — \
             no observation is dropped silently:\n{}\n{}",
            matched.len(),
            unmatched.len(),
            ambiguous.len(),
            unmatched.join("\n"),
            ambiguous.join("\n")
        );
    }

    let fit = report_corpus(&all_triples, &per_save, &game_version, &items);
    if matched.is_empty() {
        println!(
            "\nnote: the manifest has no rolls_observed; only the seed-carrying triples are reported."
        );
    } else {
        println!("\n== observed rolls ingested ==");
        for line in &matched {
            println!("{line}");
        }
    }

    // The four-question analysis. Below the threshold: insufficiency, no
    // inference, no document.
    let analysis = gd_model::rollcorpus::analyze_rolls(&all_triples);
    if analysis.n < gd_model::rollcorpus::ROLL_ANALYSIS_MIN {
        println!("\n== roll analysis (four questions) ==");
        println!(
            "  insufficient — need {} more observed rolls ({} < {})",
            gd_model::rollcorpus::ROLL_ANALYSIS_MIN - analysis.n,
            analysis.n,
            gd_model::rollcorpus::ROLL_ANALYSIS_MIN
        );
        println!(
            "  no inference until the corpus reaches at least {} observed values",
            gd_model::rollcorpus::ROLL_ANALYSIS_MIN
        );
        println!("  (the verdict document is only written when the analysis can run)");
    } else {
        print_roll_analysis(&analysis);
        write_roll_analysis_verdict(
            verdict_path,
            &manifest,
            &fingerprint,
            &game_version,
            &analysis,
            &all_triples,
        )?;
    }
    let _ = fit;
    Ok(())
}

/// Render the four-question analysis to stdout.
fn print_roll_analysis(analysis: &gd_model::rollcorpus::RollAnalysis) {
    println!("\n== roll analysis (four questions) ==");
    println!("  observed rolls: {}", analysis.n);
    let p = |x: Option<(f64, f64)>| match x {
        Some((d, p)) => format!("D = {d:.4}, p = {p:.4}"),
        None => "n/a".to_string(),
    };
    println!(
        "  1. uniformity within the published range: {}",
        p(analysis.ks_uniform)
    );
    println!(
        "  2. quantization: {} distinct positions of {} observations{}",
        analysis.distinct_positions,
        analysis.n,
        analysis
            .quantized_step
            .map(|s| format!(" (typical step {s:.4})"))
            .unwrap_or_default()
    );
    if analysis.cross_stat_pairs > 0 {
        println!(
            "  3. same-item cross-stat correlation: {} stat pairs, mean r = {:.3}, mean |r| = {:.3}",
            analysis.cross_stat_pairs,
            analysis.cross_stat_mean_r.unwrap_or(f64::NAN),
            analysis.cross_stat_mean_abs_r.unwrap_or(f64::NAN)
        );
    } else {
        println!("  3. same-item cross-stat correlation: no stat pair co-occurs on >= 5 items");
    }
    let seed = analysis
        .seed_spearman
        .map(|r| format!("{r:.3}"))
        .unwrap_or_else(|| "n/a (all seeds equal)".to_string());
    println!("  4. seed-dependence: Spearman(seed, position) = {seed}");
    for (family, r) in &analysis.seed_family_spearman {
        println!("       {} family: {r:.3}", family.label());
    }
}

/// Write the verdict document (only called with >= ROLL_ANALYSIS_MIN
/// observed rolls — below that the run makes no inference and writes
/// nothing).
fn write_roll_analysis_verdict(
    verdict_path: &Path,
    manifest: &gd_model::capture::CaptureManifest,
    fingerprint: &str,
    game_version: &str,
    analysis: &gd_model::rollcorpus::RollAnalysis,
    triples: &[gd_model::rollcorpus::CorpusTriple],
) -> Result<()> {
    let p = |x: Option<(f64, f64)>| match x {
        Some((d, p)) => format!("D = {d:.4}, p = {p:.4}"),
        None => "n/a".to_string(),
    };
    let mut out = String::new();
    out.push_str(&format!(
        "# Roll analysis verdict — {}\n\n",
        manifest.character
    ));
    out.push_str("Generated by `gdmm capture-rolls`.\n");
    out.push_str(&format!("- character: `{}`\n", manifest.character));
    out.push_str(&format!(
        "- observed rolls: {} (of {} corpus triples)\n",
        analysis.n,
        triples.len()
    ));
    out.push_str(&format!(
        "- data fingerprint: `{fingerprint}` (game `{game_version}`)\n"
    ));
    out.push_str(&format!(
        "- difficulty: {} (level {})\n\n",
        manifest.difficulty, manifest.level
    ));
    out.push_str("## 1. Uniformity within the published range\n\n");
    out.push_str(&format!(
        "Two-sided Kolmogorov-Smirnov of the observed positions against uniform(0,1): {}.\n\n",
        p(analysis.ks_uniform)
    ));
    if let Some((_, pv)) = analysis.ks_uniform {
        if pv >= 0.05 {
            out.push_str("Uniformity is not rejected at the 5% level.\n");
        } else {
            out.push_str("Uniformity is rejected at the 5% level.\n");
        }
    }
    out.push_str("\n## 2. Quantization\n\n");
    out.push_str(&format!(
        "{} distinct positions over {} observations{}.\n\n",
        analysis.distinct_positions,
        analysis.n,
        if analysis.quantized {
            format!(
                " — quantized (typical step {})",
                analysis
                    .quantized_step
                    .map(|s| format!("{s:.4}"))
                    .unwrap_or_else(|| "n/a".to_string())
            )
        } else {
            " — no quantization detected".to_string()
        }
    ));
    out.push_str("\n## 3. Same-item cross-stat correlation\n\n");
    if analysis.cross_stat_pairs > 0 {
        out.push_str(&format!(
            "{} stat pairs co-occurring on >= 5 item instances: mean r = {:.3}, mean |r| = {:.3}.\n\n",
            analysis.cross_stat_pairs,
            analysis.cross_stat_mean_r.unwrap_or(f64::NAN),
            analysis.cross_stat_mean_abs_r.unwrap_or(f64::NAN)
        ));
    } else {
        out.push_str(
            "No stat pair co-occurs on >= 5 item instances; this question stays open.\n\n",
        );
    }
    out.push_str("\n## 4. Seed-dependence\n\n");
    out.push_str(&format!(
        "Spearman(seed, position): {}.\n\n",
        analysis
            .seed_spearman
            .map(|r| format!("{r:.3}"))
            .unwrap_or_else(|| "n/a (all seeds equal)".to_string())
    ));
    for (family, r) in &analysis.seed_family_spearman {
        out.push_str(&format!("- {} family: {r:.3}\n", family.label()));
    }
    out.push_str("\n## Verdict\n\n");
    out.push_str("The four questions are answered by the statistics above; the study interpretation step consumes them. Nothing here is fitted: every number is a direct statistic over the observed positions.\n");
    if let Some(parent) = verdict_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(verdict_path, out)
        .with_context(|| format!("writing verdict {}", verdict_path.display()))?;
    println!("verdict document written to {}", verdict_path.display());
    Ok(())
}

/// One row of the mechanics/confidence matrix: a mechanic, the data fields
/// its rule reads (for the coverage audit), the unit tests that lock its
/// behavior, the capture state that arbitrates it in-game, and the
/// archetype tags covering it.
struct MechanicRow {
    mechanic: &'static str,
    description: &'static str,
    fields: &'static [&'static str],
    tests: &'static [&'static str],
    /// The 11-state protocol state that arbitrates this mechanic in-game
    /// (None = no capture state arbitrates it directly).
    capture_state: Option<&'static str>,
    /// archetype fixture tags covering the mechanic.
    tags: &'static [&'static str],
}

const MECHANICS: &[MechanicRow] = &[
    MechanicRow {
        mechanic: "raw skill damage per level",
        description: "flat damage fields of the skill record at its effective level",
        fields: &["offensivePhysicalMin", "offensiveLightningMax"],
        tests: &["main_skill_damage_uses_gear_bonus_on_modifier_level"],
        capture_state: Some("naked"),
        tags: &["cooldown-caster", "cast-time-rate"],
    },
    MechanicRow {
        mechanic: "skill-tree modifier flat",
        description: "flat damage added by allocated tree modifiers",
        fields: &["offensiveFireMin"],
        tests: &["skill_pool_terms_add_the_tree_percent_modifiers"],
        capture_state: Some("naked"),
        tags: &["cooldown-caster"],
    },
    MechanicRow {
        mechanic: "flat modifier pool (item skill modifiers)",
        description: "item-granted flat damage local to the skill",
        fields: &["offensiveFireMin"],
        tests: &["item_skill_modifiers_are_local_and_cover_all_gear_sources"],
        capture_state: Some("+flatmod"),
        tags: &["cooldown-caster"],
    },
    MechanicRow {
        mechanic: "global flat damage",
        description: "flat damage from gear, affixes, components, augments, devotions",
        fields: &["offensiveLightningMin"],
        tests: &["roll_modes_scale_affix_stats_into_the_jitter_range"],
        capture_state: Some("equipped"),
        tags: &["cooldown-caster"],
    },
    MechanicRow {
        mechanic: "weapon damage pool",
        description: "weaponDamagePct x the weapon's flat, two-hand factor, weapon APS",
        fields: &[
            "weaponDamagePct",
            "2hWeaponDamageFactor",
            "characterBaseAttackSpeed",
        ],
        tests: &["displayed_speed_factor_handles_unarmed_single_and_dual_ranged"],
        capture_state: Some("equipped"),
        tags: &["weapon-pool-distribution", "default-attack-replacer"],
    },
    MechanicRow {
        mechanic: "source-aware life leech",
        description: "target-mitigated direct damage only; skill-local ADCTH applies to its skill, global ADCTH is WD-gated and capped at 100% WD, while DoT and pets return zero",
        fields: &[
            "offensiveLifeLeechMin",
            "offensiveLifeLeechMax",
            "offensiveLifeLeechChance",
        ],
        tests: &[
            "source_aware_leech_separates_dot_local_and_global_weapon_rules",
            "weapon_pool_rows_keep_their_own_local_leech_source",
            "item_granted_skills_are_named_unknown_zero_leech_sources",
            "single_skill_rotation_and_static_evaluation_share_the_leech_contract",
        ],
        capture_state: None,
        tags: &[
            "weapon-pool-distribution",
            "default-attack-replacer",
            "dot",
            "pet",
        ],
    },
    MechanicRow {
        mechanic: "% damage pool per type",
        description: "offensive{Type}Modifier folded from every source",
        fields: &["offensiveLightningModifier"],
        tests: &[
            "item_modifier_percent_stats_are_not_double_counted_in_the_terms",
            "skill_pool_terms_add_the_tree_percent_modifiers",
        ],
        capture_state: Some("+lightning"),
        tags: &["cooldown-caster"],
    },
    MechanicRow {
        mechanic: "elemental % pool",
        description: "offensiveElementalModifier splits into fire/cold/lightning",
        fields: &["offensiveElementalModifier"],
        tests: &["flat_elemental_splits_into_three_types"],
        capture_state: Some("+lightning"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "total-damage multiplier",
        description: "offensiveDamageMultModifier + offensiveTotalDamageModifier",
        fields: &[
            "offensiveDamageMultModifier",
            "offensiveTotalDamageModifier",
        ],
        tests: &["converted_damage_gets_only_the_new_types_percentage_bonuses"],
        capture_state: Some("+alldmg"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "skill (local) conversions",
        description: "transmuter/skill-record conversion percentages",
        fields: &["conversionPercentage"],
        tests: &["converted_damage_gets_only_the_new_types_percentage_bonuses"],
        capture_state: Some("+conv-local"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "gear conversions",
        description: "global + item-local conversion percentages from gear",
        fields: &["conversionPercentage"],
        tests: &[
            "gear_conversions_include_components_and_augments",
            "gear_conversions_include_set_conversion_once",
        ],
        capture_state: Some("+conv-global"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "armor piercing",
        description: "pierceRatio converts the weapon-damage pool's physical",
        fields: &["offensivePierceRatioMin"],
        tests: &["converted_damage_gets_only_the_new_types_percentage_bonuses"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "conversion order",
        description: "skill conversions, then gear conversions, then armor piercing",
        fields: &[],
        tests: &["converted_damage_gets_only_the_new_types_percentage_bonuses"],
        capture_state: Some("+conv-global"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "% bonuses apply post-conversion to the new type only",
        description: "a % bonus does not follow damage into its converted type",
        fields: &["offensiveFireModifier"],
        tests: &["converted_damage_gets_only_the_new_types_percentage_bonuses"],
        capture_state: Some("+conv-global"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "RR: -X% resistance (stacking)",
        description: "the additive resistance-reduction family",
        fields: &["offensivePhysicalReductionPercentMin"],
        tests: &["resistance_reduction_can_drive_resistance_negative"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "RR: % reduced (strongest)",
        description: "strongest-only multiplicative reduction",
        fields: &["offensivePhysicalResistanceReductionPercentMin"],
        tests: &["resists_only_entry_points_delegate_to_zero_defense_target"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "RR: flat reduced (strongest)",
        description: "strongest-only absolute reduction",
        fields: &["offensivePhysicalResistanceReductionAbsoluteMin"],
        tests: &["resists_only_entry_points_delegate_to_zero_defense_target"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "debuff RR from non-sheet skills",
        description: "negative defensive{Type} on allocated actives applies as -X%",
        fields: &["defensiveFire"],
        tests: &["resists_only_entry_points_delegate_to_zero_defense_target"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "pet debuff RR",
        description: "pet-debuff stats overlaid as -X% resistance",
        fields: &["defensiveFire"],
        tests: &["pet_bonus_stats_never_leak_into_player_and_vice_versa"],
        capture_state: Some("equipped"),
        tags: &["pet-stats"],
    },
    MechanicRow {
        mechanic: "DoT stacking per source",
        description: "DoTs from different sources stack independently",
        fields: &["offensiveSlowFireMin"],
        tests: &["dot_sources_stack_independently_with_their_own_durations"],
        capture_state: Some("equipped"),
        tags: &["dot-stacking", "per-source-independence", "duration"],
    },
    MechanicRow {
        mechanic: "crit chance and multiplier",
        description: "OA-vs-DA crit chance, offensiveCritDamageModifier",
        fields: &["offensiveCritDamageModifier"],
        tests: &[
            "crit_chance_uses_oa_against_target_da",
            "crit_mult_scales_with_crit_damage",
        ],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "cooldown and CDR stages",
        description: "targeted and global cooldown reduction as separate stages",
        fields: &["skillCooldownReduction"],
        tests: &["cooldown_and_energy_cost_keep_global_and_targeted_modifiers_separate"],
        capture_state: Some("equipped"),
        tags: &["cooldown-caster"],
    },
    MechanicRow {
        mechanic: "chance-for-100%-CDR reset chains",
        description: "skillCooldownReductionChance with >= 100% reduction",
        fields: &["skillCooldownReductionChance"],
        tests: &[
            "reset_passive_evaluates_to_isolated_sustained_rate",
            "reset_rate_formula_matches_hand_computed_fixture_numbers",
        ],
        capture_state: None,
        tags: &[],
    },
    MechanicRow {
        mechanic: "cast speed / channeled tick rate",
        description: "cast-time-limited rate, channel tick interval",
        fields: &["characterSpellCastSpeedMaxModifier"],
        tests: &[
            "cast_time_limited_spam_rate_uses_the_animation",
            "channeled_skills_tick_and_drain_per_second",
        ],
        capture_state: Some("equipped"),
        tags: &["cast-time-rate", "channeling", "per-tick-damage"],
    },
    MechanicRow {
        mechanic: "energy cost and reserves",
        description: "mana cost, targeted/global reduction, toggle reserves",
        fields: &[
            "characterManaCostModifier",
            "characterManaLimitReserveModifier",
        ],
        tests: &[
            "charge_skill_cost_is_normalized_by_base_cooldown",
            "toggle_reserve_sums_allocated_skill_reserves_at_effective_level",
            "burst_verdict_uses_available_energy_and_net_burn",
        ],
        capture_state: Some("toggle"),
        tags: &["energy-per-use", "energy-per-second"],
    },
    MechanicRow {
        mechanic: "toggle stats",
        description: "toggled buff stats fold only while the toggle is on",
        fields: &["offensiveFireModifier"],
        tests: &["toggle_reserve_sums_allocated_skill_reserves_at_effective_level"],
        capture_state: Some("toggle"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "form/shapeshift stats",
        description: "form record stats replace/fold on the sheet",
        fields: &["characterLife"],
        tests: &["form_stats_fold_into_the_sheet_exactly"],
        capture_state: Some("form"),
        tags: &["shapeshift", "form-state", "granted-attack", "uptime"],
    },
    MechanicRow {
        mechanic: "+skill from gear",
        description: "augmentSkill fields raise the effective level",
        fields: &["augmentSkillLevel1"],
        tests: &[
            "gear_skill_bonus_includes_affixes_augments_and_components",
            "main_skill_damage_uses_gear_bonus_on_modifier_level",
        ],
        capture_state: Some("+skill"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "set bonuses",
        description: "piece-count tiers apply once per set",
        fields: &["itemSetName"],
        tests: &[
            "fold_sets_applies_once_per_set_by_piece_count",
            "evaluate_folds_set_bonus_in_full_evaluation",
        ],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "exclusive skills",
        description: "only the highest-level exclusive contributes",
        fields: &[],
        tests: &["only_the_highest_level_exclusive_contributes_stats"],
        capture_state: Some("toggle"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "life/energy sheet",
        description: "characterLife/characterMana folding; save block-2 health/energy are BASE, not final sheet (naked captures arbitrate)",
        fields: &["characterLife", "characterMana"],
        tests: &[
            "final_attributes_drive_life_energy_oa_and_da",
            "character_resources_do_not_receive_bogus_level_flat_values",
        ],
        capture_state: Some("naked"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "resist cap and overcap",
        description: "display caps with raw overcap preserved",
        fields: &["defensiveAllMaxResist"],
        tests: &["sheet_resistance_view_preserves_raw_overcap_and_caps_only_display"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "OA/DA",
        description: "characterOffensiveAbilityModifier and the defensive counterpart",
        fields: &["characterOffensiveAbilityModifier"],
        tests: &["final_attributes_drive_life_energy_oa_and_da"],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "armor and absorption",
        description: "region-weighted armor, absorption percent",
        fields: &["defensiveProtectionModifier", "defensiveAbsorptionModifier"],
        tests: &[
            "armor_absorption_applies_to_the_covered_part_of_the_hit",
            "local_bonus_armor_is_region_weighted_and_belt_armor_is_global",
        ],
        capture_state: Some("equipped"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "shield block recovery",
        description: "landed-hit renewal rate using shield seconds and additive recovery reduction",
        fields: &[
            "defensiveBlock",
            "defensiveBlockChance",
            "blockRecoveryTime",
            "characterDefensiveBlockRecoveryReduction",
        ],
        tests: &[
            "shield_block_recovery_parses_seconds_and_preserves_reduction_as_a_stat",
            "gear_folding_carries_shield_recovery_and_additive_reductions_to_the_sheet",
            "block_recovery_uses_the_landed_hit_renewal_rate",
            "block_needs_amount_and_chance_and_zero_recovery_preserves_the_old_mean",
        ],
        capture_state: None,
        tags: &[],
    },
    MechanicRow {
        mechanic: "weapon APS",
        description: "attack-speed tags + record offsets on the 1.5 baseline",
        fields: &["characterBaseAttackSpeed"],
        tests: &["displayed_speed_factor_handles_unarmed_single_and_dual_ranged"],
        capture_state: Some("equipped"),
        tags: &["attack-speed-rate"],
    },
    MechanicRow {
        mechanic: "attribute progression",
        description: "level-derived attribute/stat progression (the model's level table, VALIDATED against live data)",
        fields: &[],
        tests: &["level_100_progression_matches_live_game_data"],
        capture_state: Some("+spirit"),
        tags: &[],
    },
    MechanicRow {
        mechanic: "retaliation",
        description: "on-hit retaliation attacks and RATA",
        fields: &["retaliationGlobalChance"],
        tests: &[],
        capture_state: Some("equipped"),
        tags: &["retaliation", "rata", "on-hit-retaliation"],
    },
    MechanicRow {
        mechanic: "rotation multi-skill rate",
        description: "priority rotation scheduling over multiple skills",
        fields: &[],
        tests: &["two_skill_rotation_matches_hand_computed_schedule"],
        capture_state: None,
        tags: &["multi-skill-rate"],
    },
];

/// regenerate the mechanics/confidence matrix document — one row per
/// mechanic, one column per source of truth (data rule, unit test,
/// in-game capture). Data-rule cells come from the coverage audit,
/// unit-test cells from the repo's own test names, archetype cells from the
/// fixture tags, and capture cells are "pending capture" until the
/// required captures exist.
fn mechanics_matrix(game_dir: &Path, output: &Path) -> Result<()> {
    let LoadedModel { store, .. } = load_model(game_dir)?;
    let audit = gd_model::audit::audit_fields(&store);

    // archetype fixture tags: fixture name -> mechanics tags.
    let mut fixture_tags: Vec<(String, Vec<String>)> = Vec::new();
    if let Ok(dir) = archetypes::fixtures_dir()
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            if let Some(tags) = value["mechanics"].as_array() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                fixture_tags.push((
                    name,
                    tags.iter()
                        .filter_map(|t| t.as_str().map(str::to_string))
                        .collect(),
                ));
            }
        }
    }

    // The 11-state protocol list, for the capture-state column legend.
    let states = [
        "naked",
        "equipped",
        "+lightning",
        "+alldmg",
        "+spirit",
        "+skill",
        "+flatmod",
        "+conv-global",
        "+conv-local",
        "toggle",
        "form",
    ];

    let mut lines: Vec<String> = Vec::new();
    lines.push("# Mechanics / confidence matrix\n".to_string());
    lines.push(
        "Generated by `gdmm mechanics-matrix` from the data coverage audit, the archetype\nfixture tags, and the capture protocol. A cell is a claim only when a\ncolumn source establishes it; capture cells read \"pending capture\" until the owner\nrecords game values in a capture manifest.\n".to_string(),
    );
    lines.push("## Capture states\n".to_string());
    lines.push(format!("`{}`\n", states.join("`, `")));
    lines.push("## Matrix\n".to_string());
    lines.push(
        "| mechanic | data rule | unit test | archetype fixture | in-game capture |".to_string(),
    );
    lines.push("|---|---|---|---|---|".to_string());

    for row in MECHANICS {
        // Data rule cell: the field support from the coverage audit.
        let data_cell = if row.fields.is_empty() {
            "— (rule only)".to_string()
        } else {
            let mut parts: Vec<String> = Vec::new();
            for field in row.fields {
                match audit.fields.get(*field) {
                    Some((gd_data::coverage::FieldSupport::Supported, n, _)) => {
                        parts.push(format!("`{field}` ✓ ({n} records)"));
                    }
                    Some((gd_data::coverage::FieldSupport::Ignored, n, _)) => {
                        parts.push(format!("`{field}` ignored ({n})"));
                    }
                    Some((gd_data::coverage::FieldSupport::Unsupported, n, _)) => {
                        parts.push(format!("`{field}` ✗ unsupported ({n})"));
                    }
                    Some((gd_data::coverage::FieldSupport::Unclassified, n, _)) => {
                        parts.push(format!("`{field}` ✗ unclassified ({n})"));
                    }
                    None => parts.push(format!("`{field}` — not in data")),
                }
            }
            parts.join("<br>")
        };
        // Unit test cell.
        let test_cell = if row.tests.is_empty() {
            "—".to_string()
        } else {
            row.tests
                .iter()
                .map(|t| format!("`{t}`"))
                .collect::<Vec<_>>()
                .join("<br>")
        };
        // Archetype fixture cell.
        let fixtures: Vec<&str> = fixture_tags
            .iter()
            .filter(|(_, tags)| row.tags.iter().any(|t| tags.iter().any(|f| f == t)))
            .map(|(name, _)| name.as_str())
            .collect();
        let fixture_cell = if fixtures.is_empty() {
            "—".to_string()
        } else {
            fixtures
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        // Capture cell.
        let capture_cell = match row.capture_state {
            Some(state) => format!("`{state}` — pending capture"),
            None => "— (no capture state arbitrates this directly)".to_string(),
        };
        lines.push(format!(
            "| {} — {} | {} | {} | {} | {} |",
            row.mechanic, row.description, data_cell, test_cell, fixture_cell, capture_cell
        ));
    }

    lines.push("\n## Legend\n".to_string());
    lines.push(
        "- **data rule**: the fields the mechanic reads and their coverage status (`✓` = supported, `ignored` = deliberately not consumed, `✗` = unsupported, `— not in data` = the field never appears).\n- **unit test**: the repository test that locks the mechanic's behavior.\n- **archetype fixture**: the fixture whose `mechanics` tags cover the mechanic.\n- **in-game capture**: the protocol state that arbitrates the mechanic; every cell is `pending capture` until a manifest supplies game values.\n".to_string(),
    );
    lines.push(format!(
        "Mechanics: {} rows; capture cells pending: {} of {}.",
        MECHANICS.len(),
        MECHANICS
            .iter()
            .filter(|r| r.capture_state.is_some())
            .count(),
        MECHANICS.len()
    ));

    let doc = lines.join("\n");
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(output, &doc).with_context(|| format!("writing {}", output.display()))?;
    println!("mechanics matrix written to {}", output.display());
    Ok(())
}

/// version/block dump: for every save (given paths, or the bottle's
/// saves), walk the archive-level block stream and print the header and
/// archive versions plus, per block, its kind, version, declared size,
/// content offsets, and the decryption-state checksum verdict. The walk
/// needs no per-version schema: it reads each block's kind + size + version
/// and skips the content via the raw trailing markers, so unknown block
/// layouts cannot derail it.
fn dump_saves(game_dir: &std::path::Path, saves: &[PathBuf]) -> Result<()> {
    let saves = if saves.is_empty() {
        let found = discovered_saves(game_dir);
        if found.is_empty() {
            println!(
                "dump-save: no save paths given and no player.gdc found under the bottle; pass save paths"
            );
        }
        found
    } else {
        saves.to_vec()
    };
    for save in &saves {
        let data =
            std::fs::read(save).with_context(|| format!("reading save {}", save.display()))?;
        let label = save.display().to_string();
        let character_dir = save
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dump = gd_model::save::dump_save(&data);
        println!("== {label} ({} bytes)", data.len());
        println!(
            "  header v{} expansion {} archive v{} uuid {}",
            dump.header_version,
            dump.expansion,
            dump.archive_version,
            dump.uuid
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        println!(
            "  {:<5} {:<8} {:<7} {:<8} {:<8} {:<8} {:<8} {:<8}",
            "kind", "version", "size", "start", "cstart", "cend", "state", "checksum"
        );
        for b in &dump.blocks {
            let version = b
                .version
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let checksum = if b.has_nested {
                "nested".to_string()
            } else if b.checksum_ok {
                "ok".to_string()
            } else {
                "FAIL".to_string()
            };
            println!(
                "  {:<5} {:<8} {:<7} {:<8} {:<8} {:<8} {:<8} {:<8}",
                b.kind,
                version,
                b.declared_size,
                b.start,
                b.content_start,
                b.content_end,
                format!("{:08x}", b.state_after),
                checksum
            );
        }
        if let Some(err) = &dump.error {
            println!("  walk stopped at byte {}: {err}", dump.consumed);
        }
        if dump.consumed != data.len() {
            println!("  consumed {} of {} bytes", dump.consumed, data.len());
        }
        // The parse verdict for the report table (never fails the command).
        match gd_model::save::parse_save(&data) {
            Ok(c) => {
                println!(
                    "  parse: {} ({}), lvl {}, class {}, expansion {}, blocks {}",
                    c.name,
                    character_dir,
                    c.level,
                    c.class_info,
                    dump.expansion,
                    dump.blocks.len()
                );
            }
            Err(e) => println!("  parse: FAILED ({e})"),
        }
    }
    Ok(())
}

/// corpus preservation: copy the ORIGINAL save files into
/// `<out>/v11-corpus/<character>/player.gdc` and write one decoded summary
/// JSON per save (per-slot items, affixes, seeds, reroll counters, block
/// versions) plus a README. The summaries are produced from the parsed
/// character and the block dump — an independent decoder path from any
/// writer — so a plausible-but-wrong parser cannot silently pass against
/// its own serializer later.
fn v11_corpus(game_dir: &std::path::Path, saves: &[PathBuf], out: &std::path::Path) -> Result<()> {
    let saves = if saves.is_empty() {
        let found = discovered_saves(game_dir);
        if found.is_empty() {
            println!(
                "v11-corpus: no save paths given and no player.gdc found under the bottle; pass save paths"
            );
        }
        found
    } else {
        saves.to_vec()
    };
    let root = out.join("v11-corpus");
    std::fs::create_dir_all(&root)
        .with_context(|| format!("creating corpus dir {}", root.display()))?;
    let mut collected: Vec<(String, serde_json::Value, String)> = Vec::new();
    for save in &saves {
        let data =
            std::fs::read(save).with_context(|| format!("reading save {}", save.display()))?;
        let dump = gd_model::save::dump_save(&data);
        let parsed = gd_model::save::parse_save(&data);
        let (mut summary, parse_status) = match &parsed {
            Ok(c) => (save_summary(c, &dump), "ok".to_string()),
            Err(e) => (
                serde_json::json!({ "parse_error": e.to_string() }),
                format!("FAILED: {e}"),
            ),
        };
        summary["source_path"] = serde_json::Value::from(save.display().to_string());
        // The corpus directory is the character name (falls back to the
        // save's directory name when the save does not parse); path
        // separators are flattened to keep the name filesystem-safe.
        let character_dir = summary
            .get("character")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.replace('/', "_"))
            .unwrap_or_else(|| {
                save.parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "unknown".to_string())
            });
        // Two characters can share a name (the bottle has `_asd` and
        // `__asd`); never overwrite a different source save — disambiguate
        // with the save's directory name.
        let dir_name = if root.join(&character_dir).join("player.gdc").exists() {
            let parent = save
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "duplicate".to_string());
            format!("{character_dir} ({parent})")
        } else {
            character_dir.clone()
        };
        let dir = root.join(&dir_name);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::copy(save, dir.join("player.gdc")).with_context(|| {
            format!(
                "copying {} -> {}",
                save.display(),
                dir.join("player.gdc").display()
            )
        })?;
        let json = serde_json::to_string_pretty(&summary)?;
        std::fs::write(dir.join("summary.json"), &json)
            .with_context(|| format!("writing {}", dir.join("summary.json").display()))?;
        println!(
            "  {} ({}) -> {}: {}",
            character_dir,
            save.display(),
            dir.display(),
            parse_status
        );
        collected.push((dir_name, summary, parse_status));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("unix-{}", d.as_secs()))
        .unwrap_or_else(|_| "unknown".to_string());
    let readme = format!(
        "# v11-corpus — current-format (v11-layout) Grim Dawn saves\n\
         \n\
         Generated {stamp} by `gdmm v11-corpus` (save-format preservation).\n\
         Every `player.gdc` here is a byte-exact COPY of the original save from the\n\
         CrossOver bottle (Steam build 24512838, Grim Dawn v1.3.x with Fangs of\n\
         Asterkarn). The decoded `summary.json` per character is written from the\n\
         parsed character and the block dump (gd_model::save::parse_save +\n\
         dump_save) — an independent decoder path from any writer/serializer — so a\n\
         plausible-but-wrong parser cannot silently pass against its own serializer.\n\
         The item layout cross-validates against the GDCX reference implementation\n\
         (codeberg.org/alex-ilchukov/gdcx v2.0.0, MIT): inventory block kind 3\n\
         version 11, stash kind 4 version 11, skills kind 8 versions 5/6/8, play\n\
         summary kind 16 versions 11/12, archive version 8, header version 2.\n\
         \n\
         Format key: the save stores record paths and roll *seeds*\n\
         (`item_seed`/`component_seed`/`augment_seed`), never resolved rolled stat\n\
         values. v11 items additionally carry an ascended affix record, an unknown\n\
         string, and the seed/affix reroll counters (the game's re-roll feature).\n\
         \n\
         Corpus contents:\n",
    );
    let mut body = String::new();
    for (dir, summary, status) in &collected {
        let name = summary
            .get("character")
            .and_then(|v| v.as_str())
            .unwrap_or(dir);
        let level = summary.get("level").and_then(|v| v.as_i64()).unwrap_or(0);
        let blocks = summary
            .get("blocks")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        body.push_str(&format!(
            "- `{dir}/player.gdc` + `{dir}/summary.json` — {name}, lvl {level}, {blocks} blocks, parse {status}\n"
        ));
    }
    let footer = "\n\
         Regenerate: `cargo run --release -- v11-corpus <outdir>` (defaults to the\n\
         bottle's saves).\n";
    std::fs::write(root.join("README.md"), format!("{readme}{body}{footer}"))?;
    Ok(())
}

/// One decoded summary per save for the corpus: character identity, block
/// versions, and every equipped item with its affixes, seeds, and reroll
/// counters, plus the weapon sets. Mirrors the parsed `SaveCharacter`
/// structure without any writer involved.
fn save_summary(
    character: &gd_model::save::SaveCharacter,
    dump: &gd_model::save::SaveDump,
) -> serde_json::Value {
    let item = |entry: &gd_model::save::SaveEquipmentSlot| {
        let it = &entry.item;
        serde_json::json!({
            "used": entry.used,
            "base": it.base_name,
            "prefix": it.prefix_name,
            "suffix": it.suffix_name,
            "modifier": it.modifier_name,
            "transmute": it.transmute_name,
            "ascended": it.ascended_name,
            "component": it.component_name,
            "relic_bonus": it.relic_bonus,
            "augment": it.augment_name,
            "item_seed": it.seed,
            "component_seed": it.component_seed,
            "augment_seed": it.augment_seed,
            "unknown1": it.unknown1,
            "unknown2": it.unknown2,
            "completion": it.completion,
            "stack_size": it.stack_size,
            "seed_rerolls": it.seed_rerolls,
            "affix_rerolls": it.affix_rerolls,
        })
    };
    let equipment: Vec<serde_json::Value> = character
        .equipment
        .iter()
        .zip(gd_model::save::SAVE_SLOT_ORDER.iter())
        .map(|(entry, slot)| {
            let mut v = item(entry);
            v["slot"] = serde_json::Value::from(*slot);
            v
        })
        .collect();
    let weapons = |slots: &[gd_model::save::SaveEquipmentSlot]| -> Vec<serde_json::Value> {
        slots.iter().map(item).collect()
    };
    let blocks: Vec<serde_json::Value> = dump
        .blocks
        .iter()
        .map(|b| {
            serde_json::json!({
                "kind": b.kind,
                "version": b.version,
                "size": b.declared_size,
                "start": b.start,
                "content_start": b.content_start,
                "content_end": b.content_end,
                "checksum": if b.has_nested { "nested" } else if b.checksum_ok { "ok" } else { "FAIL" },
            })
        })
        .collect();
    let skills: Vec<serde_json::Value> = character
        .skills
        .iter()
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "level": s.level,
                "enabled": s.enabled,
                "locked": s.locked,
                "active": s.active,
            })
        })
        .collect();
    serde_json::json!({
        "character": character.name,
        "sex": character.sex,
        "class_info": character.class_info,
        "level": character.level,
        "hardcore": character.hardcore,
        "file_version": character.file_version,
        "header_version": dump.header_version,
        "expansion": dump.expansion,
        "archive_version": dump.archive_version,
        "bio_level": character.bio_level,
        "experience": character.experience,
        "attribute_points_unspent": character.attribute_points_unspent,
        "skill_points_unspent": character.skill_points_unspent,
        "devotion_points_unspent": character.devotion_points_unspent,
        "devotion_points_unlocked": character.devotion_points_unlocked,
        "physique": character.physique,
        "cunning": character.cunning,
        "spirit": character.spirit,
        "health": character.health,
        "energy": character.energy,
        "money": character.money,
        "blocks": blocks,
        "equipment": equipment,
        "weapons_primary": weapons(&character.weapons1),
        "weapons_alternate": weapons(&character.weapons2),
        "skills": skills,
    })
}

/// Build the spec JSON for a parsed character. Class ids come from the
/// `tagSkillClassNameNNMM` string, mastery points from the `_classtraining`
/// skill levels, attributes from the final physique/cunning/spirit values
/// (base 50 each, 8 stat per point), skill points and devotion stars from
/// the skill list, and gear from the 12 equipment slots plus the primary
/// weapon pair, with every roll seed attached.
fn character_spec(
    character: &gd_model::save::SaveCharacter,
    items: &gd_model::items::ItemDb,
    save_path: &std::path::Path,
    fingerprint: &str,
    game_version: &str,
) -> Result<serde_json::Value> {
    // Class ids: the classInfo string encodes the two masteries as decimal
    // digits, e.g. "tagSkillClassName0205" = classes 02 and 05.
    let class_info = character.class_info.trim_start_matches("tagSkillClassName");
    if class_info.len() != 4 {
        bail!(
            "cannot decode classInfo {:?} (expected tagSkillClassNameNNMM)",
            character.class_info
        );
    }
    let class_a = class_info[0..2]
        .parse::<u8>()
        .with_context(|| format!("bad class id in {:?}", character.class_info))?;
    let class_b = class_info[2..4]
        .parse::<u8>()
        .with_context(|| format!("bad class id in {:?}", character.class_info))?;
    if class_a == 0 || class_b == 0 || class_a == class_b {
        bail!(
            "classInfo {:?} does not name two distinct masteries",
            character.class_info
        );
    }

    let mut mastery = [0u16; 2];
    let mut skills = serde_json::Map::new();
    let mut devotion_stars: Vec<serde_json::Value> = Vec::new();
    for skill in &character.skills {
        if skill.level == 0 {
            continue;
        }
        // Locked skills (skills block v8, e.g. potion modifiers) are not
        // shown to the player and have no place in the build spec.
        if skill.locked {
            continue;
        }
        // Mastery points live on the class training records
        // (`records/skills/playerclassNN/_classtraining_classNN.dbr`); the
        // positional slot is the position of that class in the build.
        if let Some(rest) = skill.name.strip_prefix("records/skills/playerclass")
            && let Some(digits) = rest.split('/').next()
            && let Ok(class_id) = digits.parse::<u8>()
            && skill.name.contains("_classtraining_")
        {
            if class_id == class_a {
                mastery[0] = skill
                    .level
                    .min(u32::from(gd_model::validation::MASTERY_CAP))
                    as u16;
            } else if class_id == class_b {
                mastery[1] = skill
                    .level
                    .min(u32::from(gd_model::validation::MASTERY_CAP))
                    as u16;
            }
            continue;
        }
        if skill.name.contains("/devotion/") {
            devotion_stars.push(serde_json::Value::from(skill.name.clone()));
        } else if !skill.name.is_empty()
            && !skill.name.starts_with("records/skills/default/")
            // Item-granted skills (v8 potion modifiers and the like) are
            // never player-allocated; the evaluator sources item skills
            // from the gear.
            && !skill.name.starts_with("records/skills/itemskills")
        {
            skills.insert(skill.name.clone(), serde_json::Value::from(skill.level));
        }
    }

    // Attributes: the save stores final values; allocated points are
    // (value - 50) / 8.
    let attr = |v: f32| -> u16 { ((v - 50.0) / 8.0).round().max(0.0) as u16 };
    let attributes = [
        attr(character.physique),
        attr(character.cunning),
        attr(character.spirit),
    ];

    let mut gear = serde_json::Map::new();
    for (slot, entry) in gd_model::save::SAVE_SLOT_ORDER
        .iter()
        .zip(character.equipment.iter())
    {
        if !entry.used || entry.item.base_name.is_empty() {
            continue;
        }
        let choice = gear_choice(entry, items, slot)?;
        gear.insert((*slot).to_string(), choice);
    }
    for (index, entry) in character.weapons1.iter().enumerate() {
        if !entry.used || entry.item.base_name.is_empty() {
            continue;
        }
        let slot = if index == 0 { "Main Hand" } else { "Off Hand" };
        let choice = gear_choice(entry, items, slot)?;
        gear.insert(slot.to_string(), choice);
    }

    // The save does not record which skill is the main attack, so the
    // imported spec leaves `main_skill` unset unless `--main-skill`
    // resolves one; the user pins it (or the sheet comparison runs without
    // a DPS number).
    Ok(serde_json::json!({
        "source": {
            "import_save": save_path.display().to_string(),
            "character": character.name,
            "level": character.level,
            "hardcore": character.hardcore,
            "data_fingerprint": fingerprint,
            "game_version": game_version,
        },
        "classes": [class_a, class_b],
        "mastery": mastery,
        "attributes": attributes,
        "skills": skills,
        "devotion_stars": devotion_stars,
        "devotion_points_spent": character.devotion_points_unlocked.min(55),
        "gear": gear,
        "rolls": gear_rolls(character),
    }))
}

fn gear_choice(
    entry: &gd_model::save::SaveEquipmentSlot,
    items: &gd_model::items::ItemDb,
    _slot: &str,
) -> Result<serde_json::Value> {
    let item = &entry.item;
    let mut choice = serde_json::Map::new();
    macro_rules! put {
        ($key:expr, $path:expr, $dbs:expr) => {{
            let path: &str = $path;
            if !path.is_empty() {
                if $dbs.iter().any(|db| db.iter().any(|it| it.path == path)) {
                    choice.insert($key.to_string(), serde_json::Value::from(path));
                } else {
                    choice.insert(
                        $key.to_string(),
                        serde_json::Value::from(format!("UNRESOLVED:{path}")),
                    );
                }
            }
        }};
    }
    put!("item", item.base_name.as_str(), &[&items.items]);
    put!("prefix", item.prefix_name.as_str(), &[&items.prefixes]);
    put!("suffix", item.suffix_name.as_str(), &[&items.suffixes]);
    if !item.ascended_name.is_empty() {
        let value = if gd_model::items::affix_ascended_tier(items, &item.ascended_name).is_some() {
            item.ascended_name.clone()
        } else {
            format!("UNRESOLVED:{}", item.ascended_name)
        };
        choice.insert("ascended".to_string(), serde_json::Value::from(value));
    }
    put!(
        "component",
        item.component_name.as_str(),
        &[&items.components]
    );
    put!("augment", item.augment_name.as_str(), &[&items.augments]);
    if !item.relic_bonus.is_empty() {
        put!(
            "relic_bonus",
            item.relic_bonus.as_str(),
            &[&items.relic_bonuses]
        );
    }
    if !item.unknown2.is_empty() {
        choice.insert(
            "unknown2".to_string(),
            serde_json::Value::from(item.unknown2.clone()),
        );
    }
    Ok(serde_json::Value::Object(choice))
}

/// Per-slot roll seeds: the save stores the item, component, and augment
/// seeds of every equipped piece. These identify the exact roll instances for
/// the seed reconstruction; until then the spec evaluates at nominal.
fn gear_rolls(character: &gd_model::save::SaveCharacter) -> serde_json::Value {
    let mut rolls = serde_json::Map::new();
    let mut add = |slot: &str, entry: &gd_model::save::SaveEquipmentSlot| {
        if !entry.used || entry.item.base_name.is_empty() {
            return;
        }
        rolls.insert(
            slot.to_string(),
            serde_json::json!({
                "item_seed": entry.item.seed,
                "component_seed": entry.item.component_seed,
                "augment_seed": entry.item.augment_seed,
                "seed_rerolls": entry.item.seed_rerolls,
                "affix_rerolls": entry.item.affix_rerolls,
            }),
        );
    };
    for (slot, entry) in gd_model::save::SAVE_SLOT_ORDER
        .iter()
        .zip(character.equipment.iter())
    {
        add(slot, entry);
    }
    for (index, entry) in character.weapons1.iter().enumerate() {
        add(if index == 0 { "Main Hand" } else { "Off Hand" }, entry);
    }
    serde_json::Value::Object(rolls)
}

/// Reproduce the user's validation character:
/// Level 100 Demolitionist (02) + Arcanist (05), both masteries maxed,
/// no skills, no devotions, no attributes, no gear.
fn validate(game_dir: &std::path::Path) -> Result<()> {
    let t = std::time::Instant::now();
    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    println!("model loaded in {:.1}s", t.elapsed().as_secs_f64());

    let build = gd_model::build_spec::Build {
        level: 100,
        classes: [2, 5],
        mastery: [50, 50],
        attributes: [0, 0, 0],
        ..Default::default()
    };
    // Mastery attributes are folded from the two mastery records.
    let cfg = gd_model::charsheet::CharConfig::from_allocations(100, [0; 3], [50, 50]);
    let mut evaluator = gd_evaluator::build::Evaluator {
        trees: &trees,
        items: &items,
        vocab: &vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    evaluator.build_index();
    let enemy = [0.0; gd_model::damage::N_TYPES];
    let result = evaluator.evaluate(&build, None, &enemy, &cfg);
    println!("expected in game: phys 325  cunn 375  spir 425  life 3962  energy 2750");
    gd_evaluator::build::print_result(&vocab, &result);
    Ok(())
}

fn check(game_dir: &std::path::Path) -> Result<()> {
    let t = std::time::Instant::now();
    let LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    } = load_model(game_dir)?;
    let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
    println!(
        "model loaded in {:.1}s (vocab {})",
        t.elapsed().as_secs_f64(),
        vocab.len()
    );

    let mut build = gd_model::build_spec::Build {
        level: 100,
        classes: [1, 3],
        mastery: [50, 0],
        attributes: [20, 10, 0],
        ..Default::default()
    };
    let soldier = trees.iter().find(|t| t.id == 1).unwrap();
    for s in &soldier.skills {
        let pts = match s.name.as_str() {
            "Cadence" => 16,
            "Fighting Spirit" | "Field Command" | "War Cry" => 10,
            _ if s.type_name.contains("Modifier") || s.type_name == "Skill_Transmuter" => 3,
            _ => 0,
        };
        if pts > 0 {
            build.skills.points.insert(s.path.clone(), pts);
        }
    }

    if let Some(sword) = items.by_slot[gd_model::items::slot_index(gd_model::items::Slot::MainHand)]
        .iter()
        .filter_map(|&id| items.items.get(id as usize))
        .find(|i| {
            i.type_name == "WeaponMelee_Sword"
                && i.level == 1
                && i.classification == gd_model::items::Classification::Rare
        })
    {
        build
            .gear
            .items
            .insert(gd_model::items::Slot::MainHand, sword.path.clone());
    }

    let cfg = gd_model::charsheet::CharConfig::from_allocations(100, build.attributes, [50, 0]);
    let mut evaluator = gd_evaluator::build::Evaluator {
        trees: &trees,
        items: &items,
        vocab: &vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    evaluator.build_index();
    let main_skill = build
        .skills
        .points
        .keys()
        .find(|p| p.ends_with("cadence1.dbr"))
        .cloned()
        .unwrap();
    let enemy = [0.0; gd_model::damage::N_TYPES];
    let result = evaluator.evaluate(&build, Some(&main_skill), &enemy, &cfg);
    gd_evaluator::build::print_result(&vocab, &result);
    Ok(())
}

#[cfg(test)]
mod tests {

    use super::*;

    fn parse_cli<I, S>(args: I) -> Result<Cli, clap::error::Error>
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        let args = args
            .into_iter()
            .map(Into::into)
            .collect::<Vec<std::ffi::OsString>>();
        std::thread::Builder::new()
            .name("cli-parse".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || Cli::try_parse_from(args))
            .unwrap()
            .join()
            .unwrap()
    }

    fn tiny_loaded_model(npc_item: bool) -> LoadedModel {
        use gd_data::record::{Field, FieldValue, Record};
        use gd_model::devotions::DevotionDb;
        use gd_model::items::{Classification, Item, Slot};
        use gd_model::skills::ClassTree;

        let store = gd_model::store::Store {
            records: std::collections::HashMap::new(),
            tags: std::collections::HashMap::new(),
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let skill_record = Record {
            path: "records/skills/test/main.dbr".to_string(),
            type_name: "Skill_AttackSpell".to_string(),
            fields: vec![
                Field {
                    name: "skillMaxLevel".to_string(),
                    values: vec![FieldValue::Float(16.0)],
                },
                Field {
                    name: "skillUltimateLevel".to_string(),
                    values: vec![FieldValue::Float(20.0)],
                },
                Field {
                    name: "offensivePhysicalMin".to_string(),
                    values: vec![FieldValue::Float(1_000.0)],
                },
                Field {
                    name: "offensivePhysicalMax".to_string(),
                    values: vec![FieldValue::Float(2_000.0)],
                },
            ],
        };
        let skill = gd_model::skills::parse_skill(&skill_record, &store, &mut vocab);
        let trees = vec![
            ClassTree {
                id: 1,
                name: "Tiny One".to_string(),
                mastery: skill.clone(),
                skills: vec![skill.clone()],
            },
            ClassTree {
                id: 2,
                name: "Tiny Two".to_string(),
                mastery: skill.clone(),
                skills: Vec::new(),
            },
        ];
        let item_path = if npc_item {
            "records/creatures/npcs/npcgear/tiny_head.dbr"
        } else {
            "records/items/gearhead/tiny_head.dbr"
        };
        let resist_stats = gd_model::charsheet::CONSTRAINT_RESISTS
            .into_iter()
            .map(|ty| {
                (
                    vocab.intern(&format!("defensive{}", gd_model::damage::field_name(ty))),
                    300.0,
                )
            })
            .collect::<Vec<_>>();
        let item = Item {
            id: 0,
            path: item_path.to_string(),
            type_name: "ArmorProtective_Head".to_string(),
            name: "Tiny Head".to_string(),
            slot: Slot::Head,
            level: 1,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: resist_stats,
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        };
        let mut item_records = vec![item];
        if !npc_item {
            let mut chest = item_records[0].clone();
            chest.id = 1;
            chest.path = "records/items/gearchest/tiny_chest.dbr".to_string();
            chest.name = "Tiny Chest".to_string();
            chest.slot = Slot::Chest;
            item_records.push(chest);
            let mut better = item_records[0].clone();
            better.id = 2;
            better.path = "records/items/gearhead/tiny_head_better.dbr".to_string();
            better.name = "Tiny Better Head".to_string();
            better
                .stats
                .push((vocab.intern("offensivePhysicalMin"), 10_000.0));
            better
                .stats
                .push((vocab.intern("offensivePhysicalMax"), 10_000.0));
            item_records.push(better);
        }
        let mut items = gd_model::items::ItemDb::default();
        for (id, item) in item_records.into_iter().enumerate() {
            items.by_path.insert(item.path.clone(), id as u32);
            items.by_slot[gd_model::items::slot_index(item.slot)].push(id as u32);
            items.items.push(item);
        }
        if npc_item {
            items.not_player_usable.insert(item_path.to_string());
        }
        let devotions = DevotionDb {
            constellations: std::collections::HashMap::new(),
            names: std::collections::HashMap::new(),
            star_stats: std::collections::HashMap::new(),
            affinity: std::collections::HashMap::new(),
            procs: std::collections::HashMap::new(),
        };
        LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions,
        }
    }

    fn tiny_spec() -> serde_json::Value {
        serde_json::json!({
            "level": 100,
            "classes": [1, 2],
            "mastery": [0, 0],
            "attributes": [0, 0, 0],
            "skills": {},
            "devotions": [],
            "devotion_stars": [],
            "gear": {},
            "main_skill": "records/skills/test/main.dbr"
        })
    }

    #[test]
    fn import_v11_emits_dedicated_ascended_gear_field() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/import/sorcerer_v11_fixture.gdc");
        let mut character = gd_model::save::parse_save(&std::fs::read(path).unwrap()).unwrap();
        character.equipment[0].item.ascended_name = "records/affixes/ascended/test.dbr".to_string();
        let spec = character_spec(
            &character,
            &tiny_loaded_model(false).items,
            std::path::Path::new("fixture.gdc"),
            "fixture-fingerprint",
            "fixture-v11",
        )
        .unwrap();
        assert_eq!(
            spec["gear"]["Head"]["ascended"],
            "UNRESOLVED:records/affixes/ascended/test.dbr"
        );
    }

    #[test]
    fn session_workflow_seam_preserves_static_and_rotation_results() {
        let spec = tiny_spec();
        let mut standalone_model = tiny_loaded_model(false);
        let (standalone_build, main_skill, target, char_cfg) = parse_build_spec(
            &spec,
            &standalone_model.store,
            &mut standalone_model.vocab,
            &mut standalone_model.trees,
            &standalone_model.items,
            &standalone_model.devotions,
        )
        .unwrap();
        let standalone = {
            let evaluator = new_evaluator(
                &standalone_model.trees,
                &standalone_model.items,
                &standalone_model.vocab,
                &standalone_model.devotions,
            );
            evaluator.evaluate_target(&standalone_build, main_skill.as_deref(), &target, &char_cfg)
        };

        let mut session_model = tiny_loaded_model(false);
        let (build, main_skill, target, _) = parse_build_spec(
            &spec,
            &session_model.store,
            &mut session_model.vocab,
            &mut session_model.trees,
            &session_model.items,
            &session_model.devotions,
        )
        .unwrap();
        let actual = with_evaluation_session(
            session_model,
            build,
            gd_model::rolls::RollMode::Nominal,
            SessionContext {
                target,
                ..SessionContext::default()
            },
            None,
            |session| session.evaluate().map_err(anyhow::Error::msg),
        )
        .unwrap();
        assert_eq!(format!("{standalone:?}"), format!("{actual:?}"));

        let rotation = gd_rotation::RotationConfig {
            priority: main_skill.iter().cloned().collect(),
            ..Default::default()
        };
        let mut rotation_model = tiny_loaded_model(false);
        let (rotation_build, rotation_main, rotation_target, rotation_cfg) = parse_build_spec(
            &spec,
            &rotation_model.store,
            &mut rotation_model.vocab,
            &mut rotation_model.trees,
            &rotation_model.items,
            &rotation_model.devotions,
        )
        .unwrap();
        let expected_rotation = {
            let evaluator = new_evaluator(
                &rotation_model.trees,
                &rotation_model.items,
                &rotation_model.vocab,
                &rotation_model.devotions,
            );
            gd_rotation::evaluate_rotation_targets(
                &evaluator,
                &rotation_build,
                rotation_main.as_deref(),
                &[rotation_target],
                &rotation_cfg,
                &rotation,
            )
            .into_iter()
            .next()
            .unwrap()
        };
        let mut rotation_session_model = tiny_loaded_model(false);
        let (rotation_session_build, rotation_session_main, rotation_session_target, _) =
            parse_build_spec(
                &spec,
                &rotation_session_model.store,
                &mut rotation_session_model.vocab,
                &mut rotation_session_model.trees,
                &rotation_session_model.items,
                &rotation_session_model.devotions,
            )
            .unwrap();
        let actual_rotation = with_evaluation_session(
            rotation_session_model,
            rotation_session_build,
            gd_model::rolls::RollMode::Nominal,
            SessionContext {
                target: rotation_session_target,
                rotation: Some(rotation),
                ..SessionContext::default()
            },
            None,
            |session| session.evaluate().map_err(anyhow::Error::msg),
        )
        .unwrap();
        assert_eq!(rotation_session_main, rotation_main);
        assert_eq!(
            format!("{expected_rotation:?}"),
            format!("{actual_rotation:?}")
        );
    }

    #[test]
    fn build_and_rerank_assumptions_render_actual_confidence() {
        let mut model = tiny_loaded_model(false);
        let (build, main_skill, target, _) = parse_build_spec(
            &tiny_spec(),
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .unwrap();
        let rendered = with_evaluation_session(
            model,
            build,
            gd_model::rolls::RollMode::Nominal,
            SessionContext {
                target,
                ..SessionContext::default()
            },
            None,
            |session| {
                let result = session.evaluate().map_err(anyhow::Error::msg)?;
                let confidence = gd_evaluator::confidence::ConfidenceReport::new(
                    gd_evaluator::confidence::build_confidence_components(
                        session.runtime().evaluator(),
                        session.current(),
                        main_skill.as_deref(),
                        &result,
                    ),
                );
                Ok((
                    render_session_result_assumptions(
                        &session.assumptions(),
                        session.runtime().evaluator(),
                        session.current(),
                        main_skill.as_deref(),
                        &result,
                    ),
                    confidence,
                ))
            },
        )
        .unwrap();
        assert!(rendered.0.contains("confidence: absolute"));
        assert!(!rendered.0.contains("result-owned"));
        assert!(rendered.0.contains(&format!(
            "confidence: absolute {} / relative {}",
            rendered.1.absolute().label(),
            rendered.1.relative().label(),
        )));
    }

    #[test]
    fn session_workflow_seam_preserves_imported_roll_identity() {
        let spec = tiny_rolled_spec();
        let mut standalone_model = tiny_loaded_model(false);
        let (standalone_build, main_skill, target, char_cfg) = parse_build_spec(
            &spec,
            &standalone_model.store,
            &mut standalone_model.vocab,
            &mut standalone_model.trees,
            &standalone_model.items,
            &standalone_model.devotions,
        )
        .unwrap();
        let standalone = {
            let mut evaluator = new_evaluator(
                &standalone_model.trees,
                &standalone_model.items,
                &standalone_model.vocab,
                &standalone_model.devotions,
            );
            evaluator.roll_mode = gd_model::rolls::RollMode::Imported;
            attach_imported_rolls(
                &mut evaluator,
                &standalone_build,
                &standalone_model.items,
                &standalone_model.vocab,
            )
            .unwrap();
            evaluator.evaluate_target(&standalone_build, main_skill.as_deref(), &target, &char_cfg)
        };
        let mut session_model = tiny_loaded_model(false);
        let (build, main_skill, target, _) = parse_build_spec(
            &spec,
            &session_model.store,
            &mut session_model.vocab,
            &mut session_model.trees,
            &session_model.items,
            &session_model.devotions,
        )
        .unwrap();
        let actual = with_evaluation_session(
            session_model,
            build,
            gd_model::rolls::RollMode::Imported,
            SessionContext {
                target,
                ..SessionContext::default()
            },
            None,
            |session| {
                assert_eq!(
                    session.assumptions().roll_mode,
                    gd_model::rolls::RollMode::Imported
                );
                assert_eq!(session.current().main_skill, main_skill);
                session.evaluate().map_err(anyhow::Error::msg)
            },
        )
        .unwrap();
        assert_eq!(format!("{standalone:?}"), format!("{actual:?}"));
    }

    #[test]
    fn optimize_session_baseline_matches_standalone_nominal_and_imported() {
        for (spec, roll_mode) in [
            (tiny_spec(), gd_model::rolls::RollMode::Nominal),
            (tiny_rolled_spec(), gd_model::rolls::RollMode::Imported),
        ] {
            let mut standalone_model = tiny_loaded_model(false);
            let (standalone_build, main_skill, target, char_cfg) = parse_build_spec(
                &spec,
                &standalone_model.store,
                &mut standalone_model.vocab,
                &mut standalone_model.trees,
                &standalone_model.items,
                &standalone_model.devotions,
            )
            .unwrap();
            let standalone = {
                let mut evaluator = new_evaluator(
                    &standalone_model.trees,
                    &standalone_model.items,
                    &standalone_model.vocab,
                    &standalone_model.devotions,
                );
                evaluator.roll_mode = roll_mode;
                if roll_mode == gd_model::rolls::RollMode::Imported {
                    attach_imported_rolls(
                        &mut evaluator,
                        &standalone_build,
                        &standalone_model.items,
                        &standalone_model.vocab,
                    )
                    .unwrap();
                }
                evaluator.evaluate_target(
                    &standalone_build,
                    main_skill.as_deref(),
                    &target,
                    &char_cfg,
                )
            };

            let mut session_model = tiny_loaded_model(false);
            let (build, session_main, session_target, _) = parse_build_spec(
                &spec,
                &session_model.store,
                &mut session_model.vocab,
                &mut session_model.trees,
                &session_model.items,
                &session_model.devotions,
            )
            .unwrap();
            let actual = with_evaluation_session(
                session_model,
                build,
                roll_mode,
                SessionContext {
                    target: session_target,
                    ..SessionContext::default()
                },
                None,
                |session| {
                    assert_eq!(session.current().main_skill, session_main);
                    session.evaluate().map_err(anyhow::Error::msg)
                },
            )
            .unwrap();
            assert_eq!(format!("{standalone:?}"), format!("{actual:?}"));
        }
    }

    #[test]
    fn why_stat_session_runtime_matches_standalone_provenance() {
        for spec in [tiny_spec(), tiny_rolled_spec()] {
            let mut standalone_model = tiny_loaded_model(false);
            let (standalone_build, _, _target, char_cfg) = parse_build_spec(
                &spec,
                &standalone_model.store,
                &mut standalone_model.vocab,
                &mut standalone_model.trees,
                &standalone_model.items,
                &standalone_model.devotions,
            )
            .unwrap();
            let standalone = {
                let mut evaluator = new_evaluator(
                    &standalone_model.trees,
                    &standalone_model.items,
                    &standalone_model.vocab,
                    &standalone_model.devotions,
                );
                evaluator.roll_mode = gd_model::rolls::RollMode::Nominal;
                gd_evaluator::ledger::stat_provenance(
                    &evaluator,
                    &standalone_build,
                    &char_cfg,
                    "offensivePhysicalMin",
                )
            };

            let mut session_model = tiny_loaded_model(false);
            let (build, _, session_target, session_cfg) = parse_build_spec(
                &spec,
                &session_model.store,
                &mut session_model.vocab,
                &mut session_model.trees,
                &session_model.items,
                &session_model.devotions,
            )
            .unwrap();
            let fingerprint =
                gd_evaluator::hashes::hash_str(0, &session_model.store.provenance.fingerprint());
            let mut runtime = EvaluationRuntime::from_model(
                &session_model.trees,
                &session_model.items,
                &session_model.devotions,
                &session_model.vocab,
                fingerprint,
                gd_model::rolls::RollMode::Nominal,
                &build,
            )
            .unwrap();
            let mut session = EvaluationSession::new(
                &mut runtime,
                build.clone(),
                SessionContext {
                    target: session_target,
                    ..SessionContext::default()
                },
                None,
            )
            .unwrap();
            session.evaluate().unwrap();
            let actual = gd_evaluator::ledger::stat_provenance(
                session.runtime().evaluator(),
                &build,
                &session_cfg,
                "offensivePhysicalMin",
            );
            assert_eq!(standalone.stat, actual.stat);
            assert_eq!(standalone.total, actual.total);
            assert_eq!(standalone.sources, actual.sources);
        }
    }

    #[test]
    fn nominal_improve_uses_session_named_delta_and_preserves_policy_context() {
        let mut raw = tiny_spec();
        raw["policy"] = serde_json::json!({"skills": {"frozen_to_baseline": false}});
        let run = run_improve(raw, tiny_loaded_model(false), 1, 1, None, None, None).unwrap();
        let candidates = run.front.ordered_candidates();
        assert!(!candidates.is_empty());
        assert_eq!(run.deltas.len(), candidates.len());
        assert!(run.deltas.values().all(|delta| {
            delta.metrics.dps.current.is_some()
                && delta.metrics.dps.candidate.is_some()
                && delta.confidence.absolute != ""
        }));
        assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("alns"));
    }

    #[test]
    fn imported_improve_uses_candidate_aware_session_boundary() {
        let error = run_improve(
            tiny_rolled_spec(),
            tiny_loaded_model(false),
            1,
            1,
            None,
            None,
            None,
        )
        .expect_err("generic imported improve must require an exact owned source");
        assert!(
            error
                .to_string()
                .contains("operation improve is not supported")
        );
    }

    #[test]
    fn execution_matrix_render_contains_all_profiles_and_valid_json() {
        let mut model = tiny_loaded_model(false);
        let (build, main_skill, target, char_cfg) = parse_build_spec(
            &tiny_spec(),
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .unwrap();
        let evaluator = new_evaluator(&model.trees, &model.items, &model.vocab, &model.devotions);
        let base_rotation = gd_rotation::RotationConfig {
            priority: main_skill.iter().cloned().collect(),
            ..Default::default()
        };
        let rendered = render_execution_matrix(
            &evaluator,
            &build,
            main_skill.as_deref(),
            &target,
            &char_cfg,
            &base_rotation,
        );
        let names = gd_model::execution::ExecutionProfile::PRESETS;
        for name in names {
            assert!(rendered.text.contains(name), "missing text cell {name}");
        }
        assert!(rendered.text.contains("target"));
        assert!(rendered.text.contains("duration"));
        assert!(rendered.text.contains("utilization"));
        assert!(rendered.text.contains("DPS"));
        assert_eq!(rendered.json["target"], "primary");
        let cells = rendered.json["cells"].as_array().unwrap();
        assert_eq!(cells.len(), names.len());
        for (name, cell) in names.iter().zip(cells) {
            assert_eq!(cell["execution_profile"], *name);
            assert!(cell["duration_seconds"].is_number());
            assert!(cell["cooldown_utilization"].is_number());
            assert!(cell["dps"].is_number());
        }
        let encoded = serde_json::to_string(&rendered.json).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&encoded).is_ok());
    }

    fn tiny_distinct_mastery_model() -> LoadedModel {
        let mut model = tiny_loaded_model(false);
        model.trees[1].mastery.path = "records/skills/test/second_mastery.dbr".to_string();
        model
    }

    fn tiny_rolled_spec() -> serde_json::Value {
        let mut spec = tiny_spec();
        spec["gear"] = serde_json::json!({
            "Head": {"item": "records/items/gearhead/tiny_head.dbr"},
            "Chest": {"item": "records/items/gearchest/tiny_chest.dbr"}
        });
        spec["rolls"] = serde_json::json!({
            "Head": {"item_seed": 11, "valid": true},
            "Chest": {"item_seed": 17, "valid": true}
        });
        spec
    }

    #[test]
    fn explain_imported_rolls_keep_the_nominal_ablation_contract() {
        let spec = tiny_rolled_spec();
        let mut model = tiny_loaded_model(false);
        let (build, _, target, _) = parse_build_spec(
            &spec,
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .unwrap();
        let assumptions = with_evaluation_session(
            model,
            build,
            gd_model::rolls::RollMode::Nominal,
            SessionContext {
                target,
                ..SessionContext::default()
            },
            None,
            |session| {
                let _ = session.evaluate().map_err(anyhow::Error::msg)?;
                Ok(session.assumptions())
            },
        )
        .unwrap();
        assert_eq!(
            assumptions.roll_mode,
            gd_model::rolls::RollMode::Nominal,
            "explain must not silently switch imported specs to imported-roll ablation"
        );
    }

    fn tiny_gear_spec() -> serde_json::Value {
        let mut spec = tiny_rolled_spec();
        spec["mastery"] = serde_json::json!([16, 16]);
        spec["skills"] = serde_json::json!({
            "records/skills/test/main.dbr": 16
        });
        spec
    }

    /// Complete gear fixture for nominal improve tests. Imported rolls are
    /// an evaluation mode, not a supported improve input.
    fn tiny_gear_nominal_spec() -> serde_json::Value {
        let mut spec = tiny_gear_spec();
        spec["rolls"] = serde_json::json!({});
        spec
    }

    fn tiny_addon_loaded_model() -> LoadedModel {
        let mut model = tiny_loaded_model(false);
        let stat = model.vocab.intern("offensivePhysicalMin");
        let mut augment = model.items.items[0].clone();
        augment.id = 0;
        augment.path = "records/items/augments/tiny_power.dbr".to_string();
        augment.name = "Tiny Power Augment".to_string();
        augment.type_name = "ItemEnchantment".to_string();
        augment.augment_slots = vec![("head".to_string(), true)];
        augment.stats.push((stat, 20_000.0));
        model.items.augment_by_path.insert(augment.path.clone(), 0);
        model.items.augments.push(augment);

        let mut component = model.items.items[0].clone();
        component.id = 0;
        component.path = "records/items/components/tiny_power.dbr".to_string();
        component.name = "Tiny Power Component".to_string();
        component.type_name = "ItemRelic".to_string();
        component.augment_slots = vec![("head".to_string(), true)];
        component.stats.push((stat, 10_000.0));
        model
            .items
            .component_by_path
            .insert(component.path.clone(), 0);
        model.items.components.push(component);
        model
    }

    fn store_with_class_names() -> gd_model::store::Store {
        let mut tags = std::collections::HashMap::new();
        for id in 1..=10u8 {
            tags.insert(
                format!("tagSkillClassName{id:02}"),
                format!("class{id:02}name"),
            );
        }
        tags.insert("tagSkillClassName05".to_string(), "Arcanist".to_string());
        gd_model::store::Store {
            records: std::collections::HashMap::new(),
            tags,
            anim_durations: std::collections::HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        }
    }

    #[test]
    fn search_defaults_to_ascendant_and_accepts_it_explicitly() {
        for args in [
            vec!["gdmm", "search", "demo", "arcanist"],
            vec![
                "gdmm",
                "search",
                "demo",
                "arcanist",
                "--difficulty",
                "ascendant",
            ],
        ] {
            let cli = parse_cli(args).unwrap();
            let Command::Search { difficulty, .. } = cli.cmd else {
                panic!("expected search command");
            };
            assert_eq!(difficulty, "ascendant");
        }
    }

    #[test]
    fn execution_profile_selection_parses_for_build_explain_search_and_improve() {
        let cases = [
            vec![
                "gdmm",
                "build",
                "/tmp/build.json",
                "--execution-profile",
                "practical",
            ],
            vec![
                "gdmm",
                "explain",
                "/tmp/build.json",
                "--rotation",
                "--execution-profile",
                "relaxed",
            ],
            vec![
                "gdmm",
                "search",
                "demo",
                "arcanist",
                "--execution-profile",
                "burst-15s",
            ],
            vec![
                "gdmm",
                "improve",
                "/tmp/build.json",
                "--execution-profile",
                "sustained-60s",
            ],
        ];
        for args in cases {
            parse_cli(args).expect("execution profile flag parses");
        }
        let profile = gd_model::execution::ExecutionProfile::preset("practical").unwrap();
        let cfg = gd_rotation::RotationConfig::for_profile(profile.clone());
        assert_eq!(cfg.effective_execution_profile(), profile);
        let from_spec = rotation_config(
            true,
            Some(&serde_json::json!({"rotation": {"execution_profile": "relaxed"}})),
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            from_spec.effective_execution_profile().preset_name(),
            Some("relaxed")
        );
        assert!(from_spec.use_filler, "filler defaults on");
        // The spec block and the CLI flag both disable the filler stream.
        let no_filler_spec = rotation_config(
            true,
            Some(&serde_json::json!({"rotation": {"no_filler": true}})),
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap()
        .unwrap();
        assert!(!no_filler_spec.use_filler);
        let no_filler_flag = rotation_config(true, None, None, None, None, None, true)
            .unwrap()
            .unwrap();
        assert!(!no_filler_flag.use_filler);

        let (profiles, aggregation) =
            parse_execution_options(Some("practical,relaxed"), None, Some("weighted")).unwrap();
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            vec!["practical", "relaxed"]
        );
        assert_eq!(
            aggregation,
            Some(gd_evaluator::ensemble::Aggregation::WeightedAverage)
        );
        let (_, singular_aggregation) =
            parse_execution_options(None, Some("practical"), None).unwrap();
        assert_eq!(
            singular_aggregation,
            Some(gd_evaluator::ensemble::Aggregation::WeightedAverage)
        );
        assert!(
            parse_execution_options(Some("practical,practical"), None, Some("weighted")).is_err()
        );
        assert!(parse_execution_options(Some("unknown"), None, Some("weighted")).is_err());

        assert!(
            rotation_config(true, None, Some(-1.0), None, None, Some("practical"), false).is_err()
        );
        assert!(
            rotation_config(true, None, None, Some(0.0), None, Some("practical"), false).is_err()
        );
        assert!(
            rotation_config(true, None, None, None, Some(1.0), Some("practical"), false).is_err()
        );
    }

    #[test]
    fn lock_item_flag_is_repeatable_and_parses_counts() {
        let cli = parse_cli([
            "gdmm",
            "search",
            "demo",
            "arcanist",
            "--lock-item",
            "salvo",
            "--lock-item",
            "barrelsmith:2",
        ])
        .unwrap();
        let Command::Search { lock_item, .. } = cli.cmd else {
            panic!("expected search command");
        };
        assert_eq!(
            lock_item,
            vec!["salvo".to_string(), "barrelsmith:2".to_string()]
        );

        let parsed: Vec<gd_search::search::LockSpec> = lock_item
            .iter()
            .map(|spec| parse_lock_item(spec).unwrap())
            .collect();
        assert_eq!(parsed[0].fragment, "salvo");
        assert_eq!(parsed[0].count, 1);
        assert_eq!(parsed[1].fragment, "barrelsmith");
        assert_eq!(parsed[1].count, 2);
    }

    #[test]
    fn lock_item_rejects_bad_specs() {
        for spec in ["", ":", ":x", "salvo:0", "salvo:two", "salvo:-1"] {
            assert!(
                parse_lock_item(spec).is_err(),
                "lock spec {spec:?} must be rejected"
            );
        }
        let empty = parse_lock_item("  ").unwrap_err().to_string();
        assert!(empty.contains("fragment must not be empty"), "{empty}");
        let zero = parse_lock_item("salvo:0").unwrap_err().to_string();
        assert!(zero.contains("at least 1"), "{zero}");
        let bad = parse_lock_item("salvo:two").unwrap_err().to_string();
        assert!(bad.contains("positive integer"), "{bad}");
    }

    #[test]
    fn init_build_flag_parses_to_a_path() {
        let cli = parse_cli([
            "gdmm",
            "search",
            "demo",
            "arcanist",
            "--init-build",
            "/tmp/seed.json",
        ])
        .unwrap();
        let Command::Search { init_build, .. } = cli.cmd else {
            panic!("expected search command");
        };
        assert_eq!(init_build, Some(PathBuf::from("/tmp/seed.json")));
    }

    #[test]
    fn init_build_rejects_unparsable_specs() {
        let dir = std::env::temp_dir().join(format!("gdmm-init-build-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let garbage = dir.join("garbage.json");
        std::fs::write(&garbage, "not json").unwrap();
        let err = load_init_build(&garbage).unwrap_err().to_string();
        assert!(err.contains("bad --init-build JSON"), "{err}");
        assert!(err.contains("garbage.json"), "{err}");

        let wrong_shape = dir.join("wrong-shape.json");
        std::fs::write(&wrong_shape, r#"{"nope": true}"#).unwrap();
        let err = load_init_build(&wrong_shape).unwrap_err().to_string();
        assert!(err.contains("not a build spec"), "{err}");

        let missing = dir.join("missing.json");
        let err = load_init_build(&missing).unwrap_err().to_string();
        assert!(err.contains("cannot read"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_build_accepts_a_saved_spec_shape() {
        let dir = std::env::temp_dir().join(format!("gdmm-init-build-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let spec = serde_json::json!({
            "classes": [2, 5],
            "mastery": [50, 50],
            "attributes": [10, 10, 10],
            "skills": {},
            "devotions": [],
            "devotion_stars": [],
            "gear": {},
            "main_skill": "records/skills/demolitionist/grenado1.dbr",
        });
        let path = dir.join("seed.json");
        std::fs::write(&path, serde_json::to_string(&spec).unwrap()).unwrap();
        let build = load_init_build(&path).unwrap();
        assert_eq!(build.classes, [2, 5]);
        assert_eq!(build.mastery, [50, 50]);
        assert_eq!(
            build.main_skill.as_deref(),
            Some("records/skills/demolitionist/grenado1.dbr")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_help_smoke() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn improve_defaults_to_three_results_and_parses_policy_in_spec() {
        // Clap's generated command tree is large enough that parsing it on
        // the default libtest stack can overflow on macOS.
        let cli = std::thread::Builder::new()
            .name("improve-cli-parse".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(|| Cli::try_parse_from(["gdmm", "improve", "/tmp/build.json"]))
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        let Command::Improve {
            top,
            seconds,
            single_objective,
            ..
        } = cli.cmd
        else {
            panic!("expected improve command");
        };
        assert_eq!(top, 3);
        assert_eq!(seconds, 60);
        assert!(
            !single_objective,
            "tradeoff portfolio is the product default"
        );
    }

    #[test]
    fn improve_only_parses_and_dispatches_narrow_paths() {
        for (selector, path) in [
            ("skills", ImproveDispatch::SkillAllocator),
            ("devotions", ImproveDispatch::DevotionFinalLayout),
            ("attributes", ImproveDispatch::AttributeAllocator),
            ("components,augments", ImproveDispatch::AddonScan),
            ("ascended", ImproveDispatch::Ascended),
            ("components,ascended", ImproveDispatch::AddonScan),
            ("gear", ImproveDispatch::Alns),
            ("skills,devotions", ImproveDispatch::Alns),
        ] {
            let cli =
                parse_cli(["gdmm", "improve", "/tmp/build.json", "--only", selector]).unwrap();
            let Command::Improve { only, .. } = cli.cmd else {
                panic!("expected improve command");
            };
            let selected = gd_model::build_policy::parse_subsystems(&only.join(",")).unwrap();
            assert_eq!(choose_improve_dispatch(&selected), path);
        }
    }

    #[test]
    fn improve_only_narrow_paths_run_through_the_selected_solver() {
        for selector in ["skills", "attributes", "devotions"] {
            let run = run_improve(
                tiny_spec(),
                tiny_loaded_model(false),
                1,
                1,
                Some(selector),
                None,
                None,
            )
            .unwrap();
            let expected = match selector {
                "skills" => "skill-allocator",
                "attributes" => "attribute-allocator",
                _ => "devotion-final-layout",
            };
            assert_eq!(run.telemetry.dispatch_path.as_deref(), Some(expected));
            assert_eq!(run.front.entries().len(), 1);
            assert_eq!(
                run.telemetry.skills_phase_calls,
                u64::from(selector == "skills")
            );
            assert_eq!(
                run.telemetry.devotions_phase_calls,
                u64::from(selector == "devotions")
            );
            assert_eq!(
                run.telemetry.attributes_phase_calls,
                u64::from(selector == "attributes")
            );
            assert_eq!(run.telemetry.gear_phase_calls, 0);
            assert_eq!(run.telemetry.addon_phase_calls, 0);
        }
    }

    #[test]
    fn improve_only_rejects_empty_duplicate_and_unknown_values() {
        for selector in ["", "gear,gear", "loot"] {
            let cli =
                parse_cli(["gdmm", "improve", "/tmp/build.json", "--only", selector]).unwrap();
            let Command::Improve { only, .. } = cli.cmd else {
                panic!("expected improve command");
            };
            assert!(gd_model::build_policy::parse_subsystems(&only.join(",")).is_err());
        }
    }

    #[test]
    fn improve_only_composition_freezes_unselected_policy_domains() {
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let selected = gd_model::build_policy::parse_subsystems("skills").unwrap();
        let inline = gd_model::build_policy::UserPolicy::default();
        let composed =
            compose_subsystem_policy(&serde_json::json!({}), &inline, &selected, &baseline)
                .unwrap();
        assert!(!composed.skills.frozen_to_baseline);
        assert!(composed.devotions.frozen_to_baseline);
        assert_eq!(composed.gear.slots.len(), gd_model::items::SLOTS.len());

        let raw = serde_json::json!({
            "policy": {"gear": {"slots": {"Head": {"base": "free"}}}}
        });
        let error = compose_subsystem_policy(&raw, &inline, &selected, &baseline)
            .unwrap_err()
            .to_string();
        assert!(error.contains("frozen by --only"), "{error}");
    }

    #[test]
    fn improve_only_composes_independent_parts_and_weapon_slots() {
        use gd_model::build_policy::{MutablePart, SlotBaseState, SlotPartState};
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let selection =
            gd_model::build_policy::parse_only_selectors("prefix:weapon,component:Head,devotions")
                .unwrap();
        let policy = compose_only_policy(
            &serde_json::json!({}),
            &gd_model::build_policy::UserPolicy::default(),
            &selection,
            &baseline,
        )
        .unwrap();
        let head = policy.gear.slots["Head"].clone();
        let main_hand = policy.gear.slots["Main Hand"].clone();
        assert_eq!(head.base, SlotBaseState::BaseFrozen);
        assert_eq!(head.prefix, SlotPartState::Frozen);
        assert_eq!(main_hand.base, SlotBaseState::Frozen);
        assert_eq!(main_hand.prefix, SlotPartState::Free);
        assert_eq!(head.ascended, SlotPartState::Frozen);
        assert!(!policy.devotions.frozen_to_baseline);
        assert!(!policy.components.frozen.iter().any(|slot| slot == "Head"));
        assert!(policy.components.frozen.iter().any(|slot| slot == "Feet"));
        assert!(selection.has_part(MutablePart::Prefix, Some(gd_model::items::Slot::OffHand)));

        let model = tiny_loaded_model(false);
        let compiled = gd_model::build_policy::compile(
            &policy,
            &gd_model::build_policy::PolicyCompile {
                baseline: Some(&baseline),
                trees: &model.trees,
                items: &model.items,
                devotions: &model.devotions,
            },
        )
        .unwrap();
        // The compiled policy must preserve independent layers: a frozen
        // base cannot implicitly freeze a selected component or prefix.
        assert!(matches!(
            compiled.gear.base.get(&gd_model::items::Slot::Head),
            Some(gd_model::build_policy::CompiledSlotBase::Frozen(_))
        ));
        assert!(
            compiled
                .gear
                .prefix
                .contains_key(&gd_model::items::Slot::Head)
        );
        assert!(
            !compiled
                .gear
                .prefix
                .contains_key(&gd_model::items::Slot::MainHand)
        );
        assert!(
            !compiled
                .components
                .frozen
                .contains_key(&gd_model::items::Slot::Head)
        );
        assert!(
            compiled
                .components
                .frozen
                .contains_key(&gd_model::items::Slot::Feet)
        );

        let weapon = gd_model::build_policy::parse_only_selectors("weapon").unwrap();
        assert_eq!(choose_only_dispatch(&weapon), ImproveDispatch::Alns);
        let weapon_policy = compose_only_policy(
            &serde_json::json!({}),
            &gd_model::build_policy::UserPolicy::default(),
            &weapon,
            &baseline,
        )
        .unwrap();
        assert_eq!(
            weapon_policy.gear.slots["Main Hand"].base,
            SlotBaseState::Free
        );
        assert_eq!(weapon_policy.gear.slots["Head"].base, SlotBaseState::Frozen);
    }

    #[test]
    fn granular_selectors_compile_selected_addon_and_freeze_its_counterpart() {
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let model = tiny_loaded_model(false);
        for (selector, component_frozen, augment_frozen) in [
            ("base:Head", true, true),
            ("base:Head,component:Head", false, true),
            ("base:Head,augment:Head", true, false),
            ("ascended:Head,component:Head", false, true),
            ("ascended:Head,components", false, true),
        ] {
            let selection = gd_model::build_policy::parse_only_selectors(selector).unwrap();
            let policy = compose_only_policy(
                &serde_json::json!({}),
                &gd_model::build_policy::UserPolicy::default(),
                &selection,
                &baseline,
            )
            .unwrap();
            let compiled = gd_model::build_policy::compile(
                &policy,
                &gd_model::build_policy::PolicyCompile {
                    baseline: Some(&baseline),
                    trees: &model.trees,
                    items: &model.items,
                    devotions: &model.devotions,
                },
            )
            .unwrap();
            assert_eq!(
                compiled
                    .components
                    .frozen
                    .contains_key(&gd_model::items::Slot::Head),
                component_frozen,
                "component lock mismatch for {selector}"
            );
            assert_eq!(
                compiled
                    .augments
                    .frozen
                    .contains_key(&gd_model::items::Slot::Head),
                augment_frozen,
                "augment lock mismatch for {selector}"
            );
        }
    }

    #[test]
    fn broad_and_granular_selectors_form_a_union() {
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let model = tiny_loaded_model(false);
        for (selector, expect_all_components, expect_all_augments) in [
            ("components,component:Head", true, false),
            ("augments,augment:Head", false, true),
            ("gear,component:Head", false, false),
            ("gear,base:Head", false, false),
        ] {
            let selection = gd_model::build_policy::parse_only_selectors(selector).unwrap();
            let policy = compose_only_policy(
                &serde_json::json!({}),
                &gd_model::build_policy::UserPolicy::default(),
                &selection,
                &baseline,
            )
            .unwrap();
            let compiled = gd_model::build_policy::compile(
                &policy,
                &gd_model::build_policy::PolicyCompile {
                    baseline: Some(&baseline),
                    trees: &model.trees,
                    items: &model.items,
                    devotions: &model.devotions,
                },
            )
            .unwrap();
            let all_components_free = gd_model::items::SLOTS
                .iter()
                .all(|slot| !compiled.components.frozen.contains_key(slot));
            let all_augments_free = gd_model::items::SLOTS
                .iter()
                .all(|slot| !compiled.augments.frozen.contains_key(slot));
            assert_eq!(all_components_free, expect_all_components, "{selector}");
            assert_eq!(all_augments_free, expect_all_augments, "{selector}");
            if selector == "gear,component:Head" {
                assert!(
                    !compiled
                        .components
                        .frozen
                        .contains_key(&gd_model::items::Slot::Head)
                );
                assert!(
                    compiled
                        .components
                        .frozen
                        .contains_key(&gd_model::items::Slot::Feet)
                );
                assert!(
                    compiled.gear.base.values().all(|state| matches!(
                        state,
                        gd_model::build_policy::CompiledSlotBase::Free
                    ))
                );
            }
            if selector == "gear,base:Head" {
                assert!(
                    compiled.gear.base.values().all(|state| matches!(
                        state,
                        gd_model::build_policy::CompiledSlotBase::Free
                    ))
                );
                assert!(compiled.gear.prefix.values().all(Option::is_none));
                assert!(compiled.gear.suffix.values().all(Option::is_none));
            }
        }
    }

    #[test]
    fn improve_only_accepts_repeated_cli_values() {
        let cli = parse_cli([
            "gdmm",
            "improve",
            "/tmp/build.json",
            "--only",
            "base:Head",
            "--only",
            "component:Ring1,augment:weapon",
        ])
        .unwrap();
        let Command::Improve { only, .. } = cli.cmd else {
            panic!("expected improve command");
        };
        let selection = gd_model::build_policy::parse_only_selectors(&only.join(",")).unwrap();
        assert!(selection.has_part(
            gd_model::build_policy::MutablePart::Base,
            Some(gd_model::items::Slot::Head)
        ));
        assert!(selection.has_part(
            gd_model::build_policy::MutablePart::Components,
            Some(gd_model::items::Slot::Ring1)
        ));
        assert!(selection.has_part(
            gd_model::build_policy::MutablePart::Augments,
            Some(gd_model::items::Slot::MainHand)
        ));
    }

    #[test]
    fn improve_metadata_round_trips_canonical_granular_selectors() {
        let selection =
            gd_model::build_policy::parse_only_selectors("base:Head,components,devotions").unwrap();
        let selectors = selection.canonical_selectors();
        let mut output = serde_json::json!({"classes": [1, 2]});
        apply_improve_metadata(
            &mut output,
            Some(&selection.subsystems),
            Some(&selectors),
            None,
            None,
        );
        let round_trip: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&output).unwrap()).unwrap();
        assert_eq!(
            round_trip["improve"]["selectors"],
            serde_json::json!(selectors)
        );
        let reparsed = gd_model::build_policy::parse_only_selectors(
            &round_trip["improve"]["selectors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|selector| selector.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(","),
        )
        .unwrap();
        assert_eq!(reparsed, selection);
    }

    #[test]
    fn improve_only_legacy_ascended_and_granular_combo_dispatch_correctly() {
        let legacy = gd_model::build_policy::parse_only_selectors("ascended").unwrap();
        assert!(legacy.parts.is_empty());
        assert_eq!(choose_only_dispatch(&legacy), ImproveDispatch::Ascended);

        let qualified = gd_model::build_policy::parse_only_selectors("ascended:Head").unwrap();
        assert!(
            qualified
                .parts
                .contains_key(&gd_model::build_policy::MutablePart::Ascended)
        );
        assert!(
            qualified
                .subsystems
                .contains(&gd_model::build_policy::Subsystem::Ascended)
        );
        assert_eq!(choose_only_dispatch(&qualified), ImproveDispatch::Ascended);

        let combo = gd_model::build_policy::parse_only_selectors("base,ascended").unwrap();
        assert!(
            combo
                .parts
                .contains_key(&gd_model::build_policy::MutablePart::Base)
        );
        assert!(
            combo
                .subsystems
                .contains(&gd_model::build_policy::Subsystem::Ascended)
        );
        assert_eq!(choose_only_dispatch(&combo), ImproveDispatch::Alns);
        assert!(gd_model::build_policy::parse_only_selectors("relic-bonus:Head").is_err());
    }

    #[test]
    fn mixed_qualified_ascended_and_component_search_keeps_phase_and_locks() {
        use gd_model::build_policy::{MutablePart, SlotPartState};

        let selection =
            gd_model::build_policy::parse_only_selectors("ascended:Head,components").unwrap();
        assert_eq!(choose_only_dispatch(&selection), ImproveDispatch::AddonScan);
        assert!(
            selection
                .subsystems
                .contains(&gd_model::build_policy::Subsystem::Ascended)
        );
        assert!(
            selection
                .subsystems
                .contains(&gd_model::build_policy::Subsystem::Components)
        );

        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let policy = compose_only_policy(
            &serde_json::json!({}),
            &gd_model::build_policy::UserPolicy::default(),
            &selection,
            &baseline,
        )
        .unwrap();
        assert_eq!(policy.gear.slots["Head"].ascended, SlotPartState::Free);
        assert_eq!(policy.gear.slots["Chest"].ascended, SlotPartState::Frozen);
        assert!(!policy.components.frozen.iter().any(|slot| slot == "Head"));
        let model = tiny_loaded_model(false);
        let compiled = gd_model::build_policy::compile(
            &policy,
            &gd_model::build_policy::PolicyCompile {
                baseline: Some(&baseline),
                trees: &model.trees,
                items: &model.items,
                devotions: &model.devotions,
            },
        )
        .unwrap();
        assert!(
            compiled
                .gear
                .ascended
                .contains_key(&gd_model::items::Slot::Chest)
        );
        assert!(
            !compiled
                .components
                .frozen
                .contains_key(&gd_model::items::Slot::Head)
        );

        // The mixed selector enters the optimize phase pipeline. Its
        // Ascended phase is retained alongside the component scan even when
        // this tiny fixture has no legal Ascended records to change.
        let run = run_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("ascended:Head,components"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("addon-scan"));
        assert_eq!(run.front.entries().len(), 1);
        assert!(selection.has_part(MutablePart::Ascended, Some(gd_model::items::Slot::Head)));
    }

    #[test]
    fn improve_only_rejects_inline_free_policy_for_locked_granular_part() {
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let selection = gd_model::build_policy::parse_only_selectors("base:Head").unwrap();
        let error = compose_only_policy(
            &serde_json::json!({
                "policy": {"gear": {"slots": {"Head": {"prefix": "free"}}}}
            }),
            &gd_model::build_policy::UserPolicy::default(),
            &selection,
            &baseline,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("conflicts with --only"), "{error}");
    }

    #[test]
    fn owned_baseline_resolver_matches_duplicate_copy_by_all_rolls() {
        let mut build = gd_model::build_spec::Build::default();
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head".into());
        build.rolls.insert(
            "Head".into(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 2,
                component_seed: 3,
                augment_seed: 4,
                seed_rerolls: 5,
                affix_rerolls: 6,
            },
        );
        let row = |id: i64, item_seed: u32| gd_model::inventory::OwnedItemInstance {
            instance_id: format!("gdia:db:{id}"),
            source: gd_model::inventory::InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: id,
            },
            position: None,
            base_record: "head".into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed,
            component_seed: 3,
            augment_seed: 4,
            seed_rerolls: 5,
            affix_rerolls: 6,
            stack_count: 1,
        };
        let selected = resolve_owned_baseline_candidate(
            &build,
            &[row(1, 1), row(2, 2)],
            &std::collections::BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        assert_eq!(
            selected.owned_items[&gd_model::items::Slot::Head].instance_id,
            "gdia:db:2"
        );
        build.rolls.get_mut("Head").unwrap().affix_rerolls = 7;
        assert!(
            resolve_owned_baseline_candidate(
                &build,
                &[row(1, 1), row(2, 2)],
                &std::collections::BTreeMap::from([(String::from("gdia"), String::from("db"))]),
            )
            .is_err()
        );
    }

    #[test]
    fn improve_only_rejects_explicit_policy_for_each_unselected_domain() {
        let baseline = gd_model::build_spec::Build {
            classes: [1, 2],
            main_skill: Some("skill/main".to_string()),
            ..Default::default()
        };
        let selected = gd_model::build_policy::parse_subsystems("skills").unwrap();
        let inline = gd_model::build_policy::UserPolicy::default();
        let conflicts = [
            ("devotions", serde_json::json!({"required": ["const/x"]})),
            (
                "attributes",
                serde_json::json!({"frozen_to_baseline": false}),
            ),
            (
                "gear",
                serde_json::json!({"slots": {"Head": {"base": "free"}}}),
            ),
            ("components", serde_json::json!({"frozen": ["Head"]})),
            ("augments", serde_json::json!({"frozen": ["Head"]})),
        ];
        for (domain, value) in conflicts {
            let raw = serde_json::json!({"policy": {domain: value}});
            let error = compose_subsystem_policy(&raw, &inline, &selected, &baseline)
                .unwrap_err()
                .to_string();
            assert!(error.contains("frozen by --only"), "{domain}: {error}");
        }

        for (domain, value) in [
            ("masteries", serde_json::json!({"fixed": [2, 5]})),
            ("rotation", serde_json::json!({"frozen_to_baseline": false})),
        ] {
            let raw = serde_json::json!({"policy": {domain: value}});
            let error = compose_subsystem_policy(&raw, &inline, &selected, &baseline)
                .unwrap_err()
                .to_string();
            assert!(error.contains("always frozen"), "{domain}: {error}");
        }
    }

    #[test]
    fn owned_improve_materializes_candidate_rolls_for_save_and_replay() {
        let dir =
            std::env::temp_dir().join(format!("gdmm-owned-improve-rolls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = dir.join("pool.json");
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        std::fs::write(
            &pool,
            serde_json::json!({
                "source_db_sha256": "db",
                "items": [
                    {"gdia_id": 1, "base_record": "records/items/gearhead/tiny_head.dbr", "item_seed": 11},
                    {"gdia_id": 2, "base_record": "records/items/gearhead/tiny_head_better.dbr", "item_seed": 23},
                    {"gdia_id": 3, "base_record": "records/items/gearchest/tiny_chest.dbr", "item_seed": 17}
                ]
            })
            .to_string(),
        )
        .unwrap();
        let mut spec = tiny_gear_nominal_spec();
        spec.as_object_mut().unwrap().remove("rolls");
        let run = run_improve_with_profile(
            spec,
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 2,
                top: 1,
                only: Some("gear"),
                save: Some(&save),
                archive_path: Some(&archive),
                execution_profile: None,
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: Some(&pool),
            },
        )
        .unwrap();
        let selected = run.front.ordered_candidates().first().unwrap().clone();
        assert_eq!(
            selected.build.gear.items[&gd_model::items::Slot::Head],
            "records/items/gearhead/tiny_head_better.dbr"
        );
        assert_eq!(selected.build.rolls["Head"].item_seed, 23);
        assert!(run.deltas[&selected.hash].metrics.dps.candidate.is_some());

        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        assert_eq!(saved["rolls"]["Head"]["item_seed"], 23);
        assert_eq!(saved["rolls"]["Chest"]["item_seed"], 17);
        let archived: gd_search::archive::ImprovementFile =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        let archived_candidate = archived.improvements[0]
            .candidate()
            .unwrap()
            .expect("owned archive row carries its physical candidate");
        assert_eq!(
            archived_candidate.owned_items[&gd_model::items::Slot::Head].instance_id,
            "gdia:db:2"
        );
        assert_eq!(archived_candidate.build.rolls["Head"].item_seed, 23);

        let mut replay_model = tiny_loaded_model(false);
        let (replay_build, _, replay_target, _) = parse_build_spec(
            &saved,
            &replay_model.store,
            &mut replay_model.vocab,
            &mut replay_model.trees,
            &replay_model.items,
            &replay_model.devotions,
        )
        .unwrap();
        let replay_dps = with_evaluation_session(
            replay_model,
            replay_build,
            gd_model::rolls::RollMode::Imported,
            SessionContext {
                target: replay_target,
                ..SessionContext::default()
            },
            None,
            |session| Ok(session.evaluate().map_err(anyhow::Error::msg)?.dps_total()),
        )
        .unwrap();
        assert!(
            (replay_dps - run.deltas[&selected.hash].metrics.dps.candidate.unwrap()).abs() < 1e-3
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn improve_only_addon_path_reports_a_baseline_when_no_addon_candidate_exists() {
        let run = run_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            6,
            1,
            Some("components,augments"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("addon-scan"));
        assert_eq!(run.front.entries().len(), 1);
    }

    #[test]
    fn improve_no_improvement_save_keeps_the_baseline_and_source_metadata() {
        let dir =
            std::env::temp_dir().join(format!("gdmm-c2-no-improvement-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        let mut raw = tiny_spec();
        raw["level"] = serde_json::json!(100);
        raw["source"] = serde_json::json!({"owner": "test", "revision": 3});
        let baseline = gd_search::archive::build_from_spec_json(&raw).unwrap();
        run_improve(
            raw.clone(),
            tiny_loaded_model(false),
            1,
            1,
            Some("components,augments"),
            Some(&save),
            Some(&archive),
        )
        .unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        assert_eq!(saved["source"], raw["source"]);
        assert_eq!(
            saved["improve"]["subsystems"],
            serde_json::json!(["components", "augments"])
        );
        assert_eq!(
            gd_search::archive::build_from_spec_json(&saved).unwrap(),
            baseline
        );
        assert!(saved["improve"]["delta"].is_null());
        let archived: gd_search::archive::ImprovementFile =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        assert!(archived.improvements.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn improve_product_default_selects_practical_frontier() {
        assert_eq!(effective_improve_execution_profile(None), Some("practical"));
        let profile = effective_improve_execution_profile(None);
        let run = run_improve_with_profile(
            tiny_gear_nominal_spec(),
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 1,
                top: 1,
                only: None,
                save: None,
                archive_path: None,
                execution_profile: profile,
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )
        .unwrap();
        let projection = run
            .front
            .baseline
            .point
            .frontier
            .expect("default projection");
        let axes = projection.schema.axes();
        assert_eq!(axes.len(), 3);
        assert_eq!(
            axes.iter().map(|axis| axis.metric).collect::<Vec<_>>(),
            vec![
                gd_search::archive::FrontierMetric::PracticalDps,
                gd_search::archive::FrontierMetric::Survival,
                gd_search::archive::FrontierMetric::ChangeCost,
            ]
        );
        assert_eq!(axes[0].epsilon, 500.0);
        assert_eq!(axes[1].epsilon, 3.0);
        assert_eq!(axes[2].epsilon, 1.0);
        assert!(projection.values[..3].iter().all(|value| value.is_finite()));
    }

    #[test]
    fn improve_frontier_run_applies_spec_and_cli_change_cost_overrides() {
        let dir = std::env::temp_dir().join(format!(
            "gdmm-frontier-cost-overrides-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("front.json");
        let mut raw = tiny_gear_nominal_spec();
        raw["change_cost"] = serde_json::json!({
            "gear": 2.0,
            "attribute": 3.0,
            "button": 4.0
        });
        let axes = ["dps:1".to_string(), "change_cost:1".to_string()];
        let overrides = ["gear=7".to_string(), "button=8".to_string()];
        run_improve_with_profile(
            raw,
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 1,
                top: 1,
                only: None,
                save: None,
                archive_path: Some(&archive),
                execution_profile: Some("practical"),
                frontier_axis: &axes,
                change_cost: &overrides,
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )
        .unwrap();
        let file: gd_search::archive::ImprovementFile =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        let weights = file
            .change_cost_weights
            .as_ref()
            .expect("persisted effective weights");
        assert_eq!(weights.gear_replacement, 7.0);
        assert_eq!(weights.attribute, 3.0);
        assert_eq!(weights.new_button, 8.0);
        assert_eq!(
            file.frontier_schema,
            file.baseline.frontier.map(|p| p.schema)
        );
        let baseline_projection = file.baseline.frontier.expect("baseline projection");
        assert_eq!(
            baseline_projection
                .schema
                .axes()
                .iter()
                .map(|axis| axis.metric)
                .collect::<Vec<_>>(),
            vec![
                gd_search::archive::FrontierMetric::Dps,
                gd_search::archive::FrontierMetric::ChangeCost,
            ]
        );
        assert_eq!(baseline_projection.schema.axes()[0].epsilon, 1.0);
        assert_eq!(baseline_projection.schema.axes()[1].epsilon, 1.0);
        assert!(
            baseline_projection
                .values
                .iter()
                .all(|value| value.is_finite())
        );
        assert!(file.improvements.iter().all(|entry| {
            entry
                .frontier
                .is_some_and(|projection| projection.schema == file.frontier_schema.unwrap())
        }));
        if let Some(candidate) = file.improvements.first() {
            let delta = candidate
                .delta
                .as_ref()
                .expect("persisted actionable delta");
            assert!(!delta.confidence.relative.is_empty());
            assert!(!delta.explain.command.is_empty());
            assert!(delta.metrics.dps.delta.is_some());
        }
        let round_trip: gd_search::archive::ImprovementFile =
            serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(round_trip.frontier_schema, file.frontier_schema);
        assert_eq!(round_trip.baseline.frontier, file.baseline.frontier);
        assert_eq!(round_trip.change_cost_weights, file.change_cost_weights);
        if let Some(timing) = file.timing {
            assert!(
                timing.first_improvement_secs <= timing.best_found_secs,
                "first improvement cannot come after the best: {timing:?}"
            );
            assert!(timing.first_improvement_secs >= 0.0);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn improve_timing_absent_when_nothing_beats_the_baseline() {
        let dir = std::env::temp_dir().join(format!("gdmm-w6a-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("front.json");
        let raw = tiny_spec();
        // A zero-second budget gives the search no room to find anything.
        let run = run_improve_with_profile(
            raw,
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 1,
                top: 1,
                only: Some("gear"),
                save: None,
                archive_path: Some(&archive),
                execution_profile: Some("practical"),
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )
        .unwrap();
        if run.front.candidates().is_empty() {
            let file: gd_search::archive::ImprovementFile =
                serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
            assert!(file.timing.is_none(), "no improvements means no timing");
            let json_text = std::fs::read_to_string(&archive).unwrap();
            assert!(!json_text.contains("\"timing\""));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn search_front_files_carry_no_timing_block() {
        use gd_search::archive::{Archive, ArchiveConfig, ArchiveFile, ArchivePoint};

        let config = ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        };
        let mut archive = Archive::new(config);
        let _ =
            archive.insert_diagnosed_for_test(7, Default::default(), ArchivePoint::new([50.0; 8]));
        let target = gd_model::damage::TargetProfile::from_resists(&[0.0; 10]);
        let file = ArchiveFile::from_archive(&archive, &target, "t".to_string());
        let json = serde_json::to_value(&file).unwrap();
        assert!(json.get("timing").is_none());
    }

    #[test]
    fn improve_without_only_is_deterministic_and_keeps_the_c1_alns_path() {
        let first = run_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            None,
            None,
            None,
        )
        .unwrap();
        let second = run_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(first.telemetry.dispatch_path.as_deref(), Some("alns"));
        let signature = |front: &gd_search::archive::ImprovementFront| {
            front
                .entries()
                .into_iter()
                .map(|entry| (entry.hash, entry.build, entry.point.values))
                .collect::<Vec<_>>()
        };
        assert_eq!(signature(&first.front), signature(&second.front));
    }

    #[test]
    fn improve_without_only_matches_c1_front_save_and_archive_output() {
        let dir = std::env::temp_dir().join(format!("gdmm-c2-c1-parity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        let run = run_improve(
            tiny_gear_nominal_spec(),
            tiny_loaded_model(false),
            2,
            1,
            None,
            Some(&save),
            Some(&archive),
        )
        .unwrap();
        assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("alns"));
        let entries: Vec<_> = run
            .front
            .entries()
            .into_iter()
            .map(|entry| {
                serde_json::json!({
                    "build": gd_search::archive::build_spec_json(
                        &entry.build,
                        &gd_model::damage::TargetProfile::default()
                    ),
                    "hash": format!("{:016x}", entry.hash),
                    "points": entry.point.values,
                })
            })
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["hash"], "30dfed00af909f0b");
        assert_eq!(entries[1]["hash"], "40f9f748f18ada77");
        assert_eq!(
            entries[0]["points"],
            serde_json::json!([4622.98876953125, 0.0, 0.0, 0.0, 1.0, 1.0, 60.0, 0.0])
        );
        assert_eq!(
            entries[1]["points"],
            serde_json::json!([14896.2978515625, 0.0, 0.0, 0.0, 1.0, 1.0, 60.0, 0.0])
        );
        let mut save_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        let mut archive_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        let had_timing = archive_json.get("timing").is_some();
        archive_json.as_object_mut().unwrap().remove("generated");
        // Result timing is wall-clock by nature; it must not enter the
        // parity fingerprint.
        archive_json.as_object_mut().unwrap().remove("timing");
        // The runnable save path is intentionally environment-specific. Keep
        // this parity fingerprint about build and delta semantics, not the
        // temporary directory used by the test.
        for json in [&mut save_json, &mut archive_json] {
            let explain = if json.pointer("/improve/delta/explain").is_some() {
                json.pointer_mut("/improve/delta/explain")
            } else {
                json.pointer_mut("/improvements/0/delta/explain")
            };
            if let Some(explain) = explain.and_then(serde_json::Value::as_object_mut) {
                explain.insert(
                    "command".into(),
                    serde_json::Value::String("gdmm explain <saved-path>".into()),
                );
                explain.insert(
                    "note".into(),
                    serde_json::Value::String("saved candidate explain command".into()),
                );
            }
        }
        let canonical = serde_json::to_string(&serde_json::json!({
            "entries": entries,
            "save": save_json,
            "archive": archive_json,
        }))
        .unwrap();
        let digest = gd_evaluator::hashes::hash_str(0, &canonical);
        // The nominal-session fixture intentionally updates the persistence
        // fingerprint:
        // saved and archived outputs now carry gdmm-front-v1 ids, kind
        // discriminators, improve.subsystems metadata, canonical change-cost
        // keys, a single improve.execution_profile location, and the canonical
        // saved build level. The archive has a wall-clock "timing" block,
        // which this test strips alongside "generated" so the fingerprint
        // stays about build and delta semantics.
        // The static-mode weapon-pool
        // grant reason text changed ("static evaluation has no timeline,
        // so there is no default-attack filler stream on this path") and
        // rotation-mode explain output carries the filler ledger line and
        // per-grant cadence notes. The exact nominal archive points and entry
        // hashes are asserted above; this fingerprint also covers the saved
        // and archived semantic payloads.
        const NOMINAL_SESSION_REFERENCE_DIGEST: u64 = 0xf47b_44c0_8f94_8f4c;
        assert_eq!(digest, NOMINAL_SESSION_REFERENCE_DIGEST);
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        assert!(saved["improve"]["delta"].is_object());
        assert!(had_timing, "improvements exist, so timing is recorded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn improve_gear_and_mixed_presets_use_alns_and_change_only_allowed_domains() {
        for selector in ["gear", "skills,gear"] {
            let run = run_improve(
                tiny_gear_nominal_spec(),
                tiny_distinct_mastery_model(),
                2,
                1,
                Some(selector),
                None,
                None,
            )
            .unwrap();
            let baseline = run.front.baseline.build.clone();
            assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("alns"));
            assert!(run.telemetry.gear_phase_calls > 0);
            let candidate = &run.front.ordered_candidates()[0].build;
            assert_eq!(candidate.classes, baseline.classes);
            assert_eq!(candidate.mastery, baseline.mastery);
            assert_eq!(candidate.attributes, baseline.attributes);
            assert_eq!(candidate.devotions, baseline.devotions);
            assert_eq!(candidate.skills, baseline.skills);
            assert_ne!(candidate.gear.items, baseline.gear.items);
            assert_eq!(candidate.gear.component, baseline.gear.component);
            assert_eq!(candidate.gear.augment, baseline.gear.augment);
            assert_eq!(candidate.gear.prefix, baseline.gear.prefix);
            assert_eq!(candidate.gear.suffix, baseline.gear.suffix);
            assert_eq!(candidate.gear.relic_bonus, baseline.gear.relic_bonus);
            assert_eq!(candidate.rolls.get("Chest"), baseline.rolls.get("Chest"));
        }
    }

    #[test]
    fn improve_all_selector_preset_uses_alns_and_reports_real_phase_calls() {
        let run = run_improve(
            tiny_gear_nominal_spec(),
            tiny_distinct_mastery_model(),
            2,
            1,
            Some("skills,devotions,attributes,components,augments,gear"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(run.telemetry.dispatch_path.as_deref(), Some("alns"));
        assert!(run.telemetry.gear_phase_calls > 0);
        assert!(run.telemetry.skills_phase_calls > 0);
        assert!(run.telemetry.attributes_phase_calls > 0);
        assert!(run.telemetry.devotions_phase_calls > 0);
    }

    fn addon_seam_spec() -> serde_json::Value {
        let mut spec = tiny_spec();
        spec["gear"] = serde_json::json!({
            "Head": {"item": "records/items/gearhead/tiny_head.dbr"}
        });
        // Addon improve is a supported nominal operation. Imported-roll
        // improve is rejected at the session boundary before search starts.
        spec["rolls"] = serde_json::json!({});
        spec
    }

    fn assert_addon_seam(selector: &str, changed: fn(&gd_model::build_spec::Build) -> bool) {
        let dir = std::env::temp_dir().join(format!("gdmm-c2-{selector}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        let baseline_spec = addon_seam_spec();
        let baseline = gd_search::archive::build_from_spec_json(&baseline_spec).unwrap();
        let run = run_improve(
            baseline_spec,
            tiny_addon_loaded_model(),
            6,
            1,
            Some(selector),
            Some(&save),
            Some(&archive),
        )
        .unwrap();
        let ordered = run.front.ordered_candidates();
        let selected = ordered.first().unwrap();
        assert!(changed(&selected.build), "{selector} must change its addon");
        assert_eq!(selected.build.gear.items, baseline.gear.items);
        assert_eq!(selected.build.gear.prefix, baseline.gear.prefix);
        assert_eq!(selected.build.gear.suffix, baseline.gear.suffix);
        assert_eq!(selected.build.gear.relic_bonus, baseline.gear.relic_bonus);
        assert_eq!(selected.build.rolls, run.front.baseline.build.rolls);
        assert!(run.telemetry.evaluation_requests >= 2);
        assert_eq!(run.telemetry.addon_phase_calls, 1);
        assert_eq!(run.telemetry.skills_phase_calls, 0);
        assert_eq!(run.telemetry.devotions_phase_calls, 0);
        assert_eq!(run.telemetry.attributes_phase_calls, 0);
        assert_eq!(run.telemetry.gear_phase_calls, 0);

        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        let expected_only: Vec<_> = gd_model::build_policy::Subsystem::ALL
            .iter()
            .filter(|subsystem| selector.split(',').any(|name| name == subsystem.name()))
            .map(|subsystem| serde_json::Value::String(subsystem.name().to_string()))
            .collect();
        assert_eq!(
            saved["improve"]["subsystems"],
            serde_json::Value::Array(expected_only)
        );
        let saved_build = gd_search::archive::build_from_spec_json(&saved).unwrap();
        let mut selected_without_rolls = selected.build.clone();
        selected_without_rolls.rolls.clear();
        assert_eq!(saved_build.gear, selected_without_rolls.gear);
        assert_eq!(saved_build.main_skill, selected_without_rolls.main_skill);
        assert!(saved.get("rolls").is_none_or(|rolls| {
            rolls.is_null() || rolls.as_object().is_some_and(|values| values.is_empty())
        }));
        let archived: gd_search::archive::ImprovementFile =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        assert_eq!(archived.improvements.len(), 1);
        assert!(archived.improvements[0].delta.is_some());
        let archived_build =
            gd_search::archive::build_from_spec_json(&archived.improvements[0].build).unwrap();
        assert_eq!(saved_build, archived_build);
        assert_eq!(
            saved["improve"]["delta"]["candidate_hash"],
            archived.improvements[0]
                .delta
                .as_ref()
                .unwrap()
                .candidate_hash
        );
        assert_eq!(archived_build.gear, selected_without_rolls.gear);
        assert!(
            archived.improvements[0]
                .build
                .get("rolls")
                .is_none_or(|rolls| {
                    rolls.is_null() || rolls.as_object().is_some_and(|values| values.is_empty())
                })
        );
        assert_eq!(
            archived.improvements[0].hash,
            format!("{:016x}", selected.hash)
        );
        for (name, score) in &archived.improvements[0].scores {
            let dimension = gd_search::archive::Dimension::parse(name).unwrap();
            assert_eq!(*score, selected.point.values[dimension as usize]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn improve_components_only_changes_only_the_component_layer() {
        assert_addon_seam("components", |build| {
            build.gear.component.get(&gd_model::items::Slot::Head)
                == Some(&"records/items/components/tiny_power.dbr".to_string())
        });
    }

    #[test]
    fn improve_augments_only_changes_only_the_augment_layer() {
        assert_addon_seam("augments", |build| {
            build.gear.augment.get(&gd_model::items::Slot::Head)
                == Some(&"records/items/augments/tiny_power.dbr".to_string())
        });
    }

    #[test]
    fn improve_components_and_augments_changes_an_allowed_addon_layer() {
        assert_addon_seam("components,augments", |build| {
            build
                .gear
                .component
                .contains_key(&gd_model::items::Slot::Head)
                || build
                    .gear
                    .augment
                    .contains_key(&gd_model::items::Slot::Head)
        });
    }

    #[test]
    fn improve_clears_rolls_only_for_changed_records() {
        let slot = gd_model::items::Slot::Head;
        let other = gd_model::items::Slot::Chest;
        let mut baseline = gd_model::build_spec::Build::default();
        baseline.gear.items.insert(slot, "head/base".to_string());
        baseline.gear.items.insert(other, "chest/base".to_string());
        baseline.rolls.insert(
            slot.name().to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 1,
                ..Default::default()
            },
        );
        baseline.rolls.insert(
            other.name().to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 2,
                ..Default::default()
            },
        );
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(slot, "head/changed".to_string());
        let changed = changed_roll_slots(&baseline, &candidate);
        assert_eq!(changed, vec![slot.name().to_string()]);
        assert!(candidate.rolls.contains_key(slot.name()));
        assert!(candidate.rolls.contains_key(other.name()));
    }

    #[test]
    fn improve_detects_base_prefix_and_suffix_roll_changes() {
        let slot = gd_model::items::Slot::Head;
        let mut baseline = gd_model::build_spec::Build::default();
        baseline.gear.items.insert(slot, "head/base".to_string());
        baseline.gear.prefix.insert(slot, "prefix/a".to_string());
        baseline.gear.suffix.insert(slot, "suffix/a".to_string());
        baseline.rolls.insert(
            slot.name().to_string(),
            gd_model::build_spec::SlotRollSeeds {
                item_seed: 7,
                ..Default::default()
            },
        );
        for (kind, value) in [
            ("base", "head/other"),
            ("prefix", "prefix/b"),
            ("suffix", "suffix/b"),
        ] {
            let mut candidate = baseline.clone();
            match kind {
                "base" => {
                    candidate.gear.items.insert(slot, value.to_string());
                }
                "prefix" => {
                    candidate.gear.prefix.insert(slot, value.to_string());
                }
                _ => {
                    candidate.gear.suffix.insert(slot, value.to_string());
                }
            }
            assert_eq!(
                changed_roll_slots(&baseline, &candidate),
                vec![slot.name().to_string()]
            );
        }
    }

    #[test]
    fn improve_mixed_roll_warning_names_nominal_changed_slots() {
        let warning = mixed_roll_warning(&["Head".to_string()], 4);
        assert!(warning.contains("mixed rolls"));
        assert!(warning.contains("1 slot(s)"));
        assert!(warning.contains("4 unchanged slot(s)"));
        assert!(warning.contains("nominal values"));
    }

    #[test]
    fn improve_rejects_malformed_imported_roll_metadata() {
        let build = gd_model::build_spec::Build::default();
        let unknown_slot = serde_json::json!({"rolls": {"Unknown": {"item_seed": 1}}});
        let error = validate_improve_rolls(&unknown_slot, &build).unwrap_err();
        assert!(error.to_string().contains("unknown slot"));

        let no_item = serde_json::json!({"rolls": {"Head": {"item_seed": 1}}});
        let error = validate_improve_rolls(&no_item, &build).unwrap_err();
        assert!(error.to_string().contains("no equipped item"));

        let overflow = serde_json::json!({
            "rolls": {"Head": {"item_seed": 4294967296u64}}
        });
        let mut equipped = build;
        equipped
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "head/base".to_string());
        let error = validate_improve_rolls(&overflow, &equipped).unwrap_err();
        assert!(error.to_string().contains("32-bit range"));
    }

    #[test]
    fn improve_save_keeps_source_target_policy_and_roll_metadata() {
        let mut output = serde_json::json!({
            "source": {"save": "owner.gdc"},
            "target": {"name": "celestial"},
            "policy": {"skills": {"frozen_to_baseline": true}},
            "rolls": {"Head": {"item_seed": 4, "valid": true}},
            "classes": [1, 2],
            "mastery": [1, 1],
            "attributes": [1, 1, 1],
            "skills": {},
            "devotions": [],
            "devotion_stars": [],
            "gear": {},
            "main_skill": "skill/old"
        });
        let candidate = gd_model::build_spec::Build {
            classes: [2, 5],
            mastery: [20, 20],
            attributes: [10, 20, 30],
            level: 77,
            gear: gd_model::build_spec::GearChoice {
                items: std::collections::HashMap::from([(
                    gd_model::items::Slot::Head,
                    "head/base".to_string(),
                )]),
                ..Default::default()
            },
            rolls: std::collections::BTreeMap::from([(
                "Head".to_string(),
                gd_model::build_spec::SlotRollSeeds {
                    item_seed: 4,
                    ..Default::default()
                },
            )]),
            main_skill: Some("skill/new".to_string()),
            ..Default::default()
        };
        apply_candidate_to_spec(
            &mut output,
            &candidate,
            &gd_model::damage::TargetProfile::default(),
        );
        assert_eq!(output["source"]["save"], "owner.gdc");
        assert_eq!(output["target"]["name"], "celestial");
        assert_eq!(output["policy"]["skills"]["frozen_to_baseline"], true);
        assert_eq!(output["rolls"]["Head"]["valid"], true);
        assert_eq!(output["level"], 77);
        assert_eq!(output["main_skill"], "skill/new");
    }

    #[test]
    fn apply_candidate_to_spec_overlays_rolls_and_adds_new_slots() {
        let mut output = serde_json::json!({
            "rolls": {
                "Head": {
                    "item_seed": 4,
                    "seed_rerolls": 1,
                    "valid": true,
                    "unknown_metadata": "keep"
                }
            }
        });
        let candidate = gd_model::build_spec::Build {
            rolls: std::collections::BTreeMap::from([
                (
                    "Head".to_string(),
                    gd_model::build_spec::SlotRollSeeds {
                        item_seed: 9,
                        seed_rerolls: 2,
                        affix_rerolls: 3,
                        ..Default::default()
                    },
                ),
                (
                    "Chest".to_string(),
                    gd_model::build_spec::SlotRollSeeds {
                        item_seed: 17,
                        seed_rerolls: 4,
                        affix_rerolls: 5,
                        ..Default::default()
                    },
                ),
            ]),
            ..Default::default()
        };

        apply_candidate_to_spec(
            &mut output,
            &candidate,
            &gd_model::damage::TargetProfile::default(),
        );

        assert_eq!(output["rolls"]["Head"]["item_seed"], 9);
        assert_eq!(output["rolls"]["Head"]["seed_rerolls"], 2);
        assert_eq!(output["rolls"]["Head"]["affix_rerolls"], 3);
        assert_eq!(output["rolls"]["Head"]["valid"], true);
        assert_eq!(output["rolls"]["Head"]["unknown_metadata"], "keep");
        assert_eq!(output["rolls"]["Chest"]["item_seed"], 17);
        assert_eq!(output["rolls"]["Chest"]["seed_rerolls"], 4);
        assert_eq!(output["rolls"]["Chest"]["affix_rerolls"], 5);
        assert!(output["rolls"]["Chest"].get("valid").is_none());
    }

    #[test]
    fn imported_improve_writes_outputs_after_candidate_aware_search() {
        let dir = std::env::temp_dir().join(format!("gdmm-improve-seam-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        let mut input = tiny_rolled_spec();
        input["source"] = serde_json::json!({"save": "owner.gdc"});
        input["policy"] = serde_json::json!({"skills": {"frozen_to_baseline": true}});
        run_improve(
            input,
            tiny_loaded_model(false),
            2,
            1,
            None,
            Some(&save),
            Some(&archive),
        )
        .unwrap();
        assert!(
            save.exists(),
            "imported improve must write the selected save"
        );
        assert!(archive.exists(), "imported improve must write the front");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn improve_relaxed_search_keeps_relaxed_context_and_reports_practical_delta() {
        let dir = std::env::temp_dir().join(format!(
            "gdmm-improve-relaxed-practical-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let run = run_improve_with_profile(
            tiny_gear_nominal_spec(),
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 1,
                top: 1,
                only: None,
                save: Some(&save),
                archive_path: None,
                execution_profile: Some("relaxed"),
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )
        .unwrap();
        let ordered = run.front.ordered_candidates();
        let selected = ordered.first().unwrap();
        let delta = run.deltas.get(&selected.hash).unwrap();
        let current_rotation = delta.structural.rotation.current_config.as_ref().unwrap();
        assert_eq!(
            current_rotation
                .execution_profile
                .as_ref()
                .and_then(|profile| profile.preset_name()),
            Some("relaxed")
        );
        assert!(delta.metrics.practical_dps.delta.is_some());
        assert!(delta.metrics.practical_dps.candidate.unwrap_or(0.0) > 0.0);
        assert_eq!(
            delta.metrics.practical_dps_note,
            "measured with the practical execution profile"
        );
        assert!(!delta.confidence.absolute.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn improve_profile_save_reloads_from_improve_metadata() {
        let dir =
            std::env::temp_dir().join(format!("gdmm-wave4-profile-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        run_improve_with_profile(
            tiny_gear_nominal_spec(),
            tiny_loaded_model(false),
            ImproveOptions {
                seconds: 1,
                top: 1,
                only: None,
                save: Some(&save),
                archive_path: None,
                execution_profile: Some("practical"),
                frontier_axis: &[],
                change_cost: &[],
                budget_evals: None,
                no_proc_credit: false,
                item_pool_path: None,
            },
        )
        .unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        assert_eq!(saved["improve"]["execution_profile"], "practical");
        assert!(
            saved.get("execution_profile").is_none(),
            "the profile lives only in the improve metadata block"
        );
        let rotation = rotation_config(true, Some(&saved), None, None, None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            rotation.effective_execution_profile().preset_name(),
            Some("practical")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn improve_seam_rejects_missing_invalid_skill_rolls_npc_and_policy() {
        let missing = serde_json::json!({
            "classes": [1, 2], "mastery": [0, 0], "attributes": [0, 0, 0],
            "skills": {}, "devotions": [], "gear": {}
        });
        let error = run_improve(missing, tiny_loaded_model(false), 1, 1, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("main_skill"), "{error}");

        let mut invalid = tiny_spec();
        invalid["main_skill"] = serde_json::json!("records/skills/test/missing.dbr");
        let error = run_improve(invalid, tiny_loaded_model(false), 1, 1, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no skill matches"), "{error}");

        let mut bad_roll = tiny_spec();
        bad_roll["rolls"] = serde_json::json!({"Unknown": {"item_seed": 1}});
        let error = run_improve(bad_roll, tiny_loaded_model(false), 1, 1, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown slot"), "{error}");

        let mut npc = tiny_spec();
        npc["gear"] =
            serde_json::json!({"Head": {"item": "records/creatures/npcs/npcgear/tiny_head.dbr"}});
        let error = run_improve(npc, tiny_loaded_model(true), 1, 1, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("NonPlayerItem"), "{error}");

        let mut policy = tiny_spec();
        policy["policy"] = serde_json::json!({"masteries": {"fixed": [1]}});
        let error = run_improve(policy, tiny_loaded_model(false), 1, 1, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid top-level policy"), "{error}");
    }

    #[test]
    fn optimize_flag_defaults_and_parses() {
        let cli = parse_cli(["gdmm", "optimize", "/tmp/owner.json"]).unwrap();
        let Command::Optimize {
            spec,
            seconds,
            save,
            roll_mode,
            difficulty,
            enemy_da,
            enemy_armor,
            enemy_absorption,
            enemy_resists,
            min_resist,
            objective,
            scope,
            replacements_only,
            trace,
        } = cli.cmd
        else {
            panic!("expected optimize command");
        };
        assert_eq!(spec, PathBuf::from("/tmp/owner.json"));
        assert_eq!(seconds, 60);
        assert_eq!(save, None);
        assert_eq!(roll_mode, None);
        assert_eq!(difficulty, "ultimate");
        assert_eq!(enemy_da, 3000.0);
        assert_eq!(enemy_armor, 4000.0);
        assert_eq!(enemy_absorption, 100.0);
        assert_eq!(enemy_resists, None);
        assert_eq!(min_resist, 80.0);
        assert_eq!(objective, "dps");
        assert_eq!(scope, 1);
        assert!(!replacements_only);
        assert_eq!(trace, None);

        let cli = parse_cli([
            "gdmm",
            "optimize",
            "/tmp/owner.json",
            "--seconds",
            "5",
            "--save",
            "/tmp/out.json",
            "--roll-mode",
            "imported",
            "--enemy-resists",
            "60,60,60,60,60,60,60,60,60,60",
            "--min-resist",
            "75",
            "--objective",
            "survival",
            "--scope",
            "4",
            "--replacements-only",
            "--trace",
            "/tmp/trace.json",
        ])
        .unwrap();
        let Command::Optimize {
            seconds,
            save,
            roll_mode,
            enemy_resists,
            min_resist,
            objective,
            scope,
            replacements_only,
            trace,
            ..
        } = cli.cmd
        else {
            panic!("expected optimize command");
        };
        assert_eq!(seconds, 5);
        assert_eq!(save, Some(PathBuf::from("/tmp/out.json")));
        assert_eq!(roll_mode.as_deref(), Some("imported"));
        assert_eq!(
            enemy_resists.as_deref(),
            Some("60,60,60,60,60,60,60,60,60,60")
        );
        assert_eq!(min_resist, 75.0);
        assert_eq!(objective, "survival");
        assert_eq!(scope, 4);
        assert!(replacements_only);
        assert_eq!(trace, Some(PathBuf::from("/tmp/trace.json")));
    }

    #[test]
    fn optimize_scopes_have_exact_domains_and_labels() {
        use gd_model::build_policy::Subsystem;
        use gd_model::items::Slot;

        let addon_domains = BTreeSet::from([Subsystem::Components, Subsystem::Augments]);
        let ring_medal = BTreeSet::from([Slot::Ring1, Slot::Ring2, Slot::Medal]);
        let cases = [
            (1, addon_domains.clone(), BTreeSet::new(), "addons"),
            (
                2,
                BTreeSet::from([
                    Subsystem::Components,
                    Subsystem::Augments,
                    Subsystem::Attributes,
                ]),
                BTreeSet::new(),
                "addons+attributes",
            ),
            (
                3,
                BTreeSet::from([
                    Subsystem::Components,
                    Subsystem::Augments,
                    Subsystem::Attributes,
                    Subsystem::Gear,
                ]),
                ring_medal.clone(),
                "addons+attributes+ring1/ring2/medal-gear",
            ),
            (
                4,
                BTreeSet::from([
                    Subsystem::Components,
                    Subsystem::Augments,
                    Subsystem::Attributes,
                    Subsystem::Devotions,
                ]),
                BTreeSet::new(),
                "addons+attributes+devotions",
            ),
        ];
        for (scope, domains, free_slots, label) in cases {
            assert_eq!(optimize_scope_subsystems(scope), domains, "scope {scope}");
            assert_eq!(
                optimize_scope_free_gear_slots(scope),
                free_slots,
                "scope {scope} free gear"
            );
            assert_eq!(optimize_scope_label(scope), label, "scope {scope} label");
        }
        assert!(optimize_scope_subsystems(4).contains(&Subsystem::Devotions));
        assert!(!optimize_scope_subsystems(4).contains(&Subsystem::Gear));
    }

    #[test]
    fn optimize_scope_policy_freezes_or_frees_only_declared_domains() {
        use gd_model::build_policy::{AttributePolicy, SlotBaseState};
        use gd_model::items::{SLOTS, Slot};

        let baseline = gd_model::build_spec::Build::default();
        let free_gear = BTreeSet::from([Slot::Ring1, Slot::Ring2, Slot::Medal]);
        for scope in 1..=4 {
            let policy = optimize_scope_user_policy(scope, &baseline);
            assert!(
                policy.components.frozen.is_empty(),
                "scope {scope} components"
            );
            assert!(policy.augments.frozen.is_empty(), "scope {scope} augments");
            assert_eq!(
                policy.attributes,
                if scope == 1 {
                    AttributePolicy::FrozenToBaseline
                } else {
                    AttributePolicy::Free
                },
                "scope {scope} attributes"
            );
            assert_eq!(
                policy.devotions.frozen_to_baseline,
                scope != 4,
                "scope {scope} devotions"
            );
            for slot in SLOTS {
                let expected = if scope == 3 && free_gear.contains(&slot) {
                    SlotBaseState::Free
                } else {
                    SlotBaseState::BaseAndAffixesFrozen
                };
                assert_eq!(
                    policy.gear.slots.get(slot.name()).map(|slot| slot.base),
                    Some(expected),
                    "scope {scope} gear {}",
                    slot.name()
                );
            }
        }
    }

    /// Real-data test (skipped when the game is not installed): optimize the
    /// imported save in scope 4. Devotions and addons are searchable, but all
    /// gear bases and affixes must remain unchanged in the saved spec.
    #[test]
    fn optimize_scope4_freezes_gear_and_saves_a_parsing_spec_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        if !game_dir.join("database/database.arz").is_file() {
            return;
        }
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/import/sorcerer_v11_fixture.gdc");
        let tmp = std::env::temp_dir().join(format!("gdmm-optimize-live-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let spec_path = tmp.join("owner.json");
        let save_path = tmp.join("optimized.json");
        import_save(
            &game_dir,
            &fixture,
            Some(&spec_path),
            Some("records/skills/playerclass02/grenado1.dbr"),
        )
        .unwrap();
        let before: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&spec_path).unwrap()).unwrap();
        let before_gear = before
            .get("gear")
            .and_then(|g| g.as_object())
            .expect("spec carries gear")
            .clone();

        let seconds = 5;
        let save = Some(save_path.as_path());
        optimize(
            &game_dir,
            &spec_path,
            seconds,
            save,
            None,
            "ultimate",
            3000.0,
            4000.0,
            100.0,
            Some("60,60,60,60,60,60,60,60,60,60"),
            80.0,
            "dps",
            4,
            false,
            None,
        )
        .unwrap();

        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save_path).unwrap()).unwrap();
        let after_gear = after
            .get("gear")
            .and_then(|g| g.as_object())
            .expect("saved spec carries gear");
        for (slot, choice) in &before_gear {
            let after_choice = after_gear
                .get(slot)
                .and_then(serde_json::Value::as_object)
                .unwrap_or_else(|| panic!("saved spec lost gear slot {slot}"));
            let before_choice = choice.as_object().unwrap();
            for key in ["item", "prefix", "suffix"] {
                assert_eq!(
                    before_choice.get(key),
                    after_choice.get(key),
                    "gear {key} of slot {slot} must not change in scope 4"
                );
            }
        }
        // The saved spec still parses as a build spec (the full spec parser
        // — `load_init_build` only accepts `search --save` shapes, which
        // carry a `devotions` key the imported specs do not).
        let LoadedModel {
            store,
            mut vocab,
            mut trees,
            items,
            devotions,
        } = load_model(&game_dir).unwrap();
        let saved_raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save_path).unwrap()).unwrap();
        let (saved_build, saved_main, _, _) = parse_build_spec(
            &saved_raw, &store, &mut vocab, &mut trees, &items, &devotions,
        )
        .unwrap();
        assert_eq!(saved_build.classes, [2, 5]);
        assert_eq!(
            saved_main.as_deref(),
            Some("records/skills/playerclass02/grenado1.dbr")
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// real-data gate: a direct spec wearing a proven NPC-only item
    /// resolves (imports preserve the path) but the player-build validator
    /// rejects it with the NonPlayerItem diagnostic. Skipped when the game
    /// is not installed.
    #[test]
    fn spec_with_npc_only_item_fails_validation_with_the_specific_diagnostic_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        if !game_dir.join("database/database.arz").is_file() {
            return;
        }
        let LoadedModel {
            store,
            mut vocab,
            mut trees,
            items,
            devotions,
        } = load_model(&game_dir).unwrap();
        let npc_head = "records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr";
        assert!(
            !items.is_player_usable(npc_head),
            "npc_head_blacklegion01 is a proven NPC-only record (referenced only by \
             creature appearance fields)"
        );
        let spec = serde_json::json!({
            "classes": [2, 5],
            "mastery": [40, 32],
            "attributes": [0, 0, 0],
            "gear": {
                "Head": npc_head,
            },
        });
        let (build, _, _, _) =
            parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)
                .expect("the NPC item resolves through by_path (imports diagnose)");
        let rules = gd_model::devotions::DevotionRules::new(
            &devotions.constellations,
            &devotions.affinity,
            &devotions.names,
        );
        let validator = gd_model::validation::BuildValidator::new(&trees, &items, rules);
        let codes: Vec<gd_model::validation::ViolationCode> =
            validator.validate(&build).iter().map(|v| v.code).collect();
        assert!(
            codes.contains(&gd_model::validation::ViolationCode::NonPlayerItem),
            "the specific NonPlayerItem diagnostic must fire: {codes:?}"
        );
        assert!(
            !validator.is_valid(&build),
            "the build must fail validation"
        );
    }

    #[test]
    fn build_spec_difficulty_defaults_to_ascendant_and_validates_names() {
        assert_eq!(
            build_spec_difficulty(&serde_json::json!({})).unwrap(),
            gd_evaluator::quality::Difficulty::Ascendant
        );
        assert_eq!(
            build_spec_difficulty(&serde_json::json!({ "difficulty": "Ultimate" })).unwrap(),
            gd_evaluator::quality::Difficulty::Ultimate
        );
        assert!(build_spec_difficulty(&serde_json::json!({ "difficulty": "hard" })).is_err());
        assert!(build_spec_difficulty(&serde_json::json!({ "difficulty": 3 })).is_err());
    }

    #[test]
    fn tradeoff_survival_uses_the_build_spec_difficulty() {
        let difficulty = build_spec_difficulty(&serde_json::json!({"difficulty": "elite"}))
            .expect("valid build difficulty");
        let config = tradeoff_survival_config("celestial", &[], difficulty).unwrap();
        assert_eq!(config.difficulty, gd_evaluator::quality::Difficulty::Elite);
    }

    #[test]
    fn tradeoff_save_marks_an_empty_result_and_keeps_baseline_diagnostics() {
        let mut output = serde_json::json!({"classes": [1, 2]});
        let mut diagnostics = std::collections::BTreeMap::new();
        diagnostics.insert(
            "0000000000000001".to_string(),
            std::collections::BTreeMap::from([("celestial".to_string(), 12.0)]),
        );
        apply_tradeoff_save_metadata(
            &mut output,
            true,
            1,
            gd_evaluator::quality::Difficulty::Elite,
            "celestial",
            &diagnostics,
        );
        assert_eq!(output["improve"]["portfolio"]["status"], "no_improvement");
        assert_eq!(output["improve"]["portfolio"]["difficulty"], "Elite");
        assert_eq!(
            output["improve"]["portfolio"]["diagnostics"]["0000000000000001"]["celestial"],
            12.0
        );
    }

    #[test]
    fn parse_classes_accepts_two_ids_or_names() {
        let store = store_with_class_names();
        let spec = serde_json::json!({ "classes": [2, "arcanist"] });
        let classes = parse_classes(&spec, &store).unwrap();
        assert_eq!(classes, [2, 5]);
    }

    #[test]
    fn parse_classes_requires_exactly_two_entries() {
        let store = store_with_class_names();
        assert!(parse_classes(&serde_json::json!({ "classes": [] }), &store).is_err());
        assert!(parse_classes(&serde_json::json!({ "classes": [1] }), &store).is_err());
        assert!(parse_classes(&serde_json::json!({ "classes": [1, 2, 3] }), &store).is_err());
        assert_eq!(
            parse_classes(&serde_json::json!({}), &store).unwrap(),
            [2, 5]
        );
    }

    #[test]
    fn parse_classes_rejects_invalid_class_without_fallback() {
        let store = store_with_class_names();
        // Out-of-range ids and unknown names are errors, never class 0.
        assert!(parse_classes(&serde_json::json!({ "classes": [0, 2] }), &store).is_err());
        assert!(parse_classes(&serde_json::json!({ "classes": [1, 11] }), &store).is_err());
        assert!(parse_classes(&serde_json::json!({ "classes": ["nope", 2] }), &store).is_err());
        assert!(parse_classes(&serde_json::json!({ "classes": [1, true] }), &store).is_err());
    }

    #[test]
    fn parse_mastery_validates_shape_and_range() {
        assert_eq!(
            parse_mastery(&serde_json::json!({ "mastery": [40, 50] })).unwrap(),
            [40, 50]
        );
        assert!(parse_mastery(&serde_json::json!({ "mastery": [1] })).is_err());
        assert!(parse_mastery(&serde_json::json!({ "mastery": [1, 2, 3] })).is_err());
        assert!(parse_mastery(&serde_json::json!({ "mastery": [51, 0] })).is_err());
        assert!(parse_mastery(&serde_json::json!({ "mastery": [1.5, 2] })).is_err());
        assert_eq!(parse_mastery(&serde_json::json!({})).unwrap(), [50, 50]);
    }

    #[test]
    fn parse_attributes_validates_shape_and_budget() {
        assert_eq!(
            parse_attributes(&serde_json::json!({ "attributes": [109, 0, 0] })).unwrap(),
            [109, 0, 0]
        );
        assert!(parse_attributes(&serde_json::json!({ "attributes": [1, 2] })).is_err());
        assert!(parse_attributes(&serde_json::json!({ "attributes": [1, 2, 3, 4] })).is_err());
        assert!(parse_attributes(&serde_json::json!({ "attributes": [-1, 0, 0] })).is_err());
        assert!(parse_attributes(&serde_json::json!({ "attributes": [1.5, 0, 0] })).is_err());
        // 110 > 109 points at level 100.
        assert!(parse_attributes(&serde_json::json!({ "attributes": [110, 0, 0] })).is_err());
        assert_eq!(parse_attributes(&serde_json::json!({})).unwrap(), [0, 0, 0]);
    }

    #[test]
    pub(crate) fn make_target_validates_ranges() {
        let t = make_target([0.0; 10], 0.0, 0.0, 0.0, false).unwrap();
        assert_eq!(t.da, 0.0);
        assert_eq!(t.armor, 0.0);
        assert_eq!(t.absorption, 0.0);
        assert!(make_target([0.0; 10], -1.0, 0.0, 0.0, false).is_err());
        assert!(make_target([0.0; 10], 0.0, -5.0, 0.0, false).is_err());
        assert!(make_target([0.0; 10], 0.0, 0.0, 101.0, false).is_err());
        assert!(make_target([0.0; 10], f32::NAN, 0.0, 0.0, false).is_err());
        assert!(make_target([0.0; 10], 0.0, f32::INFINITY, 0.0, false).is_err());
        assert!(make_target([0.0; 10], 0.0, 0.0, 70.0, false).is_ok());
    }

    #[test]
    fn optional_target_number_is_strict_but_defaults_to_zero() {
        assert_eq!(
            optional_f32(&serde_json::json!({}), "enemy_da").unwrap(),
            0.0
        );
        assert_eq!(
            optional_f32(&serde_json::json!({ "enemy_da": 1234 }), "enemy_da").unwrap(),
            1234.0
        );
        assert!(optional_f32(&serde_json::json!({ "enemy_da": "high" }), "enemy_da").is_err());
    }

    #[test]
    fn weapon_swap_spec_marker_is_explicit_and_enforced() {
        // Absent marker = single set = no secondary set.
        assert!(!secondary_set_present(&serde_json::json!({})));
        // The marker the search emits: single.
        assert!(!secondary_set_present(
            &serde_json::json!({ "weapon_swap": "single" })
        ));
        assert!(!secondary_set_present(
            &serde_json::json!({ "weapon_swap": "SINGLE" })
        ));
        // Any other value declares a secondary set.
        assert!(secondary_set_present(
            &serde_json::json!({ "weapon_swap": "dual" })
        ));
        // A secondary_gear block also declares one.
        assert!(secondary_set_present(
            &serde_json::json!({ "secondary_gear": {} })
        ));
        assert!(secondary_set_present(
            &serde_json::json!({ "weapon_swap": "dual", "gear": {} })
        ));
    }

    #[test]
    fn search_saved_spec_carries_the_single_set_marker() {
        let spec = search_spec_for_test();
        assert_eq!(
            spec.get("weapon_swap").and_then(|v| v.as_str()),
            Some("single")
        );
        assert!(!secondary_set_present(&spec));
    }

    /// Real-data test (skipped when the game is not installed): the exact
    /// skill allocator, run on the checked-in acceptance Sorcerer fixture
    /// (gear + devotions fixed), must not regress the fixture's own
    /// allocation — and in practice stacks the % damage engine instead of
    /// the fixture's mid-rank dips.
    #[test]
    fn allocator_improves_on_acceptance_fixture_with_real_data_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        if !game_dir.join("database/database.arz").is_file() {
            return;
        }
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
        let spec: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();

        let LoadedModel {
            store,
            mut vocab,
            mut trees,
            items,
            devotions,
        } = load_model(&game_dir).unwrap();
        let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
        let (fixture_build, main_skill, target, _cfg) =
            parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions).unwrap();
        let main_skill =
            main_skill.unwrap_or_else(|| "records/skills/playerclass02/grenado1.dbr".to_string());
        let mut evaluator = gd_evaluator::build::Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        let constraints = gd_evaluator::quality::BuildConstraints::ultimate();
        let mut constraints = constraints;
        constraints.min_resists = [0.0; gd_model::damage::N_TYPES];

        let cfg = gd_model::charsheet::CharConfig::from_allocations(
            100,
            fixture_build.attributes,
            fixture_build.mastery,
        );
        let fixture_result =
            evaluator.evaluate_target(&fixture_build, Some(&main_skill), &target, &cfg);
        assert!(
            fixture_result.dps > 0.0,
            "fixture must evaluate to positive DPS"
        );

        let allocator = gd_search::allocator::SkillAllocator::new(
            &evaluator,
            &constraints,
            gd_search::search::Objective::Dps,
            gd_search::search::Baseline::default(),
            target,
            Some(main_skill.as_str()),
            100,
            gd_model::charsheet::skill_points_total(100),
            7,
            fixture_build.classes,
        );
        let mut evals = 0u64;
        let allocated = allocator.allocate(
            &fixture_build,
            &mut evals,
            std::time::Instant::now() + std::time::Duration::from_secs(120),
        );
        let spent: u32 = u32::from(allocated.mastery[0])
            + u32::from(allocated.mastery[1])
            + allocated
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        assert_eq!(spent, gd_model::charsheet::skill_points_total(100));
        let cfg = gd_model::charsheet::CharConfig::from_allocations(
            100,
            allocated.attributes,
            allocated.mastery,
        );
        let allocated_result =
            evaluator.evaluate_target(&allocated, Some(&main_skill), &target, &cfg);
        let report = constraints.evaluate(&allocated_result);
        assert!(
            report.feasible || report.violation_count <= 1,
            "the allocated build must not regress constraints: {report:?}"
        );
        // The charge-cycle rate and sheet mode mean that the fixture's own
        // allocation is no longer the raw-DPS
        // optimum, so the lock is the allocator's OBJECTIVE improvement —
        // the found allocation must rank above the fixture's own (the rank
        // folds the complexity waste) without collapsing the dps.
        // The allocator's objective: dps x (1 - 0.5 x (overcap + complexity
        // waste)) — the same formula the search ranks by.
        let objective = |r: &gd_evaluator::build::BuildResult| {
            let report = constraints.evaluate(r);
            r.dps_total() * (1.0 - 0.5 * (report.overcap_waste + report.complexity_waste)).max(0.05)
        };
        assert!(
            objective(&allocated_result) > objective(&fixture_result),
            "allocator objective {:.0} must beat the fixture's {:.0}",
            objective(&allocated_result),
            objective(&fixture_result)
        );
        assert!(
            allocated_result.dps >= fixture_result.dps * 0.8,
            "allocator DPS {:.0} must not collapse against the fixture's {:.0}",
            allocated_result.dps,
            fixture_result.dps
        );
    }

    /// The shared-term live-data test imports the checked-in save and evaluates
    /// Grenado with imported rolls. It pins the charge count, charge-cycle
    /// identity, sheet formula, and sheet values (125,914 DPS and 95,167 per
    /// hit). The captured tooltip mean is 121,646.5, and its 160,642 sheet
    /// line is a separate game anchor. The resulting -21.8% difference remains
    /// an explicit flat/composition residual, not a widened output tolerance.
    #[test]
    fn imported_sorc_fixture_shared_terms_match_the_game_anchors_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        let save = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/import/sorcerer_v11_fixture.gdc");
        let tmp = std::env::temp_dir().join("gdmm-m22-dps-calibration-spec.json");
        import_save(&game_dir, &save, Some(&tmp), Some("grenado")).unwrap();
        let spec: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&tmp).unwrap()).unwrap();
        let _ = std::fs::remove_file(&tmp);

        let LoadedModel {
            store,
            mut vocab,
            mut trees,
            items,
            devotions,
        } = load_model(&game_dir).unwrap();
        let data_fingerprint = gd_evaluator::hashes::hash_str(0, &store.provenance.fingerprint());
        let (build, main_skill, target, cfg) =
            parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions).unwrap();
        let main_skill = main_skill.expect("import_save set the grenado main skill");
        let mut evaluator = gd_evaluator::build::Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Imported,
            imported_slot_rolls: Default::default(),
            data_fingerprint,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        attach_imported_rolls(&mut evaluator, &build, &items, &vocab).unwrap();
        let result = evaluator.evaluate_target(&build, Some(&main_skill), &target, &cfg);

        // The game tooltip: "3 Charges", recharge displayed 1.2 s.
        assert!(
            (result.charges - 3.0).abs() < 0.01,
            "charge count {} must match the tooltip's 3",
            result.charges
        );
        // Structural charge-cycle identity: rate = 3/(3 x a + 1.2) with a =
        // the default cast animation (19/30 s) scaled by cast speed — the
        // engine's cast-rate math, no fitted constants.
        let a = 19.0 / 30.0 * 100.0 / result.sheet.cast_speed_pct.max(1.0);
        let expected_rate =
            gd_evaluator::build::charge_cycle_rate(3.0, a, result.main_skill_cooldown);
        assert!(
            (result.rate - expected_rate).abs() < 1e-5,
            "rate {:.5} must equal the charge-cycle identity {:.5}",
            result.rate,
            expected_rate
        );
        // Sheet mode: per-hit x rate, no crit, no enemy mitigation.
        assert!(
            (result.sheet_dps - result.sheet_per_hit * result.rate).abs() < 1.0,
            "sheet dps {} must be per-hit {} x rate {}",
            result.sheet_dps,
            result.sheet_per_hit,
            result.rate
        );
        // These constants pin the deterministic imported-data output. The
        // command prints these values rounded to display units.
        const EXPECTED_SHEET_DPS: f32 = 125_914.0;
        const EXPECTED_SHEET_PER_HIT: f32 = 95_167.0;
        assert!(
            (result.sheet_dps - EXPECTED_SHEET_DPS).abs() < 1.0,
            "sheet dps {:.3} must match the reference value {:.0}",
            result.sheet_dps,
            EXPECTED_SHEET_DPS
        );
        assert!(
            (result.sheet_per_hit - EXPECTED_SHEET_PER_HIT).abs() < 1.0,
            "sheet per-hit {:.3} must match the reference value {:.0}",
            result.sheet_per_hit,
            EXPECTED_SHEET_PER_HIT
        );

        // Keep the game comparison visible. The current value is about 21.8%
        // below the captured tooltip mean; this is the documented
        // flat/composition residual, not a tolerance for an unknown value.
        const GAME_TOOLTIP_MEAN: f32 = 121_646.5;
        let ratio = result.sheet_per_hit / GAME_TOOLTIP_MEAN;
        assert!(
            (0.781..=0.784).contains(&ratio),
            "sheet per-hit {:.0} is {:.1}% of the game tooltip mean {:.1}; \
             the unexplained flat/composition residual must remain explicit",
            result.sheet_per_hit,
            ratio * 100.0,
            GAME_TOOLTIP_MEAN
        );
        // The energy identity survives the data-driven charge classification:
        // 40 = 100 / 2.5 per use.
        assert!((result.energy_cost_per_use - 40.0).abs() < 0.01);
    }

    /// allocator surface on installed data (skipped when the game is
    /// absent): the exact skill allocator ranks every move by the
    /// evaluator's exact charge semantics. Rank 1 is reachable by hard
    /// points (0 -> 1 adds the second charge); rank 15 is reachable only at
    /// the effective level (Ulzuin's hard cap is 10, so the third charge
    /// needs +5 gear skill bonus, exactly like the reference fixture
    /// 10 + 5 = 15). The allocator must invest the rank-1 breakpoint from a
    /// 1-point budget, and must push Ulzuin to its hard cap when +5 gear
    /// makes the last point cross effective rank 15.
    #[test]
    fn allocator_sees_the_ulzuin_charge_breakpoints_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        if !game_dir.join("database/database.arz").is_file() {
            return;
        }
        let LoadedModel {
            store: _,
            vocab,
            trees,
            mut items,
            devotions,
        } = load_model(&game_dir).unwrap();
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let ulzuin = "records/skills/playerclass02/passive2.dbr";
        // +5 Ulzuin's Chosen on the head slot: effective rank 15 = 10 hard
        // 5 gear, the reference fixture configuration.
        let gear_head = "p0a-ulzuin-head";
        {
            let helm = gd_model::items::Item {
                id: 0,
                path: gear_head.to_string(),
                type_name: "ArmorProtective_Head".to_string(),
                name: gear_head.to_string(),
                slot: gd_model::items::Slot::Head,
                level: 100,
                attribute_scale: 0.0,
                classification: gd_model::items::Classification::Magical,
                stats: Vec::new(),
                conversions: Vec::new(),
                skill_bonuses: vec![(ulzuin.to_string(), 5)],
                mastery_bonuses: Vec::new(),
                skill_modifiers: Vec::new(),
                pet_bonus: Vec::new(),
                pierce_ratio: 0.0,
                augment_slots: Vec::new(),
                links: Vec::new(),
                granted_skills: Vec::new(),
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                jitter: 0.0,
                reqs: [0; 4],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                block_recovery_seconds: 0.0,
                dual_wield_melee: false,
                dual_wield_ranged: false,
                two_hand: false,
            };
            items.by_path.insert(gear_head.to_string(), 0);
            items.items.insert(0, helm);
        }
        let mut evaluator = gd_evaluator::build::Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        let target = gd_model::damage::TargetProfile::default();
        let cfg = gd_model::charsheet::CharConfig::from_allocations(100, [0; 3], [50, 50]);

        let build = |ulzuin_pts: u8, with_gear: bool| -> gd_model::build_spec::Build {
            let mut b = gd_model::build_spec::Build {
                level: 100,
                classes: [2, 5],
                mastery: [50, 50],
                main_skill: Some(grenado.to_string()),
                ..Default::default()
            };
            b.skills.points.insert(grenado.to_string(), 16);
            if ulzuin_pts > 0 {
                b.skills.points.insert(ulzuin.to_string(), ulzuin_pts);
            }
            if with_gear {
                b.gear
                    .items
                    .insert(gd_model::items::Slot::Head, gear_head.to_string());
            }
            b
        };
        let dps = |b: &gd_model::build_spec::Build| {
            evaluator
                .evaluate_target(b, Some(grenado), &target, &cfg)
                .dps
        };
        let rate = |b: &gd_model::build_spec::Build| {
            evaluator
                .evaluate_target(b, Some(grenado), &target, &cfg)
                .rate
        };
        // The evaluator marginals the allocator ranks on. The charge count
        // has a unique fingerprint: the sustained rate. Without gear the
        // rank-0 -> 1 jump adds the second charge (rate 0.4 -> 0.5310,
        // +33%); with +5 gear the hard 9 -> 10 jump crosses effective
        // rank 15 and adds the third (rate 0.5310 -> 0.6818, +28%). The
        // flat 1..14 band keeps one rate, so the mid-band per-rank rate
        // marginals are zero.
        let rate_ratio =
            |a: u8, b: u8, with_gear: bool| rate(&build(b, with_gear)) / rate(&build(a, with_gear));
        assert!(
            rate_ratio(0, 1, false) > 1.2,
            "rank-1 charge jump must raise the rate: {:.3}",
            rate_ratio(0, 1, false)
        );
        assert!(
            (rate_ratio(1, 2, false) - 1.0).abs() < 1e-4
                && (rate_ratio(2, 9, false) - 1.0).abs() < 1e-4,
            "the 1..14 band must keep one rate"
        );
        assert!(
            rate_ratio(9, 10, true) > 1.2,
            "effective rank-15 jump must raise the rate: {:.3}",
            rate_ratio(9, 10, true)
        );
        assert!(
            (rate_ratio(1, 2, true) - 1.0).abs() < 1e-4
                && (rate_ratio(2, 9, true) - 1.0).abs() < 1e-4,
            "the effective 1..14 band must keep one rate"
        );
        // And the dps marginals: each charge jump is a large discrete
        // marginal change, at least 1.5x the largest mid-band increment.
        let margin = |a: u8, b: u8, with_gear: bool| {
            (dps(&build(b, with_gear)) - dps(&build(a, with_gear))).abs()
        };
        let no_gear_break = margin(0, 1, false);
        let no_gear_mid = (1..=13u8)
            .map(|k| margin(k, k + 1, false))
            .fold(0.0f32, f32::max);
        assert!(
            no_gear_break > 1.5 * no_gear_mid,
            "rank-1 charge dps jump must dominate: {no_gear_break:.1} vs mid {no_gear_mid:.1}"
        );
        let gear_break = margin(9, 10, true);
        let gear_mid = (0..=8u8)
            .map(|k| margin(k, k + 1, true))
            .fold(0.0f32, f32::max);
        assert!(
            gear_break > 1.5 * gear_mid,
            "effective rank-15 dps jump must dominate: {gear_break:.1} vs mid {gear_mid:.1}"
        );

        // Naked builds carry no gear resists; rank purely on the dps
        // objective (same relaxation as the acceptance allocator test).
        let constraints = gd_evaluator::quality::BuildConstraints::ultimate();
        let mut constraints = constraints;
        constraints.min_resists = [0.0; gd_model::damage::N_TYPES];

        let run_allocator =
            |start: &gd_model::build_spec::Build, budget: u32| -> gd_model::build_spec::Build {
                let allocator = gd_search::allocator::SkillAllocator::new(
                    &evaluator,
                    &constraints,
                    gd_search::search::Objective::Dps,
                    gd_search::search::Baseline::default(),
                    target,
                    Some(grenado),
                    100,
                    budget,
                    7,
                    [2, 5],
                );
                let mut evals = 0u64;
                allocator.allocate(
                    start,
                    &mut evals,
                    std::time::Instant::now() + std::time::Duration::from_secs(60),
                )
            };

        // Rank-1 end-to-end: with Grenado 16 and its modifiers at their
        // caps (41 points) the second charge is the best single remaining
        // point (+33% rate on the whole hit); every alternative first point
        // adds far less. The allocator must spend its point on Ulzuin.
        let hi = "records/skills/playerclass02/grenado2.dbr";
        let sb = "records/skills/playerclass02/grenado3.dbr";
        let transmuter = "records/skills/playerclass02/grenado1b.dbr";
        let mut capped = build(0, false);
        capped.skills.points.insert(hi.to_string(), 12);
        capped.skills.points.insert(sb.to_string(), 12);
        capped.skills.points.insert(transmuter.to_string(), 1);
        let allocated = run_allocator(&capped, 42);
        let ulzuin_rank = allocated.skills.points.get(ulzuin).copied().unwrap_or(0);
        assert!(
            ulzuin_rank >= 1,
            "allocator must take the rank-1 charge breakpoint with its single point, got Ulzuin {ulzuin_rank}"
        );
        let alloc_dps = dps(&allocated);
        let mut near_opt = capped.clone();
        near_opt.skills.points.insert(ulzuin.to_string(), 1);
        assert!(
            alloc_dps >= dps(&near_opt) * 0.95,
            "allocator {alloc_dps:.1} must be near the Ulzuin-1 state {:.1}",
            dps(&near_opt)
        );
    }

    /// Real-data probe: the score-path proc credit must fire on the
    /// reference Sorcerer fixture (Crossfire/Salvo/Duelist attack-trigger stars)
    /// through `score_target`, and the OFF toggle must return the exact
    /// pre-credit number (the score cache keys on the flag, so the pair is
    /// computed fresh both ways). Skipped unless GDMM_REAL_TEST=1 and the
    /// game is present, mirroring the other real-data tests.
    #[test]
    fn score_path_proc_credit_fires_and_toggles_bit_for_bit_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let Some(dir) = std::env::var_os("HOME").map(|home| {
            std::path::PathBuf::from(home).join(
                "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
            )
        }).filter(|d| d.join("database/database.arz").is_file()) else {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        };
        let spec_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&spec_path).unwrap()).unwrap();
        let store = gd_model::store::load_model_store(&dir).unwrap();
        let mut vocab = gd_model::vocab::StatVocab::new();
        let mut trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let (build, _main, target, char_cfg) =
            parse_build_spec(&raw, &store, &mut vocab, &mut trees, &items, &devotions).unwrap();
        let ev = new_evaluator(&trees, &items, &vocab, &devotions);
        // The score path's pre-folded base (character + gear + sets +
        // skills + devotions), as the beam search feeds it.
        let mut base = vec![0.0f32; ev.vocab.len()];
        let mut min_only = vec![0.0f32; ev.vocab.len()];
        gd_model::charsheet::fold_character(&mut base, ev.vocab, &char_cfg);
        ev.fold_gear(&mut base, &mut min_only, &build);
        ev.fold_sets(&mut base, &mut min_only, &build);
        ev.fold_skills_scoped(&mut base, &mut min_only, &build);
        ev.fold_devotions(&mut base, &mut min_only, &build);
        let on = ev.score_target(&base, &min_only, &build, &target, &[]);
        ev.cache.set_proc_credit_enabled(false);
        let off = ev.score_target(&base, &min_only, &build, &target, &[]);
        assert!(
            on.dps > off.dps,
            "credit must add on the proc-heavy owner build (on {}, off {})",
            on.dps,
            off.dps
        );
        assert!(
            on.dps - off.dps > 1.0,
            "credit delta implausibly small: {}",
            on.dps - off.dps
        );
        println!(
            "score-path dps: credit ON {:.2}, OFF {:.2} (delta +{:.2})",
            on.dps,
            off.dps,
            on.dps - off.dps
        );
    }

    /// The spec shape `search --save` writes (build-independent fields), so
    /// the marker emission stays covered without a full search run.
    fn search_spec_for_test() -> serde_json::Value {
        serde_json::json!({
            "classes": [2, 5],
            "mastery": [50, 50],
            "attributes": [109, 0, 0],
            "skills": {},
            "devotions": [],
            "devotion_stars": [],
            "devotion_points_spent": 0,
            "gear": {},
            "main_skill": "records/skills/playerclass02/grenado1.dbr",
            "weapon_swap": "single",
            "enemy_resists": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            "enemy_da": 0.0,
            "enemy_armor": 0.0,
            "enemy_absorption": 0.0,
        })
    }

    /// Real-data tests over the checked-in fixtures (skipped unless
    /// GDMM_REAL_TEST=1 and the game is present), mirroring the smoke
    /// test's gating: the acceptance fixture's devotion layout must have a
    /// prefix-legal construction sequence, and the A -> B respec fixture
    /// must emit a legal edit sequence hitting B exactly.
    mod real_devpath {
        use super::*;
        use gd_model::devotions::{DevotionRules, build_devotion_db};
        use gd_model::devpath::{DevPathEdit, DevPathPlan, construct, respec};

        fn game_dir() -> Option<std::path::PathBuf> {
            let home = std::env::var_os("HOME")?;
            let dir = std::path::PathBuf::from(home).join(
                "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
            );
            dir.join("database/database.arz").is_file().then_some(dir)
        }

        fn fixture_path(rel: &str) -> std::path::PathBuf {
            let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            manifest.join("../../fixtures").join(rel)
        }

        /// Walk a plan through DevotionRules legality: every prefix legal,
        /// ends exactly on the target.
        fn walk_plan(
            rules: &DevotionRules<'_>,
            plan: &DevPathPlan,
            from: &[String],
            to: &[String],
        ) {
            let mut state: Vec<String> = from.to_vec();
            for edit in &plan.edits {
                match edit {
                    DevPathEdit::Add(p) => {
                        let pos = state.binary_search(p).unwrap_err();
                        state.insert(pos, p.clone());
                    }
                    DevPathEdit::Remove(p) => {
                        let pos = state.binary_search(p).unwrap();
                        state.remove(pos);
                    }
                }
                assert!(rules.legal(&state), "every prefix must be legal");
            }
            assert_eq!(state, to, "the sequence must hit the target exactly");
        }

        #[test]
        fn acceptance_fixture_layout_has_a_prefix_legal_construction_live_data() {
            if std::env::var("GDMM_REAL_TEST").is_err() {
                return;
            }
            let Some(dir) = game_dir() else {
                eprintln!("SKIP: Grim Dawn not found under CrossOver");
                return;
            };
            let store = gd_model::store::load_model_store(&dir).unwrap();
            let mut vocab = gd_model::vocab::StatVocab::new();
            let _trees = gd_model::skills::class_trees(&store, &mut vocab);
            let _items = gd_model::items::build_item_db(&store, &mut vocab);
            let devotions = build_devotion_db(&store, &mut vocab);
            let rules = DevotionRules::new(
                &devotions.constellations,
                &devotions.affinity,
                &devotions.names,
            );
            let spec: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(fixture_path("acceptance/sorcerer_ZP4m7YGZ.json"))
                    .unwrap(),
            )
            .unwrap();
            // The acceptance spec is a star-level selection whose Ultos
            // constellation is partial in the loaded data; the layout is
            // defined by the whole-constellation fixture A. Build the target
            // from fixture A so the test exercises the CLI's real path.
            let spec_a: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(fixture_path("devotion-layout-A.json")).unwrap(),
            )
            .unwrap();
            let target = layout_from_spec(&spec_a, &devotions).expect("layout A parses");
            let _ = &spec;
            eprintln!(
                "acceptance fixture layout (from A): {} constellations ({} stars)",
                target.len(),
                target
                    .iter()
                    .map(|p| devotions.constellations[p].len())
                    .sum::<usize>()
            );
            assert!(
                rules.legal(&target),
                "the layout must be legal: {:?}",
                rules.violations(&target)
            );
            let order = construct(&rules, &[], &target)
                .unwrap_or_else(|f| panic!("layout must construct: {f:?}"));
            let plan = DevPathPlan {
                edits: order.into_iter().map(DevPathEdit::Add).collect(),
            };
            walk_plan(&rules, &plan, &[], &target);
        }

        #[test]
        fn unreachable_fixture_layout_reports_blocking_affinity_live_data() {
            if std::env::var("GDMM_REAL_TEST").is_err() {
                return;
            }
            let Some(dir) = game_dir() else {
                eprintln!("SKIP: Grim Dawn not found under CrossOver");
                return;
            };
            let store = gd_model::store::load_model_store(&dir).unwrap();
            let mut vocab = gd_model::vocab::StatVocab::new();
            let _trees = gd_model::skills::class_trees(&store, &mut vocab);
            let _items = gd_model::items::build_item_db(&store, &mut vocab);
            let devotions = build_devotion_db(&store, &mut vocab);
            let rules = DevotionRules::new(
                &devotions.constellations,
                &devotions.affinity,
                &devotions.names,
            );
            let read = |rel: &str| -> serde_json::Value {
                serde_json::from_str(&std::fs::read_to_string(fixture_path(rel)).unwrap()).unwrap()
            };
            let target = layout_from_spec(&read("devotion-layout-unreachable.json"), &devotions)
                .expect("unreachable fixture parses");
            // The fixture is a legal final layout (Shieldmaiden + Ulo Keeper
            // of the Waters: each needs Order 4 + Primordial 6 and grants
            // Order 2 + Primordial 3 — the pool of the pair meets both, but
            // neither can be completed first).
            assert!(
                rules.legal(&target),
                "the mutual-dependence pair must be a legal final layout: {:?}",
                rules.violations(&target)
            );
            match gd_model::devpath::construct(&rules, &[], &target) {
                Err(gd_model::devpath::DevPathFailure::Unreachable(blockers)) => {
                    assert!(!blockers.is_empty(), "blockers must be reported");
                    for b in &blockers {
                        eprintln!(
                            "blocker: {} needs {:.0} {}, pool gives {:.0}",
                            b.constellation,
                            b.required,
                            gd_model::devotions::AFFINITY_NAMES[b.color],
                            b.available
                        );
                    }
                }
                other => panic!("mutual dependence must be unreachable, got {other:?}"),
            }
        }

        #[test]
        fn fixture_layout_b_respecs_from_layout_a_with_shared_stars_live_data() {
            if std::env::var("GDMM_REAL_TEST").is_err() {
                return;
            }
            let Some(dir) = game_dir() else {
                eprintln!("SKIP: Grim Dawn not found under CrossOver");
                return;
            };
            let store = gd_model::store::load_model_store(&dir).unwrap();
            let mut vocab = gd_model::vocab::StatVocab::new();
            let _trees = gd_model::skills::class_trees(&store, &mut vocab);
            let _items = gd_model::items::build_item_db(&store, &mut vocab);
            let devotions = build_devotion_db(&store, &mut vocab);
            let rules = DevotionRules::new(
                &devotions.constellations,
                &devotions.affinity,
                &devotions.names,
            );
            let read = |rel: &str| -> serde_json::Value {
                serde_json::from_str(&std::fs::read_to_string(fixture_path(rel)).unwrap()).unwrap()
            };
            let a = layout_from_spec(&read("devotion-layout-A.json"), &devotions)
                .expect("layout A parses");
            let b = layout_from_spec(&read("devotion-layout-B.json"), &devotions)
                .expect("layout B parses");
            eprintln!("layout A: {} constellations", a.len());
            eprintln!("layout B: {} constellations", b.len());
            assert!(
                rules.legal(&a),
                "layout A must be legal: {:?}",
                rules.violations(&a)
            );
            assert!(
                rules.legal(&b),
                "layout B must be legal: {:?}",
                rules.violations(&b)
            );
            assert!(
                a.iter().any(|p| b.contains(p)),
                "the respec fixture must share stars between A and B"
            );
            let plan = respec(&rules, &a, &b)
                .unwrap_or_else(|f| panic!("A -> B respec must exist: {f:?}"));
            eprintln!(
                "A -> B: {} edits ({} removals, {} additions)",
                plan.edits.len(),
                plan.edits
                    .iter()
                    .filter(|e| matches!(e, DevPathEdit::Remove(_)))
                    .count(),
                plan.edits
                    .iter()
                    .filter(|e| matches!(e, DevPathEdit::Add(_)))
                    .count()
            );
            walk_plan(&rules, &plan, &a, &b);
        }
    }

    /// Every archetype fixture's locked rows from one model, as Debug
    /// strings, in fixture order. Used to prove a cached store evaluates
    /// every fixture identically to a fresh parse.
    fn archetype_rows(model: &mut LoadedModel) -> anyhow::Result<Vec<String>> {
        let fixtures_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/archetypes");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&fixtures_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        let mut rows = Vec::new();
        for file in &files {
            let fixture = crate::archetypes::load_fixture(file)?;
            for row in crate::archetypes::evaluate_fixture_with_model(model, &fixture)? {
                rows.push(format!("{row:?}"));
            }
        }
        Ok(rows)
    }

    /// Real-data test (skipped when the game is not installed): a store
    /// served from the on-disk cache is behaviorally identical to a fresh
    /// parse — full store equality, identical provenance and record counts,
    /// identical unknown-field audit (the classification that gates the
    /// dev-mode audit and the coverage report), an identical acceptance
    /// fixture evaluation, and an identical archetype table.

    #[test]
    fn cached_store_load_matches_fresh_parse_on_real_data_live_data() {
        let Some(game_dir) = default_game_dir() else {
            return;
        };
        if !game_dir.join("database/database.arz").is_file() {
            return;
        }
        let cache_dir =
            std::env::temp_dir().join(format!("gdmm-cache-identity-{}", std::process::id()));
        std::fs::remove_dir_all(&cache_dir).ok();
        let cache = gd_model::store_cache::CacheConfig {
            dir: Some(cache_dir.clone()),
            enabled: true,
        };

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
        let spec: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();

        // Phase 1: fresh parse (cache miss), capture every observable.
        let (fresh_store, acceptance_fresh, audit_fresh, archetypes_fresh) = {
            let mut model = load_model_with_cache(&game_dir, &cache).expect("fresh model loads");
            let (build, main_skill, target, char_cfg) = parse_build_spec(
                &spec,
                &model.store,
                &mut model.vocab,
                &mut model.trees,
                &model.items,
                &model.devotions,
            )
            .expect("acceptance fixture parses");
            let mut ev = new_evaluator(&model.trees, &model.items, &model.vocab, &model.devotions);
            ev.data_fingerprint =
                gd_evaluator::hashes::hash_str(0, &model.store.provenance.fingerprint());
            let acceptance = ev.evaluate_target(&build, main_skill.as_deref(), &target, &char_cfg);
            let audit = gd_model::audit::audit_fields(&model.store);
            let archetypes = archetype_rows(&mut model).expect("archetype rows evaluate");
            (
                model.store,
                format!("{acceptance:?}"),
                format!("{audit:?}"),
                archetypes,
            )
        };
        assert!(
            std::fs::read_dir(&cache_dir)
                .expect("cache dir exists")
                .next()
                .is_some(),
            "the fresh parse must have written a cache file"
        );

        // Phase 2: cached load (cache hit) — every observable must match.
        let mut model = load_model_with_cache(&game_dir, &cache).expect("cached model loads");
        assert_eq!(
            model.store, fresh_store,
            "cached store differs from a fresh parse"
        );
        assert_eq!(
            model.store.provenance, fresh_store.provenance,
            "cached provenance differs from a fresh parse"
        );
        let audit = gd_model::audit::audit_fields(&model.store);
        assert_eq!(
            format!("{audit:?}"),
            audit_fresh,
            "field classification (dev-mode audit / coverage input) must not change when the store comes from the cache"
        );
        let (build, main_skill, target, char_cfg) = parse_build_spec(
            &spec,
            &model.store,
            &mut model.vocab,
            &mut model.trees,
            &model.items,
            &model.devotions,
        )
        .expect("acceptance fixture parses");
        let mut ev = new_evaluator(&model.trees, &model.items, &model.vocab, &model.devotions);
        ev.data_fingerprint =
            gd_evaluator::hashes::hash_str(0, &model.store.provenance.fingerprint());
        let acceptance = ev.evaluate_target(&build, main_skill.as_deref(), &target, &char_cfg);
        assert_eq!(
            format!("{acceptance:?}"),
            acceptance_fresh,
            "the acceptance fixture must evaluate identically from the cache"
        );
        let archetypes = archetype_rows(&mut model).expect("archetype rows evaluate");
        assert_eq!(
            archetypes, archetypes_fresh,
            "the archetype table must be identical when the store comes from the cache"
        );
        std::fs::remove_dir_all(&cache_dir).ok();
    }

    /// The search CLI parses the front/preset/epsilon/weight flags and
    /// rejects unknown preset and epsilon names.
    #[test]
    fn archive_flags_parse_and_validate() {
        for args in [
            vec![
                "gdmm",
                "search",
                "demo",
                "arcanist",
                "--skill",
                "grenado",
                "--front",
                "front.json",
            ],
            vec![
                "gdmm",
                "search",
                "demo",
                "arcanist",
                "--preset",
                "celestial-killer",
                "--front-step",
                "dps=1000,apm=5",
                "--balanced-weight",
                "survival=2",
            ],
            vec![
                "gdmm",
                "search",
                "demo",
                "arcanist",
                "--objective",
                "balanced",
                "--front",
                "front.json",
            ],
        ] {
            parse_cli(args).expect("archive flags parse");
        }
        // The objective names the archive presets accept.
        for name in gd_search::archive::Preset::ALL {
            assert!(gd_search::archive::Preset::parse(name).is_some());
        }
        // Unknown preset and epsilon dimension names are rejected.
        let cli = parse_cli(["gdmm", "search", "demo", "arcanist", "--preset", "bogus"]);
        assert!(
            cli.is_ok(),
            "the flag itself parses (the value is validated in search)"
        );
        assert!(gd_search::archive::Preset::parse("bogus").is_none());
        assert_eq!(
            gd_search::archive::ArchiveConfig::parse_overrides(&["bogus=2".to_string()])
                .expect("parse level accepts any name=value"),
            vec![("bogus".to_string(), 2.0)],
        );
        assert!(
            gd_search::archive::ArchiveConfig::default()
                .with_overrides(&[("bogus".to_string(), 2.0)])
                .is_err()
        );
    }

    #[test]
    fn hypervolume_dimensions_are_custom_ordered_and_fail_closed() {
        use gd_search::archive::Dimension;

        assert_eq!(
            parse_hv_dimensions("farm,dps,buttons").expect("custom dimensions"),
            vec![Dimension::Farm, Dimension::Dps, Dimension::Buttons]
        );
        assert!(parse_hv_dimensions("").is_err(), "empty list rejected");
        assert!(
            parse_hv_dimensions("dps,,clear").is_err(),
            "empty member rejected"
        );
        assert!(
            parse_hv_dimensions("dps,dps").is_err(),
            "duplicates rejected"
        );
        assert!(
            parse_hv_dimensions("dps,clear,survival,burst,energy").is_err(),
            "the exact-HV dimension cap is enforced"
        );
    }

    #[test]
    fn ordinary_search_frontier_axes_change_the_retained_selection() {
        use gd_search::archive::{
            ArchiveConfig, ArchiveEntry, ArchivePoint, FrontierMetric, ImprovementFront,
        };

        fn entry(hash: u64, point: ArchivePoint) -> ArchiveEntry {
            ArchiveEntry {
                hash,
                build: gd_model::build_spec::Build::default(),
                point,
            }
        }

        let cli = parse_cli([
            "gdmm",
            "search",
            "demo",
            "arcanist",
            "--axes",
            "dps:1,life:1",
        ])
        .unwrap();
        let Command::Search { axes, .. } = cli.cmd else {
            panic!("expected search command");
        };
        let schema = frontier_schema_from_args(&split_axes(axes.as_deref())).unwrap();
        assert_eq!(
            schema
                .axes()
                .iter()
                .map(|axis| axis.metric)
                .collect::<Vec<_>>(),
            vec![FrontierMetric::Dps, FrontierMetric::Life]
        );
        let baseline_raw = ArchivePoint::new([100.0, 0.0, 10.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        let candidate_raw = ArchivePoint::new([90.0, 0.0, 10.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        let selected_baseline = baseline_raw.with_projection(
            schema
                .project(
                    &baseline_raw,
                    gd_search::archive::FrontierMetrics {
                        life: Some(10.0),
                        ..Default::default()
                    },
                )
                .unwrap(),
        );
        let selected_candidate = candidate_raw.with_projection(
            schema
                .project(
                    &candidate_raw,
                    gd_search::archive::FrontierMetrics {
                        life: Some(20.0),
                        ..Default::default()
                    },
                )
                .unwrap(),
        );
        {
            let mut legacy =
                ImprovementFront::new(ArchiveConfig::default(), entry(1, baseline_raw));
            assert!(legacy.insert(entry(2, candidate_raw)).is_err());
            assert_eq!(legacy.entries().len(), 1);
        }
        let mut selected =
            ImprovementFront::new(ArchiveConfig::default(), entry(1, selected_baseline));
        selected.insert(entry(2, selected_candidate)).unwrap();
        assert_eq!(selected.entries().len(), 2);
    }

    /// The `gdmm front` render path — a file written by the model's
    /// serializer round-trips through the CLI's dimension-subset rendering
    /// (table and CSV).
    #[test]
    fn archive_command_renders_dimension_subset() {
        use gd_search::archive::{Archive, ArchiveConfig, ArchiveFile, ArchivePoint};

        let config = ArchiveConfig {
            epsilons: [10.0, 0.1, 10.0, 0.25, 0.1, 1.0, 10.0, 0.25],
        };
        let mut archive = Archive::new(config);
        for (i, values) in [
            [100.0, 0.1, 60.0, 1.2, 0.2, 2.0, 40.0, 0.5],
            [90.0, 0.2, 90.0, 1.5, 0.1, 3.0, 60.0, 0.5],
            [80.0, 0.3, 120.0, 2.0, 0.0, 4.0, 80.0, 0.5],
        ]
        .iter()
        .enumerate()
        {
            let _ = archive.insert_diagnosed_for_test(
                i as u64,
                Default::default(),
                ArchivePoint::new(*values),
            );
        }
        let target = gd_model::damage::TargetProfile::from_resists(&[0.0; 10]);
        let file = ArchiveFile::from_archive(&archive, &target, "test".to_string());
        let json = serde_json::to_string_pretty(&file).expect("serialize");
        let dir =
            std::env::temp_dir().join(format!("gdmm-archive-render-{}.json", std::process::id()));
        std::fs::write(&dir, &json).expect("write archive file");
        // The command's own read+parse+render path (main's Archive arm).
        let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&dir).unwrap())
            .expect("bad archive file");
        let parsed: ArchiveFile = serde_json::from_value(raw)
            .map_err(|e| anyhow::anyhow!("not a gdmm archive: {e}"))
            .expect("parse");
        let table = parsed
            .render_query_table(Some("dps,survival,clear"))
            .expect("dims");
        let header = table.lines().next().expect("header");
        for column in ["build", "hash", "dps", "survival", "clear"] {
            assert!(
                header.contains(column),
                "header {header:?} lacks {column:?}"
            );
        }
        assert!(table.contains("100.000") && table.contains("60.000") && table.contains("0.100"));
        assert_eq!(table.lines().count(), 4, "header + three builds");
        let csv = parsed
            .render_query_csv(Some("dps,survival,clear"))
            .expect("dims");
        assert!(csv.starts_with("build,hash,dps,survival,clear"));
        assert!(csv.lines().count() == 4, "header + three builds");
        // The default full-order render also parses.
        assert_eq!(parsed.dimensions(None).expect("dims").len(), 8);
        std::fs::remove_file(&dir).ok();
    }

    #[test]
    fn tradeoff_choices_use_distinct_frontier_cells() {
        use gd_search::archive::{
            ArchiveEntry, ArchivePoint, FrontierAxis, FrontierMetric, FrontierProjection,
            FrontierSchema,
        };

        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 10.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let entry = |hash, dps, survival| ArchiveEntry {
            hash,
            build: Default::default(),
            point: ArchivePoint::new([dps, 0.0, survival, 0.0, 0.0, 0.0, 0.0, 0.0])
                .with_projection(FrontierProjection {
                    schema,
                    values: [dps, survival, 0.0, 0.0],
                }),
        };
        let choices = select_tradeoff_choices(&[
            entry(1, 100.0, 10.0),
            entry(2, 105.0, 10.5),
            entry(3, 90.0, 20.0),
        ]);
        let cells: Vec<_> = choices
            .iter()
            .map(|(_, entry)| {
                let projection = entry.point.frontier.unwrap();
                projection.schema.cell(&projection)
            })
            .collect();
        assert_eq!(cells.len(), 2);
        assert_ne!(cells[0], cells[1]);
    }

    #[test]
    fn tradeoff_dps_floor_is_baseline_relative_and_uses_practical_projection() {
        use gd_search::archive::{
            ArchivePoint, FrontierAxis, FrontierMetric, FrontierProjection, FrontierSchema,
        };

        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::PracticalDps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let point = |practical_dps| {
            ArchivePoint::new([999.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]).with_projection(
                FrontierProjection {
                    schema,
                    values: [practical_dps, 1.0, 0.0, 0.0],
                },
            )
        };
        let baseline = point(80.0);
        assert_eq!(tradeoff_dps_floor(&baseline, Some(100.0)), Some(80.0));
        assert_eq!(tradeoff_dps_floor(&baseline, Some(90.0)), Some(72.0));
        assert_eq!(tradeoff_dps_floor(&baseline, None), None);
    }

    #[test]
    fn tradeoff_rejects_invalid_dps_floor_before_loading_data() {
        let error = run_tradeoff_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("components"),
            None,
            None,
            Some("practical"),
            &[],
            &[],
            None,
            &[],
            Some(100.1),
            None,
            false,
            None,
        )
        .expect_err("a DPS floor above 100 percent must be rejected");
        assert!(error.to_string().contains("finite and in 0-100"));
    }

    #[test]
    fn hypothetical_tradeoff_allows_mutable_gear_without_item_pool() {
        let run = run_tradeoff_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("ascended"),
            None,
            None,
            Some("practical"),
            &[],
            &[],
            None,
            &[],
            None,
            Some(5),
            false,
            None,
        )
        .expect("hypothetical mutable gear does not require an item pool");
        assert!(!run.front.entries().is_empty());
    }

    #[test]
    fn tradeoff_save_and_archive_keep_canonical_granular_selectors() {
        let dir = std::env::temp_dir().join(format!(
            "gdmm-tradeoff-selector-metadata-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("saved.json");
        let archive = dir.join("front.json");
        let run = run_tradeoff_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("base:Head,components"),
            Some(&save),
            Some(&archive),
            Some("practical"),
            &[],
            &[],
            None,
            &[],
            None,
            Some(5),
            false,
            None,
        )
        .unwrap();
        assert!(!run.front.entries().is_empty());
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
        let archive: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&archive).unwrap()).unwrap();
        let expected = serde_json::json!(["components", "base:Head"]);
        assert_eq!(saved["improve"]["selectors"], expected);
        assert_eq!(archive["product"]["constraints"]["selectors"], expected);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn owned_ascended_selector_requires_complete_source_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "gdmm-owned-ascended-selector-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = dir.join("pool.json");
        std::fs::write(
            &pool,
            "{\"source_db_sha256\":\"db\",\"items\":[{\"gdia_id\":7,\"base_record\":\"missing\"}]}\n",
        )
        .unwrap();
        let error = run_tradeoff_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("ascended:Head"),
            None,
            None,
            Some("practical"),
            &[],
            &[],
            None,
            &[],
            None,
            Some(5),
            false,
            Some(&pool),
        )
        .expect_err("owned Ascended search must reject incomplete source metadata");
        assert!(error.to_string().contains("complete source fingerprints"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn improve_rejects_portfolio_flags_in_single_objective_mode() {
        let dir = std::env::temp_dir().join(format!(
            "gdmm-improve-single-objective-flags-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let spec = dir.join("build.json");
        std::fs::write(&spec, serde_json::to_string(&tiny_spec()).unwrap()).unwrap();
        let error = improve(
            std::path::Path::new("/missing-game-dir"),
            &spec,
            1,
            1,
            None,
            None,
            None,
            None,
            &[],
            &[],
            false,
            true,
            Some("sustained-boss"),
            &[],
            None,
            None,
            None,
        )
        .expect_err("portfolio-only flags must be rejected");
        assert!(error.to_string().contains("require portfolio improve"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn tradeoff_rejects_baseline_that_misses_an_explicit_survival_floor() {
        let error = run_tradeoff_improve(
            tiny_spec(),
            tiny_loaded_model(false),
            1,
            1,
            Some("components"),
            None,
            None,
            Some("practical"),
            &[],
            &[],
            Some("sustained-boss"),
            &["sustained-boss=1000000000".to_string()],
            None,
            Some(5),
            false,
            None,
        )
        .expect_err("the baseline must satisfy the requested floor");
        assert!(
            error
                .to_string()
                .contains("baseline violates --survival-floor")
        );
    }

    #[test]
    fn archive_command_route_renders_improvement_file_table_and_csv() {
        use gd_search::archive::{
            ArchiveConfig, ArchiveEntry, ArchivePoint, FrontierAxis, FrontierMetric,
            FrontierMetrics, FrontierSchema, ImprovementFile, ImprovementFront,
        };

        let schema = FrontierSchema::new(vec![
            FrontierAxis::new(FrontierMetric::Dps, true, 1.0).unwrap(),
            FrontierAxis::new(FrontierMetric::Survival, true, 1.0).unwrap(),
        ])
        .unwrap();
        let baseline_raw = ArchivePoint::new([100.0, 0.0, 10.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let candidate_raw = ArchivePoint::new([120.0, 0.0, 15.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let baseline = baseline_raw.with_projection(
            schema
                .project(&baseline_raw, FrontierMetrics::default())
                .unwrap(),
        );
        let candidate = candidate_raw.with_projection(
            schema
                .project(&candidate_raw, FrontierMetrics::default())
                .unwrap(),
        );
        let mut front = ImprovementFront::new(
            ArchiveConfig::default(),
            ArchiveEntry {
                hash: 1,
                build: Default::default(),
                point: baseline,
            },
        );
        front
            .insert(ArchiveEntry {
                hash: 2,
                build: Default::default(),
                point: candidate,
            })
            .unwrap();
        let file = ImprovementFile::from_front(
            &front,
            &gd_model::damage::TargetProfile::default(),
            "test".to_string(),
            None,
            None,
            None,
        );
        let path = std::env::temp_dir().join(format!(
            "gdmm-improvement-route-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        let table = render_archive_command(&path, Some("survival,dps"), "table").unwrap();
        assert_eq!(
            table
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>(),
            [
                "build",
                "hash",
                "survival",
                "survival_delta",
                "survival_percent",
                "dps",
                "dps_delta",
                "dps_percent",
                "weighted_change_cost",
                "change_vector",
                "confidence",
                "explain"
            ]
        );
        assert!(table.contains("15.000") && table.contains("120.000"));
        let csv = render_archive_command(&path, Some("dps,survival"), "csv").unwrap();
        assert_eq!(
            csv.lines().next().unwrap(),
            "build,hash,dps,dps_delta,dps_percent,survival,survival_delta,survival_percent,weighted_change_cost,change_vector,confidence,explain"
        );
        assert_eq!(csv.lines().count(), 3);
        std::fs::remove_file(path).unwrap();
    }
}
