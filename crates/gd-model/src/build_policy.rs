//! BuildPolicy (M23 Wave 2, B1): the typed representation of what an
//! existing-build optimization is allowed to change.
//!
//! Two layers, separated by a compile step:
//!
//! - [`UserPolicy`] — the user-facing representation: names and fragments,
//!   JSON-parseable. Nothing in the optimizer ever sees this layer.
//! - [`CompiledBuildPolicy`] — the optimizer contract: canonical IDs only,
//!   every `FrozenToBaseline` state resolved to the baseline's concrete
//!   canonical state at compile time. Enforcement (B2) consumes only this
//!   layer and never needs the baseline object or a name lookup.
//!
//! Domains: masteries, skills, devotions, gear (base items), components,
//! augments, attributes, rotation. Common concepts per domain are Free,
//! FrozenToBaseline, and Constrained — deliberately NOT one generic enum:
//! each domain's constraint carries its own shape (skill pins carry a rank
//! bound, devotions carry constellation names, gear carries per-slot
//! states, attributes carry a distribution).
//!
//! Compilation rules (all fail closed, [`PolicyError`]):
//!
//! - user names/fragments resolve to canonical IDs at compile time; zero
//!   matches is unknown, more than one is ambiguous — both fail. The
//!   compiled policy never does string matching again.
//! - `FrozenToBaseline` without a baseline fails.
//! - contradictory pins fail: skill min > max, exact disagreeing with any
//!   other pin, required AND forbidden on the same skill.
//! - the same devotion required AND forbidden fails; a required devotion
//!   missing from a frozen layout fails; a forbidden devotion present in a
//!   frozen layout fails.
//! - a frozen gear slot plus a required base naming a different item than
//!   the baseline's fails.
//! - required base items must be player-usable (P0-E
//!   [`crate::items::ItemDb::is_player_usable`]).
//!
//! The devotion policy applies to the FINAL layout only (the allocated
//! star set). Respec path generation (`crate::devpath`) is a separate
//! concern and is never mixed into this policy.
//!
//! The legacy gear locks (`--lock-item` fragments, the former
//! `gd-search::search::LockSpec`) are absorbed here: the compiled gear
//! policy carries them, so B2 can route the CLI's lock arguments into one
//! policy. `gd-search` re-exports [`LockSpec`] so existing call sites keep
//! working until the B2 migration.
//!
//! B1 scope: representation + compilation only. Nothing here enforces a
//! policy against a candidate build; that is B2. `SearchConfig::policy`
//! defaults to `None` (unrestricted), which must behave exactly as before
//! Wave 2.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::build_spec::Build;
use crate::devotions::DevotionDb;
use crate::items::{ItemDb, Slot};
use crate::skills::{ClassTree, button_class};

// ---------------------------------------------------------------------------
// User layer
// ---------------------------------------------------------------------------

/// The user-facing build policy: names and fragments, JSON-parseable.
/// Every domain defaults to Free, so `UserPolicy::default()` compiles to a
/// policy identical to pre-Wave-2 behavior.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserPolicy {
    #[serde(default)]
    pub masteries: MasteryPolicy,
    #[serde(default)]
    pub skills: SkillPolicy,
    #[serde(default)]
    pub devotions: DevotionPolicy,
    #[serde(default)]
    pub gear: GearPolicy,
    /// Per-slot component layer (frozen slots; absent = free).
    #[serde(default)]
    pub components: AddonPolicy,
    /// Per-slot augment layer (frozen slots; absent = free).
    #[serde(default)]
    pub augments: AddonPolicy,
    #[serde(default)]
    pub attributes: AttributePolicy,
    #[serde(default)]
    pub rotation: RotationPolicy,
}

/// Masteries: an exact required mastery pair type only. No mastery
/// mutation in Wave 2; `Fixed` is also the compiled form of "masteries
/// frozen to the baseline pair".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MasteryPolicy {
    #[default]
    Free,
    /// The exact required mastery pair (class ids).
    Fixed([u8; 2]),
}

/// One user skill pin. `skill` is a user-facing name or path fragment; it
/// resolves to a canonical `Skill.path` at compile time. All pins refer to
/// HARD INVESTED POINTS, never the effective (item/grant-boosted) level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPin {
    pub skill: String,
    pub kind: SkillPinKind,
}

/// The pin kind on hard invested ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillPinKind {
    /// Hard invested rank == n.
    Exact(u8),
    /// Hard invested rank >= n.
    Minimum(u8),
    /// Hard invested rank <= n.
    Maximum(u8),
    /// Hard invested rank > 0.
    Required,
    /// Hard invested rank == 0.
    Forbidden,
}

/// The user skills domain: a list of pins plus the FrozenToBaseline flag
/// (pin every allocatable skill of the configured class trees to its
/// baseline hard rank; a skill absent from the baseline pins to 0).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillPolicy {
    #[serde(default)]
    pub pins: Vec<SkillPin>,
    #[serde(default)]
    pub frozen_to_baseline: bool,
}

/// The user devotions domain: policy on the FINAL layout.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DevotionPolicy {
    /// Constellation names/paths that must be in the final layout.
    #[serde(default)]
    pub required: Vec<String>,
    /// Constellation names/paths that must not be in the final layout.
    #[serde(default)]
    pub forbidden: Vec<String>,
    /// Freeze the baseline's final layout exactly.
    #[serde(default)]
    pub frozen_to_baseline: bool,
}

/// The base-item state of one gear slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotBaseState {
    #[default]
    Free,
    /// Whole slot frozen: the base item AND the slot's component and
    /// augment pin to the baseline. Compiles into three pins.
    Frozen,
    /// Base item pinned to the baseline; the slot's component and augment
    /// stay free.
    BaseFrozen,
}

/// The user gear domain: per-slot base states plus the absorbed legacy
/// fragment locks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GearPolicy {
    /// Per-slot base-item policy, keyed by slot name ("Head", "Chest",
    /// ... — case-insensitive at compile).
    #[serde(default)]
    pub slots: BTreeMap<String, SlotGearPolicy>,
    /// The legacy `--lock-item` semantics: at least `count` equipped base
    /// items whose names contain `fragment`. Carried into the compiled
    /// policy; the search-side pool validation (formerly
    /// `gd-search::search::validate_locks`) stays the owner of the
    /// fail-closed match check.
    #[serde(default)]
    pub legacy_locks: Vec<LockSpec>,
}

/// One gear slot's base policy. `base` and `required` are independent
/// keys so the contradiction "slot frozen to the baseline while a
/// different base item is required" is expressible — and rejected at
/// compile time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotGearPolicy {
    #[serde(default)]
    pub base: SlotBaseState,
    /// A required base item by name fragment or canonical path. When
    /// `base` is frozen too, compile rejects a requirement that names a
    /// different item than the baseline's in this slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<String>,
}

/// The user components/augments domain: frozen slots (absent = free).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AddonPolicy {
    /// Slot names whose component (resp. augment) layer is frozen to the
    /// baseline's.
    #[serde(default)]
    pub frozen: Vec<String>,
}

/// Attributes: Free, or frozen to the baseline's physique/cunning/spirit
/// distribution. There is no second attribute-requirement mechanism:
/// item requirement legality stays the existing
/// `gear_requirements_met` machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributePolicy {
    #[default]
    Free,
    FrozenToBaseline,
}

/// Rotation: Free, or frozen to the currently represented rotation/button
/// state. No DSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationPolicy {
    #[default]
    Free,
    FrozenToBaseline,
}

/// The legacy gear-lock definition (formerly `gd-search::search::LockSpec`),
/// absorbed into the policy. `gd-search` re-exports this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockSpec {
    /// Case-insensitive substring of the base item's name.
    pub fragment: String,
    /// How many equipped items must match.
    pub count: u32,
}

// ---------------------------------------------------------------------------
// Compiled layer (the optimizer contract)
// ---------------------------------------------------------------------------

/// The compiled build policy: canonical IDs only, baseline-anchored where
/// it must be. This is the only layer the optimizer (B2) touches.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompiledBuildPolicy {
    pub masteries: MasteryPolicy,
    pub skills: CompiledSkillPolicy,
    pub devotions: CompiledDevotionPolicy,
    pub gear: CompiledGearPolicy,
    pub components: CompiledAddonPolicy,
    pub augments: CompiledAddonPolicy,
    pub attributes: CompiledAttributePolicy,
    pub rotation: CompiledRotationPolicy,
}

/// Compiled skills: canonical skill path -> every pin on it (consistent
/// pins coexist, e.g. `Minimum(10)` AND `Maximum(12)`); absent path =
/// free. Every kind is kept as-is so B2's enforcement checks each pin
/// against the candidate's hard rank.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompiledSkillPolicy {
    pub pins: BTreeMap<String, Vec<SkillPinKind>>,
}

/// Compiled devotions: policy on the final layout. `frozen_layout` is the
/// baseline's exact allocated star set (sorted canonical star paths); a
/// required/forbidden constellation is its canonical path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompiledDevotionPolicy {
    pub required: BTreeSet<String>,
    pub forbidden: BTreeSet<String>,
    pub frozen_layout: Option<Vec<String>>,
}

