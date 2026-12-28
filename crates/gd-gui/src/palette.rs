//! Shared colors and player-facing labels for Grim Dawn UI panels.

use eframe::egui::Color32;
use gd_evaluator::quality::Difficulty;
use gd_model::items::{Classification, Item, Slot};

pub(crate) const POSITIVE: Color32 = Color32::from_rgb(107, 217, 138);
pub(crate) const NEGATIVE: Color32 = Color32::from_rgb(242, 116, 116);
pub(crate) const WARNING: Color32 = Color32::from_rgb(230, 177, 93);
pub(crate) const NEUTRAL: Color32 = Color32::from_rgb(151, 165, 184);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DamageKind {
    Physical,
    Pierce,
    Fire,
    Cold,
    Lightning,
    Acid,
    Vitality,
    Aether,
    Chaos,
    Bleeding,
    Elemental,
    All,
}

impl DamageKind {
    /// Parse a damage label or structured keyword supplied by the stat source.
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Some(match label.trim().to_ascii_lowercase().as_str() {
            "physical" | "internal trauma" | "internaltrauma" | "trauma" => Self::Physical,
            "pierce" | "piercing" => Self::Pierce,
            "fire" | "burn" => Self::Fire,
            "cold" | "frostburn" | "frost burn" => Self::Cold,
            "lightning" | "electrocute" => Self::Lightning,
            "acid" | "poison" | "poison & acid" | "acid & poison" => Self::Acid,
            "vitality" | "vitality decay" | "vitalitydecay" | "life" | "lifedecay" => {
                Self::Vitality
            }
            "aether" => Self::Aether,
            "chaos" => Self::Chaos,
            "bleeding" | "bleed" => Self::Bleeding,
            "elemental" | "elemental damage" => Self::Elemental,
            "all damage" | "all" => Self::All,
            _ => return None,
        })
    }

    pub(crate) const fn color(self) -> Color32 {
        match self {
            Self::Physical => Color32::from_rgb(221, 229, 238),
            Self::Pierce => Color32::from_rgb(216, 199, 155),
            Self::Fire => Color32::from_rgb(255, 122, 61),
            Self::Cold => Color32::from_rgb(92, 200, 255),
            Self::Lightning => Color32::from_rgb(126, 168, 255),
            Self::Acid => Color32::from_rgb(107, 217, 104),
            Self::Vitality => Color32::from_rgb(217, 83, 143),
            Self::Aether => Color32::from_rgb(92, 230, 200),
            Self::Chaos => Color32::from_rgb(232, 74, 95),
            Self::Bleeding => Color32::from_rgb(232, 93, 117),
            Self::Elemental => Color32::from_rgb(192, 170, 255),
            Self::All => Color32::from_rgb(246, 224, 172),
        }
    }
}

pub(crate) fn damage_color(label: &str) -> Color32 {
    DamageKind::from_label(label).map_or(NEUTRAL, DamageKind::color)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rarity {
    Common,
    Magical,
    Rare,
    MonsterInfrequent,
    Epic,
    Legendary,
    Set,
}

impl Rarity {
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Some(match label.trim().to_ascii_lowercase().as_str() {
            "common" => Self::Common,
            "magic" | "magical" => Self::Magical,
            "rare" => Self::Rare,
            "monster infrequent" | "monsterinfrequent" | "mi" => Self::MonsterInfrequent,
            "epic" => Self::Epic,
            "legendary" => Self::Legendary,
            "set" => Self::Set,
            _ => return None,
        })
    }

    pub(crate) fn for_item(item: &Item) -> Self {
        if item
            .set
            .as_deref()
            .is_some_and(|set| !set.trim().is_empty())
        {
            Self::Set
        } else {
            Self::from(item.classification)
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Common => "Common",
            Self::Magical => "Magical",
            Self::Rare => "Rare",
            Self::MonsterInfrequent => "Monster Infrequent",
            Self::Epic => "Epic",
            Self::Legendary => "Legendary",
            Self::Set => "Set",
        }
    }

    pub(crate) const fn color(self) -> Color32 {
        match self {
            Self::Common => Color32::from_rgb(220, 226, 234),
            Self::Magical => Color32::from_rgb(255, 224, 102),
            Self::Rare => Color32::from_rgb(92, 224, 123),
            Self::MonsterInfrequent => Color32::from_rgb(148, 236, 89),
            Self::Epic => Color32::from_rgb(93, 169, 255),
            Self::Legendary => Color32::from_rgb(179, 136, 255),
            Self::Set => Color32::from_rgb(102, 213, 203),
        }
    }
}

