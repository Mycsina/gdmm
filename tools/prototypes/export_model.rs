use anyhow::{Context, Result};
use gd_model::{items::{self, Slot}, store, vocab::StatVocab};
use serde_json::json;
use std::{collections::BTreeMap, env, path::Path};

fn slot_name(slot: Slot) -> &'static str { slot.name() }

fn main() -> Result<()> {
    let game_dir = env::args().nth(1).context("game dir")?;
    let out = env::args().nth(2).context("output json")?;
    let store = store::load_model_store(Path::new(&game_dir))?;
    let mut vocab = StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let db = items::build_item_db(&store, &mut vocab);
    // Canonical gdmm sheet vocabulary: direct resist fields use defensive<Type>,
    // and vitality is authored as defensiveLife. The previous experiment looked
    // only for *Resistance names and silently dropped these fields.
    let resist_names = [
        "defensiveFire", "defensiveCold", "defensiveLightning",
        "defensivePoison", "defensivePierce", "defensiveAether",
        "defensiveChaos", "defensiveLife", "defensiveBleeding",
        "defensiveElementalResistance", "defensiveAllResistance",
    ];
    let mut stat_idxs = BTreeMap::new();
    for n in resist_names { if let Some(i) = vocab.get(n) { stat_idxs.insert(n, i); } }
    let slots: Vec<_> = items::SLOTS.iter().map(|s| slot_name(*s)).collect();
    let mut raw_resist_fields = std::collections::BTreeSet::new();
    for rec in store.records.values() {
        for f in &rec.fields {
            if f.name.to_ascii_lowercase().contains("resistance") {
                raw_resist_fields.insert(f.name.clone());
            }
        }
    }
    let encode = |item: &gd_model::items::Item| {
        let mut stats = BTreeMap::new();
        for &(idx, value) in &item.stats {
            let name = vocab.name(idx);
            if stat_idxs.values().any(|i| *i == idx) {
                stats.insert(name.to_string(), value);
            }
        }
        json!({
            "path": item.path, "name": item.name, "type_name": item.type_name, "slot": slot_name(item.slot),
            "level": item.level, "classification": format!("{:?}", item.classification),
            "stats": stats, "set": item.set, "two_hand": item.two_hand,
            "reqs": item.reqs, "augment_slots": item.augment_slots,
        })
    };
    let mut out_items = Vec::new();
    for item in &db.items {
        if !db.is_player_usable(&item.path) { continue; }
        out_items.push(encode(item));
    }
    let components: Vec<_> = db.components.iter().map(encode).collect();
    let augments: Vec<_> = db.augments.iter().map(encode).collect();
    let mut sets = Vec::new();
    for set in db.sets.values() {
        let tiers: Vec<_> = set.stats.iter().map(|tier| {
            let mut stats = BTreeMap::new();
            for &(idx, value) in tier {
                let name = vocab.name(idx);
                if stat_idxs.values().any(|i| *i == idx) {
                    stats.insert(name.to_string(), value);
                }
            }
            json!({"stats": stats})
        }).collect();
        sets.push(json!({"path":set.path,"members":set.members,"tiers":tiers}));
    }
    let mut skills = Vec::new();
    for t in trees {
        let tree_skills: Vec<_> = t.skills.iter().map(|s| json!({
            "path": s.path, "name": s.name, "max": s.max_level,
            "mastery_req": s.mastery_req
        })).collect();
        skills.push(json!({"id": t.id, "name": t.name, "skills": tree_skills}));
    }
    let value = json!({
        "schema": "gdmm-highs-export-v2-direct-resistance", "provenance": store.provenance,
        "vocab_resist_names": stat_idxs.keys().collect::<Vec<_>>(), "raw_resist_fields": raw_resist_fields, "slots": slots,
        "items": out_items, "components": components, "augments": augments, "sets": sets, "classes": skills,
        "counts": {"items": db.items.len(), "player_usable": out_items.len(), "components": db.components.len(), "augments": db.augments.len()}
    });
    std::fs::write(out, serde_json::to_vec_pretty(&value)?)?;
    Ok(())
}
