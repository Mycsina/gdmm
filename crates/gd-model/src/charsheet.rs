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

/// Base value of all three player attributes in Grim Dawn 1.3.0.0.
pub const BASE_ATTRIBUTE: f32 = 50.0;
/// Physique/cunning/spirit gained by spending one attribute point.
pub const ATTRIBUTE_PER_POINT: f32 = 8.0;
/// Maximum permanent rewards currently available from quests.
pub const QUEST_SKILL_POINTS: u32 = 13;
pub const QUEST_ATTRIBUTE_POINTS: u32 = 10;
/// Character-sheet attack and cast speed are displayed relative to a 100%
/// baseline. The underlying `*Modifier` fields contain only the bonus (or
/// penalty), so sheet values add this baseline after folding all sources.
pub const BASE_SPEED_PERCENT: f32 = 100.0;
/// Default character-sheet speed caps. Sources with the corresponding
/// `*MaxModifier` fields raise these caps without changing the raw speed.
pub const ATTACK_SPEED_CAP_PERCENT: f32 = 200.0;
pub const CAST_SPEED_CAP_PERCENT: f32 = 200.0;
pub const RUN_SPEED_CAP_PERCENT: f32 = 135.0;

/// Skill points granted by level-ups. `playerlevels.dbr` grants 3 per level
/// for levels 2-50, 2 per level for 51-90, and 1 per level for 91-100.
pub fn skill_points_from_levels(level: u32) -> u32 {
    let lvl = level.clamp(1, 100);
    if lvl <= 50 {
        3 * (lvl - 1)
    } else if lvl <= 90 {
        3 * 49 + 2 * (lvl - 50)
    } else {
        3 * 49 + 2 * 40 + (lvl - 90)
    }
}

/// Maximum skill-point budget at a level, assuming all permanent quest
/// rewards have been collected. At level 100 this is 237 + 13 = 250.
pub fn skill_points_total(level: u32) -> u32 {
    skill_points_from_levels(level) + QUEST_SKILL_POINTS
}

/// Attribute points granted by level-ups: one per level after level 1.
pub fn attribute_points_from_levels(level: u32) -> u32 {
    level.clamp(1, 100) - 1
}

/// Maximum attribute-point budget at a level, assuming all permanent quest
/// rewards have been collected. At level 100 this is 99 + 10 = 109.
pub fn attribute_points_total(level: u32) -> u32 {
    attribute_points_from_levels(level) + QUEST_ATTRIBUTE_POINTS
}

impl CharConfig {
    /// Construct character inputs from allocated point counts. Mastery
    /// attribute bonuses are intentionally not included here; they are folded
    /// from the mastery records together with item and devotion bonuses.
    pub fn from_allocations(level: u32, attributes: [u16; 3], mastery: [u16; 2]) -> Self {
        Self {
            level,
            physique: BASE_ATTRIBUTE + ATTRIBUTE_PER_POINT * attributes[0] as f32,
            cunning: BASE_ATTRIBUTE + ATTRIBUTE_PER_POINT * attributes[1] as f32,
            spirit: BASE_ATTRIBUTE + ATTRIBUTE_PER_POINT * attributes[2] as f32,
            mastery: [mastery[0] as f32, mastery[1] as f32],
        }
    }
}

impl Default for CharConfig {
    fn default() -> Self {
        Self::from_allocations(100, [0; 3], [0; 2])
    }
}

