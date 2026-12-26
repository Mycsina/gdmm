//! Centralized structural validation of [`Build`]s.
//!
//! [`BuildValidator`] checks a [`Build`] against the parsed model — class
//! trees, the item db, and devotion constellations — and returns structured
//! [`BuildViolation`] values instead of panicking. Search and the CLI can call
//! [`BuildValidator::validate`] on any [`Build`]; the method never panics,
//! never touches the raw game-data store, and never folds/evaluates stats.
//!
//! # Checks implemented
//!
//! - **Classes**: both masteries must be known (a parsed class id) and
//!   distinct.
//! - **Mastery**: each mastery bar is capped at [`MASTERY_CAP`] (50).
//! - **Skill points**: the sum of mastery + invested skill points must fit
//!   [`crate::charsheet::skill_points_total`] for the build's level.
//! - **Attributes**: the sum of invested attribute points must fit
//!   [`crate::charsheet::attribute_points_total`] for the build's level.
//! - **Skills**: every invested (`> 0`) skill path must be a known skill of a
//!   *selected* class, must respect its hard cap (`max_level`), and must meet
//!   its mastery prerequisite (`mastery_req`) in that class's bar. Zero-point
//!   entries are ignored (the search engine keeps them in the map).
//! - **Devotions**: supports either complete constellations or exact selected
//!   star paths, rejects mixing both representations, validates every path,
//!   rejects duplicates, enforces the devotion point budget, and checks
//!   affinity, Crossroads conflicts, and parsed star prerequisites.
//! - **Gear**: every equipped item path must resolve in the item db, be
//!   slot-compatible, and meet its standalone level requirement. Ring items
//!   ([`crate::items::fill_slots`]) may go into either ring slot; everything
//!   else must match its exact slot.
//! - **Handedness**: a two-handed main-hand weapon cannot share the loadout
//!   with an offhand item.
//! - **Addons**: prefix/suffix/augment/component paths must resolve; each addon
//!   may only be set on an equipped slot; augments/components must apply to
//!   the actual base-item subtype and meet their level requirement. A
//!   prefix/suffix must additionally be reachable for the equipped item:
//!   some `LootRandomizerTable` whose family matches the item's slot/type
//!   must list the affix as a leaf ([`crate::items::affix_reachable`]).
//! - **Main skill** (warning only): a configured `main_skill` that does not
//!   resolve to a known skill of a selected class would silently produce no
//!   DPS, so it is reported as [`ViolationCode::MainSkillUnresolved`].
//!
//! # Known gaps — deliberately not implemented
//!
//! These rules are real in Grim Dawn but are NOT validated here, either
//! because the parsed model cannot express them or because no reusable public
//! helper exists yet. They are documented rather than faked:
//!
//! - **Dual-wield / handedness beyond 2H+offhand**: the model has no reliable
//!   per-item handedness beyond the 2H flag, so only the two-handed
//!   main-hand + offhand conflict is checked.
//! - **Unicity**: the game forbids equipping the same unique item twice (and
//!   two identical rings). The parsed item records do not track unicity, so
//!   this is not checked.
//! - **Item attribute requirements**: strength, dexterity, and intelligence
//!   requirements depend on the fully folded character (attributes + mastery
//!   + devotions), which is out of scope for a purely structural validator.

use std::collections::HashMap;

use crate::build_spec::Build;
#[cfg(test)]
use crate::clear::ClearMeta;
use crate::devotions::{DevotionDb, DevotionRules, DevotionViolation};
use crate::items::{self, Item, ItemDb, Slot};
use crate::skills::ClassTree;

/// Hard per-mastery cap (Grim Dawn: 50 points per mastery bar).
pub const MASTERY_CAP: u16 = 50;

/// Maximum devotion points at endgame (VALIDATED: 55 from quests).
pub const DEVOTION_POINT_BUDGET: u32 = 55;

/// How badly a violated rule affects the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The build cannot be realized in the game: unknown record paths, missing
    /// prerequisites, or impossible slot assignments.
    Error,
    /// The build is playable but suboptimal or outside the model's guarantees
    /// (e.g. an unresolvable `main_skill` that would silently skip DPS).
    Warning,
}

/// Stable machine-readable identifier for a violated rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationCode {
    /// A mastery id in `classes` is not a parsed class.
    UnknownClass,
    /// Both `classes` entries are the same mastery.
    DuplicateClass,
    /// A mastery bar exceeds [`MASTERY_CAP`].
    MasteryOverCap,
    /// Declared point ceilings exceed the modeled maxima.
    InvalidPointBudgets,
    /// Mastery + skill points exceed the level's skill-point budget.
    SkillBudgetExceeded,
    /// Attribute points exceed the level's attribute budget.
    AttributeBudgetExceeded,
    /// An invested skill path is not a known skill in any parsed tree.
    UnknownSkill,
    /// An invested skill belongs to a class that is not selected.
    SkillFromUnselectedClass,
    /// An invested skill exceeds its hard cap (`max_level`).
    SkillOverHardCap,
    /// An invested skill's mastery prerequisite is unmet.
    SkillMasteryRequirement,
    /// Points are invested in more than one exclusive skill.
    MultipleExclusiveSkills,
    /// A prefix/suffix is attached to an item that cannot roll affixes
    /// (Common, Epic, Legendary, or Set).
    AffixOnFixedItem,
    /// A devotion path is not a known constellation.
    UnknownDevotion,
    /// A constellation is selected more than once.
    DuplicateDevotion,
    /// Devotion points exceed [`DEVOTION_POINT_BUDGET`].
    DevotionBudgetExceeded,
    /// A complete-constellation layout misses feeder support: a constellation
    /// requires more affinity than the allocated constellations grant
    /// (including its own granted affinity).
    DevotionAffinityUnmet,
    /// An exact devotion star lacks a selected path to its constellation root.
    DevotionStarPrerequisiteUnmet,
    /// Two Crossroads variants granting the same affinity color are selected.
    DevotionCrossroadsConflict,
    /// A build mixes complete constellations with exact selected stars.
    MixedDevotionSelection,
    /// An equipped item path does not resolve in the item db.
    UnknownItem,
    /// An equipped base item is not player-usable: the player can never
    /// legitimately obtain it (actor equipment with no loot-bearing
    /// reference — e.g. `records/creatures/npcs/npcgear/*` appearance
    /// pieces).
    NonPlayerItem,
    /// An item is equipped in a slot it does not fill.
    ItemSlotMismatch,
    /// An equipped base item requires a higher character level.
    BaseItemLevelRequirement,
    /// A two-handed main-hand weapon shares the loadout with an offhand.
    TwoHandWithOffhand,
    /// A prefix/suffix path does not resolve.
    UnknownAffix,
    /// An augment/component path does not resolve.
    UnknownAddon,
    /// An addon is set on a slot with no base item equipped.
    AddonOnEmptySlot,
    /// An augment/component cannot be applied to the actual equipped item.
    AddonSlotInapplicable,
    /// An augment/component requires a higher character level.
    AddonLevelRequirement,
    /// A prefix/suffix requires a higher character level.
    AffixLevelRequirement,
    /// A prefix/suffix cannot be rolled on the equipped base item: no
    /// `LootRandomizerTable` whose family matches the item's slot/type
    /// reaches this affix leaf.
    AffixInapplicable,
    /// An Ascended bonus is missing, placed in prefix/suffix, or attached to
    /// a base item it cannot roll on. The
    /// ascending tables encode the tier: mastery affixes from the
    /// "Rare / Epic / Legendary" tables roll on that item group, the
    /// "Common" tables only on common/magical items, and the shared
    /// offense/defense tables on either group.
    AscendedAffixInapplicable,
    /// A selected relic completion bonus is not a parsed completion leaf.
    UnknownRelicBonus,
    /// A relic completion bonus is selected without an equipped relic.
    RelicBonusWithoutRelic,
    /// The selected completion bonus is not reachable from this relic's table.
    RelicBonusInapplicable,
    /// `main_skill` does not resolve to a known skill of a selected class.
    MainSkillUnresolved,
    /// The build spec declares a secondary weapon set, which the model does
    /// not represent ( stance: weapon swap is unsupported — the 14-slot
    /// model is one active set). Reported as a warning so a spec with a
    /// secondary set is still evaluated with the primary set.
    WeaponSwapUnsupported,
}

/// One structured rule violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildViolation {
    pub severity: Severity,
    pub code: ViolationCode,
    pub message: String,
}

impl std::fmt::Display for BuildViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{:?}] {:?}: {}", self.severity, self.code, self.message)
    }
}

/// Structural validator over the parsed model.
///
/// Construct once with the same `trees`/`items`/`constellations` the
/// evaluator uses, then call [`validate`](BuildValidator::validate) on any
/// [`Build`]. All lookup tables are built up front so validation is a set of
/// cheap map lookups with no evaluator and no panics.
pub struct BuildValidator<'a> {
    trees: &'a [ClassTree],
    items: &'a ItemDb,
    /// Shared final-layout devotion rules: the same legality source the
    /// search uses, so a search result can never be rejected by the
    /// validator. Covers the point budget, affinity requirements met by the
    /// allocated constellations' granted affinity (including each
    /// constellation's own — the official completed-constellation
    /// self-support rule), and one Crossroads variant per color.
    devotion_rules: DevotionRules<'a>,
    devotion_db: Option<&'a DevotionDb>,
    /// All devotion star skill paths belonging to a parsed constellation.
    devotion_stars: std::collections::HashSet<&'a str>,
    /// class id -> tree index
    class_index: HashMap<u8, usize>,
    /// skill path -> (tree index, skill index). Mastery/training records are
    /// intentionally excluded: investing points in them via `skills.points` is
    /// meaningless (the model only reads `build.mastery`) and is flagged as an
    /// unknown skill.
    skill_index: HashMap<String, (usize, usize)>,
}

