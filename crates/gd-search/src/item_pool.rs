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
            item_seed: optional_seed_u32(entry, index, &["item_seed", "seed"])?,
            component_seed: optional_seed_u32(entry, index, &["component_seed", "relic_seed"])?,
            augment_seed: optional_seed_u32(entry, index, &["augment_seed", "enchantment_seed"])?,
            seed_rerolls: optional_u32(entry, index, &["seed_rerolls"])?,
            affix_rerolls: optional_u32(entry, index, &["affix_rerolls"])?,
            stack_count: optional_u32(entry, index, &["stack_count"])?,
            is_hardcore: optional_bool(entry, index, &["is_hardcore", "hardcore"])?,
            mod_name: optional_opt_text(entry, index, &["mod", "mod_name"])?,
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

fn optional_seed_u32(
    entry: &serde_json::Value,
    row: usize,
    fields: &[&str],
) -> Result<u32, String> {
    let mut selected = None;
    for field in fields {
        let Some(value) = entry.get(*field) else {
            continue;
        };
        let parsed = if let Some(u) = value.as_u64() {
            u32::try_from(u)
                .map_err(|_| format!("item-pool row {row} field {field} exceeds u32::MAX"))?
        } else if let Some(i) = value.as_i64() {
            i32::try_from(i).map(|signed| signed as u32).map_err(|_| {
                format!("item-pool row {row} field {field} out of 32-bit seed range")
            })?
        } else {
            return Err(format!(
                "item-pool row {row} field {field} must be an integer seed"
            ));
        };
        if selected.is_none() {
            selected = Some(parsed);
        }
    }
    Ok(selected.unwrap_or(0))
}

fn optional_bool(
    entry: &serde_json::Value,
    row: usize,
    fields: &[&str],
) -> Result<Option<bool>, String> {
    for field in fields {
        let Some(value) = entry.get(*field) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        if let Some(b) = value.as_bool() {
            return Ok(Some(b));
        }
        if let Some(n) = value.as_i64() {
            return match n {
                0 => Ok(Some(false)),
                1 => Ok(Some(true)),
                _ => Err(format!(
                    "item-pool row {row} field {field} must be boolean or 0/1"
                )),
            };
        }
        return Err(format!("item-pool row {row} field {field} must be boolean"));
    }
    Ok(None)
}

fn optional_opt_text(
    entry: &serde_json::Value,
    row: usize,
    fields: &[&str],
) -> Result<Option<String>, String> {
    for field in fields {
        let Some(value) = entry.get(*field) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        return value
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| format!("item-pool row {row} field {field} must be a string"));
    }
    Ok(None)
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
