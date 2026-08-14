//! Rolled stat values: evaluation modes over the engine-level jitter the game
//! applies to affix stats, and the per-stat roll-range model exposed by the
//! v1.3 tooltips ("12 Fire damage [8-14]").
//!
//! Affix (`LootRandomizer`) records store each stat at its nominal (record)
//! value plus a `lootRandomizerJitter` percent. The tooltip roll ranges are
//! `nominal * (1 ± jitter/100)` per stat (v1.3.0.0 changelog: "Detailed
//! tooltips now display stat roll ranges"). In the installed data only affix
//! and relic-completion records carry a nonzero jitter: base gear,
//! components, augments, and sets are fixed, and the Ascended affixes
//! (GDX3) carry jitter 0.
//!
//! The exact seed-to-value mapping is reconstructed by the M20 seed engine
//! ([`crate::rollengine`]): an imported item's `roll` seed is replayed
//! through the game's MINSTD stream over its base/prefix/suffix records in
//! the game's per-store draw order. The engine's per-item output is a
//! merged field map or an explicit [`crate::rollengine::Unmodeled`] refusal
//! — it is never a silent nominal. The `imported` slot on
//! [`RolledStat`] carries that engine value into this module; the
//! `Imported` modes below consume it. Callers that fold stats without an
//! engine context (the evaluator's jitter-range folding) pass `None` and
//! fall back to the nominal value, which is exact for fixed stats and the
//! documented engine-less approximation for rollable ones.

/// How stat values are read out of an item's roll range during evaluation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RollMode {
    /// The record value as parsed (no jitter). Search default.
    Nominal,
    /// The lowest value the item's stats can roll.
    Min,
    /// The highest value the item's stats can roll.
    Max,
    /// The `p`-th percentile of a uniform distribution over
    /// `[min, max]` (0.0 = min, 1.0 = max, 0.5 = nominal). Values below
    /// 0.5 are the conservative (pessimistic) end of the roll range.
    ConservativePercentile(f32),
    /// The exact value read off an imported build: the M20 seed engine's
    /// reconstruction from the item's roll seed (see
    /// [`crate::rollengine::roll_item`]). The engine refuses unmodeled
    /// items with an explicit error instead of a value, so a stat under
    /// this mode never silently gets a nominal substitute from a source
    /// that ran the engine.
    Imported,
}

impl RollMode {
    pub const ALL: [&'static str; 5] = [
        "nominal",
        "min",
        "max",
        "conservative-<percent>",
        "imported",
    ];

    /// Parse a CLI-visible mode name. Accepts `conservative-25`,
    /// `conservative25`, and `conservative 25` as the conservative-percentile
    /// form (percent in 0-100).
    pub fn parse(s: &str) -> Option<RollMode> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "nominal" => return Some(RollMode::Nominal),
            "min" | "minimum" => return Some(RollMode::Min),
            "max" | "maximum" => return Some(RollMode::Max),
            "imported" => return Some(RollMode::Imported),
            _ => {}
        }
        let digits: String = lower
            .trim_start_matches("conservative")
            .trim_start_matches('-')
            .trim_end_matches('%')
            .trim()
            .to_string();
        if lower.starts_with("conservative") && !digits.is_empty() {
            let pct = digits.parse::<f32>().ok()?;
            if (0.0..=100.0).contains(&pct) {
                return Some(RollMode::ConservativePercentile(pct / 100.0));
            }
        }
        None
    }

    pub fn label(&self) -> String {
        match self {
            RollMode::Nominal => "nominal".to_string(),
            RollMode::Min => "min".to_string(),
            RollMode::Max => "max".to_string(),
            RollMode::ConservativePercentile(p) => format!("conservative-{:.0}", p * 100.0),
            RollMode::Imported => "imported".to_string(),
        }
    }

    /// The lower and upper end of the roll range, given the item's jitter
    /// percent. The endpoints are sorted so `min <= nominal <= max` holds for
    /// negative stats too (a -40 reduction rolling ±25% can be -30 or -50).
    pub fn range(&self, nominal: f32, jitter_pct: f32) -> (f32, f32) {
        let j = jitter_pct.abs() / 100.0;
        let mut lo = nominal * (1.0 - j);
        let mut hi = nominal * (1.0 + j);
        if lo > hi {
            std::mem::swap(&mut lo, &mut hi);
        }
        (lo, hi)
    }

    /// The value a stat folded under this mode takes: `nominal` scaled into
    /// the jitter range when the item rolls, the engine-attached exact
    /// value when `imported` is `Some`, or the nominal value itself when
    /// no engine value is attached (fixed stats are exact; rollable stats
    /// are the documented engine-less approximation — the evaluator's
    /// jitter-range folding).
    pub fn apply(&self, nominal: f32, jitter_pct: f32, imported: Option<f32>) -> f32 {
        if let Some(exact) = imported {
            return exact;
        }
        let (lo, hi) = self.range(nominal, jitter_pct);
        match self {
            RollMode::Nominal => nominal,
            RollMode::Min => lo,
            RollMode::Max => hi,
            RollMode::ConservativePercentile(p) => lo + (hi - lo) * p.clamp(0.0, 1.0),
            RollMode::Imported => nominal,
        }
    }
}