/// Compiled gear: per-slot base state plus the absorbed legacy locks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompiledGearPolicy {
    /// slot -> base state. Absent slot = free.
    pub base: BTreeMap<Slot, CompiledSlotBase>,
    pub legacy_locks: Vec<LockSpec>,
}

/// The compiled base-item state of one slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledSlotBase {
    Free,
    /// Pinned to the baseline's item for the slot (`None` = the baseline
    /// had no item in this slot, so the slot must stay empty).
    Frozen(Option<String>),
    /// A required canonical base item (its path).
    Required(String),
}

/// Compiled components/augments: slot -> the baseline's addon path
/// (`None` = the baseline had no addon, so the slot must stay
/// addon-free). Absent slot = free.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompiledAddonPolicy {
    pub frozen: BTreeMap<Slot, Option<String>>,
}

/// Compiled attributes: Free, or the baseline's exact distribution
/// `[physique, cunning, spirit]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompiledAttributePolicy {
    #[default]
    Free,
    FrozenToBaseline([u16; 3]),
}

/// Compiled rotation: Free, or the baseline's represented rotation state —
/// its main skill and the sorted canonical paths of its allocated button
/// skills.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum CompiledRotationPolicy {
    #[default]
    Free,
    FrozenToBaseline {
        main_skill: Option<String>,
        buttons: Vec<String>,
    },
}

impl CompiledBuildPolicy {
    /// Fast policy check for search hot paths. It performs the same checks as
    /// [`validate`](Self::validate), but it does not build diagnostic strings.
    pub fn is_valid(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> bool {
        self.is_valid_with_lock_check(build, items, trees, constellations, true)
    }

    /// Check a partial build. Aggregate legacy locks are checked only after
    /// the caller has filled the complete gear layout.
    pub fn is_valid_partial(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> bool {
        self.is_valid_with_lock_check(build, items, trees, constellations, false)
    }

    fn is_valid_with_lock_check(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        check_legacy_locks: bool,
    ) -> bool {
        if let MasteryPolicy::Fixed(classes) = self.masteries
            && build.classes != classes
        {
            return false;
        }
        for (path, pins) in &self.skills.pins {
            let rank = mastery_rank(build, trees, path)
                .or_else(|| build.skills.points.get(path).copied().map(u16::from))
                .unwrap_or(0);
            if pins.iter().any(|pin| !match pin {
                SkillPinKind::Exact(n) => rank == u16::from(*n),
                SkillPinKind::Minimum(n) => rank >= u16::from(*n),
                SkillPinKind::Maximum(n) => rank <= u16::from(*n),
                SkillPinKind::Required => rank > 0,
                SkillPinKind::Forbidden => rank == 0,
            }) {
                return false;
            }
        }
        let layout = if self.devotions.frozen_layout.is_some()
            || !self.devotions.required.is_empty()
            || !self.devotions.forbidden.is_empty()
        {
            Some(build_layout(build, constellations))
        } else {
            None
        };
        for required in &self.devotions.required {
            if !layout_contains_constellation_fast(required, constellations, layout.as_deref()) {
                return false;
            }
        }
        for forbidden in &self.devotions.forbidden {
            if layout_contains_constellation_fast(forbidden, constellations, layout.as_deref()) {
                return false;
            }
        }
        if let Some(expected) = &self.devotions.frozen_layout
            && layout.as_deref() != Some(expected.as_slice())
        {
            return false;
        }
        for (slot, state) in &self.gear.base {
            let actual = build.gear.items.get(slot).map(String::as_str);
            let satisfied = match state {
                CompiledSlotBase::Free => true,
                CompiledSlotBase::Frozen(expected) => actual == expected.as_deref(),
                CompiledSlotBase::Required(expected) => actual == Some(expected.as_str()),
            };
            if !satisfied {
                return false;
            }
        }
        for lock in self.gear.legacy_locks.iter().filter(|_| check_legacy_locks) {
            let lower = lock.fragment.to_ascii_lowercase();
            let count = build
                .gear
                .items
                .values()
                .filter(|path| {
                    items
                        .by_path
                        .get(*path)
                        .and_then(|id| items.items.get(*id as usize))
                        .is_some_and(|item| {
                            items.is_player_usable(&item.path)
                                && item.name.to_ascii_lowercase().contains(&lower)
                        })
                })
                .count() as u32;
            if count < lock.count {
                return false;
            }
        }
        if self.components.frozen.iter().any(|(slot, expected)| {
            build.gear.component.get(slot).map(String::as_str) != expected.as_deref()
        }) || self.augments.frozen.iter().any(|(slot, expected)| {
            build.gear.augment.get(slot).map(String::as_str) != expected.as_deref()
        }) {
            return false;
        }
        if let CompiledAttributePolicy::FrozenToBaseline(expected) = self.attributes
            && build.attributes != expected
        {
            return false;
        }
        if let CompiledRotationPolicy::FrozenToBaseline {
            main_skill,
            buttons,
        } = &self.rotation
        {
            if &build.main_skill != main_skill {
                return false;
            }
            let expected: BTreeSet<&str> = buttons.iter().map(String::as_str).collect();
            let mut seen = BTreeSet::new();
            for skill in trees.iter().flat_map(|tree| tree.skills.iter()) {
                if build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
                    && button_class(skill).is_button()
                {
                    seen.insert(skill.path.as_str());
                }
            }
            if seen != expected {
                return false;
            }
        }
        true
    }

    /// Check a candidate against this policy. The policy is deliberately
    /// fail-closed: every restricted field is checked, and an unknown item
    /// path is a violation instead of a possible match.
    pub fn validate(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> PolicyReport {
        let mut report = PolicyReport::default();
        let mut add = |domain: &'static str, message: String| {
            report.violations.push(PolicyViolation { domain, message });
        };

        if let MasteryPolicy::Fixed(classes) = self.masteries
            && build.classes != classes
        {
            add(
                "masteries",
                format!("expected classes {:?}, got {:?}", classes, build.classes),
            );
        }

        for (path, pins) in &self.skills.pins {
            let rank = mastery_rank(build, trees, path)
                .or_else(|| build.skills.points.get(path).copied().map(u16::from))
                .unwrap_or(0);
            for pin in pins {
                let ok = match pin {
                    SkillPinKind::Exact(n) => rank == u16::from(*n),
                    SkillPinKind::Minimum(n) => rank >= u16::from(*n),
                    SkillPinKind::Maximum(n) => rank <= u16::from(*n),
                    SkillPinKind::Required => rank > 0,
                    SkillPinKind::Forbidden => rank == 0,
                };
                if !ok {
                    add(
                        "skills",
                        format!("{path} has rank {rank}, which violates {pin:?}"),
                    );
                }
            }
        }

        let layout = build_layout(build, constellations);
        for required in &self.devotions.required {
            if !layout_contains_constellation_fast(required, constellations, Some(&layout)) {
                add(
                    "devotions",
                    format!("required constellation {required:?} is absent"),
                );
            }
        }
        for forbidden in &self.devotions.forbidden {
            if layout_contains_constellation_fast(forbidden, constellations, Some(&layout)) {
                add(
                    "devotions",
                    format!("forbidden constellation {forbidden:?} is present"),
                );
            }
        }
        if let Some(expected) = &self.devotions.frozen_layout
            && &layout != expected
        {
            add(
                "devotions",
                format!(
                    "frozen final layout differs (expected {} stars, got {} stars)",
                    expected.len(),
                    layout.len()
                ),
            );
        }

        for (slot, state) in &self.gear.base {
            let actual = build.gear.items.get(slot).map(String::as_str);
            let ok = match state {
                CompiledSlotBase::Free => true,
                CompiledSlotBase::Frozen(expected) => actual == expected.as_deref(),
                CompiledSlotBase::Required(expected) => actual == Some(expected.as_str()),
            };
            if !ok {
                add("gear", format!("slot {slot:?} does not satisfy {state:?}"));
            }
        }
        for lock in &self.gear.legacy_locks {
            let lower = lock.fragment.to_ascii_lowercase();
            let count = build
                .gear
                .items
                .values()
                .filter(|path| {
                    items
                        .by_path
                        .get(*path)
                        .and_then(|id| items.items.get(*id as usize))
                        .is_some_and(|item| {
                            items.is_player_usable(&item.path)
                                && item.name.to_ascii_lowercase().contains(&lower)
                        })
                })
                .count() as u32;
            if count < lock.count {
                add(
                    "gear",
                    format!(
                        "lock {:?} needs {}, found {}",
                        lock.fragment, lock.count, count
                    ),
                );
            }
        }
        for (slot, expected) in &self.components.frozen {
            if build.gear.component.get(slot).map(String::as_str) != expected.as_deref() {
                add(
                    "components",
                    format!("slot {slot:?} is not frozen to {expected:?}"),
                );
            }
        }
        for (slot, expected) in &self.augments.frozen {
            if build.gear.augment.get(slot).map(String::as_str) != expected.as_deref() {
                add(
                    "augments",
                    format!("slot {slot:?} is not frozen to {expected:?}"),
                );
            }
        }
        if let CompiledAttributePolicy::FrozenToBaseline(expected) = self.attributes
            && build.attributes != expected
        {
            add(
                "attributes",
                format!("expected {:?}, got {:?}", expected, build.attributes),
            );
        }
        if let CompiledRotationPolicy::FrozenToBaseline {
            main_skill,
            buttons,
        } = &self.rotation
        {
            if &build.main_skill != main_skill {
                add(
                    "rotation",
                    format!(
                        "main skill is {:?}, expected {:?}",
                        build.main_skill, main_skill
                    ),
                );
            }
            let actual: BTreeSet<String> = trees
                .iter()
                .flat_map(|tree| tree.skills.iter())
                .filter(|skill| {
                    build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
                        && button_class(skill).is_button()
                })
                .map(|skill| skill.path.clone())
                .collect();
            let expected: BTreeSet<String> = buttons.iter().cloned().collect();
            if actual != expected {
                add(
                    "rotation",
                    "button skill set differs from the frozen baseline".to_string(),
                );
            }
        }
        report
    }
}

fn mastery_rank(build: &Build, trees: &[ClassTree], path: &str) -> Option<u16> {
    trees
        .iter()
        .position(|tree| tree.mastery.path == path)
        .map(|idx| build.mastery.get(idx).copied().unwrap_or(0))
}

fn build_layout(build: &Build, constellations: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut stars = build.devotions.stars.clone();
    stars.extend(
        build
            .devotions
            .constellations
            .iter()
            .flat_map(|path| constellations.get(path).into_iter().flatten().cloned()),
    );
    stars.sort();
    stars.dedup();
    stars
}

fn layout_contains_constellation_fast(
    constellation: &str,
    constellations: &HashMap<String, Vec<String>>,
    layout: Option<&[String]>,
) -> bool {
    let Some(stars) = constellations.get(constellation) else {
        return false;
    };
    let actual = layout.unwrap_or(&[]);
    stars.iter().all(|star| actual.binary_search(star).is_ok())
}

/// One violation of a compiled build policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyViolation {
    pub domain: &'static str,
    pub message: String,
}

impl std::fmt::Display for PolicyViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.domain, self.message)
    }
}

