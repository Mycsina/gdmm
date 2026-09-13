//! Search benchmark harness + exact small-instance solver.
//!
//! The harness measures the current search pipeline (restarts -> skills_exact
//! -> devotions_beam -> attributes_exact -> gear beam -> set repair -> affix
//! picking -> spend_remaining) on a library of instances whose optima are
//! established by brute-force enumeration:
//!
//! - **Restricted instances**: one mastery + ten skills + no gear (R1); gear
//!   added (four slots x 20 candidates, R2); one devotion region (R3); the
//!   full restricted instance (R4); interactions added one at a time: the
//!   one-exclusive rule + toggle energy reserve (R5), cast-time-limited
//!   spam + cast speed (R6), damage conversion (R7), gear attribute
//!   requirements (R8). No procs, no conversion in the base instances.
//! - **Archetype-derived instances**: the fixture mechanics at reduced
//!   scale (so optima are computable): cooldown caster, spam caster,
//!   channeled, WPS pool with renormalization, default-attack replacer,
//!   DoT, pet, retaliation RATA, shapeshift form. The static two-skill
//!   rotation fixture is deliberately not in the search-benchmark library:
//!   the current pipeline scores one main skill (rotation scheduling is
//!   outside this library), so no search-visible optimum exists for it.
//! - **One full-scale instance** (`full-scale-grenado`): real data, full
//!   budgets, no known optimum — time-quality curves only. Materialized by
//!   the CLI, not by this module.
//!
//! Every instance defines its own space — classes, skill tree, skill point
//! budget, attribute budget, devotion region + budget, gear candidates,
//! target, constraints. The search pipeline is run on the instance by
//! scoping `SearchConfig` with the instance's budgets (the `skill_budget` /
//! `attribute_budget` / `devotion_budget` knobs; `None` keeps the level-100
//! behavior, so ordinary searches are untouched). The exhaustive solver
//! enumerates the same space: every legal (mastery, skills) allocation x
//! (attributes) x (gear combination) x (devotion layout), evaluated exactly
//! by the evaluator. The optimum + solver runtime are stored in a fixture
//! table (`fixtures/bench/optima.json`) and read back by the harness and
//! the regression tests.
//!
//! Metrics recorded per instance (the documented list): best objective at
//! 1 s / 10 s / 60 s; optimality gap where known; feasible-solution time;
//! feasibility rate; variance over 30 seeds; unique nondominated solutions;
//! evaluations per second; cache hit rate (0 until — the counter is
//! wired in `SearchOutcome::cache_hits`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::allocator::{gear_requirements_met, rank_build};
use crate::search::{Baseline, Objective, SearchConfig, SearchEngine};
use gd_evaluator::build::{Build, Evaluator, SkillPoints};
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet::{self, CharConfig};
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions::DevotionRules;
use gd_model::items::{Classification, Item, ItemDb, Slot};
use gd_model::skills::{ClassTree, Skill};
use gd_model::vocab::{SparseStat, StatVocab};

/// Identifies the evaluator/model semantics an optima table was computed
/// under. A table whose fingerprint differs from the current binary's is
/// stale (the evaluator changed since the optima were solved) and must be
/// regenerated with `gdmm bench --exhaustive --write-table`.
pub const BENCH_FINGERPRINT: &str = "gdmm-m21-block-recovery-source-leech-v1";

/// The instance family, for reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// The restricted synthetic instances with known optima.
    Restricted,
    /// Reduced-scale archetype-derived instances with known optima.
    Archetype,
    /// The real-data full-scale instance (no known optimum).
    FullScale,
}

/// A synthetic evaluator model: the class trees, gear candidates, and the
/// one devotion region the instance is defined over.
pub struct SyntheticModel {
    pub vocab: StatVocab,
    pub trees: Vec<ClassTree>,
    pub items: ItemDb,
    pub constellations: HashMap<String, Vec<String>>,
    pub affinity: HashMap<String, [(f32, f32); 5]>,
    pub star_stats: HashMap<String, Vec<SparseStat>>,
    pub devotion_names: HashMap<String, String>,
    /// Proc metadata (empty in the synthetic instances; the real-data
    /// full-scale instance parses it from the game data).
    pub procs: HashMap<String, gd_model::procs::ProcSkill>,
}

/// One benchmark instance: the full definition of the space the search and
/// the exhaustive solver both operate on.
pub struct Instance {
    pub name: String,
    pub family: Family,
    pub description: String,
    pub classes: [u8; 2],
    pub main_skill: String,
    pub level: u32,
    /// Skill/mastery point budget (the search's skill phase is scoped to it).
    pub skill_budget: u32,
    /// Attribute point budget (0 = the single zero distribution; the search's
    /// attribute phase is scoped to it).
    pub attribute_budget: u32,
    /// Devotion star-point budget.
    pub devotion_budget: u32,
    /// Gear slots the instance's candidates fill (empty = no gear).
    pub gear_slots: Vec<Slot>,
    pub constraints: BuildConstraints,
    pub target: TargetProfile,
    /// The synthetic model; `None` for the real-data full-scale instance.
    pub synthetic: Option<SyntheticModel>,
}

impl Instance {
    /// The evaluator over the instance's synthetic model.
    pub fn evaluator(&self) -> Evaluator<'_> {
        let m = self.synthetic.as_ref().expect("synthetic instance");
        let mut ev = Evaluator {
            trees: &m.trees,
            items: &m.items,
            vocab: &m.vocab,
            constellations: &m.constellations,
            star_stats: &m.star_stats,
            affinity: &m.affinity,
            devotion_names: &m.devotion_names,
            procs: &m.procs,
            sets: &m.items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: charsheet::sheet_refs(&m.vocab),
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

    /// The search configuration for this instance at a timeout and seed.
    /// `rotation` enables rotation-mode evaluation (the action stream
    /// replaces the static rate DPS). The archive is always enabled for
    /// bench runs: the reported unique-nondominated metric is the archive's
    /// unique count.
    pub fn search_config(&self, timeout: Duration, seed: u64, rotation: bool) -> SearchConfig {
        SearchConfig {
            classes: self.classes,
            main_skill: Some(self.main_skill.clone()),
            budget_evals: None,
            objective: Objective::Dps,
            baseline: Baseline::default(),
            constraints: self.constraints.clone(),
            level: self.level,
            enemy_resist: self.target.resists,
            enemy_da: self.target.da,
            enemy_armor: self.target.armor,
            enemy_absorption: self.target.absorption,
            enemy_freeze_eligible: self.target.freeze_eligible,
            enemy_pack_size: 1.0,
            enemy_pack_radius: 6.0,
            beam_width: 64,
            timeout,
            top_n: 3,
            seed,
            roll_mode: gd_model::rolls::RollMode::Nominal,
            skill_budget: Some(self.skill_budget),
            attribute_budget: Some(self.attribute_budget),
            devotion_budget: Some(self.devotion_budget),
            rotation: rotation.then(gd_rotation::RotationConfig::default),
            execution_profiles: Vec::new(),
            execution_aggregation: None,
            execution_primary_target: None,
            execution_primary: None,
            execution_floor: None,
            search_mode: crate::alns::SearchMode::Coordinate,
            kernel_repair: None,
            archive: Some(crate::archive::ArchiveConfig::default()),
            frontier_schema: None,
            frontier_cost_weights: None,
            frontier_baseline: None,
            diverse: None,
            initial_build: None,
            initial_candidate: None,
            preserve_initial_build: false,
            init_budget_seconds: None,
            locked_items: Vec::new(),
            item_pool: None,
            search_source: crate::search::SearchSource::Hypothetical,
            policy: None,
            improve_subsystems: None,
            optimize_replacements_only: false,
        }
    }

    /// The instance's score of a build result: the build's own DPS plus the
    /// pet DPS terms (matching the fixture row definition). The search's
    /// objective reads the same total (`BuildResult::dps_total`), so the
    /// measured best and the search's own rank agree on pet instances.
    fn score(&self, result: &gd_evaluator::build::BuildResult) -> f32 {
        result.dps_total()
    }

    /// Clamp a search-produced build back into the instance's space: the
    /// skill allocator can transiently hold a mastery bar above its cap when
    /// the random init overflows a small budget (the folded stats equal the
    /// cap's, so the objective is unchanged — this only fixes the bookkeeping
    /// before the build is measured).
    pub fn clamp_to_space(&self, build: &mut Build) {
        let m = self.synthetic.as_ref().expect("synthetic instance");
        for (ci, &class) in self.classes.iter().enumerate() {
            let cap = m
                .trees
                .iter()
                .find(|t| t.id == class)
                .map(|t| t.mastery.max_level);
            if let Some(cap) = cap {
                build.mastery[ci] = build.mastery[ci].min(u16::from(cap));
            }
        }
    }
}

/// The devotion legality rules of an instance (shared by the solver and the
/// validator semantics).
fn devotion_rules(inst: &Instance) -> DevotionRules<'_> {
    let m = inst.synthetic.as_ref().expect("synthetic instance");
    DevotionRules {
        constellations: &m.constellations,
        affinity: &m.affinity,
        names: &m.devotion_names,
        budget: inst.devotion_budget,
    }
}

// ---------------------------------------------------------------------------
// Synthetic model builders
// ---------------------------------------------------------------------------

pub(crate) fn skill(
    path: &str,
    type_name: &str,
    max_level: u8,
    ultimate: u8,
    mastery_req: u8,
    exclusive: bool,
    level_stats: Vec<Vec<SparseStat>>,
) -> Skill {
    Skill {
        path: path.to_string(),
        type_name: type_name.to_string(),
        name: path.to_string(),
        tier: 0,
        mastery_req,
        max_level,
        ultimate,
        links: Vec::new(),
        modifiers: Vec::new(),
        conversions: Vec::new(),
        level_stats,
        pet_debuff: None,
        exclusive,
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

pub(crate) fn mastery(path: &str, max_level: u8, level_stats: Vec<Vec<SparseStat>>) -> Skill {
    skill(
        path,
        "Skill_Mastery",
        max_level,
        max_level,
        0,
        false,
        level_stats,
    )
}

/// A degenerate second tree: empty skills and a zero-cap mastery bar so the
/// instance has exactly one investable mastery (the restricted shape) but
/// still satisfies the two-class `Build` model. The bar's stats are a single
/// empty entry: `fold_skills_scoped` indexes it only when points > 0, and the
/// random init can transiently hold points there before the allocator clamps.
pub(crate) fn empty_tree(id: u8) -> ClassTree {
    ClassTree {
        id,
        name: format!("Empty{id}"),
        mastery: mastery(&format!("empty{id}_mastery"), 0, vec![vec![]]),
        skills: Vec::new(),
    }
}

/// Level-1 stat rows for a flat damage pair that scales linearly and adds a
/// percentage bonus; levels >= `break_at` gain an extra constant percentage
/// (a breakpoint for the allocator's move scan).
#[allow(clippy::too_many_arguments)]
fn flat_pct_rows(
    n: u32,
    flat_min: u16,
    flat_max: u16,
    flat_scale: f32,
    pct: u16,
    pct_scale: f32,
    break_at: Option<u32>,
    break_extra: f32,
) -> Vec<Vec<SparseStat>> {
    (1..=n)
        .map(|l| {
            let mut stats = vec![
                (flat_min, flat_scale * l as f32),
                (flat_max, flat_scale * l as f32),
                (pct, pct_scale * l as f32),
            ];
            if break_at.is_some_and(|b| l >= b) {
                stats.push((pct, break_extra));
            }
            stats
        })
        .collect()
}

/// A plain percentage skill: `pct * l` per level.
fn pct_rows(n: u32, pct: u16, scale: f32) -> Vec<Vec<SparseStat>> {
    (1..=n).map(|l| vec![(pct, scale * l as f32)]).collect()
}

/// A plain flat skill: flat damage `scale * l` per level.
fn flat_rows(n: u32, flat_min: u16, flat_max: u16, scale: f32) -> Vec<Vec<SparseStat>> {
    (1..=n)
        .map(|l| vec![(flat_min, scale * l as f32), (flat_max, scale * l as f32)])
        .collect()
}

// ---------------------------------------------------------------------------
// The instance library
// ---------------------------------------------------------------------------

/// Every benchmark instance. Deterministic: the same list, same parameters,
/// on every run and every machine.
pub fn library() -> Vec<Instance> {
    let mut out = vec![
        restricted_r1_skills(),
        restricted_r2_gear(),
        restricted_r3_devotions(),
        restricted_r4_full(),
        restricted_r5_exclusive(),
        restricted_r6_castspeed(),
        restricted_r7_conversion(),
        restricted_r8_requirements(),
        restricted_r9_button_burden(),
    ];
    out.extend(archetype_instances());
    out
}

/// The reduced-scale archetype instances (A1-A9).
fn archetype_instances() -> Vec<Instance> {
    vec![
        archetype_grenado(),
        archetype_spam(),
        archetype_aar(),
        archetype_wps(),
        archetype_dar(),
        archetype_dot(),
        archetype_pet(),
        archetype_retaliation(),
        archetype_shapeshift(),
    ]
}

/// Loose constraints shared by every known-optimum instance: no resistance,
/// life, DA, armor, energy, or actives requirements, so the only feasibility
/// interactions are the instance's own (exclusive reserve, requirements).
pub(crate) fn loose_constraints() -> BuildConstraints {
    let mut c = BuildConstraints::ultimate();
    c.min_resists = [0.0; N_TYPES];
    c.min_overcap = [0.0; N_TYPES];
    c.max_overcap = [0.0; N_TYPES];
    c.min_life = 0.0;
    c.min_da = 0.0;
    c.min_armor = 0.0;
    c.min_absorption = 0.0;
    c.actives_range = None;
    c
}

/// The default target: zero resists, DA, armor, absorption.
pub(crate) fn bare_target() -> TargetProfile {
    TargetProfile::from_resists(&[0.0; N_TYPES])
}

#[allow(clippy::too_many_arguments)]
fn instance(
    name: &str,
    family: Family,
    description: &str,
    classes: [u8; 2],
    main_skill: &str,
    skill_budget: u32,
    attribute_budget: u32,
    devotion_budget: u32,
    gear_slots: Vec<Slot>,
    model: SyntheticModel,
) -> Instance {
    Instance {
        name: name.to_string(),
        family,
        description: description.to_string(),
        classes,
        main_skill: main_skill.to_string(),
        level: 100,
        skill_budget,
        attribute_budget,
        devotion_budget,
        gear_slots,
        constraints: loose_constraints(),
        target: bare_target(),
        synthetic: Some(model),
    }
}

/// R1: the base restricted instance — one mastery, ten skills, no gear, no
/// devotions, no procs/conversion. Budget 14 over caps that keep the
/// enumeration small.
fn restricted_r1_skills() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let life = vocab.intern("characterLife");
    vocab.intern("characterMana");

    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        6,
        8,
        1,
        false,
        flat_pct_rows(8, fire_min, fire_max, 30.0, fire_pct, 4.0, Some(4), 20.0),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        3,
        3,
        2,
        false,
        pct_rows(3, fire_pct, 10.0),
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        3,
        3,
        4,
        false,
        pct_rows(3, fire_pct, 5.0),
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            if i % 3 == 0 {
                skill(
                    &format!("support{i}"),
                    "Skill_Passive",
                    3,
                    3,
                    1,
                    false,
                    pct_rows(3, fire_pct, 5.0 + i as f32),
                )
            } else if i % 3 == 1 {
                skill(
                    &format!("support{i}"),
                    "Skill_Passive",
                    3,
                    3,
                    1,
                    false,
                    flat_rows(3, fire_min, fire_max, 10.0 + i as f32),
                )
            } else {
                skill(
                    &format!("support{i}"),
                    "Skill_BuffSelfToggled",
                    3,
                    3,
                    1,
                    false,
                    (1..=3)
                        .map(|l| vec![(life, 40.0 * l as f32), (fire_pct, 6.0 * l as f32)])
                        .collect(),
                )
            }
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            8,
            (1..=8).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(std::iter::once(mod2))
            .chain(support)
            .collect(),
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r1-skills",
        Family::Restricted,
        "one mastery + ten skills, no gear, no devotions, no procs/conversion",
        [1, 2],
        "main",
        14,
        0,
        55,
        vec![],
        model,
    )
}

