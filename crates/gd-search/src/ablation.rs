//! First-class ablation reports.
//!
//! `build_report` answers the three explainability questions for a fixed
//! build spec:
//!
//! 1. **Per-item ablation** — for every equipped slot: the DPS and survival
//!    change of removing the piece (and each of its affixes/components/
//!    augments individually), the constraints the piece repairs, the set
//!    bonuses it enables, the skill bonuses/modifiers it contributes, and the
//!    best alternative from the slot's searched candidate pool with the
//!    score difference vs the equipped item.
//! 2. **Per-skill marginals** — every allocated skill's per-point DPS
//!    marginal (with breakpoints where the per-level stat delta changes
//!    shape) and the mastery-bar steps that unlock allocated nodes.
//! 3. **Devotion ablation** — per constellation: granted stats, the affinity
//!    dependency chain (which dependents would break if it were removed,
//!    i.e. whether it is a temporary feeder), and the proc binding with its
//!    expected trigger rate (stream-derived under rotation).
//!
//! **Round-trip honesty** (the implementation real deliverable): every delta is
//! computed through the exact incremental path (`BuildDelta`) and every
//! modified build whose numbers the report prints is ALSO evaluated through
//! the full fold (`Evaluator::evaluate_target`). The two paths must agree
//! within f32 tolerance on every state; a disagreement is an evaluator bug
//! and is reported as an honesty violation, never papered over. The
//! fixture sweep runs this per slot/skill/constellation and fails on any
//! line.

use std::collections::HashMap;

use crate::search::{EvalOutcome, EvaluationStatus, RankKey, SearchEngine};
use gd_evaluator::build::{Build, BuildResult, Evaluator};
use gd_evaluator::delta::BuildDelta;
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet::CharConfig;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions::{AFFINITY_NAMES, DevotionRules, DevotionViolation};
use gd_model::items::{SLOTS, Slot, slot_index};
use gd_model::vocab::SparseStat;
use gd_rotation::RotationConfig;

/// Tolerance convention for the honesty check, matching the metamorphic
/// test: relative 1e-3 plus a small absolute floor.
pub fn close(a: f32, b: f32) -> bool {
    let tol = 1e-3 * a.abs().max(b.abs()).max(1.0) + 1e-2;
    (a - b).abs() <= tol
}

/// The survival scalar: geometric mean of life, DA, and effective armor
/// (armor x absorption), the same monotonic structure as the search's
/// survival ratio without a baseline.
pub fn survival_scalar(r: &BuildResult) -> f32 {
    let armor_eff = r.sheet.armor * (r.sheet.absorption / 100.0);
    (r.sheet.life * r.sheet.da * armor_eff).cbrt()
}

/// One evaluated ablation state: the result plus the honesty verdict against
/// the full fold.
pub struct VerifiedEval {
    pub result: BuildResult,
    /// True when the incremental evaluation agrees with the full path.
    pub honest: bool,
    /// The first disagreeing field when not honest.
    pub violation: Option<String>,
}

/// Evaluate a build through the exact incremental path (`BuildDelta`) and
/// verify it against the full fold. `delta` is the incremental state of the
/// build to evaluate; the full path re-folds the same build from scratch.
pub fn evaluate_verified(
    ev: &Evaluator,
    delta: &mut BuildDelta,
    main_skill: Option<&str>,
    target: &TargetProfile,
) -> VerifiedEval {
    let inc = delta.evaluate_target(main_skill, target);
    let build = delta.build().clone();
    let cfg = delta.cfg().clone();
    let full = ev.evaluate_target(&build, main_skill, target, &cfg);
    match first_disagreement(&inc, &full) {
        None => VerifiedEval {
            result: inc,
            honest: true,
            violation: None,
        },
        Some(field) => VerifiedEval {
            result: inc,
            honest: false,
            violation: Some(field),
        },
    }
}

/// The first field where two results disagree beyond tolerance.
pub fn first_disagreement(a: &BuildResult, b: &BuildResult) -> Option<String> {
    if !close(a.dps, b.dps) {
        return Some(format!("dps {} vs {}", a.dps, b.dps));
    }
    if !close(a.rate, b.rate) {
        return Some(format!("rate {} vs {}", a.rate, b.rate));
    }
    if !close(a.dot_dps, b.dot_dps) {
        return Some(format!("dot_dps {} vs {}", a.dot_dps, b.dot_dps));
    }
    if !close(a.ticks_per_sec, b.ticks_per_sec) {
        return Some(format!("ticks {} vs {}", a.ticks_per_sec, b.ticks_per_sec));
    }
    if !close(a.rata_damage, b.rata_damage) {
        return Some(format!("rata {} vs {}", a.rata_damage, b.rata_damage));
    }
    if !close(a.energy_cost_per_use, b.energy_cost_per_use) {
        return Some(format!(
            "energy_cost_per_use {} vs {}",
            a.energy_cost_per_use, b.energy_cost_per_use
        ));
    }
    if !close(a.energy_cost_per_sec, b.energy_cost_per_sec) {
        return Some(format!(
            "energy_cost_per_sec {} vs {}",
            a.energy_cost_per_sec, b.energy_cost_per_sec
        ));
    }
    if !close(a.energy_reserved, b.energy_reserved) {
        return Some(format!(
            "energy_reserved {} vs {}",
            a.energy_reserved, b.energy_reserved
        ));
    }
    if a.skill_points != b.skill_points {
        return Some(format!(
            "skill_points {} vs {}",
            a.skill_points, b.skill_points
        ));
    }
    if a.devotion_points != b.devotion_points {
        return Some(format!(
            "devotion_points {} vs {}",
            a.devotion_points, b.devotion_points
        ));
    }
    if a.pets.len() != b.pets.len() {
        return Some(format!("pets {} vs {}", a.pets.len(), b.pets.len()));
    }
    for (p, q) in a.pets.iter().zip(b.pets.iter()) {
        if !close(p.dps, q.dps) {
            return Some(format!("pet dps {} vs {}", p.dps, q.dps));
        }
    }
    let sa = &a.sheet;
    let sb = &b.sheet;
    for (field, x, y) in [
        ("life", sa.life, sb.life),
        ("da", sa.da, sb.da),
        ("oa", sa.oa, sb.oa),
        ("armor", sa.armor, sb.armor),
        ("absorption", sa.absorption, sb.absorption),
        ("energy", sa.energy, sb.energy),
    ] {
        if !close(x, y) {
            return Some(format!("{field} {x} vs {y}"));
        }
    }
    for t in 0..N_TYPES {
        if !close(sa.resists[t], sb.resists[t]) {
            return Some(format!(
                "resists[{}] {} vs {}",
                t, sa.resists[t], sb.resists[t]
            ));
        }
        if !close(a.dmg_breakdown[t], b.dmg_breakdown[t]) {
            return Some(format!(
                "dmg_breakdown[{}] {} vs {}",
                t, a.dmg_breakdown[t], b.dmg_breakdown[t]
            ));
        }
    }
    None
}

/// The report of one removed piece of a slot.
#[derive(Debug, Clone)]
pub struct PieceAblation {
    /// "item", "prefix", "suffix", "component", "augment", "relic bonus".
    pub label: String,
    /// Path of the removed piece.
    pub path: String,
    /// DPS of the build without the piece.
    pub removed_dps: f32,
    /// base_dps - removed_dps (positive: the piece helps damage).
    pub dps_delta: f32,
    /// dps_delta / base_dps, as a fraction.
    pub dps_frac: f32,
    /// Survival scalar delta (base - removed; positive: the piece helps
    /// survival).
    pub survival_delta: f32,
    /// Survival scalar of the build without the piece.
    pub removed_survival: f32,
    pub honesty_ok: bool,
}

/// One set a slot's item belongs to, with the tier the build currently
/// reaches and whether removing the piece breaks that tier.
#[derive(Debug, Clone)]
pub struct SetBonusInfo {
    pub set_path: String,
    pub set_name: String,
    /// Equipped piece count of the set in the full build.
    pub piece_count: u32,
    /// The active tier index (piece_count - 1).
    pub tier: u32,
    /// Whether the active tier carries a bonus.
    pub has_tier_bonus: bool,
    /// Other equipped members of the set.
    pub other_members: Vec<String>,
    /// Removing the piece drops the count below the active tier.
    pub broken_by_removal: bool,
}

/// One skill bonus the piece contributes (path, resolved name, bonus levels).
#[derive(Debug, Clone)]
pub struct SkillBonusInfo {
    pub skill_path: String,
    pub skill_name: String,
    pub levels: u8,
    /// Which sub-piece of the slot carries it ("item", "prefix", ...).
    pub via: String,
}

/// One skill modifier the piece contributes.
#[derive(Debug, Clone)]
pub struct SkillModifierInfo {
    pub modified_skill: String,
    pub modified_name: String,
    pub via: String,
}

/// The best alternative found for a slot among its searched candidates.
#[derive(Debug, Clone)]
pub struct Alternative {
    pub item_path: String,
    pub item_name: String,
    /// The alternative's objective score, ranked with the search's
    /// feasibility-first rank.
    pub score: f32,
    /// The equipped item's objective score in the same context.
    pub chosen_score: f32,
    /// (chosen - alternative) / chosen.
    pub score_frac: f32,
    /// The alternative's DPS.
    pub dps: f32,
    /// Whether the equipped item itself is in the scanned candidate pool.
    pub chosen_in_pool: bool,
    /// Size of the scanned candidate pool (the search's prefiltered pool).
    pub pool_size: usize,
    /// Whether the alternative's state passed the honesty check.
    pub honesty_ok: bool,
}

/// The full per-slot ablation.
#[derive(Debug, Clone)]
pub struct SlotAblation {
    pub slot: Slot,
    pub item_path: String,
    pub item_name: String,
    /// Removing the whole piece (item + affixes + addons + relic bonus).
    pub whole: PieceAblation,
    /// Removing each sub-piece individually.
    pub pieces: Vec<PieceAblation>,
    pub set_bonuses: Vec<SetBonusInfo>,
    pub skill_bonuses: Vec<SkillBonusInfo>,
    pub skill_modifiers: Vec<SkillModifierInfo>,
    /// Constraint names the piece repairs: violated without it, satisfied
    /// with it.
    pub constraints_repaired: Vec<String>,
    pub best_alternative: Alternative,
}

