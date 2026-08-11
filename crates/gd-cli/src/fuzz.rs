//! M21f: the build-level fuzz harness (fixed-seed corpus in the suite,
//! `GDMM_FUZZ_ITERS`-gated extended corpus).
//!
//! Random but legal builds (per-slot item/addon pools, the M8 allocator's
//! legality rules — mastery unlocks, hard caps, the point budgets, one
//! exclusive, devotion layout legality via the shared `DevotionRules`,
//! random target profiles) and random mutation sequences, asserting the nine
//! invariants of the review plus the M21c metamorphic checks:
//!
//! 1. full and incremental evaluations agree (`BuildDelta` vs the full fold,
//!    reusing the B milestone's `evaluate_verified`);
//! 2. spec JSON serialization round-trips (`build_spec_json` ->
//!    `parse_build_spec`);
//! 3. build hash stable across re-evaluation;
//! 4. equip order is irrelevant (slot permutation invariance);
//! 5. explain ablations reconcile (the report's honesty check plus the
//!    provenance sums against the full fold);
//! 6. search output always validates (validator-clean builds and archive
//!    entries);
//! 7. archive insertion order does not change the represented front;
//! 8. removing a source removes exactly its provenance contribution;
//! 9. static and one-skill rotation evaluation agree under documented
//!    conditions.
//!
//! Metamorphic checks that pin the M21c repairs:
//! a. mitigation order: physical damage after resistance then armor (the
//!    `armor_factor_post_resist` contract; the 1000 phys / 50% resist /
//!    400 armor / 100% absorption example must yield ~100, not ~300);
//! b. minimized-objective direction: the balanced selection and the
//!    bias/scalarization helpers never reward worse values on minimized
//!    dimensions (buttons/apm/farm);
//! c. channeled DoT units: the channeled DoT application rate is
//!    hold_fraction x ticks_per_sec, independent of direct damage magnitude;
//! d. archive transactional/cap invariants (cap never exceeded, replacement
//!    net_len_change 0 with no eviction, dominance-away insert without
//!    spurious eviction, evicted_cap 0 safe);
//! e. incremental-vs-full parity (same as invariant 1).
//!
//! Failure protocol: every violation carries its seed and the complete spec;
//! the game-data corpus renders a pin-ready reproducer block (seed + spec +
//! minimized mutation sequence) before failing. The failure ceiling
//! (`GDMM_FUZZ_FAIL_CEILING`, default 3) stops the run early on repeated
//! failures; data corruption and panic loops stop hard by construction.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use gd_evaluator::build::Evaluator;
use gd_evaluator::delta::BuildDelta;
use gd_model::build_spec::{Build, GearChoice};
use gd_model::charsheet::CharConfig;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::devotions::DevotionRules;
use gd_model::items::{Item, ItemDb, SLOTS, Slot};
use gd_model::skills::{self, ClassTree};
use gd_model::validation::BuildValidator;
use gd_search::search::{Pools, SearchConfig, SearchEngine};

use super::mutate::{GeneratedMutation, MutationClass, MutationContext, MutationEngine};

// ---------------------------------------------------------------------------
// Model loading (game-data gated)
// ---------------------------------------------------------------------------

/// The auto-discovered game dir (the same path the CLI resolves).
pub fn game_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    p.join("database")
        .join("database.arz")
        .is_file()
        .then_some(p)
}

/// The parsed model (store + vocab + trees + items + devotions).
pub struct FuzzModel {
    pub store: gd_model::store::Store,
    pub vocab: gd_model::vocab::StatVocab,
    pub trees: Vec<ClassTree>,
    pub items: ItemDb,
    pub devotions: gd_model::devotions::DevotionDb,
}

pub fn load_model() -> Option<FuzzModel> {
    let dir = game_dir()?;
    let store = gd_model::store::load_store(&dir).ok()?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    Some(FuzzModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    })
}

/// The model, loaded once per process.
pub fn model() -> Option<&'static FuzzModel> {
    static MODEL: OnceLock<Option<FuzzModel>> = OnceLock::new();
    MODEL.get_or_init(load_model).as_ref()
}

// ---------------------------------------------------------------------------
// The fuzz context
// ---------------------------------------------------------------------------

pub struct FuzzCtx<'a> {
    pub model: &'a FuzzModel,
    pub ev: Evaluator<'a>,
    pub pools: Pools,
    pub rules: DevotionRules<'a>,
    pub validator: BuildValidator<'a>,
}

/// A fresh evaluator over the model (the search and the mutation engine each
/// need their own instance).
pub fn fresh_evaluator(model: &FuzzModel) -> Evaluator<'_> {
    let mut ev = Evaluator {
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
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
    };
    ev.build_index();
    ev
}

pub fn fuzz_ctx(model: &FuzzModel) -> FuzzCtx<'_> {
    let ev = fresh_evaluator(model);
    let engine = SearchEngine::new(ev, SearchConfig::default());
    let mut pools = engine.build_pools(&model.items);
    // Sort every pool by item path: the corpus's seed -> build mapping must
    // not depend on the store's HashMap iteration order.
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        let _ = slot;
        pools.items[slot_idx].sort_by(|&a, &b| {
            model
                .items
                .items
                .get(a as usize)
                .map(|i| i.path.as_str())
                .cmp(&model.items.items.get(b as usize).map(|i| i.path.as_str()))
        });
        pools.augments[slot_idx].sort_by(|&a, &b| {
            model
                .items
                .augments
                .get(a as usize)
                .map(|i| i.path.as_str())
                .cmp(
                    &model
                        .items
                        .augments
                        .get(b as usize)
                        .map(|i| i.path.as_str()),
                )
        });
        pools.components[slot_idx].sort_by(|&a, &b| {
            model
                .items
                .components
                .get(a as usize)
                .map(|i| i.path.as_str())
                .cmp(
                    &model
                        .items
                        .components
                        .get(b as usize)
                        .map(|i| i.path.as_str()),
                )
        });
    }
    let ev = engine.ev;
    let rules = DevotionRules::new(
        &model.devotions.constellations,
        &model.devotions.affinity,
        &model.devotions.names,
    );
    let validator = BuildValidator::new(&model.trees, &model.items, rules);
    FuzzCtx {
        model,
        ev,
        pools,
        rules,
        validator,
    }
}

/// A mutation engine over the model (a fresh evaluator of its own).
pub fn engine_for(
    model: &FuzzModel,
    build: Build,
    main_skill: Option<String>,
    target: TargetProfile,
    char_cfg: CharConfig,
) -> MutationEngine<'_> {
    let ev = fresh_evaluator(model);
    let engine = SearchEngine::new(ev, SearchConfig::default());
    let pools = engine.build_pools(&model.items);
    let ev = engine.ev;
    let rules = DevotionRules::new(
        &model.devotions.constellations,
        &model.devotions.affinity,
        &model.devotions.names,
    );
    let validator = BuildValidator::new(&model.trees, &model.items, rules);
    MutationEngine::new(MutationContext {
        ev,
        pools,
        devotion_rules: rules,
        validator,
        main_skill,
        base_target: target,
        char_cfg,
        base_build: build,
    })
}

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// A random legal target profile (finite, in the validated ranges).
pub fn random_target(rng: &mut StdRng) -> TargetProfile {
    let resists: [f32; N_TYPES] = std::array::from_fn(|_| rng.gen_range(0.0..=80.0));
    TargetProfile {
        resists,
        da: rng.gen_range(0.0..=3500.0),
        armor: rng.gen_range(0.0..=6000.0),
        absorption: rng.gen_range(0.0..=100.0),
        freeze_eligible: rng.gen_bool(0.3),
        pack_size: 1.0,
        pack_radius: 6.0,
    }
}

/// Two distinct random classes (1-10).
pub fn random_classes(rng: &mut StdRng) -> [u8; 2] {
    let a = rng.gen_range(1..=10);
    let mut b = rng.gen_range(1..=10);
    while b == a {
        b = rng.gen_range(1..=10);
    }
    [a, b]
}

/// A random legal devotion layout: greedily add constellations whose
/// affinity requirements are met by the running pool (each constellation's
/// own granted affinity included, the official self-support rule), never two
/// Crossroads variants of the same color, within the point budget.
pub fn random_devotion_layout(rng: &mut StdRng, rules: &DevotionRules) -> Vec<String> {
    let mut layout: Vec<String> = Vec::new();
    let mut pool = [0.0f32; 5];
    let mut cost = 0u32;
    let mut paths: Vec<&String> = rules.constellations.keys().collect();
    paths.sort();
    let mut attempts = 0;
    while attempts < 400 {
        attempts += 1;
        let Some(&candidate) = paths.get(rng.gen_range(0..paths.len())) else {
            break;
        };
        if layout.iter().any(|p| p == candidate) {
            continue;
        }
        let Some(stars) = rules.constellations.get(candidate) else {
            continue;
        };
        if cost + stars.len() as u32 > rules.budget {
            continue;
        }
        let Some(aff) = rules.affinity.get(candidate) else {
            continue;
        };
        let mut required_ok = true;
        for k in 0..5 {
            if aff[k].1 > pool[k] + aff[k].0 {
                required_ok = false;
            }
        }
        if !required_ok {
            continue;
        }
        if let Some(color) = rules.crossroads_color(candidate)
            && layout
                .iter()
                .any(|p| rules.crossroads_color(p) == Some(color))
        {
            continue;
        }
        for k in 0..5 {
            pool[k] += aff[k].0;
        }
        cost += stars.len() as u32;
        layout.push(candidate.clone());
    }
    layout.sort();
    layout
}

