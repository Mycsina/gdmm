//! M22 loot-pool restriction: the gear candidate pool of a search can be
//! restricted to the base records the player owns (the JSON written by
//! `scripts/gdia-export.py` from the GDIA stash, or any list in the same
//! schema). Pool entries whose record path does not resolve in the item
//! database are reported and dropped (an older stash against a newer ARZ);
//! a pool that resolves to zero owned base records is a hard error, and an
//! unparseable file is a hard error too — a silent empty restriction would
//! run the search over the full game database and report gear the player
//! does not have.
//!
//! The restriction covers the per-slot candidate pools only: affixes
//! (MI/rare rolls are farmable), components, and augments (craftable) stay
//! fully searchable.

use gd_model::items::ItemDb;
use std::collections::HashSet;

/// The resolved restriction: the owned base-record paths (resolved against
/// the item database) plus the accounting for the search header.
pub struct PoolResolution {
    pub paths: HashSet<String>,
    /// Pool JSON entries (one per owned base record).
    pub entries: usize,
    /// Entries whose record path resolved in the item database.
    pub resolved: usize,
    /// Entries dropped because their record path is absent from the item
    /// database.
    pub skipped: Vec<String>,
}

/// Parse a loot-pool JSON (either `{"items": [...]}` or a bare entry array)
/// and resolve every entry's `record_path` against the item database.
///
/// Fails closed: an unparseable document, an empty pool, or a pool whose
/// entries all fail to resolve is an error.
pub fn resolve_pool(raw: &str, items: &ItemDb) -> Result<PoolResolution, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("--item-pool is not valid JSON: {e}"))?;
    let entries: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(entries) => entries.iter().collect(),
        serde_json::Value::Object(map) => match map.get("items") {
            Some(serde_json::Value::Array(entries)) => entries.iter().collect(),
            _ => {
                return Err(
                    "--item-pool JSON must be an array of entries or an object with an \
                     \"items\" array"
                        .to_string(),
                );
            }
        },
        _ => {
            return Err(
                "--item-pool JSON must be an array of entries or an object with an \"items\" \
                 array"
                    .to_string(),
            );
        }
    };
    let total = entries.len();
    let mut paths = HashSet::new();
    let mut skipped = Vec::new();
    for entry in entries {
        let Some(record_path) = entry
            .get("record_path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            skipped.push("<entry without record_path>".to_string());
            continue;
        };
        if items.by_path.contains_key(record_path) {
            paths.insert(record_path.to_string());
        } else {
            skipped.push(record_path.to_string());
        }
    }
    let resolved = paths.len();
    if resolved == 0 {
        return Err(format!(
            "--item-pool resolves to zero owned base records in the game database \
             ({total} entries, {skipped} unknown paths dropped); refusing to search an empty \
             pool",
            skipped = skipped.len()
        ));
    }
    Ok(PoolResolution {
        paths,
        entries: total,
        resolved,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::items::Item;

    fn item(path: &str) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: String::new(),
            slot: gd_model::items::Slot::Amulet,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Magical,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            mastery_bonuses: vec![],
            skill_modifiers: vec![],
            pet_bonus: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            two_hand: false,
            dual_wield_melee: false,
            dual_wield_ranged: false,
        }
    }

    fn db() -> ItemDb {
        let mut db = ItemDb::default();
        for (i, p) in ["records/items/a.dbr", "records/items/b.dbr"]
            .iter()
            .enumerate()
        {
            db.by_path.insert(p.to_string(), i as u32);
            db.items.push(item(p));
        }
        db
    }

    #[test]
    fn resolves_entries_and_reports_unknown_paths() {
        let db = db();
        let raw = r#"{"items": [
            {"record_path": "records/items/a.dbr", "name": "A"},
            {"record_path": "records/items/missing.dbr", "name": "?"}
        ]}"#;
        let pool = resolve_pool(raw, &db).unwrap();
        assert_eq!(pool.entries, 2);
        assert_eq!(pool.resolved, 1);
        assert_eq!(pool.skipped, vec!["records/items/missing.dbr"]);
        assert!(pool.paths.contains("records/items/a.dbr"));
        assert!(!pool.paths.contains("records/items/missing.dbr"));
    }

    #[test]
    fn accepts_a_bare_entry_array() {
        let db = db();
        let pool = resolve_pool(r#"[{"record_path": "records/items/b.dbr"}]"#, &db).unwrap();
        assert_eq!(pool.resolved, 1);
    }

    #[test]
    fn unparseable_pool_is_a_hard_error() {
        let db = db();
        assert!(resolve_pool("not json", &db).is_err());
    }

    #[test]
    fn empty_pool_is_a_hard_error() {
        let db = db();
        assert!(resolve_pool(r#"{"items": []}"#, &db).is_err());
        assert!(resolve_pool(r#"[{"record_path": "records/items/not-in-db.dbr"}]"#, &db).is_err());
    }
}