/// The result of checking one candidate against a compiled policy.
///
/// Policy violations are kept separate from game constraint deficits. A
/// frozen choice is a search rule, not a missing life or resistance value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyReport {
    pub violations: Vec<PolicyViolation>,
}

impl PolicyReport {
    pub fn feasible(&self) -> bool {
        self.violations.is_empty()
    }

    pub fn is_ok(&self) -> bool {
        self.feasible()
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why a user policy failed to compile. Every variant is a fail-closed
/// rejection; nothing is silently weakened.
#[derive(Debug, Clone, PartialEq)]
pub enum PolicyError {
    /// A `FrozenToBaseline` state was requested but no baseline was
    /// supplied. The state resolves to the baseline's concrete canonical
    /// state; without a baseline there is nothing to anchor to.
    FrozenToBaselineWithoutBaseline { domain: &'static str },
    /// A user name/fragment resolved to zero canonical IDs.
    UnknownName { domain: &'static str, name: String },
    /// A user name/fragment resolved to more than one canonical ID.
    AmbiguousName {
        domain: &'static str,
        name: String,
        candidates: Vec<String>,
    },
    /// Skill pin `min` exceeds `max` on the same skill.
    SkillMinExceedsMax { skill: String, min: u8, max: u8 },
    /// An exact pin disagrees with another pin on the same skill (or two
    /// exact pins disagree).
    SkillPinConflict { skill: String, kind: SkillPinKind },
    /// Required (> 0) and forbidden (= 0) on the same skill.
    SkillRequiredAndForbidden { skill: String },
    /// The same constellation is required AND forbidden.
    DevotionRequiredAndForbidden { constellation: String },
    /// A required constellation has stars missing from the frozen layout.
    DevotionRequiredAbsentFromFrozenLayout { constellation: String },
    /// A forbidden constellation has stars present in the frozen layout.
    DevotionForbiddenPresentInFrozenLayout { constellation: String },
    /// A frozen gear slot (anchored to the baseline item) also requires a
    /// different base item.
    GearFrozenSlotConflictsWithRequired { slot: Slot },
    /// The baseline's mastery-bar rank does not fit the hard-rank pin
    /// representation (the game cap is 50; a corrupt baseline).
    MasteryRankOutOfRange { rank: u16 },
    /// A slot name in the policy matches no equipment slot.
    UnknownSlot { name: String },
    /// A resolved required base item is not player-usable (P0-E).
    NotPlayerUsableItem { path: String },
    /// A required item belongs to a different equipment slot.
    RequiredGearWrongSlot {
        path: String,
        expected: Slot,
        actual: Slot,
    },
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyError::FrozenToBaselineWithoutBaseline { domain } => write!(
                f,
                "{domain} FrozenToBaseline requires a baseline; none was supplied"
            ),
            PolicyError::UnknownName { domain, name } => {
                write!(f, "unknown {domain} name/fragment {name:?}")
            }
            PolicyError::AmbiguousName {
                domain,
                name,
                candidates,
            } => write!(
                f,
                "ambiguous {domain} name/fragment {name:?} matches {} candidates: {}",
                candidates.len(),
                candidates.join(", ")
            ),
            PolicyError::SkillMinExceedsMax { skill, min, max } => {
                write!(f, "skill {skill}: minimum {min} exceeds maximum {max}")
            }
            PolicyError::SkillPinConflict { skill, kind } => {
                write!(f, "skill {skill}: pin {kind:?} conflicts with another pin")
            }
            PolicyError::SkillRequiredAndForbidden { skill } => {
                write!(f, "skill {skill}: required (> 0) and forbidden (= 0)")
            }
            PolicyError::DevotionRequiredAndForbidden { constellation } => {
                write!(f, "devotion {constellation}: required and forbidden")
            }
            PolicyError::DevotionRequiredAbsentFromFrozenLayout { constellation } => write!(
                f,
                "devotion {constellation}: required but absent from the frozen final layout"
            ),
            PolicyError::DevotionForbiddenPresentInFrozenLayout { constellation } => write!(
                f,
                "devotion {constellation}: forbidden but present in the frozen final layout"
            ),
            PolicyError::GearFrozenSlotConflictsWithRequired { slot } => write!(
                f,
                "gear slot {:?}: frozen to the baseline but a different base item is required",
                slot
            ),
            PolicyError::MasteryRankOutOfRange { rank } => {
                write!(
                    f,
                    "baseline mastery rank {rank} does not fit the u8 pin representation"
                )
            }
            PolicyError::UnknownSlot { name } => {
                write!(f, "unknown gear slot name {name:?}")
            }
            PolicyError::NotPlayerUsableItem { path } => {
                write!(f, "required base item {path} is not player-usable (P0-E)")
            }
            PolicyError::RequiredGearWrongSlot {
                path,
                expected,
                actual,
            } => write!(
                f,
                "required item {path} belongs to slot {actual:?}, not {expected:?}"
            ),
        }
    }
}

impl std::error::Error for PolicyError {}

// ---------------------------------------------------------------------------
// Compilation
// ---------------------------------------------------------------------------

/// The compile context: the baseline (when one exists) plus the canonical
/// ID universes of the search run.
pub struct PolicyCompile<'a> {
    /// The baseline build FrozenToBaseline states anchor to. `None` is
    /// itself fail-closed: any FrozenToBaseline state is an error.
    pub baseline: Option<&'a Build>,
    /// The two class trees of the search config (the allocatable skill
    /// universe).
    pub trees: &'a [ClassTree],
    pub items: &'a ItemDb,
    pub devotions: &'a DevotionDb,
}

/// Compile a user policy into the optimizer contract. Every user-facing
/// name/fragment resolves to a canonical ID here; the compiled policy
/// performs no further string matching. All contradictions and
/// unknown/ambiguous names fail closed.
pub fn compile(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledBuildPolicy, PolicyError> {
    let (gear, frozen_components, frozen_augments) = compile_gear(user, ctx)?;
    Ok(CompiledBuildPolicy {
        masteries: user.masteries,
        skills: compile_skills(user, ctx)?,
        devotions: compile_devotions(user, ctx)?,
        gear,
        components: compile_addons(&user.components, "components", &frozen_components, ctx)?,
        augments: compile_addons(&user.augments, "augments", &frozen_augments, ctx)?,
        attributes: compile_attributes(user, ctx)?,
        rotation: compile_rotation(user, ctx)?,
    })
}

/// The allocatable skill universe of the configured trees: every tree
/// skill plus the mastery bar.
fn allocatable_skills(trees: &[ClassTree]) -> impl Iterator<Item = &crate::skills::Skill> {
    trees
        .iter()
        .flat_map(|t| t.skills.iter().chain(std::iter::once(&t.mastery)))
}

/// Resolve a user skill name/fragment to a canonical skill path: exact
/// path match, else case-insensitive exact name match, else
/// case-insensitive name-substring match. Zero matches is unknown; more
/// than one is ambiguous — both fail. No fuzzy matching.
fn resolve_skill(query: &str, trees: &[ClassTree]) -> Result<String, PolicyError> {
    let all: Vec<&crate::skills::Skill> = allocatable_skills(trees).collect();
    if let Some(s) = all.iter().find(|s| s.path == query) {
        return Ok(s.path.clone());
    }
    let lower = query.to_ascii_lowercase();
    let exact: Vec<&crate::skills::Skill> = all
        .iter()
        .copied()
        .filter(|s| s.name.to_ascii_lowercase() == lower)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0].path.clone());
    }
    if exact.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "skill",
            name: query.to_string(),
            candidates: exact.into_iter().map(|s| s.path.clone()).collect(),
        });
    }
    let sub: Vec<&crate::skills::Skill> = all
        .iter()
        .copied()
        .filter(|s| s.name.to_ascii_lowercase().contains(&lower))
        .collect();
    if sub.len() == 1 {
        return Ok(sub[0].path.clone());
    }
    if sub.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "skill",
            name: query.to_string(),
            candidates: sub.into_iter().map(|s| s.path.clone()).collect(),
        });
    }
    Err(PolicyError::UnknownName {
        domain: "skill",
        name: query.to_string(),
    })
}

