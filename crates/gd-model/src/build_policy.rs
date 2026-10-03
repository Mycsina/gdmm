//! BuildPolicy: the typed representation of what an
//! existing-build optimization is allowed to change.
//!
//! Two layers, separated by a compile step:
//!
//! - [`UserPolicy`] — the user-facing representation: names and fragments,
//!   JSON-parseable. Nothing in the optimizer ever sees this layer.
//! - [`CompiledBuildPolicy`] — the optimizer contract: canonical IDs only,
//!   every `FrozenToBaseline` state resolved to the baseline's concrete
//!   canonical state at compile time. Enforcement consumes only this
//!   layer and never needs the baseline object or a name lookup.
//!
//! Domains: masteries, skills, devotions, gear (base items and affixes), components,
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
//! - required base items must be player-usable
//!   ([`crate::items::ItemDb::is_player_usable`]).
//!
//! The devotion policy applies to the FINAL layout only (the allocated
//! star set). Respec path generation (`crate::devpath`) is a separate
//! concern and is never mixed into this policy.
//!
//! The legacy gear locks (`--lock-item` fragments, the former
//! `gd-search::search::LockSpec`) are absorbed here: the compiled gear
//! policy carries them, so enforcement routes the CLI's lock arguments into
//! one policy. `gd-search` re-exports [`LockSpec`] so existing call sites
//! keep working.
//!
//! Scope: representation + compilation only. Nothing here enforces a
//! policy against a candidate build. `SearchConfig::policy`
//! defaults to `None` (unrestricted).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::build_spec::Build;
use crate::devotions::DevotionDb;
use crate::items::{ItemDb, Slot};
use crate::skills::{ClassTree, button_class};

// ---------------------------------------------------------------------------
// User layer
// ---------------------------------------------------------------------------

/// The user-facing build policy: names and fragments, JSON-parseable.
/// Every domain defaults to Free, so `UserPolicy::default` imposes no
/// additional policy restrictions.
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
    /// Optional baseline-relative limits. An empty value keeps every change
    /// domain unrestricted.
    #[serde(default, alias = "budgets")]
    pub change_budgets: ChangeBudgets,
}

/// A subsystem that an existing-build improve run can change.
///
/// Masteries and rotation are not selectable subsystems. The preset freezes
/// both domains to the baseline for every subsystem run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Subsystem {
    Skills,
    Devotions,
    Attributes,
    Components,
    Augments,
    Ascended,
    Gear,
}

impl Subsystem {
    pub const ALL: [Self; 7] = [
        Self::Skills,
        Self::Devotions,
        Self::Attributes,
        Self::Components,
        Self::Augments,
        Self::Ascended,
        Self::Gear,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "skills" => Some(Self::Skills),
            "devotions" => Some(Self::Devotions),
            "attributes" => Some(Self::Attributes),
            "components" => Some(Self::Components),
            "augments" => Some(Self::Augments),
            "ascended" => Some(Self::Ascended),
            "gear" => Some(Self::Gear),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Devotions => "devotions",
            Self::Attributes => "attributes",
            Self::Components => "components",
            Self::Augments => "augments",
            Self::Ascended => "ascended",
            Self::Gear => "gear",
        }
    }
}

impl fmt::Display for Subsystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Parse a non-empty comma-separated subsystem list.
pub fn parse_subsystems(input: &str) -> Result<BTreeSet<Subsystem>, String> {
    if input.trim().is_empty() {
        return Err("--only must name at least one subsystem".to_string());
    }
    let mut selected = BTreeSet::new();
    for raw in input.split(',') {
        let name = raw.trim();
        if name.is_empty() {
            return Err("--only contains an empty subsystem name".to_string());
        }
        let subsystem = Subsystem::parse(name).ok_or_else(|| {
            format!(
                "unknown --only subsystem {name:?}; expected one of {}",
                Subsystem::ALL
                    .iter()
                    .map(|subsystem| subsystem.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        if !selected.insert(subsystem) {
            return Err(format!("duplicate --only subsystem {name:?}"));
        }
    }
    Ok(selected)
}

/// One independently mutable part accepted by the improve `--only` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MutablePart {
    Base,
    Prefix,
    Suffix,
    Ascended,
    Components,
    Augments,
    RelicBonus,
    Attributes,
    Devotions,
    Skills,
}

impl MutablePart {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Prefix => "prefix",
            Self::Suffix => "suffix",
            Self::Ascended => "ascended",
            Self::Components => "components",
            Self::Augments => "augments",
            Self::RelicBonus => "relic-bonus",
            Self::Attributes => "attributes",
            Self::Devotions => "devotions",
            Self::Skills => "skills",
        }
    }
}

/// Parsed composable `--only` selectors. A slot set of `None` means every
/// equipment slot; a present set narrows that part to those slots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnlySelection {
    pub subsystems: BTreeSet<Subsystem>,
    pub parts: BTreeMap<MutablePart, Option<BTreeSet<Slot>>>,
    /// Subsystems named directly by the user. `subsystems` also contains
    /// domains derived from granular part selectors for policy dispatch.
    explicit_subsystems: BTreeSet<Subsystem>,
}

impl OnlySelection {
    pub fn has_part(&self, part: MutablePart, slot: Option<Slot>) -> bool {
        match self.parts.get(&part) {
            Some(None) => true,
            Some(Some(slots)) => slot.is_some_and(|slot| slots.contains(&slot)),
            None => false,
        }
    }

    /// Whether a subsystem selector explicitly unlocks the complete mutable
    /// domain represented by `part`. Granular selectors are additive, so an
    /// explicit broad selector must continue to include every slot even when
    /// a narrower selector for the same domain is also present.
    pub fn has_global_part(&self, part: MutablePart) -> bool {
        let subsystem = match part {
            MutablePart::Base
            | MutablePart::Prefix
            | MutablePart::Suffix
            | MutablePart::RelicBonus => Subsystem::Gear,
            MutablePart::Ascended => Subsystem::Ascended,
            MutablePart::Components => Subsystem::Components,
            MutablePart::Augments => Subsystem::Augments,
            MutablePart::Attributes => Subsystem::Attributes,
            MutablePart::Devotions => Subsystem::Devotions,
            MutablePart::Skills => Subsystem::Skills,
        };
        self.explicit_subsystems.contains(&subsystem)
    }

    /// Return a deterministic, parseable representation of the complete
    /// granular selection. Derived subsystem entries are omitted because
    /// their part selectors already carry the authoritative scope.
    pub fn canonical_selectors(&self) -> Vec<String> {
        let mut selectors = Subsystem::ALL
            .iter()
            .filter(|subsystem| self.explicit_subsystems.contains(subsystem))
            .map(|subsystem| subsystem.name().to_string())
            .collect::<Vec<_>>();
        for (part, slots) in &self.parts {
            match slots {
                None => selectors.push(part.name().to_string()),
                Some(slots) => selectors.extend(
                    slots
                        .iter()
                        .map(|slot| format!("{}:{}", part.name(), slot.name())),
                ),
            }
        }
        selectors
    }
}

fn parse_selector_part(name: &str) -> Option<MutablePart> {
    match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "base" => Some(MutablePart::Base),
        "prefix" => Some(MutablePart::Prefix),
        "suffix" => Some(MutablePart::Suffix),
        "ascended" => Some(MutablePart::Ascended),
        "component" | "components" => Some(MutablePart::Components),
        "augment" | "augments" => Some(MutablePart::Augments),
        "relic-bonus" | "relicbonus" => Some(MutablePart::RelicBonus),
        "attribute" | "attributes" => Some(MutablePart::Attributes),
        "devotion" | "devotions" => Some(MutablePart::Devotions),
        "skill" | "skills" => Some(MutablePart::Skills),
        _ => None,
    }
}

fn parse_selector_slot(name: &str) -> Option<Vec<Slot>> {
    match name
        .trim()
        .to_ascii_lowercase()
        .replace(['_', '-', ' '], "")
        .as_str()
    {
        "weapon" | "weapons" => Some(vec![Slot::MainHand, Slot::OffHand]),
        "head" => Some(vec![Slot::Head]),
        "shoulders" | "shoulder" => Some(vec![Slot::Shoulders]),
        "chest" => Some(vec![Slot::Chest]),
        "hands" | "hand" => Some(vec![Slot::Hands]),
        "legs" | "leg" => Some(vec![Slot::Legs]),
        "waist" => Some(vec![Slot::Waist]),
        "feet" | "foot" => Some(vec![Slot::Feet]),
        "amulet" => Some(vec![Slot::Amulet]),
        "medal" => Some(vec![Slot::Medal]),
        "ring1" => Some(vec![Slot::Ring1]),
        "ring2" => Some(vec![Slot::Ring2]),
        "mainhand" => Some(vec![Slot::MainHand]),
        "offhand" => Some(vec![Slot::OffHand]),
        "relic" => Some(vec![Slot::Relic]),
        _ => None,
    }
}

