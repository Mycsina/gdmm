use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, backup::Backup, types::ValueRef};
use sha2::{Digest, Sha256};

use crate::{
    database::Vault,
    identity::{allocated_id, hex},
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BackupReport {
    pub path: PathBuf,
    pub logical_hash: String,
}

impl Vault {
    pub fn logical_hash(&self) -> Result<String> {
        logical_hash(&self.connection)
    }

    /// Publish a verified complete SQLite snapshot to a new destination. A
    /// backup can be restored by opening the copied database as a vault.
    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<BackupReport> {
        let destination = std::path::absolute(destination)?;
        let parent = destination.parent().context("missing backup directory")?;
        fs::create_dir_all(parent)?;
        ensure!(
            matches!(destination.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "backup destination already exists or could not be inspected"
        );
        let staging = parent.join(format!(
            ".vault-backup-{}.tmp",
            allocated_id(&self.connection)?
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&staging)?;
        let result = (|| {
            let mut copy = Connection::open(&staging)?;
            {
                let backup = Backup::new(&self.connection, &mut copy)?;
                let mut retries = 0;
                loop {
                    use rusqlite::backup::StepResult;
                    match backup.step(256)? {
                        StepResult::Done => break,
                        StepResult::Busy | StepResult::Locked => {
                            retries += 1;
                            ensure!(retries <= 100, "SQLite online backup remained busy");
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        _ => retries = 0,
                    }
                }
            }
            copy.pragma_update(None, "journal_mode", "DELETE")?;
            let integrity: String =
                copy.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
            ensure!(
                integrity == "ok",
                "backup integrity check failed: {integrity}"
            );
            let violations: bool = copy.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )?;
            ensure!(!violations, "backup has foreign-key violations");
            let logical_hash = logical_hash(&copy)?;
            ensure!(
                logical_hash == self.logical_hash()?,
                "backup logical hash mismatch"
            );
            copy.close().map_err(|(_, error)| error)?;
            File::open(&staging)?.sync_all()?;
            fs::hard_link(&staging, &destination)?;
            #[cfg(unix)]
            File::open(parent)?.sync_all()?;
            Ok(BackupReport {
                path: destination.clone(),
                logical_hash,
            })
        })();
        let cleanup = fs::remove_file(staging);
        result.and_then(|report| {
            cleanup?;
            Ok(report)
        })
    }
}

fn logical_hash(connection: &Connection) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(b"gdmm.vault.logical.v1\0");
    let mut schema = connection.prepare(
        "SELECT type, name, coalesce(sql, '') FROM sqlite_schema
         WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
    )?;
    let mut objects = schema.query([])?;
    while let Some(object) = objects.next()? {
        let kind: String = object.get(0)?;
        let name: String = object.get(1)?;
        let sql: String = object.get(2)?;
        digest.update([0]);
        field(&mut digest, kind.as_bytes());
        field(&mut digest, name.as_bytes());
        field(&mut digest, sql.as_bytes());
        if kind != "table" {
            continue;
        }
        let quoted = name.replace('"', "\"\"");
        let mut statement =
            connection.prepare(&format!("SELECT * FROM \"{quoted}\" ORDER BY rowid"))?;
        let columns = statement.column_count();
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            digest.update([1]);
            for index in 0..columns {
                match row.get_ref(index)? {
                    ValueRef::Null => digest.update([2]),
                    ValueRef::Integer(value) => {
                        digest.update([3]);
                        digest.update(value.to_be_bytes());
                    }
                    ValueRef::Real(value) => {
                        digest.update([4]);
                        digest.update(value.to_bits().to_be_bytes());
                    }
                    ValueRef::Text(value) => {
                        digest.update([5]);
                        field(&mut digest, value);
                    }
                    ValueRef::Blob(value) => {
                        digest.update([6]);
                        field(&mut digest, value);
                    }
                }
            }
        }
    }
    Ok(hex(&digest.finalize()))
}

fn field(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value);
}