/// One step of a skill's marginal curve.
#[derive(Debug, Clone)]
pub struct SkillStep {
    pub from: u8,
    pub to: u8,
    /// dps(to) - dps(from).
    pub dps_delta: f32,
    /// dps_delta / dps(from) as a fraction.
    pub dps_frac: f32,
    /// Survival scalar change (positive: the point helps survival).
    pub survival_delta: f32,
    /// The per-level stat delta of this step changes shape vs the previous
    /// step (an breakpoint).
    pub breakpoint: bool,
    pub honesty_ok: bool,
}

/// The marginal curve of one allocated skill.
#[derive(Debug, Clone)]
pub struct SkillAblation {
    pub path: String,
    pub name: String,
    pub hard_points: u8,
    pub gear_bonus: u8,
    /// hard_points + gear_bonus (capped at the skill's ultimate).
    pub effective_level: u8,
    pub steps: Vec<SkillStep>,
}

/// One mastery-bar step that unlocks an allocated node (or the bar's final
/// step).
#[derive(Debug, Clone)]
pub struct MasteryStep {
    pub from: u16,
    pub to: u16,
    /// Allocated skill names whose mastery requirement equals `to`.
    pub unlocks: Vec<String>,
    /// Net DPS delta of the step (the unlocked skills are removed from the
    /// lower state — they could not exist below their mastery requirement).
    pub dps_delta: f32,
    pub dps_frac: f32,
    pub survival_delta: f32,
    pub honesty_ok: bool,
}

/// The mastery-bar ablation.
#[derive(Debug, Clone)]
pub struct MasteryAblation {
    pub class_name: String,
    pub points: u16,
    pub steps: Vec<MasteryStep>,
}

/// The proc payload of a constellation's allocated star, with its binding.
#[derive(Debug, Clone)]
pub struct ProcInfo {
    pub star: String,
    pub trigger: String,
    pub chance: f32,
    pub icd: f32,
    pub duration: f32,
    /// The skill the proc is bound to (stream-derived when a rotation is
    /// configured; the static estimate's best candidate otherwise). None for
    /// defensive triggers.
    pub bound_to: Option<String>,
    /// Expected trigger rate per second of the chosen binding.
    pub trigger_rate: f64,
    /// The proc effect's expected uptime (0 for instant damage procs).
    pub uptime: f64,
    /// The binding rationale: which candidate skills and their rates.
    pub rationale: String,
    /// Whether the binding came from the rotation stream.
    pub stream_derived: bool,
}

/// The devotion ablation of one constellation.
#[derive(Debug, Clone)]
pub struct DevotionAblation {
    pub path: String,
    pub name: String,
    pub points: u32,
    /// Granted stats (name, value), `_skill` proc payloads excluded.
    pub stats: Vec<(String, f32)>,
    /// Affinity the constellation grants (name, amount) with amount > 0.
    pub given_affinity: Vec<(String, f32)>,
    /// Affinity it requires (name, amount) with amount > 0.
    pub required_affinity: Vec<(String, f32)>,
    /// Allocated constellations whose requirement would go unmet if this one
    /// were removed: (constellation name, color, required, pool without it).
    pub dependents: Vec<(String, String, f32, f32)>,
    /// Whether the layout stays legal without this constellation (a
    /// temporary feeder or an independent constellation).
    pub removable: bool,
    /// DPS of the build without the constellation.
    pub removed_dps: f32,
    pub dps_delta: f32,
    pub dps_frac: f32,
    pub survival_delta: f32,
    pub removed_survival: f32,
    pub proc: Option<ProcInfo>,
    pub honesty_ok: bool,
}

/// The full ablation report of one build.
#[derive(Debug, Clone)]
pub struct AblationReport {
    /// Base build result (rotation mode when configured, else static).
    pub base: BuildResult,
    pub base_survival: f32,
    /// mechanics confidence of the base build: absolute (the worst
    /// level over every classified component) and baseline-relative (the
    /// worst level over the non-cancelling components). The candidate
    /// surface: a proposed change on this build can never masquerade as
    /// equally validated when an approximate or unsupported mechanism
    /// drives it.
    pub confidence: gd_evaluator::confidence::ConfidenceReport,
    pub items: Vec<SlotAblation>,
    pub skills: Vec<SkillAblation>,
    pub masteries: Vec<MasteryAblation>,
    pub devotions: Vec<DevotionAblation>,
    /// Every state the honesty check found disagreeing with the full fold.
    pub honesty_violations: Vec<String>,
    /// Total states verified against the full fold.
    pub verified_states: u32,
    /// The objective label ("dps" by default).
    pub objective_label: String,
}

/// The inputs of a report: a search engine over the spec's own configuration
/// (candidate pools + the search's rank), the build, its resolved main
/// skill, the target profile and character config, and the optional rotation
/// configuration.
pub struct AblationContext<'a> {
    pub engine: &'a SearchEngine<'a>,
    pub build: &'a Build,
    pub main_skill: Option<&'a str>,
    pub target: &'a TargetProfile,
    pub cfg: &'a CharConfig,
    pub rotation: Option<&'a RotationConfig>,
}

/// Resolve the build's main skill deterministically: the explicit spec main
/// skill, else the allocated skill with the most points (path-sorted on
/// ties — the evaluator's own fallback iterates a HashMap, so a fixed spec
/// must not depend on it).
pub fn resolve_main_skill(build: &Build, spec_main: Option<&str>) -> Option<String> {
    if let Some(m) = spec_main {
        return Some(m.to_string());
    }
    let mut skills: Vec<(&String, &u8)> = build
        .skills
        .points
        .iter()
        .filter(|(_, p)| **p > 0)
        .collect();
    skills.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    skills.first().map(|(p, _)| p.to_string())
}

/// Fold the stats a constellation grants (its non-`_skill` stars), matching
/// `fold_devotions`' semantics.
fn constellation_stats(ev: &Evaluator, path: &str) -> Vec<(String, f32)> {
    let mut folded: Vec<(u16, f32)> = Vec::new();
    if let Some(stars) = ev.constellations.get(path) {
        for star in stars {
            if star.ends_with("_skill.dbr") {
                continue;
            }
            if let Some(ss) = ev.star_stats.get(star) {
                for &(i, v) in ss {
                    match folded.binary_search_by(|&(idx, _)| idx.cmp(&i)) {
                        Ok(pos) => folded[pos].1 += v,
                        Err(pos) => folded.insert(pos, (i, v)),
                    }
                }
            }
        }
    }
    folded
        .into_iter()
        .filter(|&(_, v)| v.abs() > 1e-6)
        .map(|(i, v)| (ev.vocab.name(i).to_string(), v))
        .collect()
}

fn item_name(ev: &Evaluator, path: &str) -> String {
    ev.items
        .by_path
        .get(path)
        .and_then(|&id| ev.items.items.get(id as usize))
        .map(|i| i.name.clone())
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
}

fn skill_name(ev: &Evaluator, path: &str) -> String {
    ev.find_skill(path)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| path.to_string())
}

/// The per-slot piece removals.
enum RemovalKind {
    Whole,
    Prefix,
    Suffix,
    Ascended,
    Component,
    Augment,
    RelicBonus,
}

impl RemovalKind {
    fn label(&self) -> &'static str {
        match self {
            RemovalKind::Whole => "item",
            RemovalKind::Prefix => "prefix",
            RemovalKind::Suffix => "suffix",
            RemovalKind::Ascended => "Ascended bonus",
            RemovalKind::Component => "component",
            RemovalKind::Augment => "augment",
            RemovalKind::RelicBonus => "relic bonus",
        }
    }
}

/// Apply one removal to a `BuildDelta` (via its mutators — the same API the
/// search-side incremental machinery uses).
fn apply_removal(delta: &mut BuildDelta, slot: Slot, kind: &RemovalKind, original: &Build) {
    match kind {
        RemovalKind::Whole => {
            delta.set_gear_item(slot, None);
            delta.set_gear_prefix(slot, None);
            delta.set_gear_suffix(slot, None);
            delta.set_gear_ascended(slot, None);
            delta.set_gear_component(slot, None);
            delta.set_gear_augment(slot, None);
            if slot == Slot::Relic && original.gear.relic_bonus.is_some() {
                delta.set_relic_bonus(None);
            }
        }
        RemovalKind::Prefix => delta.set_gear_prefix(slot, None),
        RemovalKind::Suffix => delta.set_gear_suffix(slot, None),
        RemovalKind::Ascended => delta.set_gear_ascended(slot, None),
        RemovalKind::Component => delta.set_gear_component(slot, None),
        RemovalKind::Augment => delta.set_gear_augment(slot, None),
        RemovalKind::RelicBonus => delta.set_relic_bonus(None),
    }
}

/// The path a removal removes (for the report).
fn removed_path(build: &Build, slot: Slot, kind: &RemovalKind) -> String {
    match kind {
        RemovalKind::Whole => build.gear.items.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::Prefix => build.gear.prefix.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::Suffix => build.gear.suffix.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::Ascended => build.gear.ascended.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::Component => build.gear.component.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::Augment => build.gear.augment.get(&slot).cloned().unwrap_or_default(),
        RemovalKind::RelicBonus => build.gear.relic_bonus.clone().unwrap_or_default(),
    }
}

