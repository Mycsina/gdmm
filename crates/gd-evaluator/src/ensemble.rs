//! Target-ensemble objectives (M15): per-profile scores aggregated into one
//! objective plus the robustness constraints (profile floor, per-profile
//! minimum DPS, clear floor).
//!
//! The ensemble is the eight M15 target presets (`damage::TargetProfile`),
//! each evaluated independently by the same single-target evaluator. The
//! aggregation mode turns the per-profile DPS vector into one scalar:
//!
//! - `WeightedAverage`: weighted mean of the per-profile DPS.
//! - `GeometricMean`: weighted geometric mean (a profile scoring zero kills
//!   the aggregate — the natural robustness pressure).
//! - `WorstProfile`: the minimum over profiles; the lexicographic
//!   robustness mode.
//! - `Cvar20`: the mean of the worst 20% of profiles (a CVaR-like tail
//!   average over the discrete profile set).
//! - `PrimaryWithFloor`: the primary profile's DPS alone; robustness is
//!   delegated to the floor *constraint* (every other profile must score at
//!   least `floor` × the primary's score), which is the review's example:
//!   "maximize celestial DPS subject to ... no profile below Z% of baseline".
//!
//! The floor, per-profile minimums, and the clear floor are hard constraints
//! (deficits feed the lexicographic rank and the SA fitness), not ranking
//! terms on top of a free objective.

use gd_model::damage::TargetProfile;

/// How the per-profile scores are aggregated into the ensemble objective.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregation {
    WeightedAverage,
    GeometricMean,
    WorstProfile,
    Cvar20,
    PrimaryWithFloor,
}

impl Aggregation {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "weighted" | "weighted-average" => Some(Self::WeightedAverage),
            "geometric" | "geometric-mean" => Some(Self::GeometricMean),
            "worst" | "worst-profile" => Some(Self::WorstProfile),
            "cvar20" | "cvar-20" => Some(Self::Cvar20),
            "primary" | "primary-with-floor" => Some(Self::PrimaryWithFloor),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::WeightedAverage => "weighted-average",
            Self::GeometricMean => "geometric-mean",
            Self::WorstProfile => "worst-profile",
            Self::Cvar20 => "cvar20",
            Self::PrimaryWithFloor => "primary-with-floor",
        }
    }
}

/// One ensemble member: a named target preset plus its objective weight.
#[derive(Debug, Clone, Copy)]
pub struct ProfileSpec {
    pub name: &'static str,
    pub target: TargetProfile,
    pub weight: f32,
}

impl ProfileSpec {
    pub fn preset(name: &'static str) -> Option<Self> {
        TargetProfile::preset(name).map(|target| Self {
            name,
            target,
            weight: 1.0,
        })
    }
}

/// The default M15 ensemble: all eight presets with unit weights.
pub fn default_profiles() -> Vec<ProfileSpec> {
    TargetProfile::PRESETS
        .iter()
        .filter_map(|&name| ProfileSpec::preset(name))
        .collect()
}

/// Ensemble configuration: the profile list, the aggregation, and the
/// robustness constraints.
#[derive(Debug, Clone)]
pub struct EnsembleConfig {
    pub profiles: Vec<ProfileSpec>,
    pub aggregation: Aggregation,
    /// Primary profile name (one of `damage::TargetProfile::PRESETS`).
    /// `PrimaryWithFloor` and the robustness floor require it.
    pub primary: Option<String>,
    /// Robustness floor: every non-primary profile must score at least
    /// `floor` × the primary profile's score (hard constraint).
    pub floor: Option<f32>,
    /// Absolute per-profile minimum DPS, e.g. "boss DPS >= X" (hard
    /// constraint), keyed by profile name.
    pub min_profile_dps: Vec<(String, f32)>,
    /// Minimum aggregated clear score over the clear profiles (hard
    /// constraint).
    pub min_clear: Option<f32>,
}

impl Default for EnsembleConfig {
    fn default() -> Self {
        Self {
            profiles: default_profiles(),
            aggregation: Aggregation::WeightedAverage,
            primary: None,
            floor: None,
            min_profile_dps: Vec::new(),
            min_clear: None,
        }
    }
}

impl EnsembleConfig {
    pub fn primary_index(&self) -> Option<usize> {
        let p = self.primary.as_deref()?;
        self.profiles.iter().position(|s| s.name == p)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.profiles.iter().position(|s| s.name == name)
    }
}

