//! The build specification: the user's character definition (skills,
//! devotions, gear) plus the optimizer's main-skill hint. Pure data — the
//! evaluation of a `Build` lives in `crate::build`.

use std::collections::HashMap;

use crate::items::Slot;

#[derive(Debug, Clone, Default)]
pub struct SkillPoints {
    /// skill path -> hard points invested
    pub points: HashMap<String, u8>,
}

#[derive(Debug, Clone, Default)]
pub struct DevotionSet {
    /// Fully selected constellations, used by optimizer-generated builds.
    pub constellations: Vec<String>,
    /// Exact selected devotion star skill paths, used by imported/manual
    /// builds. This representation is mutually exclusive with
    /// `constellations`; validation rejects builds that populate both.
    pub stars: Vec<String>,
    /// Points spent (defaults to the selected star count if 0).
    pub points_spent: u32,
}

#[derive(Debug, Clone, Default)]
pub struct GearChoice {
    /// base item path per slot
    pub items: HashMap<Slot, String>,
    /// prefix/suffix affix paths per slot
    pub prefix: HashMap<Slot, String>,
    pub suffix: HashMap<Slot, String>,
    /// augment path per slot
    pub augment: HashMap<Slot, String>,
    /// component path per slot
    pub component: HashMap<Slot, String>,
    /// Selected relic completion-bonus LootRandomizer leaf.
    pub relic_bonus: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Build {
    pub level: u32,
    pub classes: [u8; 2],
    pub mastery: [u16; 2],
    pub attributes: [u16; 3], // physique, cunning, spirit
    pub skills: SkillPoints,
    pub devotions: DevotionSet,
    pub gear: GearChoice,
    /// Explicit main skill path (used by the search engine).
    pub main_skill: Option<String>,
}
