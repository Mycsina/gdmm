//! loot-pool restriction: the gear candidate pool of a search can be
//! restricted to the base records the player owns. The physical resolver
//! additionally preserves each owned copy from the JSON written by
//! `scripts/gdia-export.py` (or any compatible list). Pool entries whose
//! record path does not resolve in the item
//! database are reported as unresolved (an older stash against a newer ARZ);
//! callers can fail closed rather than silently using a partial source. A
//! pool that resolves to zero owned base records is a hard error, and an
//! unparseable file is a hard error too — a silent empty restriction would
//! run the search over the full game database and report gear the player
//! does not have.
//!
//! An exact owned source constrains every mutable layer represented by each
//! row: base, affix records and seeds, components, augments, relic bonuses,
//! and Ascended affixes. Unresolved rows are retained in the resolution
//! result so CLI callers can fail closed instead of silently dropping them.

use gd_model::inventory::{
    INVENTORY_SCHEMA, InventoryEnvelope, InventoryMergeError, InventoryMergeReport,
    InventorySnapshot, InventorySource, OwnedItemInstance, UnresolvedItem,
};
use gd_model::items::{ItemDb, KnownNonGearKind};
use std::collections::{BTreeMap, HashSet};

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
    /// Complete physical rows excluded from candidate gear, retained so
    /// snapshot conversion conserves every input row and roll field.
    pub excluded_rows: Vec<ExcludedPhysicalRow>,
    pub entries: usize,
    pub resolved: usize,
    pub unresolved: Vec<UnresolvedItem>,
    /// Fingerprints copied into a snapshot created by
    /// [`PhysicalPoolResolution::into_inventory_snapshot`].
    pub source_fingerprints: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludedPhysicalDisposition {
    KnownNonCandidate(KnownNonGearKind),
    BlockedPlayerGear,
    UnknownOrMissingRecord,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExcludedPhysicalRow {
    pub item: OwnedItemInstance,
    pub disposition: ExcludedPhysicalDisposition,
}

impl PhysicalPoolResolution {
    /// Convert the resolution without deduplicating physical rows. GDIA rows
    /// with the same base record remain separate items in the snapshot.
    pub fn into_inventory_snapshot(self) -> InventorySnapshot {
        InventorySnapshot {
            source_fingerprints: self.source_fingerprints,
            items: self
                .items
                .into_iter()
                .chain(self.excluded_rows.into_iter().map(|row| row.item))
                .collect(),
            unresolved: self.unresolved,
        }
    }

    /// Merge this pool into an existing snapshot with checked identity
    /// collision handling.
    pub fn merge_into(
        self,
        snapshot: &InventorySnapshot,
    ) -> Result<(InventorySnapshot, InventoryMergeReport), InventoryMergeError> {
        snapshot.try_merge(&self.into_inventory_snapshot())
    }
}

/// Convert a resolved physical pool into an inventory snapshot without
/// collapsing duplicate bases or physical rows.
pub fn inventory_snapshot_from_physical_pool(pool: PhysicalPoolResolution) -> InventorySnapshot {
    pool.into_inventory_snapshot()
}

/// Resolve a GDIA v2 (or compatible) pool into physical item instances.
/// Legacy entries containing only `record_path` remain accepted as distinct
/// base-only identities, so existing path pools keep working without being
/// mislabelled as exact owned copies.
pub fn resolve_physical_pool(raw: &str, items: &ItemDb) -> Result<PhysicalPoolResolution, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("--item-pool is not valid JSON: {e}"))?;
    if let serde_json::Value::Object(map) = &value {
        if let Some(schema) = map.get("schema") {
            let Some(schema) = schema.as_str() else {
                return Err("--item-pool schema must be a string".to_string());
            };
            return match schema {
                INVENTORY_SCHEMA => resolve_inventory_envelope(&value, items),
                "gdmm-item-pool-v2" => resolve_gdia_pool(&value, items),
                other => Err(format!("unknown item-pool schema {other:?}")),
            };
        }
    }
    resolve_gdia_pool(&value, items)
}

