//! Target-specific attack-damage-converted-to-health attribution.
//!
//! The evaluator records healing from the same post-resistance,
//! post-armor, post-OA/crit direct damage that enters DPS.  Damage-over-time
//! and pet damage remain visible as explicit zero-healing exclusions.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeechDamageKind {
    Skill,
    WeaponPoolSkill,
    DevotionProc,
    DamageOverTime,
    Pet,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeechApplication {
    /// ADCTH authored on the skill (including targeted item modifiers).
    SkillLocal,
    /// Equipment, passive, and devotion ADCTH carried through a skill's
    /// weapon-damage effect, scaled by WD% and capped at 100%.
    GlobalWeaponDamage,
    /// A damage source which cannot return health under the modeled rule.
    Ineligible,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LeechTerm {
    pub damage_source: String,
    pub leech_source: String,
    pub damage_kind: LeechDamageKind,
    pub application: LeechApplication,
    /// Target-mitigated, OA/crit-weighted damage rate to which this term's
    /// ADCTH rate is applied.
    pub damage_per_second: f32,
    /// WD effect scale in 0..=1. Skill-local terms use 1; exclusions use 0.
    pub weapon_damage_scale: f32,
    /// Authored ADCTH percent before a chance gate.
    pub adcth_pct: f32,
    /// Chance that this ADCTH rate applies. Deterministic sources use 100.
    pub chance_pct: f32,
    pub health_per_second: f32,
    /// Named reason for an ineligible/unknown zero contribution.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LeechReport {
    /// Unique direct damage represented by this report. It is not the sum of
    /// term damage because several ADCTH sources can apply to the same hit.
    pub direct_damage_per_second: f32,
    pub health_per_second: f32,
    pub terms: Vec<LeechTerm>,
}

impl LeechReport {
    pub fn for_direct_source(damage_per_second: f32) -> Self {
        Self {
            direct_damage_per_second: damage_per_second.max(0.0),
            health_per_second: 0.0,
            terms: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_rate(
        &mut self,
        damage_source: impl Into<String>,
        leech_source: impl Into<String>,
        damage_kind: LeechDamageKind,
        application: LeechApplication,
        damage_per_second: f32,
        weapon_damage_scale: f32,
        adcth_pct: f32,
        chance_pct: f32,
    ) {
        let damage_per_second = damage_per_second.max(0.0);
        let weapon_damage_scale = weapon_damage_scale.clamp(0.0, 1.0);
        let adcth_pct = adcth_pct.max(0.0);
        let chance_pct = chance_pct.clamp(0.0, 100.0);
        let health_per_second =
            damage_per_second * weapon_damage_scale * adcth_pct / 100.0 * chance_pct / 100.0;
        self.health_per_second += health_per_second;
        self.terms.push(LeechTerm {
            damage_source: damage_source.into(),
            leech_source: leech_source.into(),
            damage_kind,
            application,
            damage_per_second,
            weapon_damage_scale,
            adcth_pct,
            chance_pct,
            health_per_second,
            reason: None,
        });
    }

    pub fn add_exclusion(
        &mut self,
        damage_source: impl Into<String>,
        damage_kind: LeechDamageKind,
        damage_per_second: f32,
        reason: impl Into<String>,
    ) {
        self.terms.push(LeechTerm {
            damage_source: damage_source.into(),
            leech_source: "none".to_string(),
            damage_kind,
            application: LeechApplication::Ineligible,
            damage_per_second: damage_per_second.max(0.0),
            weapon_damage_scale: 0.0,
            adcth_pct: 0.0,
            chance_pct: 0.0,
            health_per_second: 0.0,
            reason: Some(reason.into()),
        });
    }

    pub fn merge(&mut self, other: LeechReport) {
        self.direct_damage_per_second += other.direct_damage_per_second;
        self.health_per_second += other.health_per_second;
        self.terms.extend(other.terms);
    }

    /// Keep only direct terms and rescale them from an isolated skill rate to
    /// the achieved rotation application rate. DoT is re-added by the caller
    /// because same-source saturation is not linear in application rate.
    pub fn direct_scaled(&self, factor: f32) -> Self {
        let factor = factor.max(0.0);
        let mut out = Self::for_direct_source(self.direct_damage_per_second * factor);
        for term in &self.terms {
            if term.application == LeechApplication::Ineligible {
                continue;
            }
            let mut term = term.clone();
            term.damage_per_second *= factor;
            term.health_per_second *= factor;
            out.health_per_second += term.health_per_second;
            out.terms.push(term);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_applies_chance_and_weapon_scale_once() {
        let mut report = LeechReport::for_direct_source(1_000.0);
        report.add_rate(
            "skill",
            "item",
            LeechDamageKind::Skill,
            LeechApplication::GlobalWeaponDamage,
            1_000.0,
            0.5,
            20.0,
            25.0,
        );
        assert!((report.health_per_second - 25.0).abs() < 1e-6);
    }
}
