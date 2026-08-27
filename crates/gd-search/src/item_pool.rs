//! loot-pool restriction: the gear candidate pool of a search can be
//! restricted to the base records the player owns. The physical resolver
//! additionally preserves each owned copy from the JSON written by
//! `scripts/gdia-export.py` (or any compatible list). Pool entries whose
//! record path does not resolve in the item
//! database are reported and dropped (an older stash against a newer ARZ);
//! a pool that resolves to zero owned base records is a hard error, and an
//! unparseable file is a hard error too — a silent empty restriction would
//! run the search over the full game database and report gear the player
//! does not have.
//!
//! The restriction covers the per-slot candidate pools only: affixes
//! (MI/rare rolls are farmable), components, and augments (craftable) stay
//! fully searchable.

use gd_model::inventory::{InventorySource, OwnedItemInstance, UnresolvedItem};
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

/// A physical pool preserves one candidate per owned copy. Unlike the legacy
/// path-only result, duplicate bases and exact roll inputs remain distinct.
pub struct PhysicalPoolResolution {
    pub items: Vec<OwnedItemInstance>,
    pub entries: usize,
    pub resolved: usize,
    pub unresolved: Vec<UnresolvedItem>,
}

/// Resolve a GDIA v2 (or compatible) pool into physical item instances.
/// Legacy entries containing only `record_path` remain accepted as distinct
/// base-only identities, so existing path pools keep working without being
/// mislabelled as exact owned copies.
pub fn resolve_physical_pool(raw: &str, items: &ItemDb) -> Result<PhysicalPoolResolution, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("--item-pool is not valid JSON: {e}"))?;
    let entries: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(entries) => entries.iter().collect(),
        serde_json::Value::Object(map) => map
            .get("items")
            .and_then(serde_json::Value::as_array)
            .map(|entries| entries.iter().collect())
            .ok_or_else(|| "--item-pool JSON must contain an \"items\" array".to_string())?,
        _ => return Err("--item-pool JSON must be an array or object".to_string()),
    };
    let total = entries.len();
    let source_db_sha256 = value
        .get("source_db_sha256")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("legacy")
        .to_string();
    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let base = entry
            .get("base_record")
            .or_else(|| entry.get("record_path"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let gdia_id = entry.get("gdia_id").and_then(serde_json::Value::as_i64);
        let source = gdia_id.map_or_else(
            || InventorySource::LegacyPool {
                pool_id: source_db_sha256.clone(),
                index,
            },
            |id| InventorySource::Gdia {
                db_sha256: source_db_sha256.clone(),
                gdia_id: id,
            },
        );
        if base.is_empty() {
            unresolved.push(UnresolvedItem {
                source: Some(source),
                base_record: String::new(),
                reason: "entry has no base_record".into(),
            });
            continue;
        }
        if !items.by_path.contains_key(base) {
            unresolved.push(UnresolvedItem {
                source: Some(source),
                base_record: base.into(),
                reason: "base record is absent from item database".into(),
            });
            continue;
        }
        let text = |key: &str| {
            entry
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let number = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| entry.get(*key).and_then(serde_json::Value::as_u64))
                .unwrap_or(0) as u32
        };
        resolved.push(OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.into(),
            prefix_record: text("prefix_record"),
            suffix_record: text("suffix_record"),
            modifier_record: text("modifier_record"),
            transmute_record: text("transmute_record"),
            component_record: text("component_record"),
            relic_completion_bonus_record: text("relic_completion_bonus_record"),
            augment_record: text("augment_record"),
            ascended_affix_record: text("ascended_affix_record"),
            ascended_affix_2h_record: text("ascended_affix_2h_record"),
            item_seed: number(&["item_seed", "seed"]),
            component_seed: number(&["component_seed", "relic_seed"]),
            augment_seed: number(&["augment_seed", "enchantment_seed"]),
            seed_rerolls: number(&["seed_rerolls"]),
            affix_rerolls: number(&["affix_rerolls"]),
            stack_count: number(&["stack_count"]),
        });
    }
    if let Some(rows) = value
        .get("unresolved")
        .and_then(serde_json::Value::as_array)
    {
        for row in rows {
            let base = row
                .get("base_record")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let id = row
                .get("gdia_id")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            unresolved.push(UnresolvedItem {
                source: Some(InventorySource::Gdia {
                    db_sha256: source_db_sha256.clone(),
                    gdia_id: id,
                }),
                base_record: base.to_string(),
                reason: row
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unresolved pool row")
                    .to_string(),
            });
        }
    }
    let resolved_count = resolved.len();
    Ok(PhysicalPoolResolution {
        items: resolved,
        entries: total,
        resolved: resolved_count,
        unresolved,
    })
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

    #[test]
    fn physical_pool_preserves_duplicate_rows_and_rolls() {
        let db = db();
        let raw = r#"{"source_db_sha256":"db", "items":[
            {"gdia_id": 10, "base_record":"records/items/a.dbr", "item_seed": 11,
             "prefix_record":"records/affixes/p1.dbr"},
            {"gdia_id": 11, "base_record":"records/items/a.dbr", "item_seed": 22}
        ], "unresolved":[{"gdia_id":99,"base_record":"records/items/missing.dbr"}]}"#;
        let pool = resolve_physical_pool(raw, &db).unwrap();
        assert_eq!(pool.entries, 2);
        assert_eq!(pool.resolved, 2);
        assert_eq!(pool.items.len(), 2);
        assert_ne!(pool.items[0].instance_id, pool.items[1].instance_id);
        assert_eq!(pool.items[0].item_seed, 11);
        assert_eq!(pool.items[1].item_seed, 22);
    }

    #[test]
    fn physical_pool_accepts_legacy_base_path_entries() {
        let pool = resolve_physical_pool(
            r#"[{"record_path":"records/items/a.dbr"},{"record_path":"records/items/a.dbr"}]"#,
            &db(),
        )
        .unwrap();
        assert_eq!(pool.items.len(), 2);
        assert_ne!(pool.items[0].instance_id, pool.items[1].instance_id);
        assert!(!pool.items[0].is_exact_physical());
    }

    #[test]
    fn physical_pool_preserves_unresolved_rows() {
        let pool = resolve_physical_pool(
            r#"{"items":[{"gdia_id":7,"base_record":"records/items/missing.dbr"}]}"#,
            &db(),
        )
        .unwrap();
        assert!(pool.items.is_empty());
        assert_eq!(pool.unresolved.len(), 1);
        assert_eq!(
            pool.unresolved[0].source.as_ref().unwrap().instance_id(),
            "gdia:legacy:7"
        );
    }

    #[test]
    fn physical_pool_rejects_malformed_json() {
        assert!(resolve_physical_pool("not json", &db()).is_err());
    }
}