fn resolve_inventory_envelope(
    value: &serde_json::Value,
    items: &ItemDb,
) -> Result<PhysicalPoolResolution, String> {
    let envelope: InventoryEnvelope = serde_json::from_value(value.clone())
        .map_err(|e| format!("invalid {INVENTORY_SCHEMA} envelope: {e}"))?;
    let snapshot = InventorySnapshot::from_envelope(envelope)?;
    let entries = snapshot.items.len();
    let mut resolved = Vec::new();
    let mut excluded_rows = Vec::new();
    let mut unresolved = snapshot.unresolved;
    for item in snapshot.items {
        item.validate_identity()
            .map_err(|error| format!("invalid {INVENTORY_SCHEMA} item: {error}"))?;
        if item.base_record.is_empty() {
            push_unresolved(
                &mut unresolved,
                UnresolvedItem {
                    source: Some(item.source.clone()),
                    base_record: String::new(),
                    reason: "item has no base_record".into(),
                },
            );
            excluded_rows.push(ExcludedPhysicalRow {
                item,
                disposition: ExcludedPhysicalDisposition::UnknownOrMissingRecord,
            });
        } else if items.by_path.contains_key(&item.base_record) {
            if items.is_player_usable(&item.base_record) {
                resolved.push(item);
            } else {
                push_unresolved(
                    &mut unresolved,
                    UnresolvedItem {
                        source: Some(item.source.clone()),
                        base_record: item.base_record.clone(),
                        reason: "base gear is not player-usable".into(),
                    },
                );
                excluded_rows.push(ExcludedPhysicalRow {
                    item,
                    disposition: ExcludedPhysicalDisposition::BlockedPlayerGear,
                });
            }
        } else if let Some(kind) = known_non_candidate_kind(items, &item.base_record) {
            excluded_rows.push(ExcludedPhysicalRow {
                item,
                disposition: ExcludedPhysicalDisposition::KnownNonCandidate(kind),
            });
        } else {
            push_unresolved(
                &mut unresolved,
                UnresolvedItem {
                    source: Some(item.source.clone()),
                    base_record: item.base_record.clone(),
                    reason: "base record is absent from item database".into(),
                },
            );
            excluded_rows.push(ExcludedPhysicalRow {
                item,
                disposition: ExcludedPhysicalDisposition::UnknownOrMissingRecord,
            });
        }
    }
    if entries == 0 && unresolved.is_empty() {
        return Err(format!("{INVENTORY_SCHEMA} contains no exact items"));
    }
    let resolved_count = resolved.len();
    Ok(PhysicalPoolResolution {
        items: resolved,
        excluded_rows,
        entries,
        resolved: resolved_count,
        unresolved,
        source_fingerprints: snapshot.source_fingerprints,
    })
}