/// One stat's roll model: the record value, the tooltip roll range it
/// displays, and the exact value from the M20 seed engine when an imported
/// item's seed was replayed over its records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RolledStat {
    pub nominal: f32,
    pub min: f32,
    pub max: f32,
    /// Exact value from an imported item (M20 seed reconstruction via
    /// [`crate::rollengine::roll_item`]); `None` until the item's records
    /// and seed are available. The engine refuses unmodeled items with an
    /// explicit error instead of a value.
    pub imported: Option<f32>,
}

impl RolledStat {
    /// A stat on an item with the given `lootRandomizerJitter` percent:
    /// `min = nominal * (1 - jitter)`, `max = nominal * (1 + jitter)`.
    pub fn from_jitter(nominal: f32, jitter_pct: f32) -> Self {
        let (min, max) = RollMode::Nominal.range(nominal, jitter_pct);
        RolledStat {
            nominal,
            min,
            max,
            imported: None,
        }
    }

    /// A stat that does not roll (affixes, addons, sets: the installed data
    /// carries jitter 0 on those records).
    pub fn fixed(nominal: f32) -> Self {
        RolledStat {
            nominal,
            min: nominal,
            max: nominal,
            imported: None,
        }
    }

    pub fn value(&self, mode: RollMode) -> f32 {
        match mode {
            RollMode::Nominal => self.nominal,
            RollMode::Min => self.min,
            RollMode::Max => self.max,
            RollMode::ConservativePercentile(p) => {
                self.min + (self.max - self.min) * p.clamp(0.0, 1.0)
            }
            // The engine-attached value; without one, the nominal fallback
            // (exact for fixed stats, the engine-less approximation for
            // rollable ones — the evaluator's jitter-range folding).
            RollMode::Imported => self.imported.unwrap_or(self.nominal),
        }
    }

    /// A stat with the engine's exact rolled value attached (M20): the
    /// value `roll_item` produced for this stat on an imported item.
    pub fn engine_rolled(nominal: f32, jitter_pct: f32, engine_value: f64) -> Self {
        let mut stat = Self::from_jitter(nominal, jitter_pct);
        stat.imported = Some(engine_value as f32);
        stat
    }