impl<'a> BuildValidator<'a> {
    /// Construct a validator with the parsed devotion graph and affinity rules.
    pub fn from_devotion_db(
        trees: &'a [ClassTree],
        items: &'a ItemDb,
        devotions: &'a DevotionDb,
    ) -> Self {
        let rules = DevotionRules::new(
            &devotions.constellations,
            &devotions.affinity,
            &devotions.names,
        );
        let mut validator = Self::new(trees, items, rules);
        validator.devotion_db = Some(devotions);
        validator
    }

    /// Construct from layout rules alone. Use `from_devotion_db` when the
    /// parsed database is available so exact-star validation has its graph.
    pub fn new(
        trees: &'a [ClassTree],
        items: &'a ItemDb,
        devotion_rules: DevotionRules<'a>,
    ) -> Self {
        let mut class_index = HashMap::new();
        let mut skill_index = HashMap::new();
        for (ti, tree) in trees.iter().enumerate() {
            class_index.insert(tree.id, ti);
            for (si, skill) in tree.skills.iter().enumerate() {
                skill_index.insert(skill.path.clone(), (ti, si));
            }
        }
        let devotion_stars = devotion_rules
            .constellations
            .values()
            .flat_map(|stars| stars.iter().map(String::as_str))
            .collect();
        Self {
            trees,
            items,
            devotion_rules,
            devotion_db: None,
            devotion_stars,
            class_index,
            skill_index,
        }
    }

    /// Validate every domain and return all violations in a stable order
    /// (classes, mastery, skills, attributes, devotions, gear, addons,
    /// main skill). Never panics.
    pub fn validate(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        if let Some(budgets) = build.point_budgets
            && let Err(message) = budgets.validate_for_level(build.level)
        {
            out.push(violation(
                Severity::Error,
                ViolationCode::InvalidPointBudgets,
                message,
            ));
        }
        out.extend(self.validate_classes(build));
        out.extend(self.validate_mastery(build));
        out.extend(self.validate_skills(build));
        out.extend(self.validate_attributes(build));
        out.extend(self.validate_devotions(build));
        out.extend(self.validate_gear(build));
        out.extend(self.validate_addons(build));
        out.extend(self.validate_main_skill(build));
        out
    }

    /// True iff the build has no [`Severity::Error`] violations.
    pub fn is_valid(&self, build: &Build) -> bool {
        self.validate(build)
            .iter()
            .all(|v| v.severity != Severity::Error)
    }

    /// True iff the build has no violations at all (including warnings).
    pub fn is_clean(&self, build: &Build) -> bool {
        self.validate(build).is_empty()
    }