/// Per-build ensemble evaluation: per-profile DPS and clear scores plus the
/// aggregated values and the constraint deficits.
#[derive(Debug, Clone)]
pub struct EnsembleScores {
    /// Per-profile single-target DPS, aligned with `EnsembleConfig::profiles`.
    pub profile_dps: Vec<f32>,
    /// Per-profile clear scores, aligned with the profiles (0 on the
    /// non-clear profiles).
    pub profile_clear: Vec<f32>,
    /// The aggregated DPS objective per the configured aggregation.
    pub aggregate: f32,
    /// Weighted average of the clear scores over the clear profiles
    /// (pack profiles only).
    pub clear_aggregate: f32,
    /// Primary profile DPS (0 when no primary is configured).
    pub primary_dps: f32,
    /// Normalized robustness-floor deficit (0 when satisfied or unset).
    pub floor_deficit: f32,
    /// Normalized per-profile-minimum-DPS deficit (0 when satisfied/unset).
    pub min_dps_deficit: f32,
    /// Clear-floor deficit (0 when satisfied or unset).
    pub clear_deficit: f32,
}

impl EnsembleScores {
    /// Build the aggregated scores and constraint deficits from per-profile
    /// evaluations.
    pub fn compute(cfg: &EnsembleConfig, profile_dps: &[f32], profile_clear: &[f32]) -> Self {
        let aggregate = aggregate(cfg, profile_dps);
        let clear_aggregate = aggregate_clear(cfg, profile_clear);
        let primary_dps = cfg
            .primary_index()
            .and_then(|i| profile_dps.get(i).copied())
            .unwrap_or(0.0);
        let floor_deficit = if let Some(floor) = cfg.floor {
            let Some(primary) = cfg.primary_index() else {
                return Self {
                    profile_dps: profile_dps.to_vec(),
                    profile_clear: profile_clear.to_vec(),
                    aggregate,
                    clear_aggregate,
                    primary_dps,
                    floor_deficit: 0.0,
                    min_dps_deficit: 0.0,
                    clear_deficit: 0.0,
                };
            };
            let base = primary_dps.max(1e-6);
            let mut deficit = 0.0;
            for (i, &dps) in profile_dps.iter().enumerate() {
                if i == primary || dps <= 0.0 {
                    continue;
                }
                let ratio = dps / base;
                deficit += (floor - ratio).max(0.0);
            }
            deficit
        } else {
            0.0
        };
        let min_dps_deficit = cfg
            .min_profile_dps
            .iter()
            .map(|(name, min)| {
                let actual = cfg
                    .index_of(name)
                    .and_then(|i| profile_dps.get(i).copied())
                    .unwrap_or(0.0);
                (min - actual).max(0.0) / min.max(1.0)
            })
            .sum();
        let clear_deficit = cfg
            .min_clear
            .map(|min| (min - clear_aggregate).max(0.0))
            .unwrap_or(0.0);
        Self {
            profile_dps: profile_dps.to_vec(),
            profile_clear: profile_clear.to_vec(),
            aggregate,
            clear_aggregate,
            primary_dps,
            floor_deficit,
            min_dps_deficit,
            clear_deficit,
        }
    }
}

/// Aggregate per-profile DPS scores per the configured mode. Zero-weight
/// profiles are excluded from every mode. `PrimaryWithFloor` returns the
/// primary profile's score (the floor is a constraint, not part of the
/// aggregate).
pub fn aggregate(cfg: &EnsembleConfig, scores: &[f32]) -> f32 {
    let entries: Vec<(f32, f32)> = cfg
        .profiles
        .iter()
        .zip(scores)
        .filter(|(p, _)| p.weight > 0.0)
        .map(|(p, s)| (p.weight, *s))
        .collect();
    aggregate_with(
        cfg.aggregation,
        &entries,
        cfg.primary_index().map(|i| scores[i]),
    )
}