impl From<Classification> for Rarity {
    fn from(classification: Classification) -> Self {
        match classification {
            Classification::Common | Classification::Other => Self::Common,
            Classification::Magical => Self::Magical,
            Classification::Rare => Self::Rare,
            Classification::Epic => Self::Epic,
            Classification::Legendary => Self::Legendary,
            Classification::Set => Self::Set,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatTone {
    Positive,
    Negative,
    Warning,
    Neutral,
}

impl StatTone {
    pub(crate) const fn color(self) -> Color32 {
        match self {
            Self::Positive => POSITIVE,
            Self::Negative => NEGATIVE,
            Self::Warning => WARNING,
            Self::Neutral => NEUTRAL,
        }
    }

    fn from_delta(value: f32) -> Self {
        if !value.is_finite() || value == 0.0 {
            Self::Neutral
        } else if value > 0.0 {
            Self::Positive
        } else {
            Self::Negative
        }
    }
}

pub(crate) fn delta_color(value: f32) -> Color32 {
    StatTone::from_delta(value).color()
}

/// Use typed stat metadata so localized display text can change independently.
/// A warning or meaningful sign takes precedence over the damage hue.
pub(crate) fn item_stat_color(damage: Option<DamageKind>, tone: StatTone) -> Color32 {
    match (damage, tone) {
        (Some(kind), StatTone::Neutral) => kind.color(),
        _ => tone.color(),
    }
}

pub(crate) fn slot_label(slot: Slot) -> &'static str {
    slot.name()
}

pub(crate) const fn difficulty_label(difficulty: Difficulty) -> &'static str {
    match difficulty {
        Difficulty::Normal => "Normal",
        Difficulty::Elite => "Elite",
        Difficulty::Ultimate => "Ultimate",
        Difficulty::Ascendant => "Ascendant",
    }
}

/// Prefer resolved display names. Hide record paths and unresolved
/// localization tags, and translate recognized internal terms.
pub(crate) fn player_label(value: &str) -> Option<&str> {
    let value = value.trim();
    let key = value.to_ascii_lowercase();
    if key.contains(".dbr") || key.starts_with("records/") || key.starts_with("records\\") {
        return None;
    }
    if value.strip_prefix("tag").is_some_and(|suffix| {
        suffix.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit())
    }) {
        return None;
    }
    Some(match key.as_str() {
        "" | "none" | "unknown" | "null" => return None,
        "mainhand" => slot_label(Slot::MainHand),
        "offhand" => slot_label(Slot::OffHand),
        "ring1" => slot_label(Slot::Ring1),
        "ring2" => slot_label(Slot::Ring2),
        "offensiveability" => "Offensive Ability",
        "defensiveability" => "Defensive Ability",
        "characterlife" => "Health",
        "characterenergy" => "Energy",
        _ => value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_damage_categories_have_distinct_colors() {
        let cases = [
            ("Physical", DamageKind::Physical),
            ("Pierce", DamageKind::Pierce),
            ("Fire", DamageKind::Fire),
            ("Cold", DamageKind::Cold),
            ("Lightning", DamageKind::Lightning),
            ("Acid", DamageKind::Acid),
            ("Vitality", DamageKind::Vitality),
            ("Aether", DamageKind::Aether),
            ("Chaos", DamageKind::Chaos),
            ("Bleeding", DamageKind::Bleeding),
            ("Elemental", DamageKind::Elemental),
            ("All Damage", DamageKind::All),
        ];
        let mut colors = std::collections::HashSet::new();
        for (label, kind) in cases {
            assert_eq!(DamageKind::from_label(label), Some(kind));
            assert!(colors.insert(damage_color(label)));
            assert_ne!(damage_color(label), NEUTRAL);
        }
    }

    #[test]
    fn damage_over_time_aliases_inherit_their_damage_color() {
        for (alias, base) in [
            ("Internal Trauma", "Physical"),
            ("Burn", "Fire"),
            ("Frostburn", "Cold"),
            ("Electrocute", "Lightning"),
            ("Poison", "Acid"),
            ("Vitality Decay", "Vitality"),
            ("Bleed", "Bleeding"),
        ] {
            assert_eq!(damage_color(alias), damage_color(base));
        }
    }

    #[test]
    fn rarity_labels_and_colors_cover_all_tiers() {
        let cases = [
            (Rarity::Common, "Common"),
            (Rarity::Magical, "Magical"),
            (Rarity::Rare, "Rare"),
            (Rarity::MonsterInfrequent, "Monster Infrequent"),
            (Rarity::Epic, "Epic"),
            (Rarity::Legendary, "Legendary"),
            (Rarity::Set, "Set"),
        ];
        let mut colors = std::collections::HashSet::new();
        for (rarity, label) in cases {
            assert_eq!(rarity.label(), label);
            assert_eq!(Rarity::from_label(label), Some(rarity));
            assert!(colors.insert(rarity.color()));
        }
        assert_eq!(Rarity::from(Classification::Set), Rarity::Set);
        assert_eq!(Rarity::from_label(" MI "), Some(Rarity::MonsterInfrequent));
    }

    #[test]
    fn player_facing_slot_and_difficulty_labels() {
        assert_eq!(
            gd_model::items::SLOTS
                .iter()
                .copied()
                .map(slot_label)
                .collect::<Vec<_>>(),
            [
                "Head",
                "Shoulders",
                "Chest",
                "Hands",
                "Legs",
                "Waist",
                "Feet",
                "Amulet",
                "Medal",
                "Ring 1",
                "Ring 2",
                "Main Hand",
                "Off Hand",
                "Relic",
            ]
        );
        assert_eq!(
            [
                Difficulty::Normal,
                Difficulty::Elite,
                Difficulty::Ultimate,
                Difficulty::Ascendant
            ]
            .map(difficulty_label),
            ["Normal", "Elite", "Ultimate", "Ascendant"],
        );
    }

    #[test]
    fn display_labels_hide_paths_and_unresolved_identifiers() {
        assert_eq!(player_label(" records\\items\\secret.DBR "), None);
        assert_eq!(player_label("Item: records/items/secret.dbr"), None);
        assert_eq!(player_label("tagWeaponSword01"), None);
        assert_eq!(player_label("MainHand"), Some("Main Hand"));
        assert_eq!(player_label("Ring1"), Some("Ring 1"));
        assert_eq!(player_label("offensiveAbility"), Some("Offensive Ability"));
        assert_eq!(player_label(" Thunder Blade "), Some("Thunder Blade"));
    }

    #[test]
    fn stat_colors_use_structured_metadata_and_delta_sign() {
        assert_eq!(damage_color("Firearm"), NEUTRAL);
        assert_eq!(damage_color("Chance to hit"), NEUTRAL);
        assert_eq!(
            item_stat_color(Some(DamageKind::Fire), StatTone::Neutral),
            damage_color("Fire")
        );
        assert_eq!(
            item_stat_color(Some(DamageKind::Fire), StatTone::Warning),
            WARNING
        );
        assert_eq!(item_stat_color(None, StatTone::Negative), NEGATIVE);
        assert_eq!(delta_color(2.0), POSITIVE);
        assert_eq!(delta_color(-2.0), NEGATIVE);
        assert_eq!(delta_color(0.0), NEUTRAL);
        assert_eq!(delta_color(f32::NAN), NEUTRAL);
    }
}
