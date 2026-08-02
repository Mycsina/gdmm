use std::collections::HashMap;

use crate::store::Store;
use crate::vocab::{SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Numeric metadata fields that are NOT character stats (skill system fields).
const NON_STAT_FIELDS: &[&str] = &[
    "skillTier",
    "skillMasteryLevelRequired",
    "skillMaxLevel",
    "skillUltimateLevel",
    "exclusiveSkill",
    "unarmedOnly",
    "dualWieldOnly",
    "isPetDisplayable",
    "excludeRacialDamage",
    "skillChargeTime",
    "skillChargeTimeRanged",
    "skillChargeLevel",
    "skillChargeDuration",
    "skillChargeMultipliers",
    "skillComboChargeMultipliers",
    "skillComboChargeSpendReduction",
    "skillDamagePercentage",
    "ProjectileSpeedFactor",
    "skillConnectionOff",
];

pub struct Skill {
    pub path: String,
    pub type_name: String,
    pub name: String,
    pub tier: u8,
    pub mastery_req: u8,
    pub max_level: u8,
    pub ultimate: u8,
    /// Named string references to other records (skill graph links).
    pub links: Vec<(String, String)>,
    /// Modifier skills attached to this skill in the class tree (e.g. the
    /// Grenado transmuter/modifiers). Their stats fold into this skill's hit.
    pub modifiers: Vec<String>,
    /// Skill damage conversions (transmuters): (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
    /// [level-1] sparse stat vector for each level 1..=ultimate.
    pub level_stats: Vec<Vec<SparseStat>>,
    /// For pet-spawn skills (Skill_TargetedSpawnPet): the debuff stats of the
    /// pet's attack (e.g. Thermite Mines' defensiveElementalResistance),
    /// as [level-1] sparse vectors mirroring `level_stats`.
    pub pet_debuff: Option<Vec<Vec<SparseStat>>>,
    /// Strings that identify the skill (for search + display).
    pub name_tag: Option<String>,
}

pub struct ClassTree {
    pub id: u8,
    pub name: String,
    pub mastery: Skill,
    pub skills: Vec<Skill>,
}

fn float_of(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Float(x) => Some(*x),
                FieldValue::UInt(u) => Some(*u as f32),
                FieldValue::Str(_) => None,
            })
        })
        .unwrap_or(0.0)
}

fn string_values<'a>(rec: &'a Record, name: &'a str) -> Vec<&'a str> {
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

fn numeric_arrays(rec: &Record) -> Vec<(&str, Vec<f32>)> {
    rec.fields
        .iter()
        .filter_map(|f| {
            if NON_STAT_FIELDS.contains(&f.name.as_str()) {
                return None;
            }
            let values: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            (!values.is_empty()).then_some((f.name.as_str(), values))
        })
        .collect()
}

/// Parse one skill record into a level-indexed stat vector table.
pub fn parse_skill(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Skill {
    let type_name = rec.type_name.clone();
    let tier = float_of(rec, "skillTier") as u8;
    let mastery_req = float_of(rec, "skillMasteryLevelRequired") as u8;
    let max_level = float_of(rec, "skillMaxLevel") as u8;
    let ultimate = float_of(rec, "skillUltimateLevel") as u8;
    let name_tag = string_values(rec, "skillDisplayName")
        .into_iter()
        .next()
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

    let mut links = Vec::new();
    for f in &rec.fields {
        for v in &f.values {
            if let FieldValue::Str(s) = v
                && s.ends_with(".dbr")
                && !s.starts_with("records/fx/")
                && !s.starts_with("records/sounds/")
                && !s.starts_with("ui/")
            {
                links.push((f.name.clone(), s.clone()));
            }
        }
    }

    // Skill damage conversions (transmuter-style, like item conversions).
    let mut conversions = Vec::new();
    for suffix in ["", "2"] {
        let in_field = format!("conversionInType{suffix}");
        let out_field = format!("conversionOutType{suffix}");
        let pct_field = format!("conversionPercentage{suffix}");
        if let Some(in_type) = string_values(rec, &in_field).first()
            && let Some(out_type) = string_values(rec, &out_field).first()
            && let Some((i, o)) =
                crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
        {
            let pct = rec
                .fields
                .iter()
                .find(|f| f.name == pct_field)
                .and_then(|f| {
                    f.values.iter().find_map(|v| match v {
                        FieldValue::Float(x) => Some(*x),
                        FieldValue::UInt(u) => Some(*u as f32),
                        _ => None,
                    })
                })
                .unwrap_or(0.0);
            if pct > 0.0 {
                conversions.push((i, o, pct));
            }
        }
    }

    // Build per-level sparse vectors. Array length is the level axis
    // (arrays are indexed by level); bucket count = longest array.
    let arrays = numeric_arrays(rec);
    let buckets = arrays
        .iter()
        .map(|(_, v)| v.len())
        .max()
        .unwrap_or(ultimate as usize)
        .max(1);
    let mut by_level: Vec<HashMap<u16, f32>> = vec![HashMap::new(); buckets];
    for (name, values) in &arrays {
        let idx = vocab.intern(name);
        // Single-entry arrays are level-independent constants (e.g.
        // skillCooldownTime = [2.5] applies at every level).
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    *slot.entry(idx).or_default() += v;
                }
            } else {
                *by_level[i].entry(idx).or_default() += v;
            }
        }
    }
    let level_stats: Vec<Vec<SparseStat>> = by_level
        .into_iter()
        .map(|m| {
            let mut v: Vec<SparseStat> = m.into_iter().collect();
            v.sort_unstable_by_key(|&(i, _)| i);
            v
        })
        .collect();

    Skill {
        path: rec.path.clone(),
        type_name,
        name,
        tier,
        mastery_req,
        max_level,
        ultimate,
        links,
        modifiers: vec![],
        conversions,
        level_stats,
        pet_debuff: pet_debuff_stats(rec, store, vocab),
        name_tag,
    }
}

