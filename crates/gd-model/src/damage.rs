//! Damage-type tables and the sheet-grade damage model.

pub const N_TYPES: usize = 10;

/// Damage type indices (order matters: must match `type_name`).
pub const PHYS: u8 = 0;
pub const PIERCE: u8 = 1;
pub const FIRE: u8 = 2;
pub const COLD: u8 = 3;
pub const LIGHTNING: u8 = 4;
pub const AETHER: u8 = 5;
pub const CHAOS: u8 = 6;
pub const VITALITY: u8 = 7;
pub const POISON: u8 = 8;
pub const BLEEDING: u8 = 9;

pub const TYPE_NAMES: [&str; N_TYPES] = [
    "Physical",
    "Pierce",
    "Fire",
    "Cold",
    "Lightning",
    "Aether",
    "Chaos",
    "Vitality",
    "Poison",
    "Bleeding",
];

pub fn type_index(name: &str) -> Option<u8> {
    TYPE_NAMES.iter().position(|&t| t == name).map(|i| i as u8)
}

pub fn type_name(i: u8) -> &'static str {
    TYPE_NAMES[i as usize]
}

/// Field-name spelling of a type: the data spells vitality as "Life"
/// (display name is "Vitality" via tags).
pub fn field_name(i: u8) -> &'static str {
    if i == VITALITY { "Life" } else { type_name(i) }
}

/// Field prefix for flat damage of a type: `offensive{Type}`.
pub fn flat_field(i: u8) -> String {
    format!("offensive{}", field_name(i))
}

/// Field prefix for % damage of a type: `offensive{Type}Modifier`.
pub fn pct_field(i: u8) -> String {
    format!("offensive{}Modifier", field_name(i))
}

/// Resist field: `defensive{Type}` (flat %) and `defensive{Type}Modifier`.
pub fn resist_field(i: u8) -> String {
    format!("defensive{}", field_name(i))
}

pub fn max_resist_field(i: u8) -> String {
    format!("defensive{}MaxResist", field_name(i))
}

/// The target a build is attacking: resists plus the target's defensive
/// stats (DA, armor, absorption) and, for clear scoring, the density of the
/// pack the target sits in.
///
/// The resists-only evaluator entry points (`Evaluator::evaluate`,
/// `Evaluator::score`) use `TargetProfile::from_resists`, i.e. a target with
/// zero DA and zero armor, so outgoing crits use the character's OA against
/// no defense and physical hits are unmitigated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetProfile {
    pub resists: [f32; N_TYPES],
    /// Target defensive ability, used for outgoing crit/hit rolls.
    pub da: f32,
    /// Target armor value, used for physical mitigation.
    pub armor: f32,
    /// Target absorption percent (0-100), used for physical mitigation.
    pub absorption: f32,
    /// Whether the target can be frozen (e.g. ordinary bosses cannot).
    /// Debuffs that only apply to frozen targets — Olexra's Flash Freeze's
    /// fire-resist reduction — are ignored unless this is set.
    pub freeze_eligible: bool,
    /// Number of enemies in the pack this target is part of (1 = isolated
    /// single target). Only the clear-relevant profiles (dense trash pack,
    /// Shattered Realm boss room) set this above 1; the clear score of a
    /// profile with `pack_size <= 1` is zero by construction.
    pub pack_size: f32,
    /// Radius of the pack's spread area in meters; the pack density used by
    /// the clear model is `pack_size / (pi * pack_radius^2)` enemies per
    /// square meter.
    pub pack_radius: f32,
}

impl Default for TargetProfile {
    fn default() -> Self {
        Self {
            resists: [0.0; N_TYPES],
            da: 0.0,
            armor: 0.0,
            absorption: 0.0,
            freeze_eligible: false,
            pack_size: 1.0,
            pack_radius: 6.0,
        }
    }
}

impl TargetProfile {
    /// A resists-only target with explicit zero DA, zero armor, and zero
    /// absorption defaults.
    pub fn from_resists(resists: &[f32; N_TYPES]) -> Self {
        Self {
            resists: *resists,
            ..Self::default()
        }
    }