fn compile_skills(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledSkillPolicy, PolicyError> {
    let mut pins: BTreeMap<String, Vec<SkillPinKind>> = BTreeMap::new();
    if user.skills.frozen_to_baseline {
        let baseline = ctx
            .baseline
            .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "skills" })?;
        // The allocatable universe: the two class trees' skills plus their
        // mastery bars. Mastery-bar hard points live in `build.mastery`
        // (indexed by the class's position in the configured classes), NOT
        // in `skills.points` — the allocator's own split.
        for (tree_idx, tree) in ctx.trees.iter().enumerate() {
            let bar_rank = baseline.mastery.get(tree_idx).copied().unwrap_or(0);
            let bar_rank = u8::try_from(bar_rank)
                .map_err(|_| PolicyError::MasteryRankOutOfRange { rank: bar_rank })?;
            pins.entry(tree.mastery.path.clone())
                .or_default()
                .push(SkillPinKind::Exact(bar_rank));
            for skill in &tree.skills {
                let rank = baseline
                    .skills
                    .points
                    .get(&skill.path)
                    .copied()
                    .unwrap_or(0);
                pins.entry(skill.path.clone())
                    .or_default()
                    .push(SkillPinKind::Exact(rank));
            }
        }
    }
    for pin in &user.skills.pins {
        let path = resolve_skill(&pin.skill, ctx.trees)?;
        pins.entry(path.clone()).or_default().push(pin.kind);
    }
    // Validate every resolved skill's pin set as a whole (the FrozenToBaseline
    // pins participate like any other Exact pin).
    let mut out = BTreeMap::new();
    for (skill, kinds) in pins {
        validate_pin_set(&skill, &kinds)?;
        out.insert(skill, kinds);
    }
    Ok(CompiledSkillPolicy { pins: out })
}

/// Reject every unsatisfiable pin combination on one skill. Consistent
/// combinations keep ALL their pins — the compiled policy never collapses
/// two constraints into one and loses semantics (e.g. `Minimum(10)` AND
/// `Maximum(12)` is a range, not one of its bounds).
fn validate_pin_set(skill: &str, kinds: &[SkillPinKind]) -> Result<(), PolicyError> {
    use SkillPinKind::*;
    for (i, &a) in kinds.iter().enumerate() {
        for &b in &kinds[i + 1..] {
            match (a, b) {
                (Exact(x), Exact(y)) if x != y => {
                    return Err(PolicyError::SkillPinConflict {
                        skill: skill.to_string(),
                        kind: b,
                    });
                }
                (Exact(x), Minimum(m)) | (Minimum(m), Exact(x)) if x < m => {
                    return Err(PolicyError::SkillPinConflict {
                        skill: skill.to_string(),
                        kind: Exact(x),
                    });
                }
                (Exact(x), Maximum(m)) | (Maximum(m), Exact(x)) if x > m => {
                    return Err(PolicyError::SkillPinConflict {
                        skill: skill.to_string(),
                        kind: Exact(x),
                    });
                }
                (Exact(0), Required) | (Required, Exact(0)) => {
                    return Err(PolicyError::SkillRequiredAndForbidden {
                        skill: skill.to_string(),
                    });
                }
                (Exact(x), Forbidden) | (Forbidden, Exact(x)) if x != 0 => {
                    return Err(PolicyError::SkillPinConflict {
                        skill: skill.to_string(),
                        kind: Forbidden,
                    });
                }
                (Minimum(m), Maximum(x)) | (Maximum(x), Minimum(m)) if m > x => {
                    return Err(PolicyError::SkillMinExceedsMax {
                        skill: skill.to_string(),
                        min: m,
                        max: x,
                    });
                }
                (Minimum(_), Forbidden) | (Forbidden, Minimum(_)) => {
                    return Err(PolicyError::SkillRequiredAndForbidden {
                        skill: skill.to_string(),
                    });
                }
                (Required, Forbidden) | (Forbidden, Required) => {
                    return Err(PolicyError::SkillRequiredAndForbidden {
                        skill: skill.to_string(),
                    });
                }
                (Maximum(x), Forbidden) | (Forbidden, Maximum(x)) if x > 0 => {
                    return Err(PolicyError::SkillPinConflict {
                        skill: skill.to_string(),
                        kind: Forbidden,
                    });
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Resolve a user constellation name/fragment to a canonical constellation
/// path: exact path match, else case-insensitive exact display-name match,
/// else case-insensitive name-substring match. Zero matches is unknown;
/// more than one is ambiguous (e.g. the Crossroads variants share the
/// display name "Crossroads") — both fail.
fn resolve_devotion(query: &str, devotions: &DevotionDb) -> Result<String, PolicyError> {
    if devotions.constellations.contains_key(query) {
        return Ok(query.to_string());
    }
    let lower = query.to_ascii_lowercase();
    let matches: Vec<(&String, &String)> = devotions
        .names
        .iter()
        .filter(|(_, n)| n.to_ascii_lowercase() == lower)
        .collect();
    if matches.len() == 1 {
        return Ok(matches[0].0.clone());
    }
    if matches.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "devotion",
            name: query.to_string(),
            candidates: matches.into_iter().map(|(p, _)| p.clone()).collect(),
        });
    }
    let sub: Vec<(&String, &String)> = devotions
        .names
        .iter()
        .filter(|(_, n)| n.to_ascii_lowercase().contains(&lower))
        .collect();
    if sub.len() == 1 {
        return Ok(sub[0].0.clone());
    }
    if sub.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "devotion",
            name: query.to_string(),
            candidates: sub.into_iter().map(|(p, _)| p.clone()).collect(),
        });
    }
    Err(PolicyError::UnknownName {
        domain: "devotion",
        name: query.to_string(),
    })
}

/// The baseline's final layout as a sorted canonical star set: the
/// baseline's explicit stars, or every star of its completed
/// constellations (mapped through the devotion db).
fn baseline_layout(baseline: &Build, devotions: &DevotionDb) -> Vec<String> {
    let mut stars: Vec<String> = if !baseline.devotions.stars.is_empty() {
        baseline.devotions.stars.clone()
    } else {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for path in &baseline.devotions.constellations {
            if seen.insert(path.as_str())
                && let Some(stars) = devotions.constellations.get(path)
            {
                out.extend(stars.iter().cloned());
            }
        }
        out
    };
    stars.sort();
    stars.dedup();
    stars
}

fn compile_devotions(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledDevotionPolicy, PolicyError> {
    let mut required = BTreeSet::new();
    for name in &user.devotions.required {
        let path = resolve_devotion(name, ctx.devotions)?;
        required.insert(path);
    }
    let mut forbidden = BTreeSet::new();
    for name in &user.devotions.forbidden {
        let path = resolve_devotion(name, ctx.devotions)?;
        forbidden.insert(path);
    }
    if let Some(c) = required.intersection(&forbidden).next() {
        return Err(PolicyError::DevotionRequiredAndForbidden {
            constellation: c.clone(),
        });
    }
    let frozen_layout = if user.devotions.frozen_to_baseline {
        let baseline = ctx
            .baseline
            .ok_or(PolicyError::FrozenToBaselineWithoutBaseline {
                domain: "devotions",
            })?;
        let layout = baseline_layout(baseline, ctx.devotions);
        for c in &required {
            if let Some(stars) = ctx.devotions.constellations.get(c)
                && stars.iter().any(|s| !layout.contains(s))
            {
                return Err(PolicyError::DevotionRequiredAbsentFromFrozenLayout {
                    constellation: c.clone(),
                });
            }
        }
        for c in &forbidden {
            if let Some(stars) = ctx.devotions.constellations.get(c)
                && stars.iter().any(|s| layout.contains(s))
            {
                return Err(PolicyError::DevotionForbiddenPresentInFrozenLayout {
                    constellation: c.clone(),
                });
            }
        }
        Some(layout)
    } else {
        None
    };
    Ok(CompiledDevotionPolicy {
        required,
        forbidden,
        frozen_layout,
    })
}

fn parse_slot(name: &str) -> Result<Slot, PolicyError> {
    crate::items::SLOTS
        .iter()
        .copied()
        .find(|s| s.name().eq_ignore_ascii_case(name))
        .ok_or_else(|| PolicyError::UnknownSlot {
            name: name.to_string(),
        })
}

/// Resolve a user base-item name/fragment to a canonical item path: exact
/// path match, else case-insensitive exact name match, else
/// case-insensitive name-substring match over the base gear records.
/// Zero matches is unknown; more than one is ambiguous. The resolved item
/// must be player-usable (P0-E) — the hook B2's enforcement consumes via
/// `ItemDb::is_player_usable`.
fn resolve_item(query: &str, items: &ItemDb) -> Result<String, PolicyError> {
    if let Some(item) = items.items.iter().find(|i| i.path == query) {
        return Ok(item.path.clone());
    }
    let lower = query.to_ascii_lowercase();
    let exact: Vec<&crate::items::Item> = items
        .items
        .iter()
        .filter(|i| i.name.to_ascii_lowercase() == lower)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0].path.clone());
    }
    if exact.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "item",
            name: query.to_string(),
            candidates: exact.into_iter().map(|i| i.path.clone()).collect(),
        });
    }
    let sub: Vec<&crate::items::Item> = items
        .items
        .iter()
        .filter(|i| i.name.to_ascii_lowercase().contains(&lower))
        .collect();
    if sub.len() == 1 {
        return Ok(sub[0].path.clone());
    }
    if sub.len() > 1 {
        return Err(PolicyError::AmbiguousName {
            domain: "item",
            name: query.to_string(),
            candidates: sub.into_iter().map(|i| i.path.clone()).collect(),
        });
    }
    Err(PolicyError::UnknownName {
        domain: "item",
        name: query.to_string(),
    })
}