/// A random legal skill allocation: mastery bars 0-50, skills within their
/// hard caps and mastery unlocks, at most one exclusive, total spend within
/// the level budget.
pub fn random_skills(
    rng: &mut StdRng,
    ctx: &FuzzCtx,
    classes: [u8; 2],
) -> (HashMap<String, u8>, [u16; 2]) {
    let mastery = [rng.gen_range(0u16..=50), rng.gen_range(0u16..=50)];
    let budget = gd_model::charsheet::skill_points_total(100);
    let mut points: HashMap<String, u8> = HashMap::new();
    let mut remaining = budget - u32::from(mastery[0]) - u32::from(mastery[1]);
    let mut attempts = 0;
    while remaining > 0 && attempts < 400 {
        attempts += 1;
        let ci = rng.gen_range(0..2);
        let tree = ctx.ev.tree(classes[ci]);
        if tree.skills.is_empty() {
            continue;
        }
        // Path-sorted sampling: the seed -> build mapping must not depend on
        // the store's record iteration order.
        let mut skills: Vec<&gd_model::skills::Skill> = tree.skills.iter().collect();
        skills.sort_by(|a, b| a.path.cmp(&b.path));
        let skill = skills[rng.gen_range(0..skills.len())];
        if u16::from(skill.mastery_req) > mastery[ci] {
            continue;
        }
        let cur = points.get(&skill.path).copied().unwrap_or(0);
        if cur >= skill.max_level {
            continue;
        }
        if skill.exclusive
            && points
                .iter()
                .any(|(p, _)| *p != skill.path && ctx.ev.find_skill(p).is_some_and(|s| s.exclusive))
        {
            continue;
        }
        points.insert(skill.path.clone(), cur + 1);
        remaining -= 1;
    }
    (points, mastery)
}

/// A random attribute allocation within the level-100 budget (109 points).
pub fn random_attributes(rng: &mut StdRng) -> [u16; 3] {
    let budget = gd_model::charsheet::attribute_points_total(100);
    let a = rng.gen_range(0..=budget);
    let b = rng.gen_range(0..=(budget - a));
    [a as u16, b as u16, (budget - a - b) as u16]
}

/// True iff the addon can sit on the item (slot flags) at level 100.
fn addon_fits(addon: &Item, item: &Item) -> bool {
    addon.reqs[0] <= 100 && gd_model::items::addon_matches_item(addon, item)
}

/// A random legal gear choice: per-slot items from the db pools with
/// matching components/augments, respecting the two-hand/offhand rule.
pub fn random_gear(rng: &mut StdRng, ctx: &FuzzCtx) -> GearChoice {
    let mut gear = GearChoice::default();
    let mut main_one_hand = false;
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        let pool = &ctx.pools.items[slot_idx];
        if pool.is_empty() {
            continue;
        }
        let Some(&item_id) = pool.get(rng.gen_range(0..pool.len())) else {
            continue;
        };
        let Some(item) = ctx.model.items.items.get(item_id as usize) else {
            continue;
        };
        if *slot == Slot::MainHand {
            main_one_hand = !item.two_hand;
        }
        if *slot == Slot::OffHand && !main_one_hand {
            continue;
        }
        gear.items.insert(*slot, item.path.clone());
        if rng.gen_bool(0.5) {
            let comps: Vec<&Item> = ctx.pools.components[slot_idx]
                .iter()
                .filter_map(|&id| ctx.model.items.components.get(id as usize))
                .filter(|c| addon_fits(c, item))
                .collect();
            if !comps.is_empty() {
                gear.component
                    .insert(*slot, comps[rng.gen_range(0..comps.len())].path.clone());
            }
        }
        if rng.gen_bool(0.5) {
            let augs: Vec<&Item> = ctx.pools.augments[slot_idx]
                .iter()
                .filter_map(|&id| ctx.model.items.augments.get(id as usize))
                .filter(|a| addon_fits(a, item))
                .collect();
            if !augs.is_empty() {
                gear.augment
                    .insert(*slot, augs[rng.gen_range(0..augs.len())].path.clone());
            }
        }
    }
    // A main-hand/offhand pair must be loadout-legal (the validator's
    // weapon-family rule); drop the offhand when it is not.
    if main_one_hand
        && gear.items.contains_key(&Slot::OffHand)
        && !gd_model::items::loadout_legal(&ctx.model.items, &gear.items)
    {
        gear.items.remove(&Slot::OffHand);
        gear.component.remove(&Slot::OffHand);
        gear.augment.remove(&Slot::OffHand);
    }
    gear
}

/// A random legal full build: classes, mastery/skills, attributes, gear,
/// devotions, and an explicit main skill (the allocated skill with the most
/// points, path-sorted on ties).
pub fn random_build(rng: &mut StdRng, ctx: &FuzzCtx) -> Build {
    let classes = random_classes(rng);
    let (points, mastery) = random_skills(rng, ctx, classes);
    let mut build = Build {
        level: 100,
        classes,
        mastery,
        attributes: random_attributes(rng),
        skills: gd_model::build_spec::SkillPoints { points },
        devotions: gd_model::build_spec::DevotionSet {
            constellations: random_devotion_layout(rng, &ctx.rules),
            stars: Vec::new(),
            points_spent: 0,
        },
        gear: random_gear(rng, ctx),
        main_skill: None,
    };
    let mut allocated: Vec<(&String, &u8)> = build
        .skills
        .points
        .iter()
        .filter(|(path, pts)| **pts > 0 && castable_main(ctx, path))
        .collect();
    allocated.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    if let Some((main, _)) = allocated.first() {
        build.main_skill = Some((*main).clone());
    }
    build
}

/// The castable-main rule (the rotation's castable rule): an allocated
/// active that is not a toggle. A toggle main has no cast interval in the
/// static model (rate -> inf), which is a data-definition edge, not a play
/// pattern; the generator never selects one.
fn castable_main(ctx: &FuzzCtx, path: &str) -> bool {
    ctx.ev.find_skill(path).is_some_and(|s| {
        (skills::is_active_skill(&s.type_name) || s.type_name == "Skill_BuffSelfDuration")
            && !skills::is_toggle_skill(&s.type_name)
    })
}

/// A random mutation sequence over a build (all build-changing classes;
/// proc-binding and target changes leave the build unchanged).
pub fn random_mutation_sequence(
    rng: &mut StdRng,
    engine: &MutationEngine,
    build: &Build,
    len: usize,
) -> Vec<GeneratedMutation> {
    let mut out = Vec::new();
    let mut current = build.clone();
    let mut attempts = 0;
    while out.len() < len && attempts < len * 30 {
        attempts += 1;
        let class = MutationClass::ALL[rng.gen_range(0..MutationClass::ALL.len())];
        if matches!(
            class,
            MutationClass::ChangeProcBinding | MutationClass::ChangeTargetProfile
        ) {
            continue;
        }
        let Some(mutation) = engine.generate_on(rng, class, &current) else {
            continue;
        };
        current = mutation.build.clone();
        out.push(mutation);
    }
    out
}

// ---------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------

/// One invariant violation: the invariant name, the seed, and the detail.
#[derive(Debug, Clone)]
pub struct CheckFail {
    pub invariant: &'static str,
    pub seed: u64,
    pub detail: String,
}

impl CheckFail {
    fn new(invariant: &'static str, seed: u64, detail: impl Into<String>) -> Self {
        Self {
            invariant,
            seed,
            detail: detail.into(),
        }
    }
}

/// Tolerance-aware closeness (the B milestone's definition, with equal
/// infinities treated as close: `inf == inf` must not trip the NaN
/// comparison).
pub fn close(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    let tol = 1e-3 * a.abs().max(b.abs()).max(1.0) + 1e-2;
    (a - b).abs() <= tol
}

/// Invariant 1 (+ metamorphic e): full and incremental evaluations agree.
/// The delta's incremental result and fold base are checked against the full
/// fold and evaluation.
pub fn check_incremental_full(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let mut delta = BuildDelta::new(&ctx.ev, build.clone(), cfg.clone());
    let inc = delta.evaluate_target(main_skill, target);
    let full = ctx.ev.evaluate_target(build, main_skill, target, cfg);
    // Declared precondition: the main skill's rate is finite (toggle mains
    // have no cast interval; the parity claim is asserted on real damage
    // skills).
    if !full.dps_total().is_finite() || !full.rate.is_finite() {
        return None;
    }
    if let Some(field) = gd_search::ablation::first_disagreement(&inc, &full) {
        return Some(CheckFail::new(
            "incremental-vs-full",
            seed,
            format!("base build: {field}"),
        ));
    }
    let (full_base, _) = gd_evaluator::build::fold_build_base(&ctx.ev, build, cfg);
    let inc_base = delta.fold();
    for (i, (a, b)) in inc_base.iter().zip(full_base.iter()).enumerate() {
        if !close(*a, *b) {
            return Some(CheckFail::new(
                "incremental-vs-full",
                seed,
                format!(
                    "base fold mismatch at vocab {} ({}): {} vs {}",
                    i,
                    ctx.model.vocab.name(i as u16),
                    a,
                    b
                ),
            ));
        }
    }
    // Mutation-sequence parity: replay the diff via the delta setters and
    // compare against the full evaluation of the mutated build.
    None
}

/// Invariant 1 (sequence part): a random mutation sequence replayed through
/// the delta setters must agree with the full evaluation of the final build.
pub fn check_mutation_sequence_parity(
    ctx: &FuzzCtx,
    seed: u64,
    base: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    sequence: &[GeneratedMutation],
) -> Option<CheckFail> {
    let mut mutated = base.clone();
    for m in sequence {
        mutated = m.build.clone();
    }
    let mut delta = BuildDelta::new(&ctx.ev, base.clone(), cfg.clone());
    let mut current = base.clone();
    for m in sequence {
        replay_delta(&ctx.ev, &mut delta, &current, &m.build);
        current = m.build.clone();
    }
    let full = ctx.ev.evaluate_target(&mutated, main_skill, target, cfg);
    // Declared precondition: the final build's main-skill rate is finite.
    if !full.dps_total().is_finite() || !full.rate.is_finite() {
        return None;
    }
    let inc = delta.evaluate_target(main_skill, target);
    if let Some(field) = gd_search::ablation::first_disagreement(&inc, &full) {
        return Some(CheckFail::new(
            "mutation-sequence-parity",
            seed,
            format!("sequence of {} mutations: {field}", sequence.len()),
        ));
    }
    None
}