fn resolve_gdia_pool(
    value: &serde_json::Value,
    items: &ItemDb,
) -> Result<PhysicalPoolResolution, String> {
    let entries: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(entries) => entries.iter().collect(),
        serde_json::Value::Object(map) => map
            .get("items")
            .and_then(serde_json::Value::as_array)
            .map(|entries| entries.iter().collect())
            .ok_or_else(|| "--item-pool JSON must contain an \"items\" array".to_string())?,
        _ => return Err("--item-pool JSON must be an array or object".to_string()),
    };
    let total = entries.len();
    let source_db_sha256 = match value.get("source_db_sha256") {
        None => "legacy".to_string(),
        Some(value) => value
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "item-pool source_db_sha256 must be a non-empty string".to_string())?
            .to_string(),
    };
    let has_gdia_id = entries.iter().any(|entry| entry.get("gdia_id").is_some())
        || value
            .get("unresolved")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|rows| rows.iter().any(|row| row.get("gdia_id").is_some()));
    if has_gdia_id && source_db_sha256 == "legacy" {
        return Err(
            "item-pool rows with gdia_id require a non-empty source_db_sha256 fingerprint"
                .to_string(),
        );
    }
    let mut source_fingerprints = BTreeMap::new();
    if source_db_sha256 != "legacy" {
        source_fingerprints.insert("gdia".to_string(), source_db_sha256.clone());
    }
    if let Some(wal) = value.get("source_wal_sha256") {
        if !wal.is_null() {
            let wal_sha256 = wal
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "item-pool source_wal_sha256 must be a string or null".to_string()
                })?;
            source_fingerprints.insert("gdia-wal".to_string(), wal_sha256.to_string());
        }
    }
    let mut resolved = Vec::new();
    let mut excluded_rows = Vec::new();
    let mut unresolved = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        if !entry.is_object() {
            return Err(format!("item-pool row {index} must be an object"));
        }
        let base_record = optional_text(entry, index, "base_record")?;
        let record_path = optional_text(entry, index, "record_path")?;
        let base = if base_record.is_empty() {
            record_path
        } else {
            base_record
        };
        let gdia_id =
            match entry.get("gdia_id") {
                None => None,
                Some(value) => Some(value.as_i64().ok_or_else(|| {
                    format!("item-pool entry {index} gdia_id must be an integer")
                })?),
            };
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
        let physical = OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.clone(),
            prefix_record: optional_text(entry, index, "prefix_record")?,
            suffix_record: optional_text(entry, index, "suffix_record")?,
            modifier_record: optional_text(entry, index, "modifier_record")?,
            transmute_record: optional_text(entry, index, "transmute_record")?,
            component_record: optional_text(entry, index, "component_record")?,
            relic_completion_bonus_record: optional_text(
                entry,
                index,
                "relic_completion_bonus_record",
            )?,
            augment_record: optional_text(entry, index, "augment_record")?,
            ascended_affix_record: optional_text(entry, index, "ascended_affix_record")?,
            ascended_affix_2h_record: optional_text(entry, index, "ascended_affix_2h_record")?,
            item_seed: optional_u32(entry, index, &["item_seed", "seed"])?,
            component_seed: optional_u32(entry, index, &["component_seed", "relic_seed"])?,
            augment_seed: optional_u32(entry, index, &["augment_seed", "enchantment_seed"])?,
            seed_rerolls: optional_u32(entry, index, &["seed_rerolls"])?,
            affix_rerolls: optional_u32(entry, index, &["affix_rerolls"])?,
            stack_count: optional_u32(entry, index, &["stack_count"])?,
        };
        if base.is_empty() {
            push_unresolved(
                &mut unresolved,
                UnresolvedItem {
                    source: Some(physical.source.clone()),
                    base_record: String::new(),
                    reason: "entry has no base_record".into(),
                },
            );
            excluded_rows.push(ExcludedPhysicalRow {
                item: physical,
                disposition: ExcludedPhysicalDisposition::UnknownOrMissingRecord,
            });
        } else if items.by_path.contains_key(&base) {
            if items.is_player_usable(&base) {
                resolved.push(physical);
            } else {
                push_unresolved(
                    &mut unresolved,
                    UnresolvedItem {
                        source: Some(physical.source.clone()),
                        base_record: base,
                        reason: "base gear is not player-usable".into(),
                    },
                );
                excluded_rows.push(ExcludedPhysicalRow {
                    item: physical,
                    disposition: ExcludedPhysicalDisposition::BlockedPlayerGear,
                });
            }
        } else if let Some(kind) = known_non_candidate_kind(items, &base) {
            excluded_rows.push(ExcludedPhysicalRow {
                item: physical,
                disposition: ExcludedPhysicalDisposition::KnownNonCandidate(kind),
            });
        } else {
            push_unresolved(
                &mut unresolved,
                UnresolvedItem {
                    source: Some(physical.source.clone()),
                    base_record: base,
                    reason: "base record is absent from item database".into(),
                },
            );
            excluded_rows.push(ExcludedPhysicalRow {
                item: physical,
                disposition: ExcludedPhysicalDisposition::UnknownOrMissingRecord,
            });
        }
    }
    if let Some(raw_rows) = value.get("unresolved") {
        let rows = raw_rows
            .as_array()
            .ok_or_else(|| "item-pool unresolved must be an array".to_string())?;
        for (index, row) in rows.iter().enumerate() {
            if !row.is_object() {
                return Err(format!(
                    "item-pool unresolved row {index} must be an object"
                ));
            }
            let base = optional_text(row, index, "base_record")?;
            let id = match row.get("gdia_id") {
                None => None,
                Some(value) => Some(value.as_i64().ok_or_else(|| {
                    format!("item-pool unresolved row {index} field gdia_id must be an integer")
                })?),
            };
            let source = id.map(|gdia_id| InventorySource::Gdia {
                db_sha256: source_db_sha256.clone(),
                gdia_id,
            });
            unresolved.push(UnresolvedItem {
                source,
                base_record: base,
                reason: optional_text(row, index, "reason").map(|reason| {
                    if reason.is_empty() {
                        "unresolved pool row".into()
                    } else {
                        reason
                    }
                })?,
            });
        }
    }
    let resolved_count = resolved.len();
    if total == 0 && unresolved.is_empty() {
        return Err("item pool contains no exact items".to_string());
    }
    Ok(PhysicalPoolResolution {
        items: resolved,
        excluded_rows,
        entries: total,
        resolved: resolved_count,
        unresolved,
        source_fingerprints,
    })
}