    /// The jitter percent implied by the stored range, for reporting.
    pub fn jitter_pct(&self) -> f32 {
        if self.nominal == 0.0 {
            return 0.0;
        }
        let half = (self.max - self.min) / 2.0;
        (half / self.nominal.abs()) * 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_range_is_centered_on_nominal_and_ordered() {
        for &jitter in &[0.0, 5.0, 12.0, 20.0, 33.0, 50.0] {
            let roll = RolledStat::from_jitter(100.0, jitter);
            assert!(roll.min <= roll.nominal, "{jitter}");
            assert!(roll.nominal <= roll.max, "{jitter}");
            assert!(
                (roll.min + roll.max - 2.0 * roll.nominal).abs() < 1e-4,
                "{jitter}"
            );
            assert_eq!(roll.value(RollMode::Min), roll.min);
            assert_eq!(roll.value(RollMode::Nominal), roll.nominal);
            assert_eq!(roll.value(RollMode::Max), roll.max);
        }
        let fixed = RolledStat::fixed(100.0);
        assert_eq!((fixed.min, fixed.nominal, fixed.max), (100.0, 100.0, 100.0));
    }

    #[test]
    fn negative_nominal_keeps_the_range_ordered() {
        let roll = RolledStat::from_jitter(-40.0, 25.0);
        // -40 ± 25% spans -50..-30; the endpoints are sorted so the
        // min <= nominal <= max invariant holds for negative stats too.
        assert!(roll.min <= roll.nominal && roll.nominal <= roll.max);
        assert!((roll.min + 50.0).abs() < 1e-4, "{roll:?}");
        assert!((roll.max + 30.0).abs() < 1e-4, "{roll:?}");
        assert_eq!(roll.value(RollMode::Min), -50.0);
        assert_eq!(roll.value(RollMode::Max), -30.0);
    }

    #[test]
    fn zero_nominal_has_no_range() {
        let roll = RolledStat::from_jitter(0.0, 20.0);
        assert_eq!((roll.min, roll.nominal, roll.max), (0.0, 0.0, 0.0));
    }

    #[test]
    fn conservative_percentile_is_monotone_in_the_percentile() {
        let roll = RolledStat::from_jitter(100.0, 20.0);
        let mut previous = f32::NEG_INFINITY;
        for pct in 0..=100 {
            let v = roll.value(RollMode::ConservativePercentile(pct as f32 / 100.0));
            assert!(v >= previous, "not monotone at {pct}%: {v} < {previous}");
            previous = v;
        }
        assert_eq!(roll.value(RollMode::ConservativePercentile(0.0)), roll.min);
        assert_eq!(
            roll.value(RollMode::ConservativePercentile(0.5)),
            roll.nominal
        );
        assert_eq!(roll.value(RollMode::ConservativePercentile(1.0)), roll.max);
        // A conservative (below-nominal) percentile is below the nominal.
        assert!(roll.value(RollMode::ConservativePercentile(0.25)) < roll.nominal);
        assert!(roll.value(RollMode::ConservativePercentile(0.75)) > roll.nominal);
    }

    #[test]
    fn imported_value_overrides_the_range_and_falls_back_to_nominal() {
        let mut roll = RolledStat::from_jitter(100.0, 20.0);
        assert_eq!(roll.value(RollMode::Imported), roll.nominal);
        roll.imported = Some(112.0);
        assert_eq!(roll.value(RollMode::Imported), 112.0);
        // The imported value may sit anywhere in the range.
        assert!(roll.min <= 112.0 && 112.0 <= roll.max);
        // Other modes ignore the imported value.
        assert_eq!(roll.value(RollMode::Nominal), 100.0);
    }

    #[test]
    fn mode_parse_accepts_cli_names() {
        assert_eq!(RollMode::parse("nominal"), Some(RollMode::Nominal));
        assert_eq!(RollMode::parse("min"), Some(RollMode::Min));
        assert_eq!(RollMode::parse("minimum"), Some(RollMode::Min));
        assert_eq!(RollMode::parse("max"), Some(RollMode::Max));
        assert_eq!(RollMode::parse("maximum"), Some(RollMode::Max));
        assert_eq!(RollMode::parse("imported"), Some(RollMode::Imported));
        assert_eq!(
            RollMode::parse("conservative-25"),
            Some(RollMode::ConservativePercentile(0.25))
        );
        assert_eq!(
            RollMode::parse("conservative25"),
            Some(RollMode::ConservativePercentile(0.25))
        );
        assert_eq!(
            RollMode::parse("conservative-75%"),
            Some(RollMode::ConservativePercentile(0.75))
        );
        assert_eq!(
            RollMode::parse("conservative"),
            None,
            "a percentile is required"
        );
        assert_eq!(RollMode::parse("conservative-101"), None);
        assert_eq!(RollMode::parse("bogus"), None);
        assert_eq!(RollMode::parse(""), None);
    }

    #[test]
    fn mode_labels_round_trip_through_parse() {
        for mode in [
            RollMode::Nominal,
            RollMode::Min,
            RollMode::Max,
            RollMode::ConservativePercentile(0.3),
            RollMode::Imported,
        ] {
            assert_eq!(RollMode::parse(&mode.label()), Some(mode));
        }
    }
}