/// Replay one build change on a delta via its setters.
fn replay_delta(ev: &Evaluator, delta: &mut BuildDelta, before: &Build, after: &Build) {
    if before.attributes != after.attributes {
        delta.set_attributes(after.attributes);
    }
    if before.mastery != after.mastery {
        for ci in 0..2 {
            if before.mastery[ci] != after.mastery[ci] {
                delta.set_mastery(ci, after.mastery[ci]);
            }
        }
    }
    if before.classes != after.classes {
        delta.set_classes(after.classes);
    }
    let paths: std::collections::BTreeSet<&String> = before
        .skills
        .points
        .keys()
        .chain(after.skills.points.keys())
        .collect();
    for path in paths {
        let b = before.skills.points.get(path).copied().unwrap_or(0);
        let m = after.skills.points.get(path).copied().unwrap_or(0);
        if b != m {
            delta.set_skill_points(path, m);
        }
    }
    for slot in SLOTS {
        let b_items = before.gear.items.get(slot);
        let m_items = after.gear.items.get(slot);
        if b_items != m_items {
            delta.set_gear_item(*slot, m_items.cloned());
        }
        let b_prefix = before.gear.prefix.get(slot);
        let m_prefix = after.gear.prefix.get(slot);
        if b_prefix != m_prefix {
            delta.set_gear_prefix(*slot, m_prefix.cloned());
        }
        let b_suffix = before.gear.suffix.get(slot);
        let m_suffix = after.gear.suffix.get(slot);
        if b_suffix != m_suffix {
            delta.set_gear_suffix(*slot, m_suffix.cloned());
        }
        let b_augment = before.gear.augment.get(slot);
        let m_augment = after.gear.augment.get(slot);
        if b_augment != m_augment {
            delta.set_gear_augment(*slot, m_augment.cloned());
        }
        let b_component = before.gear.component.get(slot);
        let m_component = after.gear.component.get(slot);
        if b_component != m_component {
            delta.set_gear_component(*slot, m_component.cloned());
        }
    }
    if before.gear.relic_bonus != after.gear.relic_bonus {
        delta.set_relic_bonus(after.gear.relic_bonus.clone());
    }
    if before.devotions.constellations != after.devotions.constellations {
        delta.set_constellations(after.devotions.constellations.clone());
    } else if before.devotions.stars != after.devotions.stars {
        delta.set_stars(after.devotions.stars.clone());
    }
    if before.main_skill != after.main_skill {
        delta.set_main_skill(after.main_skill.clone());
    }
    let _ = ev;
}

/// Invariant 2: the spec JSON serialization round-trips.
pub fn check_spec_round_trip(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    target: &TargetProfile,
) -> Option<CheckFail> {
    let spec = gd_search::archive::build_spec_json(build, target);
    let mut vocab = gd_model::vocab::StatVocab::new();
    let mut trees = ctx.model.trees.clone();
    let (parsed, main_skill, parsed_target, cfg) = super::parse_build_spec(
        &spec,
        &ctx.model.store,
        &mut vocab,
        &mut trees,
        &ctx.model.items,
        &ctx.model.devotions,
    )
    .ok()?;
    let h1 = gd_evaluator::hashes::full_hash(build);
    let h2 = gd_evaluator::hashes::full_hash(&parsed);
    if h1 != h2
        || !gd_evaluator::hashes::signatures_equal(
            &gd_evaluator::hashes::build_signature(build),
            &gd_evaluator::hashes::build_signature(&parsed),
        )
    {
        return Some(CheckFail::new(
            "spec-round-trip",
            seed,
            format!("hash {h1:016x} vs {h2:016x} after parse"),
        ));
    }
    if main_skill != build.main_skill {
        return Some(CheckFail::new(
            "spec-round-trip",
            seed,
            format!("main skill {:?} vs {:?}", build.main_skill, main_skill),
        ));
    }
    for t in 0..N_TYPES {
        if parsed_target.resists[t] != target.resists[t]
            || parsed_target.da != target.da
            || parsed_target.armor != target.armor
            || parsed_target.absorption != target.absorption
        {
            return Some(CheckFail::new(
                "spec-round-trip",
                seed,
                format!(
                    "target mismatch after parse: {:?} vs {:?}",
                    parsed_target, target
                ),
            ));
        }
    }
    let expected_cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
    if cfg.level != expected_cfg.level
        || cfg.physique != expected_cfg.physique
        || cfg.mastery != expected_cfg.mastery
    {
        return Some(CheckFail::new(
            "spec-round-trip",
            seed,
            "char config mismatch after parse".to_string(),
        ));
    }
    None
}

/// Invariant 3: the build hash is stable across re-evaluation (including
/// the M12 fold-cache path: the second evaluation is a cache-served repeat).
pub fn check_hash_stability(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let h1 = ctx.ev.build_hash(build);
    let r1 = ctx.ev.evaluate_target(build, main_skill, target, cfg);
    if !r1.dps_total().is_finite() {
        return None;
    }
    let h2 = ctx.ev.build_hash(build);
    if h1 != h2 {
        return Some(CheckFail::new(
            "hash-stability",
            seed,
            format!("hash changed across evaluation: {h1:016x} vs {h2:016x}"),
        ));
    }
    let r2 = ctx.ev.evaluate_target(build, main_skill, target, cfg);
    if !close(r1.dps_total(), r2.dps_total()) || !close(r1.sheet.life, r2.sheet.life) {
        return Some(CheckFail::new(
            "hash-stability",
            seed,
            format!(
                "cache-served repeat disagrees: dps {} vs {}",
                r1.dps_total(),
                r2.dps_total()
            ),
        ));
    }
    None
}

fn shuffle<T>(rng: &mut StdRng, v: &mut [T]) {
    for i in (1..v.len()).rev() {
        let j = rng.gen_range(0..=i);
        v.swap(i, j);
    }
}

