use std::collections::HashMap;
use std::fmt::Write;

use crate::store::Store;
use gd_data::record::{FieldValue, Record};

const ITEM_TYPES: &[&str] = &[
    "ArmorProtective_Head",
    "ArmorProtective_Chest",
    "ArmorProtective_Feet",
    "ArmorProtective_Hands",
    "ArmorProtective_Legs",
    "ArmorProtective_Shoulders",
    "ArmorProtective_Waist",
    "ArmorJewelry_Ring",
    "ArmorJewelry_Amulet",
    "ArmorJewelry_Medal",
    "WeaponMelee_Axe",
    "WeaponMelee_Axe2h",
    "WeaponMelee_Dagger",
    "WeaponMelee_Mace",
    "WeaponMelee_Mace2h",
    "WeaponMelee_Scepter",
    "WeaponMelee_Spear2h",
    "WeaponMelee_Sword",
    "WeaponMelee_Sword2h",
    "WeaponHunting_Ranged1h",
    "WeaponHunting_Ranged2h",
    "WeaponArmor_Offhand",
    "WeaponArmor_Shield",
    "ItemRelic",
];

fn str_of<'a>(rec: &'a Record, name: &'a str) -> Option<&'a str> {
    rec.fields
        .iter()
        .find(|f| f.name == name)?
        .values
        .iter()
        .find_map(|v| match v {
            FieldValue::Str(s) => Some(s.as_str()),
            _ => None,
        })
}

fn float_of(rec: &Record, name: &str) -> Option<f32> {
    rec.fields
        .iter()
        .find(|f| f.name == name)?
        .values
        .iter()
        .find_map(|v| match v {
            FieldValue::Float(f) => Some(*f),
            FieldValue::UInt(u) => Some(*u as f32),
            FieldValue::Str(_) => None,
        })
}

