//! Build viability constraints and difficulty-adjusted defensive quality.
//!
//! Search should maximize damage only after a build satisfies this layer.
//! Keeping the constraints separate from the damage objective avoids hiding
//! an unusable build behind an arbitrary weighted DPS/defense sum.

use crate::build::BuildResult;
use crate::charsheet::{CONSTRAINT_RESISTS, Sheet};
use crate::damage::{self, N_TYPES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difficulty {
    Normal,
    Elite,
    Ultimate,
    /// Fangs of Asterkarn's Ascendant mode. For resistance feasibility it uses
    /// the same player penalties as Ultimate. Enemy scaling and Ascendant
    /// modifiers are separate from this resistance-only difficulty model.
    Ascendant,
}

impl Difficulty {
    /// Player resistance adjustments for the current game database.
    ///
    /// Source: `records/game/balancingadjustment_mp+difficulty_players01.dbr`.
    /// Its twelve values are four player-count entries per difficulty. The
    /// values within each difficulty are identical.
    pub fn resistance_adjustment(self) -> [f32; N_TYPES] {
        let mut out = [0.0; N_TYPES];
        match self {
            Self::Normal => {}
            Self::Elite => {
                for t in [
                    damage::PIERCE,
                    damage::FIRE,
                    damage::COLD,
                    damage::LIGHTNING,
                    damage::POISON,
                ] {
                    out[t as usize] = -25.0;
                }
            }
            Self::Ultimate | Self::Ascendant => {
                for t in [
                    damage::PIERCE,
                    damage::FIRE,
                    damage::COLD,
                    damage::LIGHTNING,
                    damage::POISON,
                ] {
                    out[t as usize] = -50.0;
                }
                for t in [
                    damage::AETHER,
                    damage::CHAOS,
                    damage::VITALITY,
                    damage::BLEEDING,
                ] {
                    out[t as usize] = -25.0;
                }
            }
        }
        out
    }

    /// Convert the evaluator's raw, uncapped resistance totals into the values
    /// shown on the character sheet for this difficulty.
    ///
    /// This is deliberately a view over [`Sheet`]: search and overcap
    /// constraints must continue to use the uncapped totals, since clamping
    /// them would discard resistance available to absorb enemy reduction.
    pub fn sheet_resistances(self, sheet: &Sheet) -> SheetResistances {
        let adjustment = self.resistance_adjustment();
        let effective_uncapped = std::array::from_fn(|t| sheet.resists[t] + adjustment[t]);
        let displayed = std::array::from_fn(|t| effective_uncapped[t].min(sheet.max_resists[t]));
        let primary_resists_capped = CONSTRAINT_RESISTS
            .iter()
            .all(|&t| effective_uncapped[t as usize] >= sheet.max_resists[t as usize]);

        SheetResistances {
            raw_uncapped: sheet.resists,
            effective_uncapped,
            displayed,
            caps: sheet.max_resists,
            primary_resists_capped,
        }
    }
}

/// Difficulty-aware resistance values for character-sheet reporting.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetResistances {
    /// Total before difficulty penalties and before the display cap.
    pub raw_uncapped: [f32; N_TYPES],
    /// Total after difficulty penalties, retained uncapped for overcap checks.
    pub effective_uncapped: [f32; N_TYPES],
    /// What the character sheet displays (post-penalty and capped).
    pub displayed: [f32; N_TYPES],
    pub caps: [f32; N_TYPES],
    /// Whether every primary non-physical resistance reaches its current cap.
    pub primary_resists_capped: bool,
}

#[derive(Debug, Clone)]
pub struct BuildConstraints {
    pub difficulty: Difficulty,
    /// Required effective, uncapped resistance after the difficulty penalty.
    pub min_resists: [f32; N_TYPES],
    /// Required uncapped resistance above the character's current maximum.
    /// Zero disables the overcap requirement for that damage type.
    pub min_overcap: [f32; N_TYPES],
    /// Maximum uncapped resistance above the character's current maximum.
    /// Zero disables the ceiling for that damage type. Prevents the optimizer
    /// from wasting resistance budget on gear that should carry damage,
    /// leaving components/augments to top up the required overcap.
    pub max_overcap: [f32; N_TYPES],
    /// Required number of allocated active skills (press-to-cast plus
    /// toggles), inclusive bounds. `None` disables the limiter.
    pub actives_range: Option<(u16, u16)>,
    pub min_life: f32,
    pub min_da: f32,
    pub min_armor: f32,
    pub min_absorption: f32,
    /// Maximum energy consumed per second beyond passive regeneration.
    /// `None` disables the sustain constraint.
    pub max_energy_deficit_per_second: Option<f32>,
}