/// R9: the button-burden variant of the restricted shape. R1's tree plus
/// four rotation-class buttons (cooldown 2 s) and one movement skill; the
/// instance constraint caps rotation buttons at 2 (the main + one extra),
/// so the exhaustive optimum must respect the ceiling and the benchmark
/// table pins it.
fn restricted_r9_button_burden() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let life = vocab.intern("characterLife");
    vocab.intern("characterMana");

    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        6,
        8,
        1,
        false,
        flat_pct_rows(8, fire_min, fire_max, 30.0, fire_pct, 4.0, Some(4), 20.0),
    );
    main.cooldown_seconds = 4.0;
    main.mana_cost = 20.0;
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        3,
        3,
        2,
        false,
        pct_rows(3, fire_pct, 10.0),
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        3,
        3,
        4,
        false,
        pct_rows(3, fire_pct, 5.0),
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    // Four rotation-class press buttons: cooldown-gated flat damage.
    let extras: Vec<Skill> = (0..4)
        .map(|i| {
            let mut s = skill(
                &format!("extra{i}"),
                "Skill_AttackProjectile",
                3,
                3,
                1,
                false,
                flat_rows(3, fire_min, fire_max, 15.0 + i as f32),
            );
            s.cooldown_seconds = 2.0;
            s.mana_cost = 10.0;
            s
        })
        .collect();
    let mut leap = skill(
        "leap",
        "Skill_AttackRadiusLeap",
        3,
        3,
        2,
        false,
        pct_rows(3, fire_pct, 8.0),
    );
    leap.cooldown_seconds = 3.0;
    let toggle = skill(
        "toggle1",
        "Skill_BuffSelfToggled",
        3,
        3,
        1,
        false,
        (1..=3)
            .map(|l| vec![(life, 40.0 * l as f32), (fire_pct, 6.0 * l as f32)])
            .collect(),
    );
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            8,
            (1..=8).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(std::iter::once(mod2))
            .chain(extras)
            .chain(std::iter::once(leap))
            .chain(std::iter::once(toggle))
            .collect(),
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    let mut inst = instance(
        "restricted-r9-button-burden",
        Family::Restricted,
        "R1 + four rotation buttons + one movement skill; --max-rotation-buttons 2 variant",
        [1, 2],
        "main",
        20,
        0,
        55,
        vec![],
        model,
    );
    inst.constraints.max_rotation_buttons = Some(2);
    inst
}

/// the tiny archive-front instance — a two-button tradeoff space whose
/// known epsilon-front is computable by enumeration (the regression
/// pins the archive against it). One mastery, four skills, budget 8:
///
/// - `main` / `alt`: damage skills with different cooldowns (dps vs the
///   buttons/apm dimensions) and per-level mana costs (the energy
///   dimension);
/// - `tank` / `regen`: toggles granting life / life regen / energy regen
///   (the survival, burst, and energy dimensions);
/// - the mastery bar grants life (another survival/energy tradeoff).
///
/// The clear and farm dimensions are degenerate (zero) on this space — no
/// pack-relevant skills and no gear — so the known front is over
/// dps/survival/burst/energy/buttons/apm.
pub fn archive_front_instance() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let life = vocab.intern("characterLife");
    let life_regen = vocab.intern("characterLifeRegen");
    let mana = vocab.intern("skillManaCost");
    let mana_regen = vocab.intern("characterManaRegen");

    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        6,
        6,
        1,
        false,
        (1..=6)
            .map(|l| {
                vec![
                    (fire_min, 25.0 * l as f32),
                    (fire_max, 25.0 * l as f32),
                    (fire_pct, 3.0 * l as f32),
                    (mana, 20.0 * l as f32),
                ]
            })
            .collect(),
    );
    main.cooldown_seconds = 2.0;
    let mut alt = skill(
        "alt",
        "Skill_AttackProjectile",
        4,
        4,
        3,
        false,
        (1..=4)
            .map(|l| {
                vec![
                    (fire_min, 35.0 * l as f32),
                    (fire_max, 35.0 * l as f32),
                    (fire_pct, 2.0 * l as f32),
                    (mana, 30.0 * l as f32),
                ]
            })
            .collect(),
    );
    alt.cooldown_seconds = 3.0;
    let tank = skill(
        "tank",
        "Skill_BuffSelfToggled",
        4,
        4,
        1,
        false,
        (1..=4)
            .map(|l| vec![(life, 200.0 * l as f32), (life_regen, 5.0 * l as f32)])
            .collect(),
    );
    let regen = skill(
        "regen",
        "Skill_BuffSelfToggled",
        3,
        3,
        2,
        false,
        (1..=3)
            .map(|l| vec![(life_regen, 12.0 * l as f32), (mana_regen, 3.0 * l as f32)])
            .collect(),
    );
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6)
                .map(|l| vec![(life, 120.0 * l as f32), (fire_pct, 1.0 * l as f32)])
                .collect(),
        ),
        skills: vec![main, alt, tank, regen],
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r10-archive",
        Family::Restricted,
        "tiny front tradeoff space (two damage skills, life/regen toggles; \
         the known epsilon-front is computable by enumeration)",
        [1, 2],
        "main",
        8,
        0,
        0,
        vec![],
        model,
    )
}

pub(crate) fn empty_items() -> ItemDb {
    ItemDb {
        items: vec![],
        by_path: HashMap::new(),
        augments: vec![],
        components: vec![],
        prefixes: vec![],
        suffixes: vec![],
        relic_bonuses: vec![],
        relic_bonus_tables: HashMap::new(),
        by_slot: std::array::from_fn(|_| Vec::new()),
        ascended_tables: HashMap::new(),
        sets: HashMap::new(),
        augment_by_path: HashMap::new(),
        component_by_path: HashMap::new(),
        affix_by_path: HashMap::new(),
        grants: gd_model::procs::GrantDb::default(),
        not_player_usable: std::collections::HashSet::new(),
    }
}

pub(crate) fn gear_item(
    id: u32,
    path: &str,
    slot: Slot,
    stats: Vec<SparseStat>,
    conversions: Vec<(u8, u8, f32)>,
    reqs: [u32; 4],
) -> Item {
    Item {
        id,
        path: path.to_string(),
        type_name: "Armor_Jewelry_Ring".to_string(),
        name: path.to_string(),
        slot,
        level: 0,
        attribute_scale: 0.0,
        classification: Classification::Common,
        stats,
        conversions,
        skill_bonuses: vec![],
        mastery_bonuses: vec![],
        skill_modifiers: vec![],
        pet_bonus: vec![],
        pierce_ratio: 0.0,
        augment_slots: vec![],
        links: vec![],
        granted_skills: vec![],
        base_attack_speed: 0.0,
        attack_speed_tag: None,
        jitter: 0.0,
        reqs,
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

/// Deterministic 20-candidate-per-slot gear generator: a pct/flat tradeoff so
/// no candidate dominates another outright, plus optional conversion and
/// requirement variants.
fn gear_candidates(
    vocab: &mut StatVocab,
    slots: &[Slot],
    conversion: bool,
    reqs: bool,
) -> (ItemDb, Vec<Slot>) {
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let phys_min = vocab.intern("offensivePhysicalMin");
    let phys_max = vocab.intern("offensivePhysicalMax");
    let phys_pct = vocab.intern("offensivePhysicalModifier");
    let strength = vocab.intern("characterStrength");
    let mut db = empty_items();
    let mut id = 0u32;
    for &slot in slots {
        for i in 0..20u32 {
            // Deterministic pseudorandom values from the slot index + i.
            let x = i * 7919 + slot as u32 * 104_729;
            let pct = (x % 17) as f32 + 6.0;
            let flat = (x % 19) as f32 + 8.0;
            let mut stats = vec![(fire_pct, pct), (fire_min, flat), (fire_max, flat + 12.0)];
            let mut convs = Vec::new();
            if conversion && i % 5 == 4 {
                // A conversion candidate: physical flat that will benefit only
                // from fire % after the 50% phys->fire conversion.
                stats = vec![
                    (phys_min, flat * 2.0),
                    (phys_max, flat * 2.0 + 12.0),
                    (fire_pct, pct * 0.5),
                ];
                convs.push((gd_model::damage::PHYS, gd_model::damage::FIRE, 50.0));
            }
            if conversion && i % 5 == 3 {
                stats = vec![(phys_min, flat), (phys_max, flat + 12.0), (phys_pct, pct)];
            }
            let r = if reqs && i % 2 == 1 {
                [0, 60 + (i % 2) * 4, 0, 0]
            } else {
                [0, 0, 0, 0]
            };
            let item = gear_item(
                id,
                &format!("cand_{}_{}", slot as u8, i),
                slot,
                stats,
                convs,
                r,
            );
            db.items.push(item);
            db.by_path.insert(format!("cand_{}_{}", slot as u8, i), id);
            db.by_slot[gd_model::items::slot_index(slot)].push(id);
            id += 1;
        }
    }
    let _ = (
        fire_pct, fire_min, fire_max, phys_min, phys_max, phys_pct, strength,
    );
    (db, slots.to_vec())
}

/// R2: R1's skill shape reduced to a budget-3, cap-1 tree (244 allocations)
/// so skills x gear (4 slots x 20 = 160k) stays enumerable. The gear grants
/// % and flat fire damage; the optimum must pick both dimensions jointly.
fn restricted_r2_gear() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        1,
        1,
        1,
        false,
        vec![vec![(fire_min, 25.0), (fire_max, 40.0), (fire_pct, 5.0)]],
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        1,
        1,
        1,
        false,
        vec![vec![(fire_pct, 4.0)]],
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        1,
        1,
        2,
        false,
        vec![vec![(fire_pct, 6.0)]],
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            let stats = if i % 2 == 0 {
                vec![(fire_pct, 3.0 + i as f32)]
            } else {
                vec![(fire_min, 12.0 + i as f32), (fire_max, 20.0 + i as f32)]
            };
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                1,
                1,
                1,
                false,
                vec![stats],
            )
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            3,
            (1..=3).map(|l| vec![(fire_pct, 2.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(std::iter::once(mod2))
            .chain(support)
            .collect(),
    };
    let slots = vec![Slot::Amulet, Slot::Medal, Slot::Ring1, Slot::Ring2];
    let (items, _) = gear_candidates(&mut vocab, &slots, false, false);
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items,
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r2-gear",
        Family::Restricted,
        "R1 skills reduced to budget 3 + four slots x 20 gear candidates",
        [1, 2],
        "main",
        3,
        0,
        55,
        slots,
        model,
    )
}

/// A one-region devotion map: A(2 stars, grants color0) -> B(2, needs c0),
/// C(3, needs c0, grants color1) -> D(4, needs c1), E(5, needs c1). Eleven
/// legal layouts; the region's total (16 stars) fits the 55-point budget, so
/// the budget never binds and the layout legality is purely affinity-chain.
fn devotion_region(
    vocab: &mut StatVocab,
    fire_pct: u16,
    fire_min: u16,
    fire_max: u16,
) -> SyntheticModel {
    let mut constellations = HashMap::new();
    let mut affinity = HashMap::new();
    let mut star_stats = HashMap::new();
    let names = HashMap::new();
    let chain: [(&str, u32, usize, usize); 5] = [
        ("A", 2, 0, 0), // name, stars, needs color, grants color
        ("B", 2, 0, 0),
        ("C", 3, 0, 1),
        ("D", 4, 1, 1),
        ("E", 5, 1, 1),
    ];
    for (name, stars, need, grant) in chain {
        let paths: Vec<String> = (0..stars).map(|s| format!("{name}_star{s}")).collect();
        let mut aff = [(0.0f32, 0.0f32); 5];
        aff[grant].0 = 1.0;
        aff[need].1 = 1.0;
        constellations.insert(name.to_string(), paths.clone());
        affinity.insert(name.to_string(), aff);
        for p in paths {
            star_stats.insert(
                p.clone(),
                vec![(fire_pct, 4.0), (fire_min, 3.0), (fire_max, 5.0)],
            );
        }
    }
    let _ = vocab;
    SyntheticModel {
        vocab: StatVocab::new(),
        trees: Vec::new(),
        items: empty_items(),
        constellations,
        affinity,
        star_stats,
        devotion_names: names,
        procs: HashMap::new(),
    }
}

/// R3: R1's skills plus the one devotion region; no gear. The devotion
/// dimension multiplies the skill space by the 11 legal layouts.
fn restricted_r3_devotions() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        6,
        8,
        1,
        false,
        flat_pct_rows(8, fire_min, fire_max, 30.0, fire_pct, 4.0, Some(4), 20.0),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        3,
        3,
        2,
        false,
        pct_rows(3, fire_pct, 10.0),
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        3,
        3,
        4,
        false,
        pct_rows(3, fire_pct, 5.0),
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                3,
                3,
                1,
                false,
                pct_rows(3, fire_pct, 5.0 + i as f32),
            )
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            8,
            (1..=8).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(std::iter::once(mod2))
            .chain(support)
            .collect(),
    };
    let devotions = devotion_region(&mut vocab, fire_pct, fire_min, fire_max);
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: devotions.constellations,
        affinity: devotions.affinity,
        star_stats: devotions.star_stats,
        devotion_names: devotions.devotion_names,
        procs: HashMap::new(),
    };
    instance(
        "restricted-r3-devotions",
        Family::Restricted,
        "R1 skills + one devotion region (11 layouts)",
        [1, 2],
        "main",
        14,
        0,
        55,
        vec![],
        model,
    )
}

/// R4: the full restricted instance — skills (budget 2, caps 1) x gear
/// (4 slots x 20) x the devotion region (5 layouts of the A-B-C chain).
fn restricted_r4_full() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        1,
        1,
        1,
        false,
        vec![vec![(fire_min, 25.0), (fire_max, 40.0), (fire_pct, 5.0)]],
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        1,
        1,
        1,
        false,
        vec![vec![(fire_pct, 4.0)]],
    );
    main.modifiers = vec!["mod1".to_string()];
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            let stats = if i % 2 == 0 {
                vec![(fire_pct, 3.0 + i as f32)]
            } else {
                vec![(fire_min, 12.0 + i as f32), (fire_max, 20.0 + i as f32)]
            };
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                1,
                1,
                1,
                false,
                vec![stats],
            )
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            2,
            (1..=2).map(|l| vec![(fire_pct, 2.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(support)
            .collect(),
    };
    let slots = vec![Slot::Amulet, Slot::Medal, Slot::Ring1, Slot::Ring2];
    let (items, _) = gear_candidates(&mut vocab, &slots, false, false);
    // The A-B-C devotion chain (5 layouts).
    let mut constellations = HashMap::new();
    let mut affinity = HashMap::new();
    let mut star_stats = HashMap::new();
    for (name, stars, need, grant) in [("A", 2u32, 0usize, 0usize), ("B", 2, 0, 0), ("C", 3, 0, 1)]
    {
        let paths: Vec<String> = (0..stars).map(|s| format!("{name}_s{s}")).collect();
        let mut aff = [(0.0f32, 0.0f32); 5];
        aff[grant].0 = 1.0;
        aff[need].1 = 1.0;
        constellations.insert(name.to_string(), paths.clone());
        affinity.insert(name.to_string(), aff);
        for p in paths {
            star_stats.insert(p, vec![(fire_pct, 4.0), (fire_min, 3.0), (fire_max, 5.0)]);
        }
    }
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items,
        constellations,
        affinity,
        star_stats,
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r4-full",
        Family::Restricted,
        "reduced skills x 4x20 gear x one devotion region (full joint space)",
        [1, 2],
        "main",
        2,
        0,
        55,
        slots,
        model,
    )
}