    /// One of the eight named target presets (the ensemble library), or
    /// `None` for an unknown name.
    ///
    /// The presets model the encounter families the documented robust-objective
    /// step names: the four boss variants (ordinary, high-DA, high-armor
    /// physical, high-resistance), the freeze-immune boss, the celestial,
    /// the dense trash pack, and the Shattered Realm boss room. Bosses are
    /// freeze-immune; trash can be frozen, so freeze-bound debuffs (Olexra's
    /// Flash Freeze) count only on the trash pack. The two clear profiles
    /// carry the pack density the clear score needs (`pack_size` > 1).
    pub fn preset(name: &str) -> Option<Self> {
        let t = |v: f32| [v; N_TYPES];
        let physical_heavy = |v: f32| {
            let mut r = [v; N_TYPES];
            r[PHYS as usize] = 10.0;
            r
        };
        let profile = match name {
            // Ordinary boss: moderate everything, freeze-immune.
            "boss" => Self {
                resists: t(30.0),
                da: 2_200.0,
                armor: 1_500.0,
                absorption: 70.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // High-DA boss: the OA/crit gate. PTH below 100 trims the
            // crit bands and the low-PTH miss band trims the hit mult.
            "high-da-boss" => Self {
                resists: t(30.0),
                da: 3_500.0,
                armor: 1_800.0,
                absorption: 70.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // High-armor physical target: physical damage faces the armor
            // wall; armor sits well above typical hits, so absorption covers
            // nearly the whole hit.
            "high-armor-physical" => Self {
                resists: physical_heavy(20.0),
                da: 2_000.0,
                armor: 6_000.0,
                absorption: 85.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // High-resistance target: resists near the 80% effective cap
            // punish narrow damage stacking and reward RR.
            "high-resist" => Self {
                resists: t(70.0),
                da: 2_200.0,
                armor: 1_500.0,
                absorption: 70.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // Freeze-immune target: explicit label for the boss that resists
            // freeze-bound debuff RR. The distinction matters when a profile
            // set mixes freeze-eligible trash with bosses.
            "freeze-immune" => Self {
                resists: t(25.0),
                da: 2_200.0,
                armor: 1_500.0,
                absorption: 70.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // Celestial: the classic endgame benchmark (the default target
            // of the pre- runs): high resists, DA, armor, absorption.
            "celestial" => Self {
                resists: t(60.0),
                da: 3_000.0,
                armor: 4_000.0,
                absorption: 100.0,
                freeze_eligible: false,
                ..Self::default()
            },
            // Dense trash pack: soft resists and defense, freeze-eligible,
            // 8 enemies in a 6 m radius disc.
            "trash-pack" => Self {
                resists: physical_heavy(15.0),
                da: 1_200.0,
                armor: 800.0,
                absorption: 50.0,
                freeze_eligible: true,
                pack_size: 8.0,
                pack_radius: 6.0,
            },
            // Shattered Realm boss room: a boss plus its adds — 12 enemies
            // in an 8 m disc, the clear target of ref [4]'s SR rebalance.
            "sr-boss-room" => Self {
                resists: t(35.0),
                da: 2_600.0,
                armor: 2_500.0,
                absorption: 70.0,
                freeze_eligible: false,
                pack_size: 12.0,
                pack_radius: 8.0,
            },
            _ => return None,
        };
        Some(profile)
    }

    /// The eight preset names in deterministic order (the ensemble order).
    pub const PRESETS: [&'static str; 8] = [
        "boss",
        "high-da-boss",
        "high-armor-physical",
        "high-resist",
        "freeze-immune",
        "celestial",
        "trash-pack",
        "sr-boss-room",
    ];

    /// The subset of presets the clear score is computed on: the pack
    /// profiles (`pack_size > 1`).
    pub fn is_clear_profile(&self) -> bool {
        self.pack_size > 1.0
    }
}

/// PTH (percent to hit) from OA/DA, per the community-verified formula.
pub fn pth(oa: f32, da: f32) -> f32 {
    (315.0 * oa) / (da + 3.5 * oa) + (oa - da) / 43.956 + 20.0
}

/// Crit chance of an outgoing attack: character OA against the target's DA.
/// PTH above 100 adds roll weight rather than being clamped, so sufficiently
/// high OA can make critical hits more reliable than 50%.
pub fn crit_chance(oa: f32, target_da: f32) -> f32 {
    let p = pth(oa, target_da).max(55.0);
    (p - 89.0).max(0.0) / p.max(100.0)
}

/// Expected outgoing damage multiplier including misses, the reduced-damage
/// band below 70 PTH, and the game's 1.1x through 1.5x critical tiers.
pub fn crit_mult(oa: f32, target_da: f32, crit_damage_pct: f32) -> f32 {
    let p = pth(oa, target_da).max(55.0);
    if p < 70.0 {
        return (p / 100.0) * (p / 70.0);
    }
    let total_weight = p.max(100.0);
    let normal = p.min(89.0);
    let tier = |start: f32, end: f32| (p.min(end) - start).max(0.0);
    let bonus = crit_damage_pct / 100.0;
    let weighted_damage = normal
        + tier(89.0, 104.0) * (1.1 + bonus)
        + tier(104.0, 119.0) * (1.2 + bonus)
        + tier(119.0, 129.0) * (1.3 + bonus)
        + tier(129.0, 134.0) * (1.4 + bonus)
        + (p - 134.0).max(0.0) * (1.5 + bonus);
    weighted_damage / total_weight
}

/// Effective resist after Grim Dawn's three resistance-reduction families,
/// capped at 80%. Negative resistance is intentionally preserved because it
/// amplifies damage.
///
/// Category order (community-verified):
/// 1. `-X% Resistance` debuffs stack additively onto the enemy's resist.
/// 2. `X% Reduced Target's Resistance` uses only the strongest applicable
///    value, applied multiplicatively (it flips direction when the resist
///    is already negative).
/// 3. `X Reduced Target's Resistance` uses only the strongest applicable
///    value, applied last as an absolute reduction.
pub fn effective_resist(
    enemy_resist: f32,
    rr_stack: f32,
    rr_reduced_pct: f32,
    rr_flat: f32,
) -> f32 {
    // All three inputs are positive-as-reduction amounts.
    let r1 = enemy_resist - rr_stack;
    let r2 = if r1 >= 0.0 {
        r1 * (1.0 - rr_reduced_pct / 100.0)
    } else {
        r1 * (1.0 + rr_reduced_pct / 100.0)
    };
    ((r2 - rr_flat) / 100.0).min(0.8)
}

/// Physical damage factor from armor after physical resistance. The caller
/// must pass the post-resistance physical hit; resistance is resolved before
/// armor in Grim Dawn. The portion covered by armor is reduced by
/// `absorption`, while damage above the armor value passes through.
pub fn armor_factor_post_resist(armor: f32, absorption: f32, post_resistance_hit: f32) -> f32 {
    if post_resistance_hit <= 0.0 {
        return 1.0;
    }
    let covered = armor.max(0.0).min(post_resistance_hit);
    let absorbed = covered * absorption.clamp(0.0, 1.0);
    1.0 - absorbed / post_resistance_hit
}

/// Baseline attacks-per-second factor for a weapon speed tag.
///
/// The sheet's "Attack Speed %" is the weapon's speed factor relative to a
/// 1.5 baseline, and sheet APS = 1.5 * factor. Measured factors:
///   - unarmed: 1.5 APS (sheet, no weapon)
///   - a12_sword001 "Cutlass" (tagAttackSpeedFast, offset -0.04):
///     AS% 96% -> 1.44 APS  => Fast contributes 0.0
///   - a12_axe001 "Cleaver" (tagAttackSpeedAverage, offset -0.10):
///     AS% 90% -> 1.35 APS  => Average contributes 0.0
///   - 2H sword (offset -0.14): AS% 86%  => Slow contributes 0.0
///   - 2H sword (offset -0.16): sheet APS read 1.17 => factor 0.94 for
///     VerySlow; the same session's AS% line for it read 86%, which does
///     not fit ANY constant factor at offset -0.16 (it would fit factor
///     1.00 only if that sword's true offset was -0.14). The two readings
///     contradict each other and no second observation exists: 0.94 is
///     provisional.
///
/// The weapon tooltip shows sheet APS * 21/16 (constant, unexplained).
///
/// # Reachability
///
/// Both extreme tags occur on player-usable weapons, so every tag below is
/// reachable by evaluation even where it cannot be obtained for measurement.
///
/// Per-record offsets overlap between adjacent bins (Slow -0.08..-0.16 vs
/// VerySlow -0.14..-0.24; VeryFast spans 0..+0.01), consistent with the
/// tag being a display bucket over a continuously varying offset. Under
/// that hypothesis every factor would be 1.00. That reading is NOT an
/// observation, so the constants stay as measured until one is.
///
/// # What observation validates each tag
///
/// Equip one weapon of the tag with zero attack-speed bonuses on the
/// character (no gear, skills, devotions) and read the sheet's
/// "Attack Speed %". With record offset `o`, the sheet must equal
/// `100 * (factor + o)`:
///   - VeryFast: predicts `100 * (1.00 + o)`. Confirms factor 1.00;
///     any other value names the real factor. Not craftable, so use a
///     drop (e.g. the sword/dagger records above).
///   - VerySlow: the single decisive test. `100 * (0.94 + o)` confirms
///     the current 0.94; any other value names the real factor and
///     updates the current provisional factor.
///   - Fast / Average / Slow are already validated at 1.00 (above); a
///     re-read would only re-confirm them.
///
/// The same procedure with a pet's `CharacterAttackSpeed*` tag on an
/// owning-weapon summon validates the mirrored pet constants.
pub fn base_aps(tag: &str) -> f32 {
    match tag {
        "tagAttackSpeedVerySlow" => 1.5 * 0.94,
        "tagAttackSpeedSlow" => 1.5 * 1.00,
        "tagAttackSpeedAverage" => 1.5 * 1.00,
        "tagAttackSpeedFast" => 1.5 * 1.00,
        "tagAttackSpeedVeryFast" => 1.5 * 1.00,
        "CharacterAttackSpeedVerySlow" => 1.5 * 0.94,
        "CharacterAttackSpeedSlow" => 1.5 * 1.00,
        "CharacterAttackSpeedAverage" => 1.5 * 1.00,
        "CharacterAttackSpeedFast" => 1.5 * 1.00,
        "CharacterAttackSpeedVeryFast" => 1.5 * 1.00,
        _ => 1.5 * 1.00,
    }
}

/// Base attacks-per-second for an equipped weapon.
///
/// The record's `characterBaseAttackSpeed` offset is a *fractional factor on
/// the 1.5 baseline*, not a raw APS addition: sheet APS =
/// `1.5 * (tag_factor + offset)`:
///   - Fast offset -0.04 -> 1.5 * 0.96 = 1.44
///   - Average offset -0.10 -> 1.5 * 0.90 = 1.35
///   - Slow offset -0.14 -> 1.5 * 0.86 = 1.29
///   - VerySlow offset -0.16 -> 1.5 * 0.78 = 1.17
pub fn weapon_aps(tag: Option<&str>, offset: f32) -> f32 {
    tag.map(base_aps).unwrap_or(1.5) + 1.5 * offset
}

/// Grim Tools' animation-rate constants. They are used as a ratio to fold
/// the equipped weapon offset into the displayed attack-speed percentage;
/// they are not the character sheet's attacks-per-second baseline.
const GT_RANGED_APS: f32 = 1.973_684_3;
const GT_MELEE_APS: f32 = 1.785_714_3;
const GT_DUAL_MELEE_THIRD_APS: f32 = 2.349_624;

/// Weapon inputs needed by Grim Tools' `getWeaponsAPS` normalization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponSpeedInput {
    pub ranged: bool,
    pub base_speed_offset: f32,
}

/// Equipped-weapon multiplier for the displayed attack-speed percentage.
///
/// This mirrors the ratio `getWeaponsAPS / getBaseAPSForCalc` in Grim Tools.
/// A shield/focus is represented by `None` and therefore does not create a
/// dual-wield profile. The resulting display percentage is later converted to
/// actual sheet APS with the game's 1.5 APS baseline; multiplying by a weapon
/// APS again would apply this factor twice.
pub fn displayed_attack_speed_factor(
    main: Option<WeaponSpeedInput>,
    off: Option<WeaponSpeedInput>,
) -> f32 {
    let Some(main) = main else {
        // Grim Tools falls back to a valid off-hand weapon if no main hand is
        // present. This is unusual in a legal build but makes the helper
        // faithful and useful for partially assembled search candidates.
        return off
            .map(|weapon| 1.0 + weapon.base_speed_offset)
            .unwrap_or(1.0);
    };
    let Some(off) = off else {
        return 1.0 + main.base_speed_offset;
    };

    let weapons_aps = if main.ranged {
        // The three dual-ranged animation terms simplify algebraically to
        // the average of the two offsets, but retaining the formula's meaning
        // here makes the provenance explicit.
        GT_RANGED_APS * (1.0 + (main.base_speed_offset + off.base_speed_offset) / 2.0)
    } else {
        (GT_MELEE_APS * (1.0 + main.base_speed_offset)
            + GT_MELEE_APS * (1.0 + off.base_speed_offset)
            + GT_DUAL_MELEE_THIRD_APS
                * (1.0 + 1.76 * (main.base_speed_offset + off.base_speed_offset)))
            / 3.0
    };
    // Grim Tools uses the ranged dual-wield animation baseline for both its
    // dual-ranged and dual-melee `getBaseAPSForCalc` branches.
    weapons_aps / GT_RANGED_APS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weapon_aps_offset_is_fractional_factor_on_baseline() {
        // Validated measurements (see weapon_aps doc).
        let cases: [(&str, f32, f32); 4] = [
            ("tagAttackSpeedFast", -0.04, 1.44),
            ("tagAttackSpeedAverage", -0.10, 1.35),
            ("tagAttackSpeedSlow", -0.14, 1.29),
            ("tagAttackSpeedVerySlow", -0.16, 1.17),
        ];
        for (tag, offset, expected) in cases {
            assert!(
                (weapon_aps(Some(tag), offset) - expected).abs() < 1e-6,
                "{tag} offset {offset}: got {}, want {}",
                weapon_aps(Some(tag), offset),
                expected
            );
        }
        // No weapon / no tag: bare 1.5 baseline.
        assert!((weapon_aps(None, 0.0) - 1.5).abs() < 1e-6);
        // A positive offset must scale the baseline too, not be added raw.
        assert!((weapon_aps(None, 0.05) - 1.5 * 1.05).abs() < 1e-6);
    }

    #[test]
    fn target_profile_from_resists_uses_zero_defense() {
        let resists = [10.0; N_TYPES];
        let t = TargetProfile::from_resists(&resists);
        assert_eq!(t.resists, resists);
        assert_eq!(t.da, 0.0);
        assert_eq!(t.armor, 0.0);
        assert_eq!(t.absorption, 0.0);
        let d = TargetProfile::default();
        assert_eq!(d, TargetProfile::from_resists(&[0.0; N_TYPES]));
    }

    #[test]
    fn named_target_presets_use_percent_absorption() {
        let expected = [
            ("boss", 70.0),
            ("high-da-boss", 70.0),
            ("high-armor-physical", 85.0),
            ("high-resist", 70.0),
            ("freeze-immune", 70.0),
            ("celestial", 100.0),
            ("trash-pack", 50.0),
            ("sr-boss-room", 70.0),
        ];
        for (name, absorption) in expected {
            assert_eq!(TargetProfile::preset(name).unwrap().absorption, absorption);
        }

        let preset = TargetProfile::preset("boss").unwrap();
        let explicit = TargetProfile {
            armor: preset.armor,
            absorption: 70.0,
            ..TargetProfile::default()
        };
        let preset_factor =
            armor_factor_post_resist(preset.armor, preset.absorption / 100.0, 1_000.0);
        let explicit_factor =
            armor_factor_post_resist(explicit.armor, explicit.absorption / 100.0, 1_000.0);
        assert!((preset_factor - 0.3).abs() < 1e-6);
        assert_eq!(preset_factor, explicit_factor);
    }

    #[test]
    fn crit_chance_uses_oa_against_target_da() {
        // OA == target DA -> 90 PTH: one critical roll-weight out of 100.
        assert!((crit_chance(1500.0, 1500.0) - 0.01).abs() < 1e-6);
        // OA above target DA -> positive crit chance.
        let c = crit_chance(1500.0, 1400.0);
        assert!(c > 0.01 && c < 1.0);
        // Large OA gaps can make crits more than 50% reliable.
        assert!(crit_chance(5000.0, 0.0) > 0.5);
        // OA far below target DA -> no crit chance.
        assert!((crit_chance(0.0, 5000.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn crit_mult_scales_with_crit_damage() {
        let base = crit_mult(1500.0, 1400.0, 0.0);
        let boosted = crit_mult(1500.0, 1400.0, 50.0);
        assert!(boosted > base);
        assert!(crit_mult(1500.0, 1500.0, 100.0) > crit_mult(1500.0, 1500.0, 0.0));
    }

    #[test]
    fn expected_hit_multiplier_follows_pth_tiers() {
        // Equal OA/DA gives exactly 90 PTH: 89 normal weights and one 1.1x
        // critical weight out of 100.
        assert!((pth(1500.0, 1500.0) - 90.0).abs() < 1e-6);
        assert!((crit_mult(1500.0, 1500.0, 0.0) - 0.901).abs() < 1e-6);
    }

    #[test]
    fn resistance_reduction_can_drive_resistance_negative() {
        // Flat "X Reduced Target's Resistance" is applied last.
        assert!((effective_resist(20.0, 0.0, 0.0, 35.0) + 0.15).abs() < 1e-6);
        assert!((effective_resist(100.0, 0.0, 0.0, 0.0) - 0.8).abs() < 1e-6);
        // Category 1 ("-X% Resistance") stacks additively.
        assert!((effective_resist(60.0, 31.0, 0.0, 0.0) - 0.29).abs() < 1e-6);
        // Category 2 ("% Reduced") is multiplicative and strongest-only.
        assert!((effective_resist(60.0, 0.0, 50.0, 0.0) - 0.30).abs() < 1e-6);
        // Order: stack, then multiplicative, then flat.
        assert!((effective_resist(60.0, 10.0, 50.0, 10.0) - 0.15).abs() < 1e-6);
        // For an already-negative resist the multiplicative reduction flips.
        assert!((effective_resist(-20.0, 0.0, 50.0, 0.0) + 0.30).abs() < 1e-6);
    }

    #[test]
    fn armor_absorption_applies_to_the_covered_part_of_the_hit() {
        assert!((armor_factor_post_resist(1_000.0, 0.7, 500.0) - 0.3).abs() < 1e-6);
        assert!((armor_factor_post_resist(1_000.0, 0.7, 1_000.0) - 0.3).abs() < 1e-6);
        assert!((armor_factor_post_resist(1_000.0, 0.7, 1_400.0) - 0.5).abs() < 1e-6);
        assert_eq!(armor_factor_post_resist(1_000.0, 0.7, 0.0), 1.0);
        assert!((armor_factor_post_resist(400.0, 1.0, 500.0) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn displayed_speed_factor_handles_unarmed_single_and_dual_ranged() {
        let gun = WeaponSpeedInput {
            ranged: true,
            base_speed_offset: -0.04,
        };
        assert_eq!(displayed_attack_speed_factor(None, None), 1.0);
        assert!((displayed_attack_speed_factor(Some(gun), None) - 0.96).abs() < 1e-6);
        assert!((displayed_attack_speed_factor(Some(gun), Some(gun)) - 0.96).abs() < 1e-6);
    }

    #[test]
    fn displayed_speed_factor_handles_dual_melee_and_offhand_only() {
        let main = WeaponSpeedInput {
            ranged: false,
            base_speed_offset: -0.10,
        };
        let off = WeaponSpeedInput {
            ranged: false,
            base_speed_offset: -0.04,
        };
        let expected = (GT_MELEE_APS * 0.90
            + GT_MELEE_APS * 0.96
            + GT_DUAL_MELEE_THIRD_APS * (1.0 + 1.76 * -0.14))
            / 3.0
            / GT_RANGED_APS;
        assert!((displayed_attack_speed_factor(Some(main), Some(off)) - expected).abs() < 1e-6);
        assert!((displayed_attack_speed_factor(None, Some(off)) - 0.96).abs() < 1e-6);
    }
}