impl BuildConstraints {
    pub fn ultimate() -> Self {
        let mut min_resists = [0.0; N_TYPES];
        for &t in &CONSTRAINT_RESISTS {
            min_resists[t as usize] = 80.0;
        }
        Self {
            difficulty: Difficulty::Ultimate,
            min_resists,
            min_overcap: [0.0; N_TYPES],
            // Boss-specific thresholds must be supplied by the caller. There
            // is no universally correct life/DA/armor number for every boss.
            min_life: 0.0,
            min_da: 0.0,
            min_armor: 0.0,
            min_absorption: 0.0,
            max_energy_deficit_per_second: None,
            max_overcap: [0.0; N_TYPES],
            actives_range: None,
        }
    }

    /// Current optimizer baseline: Ascendant mode's player resistance
    /// penalties, with all other survivability requirements supplied by the
    /// caller for the target encounter.
    pub fn ascendant() -> Self {
        Self {
            difficulty: Difficulty::Ascendant,
            ..Self::ultimate()
        }
    }

    pub fn effective_resists(&self, sheet: &Sheet) -> [f32; N_TYPES] {
        let adjustment = self.difficulty.resistance_adjustment();
        std::array::from_fn(|t| sheet.resists[t] + adjustment[t])
    }

    pub fn evaluate(&self, result: &BuildResult) -> ConstraintReport {
        self.evaluate_sheet(
            &result.sheet,
            result.energy_cost_per_sec,
            result.active_skills,
        )
    }

    pub fn evaluate_sheet(
        &self,
        sheet: &Sheet,
        energy_per_sec: f32,
        active_skills: u16,
    ) -> ConstraintReport {
        let effective_resists = self.effective_resists(sheet);
        let mut resistance_deficits = [0.0; N_TYPES];
        let mut total_normalized_deficit = 0.0;
        let mut overcap_waste = 0.0;
        let mut violation_count = 0u16;
        let mut minimum_margin = f32::INFINITY;

        for &t in &CONSTRAINT_RESISTS {
            let t = t as usize;
            // Ceiling: overcap above the current maximum beyond max_overcap
            // is wasted resistance budget. This is a SOFT opportunity-cost
            // penalty, never a legality violation: harmless surplus must not
            // make an otherwise excellent build infeasible (a hard ceiling
            // also creates a narrow feasible ridge that starves the gear
            // beam). The waste is normalized per type and reported separately
            // for the objective to discount.
            if self.max_overcap[t] > 0.0 {
                let ceiling = sheet.max_resists[t] + self.max_overcap[t];
                if effective_resists[t] > ceiling {
                    let excess = effective_resists[t] - ceiling;
                    overcap_waste += excess / ceiling.max(1.0);
                }
            }
            let required = if self.min_overcap[t] > 0.0 {
                self.min_resists[t].max(sheet.max_resists[t] + self.min_overcap[t])
            } else {
                self.min_resists[t]
            };
            if required <= 0.0 {
                continue;
            }
            let delta = effective_resists[t] - required;
            minimum_margin = minimum_margin.min(delta / required.max(1.0));
            if delta < 0.0 {
                resistance_deficits[t] = -delta;
                total_normalized_deficit += -delta / required.max(1.0);
                violation_count += 1;
            }
        }

        // Active-skill limiter: builds that spread points over many actives
        // are unplayable rotations; require the count to stay in range.
        if let Some((min_active, max_active)) = self.actives_range {
            if active_skills < min_active {
                total_normalized_deficit +=
                    (min_active - active_skills) as f32 / min_active.max(1) as f32;
                violation_count += 1;
            }
            if active_skills > max_active {
                total_normalized_deficit +=
                    (active_skills - max_active) as f32 / max_active.max(1) as f32;
                violation_count += 1;
            }
        }

        let mut scalar_deficit = |actual: f32, required: f32| {
            if required <= 0.0 {
                return 0.0;
            }
            let delta = actual - required;
            minimum_margin = minimum_margin.min(delta / required.max(1.0));
            if delta < 0.0 {
                total_normalized_deficit += -delta / required.max(1.0);
                violation_count += 1;
                -delta
            } else {
                0.0
            }
        };

        let life_deficit = scalar_deficit(sheet.life, self.min_life);
        let da_deficit = scalar_deficit(sheet.da, self.min_da);
        let armor_deficit = scalar_deficit(sheet.armor, self.min_armor);
        let absorption_deficit = scalar_deficit(sheet.absorption, self.min_absorption);

        let energy_deficit = self
            .max_energy_deficit_per_second
            .map(|allowed| {
                let excess = (energy_per_sec - sheet.energy_regen - allowed).max(0.0);
                let target = (energy_per_sec - allowed).max(1.0);
                let margin = sheet.energy_regen + allowed - energy_per_sec;
                minimum_margin = minimum_margin.min(margin / target);
                if excess > 0.0 {
                    total_normalized_deficit += excess / target;
                    violation_count += 1;
                }
                excess
            })
            .unwrap_or(0.0);

        ConstraintReport {
            feasible: violation_count == 0,
            violation_count,
            total_normalized_deficit,
            minimum_normalized_margin: if minimum_margin.is_finite() {
                minimum_margin
            } else {
                0.0
            },
            effective_resists,
            resistance_deficits,
            life_deficit,
            da_deficit,
            armor_deficit,
            absorption_deficit,
            energy_deficit,
            overcap_waste,
        }
    }
}