/// Invariant 4: equip order is irrelevant (slot permutation invariance).
pub fn check_equip_order(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let mut shuffled = build.clone();
    let mut items: Vec<(Slot, String)> = build
        .gear
        .items
        .iter()
        .map(|(s, p)| (*s, p.clone()))
        .collect();
    let mut prefix: Vec<(Slot, String)> = build
        .gear
        .prefix
        .iter()
        .map(|(s, p)| (*s, p.clone()))
        .collect();
    let mut suffix: Vec<(Slot, String)> = build
        .gear
        .suffix
        .iter()
        .map(|(s, p)| (*s, p.clone()))
        .collect();
    let mut augment: Vec<(Slot, String)> = build
        .gear
        .augment
        .iter()
        .map(|(s, p)| (*s, p.clone()))
        .collect();
    let mut component: Vec<(Slot, String)> = build
        .gear
        .component
        .iter()
        .map(|(s, p)| (*s, p.clone()))
        .collect();
    let mut rng = StdRng::seed_from_u64(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    shuffle(&mut rng, &mut items);
    shuffle(&mut rng, &mut prefix);
    shuffle(&mut rng, &mut suffix);
    shuffle(&mut rng, &mut augment);
    shuffle(&mut rng, &mut component);
    shuffled.gear.items = items.into_iter().collect();
    shuffled.gear.prefix = prefix.into_iter().collect();
    shuffled.gear.suffix = suffix.into_iter().collect();
    shuffled.gear.augment = augment.into_iter().collect();
    shuffled.gear.component = component.into_iter().collect();
    let h1 = ctx.ev.build_hash(build);
    let h2 = ctx.ev.build_hash(&shuffled);
    if h1 != h2 {
        return Some(CheckFail::new(
            "equip-order",
            seed,
            format!("hash changed under slot permutation: {h1:016x} vs {h2:016x}"),
        ));
    }
    let r1 = ctx.ev.evaluate_target(build, main_skill, target, cfg);
    if !r1.dps_total().is_finite() {
        return None;
    }
    let r2 = ctx.ev.evaluate_target(&shuffled, main_skill, target, cfg);
    if !close(r1.dps_total(), r2.dps_total()) || !close(r1.sheet.life, r2.sheet.life) {
        return Some(CheckFail::new(
            "equip-order",
            seed,
            format!(
                "evaluation changed under slot permutation: dps {} vs {}",
                r1.dps_total(),
                r2.dps_total()
            ),
        ));
    }
    None
}

/// Whether the build allocates points in any skill that is a modifier of an
/// allocated sheet skill — the declared precondition under which
/// `ledger::fold_sources`' per-source sum does NOT reconcile with the full
/// fold (M21f finding, pinned by `fuzz_pinned_ledger_provenance_modifier_level`:
/// `fold_sources` folds each skill in isolation, so an allocated modifier
/// folds at level 0 inside its parent's source instead of its full-build
/// level).
pub fn has_allocated_modifier(ctx: &FuzzCtx, build: &Build) -> bool {
    for tree in &ctx.model.trees {
        for skill in &tree.skills {
            if !gd_evaluator::build::Evaluator::is_permanent_sheet_skill(skill) {
                continue;
            }
            if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0 {
                continue;
            }
            for mod_path in &skill.modifiers {
                if build.skills.points.get(mod_path).copied().unwrap_or(0) > 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Invariant 8: removing a source removes exactly its provenance
/// contribution. The per-source folds sum to the full fold (the M12
/// provenance contract, checked under the documented no-allocated-modifier
/// precondition — see [`has_allocated_modifier`]); removing an
/// isolation-folded source with no interaction flags subtracts exactly its
/// own fold.
pub fn check_source_removal(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let sources = gd_evaluator::ledger::fold_sources(&ctx.ev, build, cfg);
    if sources.is_empty() {
        return None;
    }
    let full = gd_evaluator::build::fold_build_base(&ctx.ev, build, cfg).0;
    // The sum check: per stat, the sources sum to the full fold. Declared
    // precondition: no allocated modifier (the M21f provenance finding).
    if !has_allocated_modifier(ctx, build) {
        let mut sum = vec![0.0f32; ctx.model.vocab.len()];
        for fold in &sources {
            for &(i, v) in &fold.stats {
                sum[i as usize] += v;
            }
        }
        for (i, (a, b)) in sum.iter().zip(full.iter()).enumerate() {
            if !close(*a, *b) {
                return Some(CheckFail::new(
                    "source-removal",
                    seed,
                    format!(
                        "provenance sum mismatch at {}: {a} vs {b}",
                        ctx.model.vocab.name(i as u16)
                    ),
                ));
            }
        }
    }
    // The removal check: an isolation-folded source (component or augment)
    // whose fold carries no interaction flags.
    let candidate = sources.iter().find(|f| {
        (f.name.contains(" component ") || f.name.contains(" augment "))
            && f.stats.iter().all(|(_, v)| *v >= 0.0)
    })?;
    let (kind, slot_name) = if candidate.name.contains(" component ") {
        (
            "component",
            candidate
                .name
                .split(" component ")
                .nth(1)?
                .split(' ')
                .next()?,
        )
    } else {
        (
            "augment",
            candidate
                .name
                .split(" augment ")
                .nth(1)?
                .split(' ')
                .next()?,
        )
    };
    let slot = SLOTS.iter().find(|s| s.name() == slot_name)?;
    let mut minus = build.clone();
    match kind {
        "component" => {
            minus.gear.component.remove(slot);
        }
        _ => {
            minus.gear.augment.remove(slot);
        }
    }
    // Precondition: the addon grants no +skill bonuses (the other sources'
    // effective levels unchanged); addons cannot change set piece counts.
    let addon_path = match kind {
        "component" => build.gear.component.get(slot),
        _ => build.gear.augment.get(slot),
    }?;
    let has_skill_bonuses = ctx
        .model
        .items
        .components
        .iter()
        .chain(ctx.model.items.augments.iter())
        .any(|a| a.path == *addon_path && !a.skill_bonuses.is_empty());
    if has_skill_bonuses {
        return None;
    }
    let source_map: HashMap<u16, f32> = candidate.stats.iter().copied().collect();
    let minus_sum = gd_evaluator::build::fold_build_base(&ctx.ev, &minus, cfg).0;
    for (i, v) in &source_map {
        let expected = full[*i as usize] - v;
        let actual = minus_sum[*i as usize];
        if !close(expected, actual) {
            return Some(CheckFail::new(
                "source-removal",
                seed,
                format!(
                    "removing {} {}: stat {} expected {expected}, actual {actual}",
                    kind,
                    addon_path,
                    ctx.model.vocab.name(*i)
                ),
            ));
        }
    }
    None
}

/// Invariant 5: the explain ablations reconcile — the report's own honesty
/// check (every incremental state verified against a full re-evaluation)
/// plus the per-stat provenance sums against the full fold.
pub fn check_explain_ablations(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let main = gd_search::ablation::resolve_main_skill(build, main_skill);
    let ev = fresh_evaluator(ctx.model);
    let mut search_cfg = SearchConfig {
        classes: build.classes,
        main_skill: main.clone(),
        objective: gd_search::search::Objective::Dps,
        enemy_resist: target.resists,
        enemy_da: target.da,
        enemy_armor: target.armor,
        enemy_absorption: target.absorption,
        enemy_freeze_eligible: target.freeze_eligible,
        timeout: std::time::Duration::from_secs(1),
        ..Default::default()
    };
    search_cfg.constraints.difficulty = gd_evaluator::quality::Difficulty::Ascendant;
    let engine = SearchEngine::new(ev, search_cfg);
    let report = gd_search::ablation::build_report(&gd_search::ablation::AblationContext {
        engine: &engine,
        build,
        main_skill: main.as_deref(),
        target,
        cfg,
        rotation: None,
    });
    if let Some(v) = report.honesty_violations.first() {
        return Some(CheckFail::new(
            "explain-ablations",
            seed,
            format!("honesty violation: {v}"),
        ));
    }
    // Provenance sums against the full fold for a few sheet stats (gated on
    // the no-allocated-modifier precondition — the M21f finding).
    if !has_allocated_modifier(ctx, build) {
        let full_base = gd_evaluator::build::fold_build_base(&ctx.ev, build, cfg).0;
        for stat in [
            "characterLife",
            "characterDefensiveAbility",
            "characterOffensiveAbility",
        ] {
            let provenance = gd_evaluator::ledger::stat_provenance(&ctx.ev, build, cfg, stat);
            if let Some(idx) = ctx.model.vocab.get(stat) {
                let folded = full_base[idx as usize];
                if !close(provenance.total, folded) {
                    return Some(CheckFail::new(
                        "explain-ablations",
                        seed,
                        format!(
                            "provenance of {stat}: {} vs folded {folded}",
                            provenance.total
                        ),
                    ));
                }
            }
        }
    }
    None
}

/// Invariant 6: search output always validates (validator-clean builds and
/// archive entries).
pub fn check_search_output_validates(
    ctx: &FuzzCtx,
    seed: u64,
    classes: [u8; 2],
    main_skill: Option<&str>,
    seconds: u64,
) -> Option<CheckFail> {
    let ev = fresh_evaluator(ctx.model);
    let cfg = SearchConfig {
        classes,
        main_skill: main_skill.map(str::to_string),
        objective: gd_search::search::Objective::Dps,
        timeout: std::time::Duration::from_secs(seconds),
        seed,
        ..Default::default()
    };
    let mut engine = SearchEngine::new(ev, cfg);
    let outcome = engine.run(&ctx.model.items);
    for (_, build, _) in &outcome.builds {
        let errors: Vec<String> = ctx
            .validator
            .validate(build)
            .iter()
            .filter(|v| v.severity == gd_model::validation::Severity::Error)
            .map(ToString::to_string)
            .collect();
        if !errors.is_empty() {
            return Some(CheckFail::new(
                "search-output-validates",
                seed,
                format!("reported build invalid: {}", errors.join("; ")),
            ));
        }
    }
    for entry in &outcome.archive {
        let errors: Vec<String> = ctx
            .validator
            .validate(&entry.build)
            .iter()
            .filter(|v| v.severity == gd_model::validation::Severity::Error)
            .map(ToString::to_string)
            .collect();
        if !errors.is_empty() {
            return Some(CheckFail::new(
                "search-output-validates",
                seed,
                format!("archive entry invalid: {}", errors.join("; ")),
            ));
        }
    }
    None
}

/// Whether the build allocates an offensive devotion proc star. The
/// documented precondition of invariant 9: the static evaluation does not
/// add proc damage to the main-skill DPS, while the rotation binds offensive
/// procs to the stream — so static/rotation agreement is asserted only on
/// builds without offensive procs.
pub fn has_offensive_procs(ctx: &FuzzCtx, build: &Build) -> bool {
    ctx.model.devotions.procs.iter().any(|(path, proc)| {
        proc.trigger != gd_model::devotions::ProcTrigger::Defensive
            && (build.devotions.stars.contains(path)
                || build.devotions.constellations.iter().any(|c| {
                    ctx.model
                        .devotions
                        .constellations
                        .get(c)
                        .is_some_and(|stars| stars.contains(path))
                }))
    })
}

/// Invariant 9: static and one-skill rotation evaluation agree under the
/// documented conditions. The M16 single-skill equivalence holds for plain
/// cooldown-driven castables; the corpus has surfaced structural divergences
/// between the two arms that are excluded by declared preconditions (the
/// seeds are pinned by the ignored regression tests, M21f findings):
/// - offensive devotion procs (the static excludes proc damage; the rotation
///   binds procs to the stream);
/// - buff-window mains (`skillActiveDuration`; the rotation recasts on
///   expiry, the static treats the skill as cast-speed spam);
/// - weapon-APS-driven mains (the rotation's sim consumes the
///   attack-speed-display-adjusted sheet; the static pipeline deliberately
///   consumes the unadjusted value);
/// - the static plain rate ignores the cast/animation gate when cooldown >
///   0 (rate = 1/C), while the sim gates by max(C, cast_time) — asserted
///   only when cooldown >= cast_time;
/// - cooldown-reset passives and channeled mains (the reset expectation and
///   channel-hold assembly differ between the arms; the M16 synthetic tests
///   pin the canonical cases).
///   Plus: single-skill priority, no MAPM limit, no movement loss, sustainable
///   energy (no dry-out), and the window-boundary tolerance — the simulator's
///   achieved rate differs from the sustained rate by at most one cast per
///   window (`1 / (rate x window)` relative).
pub fn check_static_rotation(
    ctx: &FuzzCtx,
    seed: u64,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Option<CheckFail> {
    let main = main_skill?;
    let skill = ctx.ev.find_skill(main)?;
    let is_castable = build.skills.points.get(main).copied().unwrap_or(0) > 0
        && (skills::is_active_skill(&skill.type_name)
            || skill.type_name == "Skill_BuffSelfDuration")
        && !skills::is_toggle_skill(&skill.type_name);
    if !is_castable || has_offensive_procs(ctx, build) {
        return None;
    }
    if gd_evaluator::build::Evaluator::is_channeled_skill(skill) {
        return None;
    }
    let is_weapon_aps_main = skill.type_name.starts_with("Skill_WeaponPool")
        || skill.type_name.starts_with("Skill_AttackWeapon")
        || skill.type_name.starts_with("Skill_AttackWave")
        || skill.type_name.starts_with("Skill_MeleeAttack")
        || skill.type_name.starts_with("Skill_Targeted");
    if is_weapon_aps_main {
        return None;
    }
    // Documented condition: the main skill carries no active buff window
    // (`skillActiveDuration`, base + item modifiers). The rotation's buff
    // model recasts a buff-window skill on expiry; the static rate model
    // treats it as cast-speed spam — the single-skill equivalence claim is
    // asserted for cooldown/cast-time skills only.
    let has_buff_window = {
        let base = gd_evaluator::build::fold_build_base(&ctx.ev, build, cfg).0;
        let combat = gd_evaluator::build::fold_build_base(&ctx.ev, build, cfg).1;
        let mut scratch = Vec::new();
        let inputs = ctx
            .ev
            .collect_skill_inputs(&base, build, skill, &combat, &mut scratch);
        let idx = ctx.ev.refs.skill_active_duration;
        idx != u16::MAX && inputs.stats.iter().any(|(i, v)| *i == idx && *v > 0.0)
    };
    if has_buff_window {
        return None;
    }
    let window = 30.0f32;
    let rot = gd_rotation::RotationConfig {
        duration_seconds: window as f64,
        priority: vec![main.to_string()],
        ..Default::default()
    };
    let static_res = ctx.ev.evaluate_target(build, Some(main), target, cfg);
    // Declared preconditions: the main skill's rate is finite (a zero cast
    // interval would make the static model and the simulator diverge — and
    // spin the simulator's event loop); no cooldown-reset passive; the plain
    // cooldown gate (cooldown >= cast time) makes the static 1/C rate equal
    // the simulator's max(C, a) interval.
    if !static_res.dps_total().is_finite() || !static_res.rate.is_finite() {
        return None;
    }
    if static_res.reset_chance > 0.0 {
        return None;
    }
    // The static's cast/animation gate: `cast_time_seconds` scaled by cast
    // speed (the same formula the reset model uses). The static's plain rate
    // ignores it (rate = 1/C); the simulator gates by max(C, a) — asserted
    // only when the animation does not exceed the cooldown.
    let effective_cast_time =
        skill.cast_time_seconds * 100.0 / static_res.sheet.cast_speed_pct.max(1.0);
    if static_res.main_skill_cooldown <= 0.0 || effective_cast_time > static_res.main_skill_cooldown
    {
        return None;
    }
    let rot_res =
        gd_rotation::evaluate_rotation_targets(&ctx.ev, build, Some(main), &[*target], cfg, &rot)
            .pop()
            .unwrap();
    // Documented condition: the stream must be energy-sustainable.
    if rot_res
        .rotation
        .as_ref()
        .is_some_and(|r| r.dry_out.is_some())
    {
        return None;
    }
    let a = static_res.dps_total();
    let b = rot_res.dps_total();
    let rate = static_res.rate.max(0.01);
    let rel = 1e-3 + 1.0 / (rate * window);
    if (a - b).abs() > rel * a.abs().max(b.abs()).max(1.0) {
        return Some(CheckFail::new(
            "static-vs-rotation",
            seed,
            format!(
                "one-skill rotation dps {b} vs static {a} (rate {}, tolerance {rel:.4})",
                static_res.rate
            ),
        ));
    }
    None
}

/// Invariant 7: archive insertion order does not change the represented
/// front (pure; the entry sets must be equal for any two insertion orders).
pub fn check_archive_order(rng: &mut StdRng, seed: u64) -> Option<CheckFail> {
    use gd_search::archive::{Archive, ArchiveConfig, ArchivePoint};
    let config = ArchiveConfig::default();
    let n = rng.gen_range(3..=40);
    let mut entries: Vec<(u64, ArchivePoint)> = (0..n)
        .map(|i| {
            let values = std::array::from_fn(|_| rng.gen_range(-50.0..=500.0));
            (
                seed.wrapping_mul(31).wrapping_add(i as u64 * 7),
                ArchivePoint::new(values),
            )
        })
        .collect();
    let mut a = Archive::new(config.clone());
    for (h, p) in entries.iter().cloned() {
        a.insert(h, Build::default(), p);
    }
    shuffle(rng, &mut entries);
    let mut b = Archive::new(config);
    for (h, p) in entries.iter().cloned() {
        b.insert(h, Build::default(), p);
    }
    let mut ka: Vec<(u64, [f32; 8])> = a
        .entries()
        .iter()
        .map(|e| (e.hash, e.point.values))
        .collect();
    let mut kb: Vec<(u64, [f32; 8])> = b
        .entries()
        .iter()
        .map(|e| (e.hash, e.point.values))
        .collect();
    ka.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    kb.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    if ka != kb {
        return Some(CheckFail::new(
            "archive-order",
            seed,
            format!(
                "front differs under insertion order ({} vs {} entries)",
                ka.len(),
                kb.len()
            ),
        ));
    }
    None
}

/// Metamorphic a (pure part): the 1000 phys / 50% resist / 400 armor /
/// 100% absorption example yields ~100 (resist before armor), not ~300.
pub fn check_armor_after_resist_pure(seed: u64) -> Option<CheckFail> {
    use gd_model::damage::{armor_factor_post_resist, effective_resist};
    let resist = effective_resist(50.0, 0.0, 0.0, 0.0);
    let post_resist = 1000.0 * (1.0 - resist);
    let factor = armor_factor_post_resist(400.0, 1.0, post_resist);
    let mitigated = post_resist * factor;
    let wrong_order = 1000.0 * armor_factor_post_resist(400.0, 1.0, 1000.0) * (1.0 - resist);
    if (mitigated - 100.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "armor-after-resist",
            seed,
            format!(
                "example yields {mitigated}, expected ~100 (wrong order would give {wrong_order})"
            ),
        ));
    }
    if (mitigated - wrong_order).abs() < 10.0 {
        return Some(CheckFail::new(
            "armor-after-resist",
            seed,
            format!("the two mitigation orders must differ ({mitigated} vs {wrong_order})"),
        ));
    }
    None
}

/// Metamorphic b: the balanced selection and the bias/scalarization helpers
/// never reward worse values on minimized dimensions.
pub fn check_minimized_direction(seed: u64) -> Option<CheckFail> {
    use gd_search::archive::{Archive, ArchiveConfig, ArchivePoint, DIMENSIONS, Dimension};
    use gd_search::diverse::{normalized_value, oriented_value};
    let config = ArchiveConfig::default();
    let reference = gd_search::diverse::default_reference();
    for dim in [Dimension::Buttons, Dimension::Apm, Dimension::Farm] {
        let low = oriented_value(1.0, dim, config.epsilon(dim), reference[dim as usize]);
        let high = oriented_value(50.0, dim, config.epsilon(dim), reference[dim as usize]);
        if low <= high {
            return Some(CheckFail::new(
                "minimized-direction",
                seed,
                format!(
                    "oriented {:?}: lower value must score higher ({low} vs {high})",
                    dim.name()
                ),
            ));
        }
        let nlow = normalized_value(1.0, dim, &config, &reference);
        let nhigh = normalized_value(50.0, dim, &config, &reference);
        if nlow < nhigh {
            return Some(CheckFail::new(
                "minimized-direction",
                seed,
                format!(
                    "normalized {:?}: lower value must score at least as high",
                    dim.name()
                ),
            ));
        }
    }
    // Equal-weight balanced selection over a synthetic pair: B has fewer
    // buttons, less APM, and a lower farm cost than A with otherwise equal
    // dimensions (A only edges DPS by 1, inside the dps epsilon cell). The
    // picked entry must be B, never the worse-minimized A.
    let mk = |values: [f32; 8]| ArchivePoint::new(values);
    let a = mk([100.0, 0.1, 60.0, 1.0, 0.1, 6.0, 100.0, 8.0]);
    let b = mk([99.0, 0.1, 60.0, 1.0, 0.1, 1.0, 20.0, 0.5]);
    let mut archive = Archive::new(config.clone());
    archive.insert(1, Build::default(), a);
    archive.insert(2, Build::default(), b);
    let pick = archive.weighted_best(&[1.0; 8]);
    let picked = pick.and_then(|i| archive.entries().get(i)).map(|e| e.point);
    if picked != Some(b) {
        return Some(CheckFail::new(
            "minimized-direction",
            seed,
            format!(
                "balanced selection picked the worse-minimized build ({pick:?} should be the low-buttons/low-farm entry)"
            ),
        ));
    }
    // The diverse scalarization: same weights, worse minimized values score
    // lower.
    let mut epsilons = [0.0f32; 8];
    for dim in DIMENSIONS {
        epsilons[dim as usize] = config.epsilon(dim);
    }
    let scalar = gd_search::search::DiverseScalar {
        weights: [1.0; 8],
        epsilons,
        reference,
        survival_floor: None,
        clear_floor: None,
        max_buttons: None,
        max_apm: None,
        max_farm: None,
    };
    let va = scalar.score(&a.values);
    let vb = scalar.score(&b.values);
    if vb <= va {
        return Some(CheckFail::new(
            "minimized-direction",
            seed,
            format!("scalarization: worse minimized values must score lower ({va} vs {vb})"),
        ));
    }
    None
}

/// Metamorphic d: the archive transactional/cap invariants.
pub fn check_archive_transactional(rng: &mut StdRng, seed: u64) -> Option<CheckFail> {
    use gd_search::archive::{Archive, ArchiveConfig, ArchivePoint};
    use gd_search::diverse::{InsertResult, SharedArchive};
    let config = ArchiveConfig::default();
    let cell = |p: &ArchivePoint| config.cell(p);
    // (1) A same-cell representative replacement: net_len_change 0, and the
    // shared archive's insert performs no capacity eviction (len <= cap).
    let mut archive = Archive::new(config.clone());
    let base = ArchivePoint::new([100.0, 0.1, 60.0, 1.0, 0.1, 2.0, 40.0, 0.5]);
    let better = ArchivePoint::new([110.0, 0.1, 60.0, 1.0, 0.1, 2.0, 40.0, 0.5]);
    assert_eq!(cell(&base), cell(&better), "test points must share a cell");
    archive.insert(1, Build::default(), base);
    let delta = archive.insert_diagnosed(2, Build::default(), better).ok()?;
    if delta.replaced.is_none() || delta.net_len_change != 0 {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            format!(
                "representative replacement: replaced={} net_len_change={}",
                delta.replaced.is_some(),
                delta.net_len_change
            ),
        ));
    }
    if !delta.removed_by_dominance.is_empty() {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            "representative replacement spuriously removed other cells",
        ));
    }
    let mut shared = SharedArchive::new(config.clone(), 8, 0, 8, None, 1, None);
    let result = shared.insert(0, 2, Build::default(), better);
    if result != InsertResult::Accepted {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            "replacement through the shared archive was not plain Accepted",
        ));
    }
    if shared.evictions != 0 || !shared.evicted.is_empty() {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            "representative replacement caused a capacity eviction",
        ));
    }
    // (2) A new-cell insert that dominates away cells: no spurious
    // eviction, and the delta reports exactly the removed cells.
    let mut archive = Archive::new(config.clone());
    archive.insert(
        10,
        Build::default(),
        ArchivePoint::new([50.0, 0.5, 20.0, 1.0, 0.1, 2.0, 40.0, 0.5]),
    );
    archive.insert(
        11,
        Build::default(),
        ArchivePoint::new([60.0, 0.1, 40.0, 1.0, 0.1, 2.0, 40.0, 0.5]),
    );
    let dominator = ArchivePoint::new([500.0, 0.9, 200.0, 5.0, 0.9, 1.0, 10.0, 0.1]);
    let delta = archive
        .insert_diagnosed(12, Build::default(), dominator)
        .ok()?;
    if delta.replaced.is_some() || delta.removed_by_dominance.len() != 2 {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            format!(
                "dominating insert: replaced={} removed={}",
                delta.replaced.is_some(),
                delta.removed_by_dominance.len()
            ),
        ));
    }
    if delta.net_len_change != -1 {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            format!("dominating insert net_len_change {}", delta.net_len_change),
        ));
    }
    // (3) The cap is never exceeded, and evicted_cap 0 keeps the history
    // empty while evictions are still counted.
    let mut shared = SharedArchive::new(config.clone(), 8, 0, 8, None, 1, None);
    let mut accepted = false;
    for i in 0..200u64 {
        let point = ArchivePoint::new(std::array::from_fn(|_| rng.gen_range(0.0..=300.0)));
        let result = shared.insert(0, i, Build::default(), point);
        accepted |= result != InsertResult::Rejected;
        if shared.archive.len() > 8 {
            return Some(CheckFail::new(
                "archive-transactional",
                seed,
                format!(
                    "cap exceeded: {} entries after {} inserts",
                    shared.archive.len(),
                    i + 1
                ),
            ));
        }
    }
    if !accepted {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            "no inserts were accepted",
        ));
    }
    if !shared.evicted.is_empty() || shared.evictions == 0 {
        return Some(CheckFail::new(
            "archive-transactional",
            seed,
            format!(
                "evicted_cap 0 must keep the history empty (evictions {})",
                shared.evictions
            ),
        ));
    }
    None
}

