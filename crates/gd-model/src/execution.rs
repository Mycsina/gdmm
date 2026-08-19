//! Typed execution conditions for rotation evaluation.
//!
//! The profile is a value object. It does not evaluate damage. The rotation
//! scheduler consumes it and keeps the old rotation configuration compatible.

use serde::{Deserialize, Serialize};

/// The state at the start of an evaluation window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartingState {
    /// All charges and skills are ready. Temporary pressed buffs are off.
    #[default]
    Fresh,
}

/// A typed execution condition for one DPS evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionProfile {
    /// Simulated engagement length in seconds.
    pub duration_seconds: f64,
    /// Fraction of time lost to movement pauses, in the range [0, 1).
    pub movement_loss: f32,
    /// Maximum button presses per minute. `None` means no limit.
    pub max_apm: Option<f32>,
    /// Delay before the first and every later ready opportunity.
    pub ready_delay_seconds: f32,
    /// Fraction of each skill's isolated opportunity rate that is available.
    pub cooldown_utilization: f32,
    /// Initial state policy.
    pub starting_state: StartingState,
    /// When true, schedule only the selected main skill.
    pub isolated_main_skill: bool,
}

impl Default for ExecutionProfile {
    fn default() -> Self {
        Self::preset("rotation-perfect").expect("built-in execution preset")
    }
}

impl ExecutionProfile {
    /// Built-in named execution profiles.
    pub const PRESETS: [&'static str; 8] = [
        "isolated-perfect",
        "rotation-perfect",
        "practical",
        "relaxed",
        "burst-5s",
        "burst-15s",
        "sustained-30s",
        "sustained-60s",
    ];

    /// Return a built-in profile by its stable name.
    pub fn preset(name: &str) -> Option<Self> {
        let perfect = |duration_seconds| Self {
            duration_seconds,
            movement_loss: 0.0,
            max_apm: None,
            ready_delay_seconds: 0.0,
            cooldown_utilization: 1.0,
            starting_state: StartingState::Fresh,
            isolated_main_skill: false,
        };
        Some(match name {
            "isolated-perfect" => Self {
                isolated_main_skill: true,
                ..perfect(30.0)
            },
            "rotation-perfect" => perfect(30.0),
            "practical" => Self {
                movement_loss: 0.15,
                max_apm: Some(90.0),
                ready_delay_seconds: 0.10,
                cooldown_utilization: 0.75,
                ..perfect(30.0)
            },
            "relaxed" => Self {
                movement_loss: 0.30,
                max_apm: Some(60.0),
                ready_delay_seconds: 0.25,
                cooldown_utilization: 0.50,
                ..perfect(30.0)
            },
            "burst-5s" => perfect(5.0),
            "burst-15s" => perfect(15.0),
            "sustained-30s" => perfect(30.0),
            "sustained-60s" => perfect(60.0),
            _ => return None,
        })
    }

    /// Validate the profile and return a user-facing error when invalid.
    pub fn validate(&self) -> Result<(), String> {
        if !self.duration_seconds.is_finite() || self.duration_seconds <= 0.0 {
            return Err("duration_seconds must be a positive finite number".into());
        }
        if !self.movement_loss.is_finite() || !(0.0..1.0).contains(&self.movement_loss) {
            return Err("movement_loss must be finite and in [0, 1)".into());
        }
        if !self.ready_delay_seconds.is_finite() || self.ready_delay_seconds < 0.0 {
            return Err("ready_delay_seconds must be a non-negative finite number".into());
        }
        if !self.cooldown_utilization.is_finite()
            || !(0.0..=1.0).contains(&self.cooldown_utilization)
        {
            return Err("cooldown_utilization must be finite and in [0, 1]".into());
        }
        if self
            .max_apm
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            return Err("max_apm must be a positive finite number".into());
        }
        Ok(())
    }

    /// Return the stable preset name when this value exactly matches one.
    pub fn preset_name(&self) -> Option<&'static str> {
        Self::PRESETS
            .iter()
            .copied()
            .find(|name| Self::preset(name).as_ref() == Some(self))
    }
}

#[cfg(test)]
mod tests {
    use super::{ExecutionProfile, StartingState};

    #[test]
    fn presets_match_the_owner_contract() {
        let practical = ExecutionProfile::preset("practical").unwrap();
        assert_eq!(practical.cooldown_utilization, 0.75);
        assert_eq!(practical.ready_delay_seconds, 0.10);
        assert_eq!(practical.movement_loss, 0.15);
        assert_eq!(practical.max_apm, Some(90.0));
        assert_eq!(practical.starting_state, StartingState::Fresh);

        let relaxed = ExecutionProfile::preset("relaxed").unwrap();
        assert_eq!(relaxed.cooldown_utilization, 0.50);
        assert_eq!(relaxed.ready_delay_seconds, 0.25);
        assert_eq!(relaxed.movement_loss, 0.30);
        assert_eq!(relaxed.max_apm, Some(60.0));
    }

    #[test]
    fn validation_rejects_invalid_bounds() {
        let mut profile = ExecutionProfile {
            cooldown_utilization: 1.1,
            ..ExecutionProfile::default()
        };
        assert!(profile.validate().is_err());
        profile = ExecutionProfile {
            ready_delay_seconds: -0.1,
            ..profile
        };
        assert!(profile.validate().is_err());
    }
}