/// R5: R1's shape plus the one-exclusive interaction: an exclusive toggle
/// pair (only one may hold points) with energy reserve, and a non-exclusive
/// toggle that also reserves. Reserve beyond the pool is a hard feasibility
/// violation, so spending points on toggles trades DPS against feasibility.
fn restricted_r5_exclusive() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let life = vocab.intern("characterLife");
    let reserve = vocab.intern("characterManaLimitReserve");
    vocab.intern("characterMana");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        4,
        6,
        1,
        false,
        flat_pct_rows(6, fire_min, fire_max, 30.0, fire_pct, 4.0, Some(4), 20.0),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, fire_pct, 10.0),
    );
    main.modifiers = vec!["mod1".to_string()];
    let excl_a = skill(
        "excl_a",
        "Skill_BuffSelfToggled",
        3,
        3,
        2,
        true,
        (1..=3)
            .map(|l| vec![(fire_pct, 10.0 * l as f32), (reserve, 5.0 * l as f32)])
            .collect(),
    );
    let excl_b = skill(
        "excl_b",
        "Skill_BuffSelfToggled",
        3,
        3,
        3,
        true,
        (1..=3)
            .map(|l| vec![(fire_pct, 12.0 * l as f32), (reserve, 8.0 * l as f32)])
            .collect(),
    );
    let toggle = skill(
        "toggle",
        "Skill_BuffSelfToggled",
        3,
        3,
        1,
        false,
        (1..=3)
            .map(|l| {
                vec![
                    (life, 40.0 * l as f32),
                    (fire_pct, 6.0 * l as f32),
                    (reserve, 3.0 * l as f32),
                ]
            })
            .collect(),
    );
    let support: Vec<Skill> = (0..4)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, fire_pct, 5.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.extend(support);
    skills.push(excl_a);
    skills.push(excl_b);
    skills.push(toggle);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(fire_pct, 2.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r5-exclusive",
        Family::Restricted,
        "R1 shape + exclusive toggle pair with energy reserve (one-exclusive rule)",
        [1, 2],
        "main",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// R6: the cast-speed interaction — a cast-time-limited spam main whose rate
/// is the cast animation scaled by cast speed; cast-speed buffs multiply the
/// rate, so their value compounds with the flat damage on the main line.
fn restricted_r6_castspeed() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let cast_speed = vocab.intern("characterSpellCastSpeedModifier");
    vocab.intern("characterMana");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        4,
        6,
        1,
        false,
        flat_pct_rows(6, fire_min, fire_max, 60.0, fire_pct, 4.0, None, 0.0),
    );
    main.cast_time_seconds = 0.5;
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, fire_pct, 12.0),
    );
    main.modifiers = vec!["mod1".to_string()];
    let haste = skill(
        "haste",
        "Skill_BuffSelfToggled",
        3,
        3,
        1,
        false,
        (1..=3)
            .map(|l| vec![(cast_speed, 8.0 * l as f32)])
            .collect(),
    );
    let support: Vec<Skill> = (0..6)
        .map(|i| {
            if i % 2 == 0 {
                skill(
                    &format!("support{i}"),
                    "Skill_Passive",
                    2,
                    2,
                    1,
                    false,
                    pct_rows(2, fire_pct, 6.0 + i as f32),
                )
            } else {
                skill(
                    &format!("support{i}"),
                    "Skill_BuffSelfToggled",
                    2,
                    2,
                    1,
                    false,
                    (1..=2)
                        .map(|l| vec![(cast_speed, 4.0 * l as f32), (fire_pct, 3.0 * l as f32)])
                        .collect(),
                )
            }
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.push(haste);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6)
                .map(|l| vec![(cast_speed, 2.0 * l as f32)])
                .collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r6-castspeed",
        Family::Restricted,
        "cast-time-limited spam main x cast-speed buffs (rate interaction)",
        [1, 2],
        "main",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// R7: the conversion interaction — gear candidates carry a 50% phys->fire
/// conversion (converted damage benefits only from fire %), making the per-
/// slot greedy gear beam's moves nonseparable from the skill allocation.
fn restricted_r7_conversion() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        1,
        1,
        1,
        false,
        vec![vec![(fire_min, 25.0), (fire_max, 40.0), (fire_pct, 5.0)]],
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        1,
        1,
        1,
        false,
        vec![vec![(fire_pct, 4.0)]],
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        1,
        1,
        2,
        false,
        vec![vec![(fire_pct, 6.0)]],
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            let stats = if i % 2 == 0 {
                vec![(fire_pct, 3.0 + i as f32)]
            } else {
                vec![(fire_min, 12.0 + i as f32), (fire_max, 20.0 + i as f32)]
            };
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                1,
                1,
                1,
                false,
                vec![stats],
            )
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            3,
            (1..=3).map(|l| vec![(fire_pct, 2.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(std::iter::once(mod2))
            .chain(support)
            .collect(),
    };
    let slots = vec![Slot::Amulet, Slot::Medal, Slot::Ring1, Slot::Ring2];
    let (items, _) = gear_candidates(&mut vocab, &slots, true, false);
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items,
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r7-conversion",
        Family::Restricted,
        "R2 skills x 4x20 gear with phys->fire conversion candidates",
        [1, 2],
        "main",
        3,
        0,
        55,
        slots,
        model,
    )
}

/// R8: the attribute interaction — gear with strength requirements; the
/// attribute budget is 2 (six distributions), so the search's attribute
/// enumeration and the solver enumerate the same small joint space.
fn restricted_r8_requirements() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let strength = vocab.intern("characterStrength");
    let mut main = skill(
        "main",
        "Skill_AttackProjectile",
        1,
        1,
        1,
        false,
        vec![vec![(fire_min, 25.0), (fire_max, 40.0), (fire_pct, 5.0)]],
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        1,
        1,
        1,
        false,
        vec![vec![(fire_pct, 4.0)]],
    );
    main.modifiers = vec!["mod1".to_string()];
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            let stats = if i % 2 == 0 {
                vec![(fire_pct, 3.0 + i as f32)]
            } else {
                vec![(fire_min, 12.0 + i as f32), (fire_max, 20.0 + i as f32)]
            };
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                1,
                1,
                1,
                false,
                vec![stats],
            )
        })
        .collect();
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            3,
            (1..=3).map(|l| vec![(fire_pct, 2.0 * l as f32)]).collect(),
        ),
        skills: std::iter::once(main)
            .chain(std::iter::once(mod1))
            .chain(support)
            .collect(),
    };
    let mut db = empty_items();
    let mut id = 0u32;
    let slots = vec![Slot::Amulet, Slot::Medal];
    for &slot in &slots {
        for i in 0..10u32 {
            let x = i * 7919 + slot as u32 * 104_729;
            let pct = (x % 17) as f32 + 6.0;
            let flat = (x % 19) as f32 + 8.0;
            let req = if i % 2 == 1 { 60 + (i % 2) * 4 } else { 0 };
            let stats = vec![(fire_pct, pct), (fire_min, flat), (fire_max, flat + 12.0)];
            let item = gear_item(
                id,
                &format!("req_{}_{}", slot as u8, i),
                slot,
                stats,
                vec![],
                [0, req, 0, 0],
            );
            db.items.push(item);
            db.by_path.insert(format!("req_{}_{}", slot as u8, i), id);
            db.by_slot[gd_model::items::slot_index(slot)].push(id);
            id += 1;
        }
    }
    let _ = strength;
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: db,
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "restricted-r8-requirements",
        Family::Restricted,
        "R2 skills x 2 slots x 10 gear with strength requirements; attribute budget 2",
        [1, 2],
        "main",
        3,
        2,
        55,
        slots,
        model,
    )
}

/// A1: the cooldown caster (Grenado shape) — zero weapon damage, cooldown
/// 2.5 s, flat physical + % physical, two modifiers, a % support line.
fn archetype_grenado() -> Instance {
    let mut vocab = StatVocab::new();
    let phys_pct = vocab.intern("offensivePhysicalModifier");
    let phys_min = vocab.intern("offensivePhysicalMin");
    let phys_max = vocab.intern("offensivePhysicalMax");
    let cooldown = vocab.intern("skillCooldownTime");
    vocab.intern("characterMana");
    let mut main = skill(
        "grenado",
        "Skill_AttackProjectile",
        4,
        6,
        1,
        false,
        (1..=6)
            .map(|l| {
                vec![
                    (phys_min, 40.0 * l as f32),
                    (phys_max, 60.0 * l as f32),
                    (cooldown, 2.5),
                    (phys_pct, 3.0 * l as f32),
                ]
            })
            .collect(),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, phys_pct, 10.0),
    );
    let mod2 = skill(
        "mod2",
        "Skill_Modifier",
        2,
        2,
        4,
        false,
        pct_rows(2, phys_pct, 5.0),
    );
    main.modifiers = vec!["mod1".to_string(), "mod2".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, phys_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.push(mod2);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(phys_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-grenado",
        Family::Archetype,
        "grenado shape, reduced: zero-WD cooldown caster (2.5 s)",
        [1, 2],
        "grenado",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A2: the cast-time-limited spam caster (Panetti shape).
fn archetype_spam() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let cast_speed = vocab.intern("characterSpellCastSpeedModifier");
    vocab.intern("characterMana");
    let mut main = skill(
        "panetti",
        "Skill_AttackProjectile",
        4,
        6,
        1,
        false,
        flat_pct_rows(6, fire_min, fire_max, 60.0, fire_pct, 4.0, None, 0.0),
    );
    main.cast_time_seconds = 0.5;
    let mod1 = skill(
        "echo",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, fire_pct, 12.0),
    );
    main.modifiers = vec!["echo".to_string()];
    let haste = skill(
        "haste",
        "Skill_BuffSelfToggled",
        3,
        3,
        1,
        false,
        (1..=3)
            .map(|l| vec![(cast_speed, 8.0 * l as f32)])
            .collect(),
    );
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, fire_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.push(haste);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6)
                .map(|l| vec![(cast_speed, 2.0 * l as f32)])
                .collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-spam",
        Family::Archetype,
        "spam shape, reduced: cast-time-limited caster (0.5 s)",
        [1, 2],
        "panetti",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A3: the channeled caster (AAR shape) — one hit per 0.25 s tick.