/// The M15 aggregation modes over an arbitrary score vector: the weights are
/// aligned with the scores (already filtered for zero weights), and `primary`
/// is the primary profile's raw score when one is configured. Shared with the
/// M17 scenario survival ensemble so both reuse the identical modes.
pub fn aggregate_with(
    aggregation: Aggregation,
    weighted: &[(f32, f32)],
    primary: Option<f32>,
) -> f32 {
    if weighted.is_empty() {
        return 0.0;
    }
    match aggregation {
        Aggregation::WeightedAverage => {
            let wsum: f32 = weighted.iter().map(|(w, _)| w).sum();
            if wsum <= 0.0 {
                return 0.0;
            }
            weighted.iter().map(|(w, s)| w * s).sum::<f32>() / wsum
        }
        Aggregation::GeometricMean => {
            let wsum: f32 = weighted.iter().map(|(w, _)| w).sum();
            if wsum <= 0.0 {
                return 0.0;
            }
            let mut acc = 0.0;
            for (w, s) in weighted {
                if *s <= 0.0 {
                    return 0.0;
                }
                acc += w * s.ln();
            }
            (acc / wsum).exp()
        }
        Aggregation::WorstProfile => weighted
            .iter()
            .map(|(_, s)| *s)
            .fold(f32::INFINITY, f32::min),
        Aggregation::Cvar20 => {
            let mut vals: Vec<f32> = weighted.iter().map(|(_, s)| *s).collect();
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = vals.len();
            let k = ((n as f32 * 0.2).ceil() as usize).max(1);
            vals.iter().take(k).sum::<f32>() / k as f32
        }
        Aggregation::PrimaryWithFloor => primary.unwrap_or(0.0),
    }
}

