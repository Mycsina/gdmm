//! Build viability constraints and difficulty-adjusted defensive quality.
//!
//! Search should maximize damage only after a build satisfies this layer.
//! Keeping the constraints separate from the damage objective avoids hiding
//! an unusable build behind an arbitrary weighted DPS/defense sum.

use crate::build::BuildResult;
use gd_model::charsheet::{CONSTRAINT_RESISTS, Sheet};
use gd_model::damage::{self, N_TYPES};
use gd_model::skills::ButtonMetrics;

/// Soft complexity ceilings (M-A): when the corresponding hard constraint is
/// unset, complexity above these ceilings discounts the objective at 50% of
/// its normalized excess (the overcap-waste pattern) — it never makes a
/// build infeasible. Each dimension's contribution is capped at
/// `SOFT_COMPLEXITY_CAP` so the term is a gentle preference (a few percent
/// of the score for realistically heavy rotations), not a hidden hard
/// constraint.
pub const SOFT_ROTATION_BUTTONS: u16 = 4;
pub const SOFT_APM: f32 = 90.0;
pub const SOFT_GROUND_TARGETED: u16 = 1;
/// Per-dimension cap of the normalized complexity excess (matches the
/// typical per-type overcap excess magnitudes).
pub const SOFT_COMPLEXITY_CAP: f32 = 0.25;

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
    /// toggles), inclusive bounds. `None` disables the limiter. DEPRECATED
    /// (M-A): parsed for compatibility and mapped onto the legacy class
    /// count; prefer the button-class constraints below.
    pub actives_range: Option<(u16, u16)>,
    /// Maximum allocated rotation buttons (`ButtonClass::Rotation`).
    /// `None` disables the hard constraint; the soft complexity term then
    /// discounts the objective above `SOFT_ROTATION_BUTTONS`.
    pub max_rotation_buttons: Option<u16>,
    /// Maximum allocated ground-targeted buttons. `None` = soft only.
    pub max_ground_targeted: Option<u16>,
    /// Whether at least one movement-classed skill must be allocated.
    pub require_movement_skill: bool,
    /// Maximum estimated APM (button presses per minute). `None` = soft
    /// only (the objective discounts above `SOFT_APM`).
    pub max_apm: Option<f32>,
    pub min_life: f32,
    pub min_da: f32,
    pub min_armor: f32,
    pub min_absorption: f32,
    /// Maximum energy consumed per second beyond passive regeneration.
    /// `None` disables the sustained constraint. The value is an allowance
    /// added to regeneration; the sustained verdict compares the rotation's
    /// per-second cost against regen + allowance.
    pub max_energy_deficit_per_second: Option<f32>,
    /// Length of the burst window the full rotation must survive before the
    /// available pool runs dry (default 14 s). Only consulted when
    /// `max_burst_deficit_seconds` is set.
    pub burst_window_seconds: f32,
    /// Maximum shortfall of the burst verdict below the configured window, in
    /// seconds. `None` disables the burst constraint (verdict still computed).
    pub max_burst_deficit_seconds: Option<f32>,
    /// Maximum time to refill the available energy pool from dry to
    /// `recovery_floor` at regeneration. `None` disables the constraint
    /// (verdict still computed).
    pub max_recovery_seconds: Option<f32>,
    /// Fraction of the available pool the recovery verdict refills to after
    /// a burst runs it dry (default 50%).
    pub recovery_floor: f32,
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
            burst_window_seconds: 14.0,
            max_burst_deficit_seconds: None,
            max_recovery_seconds: None,
            recovery_floor: 0.5,
            max_overcap: [0.0; N_TYPES],
            actives_range: None,
            max_rotation_buttons: None,
            max_ground_targeted: None,
            require_movement_skill: false,
            max_apm: None,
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
            result.energy_reserved,
            &result.metrics,
        )
    }

    pub fn evaluate_sheet(
        &self,
        sheet: &Sheet,
        energy_per_sec: f32,
        reserved_energy: f32,
        metrics: &ButtonMetrics,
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

        // Active-skill limiter (DEPRECATED, M-A): the legacy count is the sum
        // over the classes the old classifier mapped onto. Builds that spread
        // points over many actives are unplayable rotations; require the
        // count to stay in range.
        if let Some((min_active, max_active)) = self.actives_range {
            let active_skills = metrics.legacy_active_count;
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

        // Button-burden constraints (M-A). The rotation, ground-targeted,
        // movement, and APM checks mirror the actives-range pattern: a
        // normalized deficit per violation, always below the scalar checks.
        let mut rotation_buttons_deficit = 0.0f32;
        if let Some(max) = self.max_rotation_buttons
            && metrics.rotation_buttons > max
        {
            let target = max.max(1) as f32;
            rotation_buttons_deficit = (metrics.rotation_buttons as f32 - target) / target;
            total_normalized_deficit += rotation_buttons_deficit;
            minimum_margin = minimum_margin.min(-rotation_buttons_deficit);
            violation_count += 1;
        }
        let mut ground_targeted_deficit = 0.0f32;
        if let Some(max) = self.max_ground_targeted
            && metrics.ground_targeted_count > max
        {
            let target = max.max(1) as f32;
            ground_targeted_deficit = (metrics.ground_targeted_count as f32 - target) / target;
            total_normalized_deficit += ground_targeted_deficit;
            minimum_margin = minimum_margin.min(-ground_targeted_deficit);
            violation_count += 1;
        }
        let mut movement_deficit = 0.0f32;
        if self.require_movement_skill && metrics.movement_count == 0 {
            movement_deficit = 1.0;
            total_normalized_deficit += movement_deficit;
            minimum_margin = minimum_margin.min(-1.0);
            violation_count += 1;
        }
        let mut apm_deficit = 0.0f32;
        if let Some(max) = self.max_apm {
            let target = max.max(1.0);
            if metrics.estimated_apm > target {
                apm_deficit = (metrics.estimated_apm - target) / target;
                total_normalized_deficit += apm_deficit;
                minimum_margin = minimum_margin.min(-apm_deficit);
                violation_count += 1;
            }
        }

        // Soft complexity waste (M-A, the overcap-waste pattern): for every
        // metric whose hard constraint is UNSET, complexity above the soft
        // ceiling is an opportunity-cost penalty, never a legality violation.
        // The objective discounts it at 50% of the normalized excess, with
        // each dimension capped, so unconstrained modes still prefer lighter
        // rotations without letting the term dominate the DPS objective.
        let mut complexity_waste = 0.0f32;
        if self.max_rotation_buttons.is_none() && metrics.rotation_buttons > SOFT_ROTATION_BUTTONS {
            complexity_waste += ((metrics.rotation_buttons - SOFT_ROTATION_BUTTONS) as f32
                / SOFT_ROTATION_BUTTONS as f32)
                .min(SOFT_COMPLEXITY_CAP);
        }
        if self.max_apm.is_none() && metrics.estimated_apm > SOFT_APM {
            complexity_waste +=
                ((metrics.estimated_apm - SOFT_APM) / SOFT_APM).min(SOFT_COMPLEXITY_CAP);
        }
        if self.max_ground_targeted.is_none()
            && metrics.ground_targeted_count > SOFT_GROUND_TARGETED
        {
            complexity_waste += ((metrics.ground_targeted_count - SOFT_GROUND_TARGETED) as f32
                / SOFT_GROUND_TARGETED as f32)
                .min(SOFT_COMPLEXITY_CAP);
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

        // Energy budget. Toggles (always-on buffs/auras/stances) reserve part
        // of the pool: available = max - reserved feeds the burst and
        // recovery verdicts. Three verdicts replace the single sustain check:
        // - sustained: rotation cost per second <= regen (+ configured
        //   allowance); `--max-energy-deficit` gates exactly this verdict.
        // - burst_seconds: how long the full rotation can run before the
        //   available pool runs dry at the net burn rate.
        // - recovery_seconds: time to refill the available pool from dry to
        //   the configured floor at regen rate.
        let max_energy = sheet.energy.max(0.0);
        let available_energy = (max_energy - reserved_energy).max(0.0);
        let regen = sheet.energy_regen;
        let burn_per_sec = (energy_per_sec - regen).max(0.0);
        let sustained_feasible =
            energy_per_sec <= regen + self.max_energy_deficit_per_second.unwrap_or(0.0);
        let burst_seconds = if burn_per_sec > 0.0 {
            available_energy / burn_per_sec
        } else {
            f32::INFINITY
        };
        let recovery_seconds = if regen > 0.0 {
            self.recovery_floor * available_energy / regen
        } else {
            f32::INFINITY
        };

        // A build whose toggles reserve more than the pool could never toggle
        // everything on: hard violation regardless of the configured flags.
        let mut reserved_deficit = 0.0;
        if reserved_energy > max_energy {
            reserved_deficit = reserved_energy - max_energy;
            let target = max_energy.max(1.0);
            total_normalized_deficit += reserved_deficit / target;
            violation_count += 1;
            minimum_margin = minimum_margin.min((max_energy - reserved_energy) / target);
        }

        let energy_deficit = self
            .max_energy_deficit_per_second
            .map(|allowed| {
                let excess = (energy_per_sec - regen - allowed).max(0.0);
                let target = (energy_per_sec - allowed).max(1.0);
                let margin = regen + allowed - energy_per_sec;
                minimum_margin = minimum_margin.min(margin / target);
                if excess > 0.0 {
                    total_normalized_deficit += excess / target;
                    violation_count += 1;
                }
                excess
            })
            .unwrap_or(0.0);

        let burst_deficit = if let Some(allowed) = self.max_burst_deficit_seconds {
            let target = self.burst_window_seconds.max(1.0);
            let shortfall = (self.burst_window_seconds - burst_seconds).max(0.0);
            let excess = (shortfall - allowed).max(0.0);
            minimum_margin = minimum_margin.min((burst_seconds - allowed) / target);
            if excess > 0.0 {
                total_normalized_deficit += excess / target;
                violation_count += 1;
            }
            excess
        } else {
            0.0
        };

        let recovery_deficit = if let Some(limit) = self.max_recovery_seconds {
            let target = limit.max(1.0);
            let excess = (recovery_seconds - limit).max(0.0);
            minimum_margin = minimum_margin.min((limit - recovery_seconds) / target);
            if excess > 0.0 {
                total_normalized_deficit += excess / target;
                violation_count += 1;
            }
            excess
        } else {
            0.0
        };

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
            burst_deficit,
            recovery_deficit,
            reserved_deficit,
            energy: EnergyVerdicts {
                max_energy,
                reserved_energy,
                available_energy,
                sustained_cost_per_sec: energy_per_sec,
                sustained_feasible,
                burst_seconds,
                recovery_seconds,
            },
            overcap_waste,
            complexity_waste,
            rotation_buttons_deficit,
            ground_targeted_deficit,
            movement_deficit,
            apm_deficit,
            metrics: metrics.clone(),
            ensemble_floor_deficit: 0.0,
            ensemble_min_dps_deficit: 0.0,
            clear_deficit: 0.0,
            survival_floor_deficit: 0.0,
            lock_violations: Vec::new(),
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
    /// Sustained verdict deficit: per-second cost above regen + allowance.
    pub energy_deficit: f32,
    /// Burst verdict deficit: seconds the burst window falls short of
    /// `burst_window_seconds - max_burst_deficit_seconds`.
    pub burst_deficit: f32,
    /// Recovery verdict deficit: seconds recovery exceeds the configured
    /// `max_recovery_seconds` limit.
    pub recovery_deficit: f32,
    /// Energy the allocated toggles reserve beyond the maximum pool. Only
    /// positive when the build could not toggle everything on.
    pub reserved_deficit: f32,
    /// The three energy verdicts, always computed per evaluated build.
    pub energy: EnergyVerdicts,
    /// Normalized excess over the max-overcap ceiling (soft opportunity-cost
    /// penalty; never makes a build infeasible).
    pub overcap_waste: f32,
    /// Normalized complexity excess over the soft ceilings (M-A): rotation
    /// buttons above `SOFT_ROTATION_BUTTONS`, APM above `SOFT_APM`,
    /// ground-targeted buttons above `SOFT_GROUND_TARGETED`, each only when
    /// the corresponding hard constraint is unset. Soft penalty: never makes
    /// a build infeasible.
    pub complexity_waste: f32,
    /// Rotation-button ceiling deficit (normalized; 0 when unset/satisfied).
    pub rotation_buttons_deficit: f32,
    /// Ground-targeted ceiling deficit (normalized; 0 when unset/satisfied).
    pub ground_targeted_deficit: f32,
    /// Movement-skill requirement deficit (1.0 when required but missing).
    pub movement_deficit: f32,
    /// APM ceiling deficit (normalized; 0 when unset/satisfied).
    pub apm_deficit: f32,
    /// The build's button-burden metrics (M-A), always computed.
    pub metrics: ButtonMetrics,
    /// M15 robustness-floor deficit: how far non-primary ensemble profiles
    /// fall below `floor` x the primary profile's score (normalized; 0 when
    /// no ensemble floor is configured or satisfied).
    pub ensemble_floor_deficit: f32,
    /// M15 per-profile minimum-DPS deficit (normalized; 0 when unset or
    /// satisfied).
    pub ensemble_min_dps_deficit: f32,
    /// M15 clear-floor deficit: how far the aggregated clear score falls
    /// below `--min-clear` (0 when unset or satisfied).
    pub clear_deficit: f32,
    /// M17 survival-floor deficit: the normalized sum of the per-scenario
    /// TTW-with-sustain floor deficits (0 when unset or satisfied).
    pub survival_floor_deficit: f32,
    /// M21g: the gear-lock fragments the build violates (empty when every
    /// `SearchConfig::locked_items` lock is satisfied or no locks are set).
    pub lock_violations: Vec<String>,
}

/// Energy budget verdicts for one build.
#[derive(Debug, Clone, PartialEq)]
pub struct EnergyVerdicts {
    /// Maximum energy (sheet value).
    pub max_energy: f32,
    /// Energy reserved by allocated toggles.
    pub reserved_energy: f32,
    /// max_energy - reserved_energy; the pool the rotation can actually burn.
    pub available_energy: f32,
    /// Rotation per-second energy cost (main skill + upkeep; upkeep is zero
    /// in the current data — toggles use reservation, not per-second drain).
    pub sustained_cost_per_sec: f32,
    /// Whether sustained_cost_per_sec stays within regen + allowance.
    pub sustained_feasible: bool,
    /// Seconds the full rotation can run before the available pool runs dry.
    /// Infinite when the rotation is sustainable (no net burn).
    pub burst_seconds: f32,
    /// Seconds to refill the available pool from dry to the configured floor.
    /// Infinite when regeneration is zero.
    pub recovery_seconds: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::BuildResult;

    fn result_with_raw_resists(raw: [f32; N_TYPES]) -> BuildResult {
        BuildResult {
            sheet_dps: 0.0,
            sheet: Sheet {
                resists: raw,
                max_resists: [80.0; N_TYPES],
                ..Sheet::default()
            },
            dps: 0.0,
            charges: 0.0,
            sheet_per_hit: 0.0,
            rate: 0.0,
            sheet_rate: 0.0,
            dmg_breakdown: [0.0; N_TYPES],
            dot_breakdown: [0.0; N_TYPES],
            dot_dps: 0.0,
            per_hit: [0.0; N_TYPES],
            ticks_per_sec: 0.0,
            rata_damage: 0.0,
            pets: Vec::new(),
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_use: 0.0,
            energy_cost_per_sec: 0.0,
            energy_reserved: 0.0,
            main_skill_cooldown: 0.0,
            reset_chance: 0.0,
            cast_time: 0.0,
            reset_chain_casts: 0.0,
            resists_ok: false,
            active_skills: 0,
            metrics: ButtonMetrics::default(),
            clear: Default::default(),
            grants: Vec::new(),
            proc_buffs: Vec::new(),
            timed_buffs: Vec::new(),
            rotation: None,
            leech: Default::default(),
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
        let report =
            constraints.evaluate_sheet(&sheet, 30.0, 0.0, &ButtonMetrics::from_legacy_count(0));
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
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(0));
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
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(0));
        assert!(report.feasible);
        assert_eq!(report.overcap_waste, 0.0);
        sheet.resists[damage::FIRE as usize] = 200.0; // 150 after Ultimate.
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(0));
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
        assert!(
            constraints
                .evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(2))
                .feasible
        );
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(5));
        assert!(!report.feasible);
        assert_eq!(report.violation_count, 1);
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 0.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!report.feasible, "minimum bound also enforced");
    }

    #[test]
    fn toggles_reserving_more_than_maximum_energy_are_infeasible() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        let sheet = Sheet {
            energy: 100.0,
            energy_regen: 10.0,
            ..Sheet::default()
        };
        let report =
            constraints.evaluate_sheet(&sheet, 5.0, 120.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!report.feasible);
        assert_eq!(report.reserved_deficit, 20.0);
        assert_eq!(report.energy.max_energy, 100.0);
        assert_eq!(report.energy.available_energy, 0.0);
        assert_eq!(report.violation_count, 1);
        let ok =
            constraints.evaluate_sheet(&sheet, 5.0, 60.0, &ButtonMetrics::from_legacy_count(0));
        assert!(ok.feasible, "a reserve inside the pool is legal");
        assert_eq!(ok.energy.reserved_energy, 60.0);
        assert_eq!(ok.energy.available_energy, 40.0);
        assert_eq!(ok.reserved_deficit, 0.0);
    }

    #[test]
    fn burst_verdict_uses_available_energy_and_net_burn() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.burst_window_seconds = 14.0;
        constraints.max_burst_deficit_seconds = Some(0.0);
        let sheet = Sheet {
            energy: 1000.0,
            energy_regen: 10.0,
            ..Sheet::default()
        };
        // available 800, burn 20/s -> 40 s, inside the 14 s window.
        let ok =
            constraints.evaluate_sheet(&sheet, 30.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(ok.feasible);
        assert!((ok.energy.burst_seconds - 40.0).abs() < 1e-6);
        assert_eq!(ok.burst_deficit, 0.0);
        // available 100, burn 20/s -> 5 s, 9 s short of the window.
        let short =
            constraints.evaluate_sheet(&sheet, 30.0, 900.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!short.feasible);
        assert!((short.energy.burst_seconds - 5.0).abs() < 1e-6);
        assert!((short.burst_deficit - 9.0).abs() < 1e-6);
        assert_eq!(short.violation_count, 1);
        // A sustainable rotation never runs dry: burst is infinite.
        let infinite =
            constraints.evaluate_sheet(&sheet, 5.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(infinite.feasible);
        assert!(infinite.energy.burst_seconds.is_infinite());
    }

    #[test]
    fn burst_deficit_allowance_tolerates_a_short_window() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.burst_window_seconds = 14.0;
        constraints.max_burst_deficit_seconds = Some(10.0);
        let sheet = Sheet {
            energy: 1000.0,
            energy_regen: 10.0,
            ..Sheet::default()
        };
        // burst 5 s is within 14 s - 10 s allowance.
        assert!(
            constraints
                .evaluate_sheet(&sheet, 30.0, 900.0, &ButtonMetrics::from_legacy_count(0))
                .feasible
        );
        // Without the allowance the same build violates.
        constraints.max_burst_deficit_seconds = Some(0.0);
        assert!(
            !constraints
                .evaluate_sheet(&sheet, 30.0, 900.0, &ButtonMetrics::from_legacy_count(0))
                .feasible
        );
        // Unset constraint: verdict computed, never a violation.
        constraints.max_burst_deficit_seconds = None;
        let off =
            constraints.evaluate_sheet(&sheet, 30.0, 900.0, &ButtonMetrics::from_legacy_count(0));
        assert!(off.feasible);
        assert!((off.energy.burst_seconds - 5.0).abs() < 1e-6);
        assert_eq!(off.burst_deficit, 0.0);
    }

    #[test]
    fn recovery_verdict_refills_available_pool_to_the_configured_floor() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.recovery_floor = 0.5;
        constraints.max_recovery_seconds = Some(20.0);
        let sheet = Sheet {
            energy: 1000.0,
            energy_regen: 10.0,
            ..Sheet::default()
        };
        // available 800, floor 50% -> 400 energy at 10/s -> 40 s > 20 s cap.
        let report =
            constraints.evaluate_sheet(&sheet, 0.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!report.feasible);
        assert!((report.energy.recovery_seconds - 40.0).abs() < 1e-6);
        assert!((report.recovery_deficit - 20.0).abs() < 1e-6);
        assert_eq!(report.violation_count, 1);
        // Floor 25% -> 200 energy at 10/s -> 20 s fits the cap.
        constraints.recovery_floor = 0.25;
        let ok =
            constraints.evaluate_sheet(&sheet, 0.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(ok.feasible);
        assert!((ok.energy.recovery_seconds - 20.0).abs() < 1e-6);
        // Zero regeneration can never refill: infinite recovery violates.
        let dry = Sheet {
            energy: 1000.0,
            energy_regen: 0.0,
            ..Sheet::default()
        };
        constraints.recovery_floor = 0.5;
        let no_regen =
            constraints.evaluate_sheet(&dry, 0.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!no_regen.feasible);
        assert!(no_regen.energy.recovery_seconds.is_infinite());
        // Unset constraint: verdict computed, never a violation.
        constraints.max_recovery_seconds = None;
        let off =
            constraints.evaluate_sheet(&sheet, 0.0, 200.0, &ButtonMetrics::from_legacy_count(0));
        assert!(off.feasible);
        assert_eq!(off.recovery_deficit, 0.0);
    }

    #[test]
    fn builds_without_toggles_keep_legacy_energy_semantics() {
        let mut constraints = BuildConstraints::ultimate();
        constraints.min_resists = [0.0; N_TYPES];
        constraints.max_energy_deficit_per_second = Some(5.0);
        let sheet = Sheet {
            energy: 1000.0,
            energy_regen: 20.0,
            ..Sheet::default()
        };
        let report =
            constraints.evaluate_sheet(&sheet, 30.0, 0.0, &ButtonMetrics::from_legacy_count(0));
        assert!(!report.feasible, "sustained deficit still violates");
        assert_eq!(report.energy_deficit, 5.0);
        assert_eq!(report.energy.reserved_energy, 0.0);
        assert_eq!(report.energy.available_energy, 1000.0);
        assert!((report.energy.burst_seconds - 100.0).abs() < 1e-6);
        assert!((report.energy.recovery_seconds - 25.0).abs() < 1e-6);
        assert_eq!(report.burst_deficit, 0.0);
        assert_eq!(report.recovery_deficit, 0.0);
        assert!(!report.energy.sustained_feasible);
        // A deficit inside the allowance stays feasible, as before.
        let ok =
            constraints.evaluate_sheet(&sheet, 24.0, 0.0, &ButtonMetrics::from_legacy_count(0));
        assert!(ok.feasible);
        assert!(ok.energy.sustained_feasible);
    }

    fn metrics(rotation: u16, ground: u16, movement: u16, apm: f32) -> ButtonMetrics {
        ButtonMetrics {
            rotation_buttons: rotation,
            ground_targeted_count: ground,
            movement_count: movement,
            estimated_apm: apm,
            ..ButtonMetrics::default()
        }
    }

    fn loose() -> BuildConstraints {
        let mut c = BuildConstraints::ultimate();
        c.min_resists = [0.0; N_TYPES];
        c
    }

    #[test]
    fn max_rotation_buttons_rejects_a_five_button_rotation() {
        let mut constraints = loose();
        constraints.max_rotation_buttons = Some(4);
        let sheet = Sheet::default();
        assert!(
            constraints
                .evaluate_sheet(&sheet, 0.0, 0.0, &metrics(4, 0, 0, 0.0))
                .feasible
        );
        let report = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(5, 0, 0, 0.0));
        assert!(
            !report.feasible,
            "a 5-rotation-button build violates the ceiling"
        );
        assert_eq!(report.violation_count, 1);
        assert_eq!(report.rotation_buttons_deficit, 0.25);
    }

    #[test]
    fn max_ground_targeted_and_max_apm_are_hard_constraints() {
        let mut constraints = loose();
        constraints.max_ground_targeted = Some(1);
        constraints.max_apm = Some(90.0);
        let sheet = Sheet::default();
        let ok = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(1, 1, 0, 80.0));
        assert!(ok.feasible);
        let ground = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(1, 2, 0, 80.0));
        assert!(!ground.feasible);
        assert_eq!(ground.ground_targeted_deficit, 1.0);
        let apm = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(1, 1, 0, 120.0));
        assert!(!apm.feasible);
        assert_eq!(apm.violation_count, 1);
        assert!((apm.apm_deficit - 30.0 / 90.0).abs() < 1e-6);
    }

    #[test]
    fn movement_skill_requirement_is_satisfied_only_by_a_movement_classed_skill() {
        let mut constraints = loose();
        constraints.require_movement_skill = true;
        let sheet = Sheet::default();
        let missing = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(2, 0, 0, 0.0));
        assert!(!missing.feasible);
        assert_eq!(missing.movement_deficit, 1.0);
        let with_move = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(2, 0, 1, 0.0));
        assert!(with_move.feasible);
        assert_eq!(with_move.movement_deficit, 0.0);
    }

    #[test]
    fn complexity_waste_is_a_soft_penalty_that_never_breaks_feasibility() {
        let constraints = loose();
        let sheet = Sheet::default();
        // Unset ceilings: complexity above the soft ceilings is waste, never
        // a violation, and each dimension's contribution is capped.
        let heavy = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(5, 2, 0, 150.0));
        assert!(heavy.feasible);
        assert!(heavy.complexity_waste > 0.0);
        // (5-4)/4, (150-90)/90, (2-1)/1 each capped at 0.25.
        assert!((heavy.complexity_waste - 0.75).abs() < 1e-5);
        assert_eq!(heavy.violation_count, 0);
        // At or below every soft ceiling there is no waste at all.
        let light = constraints.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(4, 1, 0, 90.0));
        assert_eq!(light.complexity_waste, 0.0);
        // A configured hard constraint suppresses the soft term for that
        // metric: 5 rotation buttons now violate, not merely waste.
        let mut hard = loose();
        hard.max_rotation_buttons = Some(4);
        let report = hard.evaluate_sheet(&sheet, 0.0, 0.0, &metrics(5, 2, 0, 150.0));
        assert!(!report.feasible);
        assert_eq!(report.rotation_buttons_deficit, 0.25);
        assert!((report.complexity_waste - 0.5).abs() < 1e-5);
    }
}