/// The set membership info of one slot's item.
fn set_bonuses_of(ev: &Evaluator, build: &Build, slot: Slot, path: &str) -> Vec<SetBonusInfo> {
    let mut out = Vec::new();
    let Some(sets) = ev.item_sets.get(path) else {
        return out;
    };
    for set_path in sets {
        let Some(rec) = ev.sets.get(set_path) else {
            continue;
        };
        let count = build
            .gear
            .items
            .iter()
            .filter(|(_, p)| {
                ev.item_sets
                    .get(p.as_str())
                    .is_some_and(|ss| ss.iter().any(|s| s == set_path))
            })
            .count() as u32;
        let tier = count.saturating_sub(1);
        let tier_stats = rec.stats.get(tier as usize);
        let has_tier_bonus = tier_stats.is_some_and(|s| !s.is_empty())
            || rec.conversions.iter().any(|c| *c != (0, 0, 0.0))
            || rec
                .skill_bonuses
                .get(tier as usize)
                .is_some_and(|s| !s.is_empty());
        // The removal loses the active tier's contribution when the tier
        // carries a bonus (any piece count), or the set's conversions when
        // the last piece leaves.
        let broken_by_removal = has_tier_bonus;
        let other_members: Vec<String> = rec
            .members
            .iter()
            .filter(|m| m.as_str() != path)
            .filter(|m| build.gear.items.values().any(|p| p == *m))
            .cloned()
            .collect();
        let _ = slot;
        out.push(SetBonusInfo {
            set_path: set_path.clone(),
            set_name: rec.name.clone(),
            piece_count: count,
            tier,
            has_tier_bonus,
            other_members,
            broken_by_removal,
        });
    }
    out
}

/// Collect the skill bonuses and modifiers contributed by a slot's piece
/// (item + affixes + addons + relic bonus).
fn skill_contributions(
    ev: &Evaluator,
    build: &Build,
    slot: Slot,
) -> (Vec<SkillBonusInfo>, Vec<SkillModifierInfo>) {
    let mut bonuses: Vec<SkillBonusInfo> = Vec::new();
    let mut modifiers: Vec<SkillModifierInfo> = Vec::new();
    let mut add_item = |item: &gd_model::items::Item, via: &str| {
        for (p, lvl) in &item.skill_bonuses {
            bonuses.push(SkillBonusInfo {
                skill_path: p.clone(),
                skill_name: skill_name(ev, p),
                levels: *lvl,
                via: via.to_string(),
            });
        }
        for m in &item.skill_modifiers {
            modifiers.push(SkillModifierInfo {
                modified_skill: m.modified_skill.clone(),
                modified_name: skill_name(ev, &m.modified_skill),
                via: via.to_string(),
            });
        }
    };
    let Some(path) = build.gear.items.get(&slot).cloned() else {
        return (bonuses, modifiers);
    };
    if let Some(item) = ev
        .items
        .by_path
        .get(&path)
        .and_then(|&id| ev.items.items.get(id as usize))
    {
        add_item(item, "item");
    }
    let affix_eligible = ev
        .items
        .by_path
        .get(&path)
        .and_then(|&id| ev.items.items.get(id as usize))
        .is_some_and(|item| {
            matches!(
                item.classification,
                gd_model::items::Classification::Magical | gd_model::items::Classification::Rare
            )
        });
    if affix_eligible {
        for (map, via) in [
            (&build.gear.prefix, "prefix"),
            (&build.gear.suffix, "suffix"),
        ] {
            if let Some(p) = map.get(&slot)
                && let Some(affix) = ev
                    .items
                    .prefixes
                    .iter()
                    .chain(ev.items.suffixes.iter())
                    .find(|a| a.path == *p)
            {
                add_item(affix, via);
            }
        }
    }
    if let Some(path) = build.gear.ascended.get(&slot)
        && let Some(affix) = ev.find_affix(path)
    {
        add_item(affix, "Ascended bonus");
    }
    for (map, via) in [
        (&build.gear.augment, "augment"),
        (&build.gear.component, "component"),
    ] {
        if let Some(p) = map.get(&slot)
            && let Some(addon) = ev
                .items
                .augments
                .iter()
                .chain(ev.items.components.iter())
                .find(|a| a.path == *p)
        {
            add_item(addon, via);
        }
    }
    if slot == Slot::Relic
        && let Some(p) = build.gear.relic_bonus.as_deref()
        && let Some(bonus) = ev.items.relic_bonuses.iter().find(|b| b.path == p)
    {
        add_item(bonus, "relic bonus");
    }
    (bonuses, modifiers)
}

/// The constraints a piece repairs: violated without it, satisfied with it.
fn constraints_repaired(
    constraints: &BuildConstraints,
    removed: &BuildResult,
    base: &BuildResult,
) -> Vec<String> {
    let mut out = Vec::new();
    let rb = constraints.evaluate(base);
    let rr = constraints.evaluate(removed);
    for t in 0..N_TYPES {
        let d = rr.resistance_deficits[t];
        if d > 0.0 && rb.resistance_deficits[t] <= 0.0 {
            out.push(format!(
                "{} resist ({:.0}% below the requirement without it)",
                gd_model::damage::TYPE_NAMES[t],
                d
            ));
        }
    }
    for (deficit, label) in [
        (rr.life_deficit, "life"),
        (rr.da_deficit, "DA"),
        (rr.armor_deficit, "armor"),
        (rr.absorption_deficit, "absorption"),
        (rr.energy_deficit, "energy sustain"),
        (rr.burst_deficit, "burst window"),
        (rr.recovery_deficit, "energy recovery"),
        (rr.reserved_deficit, "toggle reserve"),
    ] {
        if deficit > 0.0 {
            out.push(format!("{label} (deficit {deficit:.1} without it)"));
        }
    }
    out
}

/// Evaluate one removal of one slot and produce its piece ablation.
#[allow(clippy::too_many_arguments)]
fn ablate_piece(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    base_dps: f32,
    base_survival: f32,
    slot: Slot,
    kind: &RemovalKind,
    verified_states: &mut u32,
    honesty_violations: &mut Vec<String>,
) -> PieceAblation {
    let original = build.clone();
    let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
    apply_removal(&mut delta, slot, kind, &original);
    let verified = evaluate_verified(ev, &mut delta, main_skill, target);
    *verified_states += 1;
    if !verified.honest {
        honesty_violations.push(format!(
            "remove {} {}: incremental vs full fold: {}",
            slot.name(),
            kind.label(),
            verified
                .violation
                .clone()
                .unwrap_or_else(|| "unknown field".into())
        ));
    }
    let removed_dps = verified.result.dps;
    let removed_survival = survival_scalar(&verified.result);
    PieceAblation {
        label: kind.label().to_string(),
        path: removed_path(build, slot, kind),
        removed_dps,
        dps_delta: base_dps - removed_dps,
        dps_frac: (base_dps - removed_dps) / base_dps.max(1.0),
        survival_delta: base_survival - removed_survival,
        removed_survival,
        honesty_ok: verified.honest,
    }
}

/// The per-slot ablation: the whole-piece removal, the sub-piece removals,
/// the set/skill/modifier attribution, the repaired constraints, and the
/// best alternative from the slot's searched candidates.
#[allow(clippy::too_many_arguments)]
fn ablate_slot(
    ev: &Evaluator,
    engine: &SearchEngine,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    base: &BuildResult,
    base_dps: f32,
    base_survival: f32,
    slot: Slot,
    verified_states: &mut u32,
    honesty_violations: &mut Vec<String>,
) -> SlotAblation {
    let item_path = build.gear.items.get(&slot).cloned().unwrap_or_default();
    let item_name = item_name(ev, &item_path);
    let whole = ablate_piece(
        ev,
        build,
        main_skill,
        target,
        cfg,
        base_dps,
        base_survival,
        slot,
        &RemovalKind::Whole,
        verified_states,
        honesty_violations,
    );
    let mut pieces: Vec<PieceAblation> = Vec::new();
    for kind in [
        RemovalKind::Prefix,
        RemovalKind::Suffix,
        RemovalKind::Ascended,
        RemovalKind::Component,
        RemovalKind::Augment,
        RemovalKind::RelicBonus,
    ] {
        let present = match kind {
            RemovalKind::Prefix => build.gear.prefix.contains_key(&slot),
            RemovalKind::Suffix => build.gear.suffix.contains_key(&slot),
            RemovalKind::Ascended => build.gear.ascended.contains_key(&slot),
            RemovalKind::Component => build.gear.component.contains_key(&slot),
            RemovalKind::Augment => build.gear.augment.contains_key(&slot),
            RemovalKind::RelicBonus => slot == Slot::Relic && build.gear.relic_bonus.is_some(),
            RemovalKind::Whole => unreachable!(),
        };
        if present {
            pieces.push(ablate_piece(
                ev,
                build,
                main_skill,
                target,
                cfg,
                base_dps,
                base_survival,
                slot,
                &kind,
                verified_states,
                honesty_violations,
            ));
        }
    }
    let set_bonuses = set_bonuses_of(ev, build, slot, &item_path);
    let (skill_bonuses, skill_modifiers) = skill_contributions(ev, build, slot);
    let removed = whole_result_of(ev, build, main_skill, target, cfg, slot);
    let constraints_repaired = constraints_repaired(&engine.cfg.constraints, &removed, base);
    let best_alternative =
        best_alternative_for_slot(ev, engine, build, main_skill, target, cfg, base, slot);
    SlotAblation {
        slot,
        item_path,
        item_name,
        whole,
        pieces,
        set_bonuses,
        skill_bonuses,
        skill_modifiers,
        constraints_repaired,
        best_alternative,
    }
}

/// The full-path result of the build with the whole piece removed (for the
/// constraint comparison).
fn whole_result_of(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    slot: Slot,
) -> BuildResult {
    let mut b = build.clone();
    b.gear.items.remove(&slot);
    b.gear.prefix.remove(&slot);
    b.gear.suffix.remove(&slot);
    b.gear.ascended.remove(&slot);
    b.gear.component.remove(&slot);
    b.gear.augment.remove(&slot);
    if slot == Slot::Relic {
        b.gear.relic_bonus = None;
    }
    ev.evaluate_target(&b, main_skill, target, cfg)
}

