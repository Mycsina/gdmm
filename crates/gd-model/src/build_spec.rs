//! The build specification: the user's character definition (skills,
//! devotions, gear) plus the optimizer's main-skill hint. Pure data — the
//! evaluation of a `Build` lives in `crate::build`.

use std::collections::HashMap;

use crate::items::Slot;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillPoints {
    /// skill path -> hard points invested
    pub points: HashMap<String, u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GearChoice {
    /// base item path per slot
    pub items: HashMap<Slot, String>,
    /// prefix/suffix affix paths per slot
    pub prefix: HashMap<Slot, String>,
    pub suffix: HashMap<Slot, String>,
    /// GDX3 Ascended bonus record per slot. This is a separate item layer,
    /// not a prefix or suffix, and does not consume the item roll stream.
    pub ascended: HashMap<Slot, String>,
    /// augment path per slot
    pub augment: HashMap<Slot, String>,
    /// component path per slot
    pub component: HashMap<Slot, String>,
    /// Selected relic completion-bonus LootRandomizer leaf.
    pub relic_bonus: Option<String>,
}

/// Per-slot roll seeds from an imported save (`import-save` attaches them
/// under the spec's `"rolls"` object). The seed engine replays the
/// item seed over the slot's base/prefix/suffix records to reconstruct the
/// exact in-game stat values ([`imported_slot_rolls`]); a slot without
/// seeds (hand-written specs) folds at the nominal values.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SlotRollSeeds {
    pub item_seed: u32,
    pub component_seed: u32,
    pub augment_seed: u32,
    pub seed_rerolls: u32,
    pub affix_rerolls: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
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
    /// Roll seeds per slot (keyed by slot name, e.g. `"Chest"`), present on
    /// imported builds.
    pub rolls: std::collections::BTreeMap<String, SlotRollSeeds>,
}

/// Reconstruct the exact in-game stat values of every seeded slot: the
/// seed engine replays the slot's item seed over its base/prefix/suffix
/// records, returning the merged per-field values keyed by vocab index.
/// Slots whose records the engine cannot model are refused with an error
/// (never silently replaced by nominal values).
pub fn imported_slot_rolls(
    items: &crate::items::ItemDb,
    vocab: &crate::vocab::StatVocab,
    build: &Build,
) -> Result<HashMap<Slot, HashMap<u16, f32>>, Vec<(Slot, String)>> {
    let mut out = HashMap::new();
    let mut problems: Vec<(Slot, String)> = Vec::new();
    for slot in crate::items::SLOTS {
        let seeds = match build
            .rolls
            .iter()
            .find(|(name, _)| slot.name().eq_ignore_ascii_case(name))
        {
            Some((_, s)) => *s,
            None => continue,
        };
        let Some(item) = build
            .gear
            .items
            .get(slot)
            .and_then(|p| find_item(&items.items, p))
        else {
            continue;
        };
        let prefix = build
            .gear
            .prefix
            .get(slot)
            .and_then(|p| find_item(&items.prefixes, p));
        let suffix = build
            .gear
            .suffix
            .get(slot)
            .and_then(|p| find_item(&items.suffixes, p));
        let base = record_inputs(item, vocab, true);
        let prefix = prefix.map(|p| record_inputs(p, vocab, false));
        let suffix = suffix.map(|s| record_inputs(s, vocab, false));
        match crate::rollengine::roll_item(
            &base,
            seeds.item_seed,
            prefix.as_deref(),
            suffix.as_deref(),
        ) {
            Ok(values) => {
                let mut by_idx: HashMap<u16, f32> = HashMap::new();
                for (stat, value) in values {
                    if let Some(idx) = vocab.get(&stat) {
                        by_idx.insert(idx, value as f32);
                    }
                }
                out.insert(*slot, by_idx);
            }
            Err(crate::rollengine::Unmodeled(fields)) => {
                problems.push((*slot, format!("fields {} not modeled", fields.join(", "))));
            }
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// Resolve a record path in one of the item database pools (exact path or
/// path-suffix match, mirroring the CLI's path resolution).
fn find_item<'a>(db: &'a [crate::items::Item], path: &'a str) -> Option<&'a crate::items::Item> {
    db.iter().find(|i| {
        i.path == path
            || match i.path.strip_suffix(".dbr") {
                // `/{path}.dbr` suffix match without formatting a needle per
                // record: the scan runs per equipped slot on every candidate
                // evaluation.
                Some(head) => {
                    head.len() > path.len()
                        && head.ends_with(path)
                        && head.as_bytes()[head.len() - path.len() - 1] == b'/'
                }
                None => false,
            }
    })
}

/// The seed engine's input list for one item record: every numeric
/// stat plus the game's stream markers (`Class` on base records,
/// `lootRandomizerJitter` on affix records).
fn record_inputs<'a>(
    record: &'a crate::items::Item,
    vocab: &'a crate::vocab::StatVocab,
    is_base: bool,
) -> Vec<crate::rollengine::InputStat<'a>> {
    let mut stats: Vec<crate::rollengine::InputStat> = record
        .stats
        .iter()
        .map(|&(idx, v)| crate::rollengine::InputStat {
            stat: vocab.name(idx),
            text: "",
            value: f64::from(v),
        })
        .collect();
    if is_base {
        stats.push(crate::rollengine::InputStat {
            stat: "Class",
            text: record.type_name.as_str(),
            value: 0.0,
        });
    } else {
        stats.push(crate::rollengine::InputStat {
            stat: "lootRandomizerJitter",
            text: "",
            value: f64::from(record.jitter),
        });
    }
    stats
}