/// Compile the gear domain. Returns the compiled gear policy plus the
/// slots whose whole-slot freeze pins the components and augments domains.
fn compile_gear(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<(CompiledGearPolicy, BTreeSet<Slot>, BTreeSet<Slot>), PolicyError> {
    let mut base: BTreeMap<Slot, CompiledSlotBase> = BTreeMap::new();
    let mut frozen_components: BTreeSet<Slot> = BTreeSet::new();
    let mut frozen_augments: BTreeSet<Slot> = BTreeSet::new();
    for (name, slot_policy) in &user.gear.slots {
        let slot = parse_slot(name)?;
        let mut frozen_anchor: Option<Option<String>> = None;
        match slot_policy.base {
            SlotBaseState::Free => {}
            SlotBaseState::Frozen | SlotBaseState::BaseFrozen => {
                let baseline = ctx
                    .baseline
                    .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
                frozen_anchor = Some(baseline.gear.items.get(&slot).cloned());
                if slot_policy.base == SlotBaseState::Frozen {
                    frozen_components.insert(slot);
                    frozen_augments.insert(slot);
                }
            }
        }
        if let Some(required) = &slot_policy.required {
            let path = resolve_item(required, ctx.items)?;
            if !ctx.items.is_player_usable(&path) {
                return Err(PolicyError::NotPlayerUsableItem { path });
            }
            let item = ctx
                .items
                .by_path
                .get(&path)
                .and_then(|id| ctx.items.items.get(*id as usize))
                .ok_or_else(|| PolicyError::UnknownName {
                    domain: "item",
                    name: path.clone(),
                })?;
            if !crate::items::item_fills_slot(item, slot) {
                return Err(PolicyError::RequiredGearWrongSlot {
                    path,
                    expected: slot,
                    actual: item.slot,
                });
            }
            let state = match &frozen_anchor {
                Some(anchor) => {
                    if anchor.as_deref() != Some(path.as_str()) {
                        return Err(PolicyError::GearFrozenSlotConflictsWithRequired { slot });
                    }
                    CompiledSlotBase::Frozen(anchor.clone())
                }
                None => CompiledSlotBase::Required(path),
            };
            base.insert(slot, state);
        } else if let Some(anchor) = frozen_anchor {
            base.insert(slot, CompiledSlotBase::Frozen(anchor));
        }
    }
    Ok((
        CompiledGearPolicy {
            base,
            legacy_locks: user.gear.legacy_locks.clone(),
        },
        frozen_components,
        frozen_augments,
    ))
}

/// Compile the components or augments domain: the user's frozen slots plus
/// the whole-slot-frozen slots from the gear domain (`extra`), anchored to
/// the baseline's addon in each slot.
fn compile_addons(
    user: &AddonPolicy,
    domain: &'static str,
    extra: &BTreeSet<Slot>,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledAddonPolicy, PolicyError> {
    let baseline = if user.frozen.is_empty() && extra.is_empty() {
        None
    } else {
        Some(
            ctx.baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain })?,
        )
    };
    let mut frozen = BTreeMap::new();
    for name in &user.frozen {
        let slot = parse_slot(name)?;
        if frozen.contains_key(&slot) {
            continue;
        }
        let path = match domain {
            "components" => baseline.and_then(|b| b.gear.component.get(&slot).cloned()),
            _ => baseline.and_then(|b| b.gear.augment.get(&slot).cloned()),
        };
        frozen.insert(slot, path);
    }
    for &slot in extra {
        if frozen.contains_key(&slot) {
            continue;
        }
        let path = match domain {
            "components" => baseline.and_then(|b| b.gear.component.get(&slot).cloned()),
            _ => baseline.and_then(|b| b.gear.augment.get(&slot).cloned()),
        };
        frozen.insert(slot, path);
    }
    Ok(CompiledAddonPolicy { frozen })
}

fn compile_attributes(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledAttributePolicy, PolicyError> {
    match user.attributes {
        AttributePolicy::Free => Ok(CompiledAttributePolicy::Free),
        AttributePolicy::FrozenToBaseline => {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline {
                    domain: "attributes",
                })?;
            Ok(CompiledAttributePolicy::FrozenToBaseline(
                baseline.attributes,
            ))
        }
    }
}