#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub physique: f32,
    pub cunning: f32,
    pub spirit: f32,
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
    /// Character attack-speed bonus before the equipped weapon animation
    /// factor is applied. Kept separately because the displayed percentage
    /// is build-dependent (single/dual wield and weapon base-speed offsets).
    pub attack_speed_bonus_pct: f32,
    pub attack_speed_cap_pct: f32,
    pub attack_speed_pct: f32,
    pub cast_speed_pct: f32,
    pub run_speed_pct: f32,
    /// Global recharge reduction applied to cooldown skills. Skill-targeted
    /// modifiers are deliberately excluded from this sheet value.
    pub cooldown_reduction_pct: f32,
    /// Global skill energy-cost reduction. Skill-targeted modifiers are
    /// applied only while evaluating their target skill.
    pub energy_cost_reduction_pct: f32,
    pub crit_damage_pct: f32,
    pub pth: f32,
    pub crit_chance: f32,
    pub crit_mult: f32,
    /// Authored global ADCTH percent shown for sheet reporting. Production
    /// data stores fixed values in `offensiveLifeLeechMin`; Max is used only
    /// when a true range is present. Target-specific healing is computed by
    /// the evaluator's source-aware leech contract, not from this scalar.
    pub life_leech_pct: f32,
    /// Flat damage absorbed per incoming hit (`damageAbsorption`).
    pub damage_absorbed: f32,
    /// Percent of each incoming hit absorbed (`damageAbsorptionPercent`).
    pub damage_absorbed_pct: f32,
    /// Percent of each incoming attack's magnitude converted into energy
    /// (`characterEnergyAbsorptionPercent`). This is energy GENERATION only
    /// (`AddManaSlow`), never mitigation — health loss is independent of it.
    /// No engine clamp exists on the accumulated value (Mirror of Ereoctes'
    /// modifier authors 200), so the fold carries sources >100 verbatim.
    pub energy_absorption_pct: f32,
    /// Chance (percent) to completely avoid an incoming attack
    /// (`characterDodgePercent`).
    pub dodge_pct: f32,
    /// Crowd-control duration reduction percent (`defensiveCrowdControl`).
    /// PARSED AND CLASSIFIED SUPPORTED but deliberately UNUSED by the
    /// survival math (crowd control is
    /// opponent-dependent and not worth modeling; the survival defense
    /// state carries no CC fields).
    pub cc_resist: f32,
    /// Per-type crowd-control duration reduction percent (`defensiveStun`,
    /// `defensiveFreeze`, `defensiveKnockdown`, `defensiveTrap`,
    /// `defensivePetrify`, `defensiveSleep`). Folded additively like the
    /// generic value. Within one type sources sum additively; the old
    /// generic-vs-per-type join question (OQ-CC-1) is not used because crowd
    /// control depends on the opponent; these fields are parsed and
    /// classified as Supported only.
    pub cc_resist_stun: f32,
    pub cc_resist_freeze: f32,
    pub cc_resist_knockdown: f32,
    pub cc_resist_trap: f32,
    pub cc_resist_petrify: f32,
    pub cc_resist_sleep: f32,
    /// Authored cap (`defensiveCrowdControlMaxResist`) of the
    /// crowd-control duration reduction percent. Parsed for the sheet;
    /// unused by the survival model.
    pub cc_resist_max: f32,
    /// Shield block amount (`defensiveBlock` on the equipped shield).
    pub block: f32,
    /// Shield block chance percent (`defensiveBlockChance`).
    pub block_chance: f32,
    /// Authored recovery time of the equipped shield, in seconds
    /// (`blockRecoveryTime`).
    pub block_recovery_seconds: f32,
    /// Total reduction to shield recovery time, in percent
    /// (`characterDefensiveBlockRecoveryReduction`). The raw additive total
    /// is retained so temporary-buff subtraction does not lose overcap.
    pub block_recovery_reduction_pct: f32,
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

    // ACCEPTANCE-CORRECTED 2026-08 against the level-100 Demo+Arcanist build:
    //   base attributes flat: phys 50, cunn 50, spir 50
    //   life   = 250 + 2.5*(phys-50)
    // 1.0*(cunn-50) + 1.5*(spir-50)
    //   energy = 250 + 2.0*(spir-50)
    //   OA     = (65 + 12*level + flat OA + 0.5*cunning) * OA% + 53
    //   DA     = (65 + 12*level + flat DA + 0.5*physique) * DA% + 53
    //   hregen = 0.04*(physique-50) + flat_regen*regen%
    //   eregen = 6.5 + 0.01*(spirit-50)
    // flat_regen*regen%*(1 + spirit/384)
    // Attribute-derived life/energy/OA/DA is applied in `compute_sheet_refs`
    // after all mastery, item, devotion, and percentage attribute bonuses are
    // known. Life and energy have a flat 250 base; level progression is
    // already represented by attributes and mastery records, not an
    // additional flat resource term.
    let base_life = 250.0;
    let base_energy = 250.0;
    let base_oa = 65.0 + 12.0 * lvl;
    let base_da = 65.0 + 12.0 * lvl;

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
}

