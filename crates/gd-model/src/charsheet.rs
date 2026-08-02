//! Character sheet: base stats, derived stats, and the damage pipeline.
//!
//! All game-rule constants are centralized here with `TODO(validate)` markers;
//! they are pinned against the in-game character sheet during validation.

use crate::damage::{self, N_TYPES};
use crate::vocab::{SparseStat, StatVocab};

/// Resist types tracked for the 80% constraint: fire/cold/lightning/poison/
/// pierce/aether/chaos/vitality/bleeding. Physical resist is reported but not
/// constrained (rare to cap).
pub const CONSTRAINT_RESISTS: [u8; 9] = [
    damage::FIRE,
    damage::COLD,
    damage::LIGHTNING,
    damage::POISON,
    damage::PIERCE,
    damage::AETHER,
    damage::CHAOS,
    damage::VITALITY,
    damage::BLEEDING,
];

#[derive(Debug, Clone)]
pub struct CharConfig {
    pub level: u32,
    pub physique: f32,
    pub cunning: f32,
    pub spirit: f32,
    /// Mastery points invested in each class.
    pub mastery: [f32; 2],
}

/// Total skill points available at a level (VALIDATED at level 100 = 247):
/// root `playerlevels.dbr` grants 3 points/level for levels 2-50 and
/// 2 points/level for levels 51-100 (the level-100 entry is not granted).
pub fn skill_points_total(level: u32) -> u32 {
    let lvl = level.clamp(1, 100);
    if lvl <= 50 {
        3 * (lvl - 1)
    } else {
        3 * 49 + 2 * (lvl - 50)
    }
}

/// Total attribute points available at a level: 33 from leveling
/// (1/level, levels 10-42) + 15 from quests.
pub fn attribute_points_total(level: u32) -> u32 {
    let lvl = level.clamp(1, 100);
    lvl.saturating_sub(9).min(33) + 15
}