fn compile_rotation(
    user: &UserPolicy,
    ctx: &PolicyCompile<'_>,
) -> Result<CompiledRotationPolicy, PolicyError> {
    match user.rotation {
        RotationPolicy::Free => Ok(CompiledRotationPolicy::Free),
        RotationPolicy::FrozenToBaseline => {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "rotation" })?;
            let by_path: HashMap<&str, &crate::skills::Skill> = allocatable_skills(ctx.trees)
                .map(|s| (s.path.as_str(), s))
                .collect();
            let mut buttons: Vec<String> = baseline
                .skills
                .points
                .iter()
                .filter(|(_, points)| **points > 0)
                .filter_map(|(path, _)| {
                    by_path
                        .get(path.as_str())
                        .copied()
                        .filter(|s| button_class(s).is_button())
                        .map(|s| s.path.clone())
                })
                .collect();
            buttons.sort();
            Ok(CompiledRotationPolicy::FrozenToBaseline {
                main_skill: baseline.main_skill.clone(),
                buttons,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::build_spec::DevotionSet;
    use crate::devotions::DevotionDb;
    use crate::items::{Classification, Item};
    use crate::skills::Skill;

    fn skill(path: &str, name: &str) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: name.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 40,
            ultimate: 40,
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
            clear_meta: crate::clear::ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    fn mastery(path: &str) -> Skill {
        let mut s = skill(path, path);
        s.type_name = "Skill_Mastery".to_string();
        s
    }

    fn tree(id: u8, name: &str, skills: Vec<Skill>) -> ClassTree {
        ClassTree {
            id,
            name: name.to_string(),
            mastery: mastery(&format!("trees/{name}-mastery")),
            skills,
        }
    }

    fn item(path: &str, name: &str, slot: Slot) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: name.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Magical,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            mastery_bonuses: vec![],
            skill_modifiers: vec![],
            pet_bonus: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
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

    fn items_db(items: Vec<Item>) -> ItemDb {
        let mut by_path = HashMap::new();
        for (id, it) in items.iter().enumerate() {
            by_path.insert(it.path.clone(), id as u32);
        }
        let mut by_slot: [Vec<u32>; 14] = std::array::from_fn(|_| Vec::new());
        for (id, it) in items.iter().enumerate() {
            by_slot[crate::items::slot_index(it.slot)].push(id as u32);
        }
        ItemDb {
            items,
            by_path,
            augments: vec![],
            components: vec![],
            prefixes: vec![],
            suffixes: vec![],
            relic_bonuses: vec![],
            relic_bonus_tables: HashMap::new(),
            by_slot,
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: crate::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        }
    }

    fn devotion_db(constellations: &[(&str, Vec<&str>)], names: &[(&str, &str)]) -> DevotionDb {
        DevotionDb {
            constellations: constellations
                .iter()
                .map(|(path, stars)| {
                    (
                        path.to_string(),
                        stars.iter().map(|s| s.to_string()).collect(),
                    )
                })
                .collect(),
            names: names
                .iter()
                .map(|(path, name)| (path.to_string(), name.to_string()))
                .collect(),
            star_stats: HashMap::new(),
            affinity: HashMap::new(),
            procs: HashMap::new(),
        }
    }

    /// Two trees (Grenado + Blast Shield; Fireball + Fiery Aura), three
    /// base items (Salvo Helm / Aegis Crown / Dune Walkers), two
    /// constellations (Behemoth: 2 stars, Ulzaad: 1 star).
    fn fixture_context() -> (Vec<ClassTree>, ItemDb, DevotionDb) {
        let trees = vec![
            tree(
                1,
                "A",
                vec![
                    skill("skills/a1", "Grenado"),
                    skill("skills/a2", "Blast Shield"),
                ],
            ),
            tree(
                2,
                "B",
                vec![
                    skill("skills/b1", "Fireball"),
                    skill("skills/b2", "Fiery Aura"),
                ],
            ),
        ];
        let items = items_db(vec![
            item("items/head-1", "Salvo Helm", Slot::Head),
            item("items/head-2", "Aegis Crown", Slot::Head),
            item("items/boots-1", "Dune Walkers", Slot::Feet),
        ]);
        let devotions = devotion_db(
            &[
                ("const/behemoth", vec!["star/beh1", "star/beh2"]),
                ("const/ulzaad", vec!["star/ulz1"]),
            ],
            &[("const/behemoth", "Behemoth"), ("const/ulzaad", "Ulzaad")],
        );
        (trees, items, devotions)
    }

    fn base_ctx<'a>(
        trees: &'a [ClassTree],
        items: &'a ItemDb,
        devotions: &'a DevotionDb,
        baseline: Option<&'a Build>,
    ) -> PolicyCompile<'a> {
        PolicyCompile {
            baseline,
            trees,
            items,
            devotions,
        }
    }

    fn baseline_build() -> Build {
        let mut b = Build {
            classes: [1, 2],
            mastery: [0, 0],
            attributes: [40, 30, 20],
            ..Default::default()
        };
        b.skills.points.insert("skills/a1".to_string(), 16);
        b.skills.points.insert("skills/b1".to_string(), 4);
        b.devotions = DevotionSet {
            constellations: vec!["const/behemoth".to_string()],
            stars: vec![],
            points_spent: 2,
        };
        b.gear.items.insert(Slot::Head, "items/head-1".to_string());
        b.main_skill = Some("skills/a1".to_string());
        b
    }

    fn compile_ok(user: &UserPolicy, ctx: &PolicyCompile<'_>) -> CompiledBuildPolicy {
        compile(user, ctx).expect("policy must compile")
    }

    fn compile_err(user: &UserPolicy, ctx: &PolicyCompile<'_>) -> PolicyError {
        compile(user, ctx).expect_err("policy must be rejected")
    }

    #[test]
    fn is_valid_matches_validate_for_all_compiled_domains() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let constellations = devotions.constellations.clone();
        let policy = CompiledBuildPolicy {
            masteries: MasteryPolicy::Fixed([1, 2]),
            skills: CompiledSkillPolicy {
                pins: [("skills/a1".to_string(), vec![SkillPinKind::Exact(16)])]
                    .into_iter()
                    .collect(),
            },
            devotions: CompiledDevotionPolicy {
                required: BTreeSet::new(),
                forbidden: BTreeSet::new(),
                frozen_layout: Some(vec!["star/beh1".to_string(), "star/beh2".to_string()]),
            },
            gear: CompiledGearPolicy {
                base: [(
                    Slot::Head,
                    CompiledSlotBase::Frozen(Some("items/head-1".to_string())),
                )]
                .into_iter()
                .collect(),
                legacy_locks: Vec::new(),
            },
            components: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            augments: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            attributes: CompiledAttributePolicy::FrozenToBaseline([40, 30, 20]),
            rotation: CompiledRotationPolicy::Free,
        };
        let mut candidates = vec![baseline.clone()];
        let mut changed = baseline.clone();
        changed.classes = [2, 1];
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed.skills.points.insert("skills/a1".to_string(), 15);
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed.devotions.stars = vec!["star/beh1".to_string()];
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed
            .gear
            .items
            .insert(Slot::Head, "items/head-2".to_string());
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed.attributes = [41, 30, 20];
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed
            .gear
            .component
            .insert(Slot::Head, "component/x".to_string());
        candidates.push(changed);
        let mut changed = baseline.clone();
        changed
            .gear
            .augment
            .insert(Slot::Head, "augment/x".to_string());
        candidates.push(changed);

        for candidate in &candidates {
            assert_eq!(
                policy.is_valid(candidate, &items, &trees, &constellations),
                policy
                    .validate(candidate, &items, &trees, &constellations)
                    .feasible(),
                "fast and diagnostic policy checks disagree for {candidate:?}"
            );
        }

        // Free slots must stay equivalent too. In particular, a Free gear
        // state is not an implicit empty-slot requirement.
        let free = CompiledBuildPolicy {
            gear: CompiledGearPolicy {
                base: [(Slot::Head, CompiledSlotBase::Free)].into_iter().collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut free_candidate = baseline;
        free_candidate
            .gear
            .items
            .insert(Slot::Head, "items/head-2".to_string());
        assert_eq!(
            free.is_valid(&free_candidate, &items, &trees, &constellations),
            free.validate(&free_candidate, &items, &trees, &constellations)
                .feasible()
        );
        assert!(free.is_valid(&free_candidate, &items, &trees, &constellations));
    }

    #[test]
    fn non_empty_frozen_devotion_layout_is_checked_by_both_paths() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let policy = CompiledBuildPolicy {
            devotions: CompiledDevotionPolicy {
                frozen_layout: Some(vec!["star/beh1".to_string(), "star/beh2".to_string()]),
                ..Default::default()
            },
            ..Default::default()
        };
        let constellations = devotions.constellations.clone();
        assert!(policy.is_valid(&baseline, &items, &trees, &constellations));
        let mut missing = baseline;
        missing.devotions.constellations.clear();
        missing.devotions.stars = vec!["star/beh1".to_string()];
        assert!(!policy.is_valid(&missing, &items, &trees, &constellations));
        assert_eq!(
            policy.is_valid(&missing, &items, &trees, &constellations),
            policy
                .validate(&missing, &items, &trees, &constellations)
                .feasible()
        );
    }

    #[test]
    fn partial_policy_check_defers_aggregate_lock_count() {
        let (trees, items, devotions) = fixture_context();
        let mut build = Build::default();
        build
            .gear
            .items
            .insert(Slot::Head, "items/head-2".to_string());
        let policy = CompiledBuildPolicy {
            gear: CompiledGearPolicy {
                legacy_locks: vec![LockSpec {
                    fragment: "e".to_string(),
                    count: 2,
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(policy.is_valid_partial(&build, &items, &trees, &devotions.constellations));
        assert!(!policy.is_valid(&build, &items, &trees, &devotions.constellations));
        build
            .gear
            .items
            .insert(Slot::Feet, "items/boots-1".to_string());
        assert!(policy.is_valid(&build, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn default_user_policy_compiles_to_unrestricted() {
        let (trees, items, devotions) = fixture_context();
        let compiled = compile_ok(
            &UserPolicy::default(),
            &base_ctx(&trees, &items, &devotions, None),
        );
        assert_eq!(compiled.masteries, MasteryPolicy::Free);
        assert!(compiled.skills.pins.is_empty());
        assert!(compiled.devotions.required.is_empty());
        assert!(compiled.devotions.forbidden.is_empty());
        assert!(compiled.devotions.frozen_layout.is_none());
        assert!(compiled.gear.base.is_empty());
        assert!(compiled.gear.legacy_locks.is_empty());
        assert!(compiled.components.frozen.is_empty());
        assert!(compiled.augments.frozen.is_empty());
        assert_eq!(compiled.attributes, CompiledAttributePolicy::Free);
        assert_eq!(compiled.rotation, CompiledRotationPolicy::Free);
    }

    #[test]
    fn every_skill_pin_kind_resolves_to_canonical_ids() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Exact(16),
                    },
                    SkillPin {
                        skill: "Blast Shield".to_string(),
                        kind: SkillPinKind::Minimum(10),
                    },
                    SkillPin {
                        skill: "skills/b1".to_string(),
                        kind: SkillPinKind::Maximum(4),
                    },
                    SkillPin {
                        skill: "Fireball".to_string(),
                        kind: SkillPinKind::Required,
                    },
                    SkillPin {
                        skill: "skills/b2".to_string(),
                        kind: SkillPinKind::Forbidden,
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(compiled.skills.pins.len(), 4);
        assert_eq!(
            compiled.skills.pins.get("skills/a1"),
            Some(&vec![SkillPinKind::Exact(16)])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/a2"),
            Some(&vec![SkillPinKind::Minimum(10)])
        );
        // Required and Forbidden keep their own kinds (not folded into
        // min/max), so B2 can distinguish >0 from >=n.
        assert_eq!(
            compiled.skills.pins.get("skills/b1"),
            Some(&vec![SkillPinKind::Maximum(4), SkillPinKind::Required])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/b2"),
            Some(&vec![SkillPinKind::Forbidden])
        );
        // The compiled policy holds canonical paths only, never the user
        // fragments.
        assert!(!compiled.skills.pins.contains_key("Grenado"));
    }

    #[test]
    fn skill_min_greater_than_max_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Minimum(16),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Maximum(10),
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::SkillMinExceedsMax {
                skill: "skills/a1".to_string(),
                min: 16,
                max: 10
            }
        );
    }

    #[test]
    fn exact_pin_disagreeing_with_minimum_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Exact(16),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Minimum(17),
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::SkillPinConflict {
                skill: "skills/a1".to_string(),
                kind: SkillPinKind::Exact(16)
            }
        );
    }

    #[test]
    fn exact_pin_disagreeing_with_maximum_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Exact(16),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Maximum(15),
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::SkillPinConflict {
                skill: "skills/a1".to_string(),
                kind: SkillPinKind::Exact(16)
            }
        );
    }

    #[test]
    fn required_and_forbidden_on_the_same_skill_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Fireball".to_string(),
                        kind: SkillPinKind::Required,
                    },
                    SkillPin {
                        skill: "Fireball".to_string(),
                        kind: SkillPinKind::Forbidden,
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::SkillRequiredAndForbidden {
                skill: "skills/b1".to_string()
            }
        );
    }

    #[test]
    fn exact_zero_with_required_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Fireball".to_string(),
                        kind: SkillPinKind::Exact(0),
                    },
                    SkillPin {
                        skill: "Fireball".to_string(),
                        kind: SkillPinKind::Required,
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::SkillRequiredAndForbidden {
                skill: "skills/b1".to_string()
            }
        );
    }

    #[test]
    fn consistent_pins_coexist_on_one_skill() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Exact(16),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Minimum(10),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Maximum(16),
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(
            compiled.skills.pins.get("skills/a1"),
            Some(&vec![
                SkillPinKind::Exact(16),
                SkillPinKind::Minimum(10),
                SkillPinKind::Maximum(16)
            ])
        );
    }

    #[test]
    fn min_max_range_coexists_on_one_skill() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Minimum(10),
                    },
                    SkillPin {
                        skill: "Grenado".to_string(),
                        kind: SkillPinKind::Maximum(12),
                    },
                ],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(
            compiled.skills.pins.get("skills/a1"),
            Some(&vec![SkillPinKind::Minimum(10), SkillPinKind::Maximum(12)])
        );
    }

    #[test]
    fn ambiguous_skill_fragment_fails() {
        let (trees, items, devotions) = fixture_context();
        // "Fi" matches Fireball and Fiery Aura.
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![SkillPin {
                    skill: "Fi".to_string(),
                    kind: SkillPinKind::Required,
                }],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        match compile_err(&user, &base_ctx(&trees, &items, &devotions, None)) {
            PolicyError::AmbiguousName {
                domain: "skill",
                name,
                candidates,
            } => {
                assert_eq!(name, "Fi");
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("expected ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn unknown_skill_name_fails() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![SkillPin {
                    skill: "Not A Skill".to_string(),
                    kind: SkillPinKind::Required,
                }],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::UnknownName {
                domain: "skill",
                name: "Not A Skill".to_string()
            }
        );
    }

    #[test]
    fn skills_frozen_to_baseline_pins_every_allocatable_skill() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline.mastery = [5, 0];
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![],
                frozen_to_baseline: true,
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        // 2 mastery bars + 4 tree skills. The mastery-bar pin reads the
        // baseline's `mastery` bucket (the allocator's own split), never
        // `skills.points`.
        assert_eq!(compiled.skills.pins.len(), 6);
        assert_eq!(
            compiled.skills.pins.get("trees/A-mastery"),
            Some(&vec![SkillPinKind::Exact(5)])
        );
        assert_eq!(
            compiled.skills.pins.get("trees/B-mastery"),
            Some(&vec![SkillPinKind::Exact(0)])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/a1"),
            Some(&vec![SkillPinKind::Exact(16)])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/a2"),
            Some(&vec![SkillPinKind::Exact(0)])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/b1"),
            Some(&vec![SkillPinKind::Exact(4)])
        );
        assert_eq!(
            compiled.skills.pins.get("skills/b2"),
            Some(&vec![SkillPinKind::Exact(0)])
        );
    }

    #[test]
    fn skills_frozen_to_baseline_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![],
                frozen_to_baseline: true,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline { domain: "skills" }
        );
    }

    #[test]
    fn skills_frozen_to_baseline_conflicting_user_pin_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![SkillPin {
                    skill: "Grenado".to_string(),
                    kind: SkillPinKind::Exact(12),
                }],
                frozen_to_baseline: true,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(
                &user,
                &base_ctx(&trees, &items, &devotions, Some(&baseline))
            ),
            PolicyError::SkillPinConflict {
                skill: "skills/a1".to_string(),
                kind: SkillPinKind::Exact(12)
            }
        );
    }

    #[test]
    fn devotion_required_and_forbidden_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Behemoth".to_string()],
                forbidden: vec!["const/behemoth".to_string()],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::DevotionRequiredAndForbidden {
                constellation: "const/behemoth".to_string()
            }
        );
    }

    #[test]
    fn devotion_required_and_forbidden_resolve_by_name_and_path() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Ulzaad".to_string()],
                forbidden: vec!["const/behemoth".to_string()],
                frozen_to_baseline: false,
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(
            compiled.devotions.required,
            BTreeSet::from(["const/ulzaad".to_string()])
        );
        assert_eq!(
            compiled.devotions.forbidden,
            BTreeSet::from(["const/behemoth".to_string()])
        );
        assert!(compiled.devotions.frozen_layout.is_none());
    }

    #[test]
    fn ambiguous_devotion_name_fails() {
        let (trees, items, devotions) = fixture_context();
        let mut devotions = devotions;
        devotions
            .names
            .insert("const/ulzaad".to_string(), "Behemoth".to_string());
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Behemoth".to_string()],
                ..Default::default()
            },
            ..Default::default()
        };
        match compile_err(&user, &base_ctx(&trees, &items, &devotions, None)) {
            PolicyError::AmbiguousName {
                domain: "devotion",
                name,
                candidates,
            } => {
                assert_eq!(name, "Behemoth");
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("expected ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn unknown_devotion_name_fails() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Not A Constellation".to_string()],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::UnknownName {
                domain: "devotion",
                name: "Not A Constellation".to_string()
            }
        );
    }

    #[test]
    fn devotion_frozen_layout_uses_the_baseline_final_layout() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.devotions.frozen_layout,
            Some(vec!["star/beh1".to_string(), "star/beh2".to_string()])
        );
    }

    #[test]
    fn devotion_frozen_layout_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline {
                domain: "devotions"
            }
        );
    }

    #[test]
    fn devotion_required_absent_from_frozen_layout_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Ulzaad".to_string()],
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(
                &user,
                &base_ctx(&trees, &items, &devotions, Some(&baseline))
            ),
            PolicyError::DevotionRequiredAbsentFromFrozenLayout {
                constellation: "const/ulzaad".to_string()
            }
        );
    }

    #[test]
    fn devotion_forbidden_present_in_frozen_layout_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                forbidden: vec!["Behemoth".to_string()],
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(
                &user,
                &base_ctx(&trees, &items, &devotions, Some(&baseline))
            ),
            PolicyError::DevotionForbiddenPresentInFrozenLayout {
                constellation: "const/behemoth".to_string()
            }
        );
    }

    #[test]
    fn devotion_required_in_frozen_layout_is_consistent() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            devotions: DevotionPolicy {
                required: vec!["Behemoth".to_string()],
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.devotions.required,
            BTreeSet::from(["const/behemoth".to_string()])
        );
        assert_eq!(
            compiled.devotions.frozen_layout,
            Some(vec!["star/beh1".to_string(), "star/beh2".to_string()])
        );
    }

    #[test]
    fn gear_required_base_resolves_by_name_and_path() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([
                    (
                        "Head".to_string(),
                        SlotGearPolicy {
                            base: SlotBaseState::Free,
                            required: Some("Salvo Helm".to_string()),
                        },
                    ),
                    (
                        "Feet".to_string(),
                        SlotGearPolicy {
                            base: SlotBaseState::Free,
                            required: Some("items/boots-1".to_string()),
                        },
                    ),
                ]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(
            compiled.gear.base.get(&Slot::Head),
            Some(&CompiledSlotBase::Required("items/head-1".to_string()))
        );
        assert_eq!(
            compiled.gear.base.get(&Slot::Feet),
            Some(&CompiledSlotBase::Required("items/boots-1".to_string()))
        );
    }

    #[test]
    fn gear_required_base_that_is_not_player_usable_fails_closed() {
        let (trees, mut items, devotions) = fixture_context();
        items.not_player_usable.insert("items/head-2".to_string());
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Free,
                        required: Some("Aegis Crown".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::NotPlayerUsableItem {
                path: "items/head-2".to_string()
            }
        );
    }

    #[test]
    fn gear_required_base_in_wrong_slot_fails_at_compile_time() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Free,
                        required: Some("items/boots-1".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::RequiredGearWrongSlot {
                path: "items/boots-1".to_string(),
                expected: Slot::Head,
                actual: Slot::Feet,
            }
        );
    }

    #[test]
    fn ambiguous_item_fragment_fails() {
        let (trees, items, devotions) = fixture_context();
        // "l" matches "Salvo Helm" and "Dune Walkers" (substring over item
        // names only — slot names are never part of item resolution).
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Free,
                        required: Some("l".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        match compile_err(&user, &base_ctx(&trees, &items, &devotions, None)) {
            PolicyError::AmbiguousName { domain: "item", .. } => {}
            other => panic!("expected ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn unknown_item_fragment_fails() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Free,
                        required: Some("Not An Item".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::UnknownName {
                domain: "item",
                name: "Not An Item".to_string()
            }
        );
    }

    #[test]
    fn unknown_slot_name_fails() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Boots".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::BaseFrozen,
                        required: None,
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::UnknownSlot {
                name: "Boots".to_string()
            }
        );
    }

    #[test]
    fn gear_base_frozen_anchors_to_the_baseline_item() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::BaseFrozen,
                        required: None,
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.gear.base.get(&Slot::Head),
            Some(&CompiledSlotBase::Frozen(Some("items/head-1".to_string())))
        );
        // Addon layers stay free.
        assert!(!compiled.components.frozen.contains_key(&Slot::Head));
        assert!(!compiled.augments.frozen.contains_key(&Slot::Head));
    }

    #[test]
    fn gear_frozen_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::BaseFrozen,
                        required: None,
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" }
        );
    }

    #[test]
    fn whole_slot_frozen_expands_into_component_and_augment_pins() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline
            .gear
            .component
            .insert(Slot::Head, "comp/x".to_string());
        baseline
            .gear
            .augment
            .insert(Slot::Head, "aug/y".to_string());
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Frozen,
                        required: None,
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.gear.base.get(&Slot::Head),
            Some(&CompiledSlotBase::Frozen(Some("items/head-1".to_string())))
        );
        assert_eq!(
            compiled.components.frozen.get(&Slot::Head),
            Some(&Some("comp/x".to_string()))
        );
        assert_eq!(
            compiled.augments.frozen.get(&Slot::Head),
            Some(&Some("aug/y".to_string()))
        );
    }

    #[test]
    fn frozen_gear_slot_plus_incompatible_required_base_is_rejected() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Frozen,
                        required: Some("Aegis Crown".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(
                &user,
                &base_ctx(&trees, &items, &devotions, Some(&baseline))
            ),
            PolicyError::GearFrozenSlotConflictsWithRequired { slot: Slot::Head }
        );
    }

    #[test]
    fn frozen_gear_slot_plus_same_required_base_is_consistent() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Frozen,
                        required: Some("Salvo Helm".to_string()),
                    },
                )]),
                legacy_locks: vec![],
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.gear.base.get(&Slot::Head),
            Some(&CompiledSlotBase::Frozen(Some("items/head-1".to_string())))
        );
        // Whole-slot frozen still pins the addon layers.
        assert!(compiled.components.frozen.contains_key(&Slot::Head));
        assert!(compiled.augments.frozen.contains_key(&Slot::Head));
    }

    #[test]
    fn components_and_augments_frozen_anchor_to_the_baseline_addons() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline
            .gear
            .component
            .insert(Slot::Head, "comp/x".to_string());
        let user = UserPolicy {
            components: AddonPolicy {
                frozen: vec!["Head".to_string()],
            },
            augments: AddonPolicy {
                frozen: vec!["Feet".to_string()],
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.components.frozen.get(&Slot::Head),
            Some(&Some("comp/x".to_string()))
        );
        // Feet has no augment in the baseline: frozen-empty.
        assert_eq!(compiled.augments.frozen.get(&Slot::Feet), Some(&None));
    }

    #[test]
    fn addons_frozen_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            components: AddonPolicy {
                frozen: vec!["Head".to_string()],
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline {
                domain: "components"
            }
        );
    }

    #[test]
    fn attributes_frozen_compiles_to_the_baseline_distribution() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            attributes: AttributePolicy::FrozenToBaseline,
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.attributes,
            CompiledAttributePolicy::FrozenToBaseline([40, 30, 20])
        );
    }

    #[test]
    fn attributes_frozen_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            attributes: AttributePolicy::FrozenToBaseline,
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline {
                domain: "attributes"
            }
        );
    }

    #[test]
    fn rotation_frozen_compiles_the_baseline_rotation_state() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            rotation: RotationPolicy::FrozenToBaseline,
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            compiled.rotation,
            CompiledRotationPolicy::FrozenToBaseline {
                main_skill: Some("skills/a1".to_string()),
                buttons: vec!["skills/a1".to_string(), "skills/b1".to_string()],
            }
        );
    }

    #[test]
    fn rotation_frozen_without_baseline_fails_closed() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            rotation: RotationPolicy::FrozenToBaseline,
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::FrozenToBaselineWithoutBaseline { domain: "rotation" }
        );
    }

    #[test]
    fn mastery_fixed_pair_compiles_verbatim() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            masteries: MasteryPolicy::Fixed([3, 7]),
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(compiled.masteries, MasteryPolicy::Fixed([3, 7]));
    }

    #[test]
    fn legacy_locks_are_absorbed_into_the_compiled_gear_policy() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            gear: GearPolicy {
                slots: BTreeMap::new(),
                legacy_locks: vec![LockSpec {
                    fragment: "salvo".to_string(),
                    count: 1,
                }],
            },
            ..Default::default()
        };
        let compiled = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(
            compiled.gear.legacy_locks,
            vec![LockSpec {
                fragment: "salvo".to_string(),
                count: 1,
            }]
        );
    }

    #[test]
    fn user_policy_json_round_trips() {
        let json = r#"{
            "masteries": {"fixed": [1, 2]},
            "skills": {
                "pins": [
                    {"skill": "Grenado", "kind": {"exact": 16}},
                    {"skill": "Blast Shield", "kind": {"minimum": 10}},
                    {"skill": "Fireball", "kind": {"maximum": 4}},
                    {"skill": "Fiery Aura", "kind": "required"},
                    {"skill": "other", "kind": "forbidden"}
                ],
                "frozen_to_baseline": false
            },
            "devotions": {
                "required": ["Behemoth"],
                "forbidden": [],
                "frozen_to_baseline": false
            },
            "gear": {
                "slots": {
                    "Head": {"base": "frozen"},
                    "Feet": {"base": "base_frozen"},
                    "Chest": {"required": "Something"}
                },
                "legacy_locks": [{"fragment": "salvo", "count": 2}]
            },
            "components": {"frozen": ["Head"]},
            "augments": {"frozen": []},
            "attributes": "frozen_to_baseline",
            "rotation": "free"
        }"#;
        let user: UserPolicy = serde_json::from_str(json).unwrap();
        let again: UserPolicy =
            serde_json::from_value(serde_json::to_value(&user).unwrap()).unwrap();
        assert_eq!(user, again);
        assert_eq!(user.masteries, MasteryPolicy::Fixed([1, 2]));
        assert_eq!(user.attributes, AttributePolicy::FrozenToBaseline);
        assert_eq!(user.rotation, RotationPolicy::Free);
        assert_eq!(user.skills.pins.len(), 5);
        assert_eq!(user.gear.legacy_locks[0].count, 2);
    }

    #[test]
    fn mastery_json_forms() {
        assert_eq!(
            serde_json::from_str::<MasteryPolicy>("\"free\"").unwrap(),
            MasteryPolicy::Free
        );
        assert_eq!(
            serde_json::from_str::<MasteryPolicy>("{\"fixed\": [1, 2]}").unwrap(),
            MasteryPolicy::Fixed([1, 2])
        );
        assert_eq!(
            serde_json::from_str::<AttributePolicy>("\"frozen_to_baseline\"").unwrap(),
            AttributePolicy::FrozenToBaseline
        );
        assert_eq!(
            serde_json::from_str::<RotationPolicy>("\"frozen_to_baseline\"").unwrap(),
            RotationPolicy::FrozenToBaseline
        );
    }

    #[test]
    fn default_user_policy_serializes_and_parses() {
        let user = UserPolicy::default();
        let v = serde_json::to_value(&user).unwrap();
        let parsed: UserPolicy = serde_json::from_value(v).unwrap();
        assert_eq!(user, parsed);
    }

    #[test]
    fn compiled_policy_is_deterministic_and_ordered() {
        // BTree-backed maps/sets: the compiled policy's canonical ordering
        // is stable, so B2 can diff two compiled policies or hash them.
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy::default();
        let a = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        let b = compile_ok(&user, &base_ctx(&trees, &items, &devotions, None));
        assert_eq!(a, b);
    }

    #[test]
    fn skill_pins_refer_to_hard_ranks_not_effective_levels() {
        // The compile-time contract pins the baseline's HARD invested
        // points: gear/grant bonuses never enter the compiled policy.
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline.skills.points.insert("skills/b2".to_string(), 1);
        let user = UserPolicy {
            skills: SkillPolicy {
                pins: vec![],
                frozen_to_baseline: true,
            },
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        // b2 has 1 HARD point; an effective-level boost (e.g. +2 from
        // gear) would be 3 — the pin must be the hard rank.
        assert_eq!(
            compiled.skills.pins.get("skills/b2"),
            Some(&vec![SkillPinKind::Exact(1)])
        );
    }

    #[test]
    fn policy_report_rejects_changed_frozen_candidate_without_game_deficits() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let user = UserPolicy {
            skills: SkillPolicy {
                frozen_to_baseline: true,
                ..Default::default()
            },
            gear: GearPolicy {
                slots: BTreeMap::from([(
                    "Head".to_string(),
                    SlotGearPolicy {
                        base: SlotBaseState::Frozen,
                        required: None,
                    },
                )]),
                ..Default::default()
            },
            attributes: AttributePolicy::FrozenToBaseline,
            ..Default::default()
        };
        let compiled = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert!(
            compiled
                .validate(&baseline, &items, &trees, &devotions.constellations)
                .feasible()
        );
        let mut changed = baseline.clone();
        changed.attributes[0] += 1;
        changed.skills.points.insert("skills/a1".to_string(), 15);
        changed
            .gear
            .items
            .insert(Slot::Head, "items/head-2".to_string());
        let report = compiled.validate(&changed, &items, &trees, &devotions.constellations);
        assert!(!report.feasible());
        assert!(report.violations.iter().any(|v| v.domain == "skills"));
        assert!(report.violations.iter().any(|v| v.domain == "gear"));
        assert!(report.violations.iter().any(|v| v.domain == "attributes"));
    }
}