/// Precomputed indices for the fast sheet path.
#[derive(Default)]
pub struct SheetRefs {
    pub physique: u16,
    pub physique_mod: u16,
    pub cunning: u16,
    pub cunning_mod: u16,
    pub spirit: u16,
    pub spirit_mod: u16,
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
    pub absorption_mod: u16,
    pub all_max: u16,
    pub resists: [u16; N_TYPES],
    pub resists_mod: [u16; N_TYPES],
    pub max_resists: [u16; N_TYPES],
    pub atk_speed: u16,
    pub atk_speed_flat: u16,
    pub total_speed: u16,
    pub cast_speed: u16,
    pub run_speed: u16,
    pub atk_speed_max_mod: u16,
    pub cast_speed_max_mod: u16,
    pub run_speed_max_mod: u16,
    pub cooldown_reduction: u16,
    pub energy_cost_reduction: u16,
    /// `characterManaLimitReserve`: energy reserved while a toggled buff is
    /// active. The fold includes every allocated skill's own reserve; the
    /// modifier/reduction fields are % adjustments (no data sources today).
    pub mana_limit_reserve: u16,
    pub mana_limit_reserve_modifier: u16,
    pub mana_limit_reserve_reduction: u16,
    pub mana_limit_reserve_reduction_modifier: u16,
    pub crit_dmg: u16,
    /// defensiveElementalResistance / defensiveAllResistance (player-side
    /// positive values; negative values are enemy debuffs = RR).
    pub elemental_res: u16,
    pub all_res: u16,
    /// defense stat indices (life leech, absorbed damage, dodge, CC
    /// resistance, shield block).
    pub life_leech_min: u16,
    pub life_leech_max: u16,
    pub damage_absorbed: u16,
    pub damage_absorbed_pct: u16,
    pub energy_absorption_pct: u16,
    pub dodge_pct: u16,
    pub cc_resist: u16,
    pub cc_resist_stun: u16,
    pub cc_resist_freeze: u16,
    pub cc_resist_knockdown: u16,
    pub cc_resist_trap: u16,
    pub cc_resist_petrify: u16,
    pub cc_resist_sleep: u16,
    pub cc_resist_max: u16,
    pub block: u16,
    pub block_chance: u16,
    pub block_recovery_seconds: u16,
    pub block_recovery_reduction_pct: u16,
}