impl Default for CharConfig {
    fn default() -> Self {
        Self {
            level: 100,
            physique: 0.0,
            cunning: 0.0,
            spirit: 0.0,
            mastery: [0.0; 2],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub life: f32,
    pub life_regen: f32,
    pub energy: f32,
    pub energy_regen: f32,
    pub oa: f32,
    pub da: f32,
    pub armor: f32,
    pub absorption: f32,
    pub resists: [f32; N_TYPES],
    pub max_resists: [f32; N_TYPES],
    pub attack_speed_pct: f32,
    pub cast_speed_pct: f32,
    pub crit_damage_pct: f32,
    pub pth: f32,
    pub crit_chance: f32,
    pub crit_mult: f32,
}

/// Fold a sparse vector onto the dense stat buffer.
pub fn fold(base: &mut [f32], sparse: &[SparseStat]) {
    for &(i, v) in sparse {
        base[i as usize] += v;
    }
}

/// Character base stats, attributes, and mastery contribution are folded
/// directly into the dense buffer (they are just more stat sources).
pub fn fold_character(base: &mut [f32], vocab: &StatVocab, cfg: &CharConfig) {
    let lvl = cfg.level as f32;

    // VALIDATED 2026-08 against TWO characters (level 100 Demo+Arcanist
    // max masteries + a fresh level-1 char; all exact with round-half-up):
    //   base attributes flat: phys 50, cunn 50, spir 25
    //   life   = 125 + 9.34*(level-1) + 2.5*phys   (250 / 3962)
    //   energy = 250 + 8.08*(level-1)              (250 / 2750; spirit: 0)
    //   OA     = 117.5 + 12*level + 0.5*cunning    (155 / 1505)
    //   DA     = 117.5 + 12*level + 0.5*physique   (155 / 1480)
    //   hregen = (level-1)/9                       (0 / 11)
    //   eregen = 6.5 + 4*(level-1)/99              (6.5 / 10.5)
    let base_life = 125.0 + 9.34 * (lvl - 1.0) + 2.5 * cfg.physique;
    let base_energy = 250.0 + 8.08 * (lvl - 1.0);
    let base_oa = 117.5 + 12.0 * lvl + 0.5 * cfg.cunning;
    let base_da = 117.5 + 12.0 * lvl + 0.5 * cfg.physique;

    if let Some(i) = vocab.get("characterLife") {
        base[i as usize] += base_life;
    }
    if let Some(i) = vocab.get("characterMana") {
        base[i as usize] += base_energy;
    }
    if let Some(i) = vocab.get("characterOffensiveAbility") {
        base[i as usize] += base_oa;
    }
    if let Some(i) = vocab.get("characterDefensiveAbility") {
        base[i as usize] += base_da;
    }
    if let Some(i) = vocab.get("characterStrength") {
        base[i as usize] += cfg.physique;
    }
    if let Some(i) = vocab.get("characterDexterity") {
        base[i as usize] += cfg.cunning;
    }
    if let Some(i) = vocab.get("characterIntelligence") {
        base[i as usize] += cfg.spirit;
    }
    // TODO(validate): base absorption 70%.
    if let Some(i) = vocab.get("defensiveAbsorption") {
        base[i as usize] += 70.0;
    }
    if let Some(i) = vocab.get("characterLifeRegen") {
        base[i as usize] += (lvl - 1.0) / 9.0;
    }
    if let Some(i) = vocab.get("characterManaRegen") {
        base[i as usize] += 6.5 + 4.0 * (lvl - 1.0) / 99.0;
    }
}

/// Precomputed indices for the fast sheet path.
#[derive(Default)]
pub struct SheetRefs {
    pub life: u16,
    pub life_mod: u16,
    pub life_regen: u16,
    pub life_regen_mod: u16,
    pub mana: u16,
    pub mana_mod: u16,
    pub mana_regen: u16,
    pub mana_regen_mod: u16,
    pub oa: u16,
    pub oa_mod: u16,
    pub da: u16,
    pub da_mod: u16,
    pub armor: u16,
    pub armor_mod: u16,
    pub absorption: u16,
    pub all_max: u16,
    pub resists: [u16; N_TYPES],
    pub resists_mod: [u16; N_TYPES],
    pub max_resists: [u16; N_TYPES],
    pub atk_speed: u16,
    pub atk_speed_flat: u16,
    pub total_speed: u16,
    pub cast_speed: u16,
    pub crit_dmg: u16,
    /// defensiveElementalResistance / defensiveAllResistance (player-side
    /// positive values; negative values are enemy debuffs = RR).
    pub elemental_res: u16,
    pub all_res: u16,
}

pub fn sheet_refs(vocab: &StatVocab) -> SheetRefs {
    let g = |n: &str| vocab.get(n).unwrap_or(u16::MAX);
    let mut refs = SheetRefs {
        life: g("characterLife"),
        life_mod: g("characterLifeModifier"),
        life_regen: g("characterLifeRegen"),
        life_regen_mod: g("characterLifeRegenModifier"),
        mana: g("characterMana"),
        mana_mod: g("characterManaModifier"),
        mana_regen: g("characterManaRegen"),
        mana_regen_mod: g("characterManaRegenModifier"),
        oa: g("characterOffensiveAbility"),
        oa_mod: g("characterOffensiveAbilityModifier"),
        da: g("characterDefensiveAbility"),
        da_mod: g("characterDefensiveAbilityModifier"),
        armor: g("defensiveProtection"),
        armor_mod: g("defensiveProtectionModifier"),
        absorption: g("defensiveAbsorption"),
        all_max: g("defensiveAllMaxResist"),
        resists: [0; N_TYPES],
        resists_mod: [0; N_TYPES],
        max_resists: [0; N_TYPES],
        atk_speed: g("characterAttackSpeedModifier"),
        atk_speed_flat: g("characterAttackSpeed"),
        total_speed: g("characterTotalSpeedModifier"),
        cast_speed: g("characterSpellCastSpeedModifier"),
        crit_dmg: g("offensiveCritDamageModifier"),
        elemental_res: g("defensiveElementalResistance"),
        all_res: g("defensiveAllResistance"),
    };
    for t in 0..N_TYPES {
        let tn = damage::field_name(t as u8);
        refs.resists[t] = g(&format!("defensive{tn}"));
        refs.resists_mod[t] = g(&format!("defensive{tn}Modifier"));
        refs.max_resists[t] = g(&format!("defensive{tn}MaxResist"));
    }
    refs
}

fn gv(base: &[f32], idx: u16) -> f32 {
    if idx == u16::MAX {
        0.0
    } else {
        base[idx as usize]
    }
}

/// Fast sheet computation with precomputed indices.
pub fn compute_sheet_refs(base: &[f32], r: &SheetRefs) -> Sheet {
    let life = gv(base, r.life) * (1.0 + gv(base, r.life_mod) / 100.0);
    let energy = gv(base, r.mana) * (1.0 + gv(base, r.mana_mod) / 100.0);
    let oa = gv(base, r.oa) * (1.0 + gv(base, r.oa_mod) / 100.0);
    let da = gv(base, r.da) * (1.0 + gv(base, r.da_mod) / 100.0);
    let armor = gv(base, r.armor) * (1.0 + gv(base, r.armor_mod) / 100.0);
    let absorption = gv(base, r.absorption).clamp(0.0, 100.0);
    let all_max = gv(base, r.all_max);
    let mut resists = [0.0; N_TYPES];
    let mut max_resists = [0.0; N_TYPES];
    let elemental = gv(base, r.elemental_res).max(0.0);
    let all_res = gv(base, r.all_res).max(0.0);
    for t in 0..N_TYPES {
        resists[t] = gv(base, r.resists[t]) + gv(base, r.resists_mod[t]);
        max_resists[t] = 80.0 + all_max + gv(base, r.max_resists[t]);
    }
    for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
        resists[t as usize] += elemental;
    }
    for v in resists.iter_mut() {
        *v += all_res;
    }
    let pth = damage::pth(oa, da);
    let crit_damage_pct = gv(base, r.crit_dmg);
    // Sheet-grade values report the character's own OA vs own DA. Outgoing
    // DPS replaces the target's DA with the enemy's (build::main_skill_dps).
    let crit_chance = damage::crit_chance(oa, da);
    let crit_mult = damage::crit_mult(oa, da, crit_damage_pct);
    Sheet {
        life,
        life_regen: gv(base, r.life_regen) * (1.0 + gv(base, r.life_regen_mod) / 100.0),
        energy,
        energy_regen: gv(base, r.mana_regen) * (1.0 + gv(base, r.mana_regen_mod) / 100.0),
        oa,
        da,
        armor,
        absorption,
        resists,
        max_resists,
        attack_speed_pct: gv(base, r.atk_speed)
            + gv(base, r.total_speed)
            + gv(base, r.atk_speed_flat),
        cast_speed_pct: gv(base, r.cast_speed) + gv(base, r.total_speed),
        crit_damage_pct,
        pth,
        crit_chance,
        crit_mult,
    }
}

/// Compute the derived character sheet from a dense stat buffer.
///
/// Thin convenience wrapper over [`compute_sheet_refs`] so the two code paths
/// stay consistent (same armor field, resist folding, and crit formulas).
pub fn compute_sheet(base: &[f32], vocab: &StatVocab) -> Sheet {
    compute_sheet_refs(base, &sheet_refs(vocab))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name-based convenience path must agree with the precomputed-index
    /// path, including elemental/all-resist folding and the armor field.
    #[test]
    fn compute_sheet_matches_compute_sheet_refs() {
        let mut vocab = StatVocab::new();
        for n in [
            "characterLife",
            "characterLifeModifier",
            "characterMana",
            "characterManaModifier",
            "characterOffensiveAbility",
            "characterOffensiveAbilityModifier",
            "characterDefensiveAbility",
            "characterDefensiveAbilityModifier",
            "defensiveProtection",
            "defensiveProtectionModifier",
            "defensiveAbsorption",
            "defensiveAllMaxResist",
            "offensiveCritDamageModifier",
            "characterLifeRegen",
            "characterLifeRegenModifier",
            "characterManaRegen",
            "characterManaRegenModifier",
            "characterAttackSpeedModifier",
            "characterTotalSpeedModifier",
            "characterAttackSpeed",
            "characterSpellCastSpeedModifier",
            "defensiveElementalResistance",
            "defensiveAllResistance",
        ] {
            vocab.intern(n);
        }
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            vocab.intern(&format!("defensive{tn}"));
            vocab.intern(&format!("defensive{tn}Modifier"));
            vocab.intern(&format!("defensive{tn}MaxResist"));
        }

        let mut base = vec![0.0; vocab.len()];
        let mut set = |name: &str, v: f32| {
            if let Some(i) = vocab.get(name) {
                base[i as usize] = v;
            }
        };
        set("characterLife", 1000.0);
        set("characterLifeModifier", 10.0);
        set("characterMana", 500.0);
        set("characterOffensiveAbility", 1500.0);
        set("characterOffensiveAbilityModifier", 5.0);
        set("characterDefensiveAbility", 1450.0);
        set("defensiveProtection", 200.0);
        set("defensiveProtectionModifier", 25.0);
        set("defensiveAbsorption", 70.0);
        set("defensiveAllMaxResist", 2.0);
        set("offensiveCritDamageModifier", 30.0);
        set("defensiveElementalResistance", 12.0);
        set("defensiveAllResistance", 8.0);
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            set(&format!("defensive{tn}"), 5.0);
        }

        let a = compute_sheet(&base, &vocab);
        let refs = sheet_refs(&vocab);
        let b = compute_sheet_refs(&base, &refs);
        assert_eq!(a.life, b.life);
        assert_eq!(a.energy, b.energy);
        assert_eq!(a.oa, b.oa);
        assert_eq!(a.da, b.da);
        assert_eq!(a.armor, b.armor);
        assert_eq!(a.absorption, b.absorption);
        assert_eq!(a.resists, b.resists);
        assert_eq!(a.max_resists, b.max_resists);
        assert_eq!(a.attack_speed_pct, b.attack_speed_pct);
        assert_eq!(a.cast_speed_pct, b.cast_speed_pct);
        assert_eq!(a.crit_chance, b.crit_chance);
        assert_eq!(a.crit_mult, b.crit_mult);
        assert_eq!(a.pth, b.pth);
        // Elemental (fire/cold/lightning) + all-res bonuses are folded in.
        let fire = b.resists[damage::FIRE as usize];
        assert!((fire - (5.0 + 12.0 + 8.0)).abs() < 1e-6);
    }
}
