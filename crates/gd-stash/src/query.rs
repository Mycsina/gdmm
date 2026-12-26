use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use gd_model::{
    inventory::{InventorySnapshot, InventorySource, UnresolvedItem, normalize_mod_label},
    items::{ItemDb, Slot, item_fills_slot},
};
use rusqlite::params;

use crate::{
    database::{ITEM_FIELDS, Vault, read_item},
    item::{ItemState, VaultItem},
};

#[derive(Default)]
pub struct VaultFilter<'a> {
    pub text: Option<&'a str>,
    pub hardcore: Option<bool>,
    pub mod_name: Option<&'a str>,
    pub state: Option<ItemState>,
    pub base_record: Option<&'a str>,
    pub slot: Option<Slot>,
    /// Required for slot filtering. The model remains the authority for slots.
    pub item_db: Option<&'a ItemDb>,
    pub limit: Option<u32>,
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultSummary {
    pub total_items: u64,
    pub available: u64,
    pub quarantined: u64,
    pub softcore: u64,
    pub hardcore: u64,
    pub mods: BTreeMap<String, u64>,
    pub active_transfers: u64,
    pub unresolved_reconciliations: u64,
    pub inventory_revision: u64,
}

impl Vault {
    pub fn query_items(&self, filter: &VaultFilter<'_>) -> Result<Vec<VaultItem>> {
        let mut predicates = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(mode) = filter.hardcore {
            predicates.push("v.hardcore = ?");
            values.push(i64::from(mode).into());
        }
        if let Some(mod_name) = filter.mod_name {
            predicates.push("v.mod_name = ?");
            values.push(
                normalize_mod_label(Some(mod_name))
                    .to_ascii_lowercase()
                    .into(),
            );
        }
        if let Some(state) = filter.state {
            predicates.push("v.state = ?");
            values.push(state.as_str().to_owned().into());
        }
        if let Some(base) = filter.base_record {
            predicates.push("v.base_record = ?");
            values.push(base.to_owned().into());
        }
        if let Some(slot) = filter.slot {
            let db = filter
                .item_db
                .context("slot filter requires the game item database")?;
            let compatible: Vec<_> = db
                .by_path
                .iter()
                .filter_map(|(path, index)| {
                    db.items
                        .get(*index as usize)
                        .filter(|item| item_fills_slot(item, slot))
                        .map(|_| path)
                })
                .collect();
            predicates.push("v.base_record IN (SELECT value FROM json_each(?))");
            values.push(serde_json::to_string(&compatible)?.into());
        }
        if let Some(text) = filter.text.map(str::trim).filter(|text| !text.is_empty()) {
            predicates.push(
                "(instr(lower(v.base_record), ?1) > 0 OR instr(lower(v.display_name), ?1) > 0
                 OR instr(lower(json_extract(CAST(v.descriptor AS TEXT), '$.prefix_record')), ?1) > 0
                 OR instr(lower(json_extract(CAST(v.descriptor AS TEXT), '$.suffix_record')), ?1) > 0
                 OR EXISTS (SELECT 1 FROM replica_capture c JOIN replica_line l USING (capture_id)
                   WHERE c.item_id = v.item_id AND instr(lower(l.raw_text), ?1) > 0))"
            );
            // ?1 binds search once while the remaining predicates use their
            // parameters in order of appearance.
            predicates.rotate_right(1);
            values.insert(0, text.to_ascii_lowercase().into());
        }
        let predicate = if predicates.is_empty() {
            "1".into()
        } else {
            predicates.join(" AND ")
        };
        values.push(filter.limit.map_or(-1, i64::from).into());
        values.push(i64::from(filter.offset).into());
        let sql = format!(
            "SELECT {ITEM_FIELDS} FROM vault_item v WHERE {predicate}
                           ORDER BY v.item_id LIMIT ? OFFSET ?"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(values), read_item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn summary(&self) -> Result<VaultSummary> {
        let (total_items, available, quarantined, softcore, hardcore) = self.connection.query_row(
            "SELECT count(*), count(*) FILTER (WHERE state = 'available'),
             count(*) FILTER (WHERE state = 'quarantined'), count(*) FILTER (WHERE hardcore = 0),
             count(*) FILTER (WHERE hardcore = 1) FROM vault_item",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
        let mut statement = self.connection.prepare(
            "SELECT mod_name, count(*) FROM vault_item WHERE mod_name IS NOT NULL GROUP BY mod_name",
        )?;
        let mods = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(VaultSummary {
            total_items,
            available,
            quarantined,
            softcore,
            hardcore,
            mods,
            active_transfers: self.connection.query_row(
                "SELECT count(*) FROM transfer_op WHERE terminal = 0",
                [],
                |row| row.get(0),
            )?,
            unresolved_reconciliations: self.connection.query_row(
                "SELECT count(*) FROM reconciliation_case WHERE resolved_at IS NULL",
                [],
                |row| row.get(0),
            )?,
            inventory_revision: self.inventory_revision()?,
        })
    }

    pub fn to_inventory_snapshot(
        &self,
        db: &ItemDb,
        hardcore: Option<bool>,
        mod_name: Option<&str>,
    ) -> Result<InventorySnapshot> {
        let items = self.query_items(&VaultFilter {
            hardcore,
            mod_name,
            state: Some(ItemState::Available),
            ..Default::default()
        })?;
        let mut snapshot = InventorySnapshot::default();
        snapshot.add_source("vault", self.vault_id());
        for item in items {
            let source = InventorySource::Vault {
                vault_id: self.vault_id().into(),
                item_id: item.item_id,
            };
            let base = item.descriptor.base_record.as_deref().unwrap_or_default();
            let reason = item.descriptor.missing_roll_fields().or_else(|| {
                (!db.by_path.contains_key(base) && db.known_non_gear_kind(base).is_none())
                    .then_some("base record is absent from item database")
            });
            if let Some(reason) = reason {
                snapshot.add_unresolved(UnresolvedItem {
                    source: Some(source),
                    base_record: base.into(),
                    reason: reason.into(),
                });
            } else {
                snapshot.add_item(item.descriptor.owned(source));
            }
        }
        Ok(snapshot)
    }

    /// Retained legacy tooltip lines, in source order.
    pub fn replica_lines(&self, item_id: &str) -> Result<Vec<(Option<i64>, Option<String>)>> {
        let mut statement = self.connection.prepare(
            "SELECT l.text_class, l.raw_text FROM replica_capture c JOIN replica_line l USING (capture_id)
             WHERE c.item_id = ?1 ORDER BY c.captured_at, c.capture_id, l.ordinal",
        )?;
        let lines = statement.query_map(params![item_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(lines.collect::<rusqlite::Result<_>>()?)
    }
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is unset")
}

pub fn default_vault_path() -> Result<PathBuf> {
    Ok(home()?.join("Library/Application Support/gdmm/inventory/vault.sqlite3"))
}

fn crossover_drives() -> Result<Vec<PathBuf>> {
    let bottles = home()?.join("Library/Application Support/CrossOver/Bottles");
    Ok(children(&bottles)?
        .into_iter()
        .map(|bottle| bottle.join("drive_c"))
        .collect())
}

pub fn discover_crossover_gdia_db() -> Result<Vec<PathBuf>> {
    let mut result = BTreeSet::new();
    for drive in crossover_drives()? {
        for user in children(&drive.join("users"))? {
            for location in ["AppData/Local", "Local Settings/Application Data"] {
                for relative in [
                    "EvilSoft/IAGD/data/userdata.db",
                    "EvilSoft/IAGD/userdata.db",
                ] {
                    add_if_file(&user.join(location).join(relative), &mut result)?;
                }
            }
        }
    }
    Ok(result.into_iter().collect())
}

pub fn discover_crossover_transfer_stashes() -> Result<Vec<PathBuf>> {
    let mut result = BTreeSet::new();
    for drive in crossover_drives()? {
        for user in children(&drive.join("users"))? {
            for documents in ["Documents", "My Documents"] {
                let save = user.join(documents).join("My Games/Grim Dawn/save");
                collect_stashes(&save, &mut result)?;
                for mod_dir in children(&save.join("mods"))? {
                    collect_stashes(&mod_dir, &mut result)?;
                }
            }
        }
        let steam = drive.join("Program Files (x86)/Steam/userdata");
        for account in children(&steam)? {
            collect_stashes(&account.join("219990/remote/save"), &mut result)?;
        }
    }
    Ok(result.into_iter().collect())
}

fn children(root: &Path) -> Result<Vec<PathBuf>> {
    let listing = match fs::read_dir(root) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut children = Vec::new();
    for entry in listing {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            children.push(entry.path());
        }
    }
    Ok(children)
}

fn add_if_file(path: &Path, result: &mut BTreeSet<PathBuf>) -> Result<()> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            result.insert(path.canonicalize()?);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn collect_stashes(root: &Path, result: &mut BTreeSet<PathBuf>) -> Result<()> {
    ensure!(root.is_absolute(), "CrossOver save path must be absolute");
    for extension in ["gst", "gsh", "bst", "bsh", "cst", "csh", "dst", "dsh"] {
        add_if_file(&root.join(format!("transfer.{extension}")), result)?;
    }
    Ok(())
}