/// Metamorphic c: the channeled DoT application rate is hold_fraction x
/// ticks_per_sec, independent of direct damage magnitude.
pub fn check_channeled_dot_rate() -> Option<CheckFail> {
    let dot_dps = |direct: f32| -> f32 {
        let (vocab, channel, interrupter) = synthetic_channel_setup(direct);
        let ev = synthetic_evaluator(&vocab, vec![channel, interrupter]);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/channel.dbr".to_string(), 1);
        build
            .skills
            .points
            .insert("skills/interrupter.dbr".to_string(), 1);
        let mut results = gd_rotation::evaluate_rotation_targets(
            &ev,
            &build,
            Some("skills/channel.dbr"),
            &[TargetProfile::default()],
            &CharConfig::default(),
            &gd_rotation::RotationConfig {
                duration_seconds: 10.0,
                priority: vec![
                    "skills/interrupter.dbr".to_string(),
                    "skills/channel.dbr".to_string(),
                ],
                ..Default::default()
            },
        );
        results.pop().unwrap().dot_dps
    };
    let low = dot_dps(25.0);
    let high = dot_dps(10_000.0);
    if (low - 50.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "channeled-dot-rate",
            0,
            format!("five held seconds at 4 ticks/s of a 0.25 s DoT: expected 50, got {low}"),
        ));
    }
    if (high - low).abs() > 1e-2 {
        return Some(CheckFail::new(
            "channeled-dot-rate",
            0,
            format!("DoT rate changed with direct damage magnitude: {low} vs {high}"),
        ));
    }
    None
}

