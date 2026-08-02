use crate::store::Store;
use crate::vocab::{SparseBuilder, SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Equipment slots (mirrors the game's gear UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Head,
    Shoulders,
    Chest,
    Hands,
    Legs,
    Waist,
    Feet,
    Amulet,
    Medal,
    Ring1,
    Ring2,
    MainHand,
    OffHand,
    Relic,
}

pub const SLOTS: &[Slot] = &[
    Slot::Head,
    Slot::Shoulders,
    Slot::Chest,
    Slot::Hands,
    Slot::Legs,
    Slot::Waist,
    Slot::Feet,
    Slot::Amulet,
    Slot::Medal,
    Slot::Ring1,
    Slot::Ring2,
    Slot::MainHand,
    Slot::OffHand,
    Slot::Relic,
];

impl Slot {
    pub fn name(&self) -> &'static str {
        match self {
            Slot::Head => "Head",
            Slot::Shoulders => "Shoulders",
            Slot::Chest => "Chest",
            Slot::Hands => "Hands",
            Slot::Legs => "Legs",
            Slot::Waist => "Waist",
            Slot::Feet => "Feet",
            Slot::Amulet => "Amulet",
            Slot::Medal => "Medal",
            Slot::Ring1 => "Ring 1",
            Slot::Ring2 => "Ring 2",
            Slot::MainHand => "Main Hand",
            Slot::OffHand => "Off Hand",
            Slot::Relic => "Relic",
        }
    }
}

fn slot_for_type(t: &str) -> Option<Slot> {
    Some(match t {
        "ArmorProtective_Head" => Slot::Head,
        "ArmorProtective_Shoulders" => Slot::Shoulders,
        "ArmorProtective_Chest" => Slot::Chest,
        "ArmorProtective_Hands" => Slot::Hands,
        "ArmorProtective_Legs" => Slot::Legs,
        "ArmorProtective_Waist" => Slot::Waist,
        "ArmorProtective_Feet" => Slot::Feet,
        "ArmorJewelry_Amulet" => Slot::Amulet,
        "ArmorJewelry_Medal" => Slot::Medal,
        "ArmorJewelry_Ring" => Slot::Ring1,
        "ItemRelic" => Slot::Relic,
        "ItemArtifact" => Slot::Relic,
        "WeaponArmor_Offhand" | "WeaponArmor_Shield" => Slot::OffHand,
        _ if t.starts_with("Weapon") => Slot::MainHand,
        _ => return None,
    })
}

pub fn is_gear_type(t: &str) -> bool {
    slot_for_type(t).is_some()
}

/// The equipment slots a base item fills when equipped. Rings can go into
/// either ring slot, so a ring item populates both Ring1 and Ring2 pools.
pub fn fill_slots(slot: Slot) -> &'static [Slot] {
    match slot {
        Slot::Ring1 => &[Slot::Ring1, Slot::Ring2],
        Slot::Ring2 => &[Slot::Ring2],
        Slot::Head => &[Slot::Head],
        Slot::Shoulders => &[Slot::Shoulders],
        Slot::Chest => &[Slot::Chest],
        Slot::Hands => &[Slot::Hands],
        Slot::Legs => &[Slot::Legs],
        Slot::Waist => &[Slot::Waist],
        Slot::Feet => &[Slot::Feet],
        Slot::Amulet => &[Slot::Amulet],
        Slot::Medal => &[Slot::Medal],
        Slot::MainHand => &[Slot::MainHand],
        Slot::OffHand => &[Slot::OffHand],
        Slot::Relic => &[Slot::Relic],
    }
}

/// True for dev/sandbox/test records that must not appear in the search pool.
pub fn is_dev_record(path: &str) -> bool {
    path.starts_with("records/sandbox/")
        || path.starts_with("records/developer/")
        || path.contains("/test_")
        || path.contains("_test.dbr")
        || path.starts_with("records/dummy")
}