/// Aggregate the clear scores over the clear-relevant profiles (pack
/// profiles with `pack_size > 1`), weighted by profile weight.
pub fn aggregate_clear(cfg: &EnsembleConfig, clear: &[f32]) -> f32 {
    let entries: Vec<(f32, f32)> = cfg
        .profiles
        .iter()
        .zip(clear)
        .filter(|(p, _)| p.weight > 0.0 && p.target.is_clear_profile())
        .map(|(p, s)| (p.weight, *s))
        .collect();
    let wsum: f32 = entries.iter().map(|(w, _)| w).sum();
    if wsum <= 0.0 {
        return 0.0;
    }
    entries.iter().map(|(w, s)| w * s).sum::<f32>() / wsum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(agg: Aggregation) -> EnsembleConfig {
        EnsembleConfig {
            aggregation: agg,
            ..EnsembleConfig::default()
        }
    }

    /// All eight presets, unit weights: [boss, high-da-boss,
    /// high-armor-physical, high-resist, freeze-immune, celestial,
    /// trash-pack, sr-boss-room].
    fn scores() -> Vec<f32> {
        vec![100.0, 90.0, 80.0, 70.0, 85.0, 60.0, 50.0, 40.0]
    }

    #[test]
    fn presets_have_distinct_identities_and_sane_values() {
        assert_eq!(TargetProfile::PRESETS.len(), 8);
        for name in TargetProfile::PRESETS {
            let p = TargetProfile::preset(name).unwrap_or_else(|| panic!("preset {name}"));
            assert!(p.da >= 0.0 && p.armor >= 0.0);
            assert!((0.0..=1.0).contains(&p.absorption));
        }
        // Only the pack profiles are clear-relevant.
        assert!(
            TargetProfile::preset("trash-pack")
                .unwrap()
                .is_clear_profile()
        );
        assert!(
            TargetProfile::preset("sr-boss-room")
                .unwrap()
                .is_clear_profile()
        );
        assert!(
            !TargetProfile::preset("celestial")
                .unwrap()
                .is_clear_profile()
        );
        // Trash can be frozen; bosses cannot.
        assert!(TargetProfile::preset("trash-pack").unwrap().freeze_eligible);
        assert!(!TargetProfile::preset("boss").unwrap().freeze_eligible);
        assert_eq!(TargetProfile::preset("not-a-profile"), None);
    }

    #[test]
    fn weighted_average_uses_weights_and_skips_zero_weight() {
        let mut cfg = cfg_with(Aggregation::WeightedAverage);
        cfg.profiles[0].weight = 0.0;
        let s = scores();
        let expected = (s[1] + s[2] + s[3] + s[4] + s[5] + s[6] + s[7]) / 7.0;
        let got = aggregate(&cfg, &s);
        assert!((got - expected).abs() < 1e-6);
        cfg.profiles[1].weight = 3.0;
        let expected = (3.0 * s[1] + s[2] + s[3] + s[4] + s[5] + s[6] + s[7]) / 9.0;
        let got = aggregate(&cfg, &s);
        assert!((got - expected).abs() < 1e-6);
    }

    #[test]
    fn geometric_mean_is_the_weighted_log_average() {
        let cfg = cfg_with(Aggregation::GeometricMean);
        let s = scores();
        let log_sum: f32 = s.iter().map(|x| x.ln()).sum();
        let expected = (log_sum / s.len() as f32).exp();
        let got = aggregate(&cfg, &s);
        assert!((got - expected).abs() < 1e-4);
        // A zero profile kills the geometric mean.
        let mut bad = s.clone();
        bad[2] = 0.0;
        assert_eq!(aggregate(&cfg, &bad), 0.0);
    }

    #[test]
    fn worst_profile_takes_the_minimum() {
        let cfg = cfg_with(Aggregation::WorstProfile);
        assert_eq!(aggregate(&cfg, &scores()), 40.0);
    }

    #[test]
    fn cvar20_averages_the_worst_20_percent() {
        let cfg = cfg_with(Aggregation::Cvar20);
        // 8 profiles -> worst 2 (ceil(1.6) = 2): 40 and 50.
        assert!((aggregate(&cfg, &scores()) - 45.0).abs() < 1e-6);
        // Fewer profiles still take at least the single worst.
        let s = vec![100.0, 90.0, 10.0];
        assert!((aggregate(&cfg, &s) - 10.0).abs() < 1e-6);
    }

    #[test]
    fn primary_with_floor_returns_the_primary_score() {
        let mut cfg = cfg_with(Aggregation::PrimaryWithFloor);
        cfg.primary = Some("celestial".into());
        let s = scores();
        assert_eq!(aggregate(&cfg, &s), 60.0);
        // Unknown primary: 0 (the CLI rejects it up front).
        cfg.primary = Some("nope".into());
        assert_eq!(aggregate(&cfg, &s), 0.0);
    }

    #[test]
    fn floor_deficit_is_relative_to_the_primary() {
        let mut cfg = cfg_with(Aggregation::PrimaryWithFloor);
        cfg.primary = Some("celestial".into());
        cfg.floor = Some(0.5);
        // Scores: celestial 60; sr-boss-room 40 < 30? No: 30 is the floor
        // (0.5 * 60); sr 40 >= 30. All pass -> deficit 0.
        let s = scores();
        let out = EnsembleScores::compute(&cfg, &s, &[0.0; 8]);
        assert_eq!(out.floor_deficit, 0.0);
        // Drop the worst profile below the floor: 20 < 30 -> deficit
        // (0.5 - 20/60) = 0.1667.
        let mut s2 = s.clone();
        s2[7] = 20.0;
        let out = EnsembleScores::compute(&cfg, &s2, &[0.0; 8]);
        assert!((out.floor_deficit - (0.5 - 20.0 / 60.0)).abs() < 1e-6);
        // Floor without primary: no deficit (defensive default).
        cfg.primary = None;
        let out = EnsembleScores::compute(&cfg, &s2, &[0.0; 8]);
        assert_eq!(out.floor_deficit, 0.0);
    }

    #[test]
    fn min_profile_dps_and_clear_deficits_are_normalized() {
        let mut cfg = cfg_with(Aggregation::WeightedAverage);
        cfg.min_profile_dps = vec![("boss".into(), 150.0)];
        cfg.min_clear = Some(0.5);
        let s = scores();
        let clear = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.4, 0.6];
        let out = EnsembleScores::compute(&cfg, &s, &clear);
        // boss dps 100 < 150: deficit (150-100)/150.
        assert!((out.min_dps_deficit - 50.0 / 150.0).abs() < 1e-6);
        // clear aggregate = mean(0.4, 0.6) = 0.5 -> satisfied.
        assert!((out.clear_aggregate - 0.5).abs() < 1e-6);
        assert_eq!(out.clear_deficit, 0.0);
        let out = EnsembleScores::compute(&cfg, &s, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.2, 0.2]);
        assert!((out.clear_aggregate - 0.2).abs() < 1e-6);
        assert!((out.clear_deficit - 0.3).abs() < 1e-6);
    }

    #[test]
    fn aggregation_names_round_trip() {
        for agg in [
            Aggregation::WeightedAverage,
            Aggregation::GeometricMean,
            Aggregation::WorstProfile,
            Aggregation::Cvar20,
            Aggregation::PrimaryWithFloor,
        ] {
            assert_eq!(Aggregation::parse(agg.name()), Some(agg));
        }
        assert_eq!(Aggregation::parse("bogus"), None);
    }
}