/// Parse legacy subsystem names and composable part or part:slot selectors.
/// Repeated selectors are a union; duplicate selectors are harmless.
pub fn parse_only_selectors(input: &str) -> Result<OnlySelection, String> {
    if input.trim().is_empty() {
        return Err("--only must name at least one selector".to_string());
    }
    let mut selection = OnlySelection::default();
    for raw in input.split(',') {
        let selector = raw.trim();
        if selector.is_empty() {
            return Err("--only contains an empty selector".to_string());
        }
        let (part_name, slot_name) = selector.split_once(':').unwrap_or((selector, ""));
        if slot_name.is_empty()
            && let Some(subsystem) = Subsystem::parse(selector)
        {
            selection.subsystems.insert(subsystem);
            selection.explicit_subsystems.insert(subsystem);
            continue;
        }
        if let Some(part) = parse_selector_part(part_name) {
            if slot_name.is_empty() {
                selection.parts.insert(part, None);
                continue;
            }
            let slots = parse_selector_slot(slot_name).ok_or_else(|| {
                format!("unknown --only slot {slot_name:?} in selector {selector:?}")
            })?;
            if matches!(
                part,
                MutablePart::Attributes | MutablePart::Devotions | MutablePart::Skills
            ) {
                return Err(format!("{} cannot target an equipment slot", part.name()));
            }
            if part == MutablePart::RelicBonus && slots != [Slot::Relic] {
                return Err("relic-bonus can only target the relic slot".to_string());
            }
            let entry = selection
                .parts
                .entry(part)
                .or_insert_with(|| Some(BTreeSet::new()));
            let Some(existing) = entry else {
                continue;
            };
            existing.extend(slots);
            continue;
        }
        if slot_name.is_empty()
            && let Some(slots) = parse_selector_slot(selector)
        {
            // A bare slot selector is shorthand for unlocking every mutable
            // gear layer in that slot (for example, `weapon`).
            let parts = [
                MutablePart::Base,
                MutablePart::Prefix,
                MutablePart::Suffix,
                MutablePart::Ascended,
            ];
            for part in parts {
                let entry = selection
                    .parts
                    .entry(part)
                    .or_insert_with(|| Some(BTreeSet::new()));
                let Some(existing) = entry else {
                    continue;
                };
                existing.extend(slots.iter().copied());
            }
            if slots.contains(&Slot::Relic) {
                let entry = selection
                    .parts
                    .entry(MutablePart::RelicBonus)
                    .or_insert_with(|| Some(BTreeSet::new()));
                let Some(existing) = entry else {
                    continue;
                };
                existing.insert(Slot::Relic);
            }
            continue;
        }
        let subsystem = Subsystem::parse(selector).ok_or_else(|| {
            format!("unknown --only selector {selector:?}; expected subsystem, part, or part:slot")
        })?;
        selection.subsystems.insert(subsystem);
    }
    for part in selection.parts.keys().copied().collect::<Vec<_>>() {
        match part {
            MutablePart::Base
            | MutablePart::Prefix
            | MutablePart::Suffix
            | MutablePart::RelicBonus => {
                selection.subsystems.insert(Subsystem::Gear);
            }
            MutablePart::Ascended => {
                // Ascended is a distinct search phase.  A qualified selector
                // still narrows its gear slot, but must not be folded into
                // ordinary gear dispatch or the phase would never run.
                selection.subsystems.insert(Subsystem::Ascended);
            }
            MutablePart::Components => {
                selection.subsystems.insert(Subsystem::Components);
            }
            MutablePart::Augments => {
                selection.subsystems.insert(Subsystem::Augments);
            }
            MutablePart::Attributes => {
                selection.subsystems.insert(Subsystem::Attributes);
            }
            MutablePart::Devotions => {
                selection.subsystems.insert(Subsystem::Devotions);
            }
            MutablePart::Skills => {
                selection.subsystems.insert(Subsystem::Skills);
            }
        }
    }
    if selection.subsystems.is_empty() && selection.parts.is_empty() {
        return Err("--only must name at least one selector".to_string());
    }
    Ok(selection)
}

/// Build the fail-closed policy preset for selected subsystems.
pub fn subsystem_preset(selected: &BTreeSet<Subsystem>, baseline: &Build) -> UserPolicy {
    let mut policy = UserPolicy {
        masteries: MasteryPolicy::Fixed(baseline.classes),
        rotation: RotationPolicy::FrozenToBaseline,
        ..UserPolicy::default()
    };
    if !selected.contains(&Subsystem::Skills) {
        policy.skills.frozen_to_baseline = true;
    }
    if !selected.contains(&Subsystem::Devotions) {
        policy.devotions.frozen_to_baseline = true;
    }
    if !selected.contains(&Subsystem::Attributes) {
        policy.attributes = AttributePolicy::FrozenToBaseline;
    }
    if !selected.contains(&Subsystem::Gear) {
        for slot in crate::items::SLOTS {
            policy.gear.slots.insert(
                slot.name().to_string(),
                SlotGearPolicy {
                    base: if selected.contains(&Subsystem::Ascended) {
                        SlotBaseState::BaseAndOrdinaryAffixesFrozen
                    } else {
                        SlotBaseState::BaseAndAffixesFrozen
                    },
                    required: None,
                    ..Default::default()
                },
            );
        }
    }
    if !selected.contains(&Subsystem::Components) {
        policy.components.frozen = crate::items::SLOTS
            .iter()
            .map(|slot| slot.name().to_string())
            .collect();
    }
    if !selected.contains(&Subsystem::Augments) {
        policy.augments.frozen = crate::items::SLOTS
            .iter()
            .map(|slot| slot.name().to_string())
            .collect();
    }
    policy
}

/// Baseline-relative limits for the eight change domains.
///
/// Every value is a maximum. `None` means that the domain is unrestricted.
/// The distance is always measured from the original baseline, never from an
/// incumbent or from the number of mutation operations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeBudgets {
    pub max_gear_base_changes: Option<u32>,
    pub max_ascended_changes: Option<u32>,
    pub max_component_changes: Option<u32>,
    pub max_augment_changes: Option<u32>,
    pub max_skill_points_moved: Option<u32>,
    pub max_attribute_points_moved: Option<u32>,
    pub max_devotion_stars_different: Option<u32>,
    pub max_constellations_different: Option<u32>,
    pub max_added_buttons: Option<u32>,
}

/// Masteries: an exact required mastery pair type only. No mastery
/// mutation; `Fixed` is also the compiled form of "masteries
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
    /// Base item and affixes pinned to the baseline. Addons stay free.
    BaseAndAffixesFrozen,
    /// Base item and ordinary prefix/suffix pinned to the baseline; the
    /// dedicated Ascended layer remains independently selectable.
    BaseAndOrdinaryAffixesFrozen,
}

/// The user gear domain: per-slot base states plus the absorbed legacy
/// fragment locks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GearPolicy {
    /// Per-slot base-item policy, keyed by slot name ("Head", "Chest",
    ///... — case-insensitive at compile).
    #[serde(default)]
    pub slots: BTreeMap<String, SlotGearPolicy>,
    /// The legacy `--lock-item` semantics: at least `count` equipped base
    /// items whose names contain `fragment`. Carried into the compiled
    /// policy; the search-side pool validation in
    /// `gd-search::search::validate_locks` performs the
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
    /// Independent ordinary prefix policy. `Frozen` anchors only this layer.
    #[serde(default)]
    pub prefix: SlotPartState,
    /// Independent ordinary suffix policy. `Frozen` anchors only this layer.
    #[serde(default)]
    pub suffix: SlotPartState,
    /// Independent dedicated Ascended policy.
    #[serde(default)]
    pub ascended: SlotPartState,
    /// Independent relic completion-bonus policy.
    #[serde(default)]
    pub relic_bonus: SlotPartState,
    /// A required base item by name fragment or canonical path. When
    /// `base` is frozen too, compile rejects a requirement that names a
    /// different item than the baseline's in this slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<String>,
}

/// Whether one gear part may vary from the baseline during an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotPartState {
    #[default]
    Free,
    Frozen,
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

/// Gear-lock definition for case-insensitive item-name fragments.
/// The compiled gear policy enforces these locks. `gd-search` re-exports
/// this type.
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
/// it must be. This is the only layer the optimizer touches.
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
    /// The original build used by `change_budgets`.
    pub baseline: Option<Build>,
    pub change_budgets: ChangeBudgets,
}

/// Compiled skills: canonical skill path -> every pin on it (consistent
/// pins coexist, e.g. `Minimum(10)` AND `Maximum(12)`); absent path =
/// free. Every kind is kept as-is so enforcement checks each pin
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
    /// Whole-slot freezes also anchor the rolled affix records.
    pub prefix: BTreeMap<Slot, Option<String>>,
    pub suffix: BTreeMap<Slot, Option<String>>,
    pub ascended: BTreeMap<Slot, Option<String>>,
    pub legacy_locks: Vec<LockSpec>,
    /// Whole-slot relic freeze: `Some(None)` freezes the bonus to empty.
    pub relic_bonus: Option<Option<String>>,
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