/// Where a weapon can be equipped (main hand only, or also offhand).
pub enum WeaponHand {
    OneHand,
    TwoHand,
    OffHand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    Common,
    Magical,
    Rare,
    Epic,
    Legendary,
    Set,
    Other,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: u32,
    pub path: String,
    pub type_name: String,
    pub name: String,
    pub slot: Slot,
    pub level: u8,
    /// Per-level damage scaling percent (weapons); base stats scale with the
    /// item's actual level by this factor. VALIDATED: a10_sword001 (54-89 @
    /// lvl 59, scale 38%) crafts at level 101 to 69-113 = x1.273.
    pub attribute_scale: f32,
    pub classification: Classification,
    pub stats: Vec<SparseStat>,
    /// Damage conversions: (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
    /// Skill bonuses from gear: (skill record path, bonus levels), from
    /// augmentSkillName1/2 + augmentSkillLevel1/2.
    pub skill_bonuses: Vec<(String, u8)>,
    /// Armor piercing percent (weapon phys -> pierce conversion of the
    /// weapon-damage pool). Verified on the official forums: converts the
    /// weapon-damage component (weapon + flat phys added to attacks), NOT
    /// skill flat phys; capped at 100%; lowest conversion priority.
    pub pierce_ratio: f32,
    /// (slot_flag_name, enabled) — used by augments.
    pub augment_slots: Vec<(String, bool)>,
    /// Skills granted/modified: (link field, target path).
    pub links: Vec<(String, String)>,
    /// Base attack speed offset + speed-class tag (weapons).
    pub base_attack_speed: f32,
    pub attack_speed_tag: Option<String>,
    pub reqs: [u32; 4], // level, strength, dexterity, intelligence
    pub set: Option<String>,
    pub armor: f32,
    pub block: f32,
    pub block_chance: f32,
    pub two_hand: bool,
}

const NOISE: &[&str] = &[
    "actorHeight",
    "actorRadius",
    "allowTransparency",
    "maxTransparency",
    "castsShadows",
    "unloadedBoundingBoxExtents",
    "physicsFriction",
    "physicsMass",
    "physicsRestitution",
    "scale",
    "shadowOffsetX",
    "shadowOffsetY",
    "outlineThickness",
    "blockRecoveryTime",
    "blockAbsorption",
    "itemCost",
    "itemCostName",
    "lootRandomizerCost",
    "lootRandomizerJitter",
    "marketAdjustmentPercent",
    "itemLevel",
    "levelRequirement",
    "strengthRequirement",
    "dexterityRequirement",
    "intelligenceRequirement",
    "soulbound",
    "cannotPickUp",
    "cannotPickUpMultiple",
    "quest",
    "forcedRelicCompletion",
    "artifactCreateQuantity",
    "artifactCreationCost",
    "itemNameTag",
    "itemText",
    "description",
    "FileDescription",
    "bitmap",
    "mesh",
    "baseTexture",
    "bumpTexture",
    "glowTexture",
    "dropSound",
    "dropSound3D",
    "dropSoundWater",
    "hitSound",
    "swipeSound",
    "blockSound",
    "shader",
    "weaponTrail",
    "characterBaseAttackSpeed",
    "characterBaseAttackSpeedTag",
    "itemClassification",
    "reagent1BaseName",
    "reagent1Quantity",
    "reagentBaseBaseName",
    "reagentBaseQuantity",
    "artifactName",
    "artifactFormulaBitmapName",
    "warpSkin",
    "warpBone",
    "warpMesh",
    "warpTexture",
    "outlineOpacity",
    "tint",
    "outlineTexture",
    "enchantName",
    "enchantDescription",
    "enchantCostFormula",
    "enchantItemName",
    "enchantSound",
    "enchantTexture",
];

fn as_float(v: &FieldValue) -> Option<f32> {
    match v {
        FieldValue::Float(x) => Some(*x),
        FieldValue::UInt(u) => Some(*u as f32),
        FieldValue::Str(_) => None,
    }
}

fn float_last(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| f.values.iter().rev().find_map(as_float))
        .unwrap_or(0.0)
}

fn str_first<'a>(rec: &'a Record, name: &str) -> Option<&'a str> {
    rec.fields.iter().find(|f| f.name == name).and_then(|f| {
        f.values.iter().find_map(|v| match v {
            FieldValue::Str(s) => Some(s.as_str()),
            _ => None,
        })
    })
}

/// Extracted stat data shared by items, affixes, and augments.
pub type ExtractedStats = (
    Vec<SparseStat>,
    Vec<(u8, u8, f32)>,
    Vec<(String, String)>,
    Vec<(String, u8)>,
);