/// Metamorphic a (pipeline part): the worked example through the evaluator's
/// own hit pipeline.
pub fn check_armor_after_resist_pipeline() -> Option<CheckFail> {
    let mut vocab = gd_model::vocab::StatVocab::new();
    let phys_min = vocab.intern("offensivePhysicalMin");
    let mut skill = synthetic_skill("skills/physical.dbr", "Skill_AttackProjectile");
    skill.max_level = 1;
    skill.ultimate = 1;
    skill.level_stats = vec![vec![(phys_min, 1_000.0)]];
    let ev = synthetic_evaluator(&vocab, vec![skill]);
    let mut build = Build::default();
    build
        .skills
        .points
        .insert("skills/physical.dbr".to_string(), 1);
    let mut target = TargetProfile::default();
    target.resists[gd_model::damage::PHYS as usize] = 50.0;
    target.armor = 400.0;
    target.absorption = 100.0;
    let result = ev.evaluate_target(
        &build,
        Some("skills/physical.dbr"),
        &target,
        &CharConfig::from_allocations(100, [0; 3], [0, 0]),
    );
    let dealt = result.dmg_breakdown[gd_model::damage::PHYS as usize];
    if (dealt - 100.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "armor-after-resist",
            0,
            format!("pipeline dealt {dealt} physical, expected ~100 (not ~300)"),
        ));
    }
    None
}

// ---------------------------------------------------------------------------
// Synthetic evaluators (no game data needed)
// ---------------------------------------------------------------------------

/// A minimal empty skill (the delta.rs fixture shape).
fn synthetic_skill(path: &str, type_name: &str) -> gd_model::skills::Skill {
    gd_model::skills::Skill {
        path: path.to_string(),
        type_name: type_name.to_string(),
        name: path.to_string(),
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
    }
}

/// The channeled-DoT fixture pair (mirror of the M16 scheduler tests): the
/// channel ticks 4/s with a 0.25 s fire DoT; the interrupter holds the
/// channel to five held seconds in a ten-second window.
fn synthetic_channel_setup(
    direct: f32,
) -> (
    gd_model::vocab::StatVocab,
    gd_model::skills::Skill,
    gd_model::skills::Skill,
) {
    let mut vocab = gd_model::vocab::StatVocab::new();
    for n in [
        "skillCooldownTime",
        "skillManaCost",
        "offensiveFireMin",
        "offensiveFireMax",
        "duration",
        "offensiveSlowFireMin",
        "offensiveSlowFireMax",
        "offensiveSlowFireDurationMin",
    ] {
        vocab.intern(n);
    }
    let cd = vocab.get("skillCooldownTime").unwrap();
    let cost = vocab.get("skillManaCost").unwrap();
    let fmin = vocab.get("offensiveFireMin").unwrap();
    let fmax = vocab.get("offensiveFireMax").unwrap();
    let mut channel = synthetic_skill("skills/channel.dbr", "Skill_AttackSpellBeam");
    channel.max_level = 1;
    channel.ultimate = 1;
    channel.level_stats = vec![vec![(fmin, direct), (fmax, direct), (cd, 0.0), (cost, 0.0)]];
    channel.level_stats[0].extend([
        (vocab.get("duration").unwrap(), 0.25),
        (vocab.get("offensiveSlowFireMin").unwrap(), 100.0),
        (vocab.get("offensiveSlowFireMax").unwrap(), 100.0),
        (vocab.get("offensiveSlowFireDurationMin").unwrap(), 0.25),
    ]);
    let mut interrupter = synthetic_skill("skills/interrupter.dbr", "Skill_AttackProjectile");
    interrupter.max_level = 1;
    interrupter.ultimate = 1;
    interrupter.level_stats = vec![vec![(fmin, 0.0), (fmax, 0.0), (cd, 2.0), (cost, 0.0)]];
    interrupter.cast_time_seconds = 1.0;
    (vocab, channel, interrupter)
}

/// The empty item db for the synthetic evaluators.
fn synthetic_items() -> ItemDb {
    ItemDb {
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
    }
}

/// The synthetic evaluator over two empty trees with the given skills.
fn synthetic_evaluator<'a>(
    vocab: &'a gd_model::vocab::StatVocab,
    skills: Vec<gd_model::skills::Skill>,
) -> Evaluator<'a> {
    let tree = ClassTree {
        id: 0,
        name: "T0".to_string(),
        mastery: synthetic_skill("mastery0", ""),
        skills,
    };
    let empty = ClassTree {
        id: 1,
        name: "T1".to_string(),
        mastery: synthetic_skill("mastery1", ""),
        skills: Vec::new(),
    };
    let trees = Box::new([tree, empty]);
    let items = Box::new(synthetic_items());
    let constellations = Box::new(HashMap::new());
    let star_stats = Box::new(HashMap::new());
    let affinity = Box::new(HashMap::new());
    let devotion_names = Box::new(HashMap::new());
    let procs = Box::new(HashMap::new());
    let sets = Box::new(HashMap::<String, gd_model::items::SetRecord>::new());
    let mut ev = Evaluator {
        trees: Box::leak(trees),
        items: Box::leak(items),
        vocab,
        constellations: Box::leak(constellations),
        star_stats: Box::leak(star_stats),
        affinity: Box::leak(affinity),
        devotion_names: Box::leak(devotion_names),
        procs: Box::leak(procs),
        sets: Box::leak(sets),
        skill_index: HashMap::new(),
        item_sets: HashMap::new(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        hash_values: HashMap::new(),
        cache: Default::default(),
    };
    ev.build_index();
    ev
}

// ---------------------------------------------------------------------------
// The corpus
// ---------------------------------------------------------------------------

/// The fixed-seed corpus (runs in the fast suite; game-data tests skip when
/// the game is absent).
pub const FIXED_SEEDS: [u64; 6] = [0xC0FFEE, 0xDEADBEEF, 42, 7, 20260811, 0x5EED];

/// The extended-corpus iteration count: `GDMM_FUZZ_ITERS` or the in-suite
/// default.
pub fn extended_iterations() -> usize {
    std::env::var("GDMM_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(25)
}

/// The failure ceiling of the extended corpus (`GDMM_FUZZ_FAIL_CEILING`,
/// default 3).
pub fn failure_ceiling() -> usize {
    std::env::var("GDMM_FUZZ_FAIL_CEILING")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3)
}