/// The eight baseline-relative distances used by change budgets.
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeCounts {
    pub gear_base_changes: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub ascended_changes: u32,
    pub component_changes: u32,
    pub augment_changes: u32,
    pub skill_points_moved: u32,
    pub attribute_points_moved: u32,
    pub devotion_stars_different: u32,
    pub constellations_different: u32,
    pub added_buttons: u32,
}

/// The user-configurable preference weights for baseline-relative changes.
/// `mastery` is `None` by default because mastery changes are forbidden in the
/// default preference. A finite value enables them and charges once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeCostWeights {
    #[serde(rename = "gear", default = "default_gear_weight")]
    pub gear_replacement: f32,
    #[serde(default = "default_component_weight")]
    pub component: f32,
    #[serde(default = "default_augment_weight")]
    pub augment: f32,
    #[serde(rename = "skill", default = "default_skill_weight")]
    pub skill_point: f32,
    #[serde(rename = "devotion", default = "default_devotion_weight")]
    pub devotion_star: f32,
    #[serde(rename = "button", default = "default_button_weight")]
    pub new_button: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mastery: Option<f32>,
    #[serde(default)]
    pub attribute: f32,
    #[serde(default)]
    pub constellation: f32,
}

const fn default_gear_weight() -> f32 {
    10.0
}
const fn default_component_weight() -> f32 {
    1.0
}
const fn default_augment_weight() -> f32 {
    0.5
}
const fn default_skill_weight() -> f32 {
    0.1
}
const fn default_devotion_weight() -> f32 {
    0.2
}
const fn default_button_weight() -> f32 {
    5.0
}

impl Default for ChangeCostWeights {
    fn default() -> Self {
        Self {
            gear_replacement: default_gear_weight(),
            component: default_component_weight(),
            augment: default_augment_weight(),
            skill_point: default_skill_weight(),
            devotion_star: default_devotion_weight(),
            new_button: default_button_weight(),
            mastery: None,
            attribute: 0.0,
            constellation: 0.0,
        }
    }
}

impl ChangeCostWeights {
    /// Parse repeated `name=value` entries. Unknown and duplicate names fail.
    pub fn from_pairs<I, S>(pairs: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Self::default();
        let mut seen = BTreeSet::new();
        for raw in pairs {
            let raw = raw.as_ref();
            let (name, value) = raw
                .split_once('=')
                .ok_or_else(|| format!("change cost must be name=value, got {raw:?}"))?;
            let name = name.trim();
            let canonical = canonical_change_cost_name(name)
                .ok_or_else(|| format!("unknown change-cost weight {name:?}"))?;
            if !seen.insert(canonical) {
                return Err(format!("duplicate change-cost weight {name:?}"));
            }
            let value: f32 = value
                .trim()
                .parse()
                .map_err(|_| format!("change-cost weight for {name:?} must be a number"))?;
            if !value.is_finite() || value < 0.0 {
                return Err(format!(
                    "change-cost weight for {name:?} must be finite and non-negative"
                ));
            }
            match canonical {
                "gear" => out.gear_replacement = value,
                "component" => out.component = value,
                "augment" => out.augment = value,
                "skill" => out.skill_point = value,
                "devotion" => out.devotion_star = value,
                "button" => out.new_button = value,
                "mastery" => out.mastery = Some(value),
                "attribute" => out.attribute = value,
                "constellation" => out.constellation = value,
                _ => unreachable!("canonical change-cost name was validated"),
            }
        }
        Ok(out)
    }

    pub fn validate(&self) -> Result<(), String> {
        let values = [
            self.gear_replacement,
            self.component,
            self.augment,
            self.skill_point,
            self.devotion_star,
            self.new_button,
            self.attribute,
            self.constellation,
        ];
        if values.iter().any(|v| !v.is_finite() || *v < 0.0)
            || self.mastery.is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            return Err("change-cost weights must be finite and non-negative".to_string());
        }
        Ok(())
    }
}

fn canonical_change_cost_name(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "gear" => Some("gear"),
        "component" => Some("component"),
        "augment" => Some("augment"),
        "skill" => Some("skill"),
        "devotion" => Some("devotion"),
        "button" => Some("button"),
        "mastery" => Some("mastery"),
        "attribute" => Some("attribute"),
        "constellation" => Some("constellation"),
        _ => None,
    }
}

/// The weighted baseline distance. The vector remains available for display;
/// `total` is a preference score and never participates in policy validation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeightedChangeCost {
    pub gear_replacement: f32,
    pub component: f32,
    pub augment: f32,
    pub skill_point: f32,
    pub devotion_star: f32,
    pub new_button: f32,
    pub attribute: f32,
    pub constellation: f32,
    pub mastery: f32,
    pub total: f32,
}

impl WeightedChangeCost {
    pub fn between(
        baseline: &Build,
        candidate: &Build,
        counts: ChangeCounts,
        weights: &ChangeCostWeights,
    ) -> Result<Self, String> {
        weights.validate()?;
        Self::between_with_resolved_buttons(
            baseline,
            candidate,
            counts,
            counts.added_buttons,
            weights,
        )
    }

    pub fn between_with_resolved_buttons(
        baseline: &Build,
        candidate: &Build,
        counts: ChangeCounts,
        resolved_added_buttons: u32,
        weights: &ChangeCostWeights,
    ) -> Result<Self, String> {
        let mastery = f32::from(
            (baseline.classes != candidate.classes || baseline.mastery != candidate.mastery) as u8,
        );
        if mastery > 0.0 && weights.mastery.is_none() {
            return Err(
                "mastery change is forbidden by the default change-cost policy".to_string(),
            );
        }
        let mastery_cost = mastery * weights.mastery.unwrap_or(0.0);
        let terms = Self {
            gear_replacement: gear_replacements_between(baseline, candidate) as f32
                * weights.gear_replacement,
            component: counts.component_changes as f32 * weights.component,
            augment: counts.augment_changes as f32 * weights.augment,
            skill_point: counts.skill_points_moved as f32 * weights.skill_point,
            devotion_star: counts.devotion_stars_different as f32 * weights.devotion_star,
            new_button: resolved_added_buttons as f32 * weights.new_button,
            attribute: counts.attribute_points_moved as f32 * weights.attribute,
            constellation: counts.constellations_different as f32 * weights.constellation,
            mastery: mastery_cost,
            total: 0.0,
        };
        Ok(Self {
            total: terms.gear_replacement
                + terms.component
                + terms.augment
                + terms.skill_point
                + terms.devotion_star
                + terms.new_button
                + terms.attribute
                + terms.constellation
                + terms.mastery,
            ..terms
        })
    }
}

