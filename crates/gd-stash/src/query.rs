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
use rusqlite::{Connection, OpenFlags, params};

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
        Self::query_items_from(&self.connection, filter)
    }

    fn query_items_from(
        connection: &Connection,
        filter: &VaultFilter<'_>,
    ) -> Result<Vec<VaultItem>> {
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
        let mut statement = connection.prepare(&sql)?;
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
        Self::inventory_snapshot(&self.connection, self.vault_id(), db, hardcore, mod_name)
    }

    fn inventory_snapshot(
        connection: &Connection,
        vault_id: &str,
        db: &ItemDb,
        hardcore: Option<bool>,
        mod_name: Option<&str>,
    ) -> Result<InventorySnapshot> {
        let items = Self::query_items_from(
            connection,
            &VaultFilter {
                hardcore,
                mod_name,
                state: Some(ItemState::Available),
                ..Default::default()
            },
        )?;
        let mut snapshot = InventorySnapshot::default();
        snapshot.add_source("vault", vault_id);
        for item in items {
            let source = InventorySource::Vault {
                vault_id: vault_id.into(),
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

    /// Read available rows and their revision from one SQLite snapshot, while
    /// allowing the Vault service to retain its exclusive writer lease.
    pub fn read_inventory_snapshot(
        path: &Path,
        db: &ItemDb,
        hardcore: Option<bool>,
        mod_name: Option<&str>,
    ) -> Result<(InventorySnapshot, String, u64)> {
        let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("opening vault {}", path.display()))?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.pragma_update(None, "trusted_schema", false)?;
        let tx = connection.transaction()?;
        let vault_id: String = tx.query_row(
            "SELECT vault_id FROM service_meta WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        let revision = crate::database::inventory_revision(&tx)?;
        let mut snapshot = Self::inventory_snapshot(&tx, &vault_id, db, hardcore, mod_name)?;
        snapshot.add_source("vault_inventory_revision", revision.to_string());
        snapshot.add_source(
            "vault_scope",
            serde_json::to_string(&(
                hardcore,
                mod_name.map(|name| normalize_mod_label(Some(name)).to_ascii_lowercase()),
            ))?,
        );
        tx.commit()?;
        Ok((snapshot, vault_id, revision))
    }

    pub fn item_source(&self, item_id: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .connection
            .query_row(
                "SELECT source_id FROM item_origin WHERE item_id = ?1 ORDER BY source_id LIMIT 1",
                [item_id],
                |row| row.get(0),
            )
            .optional()?)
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
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .context("HOME/USERPROFILE is unset")
}

pub fn default_vault_path() -> Result<PathBuf> {
    if cfg!(target_os = "windows") {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(local).join("gdmm/inventory/vault.sqlite3"));
        }
        return Ok(home()?.join("AppData/Local/gdmm/inventory/vault.sqlite3"));
    }
    if cfg!(target_os = "macos") {
        return Ok(home()?.join("Library/Application Support/gdmm/inventory/vault.sqlite3"));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("gdmm/inventory/vault.sqlite3"));
    }
    Ok(home()?.join(".local/share/gdmm/inventory/vault.sqlite3"))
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
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        let local = PathBuf::from(local);
        for relative in [
            "EvilSoft/IAGD/data/userdata.db",
            "EvilSoft/IAGD/userdata.db",
        ] {
            add_if_file(&local.join(relative), &mut result)?;
        }
    }
    Ok(result.into_iter().collect())
}

/// Find the shared stash in Windows Steam/local saves, CrossOver, native macOS/Linux Steam,
/// and the Steam Proton prefix.
pub fn discover_game_transfer_stashes() -> Result<Vec<PathBuf>> {
    let home = home()?;
    let mut result: BTreeSet<_> = discover_crossover_transfer_stashes()?.into_iter().collect();
    let mut steam_roots = vec![
        home.join("Library/Application Support/Steam"),
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam"),
    ];
    for env_key in [
        "ProgramFiles(x86)",
        "ProgramFiles",
        "PROGRAMFILES(X86)",
        "PROGRAMFILES",
    ] {
        if let Some(dir) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            steam_roots.push(PathBuf::from(dir).join("Steam"));
        }
    }
    for fixed in [
        r"C:\Program Files (x86)\Steam",
        r"C:\Program Files\Steam",
        r"C:\Steam",
        r"D:\Steam",
        r"E:\Steam",
    ] {
        steam_roots.push(PathBuf::from(fixed));
    }
    for steam in steam_roots {
        for account in children(&steam.join("userdata"))? {
            collect_stashes(&account.join("219990/remote/save"), &mut result)?;
        }
        let proton = steam.join("steamapps/compatdata/219990/pfx/drive_c/users/steamuser");
        collect_stashes(
            &proton.join("Documents/My Games/Grim Dawn/save"),
            &mut result,
        )?;
    }
    for doc_root in [
        home.join("Documents/My Games/Grim Dawn/save"),
        home.join("OneDrive/Documents/My Games/Grim Dawn/save"),
    ] {
        collect_stashes(&doc_root, &mut result)?;
        for mod_dir in children(&doc_root.join("mods"))? {
            collect_stashes(&mod_dir, &mut result)?;
        }
    }
    result.retain(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("transfer.gst")
                    || name.eq_ignore_ascii_case("transfer.gsh")
            })
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PhysicalDescriptor,
        database::{insert_item, set_item_state},
    };

    #[test]
    fn read_only_inventory_tracks_available_scope_and_revision_under_writer_lease() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("vault.sqlite3");
        let vault = Vault::open(&path).unwrap();
        let base = "records/items/test/head.dbr";
        let mut db = ItemDb::default();
        db.by_path.insert(base.into(), 0);
        for (id, hardcore, mod_name) in [
            ("eligible", false, ""),
            ("hardcore", true, ""),
            ("modded", false, "example"),
        ] {
            let descriptor = PhysicalDescriptor {
                base_record: Some(base.into()),
                hardcore: Some(hardcore),
                mod_name: Some(mod_name.into()),
                item_seed: Some(41),
                field_availability: [
                    "ascendant_record",
                    "ascendant_2h_record",
                    "seed_rerolls",
                    "affix_rerolls",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                ..Default::default()
            };
            let item = VaultItem::new(id.into(), descriptor, ItemState::Available, 0).unwrap();
            insert_item(&vault.connection, &item).unwrap();
        }
        let (snapshot, id, revision) =
            Vault::read_inventory_snapshot(&path, &db, Some(false), Some("")).unwrap();
        assert_eq!(id, vault.vault_id());
        assert_eq!(revision, vault.inventory_revision().unwrap());
        assert_eq!(snapshot.items.len(), 1);
        assert!(
            matches!(&snapshot.items[0].source, InventorySource::Vault { item_id, .. } if item_id == "eligible")
        );
        assert_eq!(snapshot.items[0].item_seed, 41);

        set_item_state(&vault.connection, "eligible", ItemState::Reserved, None, 1).unwrap();
        let (changed, changed_id, changed_revision) =
            Vault::read_inventory_snapshot(&path, &db, Some(false), Some("")).unwrap();
        assert_eq!(changed_id, id);
        assert_eq!(changed_revision, revision + 1);
        assert!(changed.items.is_empty());
        assert_ne!(changed.source_fingerprints, snapshot.source_fingerprints);
    }
}
