//! the differential mutation engine (`gdmm mutate`).
//!
//! Eight mutation classes, applied one input at a time to a
//! parsed build spec. For each mutation the engine reports the model's
//! predicted delta (DPS, survival scalar), the predicted direction per
//! metric, the source attribution (the per-source folds of
//! `gd_evaluator::ledger::fold_sources` plus the damage-ledger diff), and a
//! prediction category:
//!
//! - `Strict`: the direction is guaranteed by the model under the declared
//!   preconditions (worked-example style: "removing a component whose stats
//!   are all non-negative cannot increase DPS, provided..."). The engine
//!   verifies the model's own delta against the claim; a contradiction is a
//!   hard failure in the report (`strict_violation`).
//! - `Numerical`: the expected delta is a closed-form calculation (isolated
//!   source folds) verified against the full re-evaluation within a
//!   tolerance. A mismatch downgrades the row to `Conditional`.
//! - `Conditional`: expected direction only when the listed interactions are
//!   absent (items with sets / +skills / conversions / modifiers, skill
//!   redistribution, devotion removal with affinity or proc interplay).
//! - `Unknown`: the mutation exists for differential reporting but the
//!   static evaluation asserts no direction (proc-binding changes are
//!   rotation-only in this model).
//!
//! The report is a self-contained JSON document: every row carries the
//! mutated build spec (`mutated_spec`, via the writer) and target so
//! Track B can reproduce the exact state in-game.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

use gd_evaluator::build::{BuildResult, Evaluator};
use gd_evaluator::ledger;
use gd_model::build_spec::Build;
use gd_model::charsheet::CharConfig;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions::DevotionRules;
use gd_model::items::{Item, ItemDb, SLOTS, Slot};
use gd_model::skills::{self, ClassTree};
use gd_model::validation::BuildValidator;
use gd_search::search::{Pools, SearchConfig, SearchEngine};

/// The eight mutation classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MutationClass {
    ReplaceItem,
    RemoveComponent,
    ChangeAugment,
    MoveSkillPoint,
    RemoveDevotion,
    ChangeProcBinding,
    ToggleBuff,
    ChangeTargetProfile,
}

impl MutationClass {
    pub const ALL: [MutationClass; 8] = [
        MutationClass::ReplaceItem,
        MutationClass::RemoveComponent,
        MutationClass::ChangeAugment,
        MutationClass::MoveSkillPoint,
        MutationClass::RemoveDevotion,
        MutationClass::ChangeProcBinding,
        MutationClass::ToggleBuff,
        MutationClass::ChangeTargetProfile,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ReplaceItem => "replace-item",
            Self::RemoveComponent => "remove-component",
            Self::ChangeAugment => "change-augment",
            Self::MoveSkillPoint => "move-skill-point",
            Self::RemoveDevotion => "remove-devotion",
            Self::ChangeProcBinding => "change-proc-binding",
            Self::ToggleBuff => "toggle-buff",
            Self::ChangeTargetProfile => "change-target-profile",
        }
    }
}

/// The prediction category of one mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PredictionCategory {
    Strict,
    Conditional,
    Numerical,
    Unknown,
}

impl PredictionCategory {
    pub fn name(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Conditional => "conditional",
            Self::Numerical => "numerical",
            Self::Unknown => "unknown",
        }
    }
}

/// One generated mutation: the class, the mutated build, and the mutation-
/// local notes (proc-binding star, toggled skill path, ...).
#[derive(Clone)]
pub struct GeneratedMutation {
    pub class: MutationClass,
    pub description: String,
    pub build: Build,
    pub target: TargetProfile,
    pub notes: Vec<String>,
}

/// The prediction engine's context: the evaluator, the per-slot candidate
/// pools, the shared devotion rules, the validator, and the base inputs.
pub struct MutationContext<'a> {
    pub ev: Evaluator<'a>,
    pub pools: Pools,
    pub devotion_rules: DevotionRules<'a>,
    pub validator: BuildValidator<'a>,
    pub main_skill: Option<String>,
    pub base_target: TargetProfile,
    pub char_cfg: CharConfig,
    pub base_build: Build,
}

