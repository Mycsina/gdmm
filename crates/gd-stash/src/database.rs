use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::{
    identity::now_ms,
    item::{DESCRIPTOR_VERSION, ItemState, VaultItem},
    schema,
};

/// Owns the sole writable connection. Move this handle to a service thread
/// and send commands or immutable snapshots across that boundary.
pub struct Vault {
    pub(crate) connection: Connection,
    _writer_lock: File,
    pub(crate) vault_id: String,
    path: PathBuf,
}

pub(crate) const ITEM_FIELDS: &str =
    "v.item_id, v.revision, v.descriptor, v.content_hash, v.state, v.display_name,
     v.rarity, v.level_requirement, v.unresolved_reason, v.created_at, v.updated_at,
     v.descriptor_version";

impl Vault {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let absolute = std::path::absolute(path)?;
        let name = absolute.file_name().context("missing vault filename")?;
        let directory = absolute.parent().context("missing vault directory")?;
        fs::create_dir_all(directory)?;
        let path = directory.canonicalize()?.join(name);
        if let Ok(metadata) = path.symlink_metadata() {
            ensure!(metadata.is_file(), "vault must be a regular file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    metadata.nlink() == 1,
                    "vault must have a single filesystem link"
                );
            }
        }
        let lock_path = path.with_added_extension("service.lock");
        if let Ok(metadata) = lock_path.symlink_metadata() {
            ensure!(
                metadata.is_file(),
                "vault service lock must be a regular file"
            );
        }
        let writer_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        writer_lock.try_lock().map_err(|error| {
            anyhow::anyhow!("could not take exclusive vault writer ownership: {error}")
        })?;
        let mut connection = Connection::open(&path)?;
        connection.execute_batch(
            "PRAGMA busy_timeout = 2000;
             PRAGMA trusted_schema = OFF;
             PRAGMA foreign_keys = ON;",
        )?;
        schema::migrate(&mut connection)?;
        let mode: String =
            connection.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        ensure!(
            mode.eq_ignore_ascii_case("wal"),
            "vault could not enable WAL"
        );
        connection.pragma_update(None, "synchronous", "FULL")?;
        let vault_id = connection.query_row(
            "SELECT vault_id FROM service_meta WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        Ok(Self {
            connection,
            _writer_lock: writer_lock,
            vault_id,
            path,
        })
    }

    pub fn vault_id(&self) -> &str {
        &self.vault_id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn inventory_revision(&self) -> Result<u64> {
        inventory_revision(&self.connection)
    }

    pub fn get_item(&self, item_id: &str) -> Result<Option<VaultItem>> {
        get_item(&self.connection, item_id)
    }

    pub(crate) fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

pub(crate) fn read_item(row: &Row<'_>) -> rusqlite::Result<VaultItem> {
    let descriptor_version: u32 = row.get(11)?;
    if descriptor_version != DESCRIPTOR_VERSION {
        return Err(rusqlite::Error::FromSqlConversionFailure(
            11,
            rusqlite::types::Type::Integer,
            format!("unsupported physical descriptor version {descriptor_version}").into(),
        ));
    }
    let bytes: Vec<u8> = row.get(2)?;
    let descriptor = serde_json::from_slice(&bytes).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Blob, Box::new(error))
    })?;
    Ok(VaultItem {
        item_id: row.get(0)?,
        revision: row.get(1)?,
        descriptor,
        content_hash: row.get(3)?,
        state: row.get(4)?,
        display_name: row.get(5)?,
        rarity: row.get(6)?,
        level_requirement: row.get(7)?,
        unresolved_reason: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

pub(crate) fn get_item(connection: &Connection, item_id: &str) -> Result<Option<VaultItem>> {
    Ok(connection
        .query_row(
            &format!("SELECT {ITEM_FIELDS} FROM vault_item v WHERE v.item_id = ?1"),
            [item_id],
            read_item,
        )
        .optional()?)
}

pub(crate) fn insert_item(connection: &Connection, item: &VaultItem) -> Result<()> {
    let descriptor = &item.descriptor;
    connection.execute(
        "INSERT INTO vault_item (item_id, revision, base_record, hardcore, mod_name, quantity,
         descriptor_version, descriptor, content_hash, state, display_name, rarity,
         level_requirement, unresolved_reason, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            item.item_id,
            item.revision,
            descriptor.base_record.as_deref().unwrap_or_default(),
            descriptor.hardcore,
            descriptor.normalized_mod(),
            descriptor.stack_count,
            DESCRIPTOR_VERSION,
            serde_json::to_vec(descriptor)?,
            item.content_hash.as_slice(),
            item.state,
            item.display_name,
            item.rarity,
            item.level_requirement,
            item.unresolved_reason,
            item.created_at,
            item.updated_at
        ],
    )?;
    Ok(())
}

pub(crate) fn set_item_state(
    connection: &Connection,
    item_id: &str,
    state: ItemState,
    reason: Option<&str>,
    now: i64,
) -> Result<()> {
    let changed = connection.execute(
        "UPDATE vault_item SET state = ?1, unresolved_reason = ?2, revision = revision + 1,
         updated_at = ?3 WHERE item_id = ?4",
        params![state, reason, now, item_id],
    )?;
    ensure!(changed == 1, "missing physical item {item_id}");
    bump_inventory_revision(connection)
}

pub(crate) fn inventory_revision(connection: &Connection) -> Result<u64> {
    Ok(connection.query_row(
        "SELECT inventory_revision FROM service_meta WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) fn bump_inventory_revision(connection: &Connection) -> Result<()> {
    connection.execute(
        "UPDATE service_meta SET inventory_revision = inventory_revision + 1",
        [],
    )?;
    Ok(())
}

pub(crate) fn reconciliation(
    connection: &Connection,
    item_id: Option<&str>,
    op_id: Option<&str>,
    migration_id: Option<&str>,
    reason: &str,
    evidence: &[u8],
) -> Result<()> {
    connection.execute(
        "INSERT INTO reconciliation_case (item_id, op_id, migration_id, reason, evidence, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![item_id, op_id, migration_id, reason, evidence, now_ms()],
    )?;
    Ok(())
}