fn optional_text(entry: &serde_json::Value, row: usize, field: &str) -> Result<String, String> {
    match entry.get(field) {
        None => Ok(String::new()),
        Some(value) => value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("item-pool row {row} field {field} must be a string")),
    }
}

fn optional_u32(entry: &serde_json::Value, row: usize, fields: &[&str]) -> Result<u32, String> {
    let mut selected = None;
    for field in fields {
        let Some(value) = entry.get(*field) else {
            continue;
        };
        let value = value.as_u64().ok_or_else(|| {
            format!("item-pool row {row} field {field} must be an unsigned integer")
        })?;
        let value = u32::try_from(value)
            .map_err(|_| format!("item-pool row {row} field {field} exceeds u32::MAX"))?;
        if selected.is_none() {
            selected = Some(value);
        }
    }
    Ok(selected.unwrap_or(0))
}

fn known_non_candidate_kind(items: &ItemDb, path: &str) -> Option<KnownNonGearKind> {
    items
        .known_non_gear_kind(path)
        .or_else(|| {
            items
                .augment_by_path
                .contains_key(path)
                .then_some(KnownNonGearKind::Augment)
        })
        .or_else(|| {
            items
                .component_by_path
                .contains_key(path)
                .then_some(KnownNonGearKind::Component)
        })
        .or_else(|| {
            items
                .affix_by_path
                .contains_key(path)
                .then_some(KnownNonGearKind::Affix)
        })
        .or_else(|| {
            items
                .relic_bonuses
                .iter()
                .any(|item| item.path == path)
                .then_some(KnownNonGearKind::RelicBonus)
        })
}