fn strs_of<'a>(rec: &'a Record, name: &'a str) -> Vec<&'a str> {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| {
            f.values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn fmt_num(v: Option<f32>) -> String {
    match v {
        Some(x) if x == x.trunc() => format!("{x:.0}"),
        Some(x) => format!("{x:.2}"),
        None => "-".to_string(),
    }
}

pub struct ClassTree {
    pub id: u8,
    pub name: String,
    pub skills: Vec<SkillEntry>,
}

pub struct SkillEntry {
    pub path: String,
    pub type_name: String,
    pub name_tag: Option<String>,
    pub tier: Option<f32>,
    pub mastery_req: Option<f32>,
    pub max_level: Option<f32>,
    pub ultimate: Option<f32>,
    pub mastery_bar: bool,
}

/// Build the class trees from `_classtree_classNN.dbr` + `_classtraining_classNN.dbr`.
pub fn class_trees(store: &Store) -> Vec<ClassTree> {
    let mut trees = Vec::new();
    for id in 1..=10 {
        let tree_path = format!("records/skills/playerclass{id:02}/_classtree_class{id:02}.dbr");
        let training_path =
            format!("records/skills/playerclass{id:02}/_classtraining_class{id:02}.dbr");
        let Some(tree) = store.get(&tree_path) else {
            continue;
        };
        let name = store
            .display_name(&format!("tagSkillClassName{id:02}"))
            .or_else(|| {
                store
                    .get(&training_path)
                    .and_then(|r| str_of(r, "FileDescription"))
            })
            .unwrap_or("?")
            .to_string();

        let mut skills = Vec::new();
        for (fname, value) in tree.fields.iter().filter_map(|f| {
            f.name.strip_prefix("skillName").map(|n| {
                (
                    n.parse::<u32>().ok(),
                    strs_of(tree, f.name.as_str()).into_iter().next(),
                )
            })
        }) {
            let (Some(_slot), Some(path)) = (fname, value) else {
                continue;
            };
            if path == tree_path || path == training_path {
                continue;
            }
            let mut e = SkillEntry {
                path: path.to_string(),
                type_name: "?".into(),
                name_tag: None,
                tier: None,
                mastery_req: None,
                max_level: None,
                ultimate: None,
                mastery_bar: false,
            };
            if let Some(rec) = store.get(path) {
                e.type_name = rec.type_name.clone();
                e.name_tag = str_of(rec, "skillDisplayName").map(|s| s.to_string());
                e.tier = float_of(rec, "skillTier");
                e.mastery_req = float_of(rec, "skillMasteryLevelRequired");
                e.max_level = float_of(rec, "skillMaxLevel");
                e.ultimate = float_of(rec, "skillUltimateLevel");
            }
            skills.push(e);
        }
        skills.sort_by_key(|s| s.path.clone());
        trees.push(ClassTree { id, name, skills });
    }
    trees
}

/// Records that look like usable gear, bucketed by equipment slot.
pub fn item_slots(store: &Store) -> HashMap<&'static str, Vec<String>> {
    let mut slots: HashMap<&'static str, Vec<String>> =
        ITEM_TYPES.iter().map(|t| (*t, Vec::new())).collect();
    for rec in store.records.values() {
        if let Some(slot) = ITEM_TYPES.iter().find(|&&t| t == rec.type_name) {
            slots.get_mut(slot).unwrap().push(rec.path.clone());
        }
    }
    slots
}

/// Full report as text.
pub fn report(store: &Store) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "records: {}  tags: {}  dup paths: {}  parse errors: {}",
        store.records.len(),
        store.tags.len(),
        store.duplicate_paths,
        store.parse_errors
    );

    // -- class trees --
    let _ = writeln!(out, "\n== class trees ==");
    let trees = class_trees(store);
    for t in &trees {
        let _ = writeln!(
            out,
            "class{:02} {:12} skills: {} (tree + mastery)",
            t.id,
            t.name,
            t.skills.len()
        );
    }

    // -- items --
    let _ = writeln!(out, "\n== items by slot ==");
    let slots = item_slots(store);
    let mut total = 0usize;
    for slot in ITEM_TYPES {
        let v = &slots[*slot];
        total += v.len();
        let legendaries = v
            .iter()
            .filter(|p| {
                store.get(p).and_then(|r| str_of(r, "itemClassification")) == Some("Legendary")
            })
            .count();
        let rares = v
            .iter()
            .filter(|p| store.get(p).and_then(|r| str_of(r, "itemClassification")) == Some("Rare"))
            .count();
        let _ = writeln!(
            out,
            "  {slot:28} {:5} (legendary {legendaries}, rare {rares})",
            v.len()
        );
    }
    let _ = writeln!(out, "  total: {total}");

    // -- affixes --
    let _ = writeln!(out, "\n== affixes ==");
    let (mut prefixes, mut suffixes) = (0usize, 0usize);
    let mut affix_tables = 0usize;
    for rec in store.records.values() {
        if rec.path.contains("/lootaffixes/") {
            if rec.path.contains("table") {
                affix_tables += 1;
            } else if rec.path.contains("/prefix/") {
                prefixes += 1;
            } else if rec.path.contains("/suffix/") {
                suffixes += 1;
            }
        }
    }
    let _ = writeln!(
        out,
        "  prefixes {prefixes}, suffixes {suffixes}, tables {affix_tables}"
    );

    // -- augments, components, sets --
    let _ = writeln!(out, "\n== augments / components / sets ==");
    let mut augments = Vec::new();
    for rec in store.records.values() {
        if rec.path.contains("/items/upgraded/") && ITEM_TYPES.contains(&rec.type_name.as_str()) {
            augments.push(rec.path.clone());
        }
    }
    let _ = writeln!(
        out,
        "  augments ({}): first: {:?}",
        augments.len(),
        augments.first()
    );

    let comps: Vec<&Record> = store
        .records
        .values()
        .filter(|r| r.path.contains("component") && r.path.contains("/items/"))
        .collect();
    let _ = writeln!(out, "  component-ish item records: {}", comps.len());
    for r in comps.iter().take(5) {
        let name = str_of(r, "itemNameTag");
        let _ = writeln!(out, "    {} [{}] tag={:?}", r.path, r.type_name, name);
    }

    let set_like: Vec<&Record> = store
        .records
        .values()
        .filter(|r| {
            r.path.contains("/items/")
                && (r.type_name.contains("Set")
                    || r.fields
                        .iter()
                        .any(|f| f.name.contains("set") && f.name != "itemSetName")
                    || r.path.contains("/sets/"))
        })
        .collect();
    let _ = writeln!(out, "  set-related records: {}", set_like.len());
    for r in set_like.iter().take(8) {
        let sets: Vec<&str> = r
            .fields
            .iter()
            .filter(|f| f.name.to_ascii_lowercase().contains("set"))
            .map(|f| f.name.as_str())
            .collect();
        let _ = writeln!(out, "    {} [{}] set-fields: {sets:?}", r.path, r.type_name);
    }

    // -- devotions --
    let _ = writeln!(out, "\n== devotions ==");
    let mut constellations: Vec<(&str, &Record)> = Vec::new();
    for rec in store.records.values() {
        if rec
            .path
            .starts_with("records/ui/skills/devotion/constellations/constellation")
            && !rec.path.ends_with("_background.dbr")
        {
            constellations.push((rec.path.as_str(), rec));
        }
    }
    constellations.sort_by_key(|(p, _)| *p);
    let _ = writeln!(out, "  constellations: {}", constellations.len());
    let mut star_count = 0usize;
    let mut unresolved = 0usize;
    for (path, rec) in &constellations {
        let name = str_of(rec, "FileDescription").unwrap_or("?");
        let buttons: Vec<String> = (1..=8)
            .filter_map(|i| {
                let fname = format!("devotionButton{i}");
                strs_of(rec, &fname)
                    .into_iter()
                    .next()
                    .map(|s| s.to_string())
            })
            .collect();
        let affinity = (1..=3)
            .filter_map(|i| {
                let fname = format!("affinityGivenName{i}");
                let name = str_of(rec, &fname)?;
                let famount = format!("affinityGiven{i}");
                let amount = float_of(rec, &famount)?;
                Some(format!("{name}:{}", fmt_num(Some(amount))))
            })
            .collect::<Vec<_>>()
            .join(",");
        let req = (1..=3)
            .filter_map(|i| {
                let fname = format!("affinityRequiredName{i}");
                let name = str_of(rec, &fname)?;
                let famount = format!("affinityRequired{i}");
                let amount = float_of(rec, &famount)?;
                Some(format!("{name}:{}", fmt_num(Some(amount))))
            })
            .collect::<Vec<_>>()
            .join(",");
        let _ = writeln!(
            out,
            "  {} {:18} stars {} affinity[{}] req[{}]",
            path,
            name,
            buttons.len(),
            affinity,
            req
        );
        for b in buttons {
            star_count += 1;
            let Some(star_rec) = store.get(&b) else {
                unresolved += 1;
                continue;
            };
            if let Some(skill) = str_of(star_rec, "skillName") {
                if store.get(skill).is_none() {
                    unresolved += 1;
                }
            } else {
                unresolved += 1;
            }
        }
    }
    let _ = writeln!(out, "  stars: {star_count}, unresolved refs: {unresolved}");

    // -- vocab scan --
    let _ = writeln!(out, "\n== vocabulary ==");
    let mut freq: HashMap<&str, usize> = HashMap::new();
    for rec in store.records.values() {
        for f in &rec.fields {
            *freq.entry(f.name.as_str()).or_default() += 1;
        }
    }
    let mut by_name: Vec<_> = freq.into_iter().collect();
    by_name.sort_by_key(|(_, c)| *c);
    let _ = writeln!(out, "  distinct field names: {}", by_name.len());
    let _ = writeln!(out, "  top by frequency:");
    for (name, count) in by_name.iter().rev().take(60) {
        let _ = writeln!(out, "    {count:7} {name}");
    }
    let keywords = [
        "onvert",
        "eduction",
        "esist",
        "ooldown",
        "peed",
        "rmor",
        "bsorption",
        "ealth",
        "nergy",
        "Regen",
        "rojectile",
        "ierce",
        "leed",
        "oison",
        "ltimate",
        "cooldown",
    ];
    let _ = writeln!(out, "  keyword scan:");
    for (name, count) in by_name.iter().rev() {
        if keywords.iter().any(|k| name.contains(k)) {
            let _ = writeln!(out, "    {count:7} {name}");
        }
    }

    // -- tag samples --
    let _ = writeln!(out, "\n== tag samples ==");
    for tag in [
        "tagWeaponSwordA001",
        "tagClass01SkillName01A",
        "tagDevotion_A23",
        "tagClass01SkillDescription01A",
    ] {
        let _ = writeln!(out, "  {tag} = {:?}", store.display_name(tag));
    }

    out
}

/// Verify the model invariants that the search engine will rely on.
pub fn validate(store: &Store) -> Vec<String> {
    let mut problems = Vec::new();
    for (slot, paths) in item_slots(store) {
        for p in paths.iter().take(2000) {
            let Some(rec) = store.get(p) else { continue };
            if str_of(rec, "itemLevel").is_none() {
                problems.push(format!("{slot}: {p} has no itemLevel"));
            }
        }
    }
    problems
}