/// The best alternative among the slot's searched candidates: the search's
/// own prefiltered pool (`slot_candidates`), each candidate evaluated in the
/// fixed build with the slot swapped, ranked with the search's
/// feasibility-first rank. The best candidate's state is honesty-verified.
/// The scan is rayon-parallel (one scratch delta per candidate); the winner
/// is the first in pool order among the best ranks, so the result is
/// deterministic.
#[allow(clippy::too_many_arguments)]
fn best_alternative_for_slot(
    ev: &Evaluator,
    engine: &SearchEngine,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    base: &BuildResult,
    slot: Slot,
) -> Alternative {
    use rayon::prelude::*;
    let pool = &engine.build_pools(ev.items).items[slot_index(slot)];
    let candidates = crate::search::slot_candidates(engine, ev.items, pool);
    // The requirement check happens against the rest of the build (the slot
    // removed), matching the beam's eligibility semantics.
    let mut rest = build.clone();
    rest.gear.items.remove(&slot);
    rest.gear.prefix.remove(&slot);
    rest.gear.suffix.remove(&slot);
    rest.gear.ascended.remove(&slot);
    rest.gear.component.remove(&slot);
    rest.gear.augment.remove(&slot);
    if slot == Slot::Relic {
        rest.gear.relic_bonus = None;
    }
    let (rest_base, _, _) = gd_evaluator::build::fold_build_base(ev, &rest, cfg);
    let chosen_path = build.gear.items.get(&slot).cloned().unwrap_or_default();
    let chosen_out = EvalOutcome {
        status: EvaluationStatus::Valid,
        result: base.clone(),
        static_dps: None,
        ensemble: None,
        execution_aggregate: None,
        execution_floor_deficit: None,
        survival: None,
        farm: None,
        hash: None,
        lock_violations: Vec::new(),
    };
    let chosen_score = engine.objective(&chosen_out);
    let scored: Vec<(RankKey, u32, f32, usize)> = candidates
        .par_iter()
        .enumerate()
        .filter_map(|(idx, &item_id)| {
            let item = &ev.items.items[item_id as usize];
            if !crate::search::item_requirements_met(item, &rest_base, ev.vocab, engine.cfg.level) {
                return None;
            }
            let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
            delta.set_gear_item(slot, Some(item.path.clone()));
            if !crate::search::loadout_legal(ev.items, &delta.build().gear.items) {
                return None;
            }
            let inc = delta.evaluate_target(main_skill, target);
            let out = EvalOutcome {
                status: EvaluationStatus::Valid,
                result: inc,
                static_dps: None,
                ensemble: None,
                execution_aggregate: None,
                execution_floor_deficit: None,
                survival: None,
                farm: None,
                hash: None,
                lock_violations: Vec::new(),
            };
            let rank = engine.rank(&out);
            let score = engine.objective(&out);
            Some((rank, item_id, score, idx))
        })
        .collect();
    let pool_size = candidates.len();
    let chosen_in_pool = candidates
        .iter()
        .any(|&id| ev.items.items[id as usize].path == chosen_path);
    // The best alternative is the best-ranked candidate OTHER than the
    // equipped item (the equipped item is the "chosen", not an alternative).
    let best = scored
        .into_iter()
        .filter(|(_, item_id, _, _)| ev.items.items[*item_id as usize].path != chosen_path)
        .min_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.3.cmp(&b.3)));
    match best {
        Some((_, item_id, score, _)) => {
            let item = &ev.items.items[item_id as usize];
            // Honesty-verify the winning alternative's state.
            let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
            delta.set_gear_item(slot, Some(item.path.clone()));
            let verified = evaluate_verified(ev, &mut delta, main_skill, target);
            Alternative {
                item_path: item.path.clone(),
                item_name: item.name.clone(),
                score,
                chosen_score,
                score_frac: (chosen_score - score) / chosen_score.max(1.0),
                dps: verified.result.dps,
                chosen_in_pool,
                pool_size,
                honesty_ok: verified.honest,
            }
        }
        None => Alternative {
            item_path: String::new(),
            item_name: String::new(),
            score: 0.0,
            chosen_score,
            score_frac: 0.0,
            dps: 0.0,
            chosen_in_pool,
            pool_size,
            honesty_ok: true,
        },
    }
}

/// The per-point marginal curve of one allocated skill. Every step is
/// evaluated incrementally (the skill's points raised one at a time from
/// zero) and each intermediate state is honesty-checked against the full
/// fold.
#[allow(clippy::too_many_arguments)]
fn ablate_skill(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    path: &str,
    hard_points: u8,
    name: &str,
    gear_bonus: u8,
    ultimate: u8,
    verified_states: &mut u32,
    honesty_violations: &mut Vec<String>,
) -> SkillAblation {
    let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
    delta.set_skill_points(path, 0);
    let zero = evaluate_verified(ev, &mut delta, main_skill, target);
    *verified_states += 1;
    if !zero.honest {
        honesty_violations.push(format!(
            "skill {name} @0: incremental vs full fold: {}",
            zero.violation
                .clone()
                .unwrap_or_else(|| "unknown field".into())
        ));
    }
    let mut prev_stat_delta: Option<Vec<SparseStat>> = None;
    let mut steps: Vec<SkillStep> = Vec::new();
    let mut prev_dps = zero.result.dps;
    let mut prev_survival = survival_scalar(&zero.result);
    for level in 1..=hard_points {
        delta.set_skill_points(path, level);
        let verified = evaluate_verified(ev, &mut delta, main_skill, target);
        *verified_states += 1;
        if !verified.honest {
            honesty_violations.push(format!(
                "skill {name} @{level}: incremental vs full fold: {}",
                verified
                    .violation
                    .clone()
                    .unwrap_or_else(|| "unknown field".into())
            ));
        }
        let dps = verified.result.dps;
        // The per-level stat delta of this step vs the previous step: the
        // breakpoint definition (the shape of the per-level stat delta
        // changes).
        let stat_delta: Vec<SparseStat> = if let Some(skill) = ev.find_skill(path) {
            let cur = ev.skill_at(
                skill,
                (level as u16 + gear_bonus as u16).min(ultimate as u16) as u8,
            );
            let prev = ev.skill_at(
                skill,
                (level as u16 - 1 + gear_bonus as u16).min(ultimate as u16) as u8,
            );
            let mut v: Vec<SparseStat> = Vec::new();
            let (mut i, mut j) = (0usize, 0usize);
            while i < cur.len() || j < prev.len() {
                let ci = cur.get(i).map(|x| x.0).unwrap_or(u16::MAX);
                let pj = prev.get(j).map(|x| x.0).unwrap_or(u16::MAX);
                if ci == pj {
                    v.push((ci, cur[i].1 - prev[j].1));
                    i += 1;
                    j += 1;
                } else if ci < pj {
                    v.push((ci, cur[i].1));
                    i += 1;
                } else {
                    v.push((pj, -prev[j].1));
                    j += 1;
                }
            }
            v.retain(|&(_, val)| val.abs() > 1e-6);
            v
        } else {
            Vec::new()
        };
        let breakpoint = prev_stat_delta
            .as_ref()
            .is_some_and(|prev| prev != &stat_delta);
        prev_stat_delta = Some(stat_delta);
        let survival = survival_scalar(&verified.result);
        steps.push(SkillStep {
            from: level - 1,
            to: level,
            dps_delta: dps - prev_dps,
            dps_frac: (dps - prev_dps) / prev_dps.max(1.0),
            survival_delta: survival - prev_survival,
            breakpoint,
            honesty_ok: verified.honest,
        });
        prev_dps = dps;
        prev_survival = survival;
    }
    SkillAblation {
        path: path.to_string(),
        name: name.to_string(),
        hard_points,
        gear_bonus,
        effective_level: (hard_points as u16 + gear_bonus as u16).min(ultimate as u16) as u8,
        steps,
    }
}

/// The mastery-bar steps worth reporting: every step that unlocks an
/// allocated node plus the bar's final step. Each step's lower state has the
/// unlocked nodes' points removed (they could not exist below their mastery
/// requirement), so the marginal is the honest net effect. Both states of
/// every step are evaluated incrementally and verified against the full
/// fold.
#[allow(clippy::too_many_arguments)]
fn ablate_mastery(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    class_index: usize,
    class_name: &str,
    points: u16,
    allocated: &[(String, u8)],
    verified_states: &mut u32,
    honesty_violations: &mut Vec<String>,
) -> MasteryAblation {
    let mut thresholds: Vec<u16> = Vec::new();
    for (path, _) in allocated.iter().filter(|(_, p)| *p > 0) {
        if let Some(skill) = ev.find_skill(path) {
            let req = skill.mastery_req as u16;
            if req > 0 && req <= points && !thresholds.contains(&req) {
                thresholds.push(req);
            }
        }
    }
    thresholds.sort_unstable();
    let mut steps_set = thresholds;
    if !steps_set.contains(&points) {
        steps_set.push(points);
    }
    steps_set.sort_unstable();
    let mut steps: Vec<MasteryStep> = Vec::new();
    for &to in &steps_set {
        let from = to.saturating_sub(1);
        // The lower state: mastery `from`, minus every allocated skill whose
        // mastery requirement exceeds it.
        let mut lower_build = build.clone();
        lower_build.mastery[class_index] = from;
        let to_drop: Vec<String> = allocated
            .iter()
            .filter(|(_, p)| *p > 0)
            .filter_map(|(path, _)| {
                let skill = ev.find_skill(path)?;
                (skill.mastery_req as u16 > from).then_some(path.clone())
            })
            .collect();
        for p in &to_drop {
            lower_build.skills.points.remove(p);
        }
        let lower_cfg = CharConfig::from_allocations(
            lower_build.level,
            lower_build.attributes,
            lower_build.mastery,
        );
        let mut delta = BuildDelta::new(ev, lower_build, lower_cfg);
        let lower = evaluate_verified(ev, &mut delta, main_skill, target);
        *verified_states += 1;
        if !lower.honest {
            honesty_violations.push(format!(
                "mastery {class_name} @{from} (lower state): incremental vs full fold: {}",
                lower
                    .violation
                    .clone()
                    .unwrap_or_else(|| "unknown field".into())
            ));
        }
        // The upper state: raise the bar to `to` and re-plant the skills
        // this step unlocks.
        delta.set_mastery(class_index, to);
        let unlocks: Vec<String> = allocated
            .iter()
            .filter(|(_, p)| *p > 0)
            .filter_map(|(path, pts)| {
                let skill = ev.find_skill(path)?;
                (skill.mastery_req as u16 == to).then(|| {
                    delta.set_skill_points(path, *pts);
                    skill.name.clone()
                })
            })
            .collect();
        let upper = evaluate_verified(ev, &mut delta, main_skill, target);
        *verified_states += 1;
        if !upper.honest {
            honesty_violations.push(format!(
                "mastery {class_name} {from} -> {to}: incremental vs full fold: {}",
                upper
                    .violation
                    .clone()
                    .unwrap_or_else(|| "unknown field".into())
            ));
        }
        steps.push(MasteryStep {
            from,
            to,
            unlocks,
            dps_delta: upper.result.dps - lower.result.dps,
            dps_frac: (upper.result.dps - lower.result.dps) / lower.result.dps.max(1.0),
            survival_delta: survival_scalar(&upper.result) - survival_scalar(&lower.result),
            honesty_ok: upper.honest && lower.honest,
        });
    }
    MasteryAblation {
        class_name: class_name.to_string(),
        points,
        steps,
    }
}