/// Extract a sparse stat vector + conversions + links from any item-like record.
pub fn extract_stats(rec: &Record, _store: &Store, vocab: &mut StatVocab) -> ExtractedStats {
    let mut builder = SparseBuilder::default();
    let mut conversions = Vec::new();
    let mut links = Vec::new();
    let mut skill_bonuses = Vec::new();

    for f in &rec.fields {
        let name = f.name.as_str();
        if NOISE.contains(&name)
            || name.contains("Bitmap")
            || name.contains("Sound")
            || name.contains("FxPak")
            || name.contains("Tex")
        {
            continue;
        }
        // Skill bonuses: augmentSkillNameN + augmentSkillLevelN (string field,
        // must be parsed before the numeric-only early continue).
        if let Some(skill) = name.strip_prefix("augmentSkillName")
            && skill.parse::<u32>().is_ok()
        {
            let lvl = float_last(rec, &format!("augmentSkillLevel{skill}")).round() as u8;
            for v in &f.values {
                if let FieldValue::Str(s) = v {
                    skill_bonuses.push((s.clone(), lvl));
                }
            }
        }
        let values: Vec<f32> = f.values.iter().filter_map(as_float).collect();
        if values.is_empty() {
            continue;
        }
        // MI base damage: offensiveBase{X} is added on top of offensive{X}.
        if let Some(rest) = name.strip_prefix("offensiveBase") {
            let idx = vocab.intern(&format!("offensive{rest}"));
            for v in values {
                builder.add(idx, v);
            }
            continue;
        }
        if let Some(in_type) = str_first(rec, "conversionInType") {
            if name == "conversionPercentage"
                && let Some(out_type) = str_first(rec, "conversionOutType")
                && let Some((i, o)) =
                    crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
            {
                conversions.push((i, o, float_last(rec, "conversionPercentage")));
            }
            if name == "conversionPercentage2"
                && let Some(out_type) = str_first(rec, "conversionOutType2")
            {
                let in_type = str_first(rec, "conversionInType2").unwrap_or(in_type);
                if let Some((i, o)) =
                    crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
                {
                    conversions.push((i, o, float_last(rec, "conversionPercentage2")));
                }
            }
        }

        // String links to other records.
        for v in &f.values {
            if let FieldValue::Str(s) = v
                && s.ends_with(".dbr")
                && !s.starts_with("records/fx/")
                && !s.starts_with("records/sounds/")
                && !s.starts_with("ui/")
            {
                links.push((name.to_string(), s.clone()));
            }
        }
        let idx = vocab.intern(name);
        for v in values {
            builder.add(idx, v);
        }
    }
    (builder.build(), conversions, links, skill_bonuses)
}

/// Parse a gear item record.
pub fn parse_item(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Option<Item> {
    let slot = slot_for_type(&rec.type_name)?;
    let (stats, conversions, links, skill_bonuses) = extract_stats(rec, store, vocab);
    let name_tag = str_first(rec, "itemNameTag").map(|s| s.to_string());
    let name = name_tag
        .as_ref()
        .and_then(|t| store.display_name(t))
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            rec.path
                .rsplit('/')
                .next()
                .unwrap_or(&rec.path)
                .trim_end_matches(".dbr")
                .to_string()
        });
    let classification = match str_first(rec, "itemClassification") {
        Some("Common") => Classification::Common,
        Some("Magical") => Classification::Magical,
        Some("Rare") => Classification::Rare,
        Some("Epic") => Classification::Epic,
        Some("Legendary") => Classification::Legendary,
        Some("Set") => Classification::Set,
        _ => Classification::Other,
    };
    let two_hand = rec.type_name.ends_with("2h") || rec.type_name == "WeaponHunting_Ranged2h";
    let set = str_first(rec, "itemSetName").map(|s| s.to_string());
    Some(Item {
        id: 0, // assigned by the db
        path: rec.path.clone(),
        type_name: rec.type_name.clone(),
        name,
        slot,
        level: float_last(rec, "itemLevel") as u8,
        attribute_scale: float_last(rec, "attributeScalePercent"),
        classification,
        stats,
        conversions,
        skill_bonuses,
        augment_slots: vec![],
        links,
        base_attack_speed: float_last(rec, "characterBaseAttackSpeed"),
        attack_speed_tag: str_first(rec, "characterBaseAttackSpeedTag").map(|s| s.to_string()),
        reqs: [
            float_last(rec, "levelRequirement") as u32,
            float_last(rec, "strengthRequirement") as u32,
            float_last(rec, "dexterityRequirement") as u32,
            float_last(rec, "intelligenceRequirement") as u32,
        ],
        set,
        pierce_ratio: float_last(rec, "offensivePierceRatioMin")
            .max(float_last(rec, "offensivePierceRatioMax"))
            .min(100.0),
        armor: float_last(rec, "armor"),
        block: float_last(rec, "defensiveBlock"),
        block_chance: float_last(rec, "defensiveBlockChance"),
        two_hand,
    })
}

