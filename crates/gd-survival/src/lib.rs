//! Analytical defense metrics (Effective HP, Max Hit Taken, Recovery/s).
//!
//! Computes deterministic single-hit survivability directly from the folded
//! character sheet and difficulty resistance penalties with zero encounter
//! simulation.

use gd_evaluator::ensemble::Aggregation;
use gd_evaluator::quality::Difficulty;
use gd_model::charsheet::Sheet;
use gd_model::damage::{self, N_TYPES};

/// Damage type order of the single-hit defense thresholds.
pub const DEFENSE_DAMAGE_TYPES: [u8; N_TYPES] = [
    damage::PHYS,
    damage::PIERCE,
    damage::FIRE,
    damage::COLD,
    damage::LIGHTNING,
    damage::POISON,
    damage::VITALITY,
    damage::AETHER,
    damage::CHAOS,
    damage::BLEEDING,
];

/// Total raw size of the reference hit, split equally across the damage types.
pub const DEFENSE_REFERENCE_HIT: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefenseBreakdown {
    /// Full-life lethal threshold in `DEFENSE_DAMAGE_TYPES` order.
    pub max_hit_by_type: [f64; N_TYPES],
    /// Life divided by the fraction of the reference hit that gets through.
    pub ehp_reference: f64,
    pub life_regen_per_sec: f64,
    pub leech_per_sec: f64,
    pub total_recovery_per_sec: f64,
}

#[derive(Debug, Clone, Copy)]
struct SheetDefense {
    life: f32,
    armor: f32,
    absorption: f32,
    resists: [f32; N_TYPES],
    max_resists: [f32; N_TYPES],
    life_regen: f32,
    damage_absorbed: f32,
    damage_absorbed_pct: f32,
}

impl SheetDefense {
    fn from_sheet(sheet: &Sheet, difficulty: Difficulty) -> Self {
        // Ignore 100% temporary invulnerability buffs (e.g. Blade Barrier,
        // Mirror of Ereoctes) folded onto the static sheet so analytical EHP
        // and Max Hit Taken remain finite and meaningful.
        let damage_absorbed_pct = if sheet.damage_absorbed_pct >= 99.0 {
            0.0
        } else {
            sheet.damage_absorbed_pct
        };
        Self {
            life: sheet.life,
            armor: sheet.armor,
            absorption: sheet.absorption,
            resists: difficulty.sheet_resistances(sheet).effective_uncapped,
            max_resists: sheet.max_resists,
            life_regen: sheet.life_regen,
            damage_absorbed: sheet.damage_absorbed,
            damage_absorbed_pct,
        }
    }

    fn resist_mult(&self, t: usize) -> f32 {
        let resist = self.resists[t].min(self.max_resists[t]).max(0.0);
        (1.0 - resist / 100.0).clamp(0.0, 1.0)
    }

    fn after_resist_and_armor(&self, hit: f32, ty: usize) -> f64 {
        let post_resist = hit * self.resist_mult(ty);
        let armor_factor = if ty == damage::PHYS as usize {
            damage::armor_factor_post_resist(self.armor, self.absorption / 100.0, post_resist)
        } else {
            1.0
        };
        f64::from(post_resist) * f64::from(armor_factor)
    }

    fn damage_taken_after_percent_absorb(&self) -> f64 {
        1.0 - f64::from((self.damage_absorbed_pct / 100.0).clamp(0.0, 1.0))
    }

    fn after_absorption(&self, hit: f64) -> f64 {
        (hit * self.damage_taken_after_percent_absorb() - f64::from(self.damage_absorbed)).max(0.0)
    }
}

/// Model a landed hit on the folded sheet, with no critical hit, shield
/// block, enemy debuff or temporary reaction. Bleeding is treated as a single
/// damage lane for this reference calculation. Fully absorbed hits give
/// infinite EHP. Leech is the evaluator's healing rate for the selected target.
pub fn defense_breakdown(
    sheet: &Sheet,
    difficulty: Difficulty,
    leech_per_sec: f32,
) -> DefenseBreakdown {
    let defense = SheetDefense::from_sheet(sheet, difficulty);
    let life = f64::from(defense.life.max(0.0));
    let armor = f64::from(defense.armor.max(0.0));
    let armor_absorption = f64::from(defense.absorption / 100.0).clamp(0.0, 1.0);
    let taken = defense.damage_taken_after_percent_absorb();
    let flat_absorb = f64::from(defense.damage_absorbed);
    let max_hit_by_type = DEFENSE_DAMAGE_TYPES.map(|ty| {
        let resist_mult = f64::from(defense.resist_mult(ty as usize));
        if life == 0.0 {
            return 0.0;
        }
        if taken == 0.0 || resist_mult == 0.0 {
            return f64::INFINITY;
        }
        let after_armor = ((life + flat_absorb) / taken).max(0.0);
        let after_resist = if ty != damage::PHYS {
            after_armor
        } else if after_armor < armor * (1.0 - armor_absorption) {
            after_armor / (1.0 - armor_absorption)
        } else {
            after_armor + armor * armor_absorption
        };
        after_resist / resist_mult
    });
    let portion = (DEFENSE_REFERENCE_HIT / N_TYPES as f64) as f32;
    let reference = DEFENSE_DAMAGE_TYPES
        .into_iter()
        .map(|ty| defense.after_resist_and_armor(portion, ty as usize))
        .sum::<f64>();
    let reference_taken = defense.after_absorption(reference);
    let ehp_reference = if life == 0.0 {
        0.0
    } else {
        life / (reference_taken / DEFENSE_REFERENCE_HIT)
    };
    let life_regen_per_sec = f64::from(defense.life_regen);
    let leech_per_sec = f64::from(leech_per_sec);
    DefenseBreakdown {
        max_hit_by_type,
        ehp_reference,
        life_regen_per_sec,
        leech_per_sec,
        total_recovery_per_sec: life_regen_per_sec + leech_per_sec,
    }
}