impl ChangeCounts {
    /// Measure the baseline distance between two builds.
    ///
    /// The result is a vector of semantic counts. It has no scalar weight.
    /// Callers that display change cost must keep these components visible.
    pub fn between(
        baseline: &Build,
        candidate: &Build,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> Self {
        let baseline_layout = build_layout(baseline, constellations)
            .into_iter()
            .collect::<BTreeSet<_>>();
        let candidate_layout = build_layout(candidate, constellations)
            .into_iter()
            .collect::<BTreeSet<_>>();
        let star_distance = baseline_layout
            .symmetric_difference(&candidate_layout)
            .count() as u32;
        let baseline_constellations = baseline
            .devotions
            .constellations
            .iter()
            .collect::<BTreeSet<_>>();
        let candidate_constellations = candidate
            .devotions
            .constellations
            .iter()
            .collect::<BTreeSet<_>>();

        Self {
            gear_base_changes: map_changes(&baseline.gear.items, &candidate.gear.items),
            ascended_changes: map_changes(&baseline.gear.ascended, &candidate.gear.ascended),
            component_changes: map_changes(&baseline.gear.component, &candidate.gear.component),
            augment_changes: map_changes(&baseline.gear.augment, &candidate.gear.augment),
            skill_points_moved: skill_points_moved(baseline, candidate),
            attribute_points_moved: u32::from(
                baseline
                    .attributes
                    .iter()
                    .zip(candidate.attributes)
                    .map(|(a, b)| a.abs_diff(b))
                    .sum::<u16>()
                    / 2,
            ),
            devotion_stars_different: star_distance,
            constellations_different: baseline_constellations
                .symmetric_difference(&candidate_constellations)
                .count() as u32,
            added_buttons: button_count(candidate, trees)
                .saturating_sub(button_count(baseline, trees)),
        }
    }
}

/// E2 preference cost: one replacement for any identity change in a slot.
pub fn gear_replacements_between(baseline: &Build, candidate: &Build) -> u32 {
    crate::items::SLOTS
        .iter()
        .filter(|slot| {
            baseline.gear.items.get(slot) != candidate.gear.items.get(slot)
                || baseline.gear.prefix.get(slot) != candidate.gear.prefix.get(slot)
                || baseline.gear.suffix.get(slot) != candidate.gear.suffix.get(slot)
                || baseline.gear.ascended.get(slot) != candidate.gear.ascended.get(slot)
                || (**slot == crate::items::Slot::Relic
                    && baseline.gear.relic_bonus != candidate.gear.relic_bonus)
        })
        .count() as u32
}

fn map_changes(baseline: &HashMap<Slot, String>, candidate: &HashMap<Slot, String>) -> u32 {
    baseline
        .keys()
        .chain(candidate.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|slot| baseline.get(slot) != candidate.get(slot))
        .count() as u32
}

fn partial_map_changes(candidate: &HashMap<Slot, String>, baseline: &HashMap<Slot, String>) -> u32 {
    candidate
        .iter()
        .filter(|(slot, path)| baseline.get(slot) != Some(*path))
        .count() as u32
}

fn skill_points_moved(baseline: &Build, candidate: &Build) -> u32 {
    let mut paths = BTreeSet::new();
    paths.extend(baseline.skills.points.keys());
    paths.extend(candidate.skills.points.keys());
    let mut l1 = baseline
        .mastery
        .iter()
        .zip(candidate.mastery)
        .map(|(a, b)| a.abs_diff(b) as u32)
        .sum::<u32>();
    let mut allocated_delta = candidate.mastery.iter().map(|v| i64::from(*v)).sum::<i64>()
        - baseline.mastery.iter().map(|v| i64::from(*v)).sum::<i64>();
    for path in paths {
        let before = u32::from(baseline.skills.points.get(path).copied().unwrap_or(0));
        let after = u32::from(candidate.skills.points.get(path).copied().unwrap_or(0));
        l1 += before.abs_diff(after);
        allocated_delta += i64::from(after) - i64::from(before);
    }
    // The implicit unspent pool is the balancing bucket. This makes a refund
    // or a spend cost one point, while a direct transfer costs one point.
    let unspent_delta = allocated_delta.unsigned_abs() as u32;
    (l1 + unspent_delta) / 2
}

fn button_count(build: &Build, trees: &[ClassTree]) -> u32 {
    trees
        .iter()
        .flat_map(|tree| tree.skills.iter())
        .filter(|skill| {
            build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
                && button_class(skill).is_button()
        })
        .count() as u32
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
        self.is_valid_with_lock_check(build, items, trees, constellations, true, true)
    }

    /// Fast policy check with evaluator-derived button counts. The evaluator
    /// includes item, affix, component, augment, and set grants.
    pub fn is_valid_with_button_counts(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        baseline_buttons: u32,
        candidate_buttons: u32,
    ) -> bool {
        self.is_valid_with_lock_check(build, items, trees, constellations, true, false)
            && self.added_buttons_are_valid(baseline_buttons, candidate_buttons)
    }

    fn added_buttons_are_valid(&self, baseline_buttons: u32, candidate_buttons: u32) -> bool {
        self.change_budgets
            .max_added_buttons
            .is_none_or(|max| candidate_buttons.saturating_sub(baseline_buttons) <= max)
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
        self.is_valid_with_lock_check(build, items, trees, constellations, false, true)
    }