fn push_unresolved(unresolved: &mut Vec<UnresolvedItem>, item: UnresolvedItem) {
    if !unresolved.contains(&item) {
        unresolved.push(item);
    }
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

    fn owned(source: InventorySource, base: &str, seed: u32) -> OwnedItemInstance {
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: seed,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
        }
    }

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
            r#"{"source_db_sha256":"db","items":[{"gdia_id":7,"base_record":"records/items/missing.dbr"}]}"#,
            &db(),
        )
        .unwrap();
        assert!(pool.items.is_empty());
        assert_eq!(pool.unresolved.len(), 1);
        assert_eq!(
            pool.unresolved[0].source.as_ref().unwrap().instance_id(),
            "gdia:db:7"
        );
    }

    #[test]
    fn physical_pool_rejects_malformed_json() {
        assert!(resolve_physical_pool("not json", &db()).is_err());
    }

    #[test]
    fn typed_inventory_envelope_preserves_source_and_rolls() {
        let source = InventorySource::SharedTransfer {
            transfer_sha256: "transfer".into(),
            file_kind: "transfer.gst".into(),
            tab: 2,
            index: 3,
        };
        let snapshot = InventorySnapshot {
            source_fingerprints: [("transfer.gst".into(), "transfer".into())]
                .into_iter()
                .collect(),
            items: vec![owned(source.clone(), "records/items/a.dbr", 77)],
            unresolved: Vec::new(),
        };
        let pool = resolve_physical_pool(&snapshot.to_json().unwrap(), &db()).unwrap();
        assert_eq!(pool.items.len(), 1);
        assert_eq!(pool.items[0].source, source);
        assert_eq!(pool.items[0].item_seed, 77);
        assert_eq!(pool.source_fingerprints["transfer.gst"], "transfer");
    }

    #[test]
    fn typed_inventory_envelope_retains_unresolved_rows() {
        let snapshot = InventorySnapshot {
            unresolved: vec![UnresolvedItem {
                source: Some(InventorySource::Gdia {
                    db_sha256: "db".into(),
                    gdia_id: 9,
                }),
                base_record: "records/items/missing.dbr".into(),
                reason: "not found".into(),
            }],
            ..Default::default()
        };
        let pool = resolve_physical_pool(&snapshot.to_json().unwrap(), &db()).unwrap();
        assert!(pool.items.is_empty());
        assert_eq!(pool.unresolved.len(), 1);
        assert_eq!(pool.unresolved[0].reason, "not found");
    }

    #[test]
    fn typed_inventory_envelope_rejects_unknown_schema_and_empty_pool() {
        assert!(resolve_physical_pool(
            r#"{"schema":"gdmm-inventory-v9","source_fingerprints":{},"items":[],"unresolved":[]}"#,
            &db()
        )
        .is_err());
        assert!(resolve_physical_pool(
            r#"{"schema":"gdmm-inventory-v1","source_fingerprints":{},"items":[],"unresolved":[]}"#,
            &db()
        )
        .is_err());
    }

    #[test]
    fn physical_pool_snapshot_conversion_keeps_duplicate_gdia_rows() {
        let pool = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[
                {"gdia_id":1,"base_record":"records/items/a.dbr","item_seed":10},
                {"gdia_id":2,"base_record":"records/items/a.dbr","item_seed":20}
            ]}"#,
            &db(),
        )
        .unwrap();
        let snapshot = inventory_snapshot_from_physical_pool(pool);
        assert_eq!(snapshot.items.len(), 2);
        assert_ne!(snapshot.items[0].instance_id, snapshot.items[1].instance_id);
        assert_eq!(snapshot.items[0].base_record, snapshot.items[1].base_record);
    }

    #[test]
    fn physical_pool_classifies_and_round_trips_every_physical_row() {
        let mut items = db();
        items.known_non_gear_by_path.insert(
            "records/items/quest.dbr".into(),
            KnownNonGearKind::QuestItem,
        );
        items.not_player_usable.insert("records/items/b.dbr".into());
        let mut eligible = owned(
            InventorySource::SaveStash {
                save_sha256: "save".into(),
                tab: 0,
                index: 0,
            },
            "records/items/a.dbr",
            101,
        );
        eligible.prefix_record = "records/prefix.dbr".into();
        eligible.item_seed = 101;
        let non_candidate = owned(
            InventorySource::SaveStash {
                save_sha256: "save".into(),
                tab: 0,
                index: 1,
            },
            "records/items/quest.dbr",
            202,
        );
        let blocked = owned(
            InventorySource::SaveStash {
                save_sha256: "save".into(),
                tab: 0,
                index: 2,
            },
            "records/items/b.dbr",
            303,
        );
        let missing = owned(
            InventorySource::SaveStash {
                save_sha256: "save".into(),
                tab: 0,
                index: 3,
            },
            "records/items/stale.dbr",
            404,
        );
        let original = InventorySnapshot {
            source_fingerprints: [("player.gdc".into(), "save".into())].into_iter().collect(),
            items: vec![eligible, non_candidate, blocked, missing],
            unresolved: vec![UnresolvedItem {
                source: Some(InventorySource::Gdia {
                    db_sha256: "gdia".into(),
                    gdia_id: 77,
                }),
                base_record: "records/items/raw-unresolved.dbr".into(),
                reason: "source exporter had no physical row".into(),
            }],
        };

        let pool = resolve_physical_pool(&original.to_json().unwrap(), &items).unwrap();
        assert_eq!(pool.entries, 4);
        assert_eq!(pool.items.len(), 1);
        assert_eq!(pool.excluded_rows.len(), 3);
        assert_eq!(pool.unresolved.len(), 3); // external row + blocked + missing
        assert!(pool.excluded_rows.iter().any(|row| {
            row.item.base_record == "records/items/quest.dbr"
                && row.disposition
                    == ExcludedPhysicalDisposition::KnownNonCandidate(KnownNonGearKind::QuestItem)
        }));
        assert!(pool.excluded_rows.iter().any(|row| {
            row.item.base_record == "records/items/b.dbr"
                && row.disposition == ExcludedPhysicalDisposition::BlockedPlayerGear
        }));
        assert!(pool.excluded_rows.iter().any(|row| {
            row.item.base_record == "records/items/stale.dbr"
                && row.disposition == ExcludedPhysicalDisposition::UnknownOrMissingRecord
        }));

        let restored = pool.into_inventory_snapshot();
        assert_eq!(restored.source_fingerprints, original.source_fingerprints);
        assert_eq!(restored.items, original.items);
        assert_eq!(restored.unresolved.len(), 3);
        let resolved_again = resolve_physical_pool(&restored.to_json().unwrap(), &items).unwrap();
        assert_eq!(resolved_again.items.len(), 1);
        assert_eq!(resolved_again.excluded_rows.len(), 3);
        assert_eq!(resolved_again.unresolved.len(), 3); // no duplicate diagnostics
    }

    #[test]
    fn gdia_missing_row_retains_all_roll_fields_and_stays_blocking() {
        let pool = resolve_physical_pool(
            r#"{"source_db_sha256":"db","items":[{"gdia_id":7,"base_record":"records/items/missing.dbr","prefix_record":"records/prefix.dbr","component_record":"records/component.dbr","item_seed":77,"component_seed":88,"augment_seed":99,"seed_rerolls":2,"affix_rerolls":3,"stack_count":4}]}"#,
            &db(),
        )
        .unwrap();
        assert_eq!(pool.items.len(), 0);
        assert_eq!(pool.excluded_rows.len(), 1);
        assert_eq!(pool.unresolved.len(), 1);
        let row = pool.excluded_rows[0].item.clone();
        assert_eq!(row.instance_id, "gdia:db:7");
        assert_eq!(row.prefix_record, "records/prefix.dbr");
        assert_eq!(row.component_record, "records/component.dbr");
        assert_eq!(
            (row.item_seed, row.component_seed, row.augment_seed),
            (77, 88, 99)
        );
        assert_eq!(
            (row.seed_rerolls, row.affix_rerolls, row.stack_count),
            (2, 3, 4)
        );
        assert_eq!(pool.into_inventory_snapshot().items, vec![row]);
    }

    #[test]
    fn legacy_base_only_rows_are_not_exact_owned_items() {
        let pool = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","items":[{"record_path":"records/items/a.dbr"}]}"#,
            &db(),
        )
        .unwrap();
        let snapshot = pool.into_inventory_snapshot();
        assert_eq!(snapshot.items.len(), 1);
        assert!(!snapshot.items[0].is_exact_physical());
        assert!(snapshot.source_fingerprints.is_empty());
    }

    #[test]
    fn gdia_rows_require_a_source_fingerprint() {
        let error = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","items":[{"gdia_id":1,"base_record":"records/items/a.dbr"}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(error.contains("source_db_sha256"));
    }

    #[test]
    fn physical_pool_rejects_wrong_types_and_u32_overflow() {
        let wrong_text = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":1,"base_record":"records/items/a.dbr","prefix_record":4}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(wrong_text.contains("row 0") && wrong_text.contains("prefix_record"));
        let overflow = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":1,"base_record":"records/items/a.dbr","item_seed":4294967296}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(overflow.contains("row 0") && overflow.contains("item_seed"));
        let wrong_alias = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":1,"base_record":"records/items/a.dbr","item_seed":4,"seed":"bad"}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(wrong_alias.contains("row 0") && wrong_alias.contains("seed"));
    }

    #[test]
    fn physical_pool_rejects_wrong_typed_base_record() {
        let error = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":1,"base_record":false}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(error.contains("row 0") && error.contains("base_record"));
        let error = resolve_physical_pool(
            r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":1,"base_record":"records/items/a.dbr","record_path":false}]}"#,
            &db(),
        )
        .err()
        .unwrap();
        assert!(error.contains("row 0") && error.contains("record_path"));
    }
}