/// Instant analytical defense scores derived directly from `defense_breakdown`.
/// `aggregate` and `primary_score` hold the character's analytical Effective
/// Hit Pool (`ehp_reference`).
pub fn analytical_scores(
    sheet: &Sheet,
    difficulty: Difficulty,
    leech_per_sec: f32,
) -> SurvivalScores {
    let breakdown = defense_breakdown(sheet, difficulty, leech_per_sec);
    let ehp = if breakdown.ehp_reference.is_finite() {
        breakdown.ehp_reference as f32
    } else {
        0.0
    };
    SurvivalScores {
        aggregate: ehp,
        primary_score: ehp,
        worst_scenario: None,
        floor_deficit: 0.0,
        floor_deficits: Vec::new(),
    }
}

/// Deterministic defenses against single-type hits, in the order Physical,
/// Pierce, Fire, Cold, Lightning, Acid/Poison, Vitality, Aether, Chaos, Bleeding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefenseSummary {
    /// Raw hit size at which the remaining damage equals full life.
    pub max_hit: [f32; 10],
    /// Full life divided by the fraction of a reference hit that gets through.
    pub ehp: [f32; 10],
    pub life_regen_per_sec: f32,
    pub leech_per_sec: f32,
    pub total_recovery_per_sec: f32,
    /// Lowest signed margin between supplied resistance and its cap.
    pub min_resist_overcap: f32,
}

/// Uses post-difficulty, uncapped resistances in percentage points. The
/// reference hit determines armor's contribution to EHP. A zero reference
/// uses the small-hit limit. A fully mitigated lane has infinite EHP.
#[allow(clippy::too_many_arguments)]
pub fn defense_summary(
    life: f32,
    armor: f32,
    absorption_pct: f32,
    damage_absorption_pct: f32,
    effective_resists: [f32; 10],
    resist_caps: [f32; 10],
    life_regen: f32,
    adcth_pct: f32,
    practical_dps: f32,
    reference_hit: f32,
) -> DefenseSummary {
    let life = life.max(0.0);
    let armor = armor.max(0.0);
    let absorption = (absorption_pct / 100.0).clamp(0.0, 1.0);
    let damage_taken = 1.0 - (damage_absorption_pct / 100.0).clamp(0.0, 1.0);
    let mut max_hit = [0.0; 10];
    let mut ehp = [0.0; 10];
    let mut min_resist_overcap = f32::INFINITY;
    for t in 0..10 {
        let resist = effective_resists[t].min(resist_caps[t]);
        min_resist_overcap = min_resist_overcap.min(effective_resists[t] - resist_caps[t]);
        let resist_factor = (1.0 - resist / 100.0).max(0.0);
        let mut reference_factor = resist_factor * damage_taken;
        if life == 0.0 {
            continue;
        }
        if reference_factor == 0.0 {
            max_hit[t] = f32::INFINITY;
            ehp[t] = f32::INFINITY;
            continue;
        }
        let mut lethal = life / damage_taken;
        if t == damage::PHYS as usize {
            lethal = if lethal <= armor * (1.0 - absorption) {
                lethal / (1.0 - absorption)
            } else {
                lethal + armor * absorption
            };
            let post_resist = reference_hit * resist_factor;
            reference_factor *= if post_resist > 0.0 {
                damage::armor_factor_post_resist(armor, absorption, post_resist)
            } else if armor > 0.0 {
                1.0 - absorption
            } else {
                1.0
            };
        }
        max_hit[t] = lethal / resist_factor;
        ehp[t] = life / reference_factor;
    }
    let leech_per_sec = practical_dps.max(0.0) * (adcth_pct.max(0.0) / 100.0);
    DefenseSummary {
        max_hit,
        ehp,
        life_regen_per_sec: life_regen,
        leech_per_sec,
        total_recovery_per_sec: life_regen + leech_per_sec,
        min_resist_overcap,
    }
}

