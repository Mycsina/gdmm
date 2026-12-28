use anyhow::{Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::identity::allocated_id;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_vault.sql"),
    include_str!("../migrations/0002_operations.sql"),
    include_str!("../migrations/0003_offline_transfer.sql"),
];

pub(crate) fn migrate(connection: &mut Connection) -> Result<()> {
    let version: usize = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version <= MIGRATIONS.len(),
        "vault schema is newer than this service"
    );
    if version == 0 {
        let existing: u64 = connection.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )?;
        ensure!(existing == 0, "existing SQLite file is not a stash vault");
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        tx.execute_batch(sql)?;
        let next = index + 1;
        if index == 0 {
            tx.execute(
                "INSERT INTO service_meta VALUES (1, ?1, ?2, 0)",
                params![allocated_id(&tx)?, next],
            )?;
        } else {
            tx.execute("UPDATE service_meta SET schema_version = ?1", [next])?;
        }
        tx.pragma_update(None, "user_version", next)?;
    }
    let recorded: usize = tx.query_row(
        "SELECT schema_version FROM service_meta WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        recorded == MIGRATIONS.len(),
        "vault schema version disagrees with vault metadata"
    );
    tx.commit()?;
    Ok(())
}