/// A set: member item paths + per-piece-count bonus vectors.
#[derive(Debug, Clone)]
pub struct SetRecord {
    pub path: String,
    pub name: String,
    pub members: Vec<String>,
    /// stats indexed by piece count (index 0 = 1 piece)
    pub stats: Vec<Vec<SparseStat>>,
    pub conversions: Vec<(u8, u8, f32)>,
}

pub struct ItemDb {
    pub items: Vec<Item>,
    pub by_path: std::collections::HashMap<String, u32>,
    /// Augments (ItemEnchantment), with per-slot applicability flags.
    pub augments: Vec<Item>,
    /// Components (crafting materials), with per-slot applicability flags.
    pub components: Vec<Item>,
    /// Affixes: (prefix, stats, conversions, name).
    pub prefixes: Vec<Item>,
    pub suffixes: Vec<Item>,
    /// Items by slot (base gear only).
    pub by_slot: [Vec<u32>; 14],
    /// Set records by path.
    pub sets: std::collections::HashMap<String, SetRecord>,
}

pub fn build_item_db(store: &Store, vocab: &mut StatVocab) -> ItemDb {
    let mut db = ItemDb {
        items: Vec::new(),
        by_path: std::collections::HashMap::new(),
        augments: Vec::new(),
        components: Vec::new(),
        prefixes: Vec::new(),
        suffixes: Vec::new(),
        by_slot: std::array::from_fn(|_| Vec::new()),
        sets: std::collections::HashMap::new(),
    };

    for rec in store.records.values() {
        let t = rec.type_name.as_str();
        if t == "ItemEnchantment" {
            let (stats, conversions, links, _) = extract_stats(rec, store, vocab);
            let mut flags = Vec::new();
            for f in &rec.fields {
                if f.values.iter().find_map(as_float) == Some(1.0)
                    && [
                        "head",
                        "shoulders",
                        "chest",
                        "hands",
                        "legs",
                        "waist",
                        "feet",
                        "amulet",
                        "medal",
                        "ring",
                        "bracelet",
                        "axe",
                        "axe2h",
                        "dagger",
                        "mace",
                        "mace2h",
                        "scepter",
                        "spear2h",
                        "sword",
                        "sword2h",
                        "gun1h",
                        "gun2h",
                        "focus",
                        "shield",
                        "offhand",
                        "relic",
                        "totalArmor",
                    ]
                    .contains(&f.name.as_str())
                {
                    flags.push((f.name.clone(), true));
                }
            }
            let name_tag = str_first(rec, "itemNameTag")
                .or_else(|| str_first(rec, "lootRandomizerName"))
                .map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| str_first(rec, "FileDescription").unwrap_or("?").to_string());
            db.augments.push(Item {
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses: vec![],
                id: 0,
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Magical,
                stats,
                conversions,
                augment_slots: flags,
                links,
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                reqs: [0; 4],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                two_hand: false,
            });
            continue;
        }
        if t == "ItemRelic" && float_last(rec, "craftingMaterial") == 1.0 {
            let (stats, conversions, links, _) = extract_stats(rec, store, vocab);
            let mut flags = Vec::new();
            for f in &rec.fields {
                if f.values.iter().find_map(as_float) == Some(1.0) && f.name.len() < 24 {
                    flags.push((f.name.clone(), true));
                }
            }
            let name_tag = str_first(rec, "description")
                .or_else(|| str_first(rec, "itemNameTag"))
                .map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    rec.path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&rec.path)
                        .trim_end_matches(".dbr")
                        .to_string()
                });
            db.components.push(Item {
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses: vec![],
                id: 0,
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Magical,
                stats,
                conversions,
                augment_slots: flags,
                links,
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                reqs: [0; 4],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                two_hand: false,
            });
            continue;
        }
        if t == "LootRandomizer" {
            let (stats, conversions, links, _) = extract_stats(rec, store, vocab);
            let name_tag = str_first(rec, "lootRandomizerName").map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    rec.path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&rec.path)
                        .trim_end_matches(".dbr")
                        .to_string()
                });
            let item = Item {
                id: 0,
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses: vec![],
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Other,
                stats,
                conversions,
                augment_slots: vec![],
                links,
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                reqs: [0; 4],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                two_hand: false,
            };
            if rec.path.contains("/prefix/") {
                db.prefixes.push(item);
            } else if rec.path.contains("/suffix/") {
                db.suffixes.push(item);
            }
            continue;
        }
        if let Some(mut item) = parse_item(rec, store, vocab) {
            if is_dev_record(&rec.path) {
                continue;
            }
            item.id = db.items.len() as u32;
            db.by_path.insert(item.path.clone(), item.id);
            for &s in fill_slots(item.slot) {
                db.by_slot[slot_index(s)].push(item.id);
            }
            db.items.push(item);
        }
    }

    // Set records: records/items/lootsets/itemset_*.dbr
    for rec in store.records.values() {
        if !rec.path.contains("/lootsets/itemset_") {
            continue;
        }
        let Some(members_raw) = string_values_of(rec, "setMembers") else {
            continue;
        };
        if members_raw.is_empty() {
            continue;
        }
        let name = str_first(rec, "setName")
            .and_then(|t| store.display_name(t))
            .unwrap_or("?")
            .to_string();
        // Per-piece-count stat arrays.
        let arrays = rec
            .fields
            .iter()
            .filter_map(|f| {
                if NOISE.contains(&f.name.as_str()) {
                    return None;
                }
                let values: Vec<f32> = f.values.iter().filter_map(as_float).collect();
                (!values.is_empty()).then_some((f.name.as_str(), values))
            })
            .collect::<Vec<_>>();
        let counts = arrays.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
        let mut stats: Vec<Vec<SparseStat>> = vec![vec![]; counts.max(1)];
        for (name, values) in &arrays {
            let idx = vocab.intern(name);
            for (i, v) in values.iter().enumerate() {
                if *v != 0.0 {
                    stats[i].push((idx, *v));
                }
            }
        }
        let mut conversions = Vec::new();
        if let (Some(i), Some(o)) = (
            str_first(rec, "conversionInType").and_then(crate::damage::type_index),
            str_first(rec, "conversionOutType").and_then(crate::damage::type_index),
        ) && let Some(pcts) = rec.fields.iter().find(|f| f.name == "conversionPercentage")
        {
            for pct in pcts.values.iter().filter_map(as_float) {
                conversions.push((i, o, pct));
            }
        }
        let members = members_raw.iter().map(|s| s.to_string()).collect();
        db.sets.insert(
            rec.path.clone(),
            SetRecord {
                path: rec.path.clone(),
                name,
                members,
                stats,
                conversions,
            },
        );
    }
    db
}