/// For Skill_TargetedSpawnPet: resolve the pet's attack debuff chain
/// (spawnObjects[0] -> Monster.buffSelfSkillName -> buffSkillName) and
/// extract its defensive*Resistance arrays, indexed by pet-skill level.
fn pet_debuff_stats(
    rec: &Record,
    store: &Store,
    vocab: &mut StatVocab,
) -> Option<Vec<Vec<SparseStat>>> {
    if rec.type_name != "Skill_TargetedSpawnPet" {
        return None;
    }
    let chain: [&[&str]; 2] = [
        &["spawnObjects"],
        &["initialSkillName", "buffSelfSkillName", "attackSkillName"],
    ];
    let mut cur = rec.path.clone();
    for fields in chain {
        let node = store.get(&cur)?;
        let mut found = None;
        for field in fields {
            if let Some(v) = node.fields.iter().find(|f| f.name == *field).and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            }) {
                found = Some(v);
                break;
            }
        }
        cur = found?;
    }
    // Walk buffSkillName links until the final buff/debuff record.
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(cur.clone()) {
            return None;
        }
        let node = store.get(&cur)?;
        let Some(next_path) = node
            .fields
            .iter()
            .find(|f| f.name == "buffSkillName")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            })
        else {
            break;
        };
        cur = next_path;
    }
    let debuff = store.get(&cur)?;
    // Dedicated synthetic slots so the (positive) player resists on the same
    // fields never mask the (negative) enemy debuff in the shared base.
    let mut arrays: Vec<(u16, Vec<f32>)> = Vec::new();
    for (field, slot) in [
        ("defensiveElementalResistance", "__petRrElemental"),
        ("defensiveAllResistance", "__petRrAll"),
    ] {
        if let Some(f) = debuff.fields.iter().find(|f| f.name == field) {
            let vals: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    _ => None,
                })
                .collect();
            if !vals.is_empty() {
                arrays.push((vocab.intern(slot), vals));
            }
        }
    }
    if arrays.is_empty() {
        return None;
    }
    let buckets = arrays.iter().map(|(_, v)| v.len()).max().unwrap_or(1);
    let mut by_level: Vec<Vec<SparseStat>> = vec![Vec::new(); buckets];
    for (idx, values) in &arrays {
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    slot.push((*idx, *v));
                }
            } else {
                by_level[i].push((*idx, *v));
            }
        }
    }
    Some(by_level)
}

/// Parse all 10 class trees.
pub fn class_trees(store: &Store, vocab: &mut StatVocab) -> Vec<ClassTree> {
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
            .map(|s| s.to_string())
            .or_else(|| {
                store.get(&training_path).and_then(|r| {
                    string_values(r, "FileDescription")
                        .first()
                        .map(|s| s.to_string())
                })
            })
            .unwrap_or_else(|| format!("class{id:02}"));

        let mut skills = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for f in &tree.fields {
            let Some(slot) = f.name.strip_prefix("skillName") else {
                continue;
            };
            if slot.parse::<u32>().is_err() {
                continue;
            }
            let Some(path) = f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            }) else {
                continue;
            };
            if path == tree_path || path == training_path {
                continue;
            }
            // The tree record can list the same record multiple times (the
            // shared passives); fold it once.
            if !seen.insert(path.to_string()) {
                continue;
            }
            let Some(rec) = store.get(path) else { continue };
            skills.push(parse_skill(rec, store, vocab));
        }
        // Modifier/transmuter skills attach to the preceding main skill in
        // tree order (their stats fold into the parent's hit).
        let mut main: Option<usize> = None;
        for i in 0..skills.len() {
            let is_mod = skills[i].type_name.contains("Modifier")
                || skills[i].type_name.contains("Transmuter");
            if !is_mod {
                main = Some(i);
            } else if let Some(m) = main {
                let path = skills[i].path.clone();
                skills[m].modifiers.push(path);
            }
        }
        // The mastery bar itself is a skill: it has per-8-level stats and is
        // gated by the class's training record.
        let mastery = store
            .get(&training_path)
            .map(|rec| parse_skill(rec, store, vocab))
            .unwrap_or_else(|| Skill {
                path: training_path,
                type_name: "Skill_Mastery".into(),
                name: name.to_string(),
                tier: 0,
                mastery_req: 0,
                max_level: 50,
                ultimate: 50,
                links: vec![],
                modifiers: vec![],
                conversions: vec![],
                level_stats: vec![vec![]],
                pet_debuff: None,
                name_tag: None,
            });
        trees.push(ClassTree {
            id,
            name,
            mastery,
            skills,
        });
    }
    trees
}