pub fn sheet_refs(vocab: &StatVocab) -> SheetRefs {
    let g = |n: &str| vocab.get(n).unwrap_or(u16::MAX);
    let mut refs = SheetRefs {
        physique: g("characterStrength"),
        physique_mod: g("characterStrengthModifier"),
        cunning: g("characterDexterity"),
        cunning_mod: g("characterDexterityModifier"),
        spirit: g("characterIntelligence"),
        spirit_mod: g("characterIntelligenceModifier"),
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
        absorption_mod: g("defensiveAbsorptionModifier"),
        all_max: g("defensiveAllMaxResist"),
        resists: [0; N_TYPES],
        resists_mod: [0; N_TYPES],
        max_resists: [0; N_TYPES],
        atk_speed: g("characterAttackSpeedModifier"),
        atk_speed_flat: g("characterAttackSpeed"),
        total_speed: g("characterTotalSpeedModifier"),
        cast_speed: g("characterSpellCastSpeedModifier"),
        run_speed: g("characterRunSpeedModifier"),
        atk_speed_max_mod: g("characterAttackSpeedMaxModifier"),
        cast_speed_max_mod: g("characterSpellCastSpeedMaxModifier"),
        run_speed_max_mod: g("characterRunSpeedMaxModifier"),
        cooldown_reduction: g("skillCooldownReduction"),
        energy_cost_reduction: g("skillManaCostReduction"),
        mana_limit_reserve: g("characterManaLimitReserve"),
        mana_limit_reserve_modifier: g("characterManaLimitReserveModifier"),
        mana_limit_reserve_reduction: g("characterManaLimitReserveReduction"),
        mana_limit_reserve_reduction_modifier: g("characterManaLimitReserveReductionModifier"),
        crit_dmg: g("offensiveCritDamageModifier"),
        elemental_res: g("defensiveElementalResistance"),
        all_res: g("defensiveAllResistance"),
        life_leech_min: g("offensiveLifeLeechMin"),
        life_leech_max: g("offensiveLifeLeechMax"),
        damage_absorbed: g("damageAbsorption"),
        damage_absorbed_pct: g("damageAbsorptionPercent"),
        energy_absorption_pct: g("characterEnergyAbsorptionPercent"),
        dodge_pct: g("characterDodgePercent"),
        cc_resist: g("defensiveCrowdControl"),
        cc_resist_stun: g("defensiveStun"),
        cc_resist_freeze: g("defensiveFreeze"),
        cc_resist_knockdown: g("defensiveKnockdown"),
        cc_resist_trap: g("defensiveTrap"),
        cc_resist_petrify: g("defensivePetrify"),
        cc_resist_sleep: g("defensiveSleep"),
        cc_resist_max: g("defensiveCrowdControlMaxResist"),
        block: g("defensiveBlock"),
        block_chance: g("defensiveBlockChance"),
        block_recovery_seconds: g("blockRecoveryTime"),
        block_recovery_reduction_pct: g("characterDefensiveBlockRecoveryReduction"),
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

fn gv_or(base: &[f32], idx: u16, default: f32) -> f32 {
    if idx == u16::MAX {
        default
    } else {
        base[idx as usize]
    }
}

/// Fast sheet computation with precomputed indices.
pub fn compute_sheet_refs(base: &[f32], r: &SheetRefs) -> Sheet {
    let physique =
        gv_or(base, r.physique, BASE_ATTRIBUTE) * (1.0 + gv(base, r.physique_mod) / 100.0);
    let cunning = gv_or(base, r.cunning, BASE_ATTRIBUTE) * (1.0 + gv(base, r.cunning_mod) / 100.0);
    let spirit = gv_or(base, r.spirit, BASE_ATTRIBUTE) * (1.0 + gv(base, r.spirit_mod) / 100.0);
    let life_from_attributes = 2.5 * (physique - BASE_ATTRIBUTE)
        + (cunning - BASE_ATTRIBUTE)
        + 1.5 * (spirit - BASE_ATTRIBUTE);
    let energy_from_spirit = 2.0 * (spirit - BASE_ATTRIBUTE);
    let life = (gv(base, r.life) + life_from_attributes) * (1.0 + gv(base, r.life_mod) / 100.0);
    let energy = (gv(base, r.mana) + energy_from_spirit) * (1.0 + gv(base, r.mana_mod) / 100.0);
    let oa = (gv(base, r.oa) + 0.5 * cunning) * (1.0 + gv(base, r.oa_mod) / 100.0) + 53.0;
    let da = (gv(base, r.da) + 0.5 * physique) * (1.0 + gv(base, r.da_mod) / 100.0) + 53.0;
    let armor = gv(base, r.armor) * (1.0 + gv(base, r.armor_mod) / 100.0);
    let absorption =
        (gv(base, r.absorption) * (1.0 + gv(base, r.absorption_mod) / 100.0)).clamp(0.0, 100.0);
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
    if std::env::var("GDMM_DEBUG").is_ok() {
        println!(
            "DEBUG sheet phys {} life_regen_flat {} life_regen_mod {} as_flat {} cast_flat {} ts_flat {} oa {} da {} life {} mana {}",
            physique,
            gv(base, r.life_regen),
            gv(base, r.life_regen_mod),
            gv(base, r.atk_speed),
            gv(base, r.cast_speed),
            gv(base, r.total_speed),
            oa,
            da,
            life,
            energy
        );
    }
    let attack_speed_bonus_pct = gv(base, r.atk_speed) + gv(base, r.total_speed);
    Sheet {
        physique,
        cunning,
        spirit,
        life,
        life_regen: 0.04 * (physique - BASE_ATTRIBUTE)
            + gv(base, r.life_regen) * (1.0 + gv(base, r.life_regen_mod) / 100.0),
        energy,
        energy_regen: 6.5
            + 0.01 * (spirit - BASE_ATTRIBUTE)
            + gv(base, r.mana_regen)
                * (1.0 + gv(base, r.mana_regen_mod) / 100.0)
                * (1.0 + spirit / 384.0),
        oa,
        da,
        armor,
        absorption,
        resists,
        max_resists,
        attack_speed_bonus_pct,
        attack_speed_cap_pct: ATTACK_SPEED_CAP_PERCENT + gv(base, r.atk_speed_max_mod),
        // This is the unarmed value. The evaluator applies the equipped
        // weapon factor after the otherwise context-free sheet calculation.
        // `characterAttackSpeed` is an engine base-rate field, not a percent
        // bonus (Grim Tools likewise uses only the Modifier fields here).
        attack_speed_pct: (BASE_SPEED_PERCENT + attack_speed_bonus_pct)
            .min(ATTACK_SPEED_CAP_PERCENT + gv(base, r.atk_speed_max_mod)),
        cast_speed_pct: (BASE_SPEED_PERCENT + gv(base, r.cast_speed) + gv(base, r.total_speed))
            .min(CAST_SPEED_CAP_PERCENT + gv(base, r.cast_speed_max_mod)),
        run_speed_pct: (BASE_SPEED_PERCENT + gv(base, r.run_speed) + gv(base, r.total_speed))
            .min(RUN_SPEED_CAP_PERCENT + gv(base, r.run_speed_max_mod)),
        cooldown_reduction_pct: gv(base, r.cooldown_reduction),
        energy_cost_reduction_pct: gv(base, r.energy_cost_reduction),
        crit_damage_pct,
        pth,
        crit_chance,
        crit_mult,
        life_leech_pct: {
            let min = gv(base, r.life_leech_min);
            let max = gv(base, r.life_leech_max);
            if min != 0.0 && max != 0.0 {
                0.5 * (min + max)
            } else {
                min + max
            }
        },
        damage_absorbed: gv(base, r.damage_absorbed),
        damage_absorbed_pct: gv(base, r.damage_absorbed_pct),
        energy_absorption_pct: gv(base, r.energy_absorption_pct),
        dodge_pct: gv(base, r.dodge_pct),
        cc_resist: gv(base, r.cc_resist),
        cc_resist_stun: gv(base, r.cc_resist_stun),
        cc_resist_freeze: gv(base, r.cc_resist_freeze),
        cc_resist_knockdown: gv(base, r.cc_resist_knockdown),
        cc_resist_trap: gv(base, r.cc_resist_trap),
        cc_resist_petrify: gv(base, r.cc_resist_petrify),
        cc_resist_sleep: gv(base, r.cc_resist_sleep),
        cc_resist_max: gv(base, r.cc_resist_max),
        block: gv(base, r.block),
        block_chance: gv(base, r.block_chance),
        block_recovery_seconds: gv(base, r.block_recovery_seconds).max(0.0),
        block_recovery_reduction_pct: gv(base, r.block_recovery_reduction_pct),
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

    #[test]
    fn level_100_progression_matches_live_game_data() {
        assert_eq!(skill_points_from_levels(100), 237);
        assert_eq!(skill_points_total(100), 250);
        assert_eq!(attribute_points_from_levels(100), 99);
        assert_eq!(attribute_points_total(100), 109);
    }

    #[test]
    fn grim_tools_attribute_allocations_use_eight_stats_per_point() {
        // User acceptance character: 50 physique, 15 cunning, 44 spirit
        // points. Grim Tools reports 450 / 170 / 402 with no unspent points.
        let cfg = CharConfig::from_allocations(100, [50, 15, 44], [50, 50]);
        assert_eq!(cfg.physique, 450.0);
        assert_eq!(cfg.cunning, 170.0);
        assert_eq!(cfg.spirit, 402.0);
        assert_eq!(50 + 15 + 44, attribute_points_total(100));
    }

    #[test]
    fn character_resources_do_not_receive_bogus_level_flat_values() {
        let mut vocab = StatVocab::new();
        for name in [
            "characterLife",
            "characterMana",
            "characterLifeRegen",
            "characterManaRegen",
        ] {
            vocab.intern(name);
        }
        let mut base = vec![0.0; vocab.len()];
        fold_character(&mut base, &vocab, &CharConfig::default());

        assert_eq!(base[vocab.get("characterLife").unwrap() as usize], 250.0);
        assert_eq!(base[vocab.get("characterMana").unwrap() as usize], 250.0);
        assert_eq!(base[vocab.get("characterLifeRegen").unwrap() as usize], 0.0);
        assert_eq!(base[vocab.get("characterManaRegen").unwrap() as usize], 0.0);
    }

    #[test]
    fn life_regen_modifier_amplifies_flat_regen_at_base_physique() {
        let mut vocab = StatVocab::new();
        for name in [
            "characterStrength",
            "characterLifeRegen",
            "characterLifeRegenModifier",
        ] {
            vocab.intern(name);
        }
        let mut base = vec![0.0; vocab.len()];
        base[vocab.get("characterStrength").unwrap() as usize] = BASE_ATTRIBUTE;
        base[vocab.get("characterLifeRegen").unwrap() as usize] = 100.0;
        base[vocab.get("characterLifeRegenModifier").unwrap() as usize] = 50.0;

        let sheet = compute_sheet(&base, &vocab);

        assert_eq!(sheet.physique, BASE_ATTRIBUTE);
        assert_eq!(sheet.life_regen, 150.0);
    }

    #[test]
    fn per_type_crowd_control_fields_fold_into_the_sheet() {
        // The six per-type CC-resist fields
        // fold additively like `defensiveCrowdControl` and stay zero when
        // absent from the buffer.
        let mut vocab = StatVocab::new();
        for name in [
            "defensiveCrowdControl",
            "defensiveCrowdControlMaxResist",
            "defensiveStun",
            "defensiveFreeze",
            "defensiveKnockdown",
            "defensiveTrap",
            "defensivePetrify",
            "defensiveSleep",
        ] {
            vocab.intern(name);
        }
        let mut base = vec![0.0; vocab.len()];
        let mut set = |name: &str, value: f32| base[vocab.get(name).unwrap() as usize] = value;
        set("defensiveCrowdControl", 18.0);
        set("defensiveCrowdControlMaxResist", 80.0);
        set("defensiveStun", 32.0);
        set("defensivePetrify", 25.0);

        let sheet = compute_sheet(&base, &vocab);
        assert_eq!(sheet.cc_resist, 18.0);
        assert_eq!(sheet.cc_resist_max, 80.0);
        assert_eq!(sheet.cc_resist_stun, 32.0);
        assert_eq!(sheet.cc_resist_freeze, 0.0);
        assert_eq!(sheet.cc_resist_knockdown, 0.0);
        assert_eq!(sheet.cc_resist_trap, 0.0);
        assert_eq!(sheet.cc_resist_petrify, 25.0);
        assert_eq!(sheet.cc_resist_sleep, 0.0);
    }

    #[test]
    fn energy_absorption_folds_into_the_sheet() {
        // `characterEnergyAbsorptionPercent`
        // mirrors damageAbsorptionPercent's sheet fold.
        let mut vocab = StatVocab::new();
        vocab.intern("characterEnergyAbsorptionPercent");
        let base = {
            let mut b = vec![0.0; vocab.len()];
            b[vocab.get("characterEnergyAbsorptionPercent").unwrap() as usize] = 25.0;
            b
        };
        let sheet = compute_sheet(&base, &vocab);
        assert_eq!(sheet.energy_absorption_pct, 25.0);
    }

    #[test]
    fn final_attributes_drive_life_energy_oa_and_da() {
        let mut vocab = StatVocab::new();
        for name in [
            "characterLife",
            "characterMana",
            "characterOffensiveAbility",
            "characterDefensiveAbility",
            "characterStrength",
            "characterDexterity",
            "characterIntelligence",
        ] {
            vocab.intern(name);
        }
        let mut base = vec![0.0; vocab.len()];
        let mut set = |name: &str, value: f32| base[vocab.get(name).unwrap() as usize] = value;
        set("characterLife", 1000.0);
        set("characterMana", 500.0);
        set("characterOffensiveAbility", 1500.0);
        set("characterDefensiveAbility", 1400.0);
        set("characterStrength", 58.0);
        set("characterDexterity", 66.0);
        set("characterIntelligence", 74.0);

        let sheet = compute_sheet(&base, &vocab);
        assert_eq!(sheet.physique, 58.0);
        assert_eq!(sheet.cunning, 66.0);
        assert_eq!(sheet.spirit, 74.0);
        assert_eq!(sheet.life, 1072.0); // 8*2.5 + 16*1 + 24*1.5
        assert_eq!(sheet.energy, 548.0); // 24*2
        assert_eq!(sheet.oa, 1586.0); // 1500 + 66*0.5 + 53
        assert_eq!(sheet.da, 1482.0); // 1400 + 58*0.5 + 53
        assert!((sheet.life_regen - 0.32).abs() < 1e-6);
        assert!((sheet.energy_regen - 6.74).abs() < 1e-6);
    }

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
            "characterStrength",
            "characterStrengthModifier",
            "characterDexterity",
            "characterDexterityModifier",
            "characterIntelligence",
            "characterIntelligenceModifier",
            "characterOffensiveAbility",
            "characterOffensiveAbilityModifier",
            "characterDefensiveAbility",
            "characterDefensiveAbilityModifier",
            "defensiveProtection",
            "defensiveProtectionModifier",
            "defensiveAbsorption",
            "defensiveAbsorptionModifier",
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
            "characterRunSpeedModifier",
            "characterAttackSpeedMaxModifier",
            "characterSpellCastSpeedMaxModifier",
            "characterRunSpeedMaxModifier",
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
        set("characterStrength", 50.0);
        set("characterDexterity", 50.0);
        set("characterIntelligence", 50.0);
        set("characterOffensiveAbility", 1500.0);
        set("characterOffensiveAbilityModifier", 5.0);
        set("characterDefensiveAbility", 1450.0);
        set("defensiveProtection", 200.0);
        set("defensiveProtectionModifier", 25.0);
        set("defensiveAbsorption", 70.0);
        set("defensiveAbsorptionModifier", 12.0);
        set("defensiveAllMaxResist", 2.0);
        set("offensiveCritDamageModifier", 30.0);
        set("defensiveElementalResistance", 12.0);
        set("defensiveAllResistance", 8.0);
        set("characterAttackSpeedModifier", 35.0);
        set("characterTotalSpeedModifier", 5.0);
        set("characterAttackSpeed", 2.0);
        set("characterSpellCastSpeedModifier", 23.0);
        set("characterRunSpeedModifier", 40.0);
        set("characterRunSpeedMaxModifier", 10.0);
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            set(&format!("defensive{tn}"), 5.0);
        }

        let a = compute_sheet(&base, &vocab);
        let refs = sheet_refs(&vocab);
        let b = compute_sheet_refs(&base, &refs);
        assert_eq!(a.physique, b.physique);
        assert_eq!(a.cunning, b.cunning);
        assert_eq!(a.spirit, b.spirit);
        assert_eq!(a.life, b.life);
        assert_eq!(a.energy, b.energy);
        assert_eq!(a.oa, b.oa);
        assert_eq!(a.da, b.da);
        assert_eq!(a.armor, b.armor);
        assert_eq!(a.absorption, b.absorption);
        assert!((b.absorption - 78.4).abs() < 1e-5);
        assert_eq!(a.resists, b.resists);
        assert_eq!(a.max_resists, b.max_resists);
        assert_eq!(a.attack_speed_pct, b.attack_speed_pct);
        assert_eq!(a.cast_speed_pct, b.cast_speed_pct);
        assert_eq!(a.run_speed_pct, b.run_speed_pct);
        // `characterAttackSpeed` is an engine base-rate field, not a percent
        // bonus (matching Grim Tools, which sums only the Modifier fields).
        assert_eq!(b.attack_speed_pct, 140.0);
        assert_eq!(b.cast_speed_pct, 128.0);
        assert_eq!(b.run_speed_pct, 145.0);
        assert_eq!(a.crit_chance, b.crit_chance);
        assert_eq!(a.crit_mult, b.crit_mult);
        assert_eq!(a.pth, b.pth);
        // Elemental (fire/cold/lightning) + all-res bonuses are folded in.
        let fire = b.resists[damage::FIRE as usize];
        assert!((fire - (5.0 + 12.0 + 8.0)).abs() < 1e-6);
    }

    #[test]
    fn block_recovery_sheet_keeps_raw_reduction_overcap_but_floors_base_time() {
        let mut vocab = StatVocab::new();
        let recovery = vocab.intern("blockRecoveryTime");
        let reduction = vocab.intern("characterDefensiveBlockRecoveryReduction");
        let mut base = vec![0.0; vocab.len()];

        base[recovery as usize] = -0.5;
        base[reduction as usize] = -25.0;
        let floored = compute_sheet(&base, &vocab);
        assert_eq!(floored.block_recovery_seconds, 0.0);
        assert_eq!(floored.block_recovery_reduction_pct, -25.0);

        base[recovery as usize] = 0.8;
        base[reduction as usize] = 135.0;
        let capped = compute_sheet(&base, &vocab);
        assert_eq!(capped.block_recovery_seconds, 0.8);
        assert_eq!(capped.block_recovery_reduction_pct, 135.0);
    }

    #[test]
    fn displayed_speeds_obey_base_caps_and_cap_modifiers() {
        let mut vocab = StatVocab::new();
        for name in [
            "characterAttackSpeedModifier",
            "characterSpellCastSpeedModifier",
            "characterRunSpeedModifier",
            "characterAttackSpeedMaxModifier",
            "characterSpellCastSpeedMaxModifier",
            "characterRunSpeedMaxModifier",
        ] {
            vocab.intern(name);
        }
        let mut base = vec![0.0; vocab.len()];
        base[vocab.get("characterAttackSpeedModifier").unwrap() as usize] = 150.0;
        base[vocab.get("characterSpellCastSpeedModifier").unwrap() as usize] = 150.0;
        base[vocab.get("characterRunSpeedModifier").unwrap() as usize] = 50.0;

        let capped = compute_sheet(&base, &vocab);
        assert_eq!(capped.attack_speed_pct, 200.0);
        assert_eq!(capped.cast_speed_pct, 200.0);
        assert_eq!(capped.run_speed_pct, 135.0);

        base[vocab.get("characterAttackSpeedMaxModifier").unwrap() as usize] = 10.0;
        base[vocab.get("characterSpellCastSpeedMaxModifier").unwrap() as usize] = 20.0;
        base[vocab.get("characterRunSpeedMaxModifier").unwrap() as usize] = 10.0;
        let raised = compute_sheet(&base, &vocab);
        assert_eq!(raised.attack_speed_pct, 210.0);
        assert_eq!(raised.cast_speed_pct, 220.0);
        assert_eq!(raised.run_speed_pct, 145.0);
    }
}