fn string_values_of<'a>(rec: &'a Record, name: &'a str) -> Option<Vec<&'a str>> {
    rec.fields.iter().find(|f| f.name == name).map(|f| {
        f.values
            .iter()
            .filter_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    })
}

pub fn slot_index(slot: Slot) -> usize {
    SLOTS.iter().position(|&s| s == slot).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_fill_both_ring_slots() {
        assert_eq!(fill_slots(Slot::Ring1), &[Slot::Ring1, Slot::Ring2]);
        // Ring2 is only reachable through the Ring1 rule above; a direct
        // Ring2 assignment still fills just itself.
        assert_eq!(fill_slots(Slot::Ring2), &[Slot::Ring2]);
    }

    #[test]
    fn non_ring_slots_fill_exactly_one_slot() {
        for slot in SLOTS {
            if *slot == Slot::Ring1 {
                continue;
            }
            assert_eq!(fill_slots(*slot), &[*slot], "{slot:?}");
        }
    }

    #[test]
    fn slot_indices_are_stable_and_distinct() {
        let mut seen = [false; 14];
        for (i, slot) in SLOTS.iter().enumerate() {
            assert_eq!(slot_index(*slot), i);
            seen[i] = true;
        }
        assert!(seen.iter().all(|&s| s));
        // Two-handers and offhands occupy separate slots.
        assert_eq!(slot_index(Slot::MainHand), 11);
        assert_eq!(slot_index(Slot::OffHand), 12);
    }
}