/// Named legacy preset identifiers retained for CLI argument compatibility.
pub struct Scenario;

impl Scenario {
    pub const PRESETS: [&'static str; 6] = [
        "trash-aoe",
        "fast-melee",
        "large-burst",
        "spell-burst",
        "sustained-boss",
        "celestial",
    ];
}

/// One named preset weight (kept for config compatibility).
#[derive(Debug, Clone, Copy)]
pub struct ScenarioSpec {
    pub name: &'static str,
    pub weight: f32,
}

impl ScenarioSpec {
    pub fn preset(name: &'static str) -> Option<Self> {
        Scenario::PRESETS
            .contains(&name)
            .then_some(Self { name, weight: 1.0 })
    }
}

/// Default preset list (kept for config compatibility).
pub fn default_scenarios() -> Vec<ScenarioSpec> {
    Scenario::PRESETS
        .iter()
        .map(|&name| ScenarioSpec { name, weight: 1.0 })
        .collect()
}

/// Defense configuration (carries difficulty whose resistance penalties apply).
#[derive(Debug, Clone)]
pub struct SurvivalConfig {
    pub scenarios: Vec<ScenarioSpec>,
    pub aggregation: Aggregation,
    pub primary: Option<String>,
    pub floors: Vec<(String, f32)>,
    pub difficulty: Difficulty,
}

impl Default for SurvivalConfig {
    fn default() -> Self {
        Self {
            scenarios: default_scenarios(),
            aggregation: Aggregation::WorstProfile,
            primary: None,
            floors: Vec::new(),
            difficulty: Difficulty::Ascendant,
        }
    }
}

impl SurvivalConfig {
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.scenarios.iter().position(|s| s.name == name)
    }

    pub fn primary_index(&self) -> Option<usize> {
        let p = self.primary.as_deref()?;
        self.index_of(p)
    }
}

/// Analytical defense score summary (EHP-backed).
#[derive(Debug, Clone)]
pub struct SurvivalScores {
    /// Analytical Effective Hit Pool (`ehp_reference`).
    pub aggregate: f32,
    /// Analytical Effective Hit Pool (`ehp_reference`).
    pub primary_score: f32,
    pub worst_scenario: Option<String>,
    pub floor_deficit: f32,
    pub floor_deficits: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_sheet() -> Sheet {
        Sheet {
            life: 12_000.0,
            life_regen: 400.0,
            armor: 2_000.0,
            absorption: 100.0,
            resists: [
                30.0, 80.0, 130.0, 130.0, 130.0, 130.0, 130.0, 130.0, 130.0, 130.0,
            ],
            max_resists: [80.0; N_TYPES],
            damage_absorbed: 200.0,
            damage_absorbed_pct: 15.0,
            ..Default::default()
        }
    }

    #[test]
    fn defense_breakdown_computes_finite_ehp_and_max_hits() {
        let sheet = test_sheet();
        let b = defense_breakdown(&sheet, Difficulty::Ultimate, 600.0);
        assert!(b.ehp_reference.is_finite() && b.ehp_reference > f64::from(sheet.life));
        assert!((b.total_recovery_per_sec - 1_000.0).abs() < 1e-6);
        for hit in b.max_hit_by_type {
            assert!(hit.is_finite() && hit > f64::from(sheet.life));
        }
    }

    #[test]
    fn defense_breakdown_ignores_temporary_100pct_invuln() {
        let mut sheet = test_sheet();
        sheet.damage_absorbed_pct = 100.0;
        let b = defense_breakdown(&sheet, Difficulty::Ultimate, 0.0);
        assert!(b.ehp_reference.is_finite() && b.ehp_reference > 0.0);
    }

    #[test]
    fn analytical_scores_matches_ehp_reference() {
        let sheet = test_sheet();
        let b = defense_breakdown(&sheet, Difficulty::Ascendant, 500.0);
        let s = analytical_scores(&sheet, Difficulty::Ascendant, 500.0);
        assert!((s.aggregate - b.ehp_reference as f32).abs() < 1e-2);
        assert_eq!(s.aggregate, s.primary_score);
        assert_eq!(s.floor_deficit, 0.0);
    }

    #[test]
    fn defense_summary_tracks_min_resist_overcap_and_recovery() {
        let s = defense_summary(
            10_000.0,
            1_500.0,
            70.0,
            10.0,
            [20.0, 90.0, 95.0, 80.0, 85.0, 80.0, 80.0, 80.0, 80.0, 80.0],
            [80.0; 10],
            300.0,
            5.0,
            100_000.0,
            2_000.0,
        );
        assert!((s.min_resist_overcap - (-60.0)).abs() < 1e-4);
        assert!((s.leech_per_sec - 5_000.0).abs() < 1e-2);
        assert!((s.total_recovery_per_sec - 5_300.0).abs() < 1e-2);
        assert!(s.ehp[damage::FIRE as usize] > 50_000.0);
    }
}
