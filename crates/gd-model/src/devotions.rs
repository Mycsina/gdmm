//! Devotion constellations and star skill stats.

use std::collections::HashMap;

use crate::store::Store;
use crate::vocab::{SparseBuilder, SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

pub struct DevotionDb {
    /// constellation path -> ordered star skill paths (via UI button records)
    pub constellations: HashMap<String, Vec<String>>,
    /// constellation path -> display name
    pub names: HashMap<String, String>,
    /// constellation path -> family tag (`constellationDisplayTag`). Several
    /// records share a tag when they are color variants of one constellation
    /// (the five Crossroads records, tagDevotion_A15): only one of a family
    /// may be picked in-game.
    pub family: HashMap<String, String>,
    /// star skill path -> sparse stats (level 1)
    pub star_stats: HashMap<String, Vec<SparseStat>>,
    /// affinity requirements per constellation: (given, required) per type
    pub affinity: HashMap<String, [(f32, f32); 5]>,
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

fn float_first(rec: &Record, name: &str) -> f32 {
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

/// Affinity types: Ascendant, Chaos, Eldritch, Order, Primordial.
pub const AFFINITY_NAMES: [&str; 5] = ["Ascendant", "Chaos", "Eldritch", "Order", "Primordial"];

pub fn build_devotion_db(store: &Store, vocab: &mut StatVocab) -> DevotionDb {
    let mut db = DevotionDb {
        constellations: HashMap::new(),
        names: HashMap::new(),
        family: HashMap::new(),
        star_stats: HashMap::new(),
        affinity: HashMap::new(),
    };

    // Star skill records: records/skills/devotion/tierX_YY.dbr
    for rec in store.records.values() {
        if !rec.path.starts_with("records/skills/devotion/") || rec.path.contains("/pets/") {
            continue;
        }
        if !rec.type_name.starts_with("Skill") {
            continue;
        }
        let mut builder = SparseBuilder::default();
        for f in &rec.fields {
            let values: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            if values.is_empty() {
                continue;
            }
            if ["templateName", "skillDisplayName", "skillBaseDescription"]
                .contains(&f.name.as_str())
            {
                continue;
            }
            let idx = vocab.intern(&f.name);
            let v = *values.last().unwrap_or(&0.0);
            builder.add(idx, v);
        }
        db.star_stats.insert(rec.path.clone(), builder.build());
    }

    // Constellations: records/ui/skills/devotion/constellations/constellationNN.dbr
    for rec in store.records.values() {
        if !rec
            .path
            .starts_with("records/ui/skills/devotion/constellations/constellation")
            || rec.path.ends_with("_background.dbr")
        {
            continue;
        }
        let mut stars = Vec::new();
        for i in 1..=8 {
            let field = format!("devotionButton{i}");
            let Some(button_path) = string_values(rec, &field).into_iter().next() else {
                continue;
            };
            // Button UI record -> skillName -> star skill record.
            let Some(button) = store.get(button_path) else {
                continue;
            };
            let Some(skill_path) = string_values(button, "skillName").into_iter().next() else {
                continue;
            };
            if store.get(skill_path).is_some() {
                stars.push(skill_path.to_string());
            }
        }
        if stars.is_empty() {
            continue;
        }
        let name = string_values(rec, "FileDescription")
            .into_iter()
            .next()
            .map(|s| s.to_string())
            .unwrap_or_else(|| rec.path.clone());
        let mut affinity = [(0.0f32, 0.0f32); 5];
        for i in 0..5 {
            let gf = format!("affinityGivenName{}", i + 1);
            let rf = format!("affinityRequiredName{}", i + 1);
            let given_name = string_values(rec, &gf).into_iter().next();
            let req_name = string_values(rec, &rf).into_iter().next();
            let gaf = format!("affinityGiven{}", i + 1);
            let raf = format!("affinityRequired{}", i + 1);
            let given = float_first(rec, &gaf);
            let req = float_first(rec, &raf);
            if let Some(gn) = given_name
                && let Some(idx) = AFFINITY_NAMES.iter().position(|&a| a == gn)
            {
                affinity[idx] = (given, affinity[idx].1);
            }
            if let Some(rn) = req_name
                && let Some(idx) = AFFINITY_NAMES.iter().position(|&a| a == rn)
            {
                affinity[idx] = (affinity[idx].0, req);
            }
        }
        db.constellations.insert(rec.path.clone(), stars);
        db.names.insert(rec.path.clone(), name);
        if let Some(tag) = string_values(rec, "constellationDisplayTag")
            .into_iter()
            .next()
        {
            db.family.insert(rec.path.clone(), tag.to_string());
        }
        db.affinity.insert(rec.path.clone(), affinity);
    }
    db
}