fn archetype_aar() -> Instance {
    let mut vocab = StatVocab::new();
    let aether_pct = vocab.intern("offensiveAetherModifier");
    let aether_min = vocab.intern("offensiveAetherMin");
    let aether_max = vocab.intern("offensiveAetherMax");
    let tick = vocab.intern("duration");
    vocab.intern("characterMana");
    let mut main = skill(
        "aar",
        "Skill_AttackSpellBeam",
        4,
        6,
        1,
        false,
        (1..=6)
            .map(|l| {
                vec![
                    (aether_min, 50.0 * l as f32),
                    (aether_max, 70.0 * l as f32),
                    (tick, 0.25),
                    (aether_pct, 5.0 * l as f32),
                ]
            })
            .collect(),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, aether_pct, 10.0),
    );
    main.modifiers = vec!["mod1".to_string()];
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, aether_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6)
                .map(|l| vec![(aether_pct, 3.0 * l as f32)])
                .collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-aar",
        Family::Archetype,
        "AAR shape, reduced: channeled, 0.25 s tick",
        [1, 2],
        "aar",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A4: the weapon-pool skill with three WPS (renormalization when the total
/// exceeds 100%: 3 x 50% -> 33.3% each, basic attack fills the rest).
fn archetype_wps() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let chance = vocab.intern("skillChanceWeight");
    vocab.intern("characterMana");
    let main = skill(
        "wps_main",
        "Skill_WeaponPool_Default",
        4,
        6,
        1,
        false,
        flat_pct_rows(6, fire_min, fire_max, 20.0, fire_pct, 2.0, None, 0.0),
    );
    let wps: Vec<Skill> = (0..3)
        .map(|i| {
            skill(
                &format!("wps{i}"),
                "Skill_WPAttack_Radius",
                3,
                3,
                1,
                false,
                (1..=3)
                    .map(|l| {
                        vec![
                            (fire_min, 40.0 * l as f32),
                            (fire_max, 60.0 * l as f32),
                            (fire_pct, 5.0 * l as f32),
                            (chance, 50.0),
                        ]
                    })
                    .collect(),
            )
        })
        .collect();
    let support: Vec<Skill> = (0..6)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, fire_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.extend(wps);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-wps",
        Family::Archetype,
        "WPS shape, reduced: default-attack replacer + 3 x 50% WPS (renormalized)",
        [1, 2],
        "wps_main",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A5: the default-attack replacer with two 60% WPS (renormalized to 50/50).
fn archetype_dar() -> Instance {
    let mut vocab = StatVocab::new();
    let fire_pct = vocab.intern("offensiveFireModifier");
    let fire_min = vocab.intern("offensiveFireMin");
    let fire_max = vocab.intern("offensiveFireMax");
    let chance = vocab.intern("skillChanceWeight");
    vocab.intern("characterMana");
    let main = skill(
        "dar",
        "Skill_WeaponPool_BasicAttack",
        4,
        6,
        1,
        false,
        flat_pct_rows(6, fire_min, fire_max, 20.0, fire_pct, 2.0, None, 0.0),
    );
    let wps: Vec<Skill> = (0..2)
        .map(|i| {
            skill(
                &format!("wps{i}"),
                "Skill_WPAttack_Radius",
                3,
                3,
                1,
                false,
                (1..=3)
                    .map(|l| {
                        vec![
                            (fire_min, 40.0 * l as f32),
                            (fire_max, 60.0 * l as f32),
                            (fire_pct, 5.0 * l as f32),
                            (chance, 60.0),
                        ]
                    })
                    .collect(),
            )
        })
        .collect();
    let support: Vec<Skill> = (0..6)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, fire_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.extend(wps);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-dar",
        Family::Archetype,
        "DAR shape, reduced: default-attack replacer + 2 x 60% WPS (renormalized 50/50)",
        [1, 2],
        "dar",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A6: the DoT caster (Devouring Swarm shape) — direct hit plus per-source
/// DoT that saturates at min(1, rate x duration).
fn archetype_dot() -> Instance {
    let mut vocab = StatVocab::new();
    // Vitality damage uses the "Life" field prefix in the data
    // (damage::field_name(VITALITY) == "Life").
    let vit_pct = vocab.intern("offensiveLifeModifier");
    let vit_min = vocab.intern("offensiveLifeMin");
    let vit_max = vocab.intern("offensiveLifeMax");
    let dot_min = vocab.intern("offensiveSlowLifeMin");
    let dot_max = vocab.intern("offensiveSlowLifeMax");
    let dot_dur = vocab.intern("offensiveSlowLifeDurationMin");
    let dot_pct = vocab.intern("offensiveSlowLifeModifier");
    let cooldown = vocab.intern("skillCooldownTime");
    vocab.intern("characterMana");
    let mut main = skill(
        "swarm",
        "Skill_AttackProjectile",
        4,
        6,
        1,
        false,
        (1..=6)
            .map(|l| {
                vec![
                    (vit_min, 20.0 * l as f32),
                    (vit_max, 30.0 * l as f32),
                    (vit_pct, 4.0 * l as f32),
                    (dot_min, 40.0 * l as f32),
                    (dot_max, 60.0 * l as f32),
                    (dot_dur, 2.0),
                    (dot_pct, 4.0 * l as f32),
                    (cooldown, 1.0),
                ]
            })
            .collect(),
    );
    let mod1 = skill(
        "mod1",
        "Skill_Modifier",
        2,
        2,
        2,
        false,
        pct_rows(2, vit_pct, 8.0),
    );
    main.modifiers = vec!["mod1".to_string()];
    let support: Vec<Skill> = (0..7)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, vit_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.push(mod1);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(vit_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-dot",
        Family::Archetype,
        "DoT shape, reduced: direct hit + per-source DoT (saturation)",
        [1, 2],
        "swarm",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A7: the pet caster (Briarthorn shape) — a pet-scaling summon whose DPS
/// comes from the pet attack at the summon level. The search's objective
/// now reads the total (`BuildResult::dps_total`), so the search allocates
/// the summon and can reach this instance's optimum.
fn archetype_pet() -> Instance {
    let mut vocab = StatVocab::new();
    let phys_pct = vocab.intern("offensivePhysicalModifier");
    let phys_min = vocab.intern("offensivePhysicalMin");
    let phys_max = vocab.intern("offensivePhysicalMax");
    vocab.intern("characterMana");
    let pet_attack = skill(
        "pet_attack",
        "Skill_AttackWeapon",
        6,
        6,
        0,
        false,
        flat_pct_rows(6, phys_min, phys_max, 100.0, phys_pct, 10.0, None, 0.0),
    );
    let pet_innate = skill(
        "pet_innate",
        "Skill_Passive",
        6,
        6,
        0,
        false,
        pct_rows(6, phys_pct, 15.0),
    );
    let mut main = skill(
        "thorn",
        "Skill_TargetedSpawnPet",
        4,
        6,
        1,
        false,
        (1..=6).map(|_| vec![]).collect(),
    );
    main.pet_spawn = Some(gd_model::skills::PetSpawn {
        modifier_nodes: Vec::new(),
        attack: Box::new(pet_attack),
        innate: Some(Box::new(pet_innate)),
        attack_speed_tag: None,
        pet_type: "Pet".to_string(),
        ttl_seconds: None,
        base_oa: None,
    });
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, phys_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(phys_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-pet",
        Family::Archetype,
        "pet shape, reduced: pet-scaling summon (player stats never enter the pet base)",
        [1, 2],
        "thorn",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A8: the retaliation RATA caster (Counterstrike shape, RATA path only:
/// the passive retaliation pools scale with % retaliation bonuses only and
/// 100% RATA adds them to the main hit).
fn archetype_retaliation() -> Instance {
    let mut vocab = StatVocab::new();
    let phys_pct = vocab.intern("offensivePhysicalModifier");
    let phys_min = vocab.intern("offensivePhysicalMin");
    let phys_max = vocab.intern("offensivePhysicalMax");
    let retal_min = vocab.intern("retaliationPhysicalMin");
    let retal_max = vocab.intern("retaliationPhysicalMax");
    let retal_pct = vocab.intern("retaliationPhysicalModifier");
    let rata = vocab.intern("retaliationDamagePct");
    vocab.intern("characterMana");
    let main = skill(
        "counter",
        "Skill_OnHitAttackRadius",
        4,
        6,
        1,
        false,
        (1..=6)
            .map(|l| {
                vec![
                    (phys_min, 20.0 * l as f32),
                    (phys_max, 30.0 * l as f32),
                    (phys_pct, 3.0 * l as f32),
                    (retal_min, 40.0 * l as f32),
                    (retal_max, 60.0 * l as f32),
                    (rata, 100.0),
                ]
            })
            .collect(),
    );
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            if i % 2 == 0 {
                skill(
                    &format!("support{i}"),
                    "Skill_Passive",
                    2,
                    2,
                    1,
                    false,
                    pct_rows(2, phys_pct, 6.0 + i as f32),
                )
            } else {
                skill(
                    &format!("support{i}"),
                    "Skill_Passive",
                    2,
                    2,
                    1,
                    false,
                    pct_rows(2, retal_pct, 8.0 + i as f32),
                )
            }
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(main);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(retal_pct, 5.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-retaliation",
        Family::Archetype,
        "retaliation shape, reduced: RATA path (retaliation pools x % retaliation only)",
        [1, 2],
        "counter",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// A9: the shapeshift form (Werewolf shape) — the form's granted attack is
/// the main skill, leveled by the form's points.
fn archetype_shapeshift() -> Instance {
    let mut vocab = StatVocab::new();
    let phys_pct = vocab.intern("offensivePhysicalModifier");
    let phys_min = vocab.intern("offensivePhysicalMin");
    let phys_max = vocab.intern("offensivePhysicalMax");
    let life = vocab.intern("characterLife");
    vocab.intern("characterMana");
    let claw = skill(
        "claw",
        "Skill_AttackWeapon",
        0,
        6,
        0,
        false,
        flat_pct_rows(6, phys_min, phys_max, 40.0, phys_pct, 4.0, None, 0.0),
    );
    let form = skill(
        "werewolf",
        "Skill_Shapeshift",
        4,
        6,
        1,
        false,
        (1..=6)
            .map(|l| vec![(life, 100.0 * l as f32), (phys_pct, 5.0 * l as f32)])
            .collect(),
    );
    let mut form = form;
    form.granted_attack = Some("claw".to_string());
    let support: Vec<Skill> = (0..8)
        .map(|i| {
            skill(
                &format!("support{i}"),
                "Skill_Passive",
                2,
                2,
                1,
                false,
                pct_rows(2, phys_pct, 6.0 + i as f32),
            )
        })
        .collect();
    let mut skills: Vec<Skill> = Vec::new();
    skills.push(claw);
    skills.push(form);
    skills.extend(support);
    let tree = ClassTree {
        id: 1,
        name: "One".to_string(),
        mastery: mastery(
            "m1",
            6,
            (1..=6).map(|l| vec![(phys_pct, 3.0 * l as f32)]).collect(),
        ),
        skills,
    };
    let model = SyntheticModel {
        vocab,
        trees: vec![tree, empty_tree(2)],
        items: empty_items(),
        constellations: HashMap::new(),
        affinity: HashMap::new(),
        star_stats: HashMap::new(),
        devotion_names: HashMap::new(),
        procs: HashMap::new(),
    };
    instance(
        "archetype-shapeshift",
        Family::Archetype,
        "shapeshift shape, reduced: form-granted attack main, leveled by the form",
        [1, 2],
        "claw",
        12,
        0,
        55,
        vec![],
        model,
    )
}

/// The full-scale instance definition (real data, materialized by the CLI):
/// Demolitionist + Arcanist Grenado under the honest celestial params of the
/// verification, full level-100 budgets. No known optimum.
pub fn full_scale_grenado_definition() -> Instance {
    Instance {
        name: "full-scale-grenado".to_string(),
        family: Family::FullScale,
        description: "real data, full budgets, honest celestial target: time-quality curves only (no known optimum)".to_string(),
        classes: [2, 5],
        main_skill: "records/skills/playerclass02/grenado1.dbr".to_string(),
        level: 100,
        skill_budget: charsheet::skill_points_total(100),
        attribute_budget: charsheet::attribute_points_total(100),
        devotion_budget: gd_model::devotions::DEVOTION_POINT_BUDGET,
        gear_slots: gd_model::items::SLOTS.to_vec(),
        constraints: {
            let mut c = BuildConstraints::ascendant();
            c.difficulty = gd_evaluator::quality::Difficulty::Ultimate;
            c.min_resists = [0.0; N_TYPES];
            c.min_overcap = [0.0; N_TYPES];
            c.max_overcap = [0.0; N_TYPES];
            for &t in &charsheet::CONSTRAINT_RESISTS {
                c.min_resists[t as usize] = 80.0;
                c.min_overcap[t as usize] = 30.0;
                c.max_overcap[t as usize] = 90.0;
            }
            c.min_life = 15_000.0;
            c.min_da = 2_800.0;
            c.min_armor = 1_800.0;
            c.min_absorption = 0.0;
            c.actives_range = Some((1, 3));
            c
        },
        target: TargetProfile {
            resists: [60.0; N_TYPES],
            da: 3_000.0,
            armor: 4_000.0,
            absorption: 100.0,
            freeze_eligible: false,
            pack_size: 1.0,
            pack_radius: 6.0,
        },
        synthetic: None,
    }
}

// ---------------------------------------------------------------------------
// Exhaustive solver
// ---------------------------------------------------------------------------

/// The exhaustive optimum of an instance: the best rank, the achieving
/// build, and the solver's own bookkeeping.
#[derive(Debug, Clone)]
pub struct ExhaustiveResult {
    pub rank: (u8, f32, f32, f32),
    /// The instance score (main DPS + pet DPS) of the optimum build.
    pub score: f32,
    /// `BuildResult::dps` of the optimum build (the search-visible part).
    pub dps: f32,
    pub build: Build,
    /// Candidates enumerated (legal and illegal).
    pub space: u64,
    /// Candidates that satisfied the instance's legality rules and were
    /// evaluated exactly.
    pub evals: u64,
    /// Evaluated candidates whose constraint report was feasible.
    pub feasible: u64,
    pub elapsed: Duration,
}

/// A packed skill allocation: mastery[0] plus (skill index, level) pairs.
/// The second mastery bar is always 0 (the instance shapes use one mastery).
#[derive(Clone)]
struct SkillAlloc {
    mastery: u16,
    points: Vec<(u8, u8)>,
}

/// A packed devotion layout: constellation indices.
type DevotionAlloc = Vec<u8>;

/// A packed gear combination: (slot, item path) per instance gear slot.
type GearAlloc = Vec<(Slot, String)>;

/// The solver's candidate ordering: feasibility flag, then the instance
/// score, then the search-visible dps, then the enumeration ordinal (ties in
/// value resolve to the first candidate in enumeration order).
#[derive(Clone, Debug, PartialEq)]
struct CandidateKey {
    flag: u8,
    score: f32,
    dps: f32,
    ordinal: u64,
}

fn better_key(a: &CandidateKey, b: &CandidateKey) -> bool {
    (a.flag, a.score, a.dps)
        .partial_cmp(&(b.flag, b.score, b.dps))
        .map(|o| {
            o == std::cmp::Ordering::Greater
                || o == std::cmp::Ordering::Equal && a.ordinal < b.ordinal
        })
        .unwrap_or(false)
}

/// Solve an instance exhaustively: enumerate every (skills x attributes x
/// gear x devotions) candidate and evaluate it exactly. `threads` splits the
/// candidate space into worker chunks; the winner is deterministic in the
/// enumeration order regardless of the thread count.
pub fn solve_exhaustive(inst: &Instance, threads: usize) -> ExhaustiveResult {
    assert!(
        inst.synthetic.is_some(),
        "full-scale instances have no known optimum"
    );
    let start = Instant::now();
    // The solver enumerates every candidate exactly once: the cache can
    // never hit, so a disabled cache keeps the per-candidate hashing cost at
    // zero.
    let mut ev = inst.evaluator();
    ev.cache.disable();
    let (allocs, skill_paths) = enumerate_skill_allocations(inst);
    let attrs_list = enumerate_attributes(inst.attribute_budget);
    let gear_list = enumerate_gear(inst);
    let (layouts, devotion_paths) = enumerate_devotion_layouts(inst);

    // Chunk the skill list for parallelism; the worker units are the outer
    // product (attrs x layouts x gear x skill chunks) in that order, so the
    // unit index decomposes deterministically into the global enumeration
    // position.
    let skill_chunk = (allocs.len() / (threads * 4)).clamp(1, 4096);
    let chunks: Vec<Vec<SkillAlloc>> = allocs.chunks(skill_chunk).map(|c| c.to_vec()).collect();
    let mut chunk_offsets = Vec::with_capacity(chunks.len());
    let mut acc = 0usize;
    for c in &chunks {
        chunk_offsets.push(acc);
        acc += c.len();
    }
    let total_units = attrs_list.len() * layouts.len() * gear_list.len() * chunks.len();
    let space =
        acc as u64 * attrs_list.len() as u64 * gear_list.len() as u64 * layouts.len() as u64;

    let outcomes: Vec<(CandidateKey, Build, u64, u64)> = (0..total_units)
        .into_par_iter()
        .map(|ord| {
            // Decompose the unit ordinal: chunk fastest, then gear, then
            // layout, then attrs (matching the global enumeration order).
            let mut x = ord;
            let ck = x % chunks.len();
            x /= chunks.len();
            let g = x % gear_list.len();
            x /= gear_list.len();
            let l = x % layouts.len();
            x /= layouts.len();
            let a = x;
            let attrs = attrs_list[a];
            let gear = &gear_list[g];
            let layout = &layouts[l];
            let chunk = &chunks[ck];
            // The candidate's position in the global enumeration order
            // (attrs -> layouts -> gear -> skills), for deterministic
            // tie-breaking across worker units.
            let base_ord = (((a as u64 * layouts.len() as u64 + l as u64)
                * gear_list.len() as u64
                + g as u64)
                * allocs.len() as u64)
                + chunk_offsets[ck] as u64;
            let mut build = Build {
                rolls: Default::default(),
                level: inst.level,
                classes: inst.classes,
                mastery: [0, 0],
                attributes: [0, 0, 0],
                skills: SkillPoints {
                    points: HashMap::new(),
                },
                devotions: Default::default(),
                gear: Default::default(),
                main_skill: Some(inst.main_skill.clone()),
            };
            let mut local: Option<CandidateKey> = None;
            let mut local_build: Option<Build> = None;
            let mut unit_evals = 0u64;
            let mut unit_feasible = 0u64;
            for (si, alloc) in chunk.iter().enumerate() {
                if let Some((flag, score, dps)) = evaluate_candidate(
                    &ev,
                    inst,
                    &skill_paths,
                    alloc,
                    attrs,
                    gear,
                    layout,
                    &devotion_paths,
                    &mut build,
                ) {
                    unit_evals += 1;
                    if flag == 1 {
                        unit_feasible += 1;
                    }
                    let key = CandidateKey {
                        flag,
                        score,
                        dps,
                        ordinal: base_ord + si as u64,
                    };
                    if local
                        .as_ref()
                        .is_none_or(|k: &CandidateKey| better_key(&key, k))
                    {
                        local = Some(key);
                        local_build = Some(build.clone());
                    }
                }
            }
            (
                local.unwrap_or(CandidateKey {
                    flag: 0,
                    score: -1.0,
                    dps: 0.0,
                    ordinal: u64::MAX,
                }),
                local_build.unwrap_or_default(),
                unit_evals,
                unit_feasible,
            )
        })
        .collect();

    let mut evals = 0u64;
    let mut feasible = 0u64;
    let mut best: Option<CandidateKey> = None;
    let mut best_build: Option<Build> = None;
    for (key, build, unit_evals, unit_feasible) in outcomes {
        evals += unit_evals;
        feasible += unit_feasible;
        if best.as_ref().is_none_or(|k| better_key(&key, k)) {
            best = Some(key);
            best_build = Some(build);
        }
    }
    let key = best.unwrap_or(CandidateKey {
        flag: 0,
        score: 0.0,
        dps: 0.0,
        ordinal: 0,
    });
    ExhaustiveResult {
        rank: (key.flag, key.score, 0.0, key.dps),
        score: key.score,
        dps: key.dps,
        build: best_build.unwrap_or_default(),
        space,
        evals,
        feasible,
        elapsed: start.elapsed(),
    }
}

/// Every legal allocation of `budget` (or fewer) points over the mastery bar
/// and the tree's skills, respecting mastery requirements. Skills are in the
/// allocator's table order (tree order, sorted by path).
fn enumerate_skill_allocations(inst: &Instance) -> (Vec<SkillAlloc>, Vec<String>) {
    let m = inst.synthetic.as_ref().expect("synthetic instance");
    let tree = m
        .trees
        .iter()
        .find(|t| t.id == inst.classes[0])
        .expect("class tree");
    let mut skills: Vec<&Skill> = tree.skills.iter().collect();
    skills.sort_by(|a, b| a.path.cmp(&b.path));
    let paths: Vec<String> = skills.iter().map(|s| s.path.clone()).collect();
    let cap = tree.mastery.max_level.min(50) as u16;
    let budget = inst.skill_budget;
    let mut out: Vec<SkillAlloc> = Vec::new();
    let mut points = vec![0u8; skills.len()];
    fn rec(
        skills: &[&Skill],
        points: &mut [u8],
        idx: usize,
        remaining: u32,
        mastery: u16,
        out: &mut Vec<SkillAlloc>,
    ) {
        if idx == skills.len() {
            out.push(SkillAlloc {
                mastery,
                points: points
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &p)| if p > 0 { Some((i as u8, p)) } else { None })
                    .collect(),
            });
            return;
        }
        let s = skills[idx];
        let req = u16::from(s.mastery_req);
        let max_pts = if mastery >= req { s.max_level } else { 0 };
        for p in 0..=max_pts.min(remaining as u8) {
            points[idx] = p;
            rec(
                skills,
                points,
                idx + 1,
                remaining - u32::from(p),
                mastery,
                out,
            );
        }
        points[idx] = 0;
    }
    for m0 in 0..=cap {
        rec(
            &skills,
            &mut points,
            0,
            budget - u32::from(m0),
            m0,
            &mut out,
        );
    }
    (out, paths)
}

/// Every attribute distribution spending exactly `budget` points.
fn enumerate_attributes(budget: u32) -> Vec<[u16; 3]> {
    let mut out = Vec::new();
    for p in 0..=budget {
        for c in 0..=(budget - p) {
            let s = budget - p - c;
            out.push([p as u16, c as u16, s as u16]);
        }
    }
    out
}

/// Every legal devotion layout (affinity chains + budget), as constellation
/// indices into the instance's sorted constellation list.
fn enumerate_devotion_layouts(inst: &Instance) -> (Vec<DevotionAlloc>, Vec<String>) {
    let rules = devotion_rules(inst);
    let mut paths: Vec<String> = rules.constellations.keys().cloned().collect();
    paths.sort();
    let n = paths.len();
    let mut out = Vec::new();
    for mask in 0u32..(1u32 << n) {
        let layout: Vec<String> = (0..n)
            .filter(|&i| mask & (1 << i) != 0)
            .map(|i| paths[i].clone())
            .collect();
        if rules.legal(&layout) {
            out.push(
                (0..n)
                    .filter(|&i| mask & (1 << i) != 0)
                    .map(|i| i as u8)
                    .collect(),
            );
        }
    }
    (out, paths)
}

/// Every gear combination over the instance's candidate slots.
fn enumerate_gear(inst: &Instance) -> Vec<GearAlloc> {
    let m = inst.synthetic.as_ref().expect("synthetic instance");
    let mut per_slot: Vec<(Slot, Vec<String>)> = Vec::new();
    for &slot in &inst.gear_slots {
        let candidates: Vec<String> = m.items.by_slot[gd_model::items::slot_index(slot)]
            .iter()
            .map(|&id| m.items.items[id as usize].path.clone())
            .collect();
        per_slot.push((slot, candidates));
    }
    let mut out = Vec::new();
    let mut counters = vec![0usize; per_slot.len()];
    loop {
        let combo: Vec<(Slot, String)> = per_slot
            .iter()
            .zip(counters.iter())
            .map(|((slot, cands), &c)| (*slot, cands[c].clone()))
            .collect();
        out.push(combo);
        let mut i = 0;
        loop {
            if i == per_slot.len() {
                return out;
            }
            counters[i] += 1;
            if counters[i] < per_slot[i].1.len() {
                break;
            }
            counters[i] = 0;
            i += 1;
        }
    }
}

/// Assemble a candidate build and evaluate it exactly. Returns the solver
/// ordering triple (feasibility flag, instance score, search-visible dps);
/// illegal candidates (exclusive rule, actives range, gear requirements) are
/// skipped before evaluation.
#[allow(clippy::too_many_arguments)]
fn evaluate_candidate(
    ev: &Evaluator,
    inst: &Instance,
    skill_paths: &[String],
    alloc: &SkillAlloc,
    attrs: [u16; 3],
    gear: &GearAlloc,
    layout: &DevotionAlloc,
    devotion_paths: &[String],
    build: &mut Build,
) -> Option<(u8, f32, f32)> {
    let m = inst.synthetic.as_ref().expect("synthetic instance");
    let tree = m
        .trees
        .iter()
        .find(|t| t.id == inst.classes[0])
        .expect("class tree");
    build.mastery = [alloc.mastery, 0];
    build.attributes = attrs;
    build.skills.points.clear();
    for &(i, p) in &alloc.points {
        build
            .skills
            .points
            .insert(skill_paths[i as usize].clone(), p);
    }
    // The one-exclusive rule: at most one exclusive skill may hold points.
    let mut exclusives = 0u8;
    for &(si, p) in &alloc.points {
        if p > 0
            && tree
                .skills
                .iter()
                .any(|sk| sk.path == skill_paths[si as usize] && sk.exclusive)
        {
            exclusives += 1;
        }
    }
    if exclusives > 1 {
        return None;
    }
    // Button-burden legality mirror of the search's constraint
    // enforcement: the deprecated actives range and the rotation,
    // ground-targeted, movement, and APM constraints are pre-filtered here
    // exactly as the search's move generation and the constraint report
    // enforce them, so the solver and the search agree on the space.
    let metrics = gd_model::skills::count_button_metrics(build, &m.trees, None);
    if let Some((lo, hi)) = inst.constraints.actives_range
        && (metrics.legacy_active_count < lo || metrics.legacy_active_count > hi)
    {
        return None;
    }
    if inst
        .constraints
        .max_rotation_buttons
        .is_some_and(|max| metrics.rotation_buttons > max)
    {
        return None;
    }
    if inst
        .constraints
        .max_ground_targeted
        .is_some_and(|max| metrics.ground_targeted_count > max)
    {
        return None;
    }
    if inst.constraints.require_movement_skill && metrics.movement_count == 0 {
        return None;
    }
    if inst
        .constraints
        .max_apm
        .is_some_and(|max| metrics.estimated_apm > max)
    {
        return None;
    }
    build.gear.items.clear();
    for (slot, path) in gear {
        build.gear.items.insert(*slot, path.clone());
    }
    build.devotions.constellations.clear();
    for &ci in layout {
        build
            .devotions
            .constellations
            .push(devotion_paths[ci as usize].clone());
    }
    // Legality mirror of the search's attribute pass: gear requirements are
    // checked against the fully folded base (character + gear + sets +
    // skills + devotions) at the candidate's own attributes.
    let cfg = CharConfig::from_allocations(inst.level, attrs, build.mastery);
    let mut base = vec![0.0; ev.vocab.len()];
    charsheet::fold_character(&mut base, ev.vocab, &cfg);
    ev.fold_gear(&mut base, &mut [], build);
    ev.fold_sets(&mut base, &mut [], build);
    ev.fold_skills_scoped(&mut base, &mut [], build);
    ev.fold_devotions(&mut base, &mut [], build);
    if !gear_requirements_met(ev, build, &base, inst.level) {
        return None;
    }
    let result = ev.evaluate_target(build, Some(&inst.main_skill), &inst.target, &cfg);
    let rank = rank_build(
        &Objective::Dps,
        &Baseline::default(),
        &inst.constraints,
        &result,
        &ev.cache,
    );
    Some((rank.0, inst.score(&result), result.dps))
}

// ---------------------------------------------------------------------------
// Harness metrics
// ---------------------------------------------------------------------------

/// One (timeout, seed) search run's measured outcome.
pub struct SeedRun {
    pub timeout: u64,
    pub seed: u64,
    /// The instance score of the run's best build, re-evaluated in-space
    /// (mastery clamped to the instance caps).
    pub best_score: f32,
    /// The search-visible dps of the run's best build.
    pub best_dps: f32,
    /// Whether the run's best build is constraint-feasible.
    pub feasible: bool,
    pub evals: u64,
    pub elapsed: Duration,
    pub first_feasible: Option<Duration>,
    pub cache_hits: u64,
    /// per-tier cache counters of the run's search.
    pub cache_stats: gd_evaluator::cache::CacheStats,
    /// the run's ALNS measurement (per-operator counters of the search
    /// chain); `None` in coordinate mode.
    pub alns_stats: Option<crate::alns::AlnsStats>,
    pub telemetry: Option<crate::search::SearchTelemetry>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BenchTelemetryRun {
    pub timeout: u64,
    pub seed: u64,
    pub telemetry: crate::search::SearchTelemetry,
}

/// The aggregated metrics of one instance (the documented eight).
pub struct BenchReport {
    pub instance: String,
    pub optimum: Option<ExhaustiveResult>,
    /// Per timeout: best score over seeds, variance stats, evals/sec.
    pub timepoints: Vec<TimePoint>,
    /// Minimum over runs of the first feasible-solution time.
    pub first_feasible: Option<Duration>,
    /// Fraction of runs whose best build is constraint-feasible.
    pub feasibility_rate: f32,
    /// Unique nondominated builds across all runs' archives (: the
    /// epsilon-dominance archive over the eight objective dimensions — dps,
    /// clear, survival, burst, energy, buttons, apm, farm — distinct by the
    /// canonical build hash).
    pub nondominated: usize,
    pub total_evals: u64,
    pub total_elapsed: Duration,
    /// counter: 0 until the incremental-evaluation cache lands.
    pub cache_hits: u64,
    /// per-tier cache counters aggregated over the runs (present when
    /// the runs were produced by the search).
    pub cache_breakdown: Option<gd_evaluator::cache::CacheStats>,
    /// the search architecture the runs used.
    pub search_mode: crate::alns::SearchMode,
    /// per-operator ALNS measurement aggregated over the runs (present
    /// in alns mode).
    pub alns: Option<crate::alns::AlnsStats>,
    pub telemetry: Vec<BenchTelemetryRun>,
}

pub struct TimePoint {
    pub timeout: u64,
    pub best: f32,
    pub mean: f32,
    pub stddev: f32,
    pub min: f32,
    pub max: f32,
    pub evals_per_sec: f32,
    /// (optimum - best) / optimum where an optimum is known.
    pub gap: Option<f32>,
}

/// Run one deterministic ALNS adequacy cell with solver-backed gear repair.
/// Callers supply the feasible seed and ordinary search configuration so the
/// same entrypoint can cover topology fixtures and real-data seed matrices.
pub fn run_kernel_alns_case<'a>(
    ev: Evaluator<'a>,
    items: &ItemDb,
    mut cfg: SearchConfig,
    feasible_seed: Build,
    kernel: crate::alns::KernelRepairConfig,
) -> Result<(crate::search::SearchOutcome, crate::search::SearchTelemetry), String> {
    kernel.validate().map_err(str::to_string)?;
    cfg.search_mode = crate::alns::SearchMode::Alns;
    cfg.kernel_repair = Some(kernel);
    cfg.initial_build = Some(feasible_seed);
    cfg.preserve_initial_build = true;
    let mut engine = SearchEngine::try_new(ev, cfg)?;
    engine.enable_telemetry();
    engine.enable_result_timing();
    let outcome = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .map_err(|error| error.to_string())?
        .install(|| engine.run(items));
    Ok((outcome, engine.telemetry_snapshot()))
}

#[cfg(test)]
fn run_one(
    inst: &Instance,
    timeout: Duration,
    seed: u64,
    rotation: bool,
    mode: crate::alns::SearchMode,
) -> (SeedRun, Vec<crate::archive::ArchiveEntry>) {
    run_one_with_telemetry(inst, timeout, seed, rotation, mode, false)
}

fn run_one_with_telemetry(
    inst: &Instance,
    timeout: Duration,
    seed: u64,
    rotation: bool,
    mode: crate::alns::SearchMode,
    detailed_telemetry: bool,
) -> (SeedRun, Vec<crate::archive::ArchiveEntry>) {
    let items = &inst.synthetic.as_ref().expect("synthetic instance").items;
    let mut cfg = inst.search_config(timeout, seed, rotation);
    cfg.search_mode = mode;
    // The search's gear beam is itself rayon-parallel. The harness runs many
    // searches concurrently; without scoping, each search would fan out over
    // the whole machine and the wall-clock deadline would make the completed
    // restart count (and with it the per-seed result) depend on run-to-run
    // scheduling. A one-thread pool per search gives every concurrent search
    // a stable full core, so the 30-seed variance reproduces across runs.
    let mut engine = SearchEngine::new(inst.evaluator(), cfg);
    if detailed_telemetry {
        engine.enable_telemetry();
    }
    let outcome = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("search pool")
        .install(|| engine.run(items));
    // Re-evaluate the reported builds in-space (mastery clamped to the
    // instance's caps) so the measured builds are provably inside the
    // instance's space.
    let ev = inst.evaluator();
    let mut best_score = f32::NEG_INFINITY;
    let mut best_dps = 0.0f32;
    let mut feasible = false;
    for (_, build, _) in &outcome.builds {
        let mut b = build.clone();
        inst.clamp_to_space(&mut b);
        let cfg = CharConfig::from_allocations(inst.level, b.attributes, b.mastery);
        let result = ev.evaluate_target(&b, Some(&inst.main_skill), &inst.target, &cfg);
        let score = inst.score(&result);
        let report = inst.constraints.evaluate(&result);
        if score > best_score || (score == best_score && !feasible && report.feasible) {
            best_score = score;
            best_dps = result.dps_total();
            feasible = report.feasible;
        }
    }
    let run = SeedRun {
        timeout: timeout.as_secs(),
        seed,
        best_score,
        best_dps,
        feasible,
        evals: outcome.evals,
        elapsed: outcome.elapsed,
        first_feasible: outcome.first_feasible,
        cache_hits: outcome.cache_hits,
        cache_stats: outcome.cache_stats,
        alns_stats: outcome.alns_stats,
        telemetry: detailed_telemetry.then(|| engine.telemetry_snapshot()),
    };
    (run, outcome.archive)
}

/// Run the search pipeline on an instance over the time-quality curve
/// {1, 10, max} x seeds, in parallel. `optimum` carries the exhaustive
/// result when one is known (restricted + archetype instances).
pub fn run_bench(
    inst: &Instance,
    timeouts: &[u64],
    seed_count: usize,
    _threads: usize,
    optimum: Option<ExhaustiveResult>,
    rotation: bool,
    mode: crate::alns::SearchMode,
    detailed_telemetry: bool,
) -> BenchReport {
    let mut jobs: Vec<(u64, u64)> = Vec::new();
    for &t in timeouts {
        for s in 0..seed_count {
            jobs.push((t, s as u64));
        }
    }
    let results: Vec<(SeedRun, Vec<crate::archive::ArchiveEntry>)> = jobs
        .into_par_iter()
        .with_min_len(1)
        .map(|(t, s)| {
            run_one_with_telemetry(
                inst,
                Duration::from_secs(t),
                s,
                rotation,
                mode,
                detailed_telemetry,
            )
        })
        .collect();

    let mut all_archive: Vec<crate::archive::ArchiveEntry> = Vec::new();
    let mut runs: Vec<SeedRun> = Vec::new();
    for (run, entries) in results {
        all_archive.extend(entries);
        runs.push(run);
    }
    aggregate_report(inst.name.clone(), runs, all_archive, optimum)
}

/// The same aggregation for a real-data instance (full-scale): `inst` is the
/// definition, the evaluator/items come from the loaded game data, and the
/// score is the main-skill dps.
#[allow(clippy::too_many_arguments)]
pub fn run_bench_full(
    inst: &Instance,
    ev: Evaluator<'_>,
    items: &ItemDb,
    timeouts: &[u64],
    seed_count: usize,
    _threads: usize,
    rotation: bool,
    mode: crate::alns::SearchMode,
    detailed_telemetry: bool,
) -> BenchReport {
    let jobs: Vec<(u64, u64)> = timeouts
        .iter()
        .flat_map(|&t| (0..seed_count).map(move |s| (t, s as u64)))
        .collect();
    let results: Vec<(SeedRun, Vec<crate::archive::ArchiveEntry>)> = jobs
        .into_par_iter()
        .with_min_len(1)
        .map(|(t, s)| {
            let mut ev2 = Evaluator {
                trees: ev.trees,
                items: ev.items,
                vocab: ev.vocab,
                constellations: ev.constellations,
                star_stats: ev.star_stats,
                affinity: ev.affinity,
                devotion_names: ev.devotion_names,
                procs: ev.procs,
                sets: ev.sets,
                skill_index: Default::default(),
                item_sets: Default::default(),
                refs: Default::default(),
                sheet_refs: charsheet::sheet_refs(ev.vocab),
                roll_mode: ev.roll_mode,
                imported_slot_rolls: Default::default(),
                data_fingerprint: 0,
                hash_values: std::collections::HashMap::new(),
                cache: Default::default(),
                bonus_cache: Default::default(),
            };
            ev2.build_index();
            let mut cfg = inst.search_config(Duration::from_secs(t), s, rotation);
            cfg.search_mode = mode;
            let mut engine = SearchEngine::new(ev2, cfg);
            if detailed_telemetry {
                engine.enable_telemetry();
            }
            let outcome = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .expect("search pool")
                .install(|| engine.run(items));
            let mut best_score = f32::NEG_INFINITY;
            let mut best_dps = 0.0f32;
            let mut feasible = false;
            for (_, build, _) in &outcome.builds {
                let cfg2 =
                    CharConfig::from_allocations(inst.level, build.attributes, build.mastery);
                let result = ev.evaluate_target(build, Some(&inst.main_skill), &inst.target, &cfg2);
                let report = inst.constraints.evaluate(&result);
                if result.dps_total() > best_score
                    || (result.dps_total() == best_score && !feasible && report.feasible)
                {
                    best_score = result.dps_total();
                    best_dps = result.dps_total();
                    feasible = report.feasible;
                }
            }
            (
                SeedRun {
                    timeout: t,
                    seed: s,
                    best_score,
                    best_dps,
                    feasible,
                    evals: outcome.evals,
                    elapsed: outcome.elapsed,
                    first_feasible: outcome.first_feasible,
                    cache_hits: outcome.cache_hits,
                    cache_stats: outcome.cache_stats,
                    alns_stats: outcome.alns_stats,
                    telemetry: detailed_telemetry.then(|| engine.telemetry_snapshot()),
                },
                outcome.archive,
            )
        })
        .collect();
    let mut all_archive: Vec<crate::archive::ArchiveEntry> = Vec::new();
    let mut runs: Vec<SeedRun> = Vec::new();
    for (run, entries) in results {
        all_archive.extend(entries);
        runs.push(run);
    }
    aggregate_report(inst.name.clone(), runs, all_archive, None)
}

fn aggregate_report(
    instance: String,
    runs: Vec<SeedRun>,
    all_archive: Vec<crate::archive::ArchiveEntry>,
    optimum: Option<ExhaustiveResult>,
) -> BenchReport {
    let telemetry: Vec<BenchTelemetryRun> = runs
        .iter()
        .filter_map(|run| {
            run.telemetry.clone().map(|telemetry| BenchTelemetryRun {
                timeout: run.timeout,
                seed: run.seed,
                telemetry,
            })
        })
        .collect();
    let mut timeouts: Vec<u64> = runs.iter().map(|r| r.timeout).collect();
    timeouts.sort_unstable();
    timeouts.dedup();
    let mut timepoints = Vec::new();
    for &t in &timeouts {
        let at: Vec<&SeedRun> = runs.iter().filter(|r| r.timeout == t).collect();
        let best = at
            .iter()
            .map(|r| r.best_score)
            .fold(f32::NEG_INFINITY, f32::max);
        let mean = at.iter().map(|r| r.best_score).sum::<f32>() / at.len() as f32;
        let variance = at
            .iter()
            .map(|r| (r.best_score - mean).powi(2))
            .sum::<f32>()
            / at.len() as f32;
        let min = at
            .iter()
            .map(|r| r.best_score)
            .fold(f32::INFINITY, f32::min);
        let max = at
            .iter()
            .map(|r| r.best_score)
            .fold(f32::NEG_INFINITY, f32::max);
        let evals: u64 = at.iter().map(|r| r.evals).sum();
        let elapsed: Duration = at.iter().map(|r| r.elapsed).sum();
        let gap = optimum.as_ref().map(|o| {
            let base = o.score.max(1e-9);
            (base - best) / base
        });
        timepoints.push(TimePoint {
            timeout: t,
            best,
            mean,
            stddev: variance.sqrt(),
            min,
            max,
            evals_per_sec: evals as f32 / elapsed.as_secs_f32().max(1e-9),
            gap,
        });
    }
    let first_feasible = runs.iter().filter_map(|r| r.first_feasible).min();
    let feasible_runs = runs.iter().filter(|r| r.feasible).count();
    let nondominated = unique_archive_count(&all_archive);
    let search_mode = runs
        .first()
        .map(|r| {
            r.alns_stats
                .as_ref()
                .map(|_| crate::alns::SearchMode::Alns)
                .unwrap_or(crate::alns::SearchMode::Coordinate)
        })
        .unwrap_or(crate::alns::SearchMode::Coordinate);
    let mut alns: Option<crate::alns::AlnsStats> = None;
    if search_mode == crate::alns::SearchMode::Alns {
        let mut agg = runs
            .iter()
            .filter_map(|r| r.alns_stats.as_ref())
            .next()
            .cloned()
            .expect("alns runs carry stats");
        for r in runs.iter().filter_map(|r| r.alns_stats.as_ref()).skip(1) {
            agg.merge(r);
        }
        alns = Some(agg);
    }
    BenchReport {
        instance,
        optimum,
        timepoints,
        first_feasible,
        feasibility_rate: feasible_runs as f32 / runs.len().max(1) as f32,
        nondominated,
        total_evals: runs.iter().map(|r| r.evals).sum(),
        total_elapsed: runs.iter().map(|r| r.elapsed).sum(),
        cache_hits: runs.iter().map(|r| r.cache_hits).sum(),
        cache_breakdown: Some(gd_evaluator::cache::CacheStats {
            fold_requests: runs.iter().map(|r| r.cache_stats.fold_requests).sum(),
            fold_hits: runs.iter().map(|r| r.cache_stats.fold_hits).sum(),
            score_requests: runs.iter().map(|r| r.cache_stats.score_requests).sum(),
            score_hits: runs.iter().map(|r| r.cache_stats.score_hits).sum(),
            ledger_requests: runs.iter().map(|r| r.cache_stats.ledger_requests).sum(),
            ledger_hits: runs.iter().map(|r| r.cache_stats.ledger_hits).sum(),
            evictions: runs.iter().map(|r| r.cache_stats.evictions).sum(),
        }),
        search_mode,
        alns,
        telemetry,
    }
}

/// Count the unique nondominated builds across the runs' archives: every
/// archive entry is already epsilon-nondominated over the eight objective
/// dimensions and unique within its run (the archive rejects duplicate
/// semantic builds by the canonical hash); the bench-level count is the
/// distinct-hash union across runs.
fn unique_archive_count(entries: &[crate::archive::ArchiveEntry]) -> usize {
    let mut seen = std::collections::HashSet::new();
    entries.iter().filter(|e| seen.insert(e.hash)).count()
}

// ---------------------------------------------------------------------------
// Optima fixture table
// ---------------------------------------------------------------------------

/// One stored optimum (fixture table row).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimumEntry {
    pub name: String,
    pub family: String,
    /// The instance score (main DPS + pet DPS) of the exhaustive optimum.
    pub score: f32,
    /// The search-visible dps of the optimum build.
    pub dps: f32,
    /// Feasibility flag of the optimum rank.
    pub flag: u8,
    pub evals: u64,
    pub space: u64,
    pub feasible: u64,
    /// Solver wall-clock time, milliseconds.
    pub elapsed_ms: u64,
}

/// The fixture table: the optima of every known-optimum instance plus the
/// model fingerprint they were computed under.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimaTable {
    pub fingerprint: String,
    pub generated: String,
    pub instances: Vec<OptimumEntry>,
}

/// The fixture table path: <repo>/fixtures/bench/optima.json (resolved from
/// the crate manifest so tests and the CLI agree).
pub fn default_table_path() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    root.join("..")
        .join("..")
        .join("fixtures")
        .join("bench")
        .join("optima.json")
}

pub fn load_table(path: &Path) -> anyhow::Result<OptimaTable> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("cannot read optima table {}: {e}", path.display()))?;
    let table: OptimaTable = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("cannot parse optima table {}: {e}", path.display()))?;
    Ok(table)
}

pub fn save_table(table: &OptimaTable, path: &Path) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(table)?;
    std::fs::write(path, text)?;
    Ok(())
}