/// The allocated skills of the build, path-sorted.
fn allocated_skills(build: &Build) -> Vec<(String, u8)> {
    let mut v: Vec<(String, u8)> = build
        .skills
        .points
        .iter()
        .map(|(p, &n)| (p.clone(), n))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// The proc binding of a constellation's proc star: stream-derived when a
/// rotation report is available, else the static trigger-rate estimate
/// against the main skill's rate.
fn proc_info(
    ev: &Evaluator,
    build: &Build,
    target: &TargetProfile,
    cfg: &CharConfig,
    path: &str,
    bindings: Option<&[Vec<gd_model::rotation_report::ProcBinding>]>,
    main_skill: Option<&str>,
) -> Option<ProcInfo> {
    let const_stars = ev.constellations.get(path)?;
    let mut found: Option<ProcInfo> = None;
    for star in const_stars {
        let Some(proc) = ev.procs.get(star) else {
            continue;
        };
        let trigger = proc.trigger.label().to_string();
        // Stream-derived binding: find this star in the rotation report.
        if let Some(rot) = bindings {
            let mut found_binding: Option<&gd_model::rotation_report::ProcBinding> = None;
            for per_target in rot {
                for b in per_target {
                    if b.skill == *star {
                        found_binding = Some(b);
                        break;
                    }
                }
            }
            if let Some(b) = found_binding {
                found = Some(ProcInfo {
                    star: star.to_string(),
                    trigger,
                    chance: proc.chance,
                    icd: proc.icd,
                    duration: proc.duration,
                    bound_to: b.bound_to.clone(),
                    trigger_rate: b.trigger_rate,
                    uptime: b.uptime,
                    rationale: b
                        .ledger
                        .iter()
                        .map(|(s, l)| format!("{s} {l:.3}/s"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    stream_derived: true,
                });
            }
            continue;
        }
        // Static estimate: the main skill's isolated rate as the trigger
        // rate source (on-attack per cast; on-crit per crit).
        let (lambda, skill_label): (f64, String) = match main_skill {
            Some(ms) => {
                let res = ev.evaluate_target(build, Some(ms), target, cfg);
                let crit = res.sheet.crit_chance as f64;
                let rate = res.rate as f64;
                match proc.trigger {
                    gd_model::procs::ProcTrigger::OnAttack => (rate, skill_name(ev, ms)),
                    gd_model::procs::ProcTrigger::OnCrit => (rate * crit, skill_name(ev, ms)),
                    _ => (0.0, String::new()),
                }
            }
            None => (0.0, String::new()),
        };
        let p = (proc.chance / 100.0) as f64;
        let trigger_rate = if proc.icd > 0.0 {
            p * lambda / (1.0 + p * lambda * proc.icd as f64)
        } else {
            p * lambda
        };
        let uptime = if proc.duration > 0.0 && trigger_rate > 0.0 {
            if proc.icd > 0.0 {
                (proc.duration as f64 / (proc.icd as f64 + 1.0 / trigger_rate)).min(1.0)
            } else {
                1.0 - (-trigger_rate * proc.duration as f64).exp()
            }
        } else {
            0.0
        };
        let bound_to = if matches!(
            proc.trigger,
            gd_model::procs::ProcTrigger::OnAttack | gd_model::procs::ProcTrigger::OnCrit
        ) {
            Some(skill_label.clone())
        } else {
            None
        };
        found = Some(ProcInfo {
            star: star.to_string(),
            trigger,
            chance: proc.chance,
            icd: proc.icd,
            duration: proc.duration,
            bound_to,
            trigger_rate,
            uptime,
            rationale: format!(
                "static estimate: {skill_label} provides {lambda:.3} triggers/s; expected {trigger_rate:.3}/s ({}) — a stream-derived binding requires --rotation",
                if proc.icd > 0.0 {
                    format!("renewal rate with {:.1}s ICD", proc.icd)
                } else {
                    "no ICD".to_string()
                }
            ),
            stream_derived: false,
        });
    }
    found
}

/// The devotion ablation of one constellation: granted stats, affinity
/// dependency chain, removal delta, and the proc binding.
#[allow(clippy::too_many_arguments)]
fn ablate_devotion(
    ev: &Evaluator,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    rules: &DevotionRules,
    layout: &[String],
    path: &str,
    bindings: Option<&[Vec<gd_model::rotation_report::ProcBinding>]>,
    base_dps: f32,
    base_survival: f32,
    verified_states: &mut u32,
    honesty_violations: &mut Vec<String>,
) -> DevotionAblation {
    let name = ev
        .devotion_names
        .get(path)
        .cloned()
        .unwrap_or_else(|| path.to_string());
    let stats = constellation_stats(ev, path);
    let aff = ev.affinity.get(path);
    let given_affinity: Vec<(String, f32)> = aff
        .map(|a| {
            (0..5)
                .filter(|&k| a[k].0 > 0.0)
                .map(|k| (AFFINITY_NAMES[k].to_string(), a[k].0))
                .collect()
        })
        .unwrap_or_default();
    let required_affinity: Vec<(String, f32)> = aff
        .map(|a| {
            (0..5)
                .filter(|&k| a[k].1 > 0.0)
                .map(|k| (AFFINITY_NAMES[k].to_string(), a[k].1))
                .collect()
        })
        .unwrap_or_default();
    // The dependency chain: the layout without this constellation.
    let without: Vec<String> = layout
        .iter()
        .filter(|c| c.as_str() != path)
        .cloned()
        .collect();
    let mut dependents: Vec<(String, String, f32, f32)> = Vec::new();
    let removable = rules.legal(&without);
    if !removable {
        for v in rules.violations(&without) {
            if let DevotionViolation::AffinityUnmet(c, k, req, pool) = v {
                dependents.push((
                    ev.devotion_names
                        .get(&c)
                        .cloned()
                        .unwrap_or_else(|| c.clone()),
                    AFFINITY_NAMES[k].to_string(),
                    req,
                    pool,
                ));
            }
        }
    }
    // The removal delta through the delta path.
    let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
    if build.devotions.stars.is_empty() {
        delta.remove_constellation(path);
    } else if let Some(stars) = ev.constellations.get(path) {
        let kept: Vec<String> = build
            .devotions
            .stars
            .iter()
            .filter(|s| !stars.iter().any(|t| t == *s))
            .cloned()
            .collect();
        delta.set_stars(kept);
    }
    let verified = evaluate_verified(ev, &mut delta, main_skill, target);
    *verified_states += 1;
    if !verified.honest {
        honesty_violations.push(format!(
            "devotion {name}: incremental vs full fold: {}",
            verified
                .violation
                .clone()
                .unwrap_or_else(|| "unknown field".into())
        ));
    }
    let proc = proc_info(ev, build, target, cfg, path, bindings, main_skill);
    let removed_dps = verified.result.dps;
    let removed_survival = survival_scalar(&verified.result);
    DevotionAblation {
        path: path.to_string(),
        name,
        points: ev
            .constellations
            .get(path)
            .map(|s| s.len() as u32)
            .unwrap_or(0),
        stats,
        given_affinity,
        required_affinity,
        dependents,
        removable,
        removed_dps,
        dps_delta: base_dps - removed_dps,
        dps_frac: (base_dps - removed_dps) / base_dps.max(1.0),
        survival_delta: base_survival - removed_survival,
        removed_survival,
        proc,
        honesty_ok: verified.honest,
    }
}

/// The full ablation report of one build.
pub fn build_report(ctx: &AblationContext) -> AblationReport {
    let ev = &ctx.engine.ev;
    let build = ctx.build;
    let main_skill = ctx.main_skill;
    let target = ctx.target;
    let cfg = ctx.cfg;
    let mut honesty_violations: Vec<String> = Vec::new();
    let mut verified_states: u32 = 0;
    let mut verify = |v: &VerifiedEval, what: &str, violations: &mut Vec<String>| {
        verified_states += 1;
        if !v.honest {
            violations.push(format!(
                "{what}: {}",
                v.violation
                    .clone()
                    .unwrap_or_else(|| "unknown field".into())
            ));
        }
    };

    // Base evaluation: rotation mode when configured, else static. The base
    // state is always honesty-verified (incremental vs full fold).
    let (base, bindings) = match ctx.rotation {
        Some(rot) => {
            let res =
                gd_rotation::evaluate_rotation_targets(ev, build, main_skill, &[*target], cfg, rot)
                    .pop()
                    .unwrap();
            let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
            let verified = evaluate_verified(ev, &mut delta, main_skill, target);
            verify(
                &verified,
                "base build (rotation mode)",
                &mut honesty_violations,
            );
            let bindings: Vec<Vec<gd_model::rotation_report::ProcBinding>> = res
                .rotation
                .as_ref()
                .map(|r| r.procs.clone())
                .unwrap_or_default();
            (res, Some(bindings))
        }
        None => {
            let mut delta = BuildDelta::new(ev, build.clone(), cfg.clone());
            let verified = evaluate_verified(ev, &mut delta, main_skill, target);
            verify(&verified, "base build", &mut honesty_violations);
            (verified.result, None)
        }
    };
    let base_dps = base.dps;
    let base_survival = survival_scalar(&base);
    let bindings = bindings.as_deref();

    // Per-item ablation.
    let mut items: Vec<SlotAblation> = Vec::new();
    for &slot in SLOTS {
        if build.gear.items.contains_key(&slot) {
            let slot_ab = ablate_slot(
                ev,
                ctx.engine,
                build,
                main_skill,
                target,
                cfg,
                &base,
                base_dps,
                base_survival,
                slot,
                &mut verified_states,
                &mut honesty_violations,
            );
            items.push(slot_ab);
        }
    }

    // Per-skill marginals.
    let allocated = allocated_skills(build);
    let mut skills: Vec<SkillAblation> = Vec::new();
    for (path, pts) in &allocated {
        if *pts == 0 {
            continue;
        }
        let Some(skill) = ev.find_skill(path) else {
            continue;
        };
        let gear_bonus = ev.gear_skill_bonus(build, path);
        let ab = ablate_skill(
            ev,
            build,
            main_skill,
            target,
            cfg,
            path,
            *pts,
            &skill.name,
            gear_bonus,
            skill.ultimate,
            &mut verified_states,
            &mut honesty_violations,
        );
        skills.push(ab);
    }

    // Mastery unlock steps.
    let mut masteries: Vec<MasteryAblation> = Vec::new();
    for (ci, class) in build.classes.iter().enumerate() {
        let pts = build.mastery[ci];
        if pts == 0 {
            continue;
        }
        let tree = ev.tree(*class);
        masteries.push(ablate_mastery(
            ev,
            build,
            main_skill,
            target,
            ci,
            &tree.name,
            pts,
            &allocated,
            &mut verified_states,
            &mut honesty_violations,
        ));
    }

    // Devotion ablation. The layout: the constellations list, else the
    // constellation of each selected star (complete constellations only).
    let rules = DevotionRules::new(ev.constellations, ev.affinity, ev.devotion_names);
    let layout: Vec<String> = if !build.devotions.constellations.is_empty() {
        build.devotions.constellations.clone()
    } else {
        let mut per_const: HashMap<&str, Vec<&str>> = HashMap::new();
        for (cpath, stars) in ev.constellations {
            for s in stars {
                if build.devotions.stars.iter().any(|t| t == s) {
                    per_const.entry(cpath.as_str()).or_default().push(s);
                }
            }
        }
        let mut out: Vec<String> = per_const.keys().map(|s| (*s).to_string()).collect();
        out.sort();
        out
    };
    let mut devotions: Vec<DevotionAblation> = Vec::new();
    for path in &layout {
        let ab = ablate_devotion(
            ev,
            build,
            main_skill,
            target,
            cfg,
            &rules,
            &layout,
            path,
            bindings,
            base_dps,
            base_survival,
            &mut verified_states,
            &mut honesty_violations,
        );
        devotions.push(ab);
    }

    let confidence = gd_evaluator::confidence::ConfidenceReport::new(
        gd_evaluator::confidence::build_confidence_components(ev, build, main_skill, &base),
    );

    AblationReport {
        base,
        base_survival,
        confidence,
        items,
        skills,
        masteries,
        devotions,
        honesty_violations,
        verified_states,
        objective_label: "dps".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_evaluator::build::Evaluator;
    use gd_evaluator::confidence::{
        ComponentConfidence, Confidence, ConfidenceReport, Relevance, build_confidence_components,
        relative_confidence_for_delta,
    };
    use gd_evaluator::delta::BuildDelta;
    use gd_model::charsheet;
    use gd_model::items::{Classification, GrantLevel, Item, ItemDb, ItemGrant, Slot};
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;

    fn empty_skill() -> Skill {
        Skill {
            path: String::new(),
            type_name: String::new(),
            name: String::new(),
            tier: 0,
            mastery_req: 0,
            max_level: 0,
            ultimate: 0,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![Vec::new()],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: gd_model::clear::ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    fn item(path: &str, slot: Slot) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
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
    }

    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: Box::leak(Box::new(HashMap::new())),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: gd_evaluator::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    /// A tiny fixture: one skill with three level rows (a shape-change
    /// breakpoint at level 2), a mastery bar, and three boots with flat fire
    /// damage.
    fn fixture() -> (StatVocab, Vec<ClassTree>, ItemDb, Build, CharConfig) {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let fire = vocab.intern("offensiveFireModifier");
        let fire_flat_min = vocab.intern("offensiveFireMin");
        let fire_flat_max = vocab.intern("offensiveFireMax");
        let mut mastery = empty_skill();
        mastery.path = "records/skills/playerclass02/_classtraining_class02.dbr".to_string();
        mastery.level_stats = vec![
            vec![],
            vec![(life, 10.0)],
            vec![(life, 25.0)],
            vec![(life, 45.0)],
        ];
        mastery.max_level = 3;
        mastery.ultimate = 3;
        let mut main = empty_skill();
        main.path = "skills/main.dbr".to_string();
        main.type_name = "Skill_Targeted".to_string();
        main.name = "Main".to_string();
        main.max_level = 3;
        main.ultimate = 3;
        main.mastery_req = 3;
        // Level 1: +50 fire%; level 2: +100 flat fire (a shape change);
        // level 3: +100 flat fire more (the same shape as level 2).
        main.level_stats = vec![
            vec![(fire, 50.0)],
            vec![(fire, 50.0), (fire_flat_min, 100.0), (fire_flat_max, 100.0)],
            vec![(fire, 50.0), (fire_flat_min, 200.0), (fire_flat_max, 200.0)],
        ];
        let trees = vec![
            ClassTree {
                id: 2,
                name: "Demo".to_string(),
                mastery,
                skills: vec![main],
            },
            ClassTree {
                id: 5,
                name: "Arc".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut items = ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            ascended_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        };
        for (i, p) in [
            "items/boots-a.dbr",
            "items/boots-b.dbr",
            "items/boots-c.dbr",
        ]
        .iter()
        .enumerate()
        {
            let mut it = item(p, Slot::Feet);
            it.stats = vec![
                (fire_flat_min, 50.0 + i as f32 * 25.0),
                (fire_flat_max, 50.0 + i as f32 * 25.0),
            ];
            items.items.push(it);
            items.by_path.insert(p.to_string(), i as u32);
        }
        items.by_slot[gd_model::items::slot_index(Slot::Feet)] = vec![0, 1, 2];
        let mut build = Build {
            level: 100,
            classes: [2, 5],
            mastery: [3, 0],
            attributes: [10, 10, 10],
            ..Default::default()
        };
        build.skills.points.insert("skills/main.dbr".to_string(), 3);
        build
            .gear
            .items
            .insert(Slot::Feet, "items/boots-a.dbr".to_string());
        let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
        (vocab, trees, items, build, cfg)
    }

    #[test]
    fn slot_removal_delta_matches_the_full_path() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut delta = BuildDelta::new(&ev, build.clone(), cfg.clone());
        let base = evaluate_verified(
            &ev,
            &mut delta,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
        );
        assert!(base.honest, "base state must be honest");
        delta.set_gear_item(Slot::Feet, None);
        let removed = evaluate_verified(
            &ev,
            &mut delta,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
        );
        assert!(removed.honest, "removal state must be honest");
        let mut b = build.clone();
        b.gear.items.remove(&Slot::Feet);
        let full = ev.evaluate_target(&b, Some("skills/main.dbr"), &TargetProfile::default(), &cfg);
        assert!(
            close(
                base.result.dps - removed.result.dps,
                base.result.dps - full.dps
            ),
            "delta and full-path removal deltas must agree: {} vs {}",
            base.result.dps - removed.result.dps,
            base.result.dps - full.dps
        );
        assert!(
            removed.result.dps < base.result.dps,
            "removing damage boots must reduce DPS"
        );
    }

    #[test]
    fn per_point_marginal_marks_the_shape_change_breakpoint() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut violations = Vec::new();
        let ab = ablate_skill(
            &ev,
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
            "skills/main.dbr",
            3,
            "Main",
            0,
            3,
            &mut 0,
            &mut violations,
        );
        assert!(violations.is_empty(), "{violations:?}");
        assert_eq!(ab.steps.len(), 3);
        assert!(!ab.steps[0].breakpoint, "first step has no previous shape");
        assert!(ab.steps[1].breakpoint, "step 2 changes the per-level shape");
        assert!(
            !ab.steps[2].breakpoint,
            "step 3 has the same shape as step 2"
        );
        assert!(ab.steps.iter().all(|s| s.honesty_ok));
    }

    #[test]
    fn alternative_scan_ranks_the_second_best_boots() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let cfg_s = crate::search::SearchConfig {
            classes: [2, 5],
            main_skill: Some("skills/main.dbr".to_string()),
            budget_evals: None,
            ascended_source: crate::search::AscendedSource::Hypothetical,
            ..Default::default()
        };
        let engine = crate::search::SearchEngine::new(ev, cfg_s);
        let base = engine.ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let alt = best_alternative_for_slot(
            &engine.ev,
            &engine,
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
            &base,
            Slot::Feet,
        );
        assert_eq!(alt.item_name, "items/boots-c.dbr");
        assert!(alt.score > 0.0);
        assert!(
            alt.score > alt.chosen_score,
            "the pool's best item outranks the fixed chosen one: {} vs {}",
            alt.score,
            alt.chosen_score
        );
        assert!(alt.chosen_in_pool);
        assert!(alt.honesty_ok);
    }

    #[test]
    fn mastery_unlock_step_reports_the_net_delta() {
        let (vocab, trees, items, build, _cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        // The main skill requires mastery 3; lowering the bar to 2 must drop
        // the skill, so the final-step delta is the skill's own removal.
        let mut allocated = allocated_skills(&build);
        allocated.push(("skills/main.dbr".to_string(), 3));
        let mut violations = Vec::new();
        let ab = ablate_mastery(
            &ev,
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            0,
            "Demo",
            3,
            &allocated,
            &mut 0,
            &mut violations,
        );
        assert!(violations.is_empty(), "{violations:?}");
        let last = ab.steps.last().unwrap();
        assert_eq!(last.from, 2);
        assert_eq!(last.to, 3);
        assert!(last.unlocks.iter().any(|n| n == "Main"));
        assert!(
            last.dps_delta > 0.0,
            "raising the bar to 3 re-enables the skill"
        );
        assert!(last.honesty_ok);
    }

    /// the explain report carries the confidence
    /// block. The demo fixture's percent terms are BARE (no chance pair), so
    /// they route nowhere near the bonus stage and classify without a
    /// flagged damage-pool component at all — the blanket approximation is
    /// gone since the stage is implemented.
    #[test]
    fn explain_report_carries_the_confidence_block() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let engine = crate::search::SearchEngine::new(
            ev,
            crate::search::SearchConfig {
                classes: build.classes,
                ascended_source: crate::search::AscendedSource::Hypothetical,
                ..Default::default()
            },
        );
        let report = build_report(&AblationContext {
            engine: &engine,
            build: &build,
            main_skill: Some("skills/main.dbr"),
            target: &TargetProfile::default(),
            cfg: &cfg,
            rotation: None,
        });
        let c = &report.confidence;
        let rendered = c.render();
        assert!(rendered.contains("confidence:"), "{rendered}");
        assert!(
            !rendered.contains("damage pool skill-side bonus term"),
            "the blanket bonus-term approximation must be gone: {rendered}"
        );
    }

    /// An explicitly unsupported granted skill consumes the grant
    /// report entry (record, mechanic, expected relevance, reason) into an
    /// unsupported confidence component — no duplicated data, no silent
    /// zero.
    #[test]
    fn unsupported_grant_surfaces_as_an_unsupported_component() {
        let (mut vocab, trees, mut items, build, cfg) = fixture();
        // A weapon-pool-attack granted skill: under the non-WPS main skill
        // the grant machinery reports it explicitly unsupported.
        let grant_path = "skills/item_wps.dbr".to_string();
        let mut wps = empty_skill();
        wps.path = grant_path.clone();
        wps.type_name = "Skill_WPAttack".to_string();
        wps.name = "Item WPS".to_string();
        wps.max_level = 2;
        wps.ultimate = 2;
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        wps.level_stats = vec![
            vec![(fire_min, 100.0), (fire_max, 150.0)],
            vec![(fire_min, 200.0), (fire_max, 300.0)],
        ];
        items.grants.skills.insert(grant_path.clone(), wps);
        let boots = build.gear.items.get(&Slot::Feet).cloned().unwrap();
        if let Some(&id) = items.by_path.get(&boots) {
            items.items[id as usize].granted_skills = vec![ItemGrant {
                skill: grant_path.clone(),
                level: GrantLevel::Fixed(2),
                auto_controller: None,
            }];
        }
        let ev = evaluator(&trees, &vocab, &items);
        let engine = crate::search::SearchEngine::new(
            ev,
            crate::search::SearchConfig {
                classes: build.classes,
                ascended_source: crate::search::AscendedSource::Hypothetical,
                ..Default::default()
            },
        );
        let report = build_report(&AblationContext {
            engine: &engine,
            build: &build,
            main_skill: Some("skills/main.dbr"),
            target: &TargetProfile::default(),
            cfg: &cfg,
            rotation: None,
        });
        let comps: Vec<_> = report
            .confidence
            .components()
            .iter()
            .filter(|c| c.record == grant_path)
            .collect();
        assert_eq!(comps.len(), 1, "the grant surfaces exactly once");
        let comp = comps[0];
        assert_eq!(comp.confidence, Confidence::Unsupported);
        assert_eq!(comp.relevance, Relevance::Headline);
        assert!(
            comp.reason.contains("no default-attack filler stream"),
            "the A1 reason is consumed verbatim: {}",
            comp.reason
        );
        assert_eq!(report.confidence.absolute(), Confidence::Unsupported);
        let flags = report.confidence.policy_flags();
        assert!(
            flags
                .iter()
                .any(|f| f.starts_with("BLOCKED: depends on an unsupported mechanism")),
            "{flags:?}"
        );
    }

    /// The mechanics-confidence pipeline is independent of
    /// the field-level audit contract. Field dispositions (coverage.rs) feed
    /// only the data audit (development gate and release warnings);
    /// A3 components are classified from the candidate's MECHANISMS — grants
    /// through the grant report, the damage pool terms, the survival magnitudes.
    /// So an evaluated candidate whose gear carries an audited defensive
    /// field (characterEnergyAbsorptionPercent, consumed on the survival
    /// path after energy absorption became a supported survival input) still
    /// reports BLOCKED for
    /// unsupported grants and FLAGGED for the approximate survival
    /// magnitudes; nothing in that pipeline can vanish when the audit
    /// contract changes a field's disposition.
    #[test]
    fn unsupported_field_dispositions_do_not_silence_the_confidence_pipeline() {
        // Field leg: the former explicitly-unsupported disposition is
        // now Supported; the disposition machinery,
        // not the confidence pipeline, owns that classification.
        let read = gd_model::audit::eval_read_set();
        assert_eq!(
            gd_data::coverage::classify_field("characterEnergyAbsorptionPercent", |n| {
                read.contains(n)
            }),
            gd_data::coverage::FieldSupport::Supported
        );
        // Mechanics leg: an explicitly unsupported granted skill flows
        // through the grant report into the confidence components.
        let (mut vocab, trees, mut items, build, cfg) = fixture();
        let grant_path = "skills/item_wps.dbr".to_string();
        let mut wps = empty_skill();
        wps.path = grant_path.clone();
        wps.type_name = "Skill_WPAttack".to_string();
        wps.name = "Item WPS".to_string();
        wps.max_level = 2;
        wps.ultimate = 2;
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        wps.level_stats = vec![
            vec![(fire_min, 100.0), (fire_max, 150.0)],
            vec![(fire_min, 200.0), (fire_max, 300.0)],
        ];
        items.grants.skills.insert(grant_path.clone(), wps);
        let boots = build.gear.items.get(&Slot::Feet).cloned().unwrap();
        if let Some(&id) = items.by_path.get(&boots) {
            items.items[id as usize].granted_skills = vec![ItemGrant {
                skill: grant_path.clone(),
                level: GrantLevel::Fixed(2),
                auto_controller: None,
            }];
        }
        let ev = evaluator(&trees, &vocab, &items);
        let engine = crate::search::SearchEngine::new(
            ev,
            crate::search::SearchConfig {
                classes: build.classes,
                ascended_source: crate::search::AscendedSource::Hypothetical,
                ..Default::default()
            },
        );
        let report = build_report(&AblationContext {
            engine: &engine,
            build: &build,
            main_skill: Some("skills/main.dbr"),
            target: &TargetProfile::default(),
            cfg: &cfg,
            rotation: None,
        });
        // BLOCKED: the unsupported grant cannot masquerade as trustworthy.
        let flags = report.confidence.policy_flags();
        assert!(
            flags
                .iter()
                .any(|f| f.starts_with("BLOCKED: depends on an unsupported mechanism")),
            "{flags:?}"
        );
        // FLAGGED: survival magnitudes are approximate, so an unconsumed
        // defensive stat on the candidate (energy absorption) still cannot
        // present as validated at the mechanics level.
        let survival = report
            .confidence
            .components()
            .iter()
            .find(|c| c.record == "survival model")
            .expect("the survival component is always classified");
        assert_eq!(survival.confidence, Confidence::Approximate);
        assert!(
            flags
                .iter()
                .any(|f| f.starts_with("FLAGGED: depends on an approximate mechanism")),
            "{flags:?}"
        );
    }

    /// relative semantic: a change that only touches components
    /// shared with the baseline keeps a high relative confidence even
    /// where the absolute report is approximate. The fixture's headline
    /// pool term is approximate; adding one point to a stat-less off-skill
    /// changes nothing in any classified mechanism, so every term cancels
    /// in the delta and the relative confidence is capture-validated.
    #[test]
    fn delta_relative_confidence_stays_high_while_absolute_is_approximate() {
        let (vocab, mut trees, items, mut build, cfg) = fixture();
        let off_path = "skills/off.dbr".to_string();
        let mut off = empty_skill();
        off.path = off_path.clone();
        off.type_name = "Skill_Passive".to_string();
        off.name = "Off".to_string();
        off.max_level = 1;
        off.ultimate = 1;
        off.level_stats = vec![vec![]];
        trees[0].skills.push(off);
        let ev = evaluator(&trees, &vocab, &items);
        let base_result = ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let base = build_confidence_components(&ev, &build, Some("skills/main.dbr"), &base_result);
        let absolute = ConfidenceReport::new(base.clone()).absolute();
        assert_eq!(absolute, Confidence::Approximate);
        build.skills.points.insert(off_path, 1);
        let candidate_result = ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let candidate =
            build_confidence_components(&ev, &build, Some("skills/main.dbr"), &candidate_result);
        assert_eq!(
            relative_confidence_for_delta(&base, &candidate),
            Confidence::CaptureValidated,
            "every classified term cancels in the delta"
        );
    }

    /// Every modeled pet term gets an explicit
    /// confidence component. Permanent summons (no authored lifespan) keep
    /// uptime RuleValidated; a temporary summon under the static default
    /// cadence is Approximate because the real resummon cadence depends on
    /// play.
    #[test]
    fn pet_terms_get_explicit_confidence_components() {
        let (mut vocab, mut trees, items, mut build, cfg) = fixture();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let mut attack = empty_skill();
        attack.path = "skills/pet_attack.dbr".to_string();
        attack.type_name = "Skill_Passive".to_string();
        attack.max_level = 1;
        attack.ultimate = 1;
        attack.level_stats = vec![vec![(phys_min, 100.0)]];
        let mut summon = empty_skill();
        summon.path = "skills/summon.dbr".to_string();
        summon.type_name = "Skill_TargetedSpawnPet".to_string();
        summon.name = "Summon".to_string();
        summon.max_level = 1;
        summon.ultimate = 1;
        // Permanent pet: no authored spawnObjectsTimeToLive.
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: None,
        });
        trees[0].skills.push(summon);
        build
            .skills
            .points
            .insert("skills/summon.dbr".to_string(), 1);

        let ev = evaluator(&trees, &vocab, &items);
        let result = ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        assert!(!result.pets.is_empty(), "the summon must model a pet");
        let comps = build_confidence_components(&ev, &build, Some("skills/main.dbr"), &result);
        let speed = comps
            .iter()
            .find(|c| c.record == "pets" && c.mechanic == "pet attack speed")
            .expect("pet attack speed classified");
        assert_eq!(speed.confidence, Confidence::RuleValidated);
        let crit = comps
            .iter()
            .find(|c| c.record == "pets" && c.mechanic == "pet crit roll")
            .expect("pet crit classified");
        assert_eq!(crit.confidence, Confidence::Modeled);
        let uptime = comps
            .iter()
            .find(|c| c.record == "pets" && c.mechanic == "pet summon uptime")
            .expect("pet uptime classified");
        assert_eq!(uptime.confidence, Confidence::RuleValidated);
        assert!(uptime.reason.contains("permanent by data"));
    }

    /// The temporary-summon variant of the uptime classification: under the
    /// static default cadence the report is honest about the
    /// approximation.
    #[test]
    fn temporary_pet_uptime_is_classified_approximate() {
        let (mut vocab, mut trees, items, mut build, cfg) = fixture();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let cooldown = vocab.intern("skillCooldownTime");
        let mut temp_attack = empty_skill();
        temp_attack.path = "skills/pet_attack2.dbr".to_string();
        temp_attack.type_name = "Skill_Passive".to_string();
        temp_attack.max_level = 1;
        temp_attack.ultimate = 1;
        temp_attack.level_stats = vec![vec![(phys_min, 100.0)]];
        let mut temp = empty_skill();
        temp.path = "skills/temp_summon.dbr".to_string();
        temp.type_name = "Skill_TargetedSpawnPet".to_string();
        temp.name = "Temp".to_string();
        temp.max_level = 1;
        temp.ultimate = 1;
        temp.level_stats = vec![vec![(cooldown, 45.0)]];
        temp.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(temp_attack),
            innate: None,
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: Some(20.0),
            base_oa: None,
        });
        trees[0].skills.push(temp);
        build
            .skills
            .points
            .insert("skills/temp_summon.dbr".to_string(), 1);
        let ev = evaluator(&trees, &vocab, &items);
        let result = ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let comps = build_confidence_components(&ev, &build, Some("skills/main.dbr"), &result);
        let uptime = comps
            .iter()
            .find(|c| c.record == "pets" && c.mechanic == "pet summon uptime")
            .expect("pet uptime classified");
        assert_eq!(uptime.confidence, Confidence::Approximate);
        assert!(uptime.reason.contains("static default cadence"));
    }

    /// The imported build's confidence classification:
    /// the charge count sits on
    /// the Ulzuin breakpoint curve (CaptureValidated), the
    /// Tempest star and the skill-side pool term are Approximate with the
    /// available data, every unsupported grant surfaces as an
    /// Unsupported component, and the absolute confidence cannot
    /// masquerade as validated.
    #[test]
    fn owner_build_confidence_classification_live_data() {
        if std::env::var("GDMM_REAL_TEST").is_err() {
            return;
        }
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).unwrap();
        let mut vocab = gd_model::vocab::StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root");
        let spec: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("fixtures/acceptance/sorcerer_ZP4m7YGZ.json"))
                .expect("acceptance fixture exists"),
        )
        .expect("fixture parses");
        let mut build = gd_model::build_spec::Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("records/skills/playerclass02/grenado1.dbr".to_string()),
            ..Default::default()
        };
        build.mastery = [50, 50];
        build.attributes = [50, 15, 44];
        for (path, points) in spec["skills"].as_object().unwrap() {
            if let Some(p) = points.as_u64() {
                build.skills.points.insert(path.clone(), p as u8);
            }
        }
        if let Some(stars) = spec["devotion_stars"].as_array() {
            for s in stars {
                if let Some(p) = s.as_str() {
                    build.devotions.stars.push(p.to_string());
                }
            }
        }
        for (slot, slot_name) in [
            (gd_model::items::Slot::Amulet, "Amulet"),
            (gd_model::items::Slot::Chest, "Chest"),
            (gd_model::items::Slot::Feet, "Feet"),
            (gd_model::items::Slot::Hands, "Hands"),
            (gd_model::items::Slot::Head, "Head"),
            (gd_model::items::Slot::Legs, "Legs"),
            (gd_model::items::Slot::MainHand, "Main Hand"),
            (gd_model::items::Slot::Medal, "Medal"),
            (gd_model::items::Slot::OffHand, "Off Hand"),
            (gd_model::items::Slot::Relic, "Relic"),
            (gd_model::items::Slot::Ring1, "Ring 1"),
            (gd_model::items::Slot::Ring2, "Ring 2"),
            (gd_model::items::Slot::Shoulders, "Shoulders"),
            (gd_model::items::Slot::Waist, "Waist"),
        ] {
            let Some(entry) = spec["gear"][slot_name].as_object() else {
                continue;
            };
            if let Some(item) = entry.get("item").and_then(|v| v.as_str()) {
                build.gear.items.insert(slot, item.to_string());
            }
            if let Some(prefix) = entry.get("prefix").and_then(|v| v.as_str()) {
                build.gear.prefix.insert(slot, prefix.to_string());
            }
            if let Some(suffix) = entry.get("suffix").and_then(|v| v.as_str()) {
                build.gear.suffix.insert(slot, suffix.to_string());
            }
            if let Some(augment) = entry.get("augment").and_then(|v| v.as_str()) {
                build.gear.augment.insert(slot, augment.to_string());
            }
            if let Some(component) = entry.get("component").and_then(|v| v.as_str()) {
                build.gear.component.insert(slot, component.to_string());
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
            roll_mode: gd_model::rolls::RollMode::Imported,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let cfg =
            gd_model::charsheet::CharConfig::from_allocations(100, build.attributes, build.mastery);
        let result = ev.evaluate_target(
            &build,
            Some("records/skills/playerclass02/grenado1.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let comps = build_confidence_components(
            &ev,
            &build,
            Some("records/skills/playerclass02/grenado1.dbr"),
            &result,
        );
        let by_mechanic = |needle: &str| -> Vec<&ComponentConfidence> {
            comps
                .iter()
                .filter(|c| c.mechanic.contains(needle))
                .collect()
        };
        // The reference Ulzuin sits at or below rank 15, on the pinned curve.
        let charges = by_mechanic("cooldown charges");
        assert_eq!(charges.len(), 1, "{comps:?}");
        assert_eq!(charges[0].confidence, Confidence::CaptureValidated);
        assert_eq!(charges[0].relevance, Relevance::Headline);
        // the Tempest star is an authored chance-gated carrier —
        // its bonus-stage component is Modeled per source (structure
        // confirmed statically), while the sheet-exclusion component stays
        // approximate pending the capture.
        let stage = by_mechanic("chance-gated skill-side bonus stage");
        assert_eq!(stage.len(), 1, "{comps:?}");
        assert_eq!(stage[0].confidence, Confidence::Modeled);
        assert!(stage[0].record.ends_with("tier2_13e.dbr"));
        let tempest = by_mechanic("game sheet excludes this star");
        assert_eq!(tempest.len(), 1, "{comps:?}");
        assert_eq!(tempest[0].confidence, Confidence::Approximate);
        assert!(tempest[0].record.ends_with("tier2_13e.dbr"));
        // Every unsupported grant surfaces with its reason.
        for record in [
            "records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr",
            "records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr",
            "records/skills/itemskills/legendary/item_duelist.dbr",
            "records/skills/itemskills/legendary/item_lightningchain_01.dbr",
            "records/skills/itemskillsgdx1/legendary/stormfield.dbr",
        ] {
            let c = comps.iter().find(|c| c.record == record).expect(record);
            assert_eq!(c.confidence, Confidence::Unsupported);
            assert!(!c.reason.is_empty(), "{record}: reason text present");
            assert_eq!(c.relevance, Relevance::Headline);
        }
        // The product rule: the candidate cannot masquerade as validated.
        let report = ConfidenceReport::new(comps);
        assert_eq!(report.absolute(), Confidence::Unsupported);
        assert!(!report.policy_flags().is_empty());

        // The relative semantic: move one point between two off-skill
        // canister skills (the headline Grenado claim is untouched). Every
        // classified term is shared verbatim with the baseline, so the
        // delta's relative confidence is capture-validated while the
        // absolute stays unsupported.
        let mut candidate_build = build.clone();
        candidate_build
            .skills
            .points
            .remove("records/skills/playerclass02/canisterbomb2.dbr");
        if let Some(p) = candidate_build
            .skills
            .points
            .get_mut("records/skills/playerclass02/canisterbomb1.dbr")
        {
            *p += 1;
        }
        let candidate_result = ev.evaluate_target(
            &candidate_build,
            Some("records/skills/playerclass02/grenado1.dbr"),
            &TargetProfile::default(),
            &cfg,
        );
        let candidate_comps = build_confidence_components(
            &ev,
            &candidate_build,
            Some("records/skills/playerclass02/grenado1.dbr"),
            &candidate_result,
        );
        assert_eq!(
            relative_confidence_for_delta(report.components(), &candidate_comps),
            Confidence::CaptureValidated,
            "a change that only touches validated components keeps a high \
             relative confidence"
        );
    }
}