impl Default for BuildConstraints {
    fn default() -> Self {
        Self::ascendant()
    }
}

#[derive(Debug, Clone)]
pub struct ConstraintReport {
    pub feasible: bool,
    pub violation_count: u16,
    pub total_normalized_deficit: f32,
    pub minimum_normalized_margin: f32,
    pub effective_resists: [f32; N_TYPES],
    pub resistance_deficits: [f32; N_TYPES],
    pub life_deficit: f32,
    pub da_deficit: f32,
    pub armor_deficit: f32,
    pub absorption_deficit: f32,
    pub energy_deficit: f32,
    /// Normalized excess over the max-overcap ceiling (soft opportunity-cost
    /// penalty; never makes a build infeasible).
    pub overcap_waste: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::BuildResult;

    fn result_with_raw_resists(raw: [f32; N_TYPES]) -> BuildResult {
        BuildResult {
            sheet: Sheet {
                resists: raw,
                max_resists: [80.0; N_TYPES],
                ..Sheet::default()
            },
            dps: 0.0,
            rate: 0.0,
            dmg_breakdown: [0.0; N_TYPES],
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_use: 0.0,
            energy_cost_per_sec: 0.0,
            main_skill_cooldown: 0.0,
            reset_chance: 0.0,
            cast_time: 0.0,
            reset_chain_casts: 0.0,
            resists_ok: false,
            active_skills: 0,
        }
    }

    #[test]
    fn ultimate_adjustments_match_player_attribute_pack() {
        let p = Difficulty::Ultimate.resistance_adjustment();
        assert_eq!(p[damage::PHYS as usize], 0.0);
        for t in [
            damage::PIERCE,
            damage::FIRE,
            damage::COLD,
            damage::LIGHTNING,
            damage::POISON,
        ] {
            assert_eq!(p[t as usize], -50.0);
        }
        for t in [
            damage::AETHER,
            damage::CHAOS,
            damage::VITALITY,
            damage::BLEEDING,
        ] {
            assert_eq!(p[t as usize], -25.0);
        }
    }

    #[test]
    fn ascendant_retains_ultimate_player_resistance_penalties() {
        assert_eq!(
            Difficulty::Ascendant.resistance_adjustment(),
            Difficulty::Ultimate.resistance_adjustment()
        );
        assert_eq!(
            BuildConstraints::default().difficulty,
            Difficulty::Ascendant
        );
    }

    #[test]
    fn sheet_resistance_view_preserves_raw_overcap_and_caps_only_display() {
        let mut raw = [200.0; N_TYPES];
        raw[damage::FIRE as usize] = 145.0;
        raw[damage::AETHER as usize] = 104.0;
        let mut caps = [80.0; N_TYPES];
        caps[damage::VITALITY as usize] = 83.0;
        let sheet = Sheet {
            resists: raw,
            max_resists: caps,
            ..Sheet::default()
        };

        let view = Difficulty::Ascendant.sheet_resistances(&sheet);
        assert_eq!(view.raw_uncapped[damage::FIRE as usize], 145.0);
        assert_eq!(view.effective_uncapped[damage::FIRE as usize], 95.0);
        assert_eq!(view.displayed[damage::FIRE as usize], 80.0);
        assert_eq!(view.effective_uncapped[damage::AETHER as usize], 79.0);
        assert_eq!(view.displayed[damage::AETHER as usize], 79.0);
        assert!(!view.primary_resists_capped);
    }