    /// Class rules: 0, 1, or 2 known distinct masteries in canonical order
    /// (`[0, 0]`, `[a, 0]`, or `[a, b]` with `a != b`). When a synthetic test
    /// fixture defines a class with id `0`, treat `0` as a real class id
    /// rather than an unchosen slot.
    pub fn validate_classes(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        let zero_is_empty = !self.class_index.contains_key(&0);
        if zero_is_empty && build.classes[0] == 0 && build.classes[1] != 0 {
            out.push(violation(
                Severity::Error,
                ViolationCode::UnknownClass,
                format!(
                    "single mastery {} must be placed in slot 1 (got {:?})",
                    build.classes[1], build.classes
                ),
            ));
        } else if (!zero_is_empty || build.classes[0] != 0) && build.classes[0] == build.classes[1]
        {
            out.push(violation(
                Severity::Error,
                ViolationCode::DuplicateClass,
                format!(
                    "classes {} and {} are the same mastery; pick distinct masteries",
                    build.classes[0], build.classes[1]
                ),
            ));
        }
        let known: Vec<u8> = self.trees.iter().map(|t| t.id).collect();
        for &class in &build.classes {
            if (!zero_is_empty || class != 0) && !self.class_index.contains_key(&class) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownClass,
                    format!("class {class} is not a known mastery (parsed class ids: {known:?})"),
                ));
            }
        }
        out
    }

    /// Mastery bars must stay at or below [`MASTERY_CAP`] and cannot have points
    /// in an unchosen mastery slot (`classes[i] == 0`).
    pub fn validate_mastery(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        let zero_is_empty = !self.class_index.contains_key(&0);
        for (i, &pts) in build.mastery.iter().enumerate() {
            if zero_is_empty && build.classes[i] == 0 && pts > 0 {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::MasteryOverCap,
                    format!(
                        "mastery {} has {pts} points without a chosen mastery",
                        i + 1
                    ),
                ));
            } else if pts > MASTERY_CAP {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::MasteryOverCap,
                    format!(
                        "mastery {} has {pts} points, above the {MASTERY_CAP}-point cap",
                        i + 1
                    ),
                ));
            }
        }
        out
    }

    /// Skill point budget, hard caps, class membership, and mastery
    /// prerequisites for every invested skill.
    pub fn validate_skills(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();

        let budget = build.resolved_point_budgets().skills;
        let spent: u32 = build.mastery.iter().map(|&m| u32::from(m)).sum::<u32>()
            + build
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        if spent > budget {
            out.push(violation(
                Severity::Error,
                ViolationCode::SkillBudgetExceeded,
                format!(
                    "build spends {spent} mastery + skill points, above the {budget}-point \
                     budget at level {}",
                    build.level
                ),
            ));
        }

        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(&(ti, si)) = self.skill_index.get(path) else {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownSkill,
                    format!(
                        "skill {path:?} ({pts} pts) is not a known skill in any parsed class tree"
                    ),
                ));
                continue;
            };
            let tree = &self.trees[ti];
            let skill = &tree.skills[si];
            let Some(ci) = build.classes.iter().position(|&c| c == tree.id) else {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::SkillFromUnselectedClass,
                    format!(
                        "skill {} ({pts} pts) belongs to {} (class {}), which is not a selected \
                         mastery",
                        skill.name, tree.name, tree.id
                    ),
                ));
                continue;
            };
            if pts > skill.max_level {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::SkillOverHardCap,
                    format!(
                        "skill {} ({pts} pts) exceeds its hard cap of {}",
                        skill.name, skill.max_level
                    ),
                ));
            }
            let req = u16::from(skill.mastery_req);
            if build.mastery[ci] < req {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::SkillMasteryRequirement,
                    format!(
                        "skill {} ({pts} pts) requires {req} {} points, but the build has {}",
                        skill.name, tree.name, build.mastery[ci]
                    ),
                ));
            }
        }
        // Exclusive skills are mutually exclusive: the game lets only one be
        // active at a time, and points in a second exclusive are unplayable.
        let mut exclusives = 0u16;
        for (ti, tree) in self.trees.iter().enumerate() {
            for (si, skill) in tree.skills.iter().enumerate() {
                if skill.exclusive
                    && build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
                    && build.classes.contains(&tree.id)
                    && self.skill_index.get(&skill.path) == Some(&(ti, si))
                {
                    exclusives += 1;
                }
            }
        }
        if exclusives > 1 {
            out.push(violation(
                Severity::Error,
                ViolationCode::MultipleExclusiveSkills,
                format!(
                    "build invests in {exclusives} exclusive skills; only one may be learned \
                     (the others' buffs cannot be active)"
                ),
            ));
        }
        out
    }

    /// Invested attribute points must fit the level's attribute budget.
    pub fn validate_attributes(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        let budget = build.resolved_point_budgets().attributes;
        let spent: u32 = build.attributes.iter().map(|&a| u32::from(a)).sum();
        if spent > budget {
            out.push(violation(
                Severity::Error,
                ViolationCode::AttributeBudgetExceeded,
                format!(
                    "build invests {spent} attribute points (phys/cunning/spirit {:?}), above the \
                     {budget}-point budget at level {}",
                    build.attributes, build.level
                ),
            ));
        }
        out
    }

    /// Devotions: either complete constellations or exact selected stars, with
    /// no duplicates, only known paths, and a point cost within budget.
    /// Complete-constellation layouts must additionally be legal in isolation
    /// (affinity requirements met by the allocated constellations' granted
    /// affinity — including each constellation's own, the official
    /// completed-constellation self-support rule — and one Crossroads variant
    /// per color), matching the final-layout semantics the search produces.
    /// Exact-star selections additionally require a selected path to a root
    /// where the constellation has a parsed prerequisite graph.
    pub fn validate_devotions(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        if !build.devotions.constellations.is_empty() && !build.devotions.stars.is_empty() {
            out.push(violation(
                Severity::Error,
                ViolationCode::MixedDevotionSelection,
                "devotions cannot mix complete constellations with exact selected stars"
                    .to_string(),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        let mut star_cost: u32 = 0;
        for path in &build.devotions.constellations {
            if !seen.insert(path.as_str()) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::DuplicateDevotion,
                    format!("devotion {path:?} is selected more than once"),
                ));
            }
            match self.devotion_rules.constellations.get(path) {
                Some(stars) => star_cost += stars.len() as u32,
                None => out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownDevotion,
                    format!("devotion {path:?} is not a known constellation"),
                )),
            }
        }
        for path in &build.devotions.stars {
            if !seen.insert(path.as_str()) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::DuplicateDevotion,
                    format!("devotion star {path:?} is selected more than once"),
                ));
            }
            if self.devotion_stars.contains(path.as_str()) {
                star_cost += 1;
            } else {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownDevotion,
                    format!("devotion star {path:?} is not a known constellation star"),
                ));
            }
        }
        let cost = if !build.devotions.stars.is_empty() {
            // Exact star selections are authoritative: each known star costs
            // one point. Do not let stale/imported metadata under-report the
            // actual selection and bypass the budget.
            star_cost
        } else {
            build.devotions.points_spent.max(star_cost)
        };
        let budget = build
            .resolved_point_budgets()
            .devotions
            .min(self.devotion_rules.budget);
        if cost > budget {
            out.push(violation(
                Severity::Error,
                ViolationCode::DevotionBudgetExceeded,
                format!("devotions cost {cost} points, above the {budget}-point budget"),
            ));
        }
        let mut rules = self.devotion_rules;
        rules.budget = budget;
        let mut rule_violations = if build.devotions.stars.is_empty() {
            rules.violations(&build.devotions.constellations)
        } else {
            rules.violations_for_stars(&build.devotions.stars)
        };
        if let Some(db) = self.devotion_db {
            rule_violations.extend(rules.validate_star_prerequisites(db, &build.devotions.stars));
        }
        for v in rule_violations {
            out.push(match v {
                DevotionViolation::Unknown(path) => violation(
                    Severity::Error,
                    ViolationCode::UnknownDevotion,
                    format!("devotion {path:?} is not a known constellation"),
                ),
                DevotionViolation::Duplicate(path) => violation(
                    Severity::Error,
                    ViolationCode::DuplicateDevotion,
                    format!("devotion {path:?} is selected more than once"),
                ),
                DevotionViolation::BudgetExceeded(cost, budget) => violation(
                    Severity::Error,
                    ViolationCode::DevotionBudgetExceeded,
                    format!("devotions cost {cost} points, above the {budget}-point budget"),
                ),
                DevotionViolation::AffinityUnmet(path, color, req, pool) => {
                    violation(
                        Severity::Error,
                        ViolationCode::DevotionAffinityUnmet,
                        format!(
                            "devotion {path:?} requires {req} {} affinity but the layout \
                             grants only {pool} (a completed constellation supports its own \
                             affinity)",
                            crate::devotions::AFFINITY_NAMES[color]
                        ),
                    )
                }
                DevotionViolation::StarPrerequisiteUnmet {
                    constellation,
                    star,
                    required_any_of,
                } => violation(
                    Severity::Error,
                    ViolationCode::DevotionStarPrerequisiteUnmet,
                    format!(
                        "devotion star {star:?} in {constellation:?} requires a path through +                         at least one of {required_any_of:?} to a selected root"
                    ),
                ),
                DevotionViolation::CrossroadsColorConflict(a, b, color) => {
                    violation(
                        Severity::Error,
                        ViolationCode::DevotionCrossroadsConflict,
                        format!(
                            "Crossroads variants {a:?} and {b:?} both grant {} affinity; one \
                             variant per color is allowed",
                            crate::devotions::AFFINITY_NAMES[color]
                        ),
                    )
                }
            });
        }
        out
    }

    /// Gear: item path existence, slot compatibility (rings fit either ring
    /// slot), base-item level requirements, and the two-handed main-hand +
    /// offhand conflict.
    pub fn validate_gear(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        for (slot, path) in &build.gear.items {
            let Some(&id) = self.items.by_path.get(path) else {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownItem,
                    format!(
                        "item {path:?} equipped in {} is not a known gear record",
                        slot.name()
                    ),
                ));
                continue;
            };
            let Some(item) = self.items.items.get(id as usize) else {
                // Defensive: `by_path` must index into `items`; never panic.
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownItem,
                    format!(
                        "item {path:?} in {} resolved to an out-of-range record id {id}",
                        slot.name()
                    ),
                ));
                continue;
            };
            if !items::item_fills_slot(item, *slot) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::ItemSlotMismatch,
                    format!(
                        "item {} ({}) cannot be equipped in {} (it fills {:?})",
                        item.name,
                        item.path,
                        slot.name(),
                        item.slot
                    ),
                ));
            }
            if item.reqs[0] > build.level {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::BaseItemLevelRequirement,
                    format!(
                        "item {} requires level {}, but the build is level {}",
                        item.path, item.reqs[0], build.level
                    ),
                ));
            }
            // Actor equipment with no loot-bearing reference is not a
            // player item. The record resolves (imports diagnose), but an
            // ordinary player build may not wear it.
            if !self.items.is_player_usable(path) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::NonPlayerItem,
                    format!(
                        "item {} ({path:?}) equipped in {} is not player-usable: it is actor/\
                         internal equipment the player can never legitimately obtain",
                        item.name,
                        slot.name()
                    ),
                ));
            }
        }
        if !items::loadout_legal_with_grant(self.items, &build.gear.items, |kind| {
            build.skills.points.iter().any(|(path, &rank)| {
                rank > 0
                    && self
                        .items
                        .grants
                        .dual_wield_skills
                        .get(path)
                        .is_some_and(|grant| match kind {
                            items::OneHandWeaponKind::Melee => grant.melee,
                            items::OneHandWeaponKind::Ranged => grant.ranged,
                        })
                    && self.skill_index.get(path).is_some_and(|&(ti, si)| {
                        let tree = &self.trees[ti];
                        let skill = &tree.skills[si];
                        rank <= skill.max_level
                            && build.classes.iter().enumerate().any(|(ci, &id)| {
                                id == tree.id && build.mastery[ci] >= u16::from(skill.mastery_req)
                            })
                    })
            })
        }) {
            out.push(violation(
                Severity::Error,
                ViolationCode::TwoHandWithOffhand,
                "main-hand/offhand combination lacks the matching dual-wield grant or mixes incompatible weapon families".to_string(),
            ));
        }
        out
    }

    /// Addons (prefix/suffix/augment/component): path existence, equipped-slot
    /// presence, actual base-item applicability, and level requirements.
    pub fn validate_addons(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        // Common, Magical, and Rare (incl. monster infrequent) items roll
        // affixes — a common base with affixes is the game's "magic" item
        // (verified against real saves and the acceptance fixture). Epics,
        // Legendaries, and Set pieces are fixed.
        for slot in crate::items::SLOTS {
            let Some(base_path) = build.gear.items.get(slot) else {
                continue;
            };
            let Some(item) = self
                .items
                .by_path
                .get(base_path)
                .and_then(|&id| self.items.items.get(id as usize))
            else {
                continue;
            };
            let eligible = matches!(
                item.classification,
                crate::items::Classification::Common
                    | crate::items::Classification::Magical
                    | crate::items::Classification::Rare
            );
            if !eligible {
                for (kind, map) in [
                    ("prefix", &build.gear.prefix),
                    ("suffix", &build.gear.suffix),
                ] {
                    if map.contains_key(slot) {
                        out.push(violation(
                            Severity::Error,
                            ViolationCode::AffixOnFixedItem,
                            format!(
                                "{} {} ({:?}) cannot carry a {kind}: only Common, Magical, and Rare items roll affixes",
                                slot.name(),
                                item.name,
                                item.classification
                            ),
                        ));
                    }
                }
            }
        }
        self.check_affix_list(
            &mut out,
            build.level,
            "prefix",
            &build.gear.prefix,
            &self.items.prefixes,
        );
        self.check_affix_list(
            &mut out,
            build.level,
            "suffix",
            &build.gear.suffix,
            &self.items.suffixes,
        );
        self.check_ascended_affixes(&mut out, build);
        self.check_affix_reachability(&mut out, build);
        self.check_addon_list(
            &mut out,
            "augment",
            &build.gear.augment,
            &self.items.augments,
        );
        self.check_addon_list(
            &mut out,
            "component",
            &build.gear.component,
            &self.items.components,
        );
        self.check_socketed_addons(
            &mut out,
            build,
            "augment",
            &build.gear.augment,
            &self.items.augments,
        );
        self.check_socketed_addons(
            &mut out,
            build,
            "component",
            &build.gear.component,
            &self.items.components,
        );

        if let Some(path) = build.gear.relic_bonus.as_deref() {
            let bonus = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path);
            if bonus.is_none() {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownRelicBonus,
                    format!("relic completion bonus {path:?} is not a known bonus leaf"),
                ));
            }
            let relic = build
                .gear
                .items
                .get(&Slot::Relic)
                .and_then(|base_path| self.items.by_path.get(base_path))
                .and_then(|&id| self.items.items.get(id as usize));
            match relic {
                None => out.push(violation(
                    Severity::Error,
                    ViolationCode::RelicBonusWithoutRelic,
                    format!(
                        "relic completion bonus {path:?} is selected without an equipped relic"
                    ),
                )),
                Some(base)
                    if bonus.is_some()
                        && !items::relic_bonus_matches_item(self.items, path, base) =>
                {
                    out.push(violation(
                        Severity::Error,
                        ViolationCode::RelicBonusInapplicable,
                        format!(
                            "relic completion bonus {path:?} is not reachable from {} ({})",
                            base.name, base.path
                        ),
                    ));
                }
                Some(_) => {}
            }
            if let Some(bonus) = bonus
                && bonus.reqs[0] > build.level
            {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AddonLevelRequirement,
                    format!(
                        "relic completion bonus {} requires level {}, but the build is level {}",
                        bonus.path, bonus.reqs[0], build.level
                    ),
                ));
            }
        }

        for (label, map) in [
            ("prefix", &build.gear.prefix),
            ("suffix", &build.gear.suffix),
            ("ascended", &build.gear.ascended),
            ("augment", &build.gear.augment),
            ("component", &build.gear.component),
        ] {
            for (slot, path) in map {
                if path.is_empty() {
                    continue;
                }
                if !build.gear.items.contains_key(slot) {
                    out.push(violation(
                        Severity::Error,
                        ViolationCode::AddonOnEmptySlot,
                        format!(
                            "{label} {path:?} is set on {}, which has no base item equipped",
                            slot.name()
                        ),
                    ));
                }
            }
        }
        out
    }

    fn check_socketed_addons(
        &self,
        out: &mut Vec<BuildViolation>,
        build: &Build,
        label: &str,
        selections: &HashMap<Slot, String>,
        addons: &[Item],
    ) {
        for (slot, path) in selections {
            if path.is_empty() {
                continue;
            }
            let Some(addon) = addons.iter().find(|a| a.path == *path) else {
                continue; // UnknownAddon is emitted by check_addon_list.
            };
            let Some(base_path) = build.gear.items.get(slot) else {
                continue; // AddonOnEmptySlot is emitted below.
            };
            let Some(base) = self
                .items
                .by_path
                .get(base_path)
                .and_then(|&id| self.items.items.get(id as usize))
            else {
                continue; // UnknownItem is emitted by validate_gear.
            };
            if !items::addon_matches_item(addon, base) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AddonSlotInapplicable,
                    format!(
                        "{label} {} cannot be applied to {} ({}) in {}",
                        addon.path,
                        base.name,
                        base.type_name,
                        slot.name()
                    ),
                ));
            }
            if addon.reqs[0] > build.level {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AddonLevelRequirement,
                    format!(
                        "{label} {} requires level {}, but the build is level {}",
                        addon.path, addon.reqs[0], build.level
                    ),
                ));
            }
        }
    }

    /// A configured `main_skill` that cannot be resolved to a known skill of a
    /// selected class would silently produce no DPS. Reported as a warning:
    /// the build still evaluates, just without a main-skill DPS number.
    pub fn validate_main_skill(&self, build: &Build) -> Vec<BuildViolation> {
        let mut out = Vec::new();
        let Some(ms) = build.main_skill.as_deref() else {
            return out;
        };
        let known = self.skill_index.get(ms).map(|&(ti, si)| {
            let tree = &self.trees[ti];
            (tree.id, tree.skills[si].name.as_str())
        });
        let ok = known
            .map(|(class_id, _)| build.classes.contains(&class_id))
            .unwrap_or(false);
        if !ok {
            out.push(violation(
                Severity::Warning,
                ViolationCode::MainSkillUnresolved,
                format!(
                    "main_skill {ms:?} does not resolve to a known skill of a selected class \
                     ({:?}); no main-skill DPS will be computed",
                    build.classes
                ),
            ));
        }
        out
    }

    /// Weapon-swap stance: the 14-slot model represents one active
    /// weapon set; the game's secondary set is NOT modeled. A spec that
    /// declares a secondary set (`"weapon_swap": "dual"` or a
    /// `"secondary_gear"` block) is evaluated with the primary set only and
    /// flagged here so the omission is never silent.
    pub fn validate_weapon_swap(&self, secondary_set_present: bool) -> Vec<BuildViolation> {
        if !secondary_set_present {
            return Vec::new();
        }
        vec![violation(
            Severity::Warning,
            ViolationCode::WeaponSwapUnsupported,
            "the spec declares a secondary weapon set, which the model does not model \
             (weapon swap is unsupported); the build is evaluated with the primary \
             weapon set only"
                .to_string(),
        )]
    }

    /// Ascended bonuses are a dedicated third-affix layer. Their ascending
    /// table determines the eligible item family and slot.
    fn check_ascended_affixes(&self, out: &mut Vec<BuildViolation>, build: &Build) {
        for (label, selections) in [
            ("prefix", &build.gear.prefix),
            ("suffix", &build.gear.suffix),
        ] {
            for (slot, path) in selections {
                if items::affix_ascended_tier(self.items, path).is_some() {
                    out.push(violation(
                        Severity::Error,
                        ViolationCode::AscendedAffixInapplicable,
                        format!(
                            "Ascended bonus {path} is stored as {label} in {}; use the \
                             dedicated ascended field",
                            slot.name(),
                        ),
                    ));
                }
            }
        }
        for (slot, path) in &build.gear.ascended {
            if path.is_empty() {
                continue;
            }
            let tier = items::affix_ascended_tier(self.items, path);
            let affix = self.items.prefixes.iter().find(|item| item.path == *path);
            if tier.is_none() || affix.is_none() {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AscendedAffixInapplicable,
                    format!("unknown Ascended bonus record {path:?}"),
                ));
                continue;
            }
            let Some(base) = build
                .gear
                .items
                .get(slot)
                .and_then(|base_path| self.items.by_path.get(base_path))
                .and_then(|&id| self.items.items.get(id as usize))
            else {
                continue; // UnknownItem / AddonOnEmptySlot fire elsewhere.
            };
            if !items::ascended_affix_allowed_on(self.items, path, base) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AscendedAffixInapplicable,
                    format!(
                        "Ascended bonus {path} from the {} pool cannot roll on {} ({:?}) in {}",
                        tier.expect("checked above").label(),
                        base.name,
                        base.classification,
                        slot.name(),
                    ),
                ));
            }
            if affix.expect("checked above").reqs[0] > build.level {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AffixLevelRequirement,
                    format!(
                        "Ascended bonus {} requires level {}, but the build is level {}",
                        path,
                        affix.expect("checked above").reqs[0],
                        build.level
                    ),
                ));
            }
        }
    }

    fn check_affix_list(
        &self,
        out: &mut Vec<BuildViolation>,
        build_level: u32,
        label: &str,
        paths: &HashMap<Slot, String>,
        db: &[Item],
    ) {
        for path in paths.values() {
            if path.is_empty() {
                continue;
            }
            let Some(affix) = db.iter().find(|a| a.path == *path) else {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownAffix,
                    format!("{label} {path:?} is not a known affix record"),
                ));
                continue;
            };
            if affix.reqs[0] > build_level {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::AffixLevelRequirement,
                    format!(
                        "{label} {} requires level {}, but the build is level {}",
                        affix.path, affix.reqs[0], build_level
                    ),
                ));
            }
        }
    }

    /// Validate the slot/type family against current loot tables or the
    /// authored family of a supported legacy suffix.
    fn check_affix_reachability(&self, out: &mut Vec<BuildViolation>, build: &Build) {
        for (label, is_prefix, selections, db) in [
            ("prefix", true, &build.gear.prefix, &self.items.prefixes),
            ("suffix", false, &build.gear.suffix, &self.items.suffixes),
        ] {
            for (slot, path) in selections {
                if path.is_empty() {
                    continue;
                }
                if !db.iter().any(|a| a.path == *path) {
                    continue; // UnknownAffix is emitted by check_affix_list.
                }
                let Some(base_path) = build.gear.items.get(slot) else {
                    continue; // AddonOnEmptySlot is emitted below.
                };
                let Some(base) = self
                    .items
                    .by_path
                    .get(base_path)
                    .and_then(|&id| self.items.items.get(id as usize))
                else {
                    continue; // UnknownItem is emitted by validate_gear.
                };
                if !items::affix_equip_compatible(self.items, path, is_prefix, base) {
                    out.push(violation(
                        Severity::Error,
                        ViolationCode::AffixInapplicable,
                        format!(
                            "{label} {} is incompatible with {} ({}) in {}",
                            path,
                            base.name,
                            base.type_name,
                            slot.name()
                        ),
                    ));
                }
            }
        }
    }

    fn check_addon_list(
        &self,
        out: &mut Vec<BuildViolation>,
        label: &str,
        paths: &HashMap<Slot, String>,
        db: &[Item],
    ) {
        for path in paths.values() {
            if path.is_empty() {
                continue;
            }
            if !db.iter().any(|a| a.path == *path) {
                out.push(violation(
                    Severity::Error,
                    ViolationCode::UnknownAddon,
                    format!("{label} {path:?} is not a known record"),
                ));
            }
        }
    }
}