    fn is_valid_with_lock_check(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        check_legacy_locks: bool,
        check_added_buttons: bool,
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
        if self.frozen_affixes_are_invalid(build, check_legacy_locks) {
            return false;
        }
        if let Some(expected) = &self.gear.relic_bonus
            && build.gear.relic_bonus.as_ref() != expected.as_ref()
        {
            return false;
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
        if check_legacy_locks {
            self.change_budgets_are_valid(build, trees, constellations, check_added_buttons)
        } else {
            self.change_budgets_are_valid_partial(build, trees, constellations)
        }
    }

    fn frozen_affixes_are_invalid(&self, build: &Build, complete: bool) -> bool {
        self.gear.prefix.iter().any(|(slot, expected)| {
            (complete || build.gear.prefix.contains_key(slot))
                && build.gear.prefix.get(slot).map(String::as_str) != expected.as_deref()
        }) || self.gear.suffix.iter().any(|(slot, expected)| {
            (complete || build.gear.suffix.contains_key(slot))
                && build.gear.suffix.get(slot).map(String::as_str) != expected.as_deref()
        }) || self.gear.ascended.iter().any(|(slot, expected)| {
            (complete || build.gear.ascended.contains_key(slot))
                && build.gear.ascended.get(slot).map(String::as_str) != expected.as_deref()
        })
    }

    /// Return the baseline-relative change counts for one candidate.
    ///
    /// This method is public so reports and search tests can inspect the same
    /// distance definition that the fast policy gate uses.
    pub fn change_counts(
        &self,
        build: &Build,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> Option<ChangeCounts> {
        let baseline = self.baseline.as_ref()?;
        Some(ChangeCounts::between(
            baseline,
            build,
            trees,
            constellations,
        ))
    }

    fn change_budgets_are_valid(
        &self,
        build: &Build,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        check_added_buttons: bool,
    ) -> bool {
        if self.change_budgets == ChangeBudgets::default() {
            return true;
        }
        let Some(counts) = self.change_counts(build, trees, constellations) else {
            return false;
        };
        self.change_budgets
            .max_gear_base_changes
            .is_none_or(|max| counts.gear_base_changes <= max)
            && self
                .change_budgets
                .max_component_changes
                .is_none_or(|max| counts.component_changes <= max)
            && self
                .change_budgets
                .max_ascended_changes
                .is_none_or(|max| counts.ascended_changes <= max)
            && self
                .change_budgets
                .max_augment_changes
                .is_none_or(|max| counts.augment_changes <= max)
            && self
                .change_budgets
                .max_skill_points_moved
                .is_none_or(|max| counts.skill_points_moved <= max)
            && self
                .change_budgets
                .max_attribute_points_moved
                .is_none_or(|max| counts.attribute_points_moved <= max)
            && self
                .change_budgets
                .max_devotion_stars_different
                .is_none_or(|max| counts.devotion_stars_different <= max)
            && self
                .change_budgets
                .max_constellations_different
                .is_none_or(|max| counts.constellations_different <= max)
            && (!check_added_buttons
                || self
                    .change_budgets
                    .max_added_buttons
                    .is_none_or(|max| counts.added_buttons <= max))
    }

    /// Check the distances that are knowable while a gear beam has only a
    /// prefix. An omitted baseline slot is not yet a changed slot.
    fn change_budgets_are_valid_partial(
        &self,
        build: &Build,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
    ) -> bool {
        if self.change_budgets == ChangeBudgets::default() {
            return true;
        }
        let Some(mut counts) = self.change_counts(build, trees, constellations) else {
            return false;
        };
        let baseline = self
            .baseline
            .as_ref()
            .expect("change_counts found baseline");
        counts.gear_base_changes = partial_map_changes(&build.gear.items, &baseline.gear.items);
        counts.component_changes =
            partial_map_changes(&build.gear.component, &baseline.gear.component);
        counts.augment_changes = partial_map_changes(&build.gear.augment, &baseline.gear.augment);
        self.change_budgets
            .max_gear_base_changes
            .is_none_or(|max| counts.gear_base_changes <= max)
            && self
                .change_budgets
                .max_component_changes
                .is_none_or(|max| counts.component_changes <= max)
            && self
                .change_budgets
                .max_ascended_changes
                .is_none_or(|max| counts.ascended_changes <= max)
            && self
                .change_budgets
                .max_augment_changes
                .is_none_or(|max| counts.augment_changes <= max)
            && self
                .change_budgets
                .max_skill_points_moved
                .is_none_or(|max| counts.skill_points_moved <= max)
            && self
                .change_budgets
                .max_attribute_points_moved
                .is_none_or(|max| counts.attribute_points_moved <= max)
            && self
                .change_budgets
                .max_devotion_stars_different
                .is_none_or(|max| counts.devotion_stars_different <= max)
            && self
                .change_budgets
                .max_constellations_different
                .is_none_or(|max| counts.constellations_different <= max)
            && self
                .change_budgets
                .max_added_buttons
                .is_none_or(|max| counts.added_buttons <= max)
    }

    fn add_change_budget_violations(
        &self,
        build: &Build,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        add: &mut impl FnMut(&'static str, String),
    ) {
        if self.change_budgets == ChangeBudgets::default() {
            return;
        }
        let Some(counts) = self.change_counts(build, trees, constellations) else {
            add(
                "change_budgets",
                "change budgets require an original baseline".to_string(),
            );
            return;
        };
        let mut check = |domain: &'static str, actual: u32, limit: Option<u32>| {
            if let Some(limit) = limit
                && actual > limit
            {
                add(
                    domain,
                    format!("distance {actual} exceeds maximum budget {limit}"),
                );
            }
        };
        check(
            "gear_base_changes",
            counts.gear_base_changes,
            self.change_budgets.max_gear_base_changes,
        );
        check(
            "component_changes",
            counts.component_changes,
            self.change_budgets.max_component_changes,
        );
        check(
            "ascended_changes",
            counts.ascended_changes,
            self.change_budgets.max_ascended_changes,
        );
        check(
            "augment_changes",
            counts.augment_changes,
            self.change_budgets.max_augment_changes,
        );
        check(
            "skill_points_moved",
            counts.skill_points_moved,
            self.change_budgets.max_skill_points_moved,
        );
        check(
            "attribute_points_moved",
            counts.attribute_points_moved,
            self.change_budgets.max_attribute_points_moved,
        );
        check(
            "devotion_stars_different",
            counts.devotion_stars_different,
            self.change_budgets.max_devotion_stars_different,
        );
        check(
            "constellations_different",
            counts.constellations_different,
            self.change_budgets.max_constellations_different,
        );
        check(
            "added_buttons",
            counts.added_buttons,
            self.change_budgets.max_added_buttons,
        );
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
        for (slot, expected) in &self.gear.prefix {
            if build.gear.prefix.get(slot).map(String::as_str) != expected.as_deref() {
                add("gear", format!("prefix in slot {slot:?} is not frozen"));
            }
        }
        for (slot, expected) in &self.gear.suffix {
            if build.gear.suffix.get(slot).map(String::as_str) != expected.as_deref() {
                add("gear", format!("suffix in slot {slot:?} is not frozen"));
            }
        }
        for (slot, expected) in &self.gear.ascended {
            if build.gear.ascended.get(slot).map(String::as_str) != expected.as_deref() {
                add(
                    "gear",
                    format!("Ascended bonus in slot {slot:?} is not frozen"),
                );
            }
        }
        if let Some(expected) = &self.gear.relic_bonus
            && build.gear.relic_bonus.as_ref() != expected.as_ref()
        {
            add("gear", format!("relic bonus is not frozen to {expected:?}"));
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
        self.add_change_budget_violations(build, trees, constellations, &mut add);
        report
    }

    /// Diagnostic policy check with evaluator-derived button counts.
    pub fn validate_with_button_counts(
        &self,
        build: &Build,
        items: &ItemDb,
        trees: &[ClassTree],
        constellations: &HashMap<String, Vec<String>>,
        baseline_buttons: u32,
        candidate_buttons: u32,
    ) -> PolicyReport {
        let mut report = self.validate(build, items, trees, constellations);
        // Replace the native-skill estimate with the evaluator's complete
        // count. The latter includes item and set grants.
        report
            .violations
            .retain(|violation| violation.domain != "added_buttons");
        let distance = candidate_buttons.saturating_sub(baseline_buttons);
        if self
            .change_budgets
            .max_added_buttons
            .is_some_and(|max| distance > max)
            && !report
                .violations
                .iter()
                .any(|violation| violation.domain == "added_buttons")
        {
            report.violations.push(PolicyViolation {
                domain: "added_buttons",
                message: format!("distance {distance} exceeds evaluator button budget"),
            });
        }
        report
    }
}

fn mastery_rank(build: &Build, trees: &[ClassTree], path: &str) -> Option<u16> {
    let tree = trees.iter().find(|tree| tree.mastery.path == path)?;
    let slot = build.classes.iter().position(|&class| class == tree.id)?;
    build.mastery.get(slot).copied()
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
    /// A change budget was requested without an original baseline.
    ChangeBudgetsWithoutBaseline,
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
    /// A resolved required base item is not player-usable.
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
            PolicyError::ChangeBudgetsWithoutBaseline => {
                write!(f, "change budgets require an original baseline")
            }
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
    if user.change_budgets != ChangeBudgets::default() && ctx.baseline.is_none() {
        return Err(PolicyError::ChangeBudgetsWithoutBaseline);
    }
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
        baseline: (user.change_budgets != ChangeBudgets::default())
            .then(|| ctx.baseline.cloned())
            .flatten(),
        change_budgets: user.change_budgets.clone(),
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

/// The baseline's final layout as the same canonical union used by change
/// distance and runtime policy checks. Explicit stars and completed
/// constellations are both included.
fn baseline_layout(baseline: &Build, devotions: &DevotionDb) -> Vec<String> {
    build_layout(baseline, &devotions.constellations)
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
/// must be player-usable — policy enforcement consumes this result via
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
    let mut frozen_prefix: BTreeMap<Slot, Option<String>> = BTreeMap::new();
    let mut frozen_suffix: BTreeMap<Slot, Option<String>> = BTreeMap::new();
    let mut frozen_ascended: BTreeMap<Slot, Option<String>> = BTreeMap::new();
    let mut frozen_relic_bonus: Option<Option<String>> = None;
    for (name, slot_policy) in &user.gear.slots {
        let slot = parse_slot(name)?;
        let mut frozen_anchor: Option<Option<String>> = None;
        match slot_policy.base {
            SlotBaseState::Free => {}
            SlotBaseState::Frozen
            | SlotBaseState::BaseFrozen
            | SlotBaseState::BaseAndAffixesFrozen
            | SlotBaseState::BaseAndOrdinaryAffixesFrozen => {
                let baseline = ctx
                    .baseline
                    .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
                frozen_anchor = Some(baseline.gear.items.get(&slot).cloned());
                if matches!(
                    slot_policy.base,
                    SlotBaseState::BaseAndAffixesFrozen
                        | SlotBaseState::BaseAndOrdinaryAffixesFrozen
                ) {
                    frozen_prefix.insert(slot, baseline.gear.prefix.get(&slot).cloned());
                    frozen_suffix.insert(slot, baseline.gear.suffix.get(&slot).cloned());
                    if slot_policy.base == SlotBaseState::BaseAndAffixesFrozen
                        || slot_policy.ascended == SlotPartState::Frozen
                    {
                        frozen_ascended.insert(slot, baseline.gear.ascended.get(&slot).cloned());
                    }
                    if slot_policy.relic_bonus == SlotPartState::Frozen {
                        frozen_relic_bonus = Some(baseline.gear.relic_bonus.clone());
                    }
                    if slot == Slot::Relic {
                        frozen_relic_bonus = Some(baseline.gear.relic_bonus.clone());
                    }
                }
                if slot_policy.base == SlotBaseState::Frozen {
                    frozen_components.insert(slot);
                    frozen_augments.insert(slot);
                    if slot == Slot::Relic {
                        frozen_relic_bonus = Some(baseline.gear.relic_bonus.clone());
                    }
                }
            }
        }
        if slot_policy.prefix == SlotPartState::Frozen && !frozen_prefix.contains_key(&slot) {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
            frozen_prefix.insert(slot, baseline.gear.prefix.get(&slot).cloned());
        }
        if slot_policy.suffix == SlotPartState::Frozen && !frozen_suffix.contains_key(&slot) {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
            frozen_suffix.insert(slot, baseline.gear.suffix.get(&slot).cloned());
        }
        if slot_policy.ascended == SlotPartState::Frozen && !frozen_ascended.contains_key(&slot) {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
            frozen_ascended.insert(slot, baseline.gear.ascended.get(&slot).cloned());
        }
        if slot_policy.relic_bonus == SlotPartState::Frozen && slot == Slot::Relic {
            let baseline = ctx
                .baseline
                .ok_or(PolicyError::FrozenToBaselineWithoutBaseline { domain: "gear" })?;
            frozen_relic_bonus = Some(baseline.gear.relic_bonus.clone());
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
            prefix: frozen_prefix,
            suffix: frozen_suffix,
            ascended: frozen_ascended,
            legacy_locks: user.gear.legacy_locks.clone(),
            relic_bonus: frozen_relic_bonus,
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
            pet_bonuses: vec![],
            damage_payload_levels: vec![],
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
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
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
    fn subsystem_parser_rejects_empty_duplicate_and_unknown_names() {
        assert_eq!(parse_subsystems("components, augments").unwrap().len(), 2);
        assert!(
            parse_subsystems("ascended")
                .unwrap()
                .contains(&Subsystem::Ascended)
        );
        assert!(parse_subsystems("").unwrap_err().contains("at least one"));
        assert!(
            parse_subsystems("gear,gear")
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(parse_subsystems("loot").unwrap_err().contains("unknown"));
    }

    #[test]
    fn only_selector_parser_unions_parts_and_slot_groups() {
        let selection = parse_only_selectors(
            "base:head,prefix:weapon,ascended:Head,component:Ring1,augment:weapon,devotions,base:chest",
        )
        .unwrap();
        assert!(selection.subsystems.contains(&Subsystem::Gear));
        assert!(selection.subsystems.contains(&Subsystem::Ascended));
        assert!(selection.subsystems.contains(&Subsystem::Components));
        assert!(selection.subsystems.contains(&Subsystem::Augments));
        assert!(selection.subsystems.contains(&Subsystem::Devotions));
        assert!(selection.has_part(MutablePart::Base, Some(Slot::Head)));
        assert!(selection.has_part(MutablePart::Base, Some(Slot::Chest)));
        assert!(selection.has_part(MutablePart::Prefix, Some(Slot::MainHand)));
        assert!(selection.has_part(MutablePart::Prefix, Some(Slot::OffHand)));
        assert!(!selection.has_part(MutablePart::Prefix, Some(Slot::Head)));
        assert!(selection.has_part(MutablePart::Augments, Some(Slot::MainHand)));
        assert!(selection.has_part(MutablePart::Components, Some(Slot::Ring1)));
    }

    #[test]
    fn only_selector_parser_accepts_repeated_and_legacy_domains() {
        let selection = parse_only_selectors("skills,skills,gear").unwrap();
        assert!(selection.parts.is_empty());
        assert!(selection.subsystems.contains(&Subsystem::Skills));
        assert!(selection.subsystems.contains(&Subsystem::Gear));
        assert!(parse_only_selectors("base:no-such-slot").is_err());
        assert!(parse_only_selectors("loot").is_err());
    }

    #[test]
    fn only_selector_parser_expands_bare_weapon_to_all_gear_layers() {
        let selection = parse_only_selectors("weapon").unwrap();
        assert!(selection.subsystems.contains(&Subsystem::Gear));
        for part in [
            MutablePart::Base,
            MutablePart::Prefix,
            MutablePart::Suffix,
            MutablePart::Ascended,
        ] {
            assert!(selection.has_part(part, Some(Slot::MainHand)));
            assert!(selection.has_part(part, Some(Slot::OffHand)));
            assert!(!selection.has_part(part, Some(Slot::Head)));
        }
        assert!(!selection.has_part(MutablePart::RelicBonus, Some(Slot::MainHand)));
        assert!(!selection.has_part(MutablePart::RelicBonus, Some(Slot::OffHand)));
    }

    #[test]
    fn only_selector_parser_rejects_slot_qualified_non_slot_domains() {
        for selector in [
            "skills:Head",
            "skill:Head",
            "mastery:Head",
            "attributes:Ring1",
            "devotions:Relic",
        ] {
            assert!(
                parse_only_selectors(selector).is_err(),
                "selector should be rejected: {selector}"
            );
        }
    }

    #[test]
    fn only_selector_parser_adds_relic_bonus_only_for_bare_relic() {
        let relic = parse_only_selectors("relic").unwrap();
        assert!(relic.has_part(MutablePart::RelicBonus, Some(Slot::Relic)));
        assert!(!relic.has_part(MutablePart::RelicBonus, Some(Slot::Head)));

        let weapon = parse_only_selectors("weapon").unwrap();
        assert!(!weapon.has_part(MutablePart::RelicBonus, Some(Slot::Relic)));
    }

    #[test]
    fn only_selector_parser_canonicalizes_granular_scopes() {
        let selection = parse_only_selectors("base:Head,component:Ring1,devotions").unwrap();
        assert_eq!(
            selection.canonical_selectors(),
            vec!["devotions", "base:Head", "components:Ring 1"]
        );

        let weapon = parse_only_selectors("weapon").unwrap();
        assert_eq!(
            weapon.canonical_selectors(),
            vec![
                "base:Main Hand",
                "base:Off Hand",
                "prefix:Main Hand",
                "prefix:Off Hand",
                "suffix:Main Hand",
                "suffix:Off Hand",
                "ascended:Main Hand",
                "ascended:Off Hand",
            ]
        );
    }

    #[test]
    fn ascended_subsystem_freezes_ordinary_gear_layers_only() {
        let baseline = baseline_build();
        let selected = BTreeSet::from([Subsystem::Ascended]);
        let preset = subsystem_preset(&selected, &baseline);
        let (trees, items, devotions) = fixture_context();
        let ctx = base_ctx(&trees, &items, &devotions, Some(&baseline));
        let compiled = compile_ok(&preset, &ctx);
        assert_eq!(
            compiled.gear.base.get(&Slot::Head),
            Some(&CompiledSlotBase::Frozen(
                baseline.gear.items.get(&Slot::Head).cloned()
            ))
        );
        assert_eq!(
            compiled.gear.prefix.get(&Slot::Head),
            Some(&baseline.gear.prefix.get(&Slot::Head).cloned())
        );
        assert!(!compiled.gear.ascended.contains_key(&Slot::Head));
    }

    #[test]
    fn subsystem_preset_freezes_every_unselected_domain() {
        let baseline = baseline_build();
        for selected_domain in Subsystem::ALL {
            let selected = [selected_domain].into_iter().collect();
            let preset = subsystem_preset(&selected, &baseline);
            assert_eq!(preset.masteries, MasteryPolicy::Fixed(baseline.classes));
            assert_eq!(preset.rotation, RotationPolicy::FrozenToBaseline);
            assert_eq!(
                preset.skills.frozen_to_baseline,
                selected_domain != Subsystem::Skills
            );
            assert_eq!(
                preset.devotions.frozen_to_baseline,
                selected_domain != Subsystem::Devotions
            );
            assert_eq!(
                preset.attributes == AttributePolicy::FrozenToBaseline,
                selected_domain != Subsystem::Attributes
            );
            assert_eq!(
                preset.gear.slots.len() == crate::items::SLOTS.len(),
                selected_domain != Subsystem::Gear
            );
            assert_eq!(
                preset.components.frozen.len() == crate::items::SLOTS.len(),
                selected_domain != Subsystem::Components
            );
            assert_eq!(
                preset.augments.frozen.len() == crate::items::SLOTS.len(),
                selected_domain != Subsystem::Augments
            );
        }
    }

    #[test]
    fn mastery_rank_uses_owning_class_slot_not_global_tree_position() {
        let (mut trees, _, _) = fixture_context();
        // Policy validation receives all loaded class trees, while a build
        // stores only one mastery rank per selected class. An unrelated tree
        // before the selected classes must not shift those rank lookups.
        trees.insert(0, tree(99, "Other", Vec::new()));
        let build = Build {
            classes: [1, 2],
            mastery: [7, 11],
            ..Default::default()
        };

        assert_eq!(mastery_rank(&build, &trees, "trees/A-mastery"), Some(7));
        assert_eq!(mastery_rank(&build, &trees, "trees/B-mastery"), Some(11));
        assert_eq!(mastery_rank(&build, &trees, "trees/Other-mastery"), None);
    }

    #[test]
    fn whole_slot_freeze_keeps_legacy_affix_semantics() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline
            .gear
            .prefix
            .insert(Slot::Head, "prefix/old".to_string());
        baseline
            .gear
            .suffix
            .insert(Slot::Head, "suffix/old".to_string());
        baseline
            .gear
            .ascended
            .insert(Slot::Head, "ascended/old".to_string());
        let mut user = UserPolicy::default();
        user.gear.slots.insert(
            "Head".to_string(),
            SlotGearPolicy {
                base: SlotBaseState::Frozen,
                required: None,
                ..Default::default()
            },
        );
        let legacy_policy = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert!(legacy_policy.gear.prefix.is_empty());
        let mut changed = baseline.clone();
        changed
            .gear
            .prefix
            .insert(Slot::Head, "prefix/new".to_string());
        assert!(legacy_policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        changed
            .gear
            .prefix
            .insert(Slot::Head, "prefix/old".to_string());
        changed
            .gear
            .suffix
            .insert(Slot::Head, "suffix/new".to_string());
        changed
            .gear
            .ascended
            .insert(Slot::Head, "ascended/new".to_string());
        assert!(legacy_policy.is_valid(&changed, &items, &trees, &devotions.constellations));

        user.gear.slots.get_mut("Head").unwrap().base = SlotBaseState::BaseAndAffixesFrozen;
        let affix_policy = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(affix_policy.gear.prefix.len(), 1);
        assert_eq!(
            affix_policy.gear.ascended.get(&Slot::Head),
            Some(&Some("ascended/old".to_string()))
        );
        assert!(!affix_policy.is_valid(&changed, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn change_counts_use_the_original_baseline_for_all_domains() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let constellations = devotions.constellations.clone();
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(Slot::Head, "items/head-2".to_string());
        candidate
            .gear
            .component
            .insert(Slot::Head, "component/new".to_string());
        candidate
            .gear
            .augment
            .insert(Slot::Head, "augment/new".to_string());
        candidate.skills.points.insert("skills/a1".to_string(), 15);
        candidate.skills.points.insert("skills/b1".to_string(), 5);
        candidate.attributes = [41, 29, 20];
        candidate.devotions = DevotionSet {
            constellations: vec!["const/ulzaad".to_string()],
            stars: Vec::new(),
            points_spent: 1,
        };
        candidate.skills.points.insert("skills/a2".to_string(), 1);

        let policy = CompiledBuildPolicy {
            masteries: MasteryPolicy::Free,
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_gear_base_changes: Some(1),
                max_ascended_changes: None,
                max_component_changes: Some(1),
                max_augment_changes: Some(1),
                max_skill_points_moved: Some(2),
                max_attribute_points_moved: Some(1),
                max_devotion_stars_different: Some(3),
                max_constellations_different: Some(2),
                max_added_buttons: Some(1),
            },
            ..Default::default()
        };
        let counts = policy
            .change_counts(&candidate, &trees, &constellations)
            .expect("baseline snapshot");
        assert_eq!(counts.gear_base_changes, 1);
        assert_eq!(counts.component_changes, 1);
        assert_eq!(counts.augment_changes, 1);
        assert_eq!(counts.skill_points_moved, 2);
        assert_eq!(counts.attribute_points_moved, 1);
        assert_eq!(counts.devotion_stars_different, 3);
        assert_eq!(counts.constellations_different, 2);
        assert_eq!(counts.added_buttons, 1);
        assert!(policy.is_valid(&candidate, &items, &trees, &constellations));

        let mut a = baseline.clone();
        a.gear.items.insert(Slot::Head, "items/head-2".to_string());
        a.gear.items.insert(Slot::Feet, "items/boots-1".to_string());
        let mut b = a.clone();
        b.gear.items.insert(Slot::Head, "items/head-1".to_string());
        let distance = policy
            .change_counts(&b, &trees, &constellations)
            .expect("baseline snapshot")
            .gear_base_changes;
        assert_eq!(distance, 1, "B is judged against baseline, not A");

        let mut over = candidate;
        over.gear
            .items
            .insert(Slot::Feet, "items/boots-1".to_string());
        assert!(!policy.is_valid(&over, &items, &trees, &constellations));
        assert!(
            policy
                .validate(&over, &items, &trees, &constellations)
                .violations
                .iter()
                .any(|v| v.domain == "gear_base_changes")
        );

        let frozen = CompiledBuildPolicy {
            baseline: Some(baseline_build()),
            change_budgets: ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            gear: CompiledGearPolicy {
                base: [(
                    Slot::Head,
                    CompiledSlotBase::Frozen(Some("items/head-1".to_string())),
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!frozen.is_valid(&over, &items, &trees, &constellations));
    }

    #[test]
    fn skill_refund_and_spend_use_the_implicit_unspent_bucket() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let policy = CompiledBuildPolicy {
            masteries: MasteryPolicy::Free,
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_skill_points_moved: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut refund = baseline.clone();
        refund.skills.points.insert("skills/a1".to_string(), 15);
        assert_eq!(
            policy
                .change_counts(&refund, &trees, &devotions.constellations)
                .unwrap()
                .skill_points_moved,
            1
        );
        assert!(policy.is_valid(&refund, &items, &trees, &devotions.constellations));
        let mut spend_unspent = baseline.clone();
        spend_unspent
            .skills
            .points
            .insert("skills/a2".to_string(), 1);
        assert_eq!(
            policy
                .change_counts(&spend_unspent, &trees, &devotions.constellations)
                .unwrap()
                .skill_points_moved,
            1,
            "spending one implicit unspent point has distance one"
        );
        assert!(policy.is_valid(&spend_unspent, &items, &trees, &devotions.constellations));
        let mut two_transfers = baseline;
        two_transfers
            .skills
            .points
            .insert("skills/a1".to_string(), 14);
        two_transfers
            .skills
            .points
            .insert("skills/b1".to_string(), 6);
        assert_eq!(
            policy
                .change_counts(&two_transfers, &trees, &devotions.constellations)
                .unwrap()
                .skill_points_moved,
            2
        );
        assert!(!policy.is_valid(&two_transfers, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn each_change_budget_accepts_one_change_and_rejects_two() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let check = |budget: ChangeBudgets, within: Build, over: Build| {
            let policy = CompiledBuildPolicy {
                baseline: Some(baseline.clone()),
                change_budgets: budget,
                ..Default::default()
            };
            assert!(policy.is_valid(&within, &items, &trees, &devotions.constellations));
            assert!(!policy.is_valid(&over, &items, &trees, &devotions.constellations));
        };

        let mut component = baseline.clone();
        component
            .gear
            .component
            .insert(Slot::Head, "component/a".into());
        let mut component_over = component.clone();
        component_over
            .gear
            .component
            .insert(Slot::Feet, "component/b".into());
        check(
            ChangeBudgets {
                max_component_changes: Some(1),
                ..Default::default()
            },
            component,
            component_over,
        );

        let mut augment = baseline.clone();
        augment.gear.augment.insert(Slot::Head, "augment/a".into());
        let mut augment_over = augment.clone();
        augment_over
            .gear
            .augment
            .insert(Slot::Feet, "augment/b".into());
        check(
            ChangeBudgets {
                max_augment_changes: Some(1),
                ..Default::default()
            },
            augment,
            augment_over,
        );

        let mut attrs = baseline.clone();
        attrs.attributes = [41, 29, 20];
        let mut attrs_over = baseline.clone();
        attrs_over.attributes = [42, 28, 20];
        check(
            ChangeBudgets {
                max_attribute_points_moved: Some(1),
                ..Default::default()
            },
            attrs,
            attrs_over,
        );

        let mut stars = baseline.clone();
        stars.devotions.constellations.clear();
        stars.devotions.stars = vec!["star/beh1".into()];
        let mut stars_over = stars.clone();
        stars_over.devotions.stars.push("star/ulz1".into());
        check(
            ChangeBudgets {
                max_devotion_stars_different: Some(1),
                ..Default::default()
            },
            stars,
            stars_over,
        );

        let mut constellations = baseline.clone();
        constellations
            .devotions
            .constellations
            .push("const/ulzaad".into());
        let mut constellations_over = constellations.clone();
        constellations_over.devotions.constellations = vec!["const/ulzaad".into()];
        check(
            ChangeBudgets {
                max_constellations_different: Some(1),
                ..Default::default()
            },
            constellations,
            constellations_over,
        );

        let policy = CompiledBuildPolicy {
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_added_buttons: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(policy.is_valid_with_button_counts(
            &baseline,
            &items,
            &trees,
            &devotions.constellations,
            2,
            3
        ));
        assert!(!policy.is_valid_with_button_counts(
            &baseline,
            &items,
            &trees,
            &devotions.constellations,
            2,
            4
        ));
    }

    #[test]
    fn constellation_distance_is_strict_explicit_set_distance() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let mut star_only = baseline.clone();
        star_only.devotions.constellations.clear();
        star_only.devotions.stars = vec!["star/beh1".into(), "star/beh2".into()];
        let policy = CompiledBuildPolicy {
            baseline: Some(baseline),
            change_budgets: ChangeBudgets {
                max_devotion_stars_different: Some(0),
                max_constellations_different: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        let counts = policy
            .change_counts(&star_only, &trees, &devotions.constellations)
            .unwrap();
        assert_eq!(counts.devotion_stars_different, 0);
        assert_eq!(counts.constellations_different, 1);
        assert!(!policy.is_valid(&star_only, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn frozen_devotions_normalize_mixed_stars_and_constellations() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline.devotions.stars = vec!["star/beh1".into()];
        let user = UserPolicy {
            devotions: DevotionPolicy {
                frozen_to_baseline: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let policy = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(
            policy.devotions.frozen_layout,
            Some(vec!["star/beh1".into(), "star/beh2".into()])
        );
        let mut equivalent = baseline.clone();
        equivalent.devotions.stars.clear();
        assert!(policy.is_valid(&equivalent, &items, &trees, &devotions.constellations));
        let mut incomplete = baseline;
        incomplete.devotions.constellations.clear();
        assert!(!policy.is_valid(&incomplete, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn evaluator_button_distance_accepts_and_rejects_granted_buttons() {
        let (trees, items, devotions) = fixture_context();
        let policy = CompiledBuildPolicy {
            baseline: Some(baseline_build()),
            change_budgets: ChangeBudgets {
                max_added_buttons: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let candidate = baseline_build();
        assert!(policy.is_valid_with_button_counts(
            &candidate,
            &items,
            &trees,
            &devotions.constellations,
            2,
            3
        ));
        assert!(!policy.is_valid_with_button_counts(
            &candidate,
            &items,
            &trees,
            &devotions.constellations,
            2,
            4
        ));
    }

    #[test]
    fn whole_slot_freeze_includes_the_relic_bonus() {
        let (trees, items, devotions) = fixture_context();
        let mut baseline = baseline_build();
        baseline.gear.relic_bonus = Some("relic/old".into());
        let mut user = UserPolicy::default();
        user.gear.slots.insert(
            "Relic".into(),
            SlotGearPolicy {
                base: SlotBaseState::Frozen,
                ..Default::default()
            },
        );
        let policy = compile_ok(
            &user,
            &base_ctx(&trees, &items, &devotions, Some(&baseline)),
        );
        assert_eq!(policy.gear.relic_bonus, Some(Some("relic/old".into())));
        let mut changed = baseline.clone();
        changed.gear.relic_bonus = Some("relic/new".into());
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn freezes_override_nonzero_change_budgets_in_each_frozen_domain() {
        let (trees, items, devotions) = fixture_context();
        let baseline = baseline_build();
        let buttons: Vec<String> = trees
            .iter()
            .flat_map(|tree| tree.skills.iter())
            .filter(|skill| {
                baseline
                    .skills
                    .points
                    .get(&skill.path)
                    .copied()
                    .unwrap_or(0)
                    > 0
                    && button_class(skill).is_button()
            })
            .map(|skill| skill.path.clone())
            .collect();
        let policy = CompiledBuildPolicy {
            masteries: MasteryPolicy::Free,
            baseline: Some(baseline.clone()),
            change_budgets: ChangeBudgets {
                max_gear_base_changes: Some(5),
                max_ascended_changes: Some(5),
                max_component_changes: Some(5),
                max_augment_changes: Some(5),
                max_skill_points_moved: Some(5),
                max_attribute_points_moved: Some(5),
                max_devotion_stars_different: Some(5),
                max_constellations_different: Some(5),
                max_added_buttons: Some(5),
            },
            gear: CompiledGearPolicy {
                base: [(
                    Slot::Head,
                    CompiledSlotBase::Frozen(Some("items/head-1".into())),
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            },
            components: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            augments: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            skills: CompiledSkillPolicy {
                pins: [
                    ("skills/a1".into(), vec![SkillPinKind::Exact(16)]),
                    ("trees/A-mastery".into(), vec![SkillPinKind::Exact(0)]),
                    ("trees/B-mastery".into(), vec![SkillPinKind::Exact(0)]),
                ]
                .into_iter()
                .collect(),
            },
            attributes: CompiledAttributePolicy::FrozenToBaseline(baseline.attributes),
            devotions: CompiledDevotionPolicy {
                frozen_layout: Some(vec!["star/beh1".into(), "star/beh2".into()]),
                ..Default::default()
            },
            rotation: CompiledRotationPolicy::FrozenToBaseline {
                main_skill: baseline.main_skill.clone(),
                buttons,
            },
        };
        assert!(
            policy.is_valid(&baseline, &items, &trees, &devotions.constellations),
            "baseline violations: {:?}",
            policy.validate(&baseline, &items, &trees, &devotions.constellations)
        );

        let mut changed = baseline.clone();
        changed.gear.items.insert(Slot::Head, "items/head-2".into());
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed
            .gear
            .component
            .insert(Slot::Head, "component/new".into());
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed
            .gear
            .augment
            .insert(Slot::Head, "augment/new".into());
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed.skills.points.insert("skills/a1".into(), 15);
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed.attributes[0] += 1;
        changed.attributes[1] -= 1;
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed.devotions.constellations.clear();
        changed.devotions.stars = vec!["star/beh1".into()];
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed.mastery[0] = 1;
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
        let mut changed = baseline.clone();
        changed.main_skill = Some("skills/b1".into());
        assert!(!policy.is_valid(&changed, &items, &trees, &devotions.constellations));
    }

    #[test]
    fn change_budgets_without_a_baseline_fail_at_compile_time() {
        let (trees, items, devotions) = fixture_context();
        let user = UserPolicy {
            change_budgets: ChangeBudgets {
                max_gear_base_changes: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            compile_err(&user, &base_ctx(&trees, &items, &devotions, None)),
            PolicyError::ChangeBudgetsWithoutBaseline
        );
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
                ..Default::default()
            },
            components: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            augments: CompiledAddonPolicy {
                frozen: [(Slot::Head, None)].into_iter().collect(),
            },
            attributes: CompiledAttributePolicy::FrozenToBaseline([40, 30, 20]),
            rotation: CompiledRotationPolicy::Free,
            ..Default::default()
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
        // min/max), so enforcement can distinguish >0 from >=n.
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
                            ..Default::default()
                        },
                    ),
                    (
                        "Feet".to_string(),
                        SlotGearPolicy {
                            base: SlotBaseState::Free,
                            required: Some("items/boots-1".to_string()),
                            ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
                        ..Default::default()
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
        // is stable, so callers can diff two compiled policies or hash them.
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
                        ..Default::default()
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

    #[test]
    fn change_cost_defaults_and_invalid_pairs_are_typed() {
        let weights = ChangeCostWeights::default();
        assert_eq!(weights.gear_replacement, 10.0);
        assert_eq!(weights.component, 1.0);
        assert_eq!(weights.augment, 0.5);
        assert_eq!(weights.skill_point, 0.1);
        assert_eq!(weights.devotion_star, 0.2);
        assert_eq!(weights.new_button, 5.0);
        assert_eq!(weights.attribute, 0.0);
        assert_eq!(weights.constellation, 0.0);
        assert!(weights.mastery.is_none());
        assert!(ChangeCostWeights::from_pairs(["unknown=1"]).is_err());
        assert!(ChangeCostWeights::from_pairs(["gear=1", "gear=2"]).is_err());
        assert!(ChangeCostWeights::from_pairs(["gear=-1"]).is_err());
        assert!(ChangeCostWeights::from_pairs(["gear=NaN"]).is_err());
        assert!(ChangeCostWeights::from_pairs(["gear=1", "gear_replacement=2"]).is_err());
    }

    #[test]
    fn weighted_cost_rejects_mastery_by_default_and_allows_finite_override() {
        let baseline = Build::default();
        let mut candidate = baseline.clone();
        candidate.mastery[0] = 1;
        let counts = ChangeCounts::default();
        assert_eq!(gear_replacements_between(&baseline, &candidate), 0);
        assert!(
            WeightedChangeCost::between(
                &baseline,
                &candidate,
                counts,
                &ChangeCostWeights::default(),
            )
            .is_err()
        );
        let weights = ChangeCostWeights {
            mastery: Some(20.0),
            ..Default::default()
        };
        let cost = WeightedChangeCost::between(&baseline, &candidate, counts, &weights).unwrap();
        assert_eq!(cost.gear_replacement, 0.0);
        assert_eq!(cost.mastery, 20.0);
        assert_eq!(cost.total, 20.0);

        let mut class_changed = baseline.clone();
        class_changed.classes = [1, 0];
        assert!(
            WeightedChangeCost::between(
                &baseline,
                &class_changed,
                ChangeCounts::default(),
                &ChangeCostWeights::default(),
            )
            .is_err()
        );
    }

    #[test]
    fn gear_base_affix_and_relic_changes_charge_once_per_slot() {
        let mut baseline = Build::default();
        baseline.gear.items.insert(Slot::Head, "base-a".to_string());
        baseline
            .gear
            .prefix
            .insert(Slot::Head, "prefix-a".to_string());
        baseline.gear.relic_bonus = Some("relic-a".to_string());
        let mut candidate = baseline.clone();
        candidate
            .gear
            .items
            .insert(Slot::Head, "base-b".to_string());
        candidate
            .gear
            .prefix
            .insert(Slot::Head, "prefix-b".to_string());
        candidate.gear.relic_bonus = Some("relic-b".to_string());
        let counts = ChangeCounts::between(&baseline, &candidate, &[], &HashMap::new());
        assert_eq!(counts.gear_base_changes, 1);
        assert_eq!(gear_replacements_between(&baseline, &candidate), 2);
    }

    #[test]
    fn weighted_cost_covers_every_term_and_zero_overrides() {
        let baseline = Build::default();
        let mut candidate = baseline.clone();
        candidate.mastery[0] = 1;
        candidate.gear.items.insert(Slot::Head, "head".to_string());
        let counts = ChangeCounts {
            gear_base_changes: 1,
            ascended_changes: 0,
            component_changes: 2,
            augment_changes: 3,
            skill_points_moved: 4,
            attribute_points_moved: 5,
            devotion_stars_different: 6,
            constellations_different: 7,
            added_buttons: 8,
        };
        let weights = ChangeCostWeights::from_pairs([
            "gear=2",
            "component=3",
            "augment=4",
            "skill=5",
            "devotion=6",
            "button=7",
            "attribute=8",
            "constellation=9",
            "mastery=10",
        ])
        .unwrap();
        let cost = WeightedChangeCost::between_with_resolved_buttons(
            &baseline, &candidate, counts, 8, &weights,
        )
        .unwrap();
        assert_eq!(cost.gear_replacement, 2.0);
        assert_eq!(cost.component, 6.0);
        assert_eq!(cost.augment, 12.0);
        assert_eq!(cost.skill_point, 20.0);
        assert_eq!(cost.devotion_star, 36.0);
        assert_eq!(cost.new_button, 56.0);
        assert_eq!(cost.attribute, 40.0);
        assert_eq!(cost.constellation, 63.0);
        assert_eq!(cost.mastery, 10.0);
        assert_eq!(cost.total, 245.0);

        let zero = ChangeCostWeights::from_pairs([
            "gear=0",
            "component=0",
            "augment=0",
            "skill=0",
            "devotion=0",
            "button=0",
            "attribute=0",
            "constellation=0",
            "mastery=0",
        ])
        .unwrap();
        assert_eq!(
            WeightedChangeCost::between_with_resolved_buttons(
                &baseline, &candidate, counts, 8, &zero,
            )
            .unwrap()
            .total,
            0.0
        );
    }
}