    #[test]
    fn normal_sheet_resistance_view_has_no_penalty() {
        let sheet = Sheet {
            resists: [90.0; N_TYPES],
            max_resists: [80.0; N_TYPES],
            ..Sheet::default()
        };
        let view = Difficulty::Normal.sheet_resistances(&sheet);
        assert_eq!(view.raw_uncapped, [90.0; N_TYPES]);
        assert_eq!(view.effective_uncapped, [90.0; N_TYPES]);
        assert_eq!(view.displayed, [80.0; N_TYPES]);
        assert!(view.primary_resists_capped);
    }

    #[test]
    fn raw_eighty_is_not_capped_in_ultimate() {
        let result = result_with_raw_resists([80.0; N_TYPES]);
        let report = BuildConstraints::ultimate().evaluate(&result);
        assert!(!report.feasible);
        assert_eq!(report.violation_count, 9);
        assert_eq!(report.effective_resists[damage::FIRE as usize], 30.0);
        assert_eq!(report.effective_resists[damage::AETHER as usize], 55.0);
    }

    #[test]
    fn ultimate_raw_requirements_are_type_specific() {
        let mut raw = [0.0; N_TYPES];
        for t in [
            damage::PIERCE,
            damage::FIRE,
            damage::COLD,
            damage::LIGHTNING,
            damage::POISON,
        ] {
            raw[t as usize] = 130.0;
        }
        for t in [
            damage::AETHER,
            damage::CHAOS,
            damage::VITALITY,
            damage::BLEEDING,
        ] {
            raw[t as usize] = 105.0;
        }
        assert!(
            BuildConstraints::ultimate()
                .evaluate(&result_with_raw_resists(raw))
                .feasible
        );
    }

    #[test]
    fn life_da_absorption_and_energy_are_real_constraints() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.min_life = 12_000.0;
        constraints.min_da = 2_800.0;
        constraints.min_absorption = 90.0;
        constraints.max_energy_deficit_per_second = Some(5.0);

        let sheet = Sheet {
            life: 11_500.0,
            da: 2_700.0,
            absorption: 70.0,
            energy_regen: 20.0,
            ..Sheet::default()
        };
        let report = constraints.evaluate_sheet(&sheet, 30.0, 0);
        assert!(!report.feasible);
        assert_eq!(report.life_deficit, 500.0);
        assert_eq!(report.da_deficit, 100.0);
        assert_eq!(report.absorption_deficit, 20.0);
        assert_eq!(report.energy_deficit, 5.0);
    }

    #[test]
    fn overcap_is_measured_above_current_maximum() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.min_resists[damage::FIRE as usize] = 80.0;
        constraints.min_overcap[damage::FIRE as usize] = 20.0;
        let mut sheet = Sheet {
            max_resists: [80.0; N_TYPES],
            ..Sheet::default()
        };
        sheet.max_resists[damage::FIRE as usize] = 83.0;
        sheet.resists[damage::FIRE as usize] = 152.0; // 102 after Ultimate.
        let report = constraints.evaluate_sheet(&sheet, 0.0, 0);
        assert_eq!(report.resistance_deficits[damage::FIRE as usize], 1.0);
    }

    #[test]
    fn max_overcap_is_a_soft_waste_penalty_not_a_violation() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.max_overcap[damage::FIRE as usize] = 60.0;
        let mut sheet = Sheet {
            max_resists: [80.0; N_TYPES],
            ..Sheet::default()
        };
        sheet.resists[damage::FIRE as usize] = 80.0; // 30 after Ultimate.
        let report = constraints.evaluate_sheet(&sheet, 0.0, 0);
        assert!(report.feasible);
        assert_eq!(report.overcap_waste, 0.0);
        sheet.resists[damage::FIRE as usize] = 200.0; // 150 after Ultimate.
        let report = constraints.evaluate_sheet(&sheet, 0.0, 0);
        assert!(
            report.feasible,
            "excess overcap never makes a build infeasible"
        );
        // 10 over the 60-over-cap ceiling (ceiling 140), normalized.
        assert!((report.overcap_waste - 10.0 / 140.0).abs() < 1e-6);
    }

    #[test]
    fn actives_range_limits_allocated_active_skills() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.actives_range = Some((1, 3));
        let sheet = Sheet::default();
        assert!(constraints.evaluate_sheet(&sheet, 0.0, 2).feasible);
        let report = constraints.evaluate_sheet(&sheet, 0.0, 5);
        assert!(!report.feasible);
        assert_eq!(report.violation_count, 1);
        let report = constraints.evaluate_sheet(&sheet, 0.0, 0);
        assert!(!report.feasible, "minimum bound also enforced");
    }
}