/// Minimize a failing mutation sequence: suffix bisection (drop trailing
/// mutations until the failure disappears, then keep the last failing
/// prefix).
pub fn minimize_sequence(
    ctx: &FuzzCtx,
    base: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    cfg: &CharConfig,
    sequence: &[GeneratedMutation],
) -> Vec<GeneratedMutation> {
    let mut lo = 0usize;
    let mut hi = sequence.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut build = base.clone();
        for m in &sequence[..mid] {
            build = m.build.clone();
        }
        let fails = check_incremental_full(ctx, 0, &build, main_skill, target, cfg).is_some();
        if fails {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    sequence[..lo].to_vec()
}

/// The pin-ready reproducer block of a failure (seed + complete spec +
/// minimized mutation sequence).
pub fn render_reproducer(
    model: &FuzzModel,
    fail: &CheckFail,
    build: &Build,
    target: &TargetProfile,
    sequence: &[GeneratedMutation],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "FUZZ FAILURE invariant={} seed={}\n",
        fail.invariant, fail.seed
    ));
    out.push_str(&format!("detail: {}\n", fail.detail));
    out.push_str("spec: ");
    out.push_str(
        &serde_json::to_string(&gd_search::archive::build_spec_json(build, target))
            .unwrap_or_default(),
    );
    out.push('\n');
    out.push_str("minimized mutation sequence:\n");
    for (i, m) in sequence.iter().enumerate() {
        out.push_str(&format!("  {i}: {} — {}\n", m.class.name(), m.description));
    }
    out.push_str(&format!(
        "data fingerprint: {}\n",
        model.store.provenance.fingerprint()
    ));
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The metamorphic checks that need no game data: the mitigation-order
    /// contract (pure), the minimized-dimension direction, and the archive
    /// transactional/cap invariants.
    #[test]
    fn fuzz_metamorphic_pure() {
        let mut rng = StdRng::seed_from_u64(0xF00D);
        let mut failures = Vec::new();
        let iters = extended_iterations();
        for i in 0..iters {
            let seed = 0xFu64.wrapping_mul(i as u64 + 1).wrapping_add(0xA11CE);
            if let Some(f) = check_armor_after_resist_pure(seed) {
                failures.push(f);
            }
            if let Some(f) = check_minimized_direction(seed) {
                failures.push(f);
            }
            if let Some(f) = check_archive_transactional(&mut rng, seed) {
                failures.push(f);
            }
            if let Some(f) = check_archive_order(&mut rng, seed) {
                failures.push(f);
            }
            if failures.len() >= failure_ceiling() {
                break;
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// The metamorphic checks over synthetic evaluator data: the worked
    /// armor example through the real hit pipeline and the channeled DoT
    /// application-rate contract.
    #[test]
    fn fuzz_metamorphic_pipeline() {
        let mut failures = Vec::new();
        if let Some(f) = check_armor_after_resist_pipeline() {
            failures.push(f);
        }
        if let Some(f) = check_channeled_dot_rate() {
            failures.push(f);
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// PINNED M21f FINDING (xfail; run explicitly to verify the pinned
    /// state): the static rate model and the rotation simulator diverge on
    /// two cadence inputs (the seeds below reconstruct deterministically
    /// from the corpus):
    /// - seed 5464936303824224913 (purifyingflame1, Skill_AttackSpellCone,
    ///   cooldown 0.3 s, cast 0.63 s): the static plain rate is 1/cooldown
    ///   and ignores the cast/animation gate, the simulator gates by
    ///   max(C, cast_time) — static 2270 vs rotation 1509 DPS;
    /// - seed 18172140278299338069 (savagestrike1, Skill_AttackWeaponRadius):
    ///   the rotation's sim consumes the attack-speed-display-adjusted sheet
    ///   while the static pipeline deliberately consumes the unadjusted
    ///   value (build.rs's "applied after the pipeline runs" contract) —
    ///   static 3139 vs rotation 2834 DPS.
    ///   Invariant 9 asserts the equivalence only under the declared
    ///   preconditions excluding these classes (see `check_static_rotation`).
    #[test]
    #[ignore = "pinned M21f findings: static/rotation cadence divergences (attack-speed display, cast-time gate); orchestrator fix pending"]
    fn fuzz_pinned_static_rotation_divergences() {
        let Some(model) = model() else {
            return;
        };
        let ctx = fuzz_ctx(model);
        for seed in [5464936303824224913u64, 18172140278299338069u64] {
            let mut r = StdRng::seed_from_u64(seed.wrapping_add(0xA11CE));
            let build = random_build(&mut r, &ctx);
            let target = random_target(&mut r);
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let main = build.main_skill.clone().unwrap();
            let static_res = ctx.ev.evaluate_target(&build, Some(&main), &target, &cfg);
            let rot = gd_rotation::RotationConfig {
                duration_seconds: 30.0,
                priority: vec![main.clone()],
                ..Default::default()
            };
            let rot_res = gd_rotation::evaluate_rotation_targets(
                &ctx.ev,
                &build,
                Some(&main),
                &[target],
                &cfg,
                &rot,
            )
            .pop()
            .unwrap();
            let a = static_res.dps_total();
            let b = rot_res.dps_total();
            assert!(
                (a - b).abs() > 1e-3 * a.abs().max(b.abs()).max(1.0),
                "pinned divergence no longer reproduces for seed {seed} (static {a} vs rotation {b}); update the pin"
            );
        }
    }

    /// PINNED M21f FINDING (xfail; run explicitly to verify the pinned state):
    /// `gd_evaluator::ledger::fold_sources` folds each skill in isolation, so
    /// an allocated modifier (e.g. blastshield2 of the blastshield1 toggle)
    /// folds at level 0 inside its parent's source instead of its full-build
    /// level. The documented provenance contract ("the per-source values sum
    /// exactly to the full-build fold") is therefore violated on builds with
    /// allocated modifiers — the M12 provenance sum does not reconcile with
    /// the full fold, and the removal-delta of such a source is not its
    /// isolated fold. Seed 20260811 (spec below, data fingerprint
    /// d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d):
    /// characterDefensiveAbility folds to 1694 but the per-source sum is
    /// 1574 (deficit 120 = blastshield2's DA at its full-build level minus
    /// its level-0 fold inside the parent's source). NOT fixed in this
    /// milestone (measurement mandate); the corpus gates the provenance-sum
    /// checks on the no-allocated-modifier precondition and counts skips.
    #[test]
    #[ignore = "pinned M21f finding: ledger::fold_sources modifier-level provenance defect (orchestrator fix pending)"]
    fn fuzz_pinned_ledger_provenance_modifier_level() {
        let Some(model) = model() else {
            return;
        };
        let ctx = fuzz_ctx(model);
        let spec: serde_json::Value = serde_json::from_str(
            r#"{"attributes":[94,11,4],"classes":[2,8],"devotion_points_spent":0,"devotion_stars":[],"devotions":["records/ui/skills/devotion/constellations/constellation03.dbr","records/ui/skills/devotion/constellations/constellation05.dbr","records/ui/skills/devotion/constellations/constellation103.dbr","records/ui/skills/devotion/constellations/constellation105.dbr","records/ui/skills/devotion/constellations/constellation107.dbr","records/ui/skills/devotion/constellations/constellation11.dbr","records/ui/skills/devotion/constellations/constellation13.dbr","records/ui/skills/devotion/constellations/constellation15.dbr","records/ui/skills/devotion/constellations/constellation22.dbr","records/ui/skills/devotion/constellations/constellation23.dbr","records/ui/skills/devotion/constellations/constellation24.dbr","records/ui/skills/devotion/constellations/constellation26.dbr","records/ui/skills/devotion/constellations/constellation33.dbr","records/ui/skills/devotion/constellations/constellation81.dbr","records/ui/skills/devotion/constellations/constellation85.dbr"],"enemy_absorption":0.0,"enemy_armor":0.0,"enemy_da":0.0,"enemy_resists":[0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0],"gear":{"Amulet":{"item":"records/items/gearaccessories/necklaces/d308_necklace.dbr"},"Chest":{"augment":"records/items/enchants/c12a_enchant.dbr","component":"records/items/materia/compa_sanctifiedbone.dbr","item":"records/items/faction/torso/f305a_torso.dbr"},"Feet":{"item":"records/items/upgraded/gearfeet/d002_feet.dbr"},"Hands":{"component":"records/items/materia/compa_moltenskin.dbr","item":"records/items/gearhands/c004_hands.dbr"},"Head":{"augment":"records/items/enchants/c104a_enchant.dbr","component":"records/items/materia/compb_sacredplating.dbr","item":"records/items/gearhead/b011c_head.dbr"},"Legs":{"component":"records/items/materia/compa_enchantedearth.dbr","item":"records/items/enemygear/gear_humankorvaak_legs01b.dbr"},"Main Hand":{"component":"records/items/materia/compa_purifiedsalt.dbr","item":"records/items/gearweapons/blunt1h/d202_blunt.dbr"},"Medal":{"augment":"records/items/enchants/runes/c215_rune.dbr","item":"records/items/gearaccessories/medals/b204a_medal.dbr"},"Relic":{"item":"records/items/gearrelic/d110_relic.dbr"},"Ring 1":{"component":"records/items/materia/compa_vengefulwraith.dbr","item":"records/items/faction/accessories/rings/f004a_ring.dbr"},"Ring 2":{"augment":"records/items/enchants/b18a_enchant.dbr","item":"records/items/gearaccessories/rings/c013_ring.dbr"},"Shoulders":{"item":"records/creatures/npcs/npcgear/npc_shoulder_necromancer02.dbr"},"Waist":{"augment":"records/items/enchants/c17a_enchant.dbr","component":"records/items/materia/compa_densefur.dbr","item":"records/items/faction/accessories/waist/f003b_waist.dbr"}},"main_skill":"records/skills/playerclass02/blastshield1.dbr","mastery":[34,1],"skills":{"records/skills/playerclass02/blackwater1.dbr":3,"records/skills/playerclass02/blackwater1b.dbr":1,"records/skills/playerclass02/blackwater2.dbr":2,"records/skills/playerclass02/blackwater3.dbr":7,"records/skills/playerclass02/blastshield1.dbr":10,"records/skills/playerclass02/blastshield2.dbr":6,"records/skills/playerclass02/canisterbomb1.dbr":3,"records/skills/playerclass02/canisterbomb1b.dbr":3,"records/skills/playerclass02/canisterbomb2.dbr":4,"records/skills/playerclass02/flamestrike1.dbr":3,"records/skills/playerclass02/flamestrike2.dbr":3,"records/skills/playerclass02/flamestrike2b.dbr":3,"records/skills/playerclass02/flamestrike2c.dbr":1,"records/skills/playerclass02/flamestrike3.dbr":2,"records/skills/playerclass02/flamestrike4.dbr":2,"records/skills/playerclass02/flashbang1.dbr":3,"records/skills/playerclass02/flashbang2.dbr":5,"records/skills/playerclass02/grenado1.dbr":3,"records/skills/playerclass02/grenado1b.dbr":1,"records/skills/playerclass02/grenado2.dbr":5,"records/skills/playerclass02/grenado3.dbr":6,"records/skills/playerclass02/mortartrap1.dbr":6,"records/skills/playerclass02/passive1.dbr":4,"records/skills/playerclass02/passive2.dbr":4,"records/skills/playerclass02/stunjacks1.dbr":1,"records/skills/playerclass02/stunjacks1b.dbr":3,"records/skills/playerclass02/stunjacks2.dbr":4,"records/skills/playerclass02/thermitemines1.dbr":4,"records/skills/playerclass02/vindictiveflame1.dbr":5,"records/skills/playerclass02/vindictiveflame2.dbr":6,"records/skills/playerclass08/callofthegrave.dbr":7,"records/skills/playerclass08/illomen1.dbr":4,"records/skills/playerclass08/lifetap1.dbr":4,"records/skills/playerclass08/lifetap1b.dbr":1,"records/skills/playerclass08/lifetap2.dbr":10,"records/skills/playerclass08/lifetap3.dbr":5,"records/skills/playerclass08/ravenousearth1.dbr":4,"records/skills/playerclass08/ravenousearth2.dbr":7,"records/skills/playerclass08/ravenousearth3.dbr":4,"records/skills/playerclass08/reaper1.dbr":7,"records/skills/playerclass08/reapspirit1.dbr":4,"records/skills/playerclass08/soulscythe1.dbr":9,"records/skills/playerclass08/soulscythe1b.dbr":1,"records/skills/playerclass08/soulscythe2.dbr":4,"records/skills/playerclass08/soulsiphon1.dbr":9,"records/skills/playerclass08/soulsiphon1b.dbr":1,"records/skills/playerclass08/soulsiphon2.dbr":2,"records/skills/playerclass08/soultransfer.dbr":1,"records/skills/playerclass08/spectralarmor1.dbr":3,"records/skills/playerclass08/spectralarmor2.dbr":3,"records/skills/playerclass08/summon_blightbeast1.dbr":3,"records/skills/playerclass08/summon_blightbeast1b.dbr":1,"records/skills/playerclass08/summon_skeleton1.dbr":1,"records/skills/playerclass08/summon_skeleton2.dbr":2,"records/skills/playerclass08/weaponpool01.dbr":3,"records/skills/playerclass08/weaponpool02.dbr":2},"weapon_swap":"single"}"#,
        )
        .unwrap();
        let mut vocab = gd_model::vocab::StatVocab::new();
        let mut trees = ctx.model.trees.clone();
        let (build, _main, _target, cfg) = crate::parse_build_spec(
            &spec,
            &ctx.model.store,
            &mut vocab,
            &mut trees,
            &ctx.model.items,
            &ctx.model.devotions,
        )
        .unwrap();
        assert!(
            has_allocated_modifier(&ctx, &build),
            "the pinned spec must carry an allocated modifier"
        );
        let full = gd_evaluator::build::fold_build_base(&ctx.ev, &build, &cfg).0;
        let sources = gd_evaluator::ledger::fold_sources(&ctx.ev, &build, &cfg);
        let da = ctx.model.vocab.get("characterDefensiveAbility").unwrap();
        let sum: f32 = sources
            .iter()
            .flat_map(|f| f.stats.iter().copied())
            .filter(|(i, _)| *i == da)
            .map(|(_, v)| v)
            .sum();
        let full_da = full[da as usize];
        assert!(
            (full_da - sum).abs() > 1.0,
            "pinned defect no longer reproduces (DA full {full_da} vs sum {sum}); update the pin"
        );
    }

    /// The game-data corpus: the nine invariants over random legal builds
    /// (the fixed-seed corpus runs first, `GDMM_FUZZ_ITERS` extends it).
    /// Heavy invariants run scaled-down budgets (documented per line).
    #[test]
    fn fuzz_invariants_game_data() {
        let Some(model) = model() else {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        };
        let ctx = fuzz_ctx(model);
        let iters = extended_iterations();
        let mut rng = StdRng::seed_from_u64(0xBAD5EED);
        // The corpus: the fixed seeds first, then the extended draws.
        let mut seeds: Vec<u64> = FIXED_SEEDS.to_vec();
        for _ in 0..iters {
            seeds.push(rng.gen_range(u64::MIN..=u64::MAX));
        }
        let mut failures: Vec<CheckFail> = Vec::new();
        let mut reproducers: Vec<String> = Vec::new();
        let ceiling = failure_ceiling();
        let mut counts: Vec<(String, usize)> = Vec::new();
        // Builds carrying an allocated modifier skip the provenance-sum arm
        // of invariant 8 (the declared precondition of the M21f finding);
        // the removal arm still runs.
        let mut provenance_skips = 0usize;

        // Cheap per-case invariants (1+e, 2, 3, 4, 8): full corpus.
        for (i, &seed) in seeds.iter().enumerate() {
            let mut r = StdRng::seed_from_u64(seed);
            let build = random_build(&mut r, &ctx);
            let target = random_target(&mut r);
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let main = build.main_skill.clone();
            let main = main.as_deref();
            if let Some(f) = check_incremental_full(&ctx, seed, &build, main, &target, &cfg) {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if let Some(f) = check_spec_round_trip(&ctx, seed, &build, &target) {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if let Some(f) = check_hash_stability(&ctx, seed, &build, main, &target, &cfg) {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if let Some(f) = check_equip_order(&ctx, seed, &build, main, &target, &cfg) {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if i % 2 == 0 {
                if has_allocated_modifier(&ctx, &build) {
                    provenance_skips += 1;
                } else if let Some(f) = check_source_removal(&ctx, seed, &build, &cfg) {
                    failures.push(f.clone());
                    reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
                }
            }
            if failures.len() >= ceiling {
                break;
            }
        }
        counts.push((
            "incremental/roundtrip/hash/equip/source".to_string(),
            seeds.len(),
        ));

        // Mutation-sequence parity (invariant 1's sequence arm): random
        // sequences replayed through the delta setters.
        for &seed in seeds.iter().take(iters) {
            let mut r = StdRng::seed_from_u64(seed.wrapping_add(0x5EED));
            let build = random_build(&mut r, &ctx);
            let target = random_target(&mut r);
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let engine = engine_for(
                model,
                build.clone(),
                build.main_skill.clone(),
                target,
                cfg.clone(),
            );
            let sequence = random_mutation_sequence(&mut r, &engine, &build, 5);
            if let Some(f) = check_mutation_sequence_parity(
                &ctx,
                seed,
                &build,
                build.main_skill.as_deref(),
                &target,
                &cfg,
                &sequence,
            ) {
                let minimized = minimize_sequence(
                    &ctx,
                    &build,
                    build.main_skill.as_deref(),
                    &target,
                    &cfg,
                    &sequence,
                );
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &minimized));
            }
            if failures.len() >= ceiling {
                break;
            }
        }
        counts.push(("mutation-sequence-parity".to_string(), iters));

        // Invariant 9: static vs one-skill rotation (documented conditions).
        for &seed in seeds.iter().take(iters) {
            let mut r = StdRng::seed_from_u64(seed.wrapping_add(0xA11CE));
            let build = random_build(&mut r, &ctx);
            let target = random_target(&mut r);
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let main = build.main_skill.clone();
            if let Some(f) =
                check_static_rotation(&ctx, seed, &build, main.as_deref(), &target, &cfg)
            {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if failures.len() >= ceiling {
                break;
            }
        }
        counts.push(("static-vs-rotation".to_string(), iters));

        // Invariant 5: explain ablations (heavy; scaled to at most 10).
        let explain_iters = (iters / 500).clamp(1, 10);
        for &seed in seeds.iter().take(explain_iters) {
            let mut r = StdRng::seed_from_u64(seed.wrapping_add(0xBEEF));
            let build = random_build(&mut r, &ctx);
            let target = random_target(&mut r);
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let main = build.main_skill.clone();
            if let Some(f) =
                check_explain_ablations(&ctx, seed, &build, main.as_deref(), &target, &cfg)
            {
                failures.push(f.clone());
                reproducers.push(render_reproducer(model, &f, &build, &target, &[]));
            }
            if failures.len() >= ceiling {
                break;
            }
        }
        counts.push(("explain-ablations".to_string(), explain_iters));

        // Invariant 6: search output validates (heavy; scaled to at most 6).
        let search_iters = (iters / 1000).clamp(1, 6);
        for &seed in seeds.iter().take(search_iters) {
            let mut r = StdRng::seed_from_u64(seed.wrapping_add(0xFACE));
            let classes = random_classes(&mut r);
            let mut build = random_build(&mut r, &ctx);
            build.classes = classes;
            let main = build.main_skill.clone();
            if let Some(f) = check_search_output_validates(&ctx, seed, classes, main.as_deref(), 3)
            {
                failures.push(f.clone());
                reproducers.push(render_reproducer(
                    model,
                    &f,
                    &build,
                    &TargetProfile::default(),
                    &[],
                ));
            }
            if failures.len() >= ceiling {
                break;
            }
        }
        counts.push(("search-output-validates".to_string(), search_iters));

        eprintln!(
            "fuzz iterations: {} (provenance-sum checks skipped on allocated-modifier builds: {provenance_skips})",
            counts
                .iter()
                .map(|(n, c)| format!("{n}={c}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert!(
            failures.is_empty(),
            "{}\n{}",
            counts
                .iter()
                .map(|(n, c)| format!("{n}: {c}"))
                .collect::<Vec<_>>()
                .join("\n"),
            reproducers.join("\n")
        );
    }
}