fn violation(severity: Severity, code: ViolationCode, message: String) -> BuildViolation {
    BuildViolation {
        severity,
        code,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_spec::Build;
    use crate::items::Classification;
    use crate::skills::{ClassTree, Skill};

    fn skill(path: &str, max_level: u8, mastery_req: u8) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: "Skill_Active".to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req,
            max_level,
            ultimate: max_level,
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
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            pet_bonuses: vec![],
            damage_payload_levels: vec![],
            is_charge_skill: false,
        }
    }

    fn tree(id: u8, name: &str, skills: Vec<Skill>) -> ClassTree {
        ClassTree {
            id,
            name: name.to_string(),
            mastery: skill("", 50, 0),
            skills,
        }
    }

    fn gear_item(path: &str, slot: Slot, two_hand: bool) -> Item {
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
            two_hand,
        }
    }

    fn addon(path: &str, flags: Vec<(&str, bool)>) -> Item {
        let mut it = gear_item(path, Slot::Amulet, false);
        it.augment_slots = flags.into_iter().map(|(f, b)| (f.to_string(), b)).collect();
        it
    }

    fn base_trees() -> Vec<ClassTree> {
        vec![
            tree(
                1,
                "Soldier",
                vec![skill("soldier/a", 16, 10), skill("soldier/b", 22, 0)],
            ),
            tree(2, "Demo", vec![skill("demo/a", 26, 15)]),
            tree(3, "Arcanist", vec![skill("arc/a", 12, 5)]),
        ]
    }

    fn base_db() -> ItemDb {
        let items = vec![
            gear_item("head-a", Slot::Head, false),
            gear_item("ring-a", Slot::Ring1, false),
            gear_item("ring-b", Slot::Ring1, false),
            gear_item("sword", Slot::MainHand, false),
            gear_item("bigsword", Slot::MainHand, true),
            gear_item("shield", Slot::OffHand, false),
        ];
        let mut db = ItemDb {
            items,
            by_path: HashMap::new(),
            augments: vec![addon("aug-head", vec![("head", true)])],
            components: vec![addon("comp-head", vec![("head", true)])],
            prefixes: vec![gear_item("prefix-foo", Slot::Amulet, false)],
            suffixes: vec![gear_item("suffix-bar", Slot::Amulet, false)],
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: crate::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        for it in &db.items {
            db.by_path.insert(it.path.clone(), it.id);
        }
        db
    }

    fn base_constellations() -> HashMap<String, Vec<String>> {
        HashMap::from([
            (
                "records/devo_a".to_string(),
                vec![
                    "star/a1".to_string(),
                    "star/a2".to_string(),
                    "star/a3".to_string(),
                ],
            ),
            (
                "records/devo_b".to_string(),
                vec!["star/b1".to_string(), "star/b2".to_string()],
            ),
        ])
    }

    fn validator<'a>(
        trees: &'a [ClassTree],
        db: &'a ItemDb,
        constellations: &'a HashMap<String, Vec<String>>,
    ) -> BuildValidator<'a> {
        let affinity = Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new()));
        let names = Box::leak(Box::new(HashMap::<String, String>::new()));
        let rules = crate::devotions::DevotionRules::new(constellations, affinity, names);
        BuildValidator::new(trees, db, rules)
    }

    fn validator_with_rules<'a>(
        trees: &'a [ClassTree],
        db: &'a ItemDb,
        constellations: &'a HashMap<String, Vec<String>>,
        affinity: &'a HashMap<String, [(f32, f32); 5]>,
        names: &'a HashMap<String, String>,
    ) -> BuildValidator<'a> {
        let rules = crate::devotions::DevotionRules::new(constellations, affinity, names);
        BuildValidator::new(trees, db, rules)
    }

    /// A fully legal level-100 build. Ring items are distinct; the sword is
    /// one-handed so no offhand conflict; devotions are empty.
    fn clean_build() -> Build {
        let mut b = Build {
            level: 100,
            classes: [1, 2],
            mastery: [40, 40],
            attributes: [20, 10, 10],
            ..Default::default()
        };
        b.skills.points.insert("soldier/b".to_string(), 10);
        b.skills.points.insert("demo/a".to_string(), 20);
        b.gear.items.insert(Slot::Head, "head-a".to_string());
        b.gear.items.insert(Slot::Ring1, "ring-a".to_string());
        b.gear.items.insert(Slot::Ring2, "ring-b".to_string());
        b.gear.items.insert(Slot::MainHand, "sword".to_string());
        b.gear.augment.insert(Slot::Head, "aug-head".to_string());
        b.gear.component.insert(Slot::Head, "comp-head".to_string());
        b
    }

    fn codes(build: &Build, val: &BuildValidator) -> Vec<ViolationCode> {
        val.validate(build).iter().map(|v| v.code).collect()
    }

    #[test]
    fn clean_build_has_no_violations() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let b = clean_build();
        assert!(val.validate(&b).is_empty(), "{:?}", val.validate(&b));
        assert!(val.is_valid(&b));
        assert!(val.is_clean(&b));
    }

    #[test]
    fn character_budgets_limit_spending_and_allow_redistribution() {
        use crate::build_spec::PointBudgets;
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut build = clean_build();
        build.point_budgets = Some(PointBudgets {
            skills: 110,
            attributes: 40,
            devotions: 5,
        });
        assert!(!codes(&build, &val).contains(&ViolationCode::SkillBudgetExceeded));
        assert!(!codes(&build, &val).contains(&ViolationCode::AttributeBudgetExceeded));
        build.mastery[0] += 1;
        build.attributes[0] += 1;
        assert!(codes(&build, &val).contains(&ViolationCode::SkillBudgetExceeded));
        assert!(codes(&build, &val).contains(&ViolationCode::AttributeBudgetExceeded));
        build.mastery[1] -= 1;
        build.attributes[1] -= 1;
        assert!(!codes(&build, &val).contains(&ViolationCode::SkillBudgetExceeded));
        assert!(!codes(&build, &val).contains(&ViolationCode::AttributeBudgetExceeded));
    }

    #[test]
    fn invalid_declared_ceilings_fail_even_without_overspending() {
        use crate::build_spec::PointBudgets;
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut build = clean_build();
        let maximum = PointBudgets::maximum(build.level);
        for invalid in [
            PointBudgets {
                skills: maximum.skills + 1,
                ..maximum
            },
            PointBudgets {
                attributes: maximum.attributes + 1,
                ..maximum
            },
            PointBudgets {
                devotions: maximum.devotions + 1,
                ..maximum
            },
        ] {
            build.point_budgets = Some(invalid);
            assert!(codes(&build, &val).contains(&ViolationCode::InvalidPointBudgets));
        }
        build.point_budgets = Some(PointBudgets {
            skills: 0,
            attributes: 0,
            devotions: 0,
        });
        assert!(!codes(&build, &val).contains(&ViolationCode::InvalidPointBudgets));
        assert!(codes(&build, &val).contains(&ViolationCode::SkillBudgetExceeded));
        assert!(codes(&build, &val).contains(&ViolationCode::AttributeBudgetExceeded));
    }

    #[test]
    fn devotion_limits_count_actual_selections_and_tighter_rules() {
        use crate::build_spec::PointBudgets;
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut build = clean_build();
        build.point_budgets = Some(PointBudgets {
            skills: 110,
            attributes: 40,
            devotions: 2,
        });
        build
            .devotions
            .constellations
            .push("records/devo_a".to_string());
        build.devotions.points_spent = 1;
        assert!(codes(&build, &val).contains(&ViolationCode::DevotionBudgetExceeded));
        build.devotions.constellations.clear();
        build.devotions.stars = vec!["star/a1".into(), "star/a2".into(), "star/a3".into()];
        assert!(codes(&build, &val).contains(&ViolationCode::DevotionBudgetExceeded));
        build.point_budgets.as_mut().unwrap().devotions = 3;
        assert!(!codes(&build, &val).contains(&ViolationCode::DevotionBudgetExceeded));
        let affinity = HashMap::new();
        let names = HashMap::new();
        let mut rules = crate::devotions::DevotionRules::new(&cons, &affinity, &names);
        rules.budget = 2;
        let stricter = BuildValidator::new(&trees, &db, rules);
        assert!(codes(&build, &stricter).contains(&ViolationCode::DevotionBudgetExceeded));
    }

    #[test]
    fn base_item_level_requirement_is_checked_at_character_level() {
        let trees = base_trees();
        let mut db = base_db();
        db.items[0].reqs[0] = 100;
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut build = clean_build();
        assert!(
            !codes(&build, &val).contains(&ViolationCode::BaseItemLevelRequirement),
            "a build at the item's required level is legal"
        );

        build.level = 99;
        assert!(
            codes(&build, &val).contains(&ViolationCode::BaseItemLevelRequirement),
            "a build below the item's required level is illegal"
        );
    }

    #[test]
    fn addon_applicability_and_level_are_validated_against_base_item() {
        let trees = base_trees();
        let mut db = base_db();
        db.augments.push(addon("aug-sword", vec![("sword", true)]));
        let mut high = addon("aug-head-high", vec![("head", true)]);
        high.reqs[0] = 101;
        db.augments.push(high);
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut wrong_item = clean_build();
        wrong_item
            .gear
            .augment
            .insert(Slot::Head, "aug-sword".to_string());
        assert!(codes(&wrong_item, &val).contains(&ViolationCode::AddonSlotInapplicable));

        let mut too_low = clean_build();
        too_low
            .gear
            .augment
            .insert(Slot::Head, "aug-head-high".to_string());
        assert!(codes(&too_low, &val).contains(&ViolationCode::AddonLevelRequirement));
    }

    #[test]
    fn unknown_and_duplicate_classes_are_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.classes = [1, 9];
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::UnknownClass));

        let mut b = clean_build();
        b.classes = [2, 2];
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::DuplicateClass));
        assert!(!c.contains(&ViolationCode::UnknownClass));

        // An unknown duplicated class pair is both unknown and duplicate.
        let mut b = clean_build();
        b.classes = [9, 9];
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::UnknownClass));
        assert!(c.contains(&ViolationCode::DuplicateClass));

        // A default build (classes [0, 0]) is a valid 0-mastery character and
        // must not panic.
        let c = codes(&Build::default(), &val);
        assert!(!c.contains(&ViolationCode::UnknownClass));
        assert!(!c.contains(&ViolationCode::DuplicateClass));
    }

    #[test]
    fn mastery_over_cap_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        b.mastery = [51, 40];
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::MasteryOverCap));
        // Exactly at the cap is fine.
        b.mastery = [50, 40];
        assert!(!codes(&b, &val).contains(&ViolationCode::MasteryOverCap));
    }

    #[test]
    fn skill_budget_is_level_appropriate() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        // Level 10 gives 3 * 9 level points plus 13 assumed quest rewards;
        // the clean build spends 110.
        let mut b = clean_build();
        b.level = 10;
        assert!(codes(&b, &val).contains(&ViolationCode::SkillBudgetExceeded));
        // Level 100 has a 250-point budget; the clean build spends 110.
        let b = clean_build();
        assert!(!codes(&b, &val).contains(&ViolationCode::SkillBudgetExceeded));
    }

    #[test]
    fn attribute_budget_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        // 109 points are available at level 100.
        b.attributes = [110, 0, 0];
        assert!(codes(&b, &val).contains(&ViolationCode::AttributeBudgetExceeded));
        b.attributes = [109, 0, 0];
        assert!(!codes(&b, &val).contains(&ViolationCode::AttributeBudgetExceeded));
    }

    #[test]
    fn unknown_skill_is_flagged_and_zero_points_are_ignored() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.skills.points.insert("nope".to_string(), 5);
        assert!(codes(&b, &val).contains(&ViolationCode::UnknownSkill));

        // A zero-point entry for an unknown skill is treated as "not invested".
        let mut b = clean_build();
        b.skills.points.insert("nope".to_string(), 0);
        assert!(!codes(&b, &val).contains(&ViolationCode::UnknownSkill));
    }

    #[test]
    fn skill_from_unselected_class_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        // arc/a belongs to class 3 (Arcanist), which is not selected.
        b.skills.points.insert("arc/a".to_string(), 5);
        assert!(codes(&b, &val).contains(&ViolationCode::SkillFromUnselectedClass));
    }

    #[test]
    fn skill_over_hard_cap_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        // soldier/a has a hard cap of 16.
        b.skills.points.insert("soldier/a".to_string(), 17);
        assert!(codes(&b, &val).contains(&ViolationCode::SkillOverHardCap));
        b.skills.points.insert("soldier/a".to_string(), 16);
        assert!(!codes(&b, &val).contains(&ViolationCode::SkillOverHardCap));
    }

    #[test]
    fn skill_mastery_requirement_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        // soldier/a requires 10 Soldier points; the build has 40.
        b.skills.points.insert("soldier/a".to_string(), 1);
        assert!(!codes(&b, &val).contains(&ViolationCode::SkillMasteryRequirement));
        // Drop Soldier mastery below the requirement.
        b.mastery[0] = 5;
        assert!(codes(&b, &val).contains(&ViolationCode::SkillMasteryRequirement));
    }

    #[test]
    fn unknown_and_duplicate_devotions_are_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.devotions.constellations =
            vec!["records/devo_a".to_string(), "records/devo_a".to_string()];
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::DuplicateDevotion));

        let mut b = clean_build();
        b.devotions.constellations = vec!["records/devo_zzz".to_string()];
        assert!(codes(&b, &val).contains(&ViolationCode::UnknownDevotion));
    }

    #[test]
    fn exact_devotion_stars_are_validated_without_completing_constellations() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut exact = clean_build();
        exact.devotions.stars = vec!["star/a1".to_string(), "star/b2".to_string()];
        assert!(!codes(&exact, &val).contains(&ViolationCode::UnknownDevotion));

        exact.devotions.stars.push("star/missing".to_string());
        assert!(codes(&exact, &val).contains(&ViolationCode::UnknownDevotion));

        let mut mixed = clean_build();
        mixed
            .devotions
            .constellations
            .push("records/devo_a".to_string());
        mixed.devotions.stars.push("star/a1".to_string());
        assert!(codes(&mixed, &val).contains(&ViolationCode::MixedDevotionSelection));
    }

    #[test]
    fn exact_devotion_stars_require_a_selected_path_to_the_root() {
        let trees = base_trees();
        let items = base_db();
        for (constellation, links, cases) in [
            (
                "linear",
                vec![vec![], vec![0], vec![1], vec![2], vec![3]],
                [
                    ([1, 2, 3].as_slice(), &[][..]),
                    (&[1, 3], &[3]),
                    (&[2, 3], &[2, 3]),
                ],
            ),
            (
                "scorpion",
                vec![vec![], vec![0], vec![1], vec![2], vec![2]],
                [
                    (&[1, 2, 3, 5][..], &[][..]),
                    (&[1, 2, 5], &[5]),
                    (&[2, 3], &[2, 3]),
                ],
            ),
        ] {
            let star = |i| format!("{constellation}/star{i}");
            let devotions = DevotionDb {
                constellations: HashMap::from([(
                    constellation.into(),
                    (1..=5).map(star).collect(),
                )]),
                star_links: HashMap::from([(constellation.into(), links.clone())]),
                names: HashMap::new(),
                affinity: HashMap::new(),
                star_stats: HashMap::new(),
                procs: HashMap::new(),
            };
            let validator = BuildValidator::from_devotion_db(&trees, &items, &devotions);
            let mut build = clean_build();
            for (selection, unreachable) in cases {
                build.devotions.stars = selection.iter().copied().map(star).collect();
                let violations = validator.validate_devotions(&build);
                assert_eq!(violations.len(), unreachable.len(), "{violations:?}");
                for (violation, &i) in violations.iter().zip(unreachable) {
                    assert_eq!(violation.severity, Severity::Error);
                    assert_eq!(violation.code, ViolationCode::DevotionStarPrerequisiteUnmet);
                    assert!(violation.message.contains(&format!("{:?}", star(i))));
                    let parent = links[i - 1][0] + 1;
                    assert!(violation.message.contains(&format!("{:?}", star(parent))));
                }
            }
        }
    }

    #[test]
    fn exact_devotion_star_budget_cannot_be_under_reported() {
        let trees = base_trees();
        let db = base_db();
        let stars: Vec<String> = (0..=DEVOTION_POINT_BUDGET)
            .map(|index| format!("star/{index}"))
            .collect();
        let cons = HashMap::from([("records/too_many.dbr".to_string(), stars.clone())]);
        let val = validator(&trees, &db, &cons);

        let mut build = clean_build();
        build.devotions.stars = stars;
        build.devotions.points_spent = 1;

        assert!(codes(&build, &val).contains(&ViolationCode::DevotionBudgetExceeded));
    }

    #[test]
    fn relic_completion_bonus_must_be_reachable_from_equipped_relic() {
        let trees = base_trees();
        let mut db = base_db();
        let mut relic = gear_item("relic", Slot::Relic, false);
        relic.id = db.items.len() as u32;
        relic
            .links
            .push(("bonusTableName".to_string(), "table/relic".to_string()));
        db.by_path.insert(relic.path.clone(), relic.id);
        db.items.push(relic);
        let legal = gear_item("bonus/legal", Slot::Relic, false);
        let illegal = gear_item("bonus/illegal", Slot::Relic, false);
        db.relic_bonuses = vec![legal, illegal];
        db.relic_bonus_tables
            .insert("table/relic".to_string(), vec!["bonus/legal".to_string()]);
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut build = clean_build();
        build.gear.items.insert(Slot::Relic, "relic".to_string());
        build.gear.relic_bonus = Some("bonus/legal".to_string());
        assert!(!codes(&build, &val).contains(&ViolationCode::RelicBonusInapplicable));

        build.gear.relic_bonus = Some("bonus/illegal".to_string());
        assert!(codes(&build, &val).contains(&ViolationCode::RelicBonusInapplicable));

        build.gear.items.remove(&Slot::Relic);
        assert!(codes(&build, &val).contains(&ViolationCode::RelicBonusWithoutRelic));
    }

    #[test]
    fn devotion_budget_uses_stars_or_explicit_points_spent() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        // devo_a is 3 stars + devo_b is 2 stars = 5 points: within budget.
        let mut b = clean_build();
        b.devotions.constellations =
            vec!["records/devo_a".to_string(), "records/devo_b".to_string()];
        assert!(!codes(&b, &val).contains(&ViolationCode::DevotionBudgetExceeded));

        // An explicit higher points_spent is also enforced.
        let mut b = clean_build();
        b.devotions.points_spent = DEVOTION_POINT_BUDGET + 1;
        assert!(codes(&b, &val).contains(&ViolationCode::DevotionBudgetExceeded));
        b.devotions.points_spent = DEVOTION_POINT_BUDGET;
        assert!(!codes(&b, &val).contains(&ViolationCode::DevotionBudgetExceeded));
    }

    #[test]
    fn validator_rejects_layout_with_missing_feeder_support() {
        let trees = base_trees();
        let db = base_db();
        let mut cons = base_constellations();
        cons.insert(
            "records/devo_feeder".to_string(),
            vec!["star/feeder".to_string()],
        );
        // devo_a requires Eldritch 1 and grants nothing; the feeder grants
        // Eldritch 1 and requires nothing.
        let mut affinity = HashMap::<String, [(f32, f32); 5]>::new();
        let mut eldritch_req = [(0.0f32, 0.0f32); 5];
        eldritch_req[1] = (0.0, 1.0);
        affinity.insert("records/devo_a".to_string(), eldritch_req);
        let mut eldritch_given = [(0.0f32, 0.0f32); 5];
        eldritch_given[1] = (1.0, 0.0);
        affinity.insert("records/devo_feeder".to_string(), eldritch_given);
        let names = HashMap::new();
        let val = validator_with_rules(&trees, &db, &cons, &affinity, &names);

        // The dependent alone has no feeder support.
        let mut b = clean_build();
        b.devotions.constellations = vec!["records/devo_a".to_string()];
        let c = codes(&b, &val);
        assert!(
            c.contains(&ViolationCode::DevotionAffinityUnmet),
            "missing feeder support must be rejected: {c:?}"
        );
        // The feeder alone is fine.
        let mut b = clean_build();
        b.devotions.constellations = vec!["records/devo_feeder".to_string()];
        assert!(val.is_valid(&b), "{:?}", val.validate(&b));
        // Feeder + dependent is legal in isolation.
        let mut b = clean_build();
        b.devotions.constellations = vec![
            "records/devo_feeder".to_string(),
            "records/devo_a".to_string(),
        ];
        assert!(val.is_valid(&b), "{:?}", val.validate(&b));
    }

    #[test]
    fn validator_accepts_completed_own_affinity_support() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        // devo_a requires Eldritch 1 and grants Eldritch 2: the completed
        // constellation supports its own affinity (official rule), so a
        // feeder-less final layout is legal.
        let mut affinity = HashMap::<String, [(f32, f32); 5]>::new();
        let mut eldritch = [(0.0f32, 0.0f32); 5];
        eldritch[1] = (2.0, 1.0);
        affinity.insert("records/devo_a".to_string(), eldritch);
        let names = HashMap::new();
        let val = validator_with_rules(&trees, &db, &cons, &affinity, &names);
        let mut b = clean_build();
        b.devotions.constellations = vec!["records/devo_a".to_string()];
        assert!(val.is_valid(&b), "{:?}", val.validate(&b));
    }

    #[test]
    fn validator_rejects_two_same_color_crossroads_and_accepts_different_colors() {
        let trees = base_trees();
        let db = base_db();
        let mut cons = base_constellations();
        cons.insert(
            "records/cross_asc_a".to_string(),
            vec!["star/cross_asc_a".to_string()],
        );
        cons.insert(
            "records/cross_asc_b".to_string(),
            vec!["star/cross_asc_b".to_string()],
        );
        cons.insert(
            "records/cross_chaos".to_string(),
            vec!["star/cross_chaos".to_string()],
        );
        let mut affinity = HashMap::<String, [(f32, f32); 5]>::new();
        let mut ascendant = [(0.0f32, 0.0f32); 5];
        ascendant[0] = (1.0, 0.0);
        affinity.insert("records/cross_asc_a".to_string(), ascendant);
        affinity.insert("records/cross_asc_b".to_string(), ascendant);
        let mut chaos = [(0.0f32, 0.0f32); 5];
        chaos[1] = (1.0, 0.0);
        affinity.insert("records/cross_chaos".to_string(), chaos);
        let mut names = HashMap::new();
        names.insert("records/cross_asc_a".to_string(), "Crossroads".to_string());
        names.insert("records/cross_asc_b".to_string(), "Crossroads".to_string());
        names.insert("records/cross_chaos".to_string(), "Crossroads".to_string());
        let val = validator_with_rules(&trees, &db, &cons, &affinity, &names);

        let mut b = clean_build();
        b.devotions.constellations = vec![
            "records/cross_asc_a".to_string(),
            "records/cross_asc_b".to_string(),
        ];
        let c = codes(&b, &val);
        assert!(
            c.contains(&ViolationCode::DevotionCrossroadsConflict),
            "two Crossroads of the same color must be rejected: {c:?}"
        );
        let mut b = clean_build();
        b.devotions.constellations = vec![
            "records/cross_asc_a".to_string(),
            "records/cross_chaos".to_string(),
        ];
        assert!(val.is_valid(&b), "{:?}", val.validate(&b));
    }

    #[test]
    fn unknown_item_and_slot_mismatch_are_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.gear.items.insert(Slot::Head, "head-zzz".to_string());
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::UnknownItem));

        // A head item cannot be equipped in the main hand.
        let mut b = clean_build();
        b.gear.items.insert(Slot::MainHand, "head-a".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::ItemSlotMismatch));
    }

    #[test]
    fn non_player_item_is_flagged_with_the_specific_code() {
        let trees = base_trees();
        let mut db = base_db();
        // An npcgear piece: resolves in the db but is not player-usable.
        db.items.push(gear_item(
            "records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr",
            Slot::Head,
            false,
        ));
        let id = db.items.len() as u32 - 1;
        db.by_path.insert(
            "records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr".to_string(),
            id,
        );
        db.not_player_usable
            .insert("records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr".to_string());
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.gear.items.insert(
            Slot::Head,
            "records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr".to_string(),
        );
        let c = codes(&b, &val);
        assert!(
            c.contains(&ViolationCode::NonPlayerItem),
            "a proven NPC-only item must be rejected with the specific code: {c:?}"
        );
        assert!(!val.is_valid(&b), "the build must fail validation");

        // A player item in the same fixture db stays clean.
        let mut b = clean_build();
        b.gear.items.insert(Slot::Head, "head-a".to_string());
        assert!(!codes(&b, &val).contains(&ViolationCode::NonPlayerItem));
    }

    #[test]
    fn rings_fit_either_ring_slot() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.gear.items.insert(Slot::Ring1, "ring-a".to_string());
        b.gear.items.insert(Slot::Ring2, "ring-b".to_string());
        assert!(!codes(&b, &val).contains(&ViolationCode::ItemSlotMismatch));

        // The reverse assignment is also legal for a ring item.
        let mut b = clean_build();
        b.gear.items.insert(Slot::Ring2, "ring-a".to_string());
        assert!(!codes(&b, &val).contains(&ViolationCode::ItemSlotMismatch));
    }

    #[test]
    fn two_hand_with_offhand_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.gear.items.insert(Slot::MainHand, "bigsword".to_string());
        b.gear.items.insert(Slot::OffHand, "shield".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::TwoHandWithOffhand));

        // One-handed + offhand is legal.
        let mut b = clean_build();
        b.gear.items.insert(Slot::MainHand, "sword".to_string());
        b.gear.items.insert(Slot::OffHand, "shield".to_string());
        assert!(!codes(&b, &val).contains(&ViolationCode::TwoHandWithOffhand));
    }

    #[test]
    fn allocated_class_passive_enables_only_the_matching_dual_wield_family() {
        let trees = base_trees();
        let mut db = base_db();
        for (path, type_name) in [
            ("sword", "WeaponMelee_Sword"),
            ("pistol", "WeaponHunting_Ranged1h"),
        ] {
            let mut item = gear_item(path, Slot::MainHand, false);
            item.id = db.items.len() as u32;
            item.type_name = type_name.into();
            db.by_path.insert(path.into(), item.id);
            db.items.push(item);
        }
        db.grants.dual_wield_skills.insert(
            "soldier/a".into(),
            crate::skills::DualWieldGrant {
                melee: true,
                ranged: false,
            },
        );
        db.grants.dual_wield_skills.insert(
            "soldier/b".into(),
            crate::skills::DualWieldGrant {
                melee: false,
                ranged: true,
            },
        );
        let cons = base_constellations();
        let validator = validator(&trees, &db, &cons);
        let mut build = clean_build();
        build.skills.points.clear();
        for (weapon, grant) in [("sword", "soldier/a"), ("pistol", "soldier/b")] {
            build.gear.items.insert(Slot::MainHand, weapon.into());
            build.gear.items.insert(Slot::OffHand, weapon.into());
            assert!(!items::loadout_legal(&db, &build.gear.items));
            assert!(!validator.validate_gear(&build).is_empty());
            build.skills.points.insert(grant.into(), 1);
            assert!(validator.validate_gear(&build).is_empty());
            build.skills.points.clear();
        }
        build.skills.points.insert("soldier/a".into(), 1);
        assert!(!validator.validate_gear(&build).is_empty());
        build.gear.items.insert(Slot::MainHand, "sword".into());
        assert!(!validator.validate_gear(&build).is_empty());
    }

    #[test]
    fn second_gun_requires_matching_active_set_tier() {
        let trees = base_trees();
        let mut db = base_db();
        let set_path = "records/items/lootsets/barrelsmith.dbr".to_string();
        for path in ["crossfire", "salvo"] {
            let mut gun = gear_item(path, Slot::MainHand, false);
            gun.id = db.items.len() as u32;
            gun.type_name = "WeaponHunting_Ranged1h".to_string();
            gun.set = Some(set_path.clone());
            db.by_path.insert(path.to_string(), gun.id);
            db.items.push(gun);
        }
        db.sets.insert(
            set_path.clone(),
            crate::items::SetRecord {
                path: set_path,
                name: "Barrelsmith".to_string(),
                members: vec!["crossfire".to_string(), "salvo".to_string()],
                stats: vec![vec![], vec![]],
                conversions: vec![],
                skill_bonuses: vec![vec![], vec![]],
                mastery_bonuses: vec![vec![], vec![]],
                skill_modifiers: vec![vec![], vec![]],
                granted_skills: vec![
                    vec![],
                    vec![crate::items::ItemGrant {
                        skill: "item_duelist".to_string(),
                        level: crate::items::GrantLevel::Fixed(1),
                        auto_controller: None,
                    }],
                ],
                dual_wield_melee: vec![false, false],
                dual_wield_ranged: vec![false, true],
            },
        );
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut legal = clean_build();
        legal
            .gear
            .items
            .insert(Slot::MainHand, "crossfire".to_string());
        legal.gear.items.insert(Slot::OffHand, "salvo".to_string());
        let legal_codes = codes(&legal, &val);
        assert!(!legal_codes.contains(&ViolationCode::ItemSlotMismatch));
        assert!(!legal_codes.contains(&ViolationCode::TwoHandWithOffhand));

        db.sets.clear();
        let val = validator(&trees, &db, &cons);
        assert!(codes(&legal, &val).contains(&ViolationCode::TwoHandWithOffhand));
    }

    #[test]
    fn unknown_affix_and_addon_are_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut b = clean_build();
        b.gear.prefix.insert(Slot::Head, "prefix-zzz".to_string());
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::UnknownAffix));

        let mut b = clean_build();
        b.gear.augment.insert(Slot::Head, "aug-zzz".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::UnknownAddon));

        let mut b = clean_build();
        b.gear.component.insert(Slot::Head, "comp-zzz".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::UnknownAddon));

        // Empty addon entries (the search engine's "leave empty" sentinel)
        // are ignored, not flagged.
        let mut b = clean_build();
        b.gear.augment.insert(Slot::Head, String::new());
        assert!(!codes(&b, &val).contains(&ViolationCode::UnknownAddon));
    }

    #[test]
    fn affix_level_requirement_is_enforced() {
        let trees = base_trees();
        let mut db = base_db();
        db.prefixes[0].reqs[0] = 101;
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut b = clean_build();
        b.gear.prefix.insert(Slot::Head, "prefix-foo".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::AffixLevelRequirement));
    }

    #[test]
    fn impossible_affix_pair_is_rejected_against_the_equipped_item() {
        let trees = base_trees();
        let mut db = base_db();
        let wpn = "records/items/lootaffixes/prefix/wpn_pref.dbr";
        let arm = "records/items/lootaffixes/prefix/arm_pref.dbr";
        db.prefixes = vec![
            gear_item(wpn, Slot::Amulet, false),
            gear_item(arm, Slot::Amulet, false),
        ];
        // The weapon prefix is reachable only through a weapon-1h table; the
        // armor prefix only through an armor table.
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_weapon_all1h.dbr".to_string(),
            vec![wpn.to_string()],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixa01_armor_all.dbr".to_string(),
            vec![arm.to_string()],
        );
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        // Head + a weapon-only prefix: an affix pair the game cannot roll.
        let mut impossible = clean_build();
        impossible.gear.prefix.insert(Slot::Head, wpn.to_string());
        let c = codes(&impossible, &val);
        assert!(c.contains(&ViolationCode::AffixInapplicable), "{c:?}");
        assert!(!c.contains(&ViolationCode::UnknownAffix));

        // Head + the armor prefix is reachable and clean.
        let mut legal = clean_build();
        legal.gear.prefix.insert(Slot::Head, arm.to_string());
        assert!(
            !codes(&legal, &val).contains(&ViolationCode::AffixInapplicable),
            "armor-table affix must roll on a head item"
        );

        // The same weapon prefix is legal on a one-handed sword.
        let mut sword = clean_build();
        sword.gear.prefix.insert(Slot::MainHand, wpn.to_string());
        assert!(
            !codes(&sword, &val).contains(&ViolationCode::AffixInapplicable),
            "weapon-table affix must roll on a sword"
        );
    }

    #[test]
    fn jewelry_table_affix_is_legal_on_waist() {
        let trees = base_trees();
        let mut db = base_db();
        let waist_path = "records/items/gearaccessories/waist/a02_waist001.dbr";
        let prefix_path = "records/items/lootaffixes/prefix/b_ar019_je.dbr";
        let mut waist = gear_item(waist_path, Slot::Waist, false);
        waist.type_name = "ArmorProtective_Waist".to_string();
        waist.id = db.items.len() as u32;
        db.by_path.insert(waist_path.to_string(), waist.id);
        db.items.push(waist);
        db.prefixes
            .push(gear_item(prefix_path, Slot::Amulet, false));
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_accessory_all.dbr".to_string(),
            vec![prefix_path.to_string()],
        );
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut build = clean_build();
        build.gear.items.insert(Slot::Waist, waist_path.to_string());
        build
            .gear
            .prefix
            .insert(Slot::Waist, prefix_path.to_string());

        assert!(val.is_valid(&build), "{:?}", val.validate(&build));
    }

    #[test]
    fn addon_on_empty_slot_is_flagged() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        // Medal has no base item in the clean build, so its component is dead.
        let mut b = clean_build();
        b.gear
            .component
            .insert(Slot::Medal, "comp-head".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::AddonOnEmptySlot));

        // The same component on an equipped slot is fine.
        let b = clean_build();
        assert!(!codes(&b, &val).contains(&ViolationCode::AddonOnEmptySlot));
    }

    #[test]
    fn main_skill_resolution_warns_when_unresolvable() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        // Known skill of a selected class: no warning.
        let mut b = clean_build();
        b.main_skill = Some("demo/a".to_string());
        assert!(!codes(&b, &val).contains(&ViolationCode::MainSkillUnresolved));

        // Known skill of an UNselected class: warning.
        let mut b = clean_build();
        b.main_skill = Some("arc/a".to_string());
        let c = codes(&b, &val);
        assert!(c.contains(&ViolationCode::MainSkillUnresolved));

        // Unknown skill path: warning.
        let mut b = clean_build();
        b.main_skill = Some("nope".to_string());
        assert!(codes(&b, &val).contains(&ViolationCode::MainSkillUnresolved));
    }

    #[test]
    fn weapon_swap_stance_warns_when_secondary_set_present() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        // Single-set specs (the default and the only modeled configuration)
        // never warn.
        assert!(val.validate_weapon_swap(false).is_empty());
        // A declared secondary set is a warning: the build still evaluates
        // with the primary set only, but the omission is never silent.
        let warnings = val.validate_weapon_swap(true);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].severity, Severity::Warning);
        assert_eq!(warnings[0].code, ViolationCode::WeaponSwapUnsupported);
        assert!(
            warnings[0].message.contains("primary weapon set"),
            "the warning must state the evaluation stance"
        );
    }

    #[test]
    fn ascended_affix_on_ineligible_item_fails_validation() {
        let trees = base_trees();
        let mut db = base_db();
        // Two ascending tables: tier-1 (Rare / Epic / Legendary) and tier-2
        // (Common), both feeding the armor family; plus their leaves in the
        // affix pools and the family-reachability map the validator uses.
        let t1 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05a.dbr";
        let t2 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05b.dbr";
        let asc_t1 = "records/items/lootaffixes/ascended/mastery/playerclass05/a301a.dbr";
        let asc_t2 = "records/items/lootaffixes/ascended/mastery/playerclass05/b301a.dbr";
        let mut t1_affix = gear_item(asc_t1, Slot::Amulet, false);
        t1_affix.path = asc_t1.to_string();
        let mut t2_affix = gear_item(asc_t2, Slot::Amulet, false);
        t2_affix.path = asc_t2.to_string();
        db.prefixes = vec![t1_affix, t2_affix.clone()];
        db.suffixes = vec![t2_affix];
        db.relic_bonus_tables
            .insert(t1.to_string(), vec![asc_t1.to_string()]);
        db.relic_bonus_tables
            .insert(t2.to_string(), vec![asc_t2.to_string()]);
        db.ascended_tables.insert(
            t1.to_string(),
            crate::items::AscendedTableRule {
                tier: crate::items::AscendedTier::RareEpicLegendary,
                families: vec![crate::items::AscendedFamily::Armor],
            },
        );
        db.ascended_tables.insert(
            t2.to_string(),
            crate::items::AscendedTableRule {
                tier: crate::items::AscendedTier::Common,
                families: vec![crate::items::AscendedFamily::Armor],
            },
        );
        // A Rare (monster infrequent) head: tier-1 legal, tier-2 illegal.
        if let Some(head) = db.items.iter_mut().find(|it| it.path == "head-a") {
            head.classification = Classification::Rare;
        }
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);
        let mut rare = clean_build();
        rare.gear.items.insert(Slot::Head, "head-a".to_string());
        rare.gear.ascended.insert(Slot::Head, asc_t1.to_string());
        assert!(
            !codes(&rare, &val).contains(&ViolationCode::AscendedAffixInapplicable),
            "tier-1 ascended affix is legal on a rare item"
        );
        rare.gear.ascended.insert(Slot::Head, asc_t2.to_string());
        assert!(
            codes(&rare, &val).contains(&ViolationCode::AscendedAffixInapplicable),
            "tier-2 ascended affix must not roll on a rare item"
        );

        // The clean build's head item is Common (the fixture default), which
        // the rareness gate already rejects; make it Magical and re-check the
        // reverse pairing.
        if let Some(head) = db.items.iter_mut().find(|it| it.path == "head-a") {
            head.classification = Classification::Magical;
        }
        let val = validator(&trees, &db, &cons);
        let mut magical = clean_build();
        magical.gear.items.insert(Slot::Head, "head-a".to_string());
        magical.gear.ascended.insert(Slot::Head, asc_t1.to_string());
        let m = codes(&magical, &val);
        assert!(
            m.contains(&ViolationCode::AscendedAffixInapplicable),
            "{m:?}"
        );
        assert!(!m.contains(&ViolationCode::AffixOnFixedItem));

        magical.gear.ascended.insert(Slot::Head, asc_t2.to_string());
        magical.gear.prefix.insert(Slot::Head, asc_t1.to_string());
        let m = codes(&magical, &val);
        assert!(
            m.contains(&ViolationCode::AscendedAffixInapplicable),
            "an Ascended leaf in the ordinary prefix field must fail: {m:?}"
        );
    }

    #[test]
    fn zero_and_single_mastery_builds_are_valid() {
        let trees = base_trees();
        let db = base_db();
        let cons = base_constellations();
        let val = validator(&trees, &db, &cons);

        let mut single = clean_build();
        single.classes = [1, 0];
        single.mastery = [15, 0];
        single.skills.points.retain(|k, _| k.starts_with("c1/"));
        assert!(val.is_valid(&single), "{:?}", val.validate(&single));

        let mut zero = Build {
            level: 1,
            classes: [0, 0],
            mastery: [0, 0],
            ..Build::default()
        };
        assert!(val.is_valid(&zero), "{:?}", val.validate(&zero));

        zero.mastery = [1, 0];
        assert!(
            codes(&zero, &val).contains(&ViolationCode::MasteryOverCap),
            "mastery points without a chosen mastery must fail"
        );

        let mut non_canonical = clean_build();
        non_canonical.classes = [0, 1];
        non_canonical.mastery = [0, 15];
        non_canonical.skills.points.clear();
        assert!(
            codes(&non_canonical, &val).contains(&ViolationCode::UnknownClass),
            "single mastery in slot 2 must be rejected"
        );
    }
}