/// The table's entry for an instance, if present and computed under the
/// current model fingerprint.
pub fn table_entry<'a>(table: &'a OptimaTable, name: &str) -> Option<&'a OptimumEntry> {
    if table.fingerprint != BENCH_FINGERPRINT {
        return None;
    }
    table.instances.iter().find(|e| e.name == name)
}

/// Evaluate every candidate of a tiny instance's space and produce its
/// archive point (the same `archive_point` the search uses, so the
/// enumerated front is comparable to the search's). Crate-public (test
/// build): the diverse-mode fixture tests verify their fronts against
/// it.
#[cfg(test)]
pub(crate) fn enumerate_archive_points(
    inst: &Instance,
) -> Vec<(u64, crate::archive::ArchivePoint)> {
    let ev = inst.evaluator();
    let (allocs, paths) = enumerate_skill_allocations(inst);
    let mut out = Vec::new();
    for alloc in &allocs {
        let mut build = Build {
            rolls: Default::default(),
            level: inst.level,
            classes: inst.classes,
            mastery: [0, 0],
            attributes: [0, 0, 0],
            skills: SkillPoints {
                points: HashMap::new(),
            },
            devotions: Default::default(),
            gear: Default::default(),
            main_skill: Some(inst.main_skill.clone()),
        };
        build.mastery = [alloc.mastery, 0];
        for &(i, p) in &alloc.points {
            build.skills.points.insert(paths[i as usize].clone(), p);
        }
        let cfg = CharConfig::from_allocations(inst.level, build.attributes, build.mastery);
        let result = ev.evaluate_target(&build, Some(&inst.main_skill), &inst.target, &cfg);
        if !inst.constraints.evaluate(&result).feasible {
            continue;
        }
        let point = crate::archive::archive_point(
            &ev,
            &build,
            Some(&inst.main_skill),
            &cfg,
            None,
            result.dps_total(),
            &result.metrics,
            result.sheet.energy_regen,
            result.energy_cost_per_sec,
            result.sheet.life,
        );
        out.push((ev.build_hash(&build), point));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_scoping_defaults_are_off() {
        let cfg = SearchConfig::default();
        assert!(cfg.skill_budget.is_none());
        assert!(cfg.attribute_budget.is_none());
        assert!(cfg.devotion_budget.is_none());
        let vocab = StatVocab::new();
        let trees = vec![empty_tree(1)];
        let db = empty_items();
        let sets = HashMap::new();
        let mut ev = Evaluator {
            trees: &trees,
            items: &db,
            vocab: &vocab,
            constellations: &HashMap::new(),
            star_stats: &HashMap::new(),
            affinity: &HashMap::new(),
            devotion_names: &HashMap::new(),
            procs: &HashMap::new(),
            sets: &sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let constraints = loose_constraints();
        let a = crate::allocator::AttributeAllocator::new(
            &ev,
            &constraints,
            Objective::Dps,
            Baseline::default(),
            bare_target(),
            None,
            100,
        );
        assert!(a.budget.is_none());
    }

    /// The library is deterministic and complete: 8 restricted + 9
    /// archetype instances with known optima.
    #[test]
    fn library_has_expected_shape() {
        let lib = library();
        let restricted: Vec<&Instance> = lib
            .iter()
            .filter(|i| i.family == Family::Restricted)
            .collect();
        let archetype: Vec<&Instance> = lib
            .iter()
            .filter(|i| i.family == Family::Archetype)
            .collect();
        assert_eq!(
            restricted.len(),
            9,
            "nine restricted instances (R9: M-A button burden)"
        );
        assert_eq!(archetype.len(), 9, "nine archetype instances");
        for inst in lib.iter().filter(|i| i.synthetic.is_some()) {
            assert!(
                inst.main_skill.contains("main")
                    || inst.main_skill.contains("_")
                    || [
                        "grenado", "panetti", "aar", "wps", "dar", "swarm", "thorn", "counter",
                        "claw"
                    ]
                    .iter()
                    .any(|k| inst.main_skill.contains(k)),
                "main skill of {}",
                inst.name
            );
        }
        // Determinism: building twice gives identical spaces.
        let lib2 = library();
        for (a, b) in lib.iter().zip(lib2.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.skill_budget, b.skill_budget);
            let (al, _) = enumerate_skill_allocations(a);
            let (bl, _) = enumerate_skill_allocations(b);
            assert_eq!(al.len(), bl.len(), "{} allocation count", a.name);
        }
    }

    /// The exhaustive solver is deterministic across runs and thread counts
    /// (ties resolve to the first candidate in enumeration order).
    #[test]
    fn exhaustive_solver_is_deterministic() {
        let lib = library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .unwrap();
        let a = solve_exhaustive(r8, 1);
        let b = solve_exhaustive(r8, 4);
        assert_eq!(a.score, b.score);
        assert_eq!(a.evals, b.evals);
        assert!(a.score > 0.0, "r8 optimum must be positive: {}", a.score);
        assert!(a.space > 0);
        assert!(a.evals > 0 && a.evals <= a.space);
    }

    /// Smoke: the search pipeline runs on a synthetic instance and returns
    /// feasible builds within the instance's space.
    #[test]
    fn search_runs_on_synthetic_instance() {
        let lib = library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .unwrap();
        let (run, builds) = run_one(
            r1,
            Duration::from_secs(5),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        assert!(run.best_score > 0.0, "search found a positive score");
        assert!(
            run.feasible,
            "loose constraints: the best build is feasible"
        );
        assert!(run.evals > 0);
        let _ = builds;
    }

    /// A `SearchConfig` without a meaningful BuildPolicy behaves
    /// exactly as earlier. The policy field is optional; `None` means
    /// unrestricted, and no search code branches on it. The default is
    /// `None`, and two policy-less full-pipeline runs on the same bounded
    /// fixture agree exactly (the path is deterministic given a seed) and
    /// still meet the known-optimum
    /// floor from the optima table.
    #[test]
    fn policy_none_preserves_the_pre_wave2_search_path() {
        assert!(
            SearchConfig::default().policy.is_none(),
            "the default policy must be unrestricted (None means unrestricted)"
        );
        let lib = library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .unwrap();
        let (a, archive) = run_one(
            r1,
            Duration::from_secs(5),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        let (b, _) = run_one(
            r1,
            Duration::from_secs(5),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        assert_eq!(
            a.best_score, b.best_score,
            "policy-less runs on the same fixture must agree exactly"
        );
        assert_eq!(a.feasible, b.feasible);
        assert_eq!(a.best_score.to_bits(), 430.86255_f32.to_bits());
        assert_eq!(
            archive.iter().map(|e| e.hash).collect::<Vec<_>>(),
            vec![6392583962100540797_u64],
            "R1 archive build fingerprint changed from reference"
        );
        // The policy-less result still meets the table's ground truth.
        let table = load_table(&default_table_path()).expect("fixtures/bench/optima.json");
        let entry = table_entry(&table, "restricted-r1-skills").expect("R1 table entry");
        assert_eq!(a.best_score.to_bits(), entry.score.to_bits());
    }

    /// ALNS must run with a compatible, non-empty policy on the
    /// restricted corpus. The main skill stays pinned while other domains
    /// remain movable. Both fixed seeds must generate and accept candidates;
    /// every reported or archived build must pass the same policy.
    #[test]
    fn alns_compatible_policies_cover_restricted_corpus() {
        for name in [
            "restricted-r1-skills",
            "restricted-r3-devotions",
            "restricted-r8-requirements",
        ] {
            let inst = library()
                .into_iter()
                .find(|instance| instance.name == name)
                .expect("restricted instance");
            let optimum = solve_exhaustive(&inst, 1);
            let main_rank = optimum
                .build
                .skills
                .points
                .get(&inst.main_skill)
                .copied()
                .unwrap_or(0);
            let model = inst.synthetic.as_ref().expect("synthetic model");
            let devotions = if name == "restricted-r3-devotions" {
                let required = optimum
                    .build
                    .devotions
                    .constellations
                    .first()
                    .cloned()
                    .expect("R3 optimum uses a devotion");
                let forbidden = model
                    .constellations
                    .keys()
                    .find(|path| *path != &required)
                    .cloned()
                    .expect("R3 has an alternate devotion");
                gd_model::build_policy::CompiledDevotionPolicy {
                    required: std::collections::BTreeSet::from([required]),
                    forbidden: std::collections::BTreeSet::from([forbidden]),
                    ..Default::default()
                }
            } else {
                Default::default()
            };
            let policy = gd_model::build_policy::CompiledBuildPolicy {
                skills: gd_model::build_policy::CompiledSkillPolicy {
                    pins: std::collections::BTreeMap::from([(
                        inst.main_skill.clone(),
                        vec![gd_model::build_policy::SkillPinKind::Exact(main_rank)],
                    )]),
                },
                devotions,
                ..Default::default()
            };
            for seed in [17_u64, 29_u64] {
                let mut cfg = inst.search_config(Duration::from_secs(1), seed, false);
                cfg.search_mode = crate::alns::SearchMode::Alns;
                cfg.policy = Some(policy.clone());
                let items = &model.items;
                let mut engine = SearchEngine::new(inst.evaluator(), cfg);
                let outcome = rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .expect("search pool")
                    .install(|| engine.run(items));
                let stats = outcome.alns_stats.expect("ALNS stats");
                assert!(
                    stats.candidates_generated > 0 && stats.iterations > 0,
                    "{name} seed {seed}: ALNS path did not run"
                );
                assert!(
                    stats.accepted > 0,
                    "{name} seed {seed}: compatible policy allowed no accepted move"
                );
                assert!(!outcome.builds.is_empty(), "{name} seed {seed}: no output");
                for (_, build, _) in &outcome.builds {
                    assert!(policy.is_valid(
                        build,
                        &model.items,
                        &model.trees,
                        &model.constellations
                    ));
                }
                for entry in &outcome.archive {
                    assert!(policy.is_valid(
                        &entry.build,
                        &model.items,
                        &model.trees,
                        &model.constellations
                    ));
                }
            }
        }
    }

    /// The solver's optimum on the small R8 instance must be reachable by
    /// the search (both spaces are identical; the skill allocator is exact
    /// at budget 3 and the attribute phase enumerates all 6 distributions).
    #[test]
    fn search_reaches_optimum_on_small_requirements_instance() {
        let lib = library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .unwrap();
        let opt = solve_exhaustive(r8, 8);
        let (run, _) = run_one(
            r8,
            Duration::from_secs(20),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        let gap = (opt.score - run.best_score).abs() / opt.score.max(1e-9);
        assert!(
            gap < 0.01,
            "search must reach the R8 optimum: opt {} vs search {}",
            opt.score,
            run.best_score
        );
    }

    /// The search-coverage fix (the pet gap): the search's objective now
    /// reads `BuildResult::dps_total` (main DPS + the pet terms), so the
    /// archetype-pet instance is reachable — the search must allocate the
    /// summon and converge to the exhaustive optimum instead of scoring 0.
    #[test]
    fn search_reaches_pet_optimum_and_allocates_the_summon() {
        let lib = library();
        let pet = lib
            .iter()
            .find(|i| i.name == "archetype-pet")
            .expect("pet instance");
        let opt = solve_exhaustive(pet, 8);
        let (run, builds) = run_one(
            pet,
            Duration::from_secs(20),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        let gap = (opt.score - run.best_score).abs() / opt.score.max(1e-9);
        assert!(
            gap < 0.01,
            "search must reach the pet optimum: opt {} vs search {}",
            opt.score,
            run.best_score
        );
        let summon_allocated = builds.iter().any(|e| {
            (e.point.dps() - run.best_score).abs() < 1e-3
                && e.build.skills.points.get("thorn").copied().unwrap_or(0) > 0
        });
        assert!(
            summon_allocated,
            "the search's best build must allocate the summon"
        );
    }

    /// R9: the exhaustive optimum of the button-burden variant must
    /// respect the instance's rotation-button ceiling, and the search must
    /// reach it. Both the solver's legality mirror and the search's move
    /// generation enforce the ceiling, so the two spaces agree.
    #[test]
    fn r9_optimum_respects_the_rotation_button_ceiling() {
        let lib = library();
        let r9 = lib
            .iter()
            .find(|i| i.name == "restricted-r9-button-burden")
            .unwrap();
        assert_eq!(r9.constraints.max_rotation_buttons, Some(2));
        let opt = solve_exhaustive(r9, 8);
        assert!(opt.score > 0.0, "r9 optimum must be positive");
        let opt_build = opt.build;
        let trees = &r9.synthetic.as_ref().unwrap().trees;
        let metrics = gd_model::skills::count_button_metrics(&opt_build, trees, None);
        assert!(
            metrics.rotation_buttons <= 2,
            "the exhaustive optimum allocates {} rotation buttons under a ceiling of 2",
            metrics.rotation_buttons
        );
        let (run, _) = run_one(
            r9,
            Duration::from_secs(20),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        let gap = (opt.score - run.best_score).abs() / opt.score.max(1e-9);
        assert!(
            gap < 0.01,
            "search must reach the R9 optimum: opt {} vs search {}",
            opt.score,
            run.best_score
        );
    }

    /// The regression guard: pins best-objective-at-60s per instance.
    /// The floor is 90% of the exhaustive optimum — the search converges to
    /// the optimum well inside 60 s on every instance (observed at 1-10 s),
    /// so a 10% margin is tight enough to catch a search/evaluator
    /// regression yet loose enough to never flake on a slower machine. The
    /// pet instance used to be pinned at 0 (the search's objective could
    /// not see pet DPS); the search-coverage fix made it reachable, so the
    /// normal 90% floor applies to it like every other instance.
    #[test]
    fn bench_floors_at_60s_long_budget() {
        let path = default_table_path();
        let table = load_table(&path).expect("fixtures/bench/optima.json must exist");
        let lib = library();
        let _threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let jobs: Vec<(String, f32)> = lib
            .iter()
            .filter(|i| i.synthetic.is_some())
            .map(|i| {
                let entry = table_entry(&table, &i.name).expect("table entry");
                (i.name.clone(), entry.score * 0.9)
            })
            .collect();
        let results: Vec<(String, f32, f32)> = jobs
            .into_par_iter()
            .map(|(name, floor)| {
                let inst = lib.iter().find(|i| i.name == name).expect("instance");
                let (run, _) = run_one(
                    inst,
                    Duration::from_secs(60),
                    42,
                    false,
                    crate::alns::SearchMode::Coordinate,
                );
                (name, run.best_score, floor)
            })
            .collect();
        for (name, best, floor) in results {
            assert!(
                best >= floor,
                "{name}: 60 s best {best:.2} below the floor {floor:.2}",
            );
        }
    }

    /// The fixture table exists and covers every known-optimum instance.
    #[test]
    fn optima_table_covers_the_library() {
        let path = default_table_path();
        let table = load_table(&path).expect("fixtures/bench/optima.json must exist");
        assert_eq!(table.fingerprint, BENCH_FINGERPRINT);
        for inst in library() {
            let entry = table_entry(&table, &inst.name)
                .unwrap_or_else(|| panic!("table missing entry for {}", inst.name));
            assert!(entry.score > 0.0, "{} optimum must be positive", inst.name);
            assert!(entry.flag == 1, "{} optimum must be feasible", inst.name);
            assert!(entry.evals > 0);
        }
    }

    /// rotation-mode search on the single-skill instances holds the
    /// static-mode floors. The scheduler with one castable skill reproduces
    /// the isolated rate (the interval), so the rotation evaluation must
    /// not move the search away from the exhaustive optima.
    #[test]
    fn bench_floors_at_60s_rotation_mode_holds_floors_on_single_skill_instances_long_budget() {
        let path = default_table_path();
        let table = load_table(&path).expect("fixtures/bench/optima.json must exist");
        let lib = library();
        for name in ["restricted-r1-skills", "archetype-grenado"] {
            let inst = lib.iter().find(|i| i.name == name).expect("instance");
            let entry = table_entry(&table, name).expect("table entry");
            let (run, _) = run_one(
                inst,
                Duration::from_secs(60),
                42,
                true,
                crate::alns::SearchMode::Coordinate,
            );
            assert!(
                run.best_score >= entry.score * 0.9,
                "{name}: rotation-mode 60 s best {:.2} below the static floor {:.2}",
                run.best_score,
                entry.score * 0.9
            );
            assert!(
                run.best_score <= entry.score * 1.01,
                "{name}: rotation-mode best {:.2} exceeds the static optimum {:.2}",
                run.best_score,
                entry.score
            );
        }
    }

    /// ALNS must close the plateau gaps. The five instances whose
    /// coordinate search plateaus (R3 2.12%, grenado 3.16%, spam 4.53%,
    /// aar 3.41%, R8 0.69%) must reach within 1% of the exhaustive optimum
    /// in ALNS mode. The plateau escapes are the destroy/repair mechanics:
    /// the skill-branch destroy + DPS-biased reconstruction/allocator
    /// repairs reach allocations the exact allocator's basin cannot.
    #[test]
    fn alns_reaches_the_plateau_optima_long_budget() {
        let path = default_table_path();
        let table = load_table(&path).expect("fixtures/bench/optima.json must exist");
        let lib = library();
        for name in [
            "restricted-r3-devotions",
            "restricted-r8-requirements",
            "archetype-grenado",
            "archetype-spam",
            "archetype-aar",
        ] {
            let inst = lib.iter().find(|i| i.name == name).expect("instance");
            let entry = table_entry(&table, name).expect("table entry");
            let (run, _) = run_one(
                inst,
                Duration::from_secs(20),
                42,
                false,
                crate::alns::SearchMode::Alns,
            );
            let gap = (entry.score - run.best_score).max(0.0) / entry.score;
            assert!(
                gap < 0.01,
                "{name}: ALNS 20 s best {:.2} still {:.2}% below the optimum {:.2}",
                run.best_score,
                gap * 100.0,
                entry.score
            );
        }
    }

    /// the ALNS measurement contract — the reported block carries
    /// per-operator success rates, evals, runtimes, and a non-empty weight
    /// evolution, with every operator visited (the weight floor keeps the
    /// roulette from starving anyone) and the counters consistent.
    #[test]
    fn alns_reports_operator_stats_and_weight_evolution() {
        let lib = library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .unwrap();
        let (run, _) = run_one(
            r1,
            Duration::from_secs(8),
            42,
            false,
            crate::alns::SearchMode::Alns,
        );
        let stats = run.alns_stats.expect("alns runs carry stats");
        assert!(
            stats.iterations > 0 && stats.restarts > 0,
            "the chain must iterate: {} iterations, {} restarts",
            stats.iterations,
            stats.restarts
        );
        assert_eq!(
            stats.operators.len(),
            6 + 11,
            "six destroys + eleven repairs (adds farmability_repair)"
        );
        assert!(stats.initializations_started > 0);
        assert!(stats.initializations_completed > 0);
        assert!(stats.initializations_completed <= stats.initializations_started);
        assert_eq!(stats.candidates_generated, stats.iterations);
        assert!(stats.infeasible_candidates <= stats.candidates_generated);
        assert!(stats.initialization_runtime > Duration::ZERO);
        assert!(stats.search_runtime > Duration::ZERO);
        for op in &stats.operators {
            assert!(op.uses > 0, "{} must be used (weight floor)", op.name);
            assert!(
                op.improved <= op.accepted,
                "{}: improved <= accepted",
                op.name
            );
            assert!(op.accepted <= op.uses, "{}: accepted <= uses", op.name);
        }
        assert!(
            !stats.weight_samples.is_empty(),
            "weight evolution must be sampled"
        );
        let max_w = stats
            .final_destroy_weights
            .iter()
            .chain(stats.final_repair_weights.iter())
            .map(|(_, w)| *w)
            .fold(0.0f32, f32::max);
        assert!(
            max_w > 0.05 + 1e-3,
            "weights must differentiate (max {max_w:.3})"
        );
        for (_, w) in stats
            .final_destroy_weights
            .iter()
            .chain(stats.final_repair_weights.iter())
        {
            assert!(*w >= 0.05 - 1e-3, "no operator may starve below the floor");
        }
    }

    /// no feasible-set regressions — every build the ALNS chain reports
    /// must pass the shared validator (the destroy operators legalize before
    /// repair, so gated skill points and broken devotion layouts never reach
    /// the reported builds).
    #[test]
    fn alns_reported_builds_pass_the_validator() {
        let lib = library();
        for name in ["restricted-r3-devotions", "archetype-grenado"] {
            let inst = lib.iter().find(|i| i.name == name).expect("instance");
            let ev = inst.evaluator();
            let rules = gd_model::devotions::DevotionRules::new(
                ev.constellations,
                ev.affinity,
                ev.devotion_names,
            );
            let validator = gd_model::validation::BuildValidator::new(ev.trees, ev.items, rules);
            let (_, builds) = run_one(
                inst,
                Duration::from_secs(10),
                7,
                false,
                crate::alns::SearchMode::Alns,
            );
            assert!(!builds.is_empty(), "{name}: the chain must report builds");
            for e in &builds {
                assert!(
                    validator.is_valid(&e.build),
                    "{name}: ALNS build failed validation: {:?}",
                    validator
                        .validate(&e.build)
                        .iter()
                        .map(|x| x.code)
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    /// ALNS must not regress the instances the coordinate pipeline
    /// already solves exactly: the search-mode flag keeps the default
    /// behavior unchanged (SearchConfig default is coordinate), and the
    /// ALNS chain includes the coordinate warm-up, so the optimum instances
    /// hold their optima in both modes.
    #[test]
    fn alns_holds_the_already_solved_instances_long_budget() {
        let lib = library();
        for name in [
            "restricted-r1-skills",
            "restricted-r2-gear",
            "restricted-r4-full",
        ] {
            let inst = lib.iter().find(|i| i.name == name).expect("instance");
            let (run, _) = run_one(
                inst,
                Duration::from_secs(10),
                42,
                false,
                crate::alns::SearchMode::Alns,
            );
            let opt = solve_exhaustive(inst, 8);
            let gap = (opt.score - run.best_score).max(0.0) / opt.score;
            assert!(
                gap < 0.01,
                "{name}: ALNS 10 s best {:.2} below the optimum {:.2}",
                run.best_score,
                opt.score
            );
        }
    }

    /// the joint attrs+gear oracle must close the demonstrated R8 gap
    /// completely — the ALNS chain reaches the exhaustive optimum, where
    /// the beam-only repairs stalled at 0.69% (194.92 vs 196.28) on every
    /// seed before.
    #[test]
    fn m14_oracle_closes_the_r8_joint_gap() {
        let path = default_table_path();
        let table = load_table(&path).expect("fixtures/bench/optima.json must exist");
        let lib = library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let entry = table_entry(&table, "restricted-r8-requirements").expect("r8 table entry");
        for seed in [0u64, 7, 42] {
            let (run, _) = run_one(
                r8,
                Duration::from_secs(8),
                seed,
                false,
                crate::alns::SearchMode::Alns,
            );
            let gap = (entry.score - run.best_score).max(0.0) / entry.score;
            assert!(
                gap < 1e-4,
                "seed {seed}: R8 ALNS best {:.4} still {:.5}% below the optimum {:.4}",
                run.best_score,
                gap * 100.0,
                entry.score
            );
        }
    }

    /// every build the ALNS chain reports on R8 (the oracle-repaired
    /// instance) passes the shared validator — the oracle result is a
    /// candidate, and the candidate is guarded by the full validator.
    #[test]
    fn m14_oracle_reported_builds_pass_the_validator() {
        let lib = library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let ev = r8.evaluator();
        let rules = gd_model::devotions::DevotionRules::new(
            ev.constellations,
            ev.affinity,
            ev.devotion_names,
        );
        let validator = gd_model::validation::BuildValidator::new(ev.trees, ev.items, rules);
        let (run, builds) = run_one(
            r8,
            Duration::from_secs(10),
            7,
            false,
            crate::alns::SearchMode::Alns,
        );
        assert!(run.feasible, "the R8 chain must end feasible");
        assert!(!builds.is_empty(), "the chain must report builds");
        for e in &builds {
            assert!(
                validator.is_valid(&e.build),
                "R8 ALNS build failed validation: {:?}",
                validator
                    .validate(&e.build)
                    .iter()
                    .map(|x| x.code)
                    .collect::<Vec<_>>()
            );
        }
    }

    /// the failure-table measurement — the requirements-trap counters
    /// quantify the beam failure (the attribute/gear-beam repairs never
    /// close the trap; only the joint oracle repair does), and the rendered
    /// per-class table carries every class of the documented contract.
    #[test]
    fn m14_requirements_trap_failure_measurement() {
        let lib = library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let (run, _) = run_one(
            r8,
            Duration::from_secs(8),
            42,
            false,
            crate::alns::SearchMode::Alns,
        );
        let stats = run.alns_stats.expect("alns runs carry stats");
        assert!(
            stats.trap_iterations >= 1,
            "the R8 requirements trap must be observed"
        );
        assert!(
            stats.trap_closures >= 1,
            "the oracle must close the observed trap"
        );
        let attrs = stats.operator("attributes").expect("attributes repair");
        let beam = stats.operator("gear_beam").expect("gear beam repair");
        let oracle = stats.operator("attrs_gear_joint").expect("oracle repair");
        assert_eq!(
            attrs.trap_closes, 0,
            "the attribute allocator never closes the joint trap"
        );
        assert_eq!(
            beam.trap_closes, 0,
            "the gear beam never closes the joint trap"
        );
        assert!(
            oracle.trap_closes >= 1,
            "the joint oracle closes the trap it observes"
        );
        let rendered = stats.render_failures();
        for class in [
            "resistance_completion",
            "slot_compatibility",
            "set_counts",
            "requirements",
            "skill_budgets",
            "addon_legality",
        ] {
            assert!(
                rendered.contains(class),
                "the failure table must carry the {class} class"
            );
        }
    }

    /// The reference epsilon-front over a point list: the points whose
    /// epsilon-cells are not dominated by any other point's cell, one
    /// representative per cell (max `dps`, tie: lower hash) — the same
    /// representative rule the archive uses. Computed by pairwise
    /// comparison, independently of the archive's incremental insertion.
    fn reference_front(
        config: &crate::archive::ArchiveConfig,
        points: &[(u64, crate::archive::ArchivePoint)],
    ) -> Vec<(Vec<i64>, u64, crate::archive::ArchivePoint)> {
        // Dedup by canonical hash: the same semantic build appears once.
        let mut unique: Vec<(u64, crate::archive::ArchivePoint)> = Vec::new();
        for p in points {
            if !unique.iter().any(|(h, _)| *h == p.0) {
                unique.push(*p);
            }
        }
        let dominated: Vec<bool> = (0..unique.len())
            .map(|i| {
                (0..unique.len())
                    .any(|j| j != i && config.cell_dominates(&unique[j].1, &unique[i].1))
            })
            .collect();
        let mut by_cell: HashMap<Vec<i64>, Vec<(u64, crate::archive::ArchivePoint)>> =
            HashMap::new();
        for (i, p) in unique.iter().enumerate() {
            if dominated[i] {
                continue;
            }
            by_cell.entry(config.cell(&p.1)).or_default().push(*p);
        }
        let mut front: Vec<(Vec<i64>, u64, crate::archive::ArchivePoint)> = by_cell
            .into_iter()
            .map(|(cell, members)| {
                let best = members
                    .into_iter()
                    .max_by(|a, b| {
                        a.1.dps()
                            .partial_cmp(&b.1.dps())
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| b.0.cmp(&a.0))
                    })
                    .expect("nonempty cell");
                (cell, best.0, best.1)
            })
            .collect();
        front.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        front
    }

    /// acceptance: on the tiny archive-front instance the archive built
    /// by insertion equals the enumerated known epsilon-front (within
    /// epsilon, cell for cell), carries no duplicate-semantic entries, and
    /// is insertion-order independent.
    #[test]
    fn archive_front_matches_enumerated_known_front() {
        let inst = archive_front_instance();
        let points = enumerate_archive_points(&inst);
        assert!(
            points.len() >= 300,
            "the tiny instance must enumerate a real space, got {}",
            points.len()
        );
        // The clear and farm dimensions are degenerate on this space (no
        // pack-relevant skills, no gear): pinned so the front's structure is
        // documented.
        assert!(
            points.iter().all(|(_, p)| {
                p.value(crate::archive::Dimension::Clear) == 0.0
                    && p.value(crate::archive::Dimension::Farm) == 0.0
            }),
            "clear and farm must be degenerate on the tiny instance"
        );
        let config = crate::archive::ArchiveConfig {
            epsilons: [1.0, 1.0, 1.0, 0.1, 0.05, 1.0, 1.0, 1.0],
        };
        // The reference front by pairwise epsilon-dominance.
        let reference = reference_front(&config, &points);
        assert!(
            reference.len() >= 2,
            "the front must have a real tradeoff structure, got {} cells",
            reference.len()
        );
        // The archive by incremental insertion.
        let mut archive = crate::archive::Archive::new(config.clone());
        for (hash, point) in &points {
            archive.insert(*hash, Build::default(), *point);
        }
        let mut archive_cells: Vec<Vec<i64>> = archive
            .entries()
            .iter()
            .map(|e| config.cell(&e.point))
            .collect();
        archive_cells.sort();
        let reference_cells: Vec<Vec<i64>> = reference.iter().map(|(c, _, _)| c.clone()).collect();
        assert_eq!(
            archive_cells, reference_cells,
            "the archive front must equal the enumerated known front cell for cell"
        );
        // No duplicate-semantic entries: distinct hashes and one per cell.
        let hashes: std::collections::HashSet<u64> =
            archive.entries().iter().map(|e| e.hash).collect();
        assert_eq!(hashes.len(), archive.len());
        assert_eq!(archive_cells.len(), archive.len());
        // Insertion-order independence: reversing the enumeration produces
        // the identical front.
        let mut reversed = crate::archive::Archive::new(config.clone());
        for (hash, point) in points.iter().rev() {
            reversed.insert(*hash, Build::default(), *point);
        }
        let mut reversed_cells: Vec<Vec<i64>> = reversed
            .entries()
            .iter()
            .map(|e| config.cell(&e.point))
            .collect();
        reversed_cells.sort();
        assert_eq!(archive_cells, reversed_cells);
    }

    /// the search's archive never fabricates candidates — every
    /// archived point matches an enumerated candidate of the instance space
    /// exactly (the archive only records builds the search actually
    /// produced), the archive's own entries are internally
    /// epsilon-nondominated, and no duplicate semantic builds appear. The
    /// search is not expected to reach the whole enumerated front (that is
    /// the / gap territory), so no coverage assertion is made.
    #[test]
    fn search_archive_is_within_the_enumerated_known_front() {
        let inst = archive_front_instance();
        let points = enumerate_archive_points(&inst);
        let config = crate::archive::ArchiveConfig::default();
        let (run, entries) = run_one(
            &inst,
            Duration::from_secs(10),
            42,
            false,
            crate::alns::SearchMode::Coordinate,
        );
        assert!(
            run.feasible,
            "the tiny instance must produce a feasible build in 10 s"
        );
        assert!(
            !entries.is_empty(),
            "a feasible search must populate the archive"
        );
        let hashes: std::collections::HashSet<u64> = entries.iter().map(|e| e.hash).collect();
        assert_eq!(hashes.len(), entries.len(), "no duplicate-semantic entries");
        // Every archived point is a real candidate: the enumeration
        // contains a build with the identical canonical hash.
        let enumerated_hashes: std::collections::HashSet<u64> =
            points.iter().map(|(h, _)| *h).collect();
        for e in &entries {
            assert!(
                enumerated_hashes.contains(&e.hash),
                "search archived a build the instance space does not contain (hash {:016x})",
                e.hash
            );
        }
        // The archive's own invariant: no entry epsilon-dominates another.
        for (i, a) in entries.iter().enumerate() {
            for (j, b) in entries.iter().enumerate() {
                if i != j {
                    assert!(
                        !config.cell_dominates(&a.point, &b.point),
                        "search archive holds an internally dominated entry"
                    );
                }
            }
        }
    }

    /// warm-start: the injected build is the chain's starting incumbent.
    /// Restart 0 skips its own coordinate warm-up (no initializations
    /// started) and the destroy/repair loop runs from the injected build.
    /// Injecting the exhaustive optimum pins the reported best to it —
    /// nothing beats the optimum — so the run proves the chain seeded from
    /// the injected incumbent instead of re-running init.
    #[test]
    fn alns_starts_from_the_injected_incumbent() {
        let lib = library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .expect("r1 instance");
        let optimum = solve_exhaustive(r1, 8);
        let items = &r1.synthetic.as_ref().expect("synthetic instance").items;
        let mut cfg = r1.search_config(Duration::from_secs(6), 42, false);
        cfg.search_mode = crate::alns::SearchMode::Alns;
        cfg.initial_build = Some(optimum.build.clone());
        let mut engine = SearchEngine::new(r1.evaluator(), cfg);
        let outcome = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("search pool")
            .install(|| engine.run(items));
        let stats = outcome.alns_stats.expect("alns runs carry stats");
        assert!(stats.kernel_repairs.is_none());
        assert_eq!(
            stats.operators.len(),
            SearchEngine::DESTROY_OPERATORS.len() + SearchEngine::REPAIR_OPERATORS.len()
        );
        assert!(
            stats.iterations > 0 && stats.candidates_generated > 0,
            "the chain must run the search loop from the injected incumbent"
        );
        assert_eq!(
            stats.seeded_restarts, 1,
            "restart 0 must seed from the injected build"
        );
        assert!(
            stats.restarts >= 1,
            "the seeded restart must complete and report"
        );
        let (best_f, _, _) = outcome.builds.first().expect("the chain reports its best");
        assert!(
            (*best_f - optimum.score).abs() < 1e-3,
            "the chain must start from and hold the injected optimum: best {best_f:.2} vs \
             optimum {:.2}",
            optimum.score
        );
    }

    /// init budget cap: a cap that expires immediately still reaches the
    /// search loop — the partial init build (spent) becomes the starting
    /// incumbent (initializations started 1, completed 0) and the ALNS loop
    /// iterates over the remaining budget, with restart-final archive
    /// inserts from the search phase.
    #[test]
    fn init_budget_cap_still_reaches_the_search_loop() {
        let lib = library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .expect("r1 instance");
        let items = &r1.synthetic.as_ref().expect("synthetic instance").items;
        let mut cfg = r1.search_config(Duration::from_secs(4), 42, false);
        cfg.search_mode = crate::alns::SearchMode::Alns;
        cfg.init_budget_seconds = Some(0.0);
        let mut engine = SearchEngine::new(r1.evaluator(), cfg);
        let outcome = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("search pool")
            .install(|| engine.run(items));
        let stats = outcome.alns_stats.expect("alns runs carry stats");
        assert!(
            stats.iterations > 0,
            "the capped init must not abort the chain: {} iterations",
            stats.iterations
        );
        assert_eq!(stats.seeded_restarts, 0, "no injection configured");
        assert!(
            stats.initializations_started >= 1,
            "each restart still begins a (capped) warm-up"
        );
        assert_eq!(
            stats.initializations_completed, 0,
            "the cap expired before any warm-up completed"
        );
        assert!(
            !outcome.archive.is_empty(),
            "the search phase must insert restart-final builds into the archive"
        );
    }

    /// Detailed M24 telemetry must observe the search without changing its
    /// deterministic result.  An evaluation budget makes this comparison
    /// independent of wall-clock scheduling; both runs use one worker and
    /// the same ALNS seed.
    #[test]
    fn telemetry_preserves_alns_behavior_identity() {
        fn run(
            inst: &Instance,
            telemetry: bool,
        ) -> (
            crate::search::SearchOutcome,
            crate::search::RestartGateRejections,
            crate::search::SearchTelemetry,
            Vec<(u32, u64, String)>,
        ) {
            let items = &inst.synthetic.as_ref().expect("synthetic instance").items;
            let mut cfg = inst.search_config(Duration::from_secs(30), 37, false);
            cfg.search_mode = crate::alns::SearchMode::Alns;
            // The engine-wide budget counts full evaluator requests.  The
            // coordinate warm-up also performs many cheap fold/score probes,
            // so a large cap lets the wall deadline become the effective
            // stop condition and makes the identity check observer-sensitive.
            // Keep this deliberately small: it still exercises initialization,
            // ALNS dispatch, and telemetry, while making the trajectory
            // independent of timer overhead.
            cfg.budget_evals = Some(8);
            let mut engine = SearchEngine::new(inst.evaluator(), cfg);
            if telemetry {
                engine.enable_telemetry();
            }
            let outcome = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .expect("search pool")
                .install(|| engine.run(items));

            let builds = outcome
                .builds
                .iter()
                .map(|(rank, build, result)| {
                    (
                        rank.to_bits(),
                        engine.ev.build_hash(build),
                        format!("{result:?}"),
                    )
                })
                .collect();
            let gates = engine.restart_gate_rejections();
            let observed = engine.telemetry_snapshot();
            (outcome, gates, observed, builds)
        }

        fn alns_counters(
            stats: &crate::alns::AlnsStats,
        ) -> Vec<(u64, u64, u64, u64, u64, u64, u64)> {
            let mut counters = vec![
                stats.iterations,
                stats.accepted,
                stats.rejected,
                stats.restarts as u64,
                stats.initializations_started,
                stats.initializations_completed,
                stats.infeasible_initializations,
                stats.candidates_generated,
                stats.infeasible_candidates,
                stats.projection_skips,
                stats.seeded_restarts,
                stats.trap_iterations,
                stats.trap_closures,
                stats.bias_events,
                stats.reseeds,
            ]
            .into_iter()
            .map(|value| (value, 0, 0, 0, 0, 0, 0))
            .collect::<Vec<_>>();
            counters.extend(stats.operators.iter().map(|operator| {
                (
                    operator.uses,
                    operator.improved,
                    operator.new_best,
                    operator.accepted,
                    operator.evals,
                    operator.trap_uses,
                    operator.trap_closes,
                )
            }));
            counters
        }

        let inst = library()
            .into_iter()
            .find(|instance| instance.name == "restricted-r7-conversion")
            .expect("R7 conversion instance");
        let (off, off_gates, _off_telemetry, off_builds) = run(&inst, false);
        let (on, on_gates, on_telemetry, on_builds) = run(&inst, true);

        assert_eq!(off.evals, on.evals);
        assert_eq!(off.feasible_restarts, on.feasible_restarts);
        assert_eq!(off.cache_hits, on.cache_hits);
        assert_eq!(
            (
                off.cache_stats.fold_requests,
                off.cache_stats.fold_hits,
                off.cache_stats.score_requests,
                off.cache_stats.score_hits,
                off.cache_stats.ledger_requests,
                off.cache_stats.ledger_hits,
                off.cache_stats.evictions,
            ),
            (
                on.cache_stats.fold_requests,
                on.cache_stats.fold_hits,
                on.cache_stats.score_requests,
                on.cache_stats.score_hits,
                on.cache_stats.ledger_requests,
                on.cache_stats.ledger_hits,
                on.cache_stats.evictions,
            )
        );
        assert_eq!(off_gates, on_gates);
        assert_eq!(off_builds, on_builds);
        assert_eq!(
            off.archive
                .iter()
                .map(|entry| (entry.hash, format!("{:?}", entry.point)))
                .collect::<Vec<_>>(),
            on.archive
                .iter()
                .map(|entry| (entry.hash, format!("{:?}", entry.point)))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            alns_counters(off.alns_stats.as_ref().expect("ALNS stats")),
            alns_counters(on.alns_stats.as_ref().expect("ALNS stats"))
        );

        assert!(on_telemetry.unique_proposal_hashes > 0);
        assert!(!on_telemetry.initializer_phases.is_empty());
        assert!(on_telemetry.hashing_wall_time > Duration::ZERO);
        assert!(on_telemetry.evaluator_timing.fast_score_calls > 0);
        assert!(on_telemetry.evaluator_timing.fast_score_ns > 0);
        assert!(on_telemetry.front_improvements.windows(2).all(|events| {
            events[0].evaluation <= events[1].evaluation && events[0].elapsed <= events[1].elapsed
        }));
        assert!(
            on_telemetry
                .front_improvements
                .iter()
                .any(|event| event.evaluation > 0)
                || on_telemetry.initializer_first_feasible.is_some(),
            "telemetry must record an improvement or initializer feasibility"
        );
    }
}