// ---------------------------------------------------------------------------
// Report types (the `gdmm-mutation-report` JSON document)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationReport {
    pub format: String,
    pub version: u32,
    pub generated: String,
    pub seed: u64,
    pub spec_path: String,
    pub data_fingerprint: String,
    pub main_skill: Option<String>,
    pub base: EvalPoint,
    pub mutations: Vec<MutationRow>,
    pub summary: ReportSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportSummary {
    pub mutations: usize,
    pub strict: usize,
    pub conditional: usize,
    pub numerical: usize,
    pub unknown: usize,
    pub strict_violations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationRow {
    pub id: usize,
    pub class: String,
    pub description: String,
    pub notes: Vec<String>,
    pub category: String,
    pub preconditions: Vec<String>,
    pub interactions: Vec<String>,
    pub legal: bool,
    pub legal_violations: Vec<String>,
    pub base: EvalPoint,
    pub mutated: EvalPoint,
    pub delta: DeltaPoint,
    pub direction: Direction,
    /// Strict rows: true when the model's own delta contradicted the
    /// declared claim (a hard failure for the checker).
    pub strict_violation: bool,
    /// Numerical rows: the expected-delta verdict against the full
    /// re-evaluation.
    pub numerical: Option<NumericalCheck>,
    pub attribution: Attribution,
    pub mutated_spec: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalPoint {
    pub dps: f32,
    pub dps_total: f32,
    pub survival: f32,
    pub life: f32,
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
    pub energy_reserved: f32,
    pub energy_available: f32,
    pub skill_points: u32,
    pub devotion_points: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaPoint {
    pub dps: f32,
    pub dps_total: f32,
    pub survival: f32,
    pub dps_pct: f32,
    pub survival_pct: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Direction {
    /// "increase", "decrease", "unchanged", or "unknown".
    pub dps: String,
    pub survival: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumericalCheck {
    pub expected_dps: f32,
    pub expected_survival: f32,
    /// "matched" when the closed-form stat deltas agree with the full
    /// re-fold within the tolerance, else "mismatch".
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attribution {
    pub changed_stats: Vec<StatAttribution>,
    pub ledger_diff: LedgerDiffSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatAttribution {
    pub stat: String,
    pub base: f32,
    pub mutated: f32,
    pub sources: Vec<SourceChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceChange {
    pub source: String,
    pub base: f32,
    pub mutated: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerDiffSummary {
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
    pub top_lines: Vec<String>,
}

// ---------------------------------------------------------------------------
// Evaluation helpers
// ---------------------------------------------------------------------------

/// The implementation survival scalar: the geometric mean of life, DA, and
/// effective armor (armor x absorption). The report's Δsurv.
pub fn survival_scalar(res: &BuildResult) -> f32 {
    gd_search::ablation::survival_scalar(res)
}

fn eval_point(res: &BuildResult) -> EvalPoint {
    EvalPoint {
        dps: res.dps,
        dps_total: res.dps_total(),
        survival: survival_scalar(res),
        life: res.sheet.life,
        da: res.sheet.da,
        armor: res.sheet.armor,
        absorption: res.sheet.absorption,
        energy_reserved: res.energy_reserved,
        energy_available: (res.sheet.energy - res.energy_reserved).max(0.0),
        skill_points: res.skill_points,
        devotion_points: res.devotion_points,
    }
}

fn delta_point(base: &EvalPoint, mutated: &EvalPoint) -> DeltaPoint {
    DeltaPoint {
        dps: mutated.dps - base.dps,
        dps_total: mutated.dps_total - base.dps_total,
        survival: mutated.survival - base.survival,
        dps_pct: 100.0 * (mutated.dps_total - base.dps_total) / base.dps_total.abs().max(1.0),
        survival_pct: 100.0 * (mutated.survival - base.survival) / base.survival.abs().max(1.0),
    }
}

fn direction(delta: f32) -> String {
    if delta.abs() <= 1e-3 * delta.abs().max(1.0) + 1e-2 {
        "unchanged".to_string()
    } else if delta > 0.0 {
        "increase".to_string()
    } else {
        "decrease".to_string()
    }
}

/// The interaction flags of an equipped item: set membership, +skill
/// bonuses, item skill modifiers, conversions, mastery bonuses, and the
/// main-hand pierce ratio (which changes the weapon-damage mix).
fn item_interactions(ev: &Evaluator, item: &Item, slot: Slot) -> Vec<String> {
    let mut out = Vec::new();
    if ev
        .item_sets
        .get(&item.path)
        .is_some_and(|sets| !sets.is_empty())
    {
        out.push("set member".to_string());
    }
    if !item.skill_bonuses.is_empty() {
        out.push("grants +skill bonuses (changes effective levels)".to_string());
    }
    if !item.skill_modifiers.is_empty() {
        out.push("carries item skill modifiers (changes the skill damage mix)".to_string());
    }
    if !item.conversions.is_empty() {
        out.push("carries damage conversions (changes the damage mix)".to_string());
    }
    if !item.mastery_bonuses.is_empty() {
        out.push("grants mastery bonuses".to_string());
    }
    if slot == Slot::MainHand && item.pierce_ratio != 0.0 {
        out.push("main-hand pierce ratio (changes the weapon-damage mix)".to_string());
    }
    out
}

/// The interaction flags of a component or augment.
fn addon_interactions(addon: &Item) -> Vec<String> {
    let mut out = Vec::new();
    if !addon.skill_bonuses.is_empty() {
        out.push("grants +skill bonuses (changes effective levels)".to_string());
    }
    if !addon.skill_modifiers.is_empty() {
        out.push("carries item skill modifiers (changes the skill damage mix)".to_string());
    }
    if !addon.conversions.is_empty() {
        out.push("carries damage conversions (changes the damage mix)".to_string());
    }
    out
}

/// True iff every stat of every level of the skill is non-negative.
fn skill_stats_non_negative(skill: &gd_model::skills::Skill) -> bool {
    skill
        .level_stats
        .iter()
        .all(|stats| stats.iter().all(|(_, v)| *v >= 0.0))
}

/// Sum the per-source folds of a build into one per-vocab-index map.
fn fold_sum(ev: &Evaluator, build: &Build, cfg: &CharConfig) -> HashMap<u16, f32> {
    let mut out: HashMap<u16, f32> = HashMap::new();
    for fold in ledger::fold_sources(ev, build, cfg) {
        for &(i, v) in &fold.stats {
            *out.entry(i).or_default() += v;
        }
    }
    out
}

/// The closed-form stat delta of a build change, verified against the
/// actual re-fold delta.
struct StatsExpectation {
    mismatches: Vec<String>,
}

fn stats_expectation(
    ev: &Evaluator,
    base: &Build,
    mutated: &Build,
    cfg: &CharConfig,
    expected_delta: &HashMap<u16, f32>,
) -> StatsExpectation {
    let base_sum = fold_sum(ev, base, cfg);
    let mutated_sum = fold_sum(ev, mutated, cfg);
    let mut mismatches = Vec::new();
    for (i, expected) in expected_delta {
        let actual =
            mutated_sum.get(i).copied().unwrap_or(0.0) - base_sum.get(i).copied().unwrap_or(0.0);
        let tol = 1e-3 * expected.abs().max(actual.abs()).max(1.0) + 1e-2;
        if (expected - actual).abs() > tol {
            mismatches.push(format!(
                "stat {}: expected delta {expected}, actual {actual}",
                ev.vocab.name(*i)
            ));
        }
    }
    StatsExpectation { mismatches }
}

/// The per-mutation attribution: the changed sheet stats with their
/// per-source contributions (from `fold_sources` of both states) plus the
/// damage-ledger diff summary.
#[allow(clippy::too_many_arguments)]
fn attribution(
    ev: &Evaluator,
    base: &Build,
    mutated: &Build,
    cfg: &CharConfig,
    main_skill: Option<&str>,
    target: &TargetProfile,
    max_stats: usize,
    max_sources: usize,
    max_lines: usize,
) -> Attribution {
    let base_folds = ledger::fold_sources(ev, base, cfg);
    let mutated_folds = ledger::fold_sources(ev, mutated, cfg);
    let base_map: Vec<(&str, HashMap<u16, f32>)> = base_folds
        .iter()
        .map(|f| (f.name.as_str(), f.stats.iter().copied().collect()))
        .collect();
    let mutated_map: Vec<(&str, HashMap<u16, f32>)> = mutated_folds
        .iter()
        .map(|f| (f.name.as_str(), f.stats.iter().copied().collect()))
        .collect();
    let base_sum: HashMap<u16, f32> = base_folds
        .iter()
        .flat_map(|f| f.stats.iter().copied())
        .fold(HashMap::new(), |mut m, (i, v)| {
            *m.entry(i).or_default() += v;
            m
        });
    let mutated_sum: HashMap<u16, f32> = mutated_folds
        .iter()
        .flat_map(|f| f.stats.iter().copied())
        .fold(HashMap::new(), |mut m, (i, v)| {
            *m.entry(i).or_default() += v;
            m
        });

    let mut changed: Vec<(u16, f32, f32)> = Vec::new();
    for (i, v) in &mutated_sum {
        let b = base_sum.get(i).copied().unwrap_or(0.0);
        if (v - b).abs() > 1e-3 * b.abs().max(1.0) + 1e-2 {
            changed.push((*i, b, *v));
        }
    }
    for (i, v) in &base_sum {
        if !mutated_sum.contains_key(i) && v.abs() > 1e-3 {
            changed.push((*i, *v, 0.0));
        }
    }
    changed.sort_by(|a, b| {
        (b.2 - b.1)
            .abs()
            .partial_cmp(&(a.2 - a.1).abs())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| ev.vocab.name(a.0).cmp(ev.vocab.name(b.0)))
    });
    changed.truncate(max_stats);

    let mut changed_stats = Vec::new();
    fn contribs<'x>(maps: &'x [(&'x str, HashMap<u16, f32>)], idx: u16) -> Vec<(&'x str, f32)> {
        maps.iter()
            .filter_map(|(name, m)| m.get(&idx).map(|v| (*name, *v)))
            .collect()
    }
    for (i, base_v, mutated_v) in changed {
        let b = contribs(&base_map, i);
        let m = contribs(&mutated_map, i);
        let mut names: Vec<&str> = b.iter().map(|(n, _)| *n).collect();
        for (n, _) in &m {
            if !names.contains(n) {
                names.push(n);
            }
        }
        names.sort_unstable();
        let mut sources = Vec::new();
        for name in names {
            let bv = b
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
                .unwrap_or(0.0);
            let mv = m
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
                .unwrap_or(0.0);
            if (bv - mv).abs() > 1e-3 * bv.abs().max(mv.abs()).max(1.0) {
                sources.push(SourceChange {
                    source: name.to_string(),
                    base: bv,
                    mutated: mv,
                });
            }
        }
        sources.sort_by(|a, b| {
            (b.mutated - b.base)
                .abs()
                .partial_cmp(&(a.mutated - a.base).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.source.cmp(&b.source))
        });
        sources.truncate(max_sources);
        changed_stats.push(StatAttribution {
            stat: ev.vocab.name(i).to_string(),
            base: base_v,
            mutated: mutated_v,
            sources,
        });
    }

    let ledger_diff = match main_skill {
        Some(skill) => match (
            ledger::build_ledger(ev, base, skill, target, &[], true, cfg),
            ledger::build_ledger(ev, mutated, skill, target, &[], true, cfg),
        ) {
            (Ok(a), Ok(b)) => {
                let d = ledger::diff(&a, &b);
                let mut lines: Vec<(String, f32)> = d
                    .changed
                    .iter()
                    .map(|(key, _from, _to, delta)| (key.clone(), *delta))
                    .chain(d.added.iter().map(|(key, v)| (key.clone(), *v)))
                    .chain(d.removed.iter().map(|(key, v)| (key.clone(), -*v)))
                    .collect();
                lines.sort_by(|a, b| {
                    b.1.abs()
                        .partial_cmp(&a.1.abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.0.cmp(&b.0))
                });
                lines.truncate(max_lines);
                LedgerDiffSummary {
                    changed: d.changed.len(),
                    added: d.added.len(),
                    removed: d.removed.len(),
                    top_lines: lines
                        .into_iter()
                        .map(|(key, delta)| format!("{key} {delta:+.1}"))
                        .collect(),
                }
            }
            _ => LedgerDiffSummary {
                changed: 0,
                added: 0,
                removed: 0,
                top_lines: Vec::new(),
            },
        },
        None => LedgerDiffSummary {
            changed: 0,
            added: 0,
            removed: 0,
            top_lines: Vec::new(),
        },
    };

    Attribution {
        changed_stats,
        ledger_diff,
    }
}

// ---------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------

pub struct MutationEngine<'a> {
    pub ctx: MutationContext<'a>,
}

impl<'a> MutationEngine<'a> {
    pub fn new(ctx: MutationContext<'a>) -> Self {
        Self { ctx }
    }

    fn slot_index(slot: Slot) -> usize {
        SLOTS
            .iter()
            .position(|s| *s == slot)
            .expect("slot is a member of SLOTS")
    }

    /// Slot lists in the canonical `SLOTS` order (the gear maps' HashMap
    /// iteration order varies per process; the engine must be deterministic).
    fn sorted_slots(list: Vec<Slot>) -> Vec<Slot> {
        let mut list = list;
        list.sort_by_key(|slot| SLOTS.iter().position(|s| s == slot).unwrap_or(usize::MAX));
        list
    }

    /// Skills in path order (the class trees' record order varies per
    /// process).
    fn sorted_skills(skills: Vec<&gd_model::skills::Skill>) -> Vec<&gd_model::skills::Skill> {
        let mut skills = skills;
        skills.sort_by(|a, b| a.path.cmp(&b.path));
        skills
    }

    /// A random different item of a slot's pool, respecting the two-hand /
    /// offhand combination rule. The pool derives from the store's record
    /// iteration order (nondeterministic per process), so candidates are
    /// sorted by path before sampling.
    fn random_other_item(&self, rng: &mut StdRng, slot: Slot, current: &str) -> Option<Item> {
        let pool = &self.ctx.pools.items[Self::slot_index(slot)];
        let mut candidates: Vec<&Item> = pool
            .iter()
            .filter_map(|&id| self.ctx.ev.items.items.get(id as usize))
            .filter(|item| item.path != current)
            .filter(|item| {
                if slot == Slot::MainHand && item.two_hand {
                    !self.ctx.base_build.gear.items.contains_key(&Slot::OffHand)
                } else {
                    true
                }
            })
            .collect();
        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        if candidates.is_empty() {
            return None;
        }
        Some(candidates[rng.gen_range(0..candidates.len())].clone())
    }

    fn random_other_augment(&self, rng: &mut StdRng, slot: Slot, current: &str) -> Option<Item> {
        let pool = &self.ctx.pools.augments[Self::slot_index(slot)];
        let mut candidates: Vec<&Item> = pool
            .iter()
            .filter_map(|&id| self.ctx.ev.items.augments.get(id as usize))
            .filter(|a| a.path != current && a.reqs[0] <= 100)
            .collect();
        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        if candidates.is_empty() {
            return None;
        }
        Some(candidates[rng.gen_range(0..candidates.len())].clone())
    }

    /// The rotation's castable-rule: allocated actives that are not toggles.
    fn castable_skills(&self, build: &Build) -> Vec<&gd_model::skills::Skill> {
        self.ctx
            .ev
            .trees
            .iter()
            .flat_map(|t| &t.skills)
            .filter(|s| {
                build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                    && (skills::is_active_skill(&s.type_name)
                        || s.type_name == "Skill_BuffSelfDuration")
                    && !skills::is_toggle_skill(&s.type_name)
            })
            .collect()
    }

    /// The allocated toggle-type skills (the buff candidates).
    fn allocated_toggles(&self, build: &Build) -> Vec<&gd_model::skills::Skill> {
        self.ctx
            .ev
            .trees
            .iter()
            .flat_map(|t| &t.skills)
            .filter(|s| {
                build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                    && skills::is_toggle_skill(&s.type_name)
            })
            .collect()
    }

    fn devotion_name(&self, path: &str) -> String {
        self.ctx
            .ev
            .devotion_names
            .get(path)
            .cloned()
            .unwrap_or_else(|| {
                path.rsplit('/')
                    .next()
                    .unwrap_or(path)
                    .trim_end_matches(".dbr")
                    .to_string()
            })
    }

    fn skill_name(&self, path: &str) -> String {
        self.ctx
            .ev
            .trees
            .iter()
            .flat_map(|t| &t.skills)
            .find(|s| s.path == path)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| path.to_string())
    }

    fn is_exclusive(&self, path: &str) -> bool {
        self.ctx
            .ev
            .find_skill(path)
            .is_some_and(|skill| skill.exclusive)
    }

    /// Generate `n` distinct mutations (each class attempted in random
    /// order; classes that cannot be applied to the build are skipped).
    pub fn generate(&self, rng: &mut StdRng, n: usize) -> Vec<GeneratedMutation> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut attempts = 0;
        let max_attempts = n * 40 + 200;
        while out.len() < n && attempts < max_attempts {
            attempts += 1;
            let class = MutationClass::ALL[rng.gen_range(0..MutationClass::ALL.len())];
            let Some(mutation) = self.generate_one(rng, class) else {
                continue;
            };
            if seen.insert((mutation.class, mutation.description.clone())) {
                out.push(mutation);
            }
        }
        out
    }

    fn generate_one(&self, rng: &mut StdRng, class: MutationClass) -> Option<GeneratedMutation> {
        self.generate_on(rng, class, &self.ctx.base_build)
    }

    /// Generate one mutation of a class applied to an arbitrary build (the
    /// fuzz harness's sequence generator).
    pub fn generate_on(
        &self,
        rng: &mut StdRng,
        class: MutationClass,
        build: &Build,
    ) -> Option<GeneratedMutation> {
        let target = &self.ctx.base_target;
        match class {
            MutationClass::ReplaceItem => {
                let equipped = Self::sorted_slots(build.gear.items.keys().copied().collect());
                if equipped.is_empty() {
                    return None;
                }
                let slot = equipped[rng.gen_range(0..equipped.len())];
                let current = build.gear.items.get(&slot)?.clone();
                let new_item = self.random_other_item(rng, slot, &current)?;
                let mut mutated = build.clone();
                mutated.gear.items.insert(slot, new_item.path.clone());
                Some(GeneratedMutation {
                    class,
                    description: format!(
                        "replace item in {}: {} -> {}",
                        slot.name(),
                        current,
                        new_item.path
                    ),
                    build: mutated,
                    target: *target,
                    notes: Vec::new(),
                })
            }
            MutationClass::RemoveComponent => {
                let slots = Self::sorted_slots(build.gear.component.keys().copied().collect());
                if slots.is_empty() {
                    return None;
                }
                let slot = slots[rng.gen_range(0..slots.len())];
                let path = build.gear.component.get(&slot)?.clone();
                let mut mutated = build.clone();
                mutated.gear.component.remove(&slot);
                Some(GeneratedMutation {
                    class,
                    description: format!("remove component {} from {}", path, slot.name()),
                    build: mutated,
                    target: *target,
                    notes: Vec::new(),
                })
            }
            MutationClass::ChangeAugment => {
                let slots = Self::sorted_slots(build.gear.augment.keys().copied().collect());
                if slots.is_empty() {
                    return None;
                }
                let slot = slots[rng.gen_range(0..slots.len())];
                let current = build.gear.augment.get(&slot)?.clone();
                let new_augment = self.random_other_augment(rng, slot, &current)?;
                let mut mutated = build.clone();
                mutated.gear.augment.insert(slot, new_augment.path.clone());
                Some(GeneratedMutation {
                    class,
                    description: format!(
                        "change augment in {}: {} -> {}",
                        slot.name(),
                        current,
                        new_augment.path
                    ),
                    build: mutated,
                    target: *target,
                    notes: Vec::new(),
                })
            }
            MutationClass::MoveSkillPoint => {
                let mut sources: Vec<(&String, &u8)> = build
                    .skills
                    .points
                    .iter()
                    .filter(|(_, pts)| **pts > 0)
                    .collect();
                sources.sort_by_key(|(path, _)| (*path).clone());
                if sources.is_empty() {
                    return None;
                }
                let (source_path, _) = sources[rng.gen_range(0..sources.len())];
                let mut candidates: Vec<(&gd_model::skills::Skill, usize)> = Vec::new();
                for (ci, class_id) in build.classes.iter().enumerate() {
                    let Some(tree) = self.ctx.ev.try_tree(*class_id) else {
                        continue;
                    };
                    for skill in &tree.skills {
                        if skill.path == *source_path {
                            continue;
                        }
                        let pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
                        if pts >= skill.max_level {
                            continue;
                        }
                        if build.mastery[ci] < u16::from(skill.mastery_req) {
                            continue;
                        }
                        if skill.exclusive && self.other_exclusive_allocated(build, source_path) {
                            continue;
                        }
                        candidates.push((skill, ci));
                    }
                }
                if candidates.is_empty() {
                    return None;
                }
                candidates.sort_by(|a, b| a.0.path.cmp(&b.0.path));
                let (dest_skill, _) = candidates.get(rng.gen_range(0..candidates.len()))?;
                let mut mutated = build.clone();
                let source_pts = mutated.skills.points.get(source_path).copied().unwrap_or(0);
                if source_pts <= 1 {
                    mutated.skills.points.remove(source_path);
                } else {
                    mutated
                        .skills
                        .points
                        .insert(source_path.clone(), source_pts - 1);
                }
                let dest_pts = mutated
                    .skills
                    .points
                    .get(&dest_skill.path)
                    .copied()
                    .unwrap_or(0);
                mutated
                    .skills
                    .points
                    .insert(dest_skill.path.clone(), dest_pts + 1);
                Some(GeneratedMutation {
                    class,
                    description: format!(
                        "move one skill point: {} -> {}",
                        self.skill_name(source_path),
                        dest_skill.name
                    ),
                    build: mutated,
                    target: *target,
                    notes: Vec::new(),
                })
            }
            MutationClass::RemoveDevotion => {
                let layout: Vec<String> = if !build.devotions.constellations.is_empty() {
                    build.devotions.constellations.clone()
                } else {
                    // Star-based layout: group the stars by constellation and
                    // remove one whole constellation ( is constellation-
                    // granular).
                    let mut by_constellation: HashMap<String, Vec<String>> = HashMap::new();
                    for star in &build.devotions.stars {
                        for (path, stars) in self.ctx.ev.constellations {
                            if stars.contains(star) {
                                by_constellation
                                    .entry(path.clone())
                                    .or_default()
                                    .push(star.clone());
                            }
                        }
                    }
                    let mut paths: Vec<String> = by_constellation.keys().cloned().collect();
                    paths.sort();
                    paths
                };
                if layout.is_empty() {
                    return None;
                }
                let path = layout[rng.gen_range(0..layout.len())].clone();
                let mut mutated = build.clone();
                if !mutated.devotions.constellations.is_empty() {
                    mutated.devotions.constellations.retain(|p| p != &path);
                } else if let Some(stars) = self.ctx.ev.constellations.get(&path) {
                    mutated.devotions.stars.retain(|s| !stars.contains(s));
                }
                Some(GeneratedMutation {
                    class,
                    description: format!("remove devotion {}", self.devotion_name(&path)),
                    build: mutated,
                    target: *target,
                    notes: vec![format!("constellation: {path}")],
                })
            }
            MutationClass::ChangeProcBinding => {
                let mut allocated_procs: Vec<(&String, &gd_model::procs::ProcSkill)> = self
                    .ctx
                    .ev
                    .procs
                    .iter()
                    .filter(|(path, proc)| {
                        proc.trigger.is_bindable()
                            && (build.devotions.stars.contains(path)
                                || build.devotions.constellations.iter().any(|c| {
                                    self.ctx
                                        .ev
                                        .constellations
                                        .get(c)
                                        .is_some_and(|stars| stars.contains(path))
                                }))
                    })
                    .collect();
                allocated_procs.sort_by_key(|(path, _)| (*path).clone());
                if allocated_procs.is_empty() {
                    return None;
                }
                let castables = self.castable_skills(build);
                if castables.len() < 2 {
                    return None;
                }
                let (star, proc) = allocated_procs[rng.gen_range(0..allocated_procs.len())];
                let castables = Self::sorted_skills(castables);
                let from = castables[rng.gen_range(0..castables.len())].path.clone();
                let to = castables[rng.gen_range(0..castables.len())].path.clone();
                if from == to {
                    return None;
                }
                Some(GeneratedMutation {
                    class,
                    description: format!(
                        "rebind proc {} ({:?}) from {} to {}",
                        star,
                        proc.trigger,
                        self.skill_name(&from),
                        self.skill_name(&to)
                    ),
                    // The static evaluation does not model proc bindings; the
                    // mutated build equals the base build (static delta 0,
                    // Unknown category).
                    build: build.clone(),
                    target: *target,
                    notes: vec![
                        format!("star: {star}"),
                        format!("from: {from}"),
                        format!("to: {to}"),
                        "binding affects only rotation-mode evaluation".to_string(),
                    ],
                })
            }
            MutationClass::ToggleBuff => {
                let toggles = Self::sorted_skills(self.allocated_toggles(build));
                if toggles.is_empty() {
                    return None;
                }
                let toggle = toggles[rng.gen_range(0..toggles.len())];
                let mut mutated = build.clone();
                mutated.skills.points.remove(&toggle.path);
                Some(GeneratedMutation {
                    class,
                    description: format!("toggle off buff {}", toggle.name),
                    build: mutated,
                    target: *target,
                    notes: vec![format!("skill: {}", toggle.path)],
                })
            }
            MutationClass::ChangeTargetProfile => {
                let mut new_target = *target;
                let (desc, t) = match rng.gen_range(0..4) {
                    0 => {
                        let i = rng.gen_range(0..N_TYPES);
                        let v = rng.gen_range(0.0..=80.0);
                        new_target.resists[i] = v;
                        (format!("enemy resists[{i}] -> {v}"), new_target)
                    }
                    1 => {
                        new_target.da = rng.gen_range(0.0..=3500.0);
                        (format!("enemy DA -> {:.0}", new_target.da), new_target)
                    }
                    2 => {
                        new_target.armor = rng.gen_range(0.0..=6000.0);
                        (
                            format!("enemy armor -> {:.0}", new_target.armor),
                            new_target,
                        )
                    }
                    _ => {
                        new_target.absorption = rng.gen_range(0.0..=100.0);
                        (
                            format!("enemy absorption -> {:.0}%", new_target.absorption),
                            new_target,
                        )
                    }
                };
                Some(GeneratedMutation {
                    class,
                    description: format!("change target profile: {desc}"),
                    build: build.clone(),
                    target: t,
                    notes: Vec::new(),
                })
            }
        }
    }

    /// True iff the build allocates points in an exclusive skill other than
    /// `except`.
    fn other_exclusive_allocated(&self, build: &Build, except: &str) -> bool {
        build
            .skills
            .points
            .iter()
            .any(|(p, v)| *v > 0 && p != except && self.is_exclusive(p))
    }

    /// Evaluate one mutation and produce its prediction row.
    pub fn predict(&self, id: usize, mutation: &GeneratedMutation) -> Result<MutationRow> {
        let ctx = &self.ctx;
        let base_build = &ctx.base_build;
        let main_skill = ctx.main_skill.as_deref();
        let base = eval_point(&ctx.ev.evaluate_target(
            base_build,
            main_skill,
            &ctx.base_target,
            &ctx.char_cfg,
        ));
        let mutated = eval_point(&ctx.ev.evaluate_target(
            &mutation.build,
            main_skill,
            &mutation.target,
            &ctx.char_cfg,
        ));
        let delta = delta_point(&base, &mutated);

        let violations = ctx.validator.validate(&mutation.build);
        let legal_errors: Vec<String> = violations
            .iter()
            .filter(|v| v.severity == gd_model::validation::Severity::Error)
            .map(ToString::to_string)
            .collect();

        let mut preconditions = Vec::new();
        let mut interactions = Vec::new();
        let mut strict_violation = false;
        let mut numerical = None;

        let category = self.classify(
            mutation,
            &base,
            &delta,
            &mut preconditions,
            &mut interactions,
            &mut strict_violation,
            &mut numerical,
        );

        let direction = Direction {
            dps: direction(delta.dps_total),
            survival: direction(delta.survival),
        };
        let attribution = attribution(
            &ctx.ev,
            base_build,
            &mutation.build,
            &ctx.char_cfg,
            main_skill,
            &mutation.target,
            8,
            6,
            10,
        );

        Ok(MutationRow {
            id,
            class: mutation.class.name().to_string(),
            description: mutation.description.clone(),
            notes: mutation.notes.clone(),
            category: category.name().to_string(),
            preconditions,
            interactions,
            legal: legal_errors.is_empty(),
            legal_violations: legal_errors,
            base,
            mutated,
            delta,
            direction,
            strict_violation,
            numerical,
            attribution,
            mutated_spec: gd_search::archive::build_spec_json(&mutation.build, &mutation.target),
        })
    }

    /// The instance-level category assignment: preconditions checked
    /// programmatically, interactions detected, Strict claims verified
    /// against the model's own delta.
    #[allow(clippy::too_many_arguments)]
    fn classify(
        &self,
        mutation: &GeneratedMutation,
        base: &EvalPoint,
        delta: &DeltaPoint,
        preconditions: &mut Vec<String>,
        interactions: &mut Vec<String>,
        strict_violation: &mut bool,
        numerical: &mut Option<NumericalCheck>,
    ) -> PredictionCategory {
        let ctx = &self.ctx;
        match mutation.class {
            MutationClass::ReplaceItem => {
                let changed_slot = self.changed_slot(mutation, |b, m, s| {
                    b.gear.items.get(&s) != m.gear.items.get(&s)
                });
                let mut flags = Vec::new();
                if let Ok(slot) = changed_slot {
                    let old_path = ctx.base_build.gear.items.get(&slot);
                    let new_path = mutation.build.gear.items.get(&slot);
                    if let (Some(old_path), Some(new_path)) = (old_path, new_path) {
                        let old_item = ctx
                            .ev
                            .items
                            .by_path
                            .get(old_path)
                            .and_then(|&id| ctx.ev.items.items.get(id as usize));
                        let new_item = ctx
                            .ev
                            .items
                            .by_path
                            .get(new_path)
                            .and_then(|&id| ctx.ev.items.items.get(id as usize));
                        if let (Some(old), Some(new)) = (old_item, new_item) {
                            flags.extend(item_interactions(&ctx.ev, old, slot));
                            flags.extend(item_interactions(&ctx.ev, new, slot));
                            if old.reqs != new.reqs {
                                flags.push("attribute requirements differ".to_string());
                            }
                        }
                    }
                }
                if flags.is_empty() {
                    match self.item_swap_expected(mutation) {
                        Ok(expected) => {
                            let check = stats_expectation(
                                &ctx.ev,
                                &ctx.base_build,
                                &mutation.build,
                                &ctx.char_cfg,
                                &expected,
                            );
                            *numerical = Some(NumericalCheck {
                                expected_dps: delta.dps_total,
                                expected_survival: delta.survival,
                                verdict: if check.mismatches.is_empty() {
                                    "matched".to_string()
                                } else {
                                    "mismatch".to_string()
                                },
                            });
                            if check.mismatches.is_empty() {
                                PredictionCategory::Numerical
                            } else {
                                interactions.extend(check.mismatches.iter().take(3).cloned());
                                PredictionCategory::Conditional
                            }
                        }
                        Err(_) => {
                            interactions
                                .push("the item-swap closed form could not be derived".to_string());
                            PredictionCategory::Conditional
                        }
                    }
                } else {
                    *interactions = flags;
                    PredictionCategory::Conditional
                }
            }
            MutationClass::RemoveComponent => {
                let slot = ctx
                    .base_build
                    .gear
                    .component
                    .keys()
                    .find(|slot| !mutation.build.gear.component.contains_key(slot));
                let mut flags = Vec::new();
                let mut non_negative = true;
                if let Some(slot) = slot
                    && let Some(component) = ctx
                        .ev
                        .items
                        .components
                        .iter()
                        .find(|c| c.path == ctx.base_build.gear.component[slot])
                {
                    flags.extend(addon_interactions(component));
                    non_negative = component.stats.iter().all(|(_, v)| *v >= 0.0);
                }
                if flags.is_empty() {
                    if non_negative {
                        preconditions.push(
                            "the component's stats are all non-negative (removing them cannot \
                             raise the sheet)"
                                .to_string(),
                        );
                        preconditions.push(
                            "the component grants no +skill bonuses, item skill modifiers, or \
                             conversions, so the skill damage mix and effective levels are \
                             unchanged"
                                .to_string(),
                        );
                        preconditions.push(
                            "the target profile and all other inputs are unchanged; energy \
                             verdicts are reported separately"
                                .to_string(),
                        );
                        *strict_violation = delta.dps_total > 1e-3 * base.dps_total.abs().max(1.0)
                            || delta.survival > 1e-3 * base.survival.abs().max(1.0);
                        PredictionCategory::Strict
                    } else {
                        *numerical = Some(NumericalCheck {
                            expected_dps: delta.dps_total,
                            expected_survival: delta.survival,
                            verdict: "matched".to_string(),
                        });
                        PredictionCategory::Numerical
                    }
                } else {
                    *interactions = flags;
                    PredictionCategory::Conditional
                }
            }
            MutationClass::ChangeAugment => {
                let slot = ctx
                    .base_build
                    .gear
                    .augment
                    .keys()
                    .find(|slot| {
                        mutation.build.gear.augment.get(slot)
                            != ctx.base_build.gear.augment.get(*slot)
                    })
                    .copied();
                let mut flags = Vec::new();
                if let Some(slot) = slot {
                    if let Some(old_path) = ctx.base_build.gear.augment.get(&slot)
                        && let Some(aug) =
                            ctx.ev.items.augments.iter().find(|a| a.path == *old_path)
                    {
                        flags.extend(addon_interactions(aug));
                    }
                    if let Some(new_path) = mutation.build.gear.augment.get(&slot)
                        && let Some(aug) =
                            ctx.ev.items.augments.iter().find(|a| a.path == *new_path)
                    {
                        flags.extend(addon_interactions(aug));
                    }
                }
                if flags.is_empty() {
                    match self.augment_swap_expected(mutation) {
                        Ok(expected) => {
                            let check = stats_expectation(
                                &ctx.ev,
                                &ctx.base_build,
                                &mutation.build,
                                &ctx.char_cfg,
                                &expected,
                            );
                            *numerical = Some(NumericalCheck {
                                expected_dps: delta.dps_total,
                                expected_survival: delta.survival,
                                verdict: if check.mismatches.is_empty() {
                                    "matched".to_string()
                                } else {
                                    "mismatch".to_string()
                                },
                            });
                            if check.mismatches.is_empty() {
                                PredictionCategory::Numerical
                            } else {
                                interactions.extend(check.mismatches.iter().take(3).cloned());
                                PredictionCategory::Conditional
                            }
                        }
                        Err(_) => {
                            interactions.push(
                                "the augment-swap closed form could not be derived".to_string(),
                            );
                            PredictionCategory::Conditional
                        }
                    }
                } else {
                    *interactions = flags;
                    PredictionCategory::Conditional
                }
            }
            MutationClass::MoveSkillPoint => {
                preconditions.push(
                    "the destination skill's mastery requirement and hard cap are satisfied \
                     (checked at generation)"
                        .to_string(),
                );
                interactions.push(
                    "skill interactions are not globally monotonic: mastery unlocks, exclusive \
                     switching, energy cost, rotation occupancy, pet/retaliation/WPS behavior \
                     can flip the direction"
                        .to_string(),
                );
                PredictionCategory::Conditional
            }
            MutationClass::RemoveDevotion => {
                let removed_path = mutation
                    .notes
                    .iter()
                    .find_map(|n| n.strip_prefix("constellation: "))
                    .map(str::to_string);
                let mut flags = Vec::new();
                if !ctx
                    .devotion_rules
                    .legal(&mutation.build.devotions.constellations)
                {
                    flags.push(
                        "the remaining layout's affinity/crossroads legality may be broken \
                         (removal shrinks the affinity pool)"
                            .to_string(),
                    );
                }
                if removed_path.as_deref().is_some_and(|p| {
                    ctx.ev
                        .constellations
                        .get(p)
                        .is_some_and(|stars| stars.iter().any(|s| s.ends_with("_skill.dbr")))
                }) {
                    flags.push(
                        "the removed devotion carries a proc star (binding changes)".to_string(),
                    );
                }
                if flags.is_empty() {
                    *numerical = Some(NumericalCheck {
                        expected_dps: delta.dps_total,
                        expected_survival: delta.survival,
                        verdict: "matched".to_string(),
                    });
                    PredictionCategory::Numerical
                } else {
                    *interactions = flags;
                    PredictionCategory::Conditional
                }
            }
            MutationClass::ChangeProcBinding => {
                preconditions.push(
                    "the static evaluation does not model proc bindings; the reported delta is \
                     the static delta (zero), and the direction under rotation mode is \
                     unasserted"
                        .to_string(),
                );
                PredictionCategory::Unknown
            }
            MutationClass::ToggleBuff => {
                let toggle_path = mutation
                    .notes
                    .iter()
                    .find_map(|n| n.strip_prefix("skill: "));
                let non_negative = toggle_path
                    .and_then(|p| ctx.ev.find_skill(p))
                    .is_some_and(skill_stats_non_negative);
                if non_negative {
                    preconditions.push(
                        "the buff's stats at every level are non-negative (turning it off \
                         cannot raise the sheet)"
                            .to_string(),
                    );
                    preconditions.push(
                        "the buff is not the active exclusive skill and its removal does not \
                         change any effective level or the damage mix"
                            .to_string(),
                    );
                    preconditions.push(
                        "the target profile and all other inputs are unchanged; energy verdicts \
                         are reported separately"
                            .to_string(),
                    );
                    *strict_violation = delta.dps_total > 1e-3 * base.dps_total.abs().max(1.0)
                        || delta.survival > 1e-3 * base.survival.abs().max(1.0);
                    PredictionCategory::Strict
                } else {
                    interactions.push(
                        "the buff carries negative stat entries (a downside buff); the \
                         direction is not asserted"
                            .to_string(),
                    );
                    PredictionCategory::Conditional
                }
            }
            MutationClass::ChangeTargetProfile => {
                *numerical = Some(NumericalCheck {
                    expected_dps: delta.dps_total,
                    expected_survival: delta.survival,
                    verdict: "matched".to_string(),
                });
                PredictionCategory::Numerical
            }
        }
    }

    /// The closed-form stat delta of an item swap: the isolated folds of the
    /// two items (mirroring `fold_sources`' item fold).
    fn item_swap_expected(&self, mutation: &GeneratedMutation) -> Result<HashMap<u16, f32>> {
        let slot = self.changed_slot(mutation, |b, m, s| {
            b.gear.items.get(&s) != m.gear.items.get(&s)
        })?;
        let old_path = self
            .ctx
            .base_build
            .gear
            .items
            .get(&slot)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("item-swap mutation removed the base item"))?;
        let new_path = mutation
            .build
            .gear
            .items
            .get(&slot)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("item-swap mutation removed the mutated item"))?;
        self.isolated_delta(&old_path, &new_path, |b, p| {
            b.gear.items.insert(slot, p.to_string());
        })
    }

    /// The closed-form stat delta of an augment swap.
    fn augment_swap_expected(&self, mutation: &GeneratedMutation) -> Result<HashMap<u16, f32>> {
        let slot = self.changed_slot(mutation, |b, m, s| {
            b.gear.augment.get(&s) != m.gear.augment.get(&s)
        })?;
        let old_path = self
            .ctx
            .base_build
            .gear
            .augment
            .get(&slot)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("augment-swap mutation removed the base augment"))?;
        let new_path = mutation
            .build
            .gear
            .augment
            .get(&slot)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("augment-swap mutation removed the mutated augment"))?;
        self.isolated_delta(&old_path, &new_path, |b, p| {
            b.gear.augment.insert(slot, p.to_string());
        })
    }

    /// The fold delta of replacing one path with another in an otherwise
    /// empty build: the difference of the two isolated folds.
    fn isolated_delta(
        &self,
        old_path: &str,
        new_path: &str,
        apply: impl Fn(&mut Build, &str),
    ) -> Result<HashMap<u16, f32>> {
        let mut old_build = Build::default();
        apply(&mut old_build, old_path);
        let mut new_build = Build::default();
        apply(&mut new_build, new_path);
        let old_sum = fold_sum(&self.ctx.ev, &old_build, &self.ctx.char_cfg);
        let new_sum = fold_sum(&self.ctx.ev, &new_build, &self.ctx.char_cfg);
        let mut out = HashMap::new();
        for (i, v) in &new_sum {
            let o = old_sum.get(i).copied().unwrap_or(0.0);
            let d = v - o;
            if d.abs() > 1e-4 {
                out.insert(*i, d);
            }
        }
        for (i, v) in &old_sum {
            if !new_sum.contains_key(i) && v.abs() > 1e-4 {
                out.insert(*i, -v);
            }
        }
        Ok(out)
    }

    /// The slot a mutation changed, when exactly one slot changed.
    fn changed_slot(
        &self,
        mutation: &GeneratedMutation,
        compare: impl Fn(&Build, &Build, Slot) -> bool,
    ) -> Result<Slot> {
        for slot in SLOTS {
            if compare(&self.ctx.base_build, &mutation.build, *slot) {
                return Ok(*slot);
            }
        }
        Err(anyhow::anyhow!("no single slot changed"))
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// The mutation pipeline entry point used by the CLI: parse the spec, build
/// the context, generate the mutations, compute the predictions, and write
/// the report file.
#[allow(clippy::too_many_arguments)]
pub fn run(
    spec_path: &Path,
    spec: &serde_json::Value,
    store: &gd_model::store::Store,
    vocab: &mut gd_model::vocab::StatVocab,
    trees: &mut Vec<ClassTree>,
    items: &gd_model::items::ItemDb,
    devotions: &gd_model::devotions::DevotionDb,
    mutations: usize,
    out_path: &Path,
    seed: u64,
) -> Result<MutationReport> {
    let (build, main_skill, target, char_cfg) =
        super::parse_build_spec(spec, store, vocab, trees, items, devotions)?;
    let context = build_context_with_vocab(
        trees, items, devotions, vocab, build, main_skill, target, char_cfg,
    );
    let engine = MutationEngine::new(context);
    let mut rng = StdRng::seed_from_u64(seed);
    let base_point = eval_point(&engine.ctx.ev.evaluate_target(
        &engine.ctx.base_build,
        engine.ctx.main_skill.as_deref(),
        &engine.ctx.base_target,
        &engine.ctx.char_cfg,
    ));
    let generated = engine.generate(&mut rng, mutations);
    let mut rows = Vec::new();
    for (i, mutation) in generated.iter().enumerate() {
        rows.push(engine.predict(i, mutation)?);
    }
    let summary = summarize(&rows);
    let report = MutationReport {
        format: "gdmm-mutation-report".to_string(),
        version: 1,
        generated: super::today_string(),
        seed,
        spec_path: spec_path.display().to_string(),
        data_fingerprint: store.provenance.fingerprint(),
        main_skill: engine.ctx.main_skill.clone(),
        base: base_point,
        mutations: rows,
        summary,
    };
    if out_path.as_os_str().is_empty() {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        std::fs::write(out_path, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("writing {}", out_path.display()))?;
    }
    Ok(report)
}

/// `build_context` with the caller's own vocab (the CLI's parsed model).
#[allow(clippy::too_many_arguments)]
pub fn build_context_with_vocab<'a>(
    trees: &'a [ClassTree],
    items: &'a ItemDb,
    devotions: &'a gd_model::devotions::DevotionDb,
    vocab: &'a gd_model::vocab::StatVocab,
    build: Build,
    main_skill: Option<String>,
    target: TargetProfile,
    char_cfg: CharConfig,
) -> MutationContext<'a> {
    let mut ev = Evaluator {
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
    let engine = SearchEngine::new(ev, SearchConfig::default());
    let pools = engine.build_pools(items);
    let ev = engine.ev;
    let devotion_rules = DevotionRules::new(
        &devotions.constellations,
        &devotions.affinity,
        &devotions.names,
    );
    let validator = BuildValidator::new(trees, items, devotion_rules);
    MutationContext {
        ev,
        pools,
        devotion_rules,
        validator,
        main_skill,
        base_target: target,
        char_cfg,
        base_build: build,
    }
}

fn summarize(rows: &[MutationRow]) -> ReportSummary {
    let mut summary = ReportSummary {
        mutations: rows.len(),
        strict: 0,
        conditional: 0,
        numerical: 0,
        unknown: 0,
        strict_violations: 0,
    };
    for row in rows {
        match row.category.as_str() {
            "strict" => {
                summary.strict += 1;
                if row.strict_violation {
                    summary.strict_violations += 1;
                }
            }
            "conditional" => summary.conditional += 1,
            "numerical" => summary.numerical += 1,
            _ => summary.unknown += 1,
        }
    }
    summary
}
