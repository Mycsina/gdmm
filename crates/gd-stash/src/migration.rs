use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use gd_inventory::{
    Availability, GdiaSqliteReader, LegacyJournalClassification, classify_legacy_journal,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    database::{Vault, bump_inventory_revision, insert_item, reconciliation},
    identity::{allocated_id, hash, hex, migrated_id, now_ms},
    item::{ItemState, PhysicalDescriptor, VaultItem},
    protocol::canonical_json,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationReport {
    pub migration_id: String,
    pub source_id: String,
    pub source_manifest_hash: String,
    pub legacy_player_item_count: u64,
    pub imported_available: u64,
    pub imported_quarantined: u64,
    pub already_migrated: u64,
    pub legacy_replica_line_count: u64,
    pub imported_replica_lines: u64,
    pub retained_orphan_replica_lines: u64,
    pub legacy_queue_evidence_count: u64,
    pub hardcore_distribution: BTreeMap<String, u64>,
    pub mod_distribution: BTreeMap<String, u64>,
    pub valid_quantity_total: u64,
    pub journal_classification: String,
}

struct JournalEvidence {
    classification: LegacyJournalClassification,
    files: BTreeMap<String, Value>,
    affected_row: Option<i64>,
}

impl Vault {
    /// Migrate one immutable legacy generation. Close IAGD and the game and
    /// retain a copy of the original database and sidecars before calling.
    /// A generation already imported can be verified again without changing
    /// inventory revision or creating rows.
    pub fn migrate_gdia(
        &mut self,
        source_path: impl AsRef<Path>,
        source_id: &str,
        journal_directory: Option<&Path>,
    ) -> Result<MigrationReport> {
        let path = source_path.as_ref().canonicalize()?;
        ensure!(
            path != self.path(),
            "the vault cannot be its own legacy source"
        );
        let mut reader = GdiaSqliteReader::open(&path)?;
        let migration = reader.read_migration_snapshot(source_id)?;
        let snapshot = &migration.snapshot;
        let journal = read_journal(journal_directory, &mut reader, &snapshot.rows)?;
        ensure!(
            !snapshot.changed_during_read && reader.data_version()? == snapshot.data_version_after,
            "GDIA source changed during migration capture"
        );
        let manifest_body = json!({
            "inventory_hash": snapshot.inventory_hash,
            "presentation_hash": snapshot.presentation_hash,
            "schema_hash": snapshot.schema_hash,
            "schema_objects": migration.schema_objects,
            "deleted_cloud_ids": snapshot.deleted_cloud_ids,
            "player_raw_hash": hex(&hash(canonical_json(&serde_json::to_value(&migration.player_records)?)?)),
            "orphan_raw_hash": hex(&hash(canonical_json(&serde_json::to_value(&migration.orphan_replica_lines)?)?)),
            "related_raw_hash": hex(&hash(canonical_json(&serde_json::to_value(&migration.legacy_tables)?)?)),
            "journal_raw_hash": hex(&hash(canonical_json(&serde_json::to_value(&journal.files)?)?)),
            "journal_classification": format!("{:?}", journal.classification),
        });
        let manifest_hash = hex(&hash(canonical_json(&manifest_body)?));
        let manifest = json!({"sha256": manifest_hash, "source": manifest_body}).to_string();
        let now = now_ms();
        let tx = self.write()?;
        let prior: Option<(String, String)> = tx
            .query_row(
                "SELECT source_manifest_json, stats FROM migration_run
             WHERE source_id = ?1 AND status = 'complete'",
                [source_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((previous_manifest, stats)) = prior {
            ensure!(
                previous_manifest == manifest,
                "GDIA source generation {source_id:?} was already imported with a different manifest"
            );
            let mut report: MigrationReport = serde_json::from_str(&stats)?;
            verify_counts(&tx, &report)?;
            report.already_migrated = report.legacy_player_item_count;
            report.imported_available = 0;
            report.imported_quarantined = 0;
            tx.commit()?;
            return Ok(report);
        }

        let migration_id = allocated_id(&tx)?;
        tx.execute(
            "INSERT INTO migration_run (migration_id, source_id, source_path, source_manifest_json,
             status, started_at) VALUES (?1, ?2, ?3, ?4, 'running', ?5)",
            params![
                migration_id,
                source_id,
                path.to_string_lossy(),
                manifest,
                now
            ],
        )?;
        let mut report = MigrationReport {
            migration_id,
            source_id: source_id.into(),
            source_manifest_hash: manifest_hash,
            legacy_player_item_count: migration.player_records.len().try_into()?,
            imported_available: 0,
            imported_quarantined: 0,
            already_migrated: 0,
            legacy_replica_line_count: snapshot
                .rows
                .iter()
                .map(|row| row.replica_lines.len() as u64)
                .sum::<u64>()
                + migration.orphan_replica_lines.len() as u64,
            imported_replica_lines: 0,
            retained_orphan_replica_lines: migration.orphan_replica_lines.len().try_into()?,
            legacy_queue_evidence_count: journal.files.len().try_into()?,
            hardcore_distribution: BTreeMap::new(),
            mod_distribution: BTreeMap::new(),
            valid_quantity_total: 0,
            journal_classification: format!("{:?}", journal.classification),
        };
        let journal_reason = (journal.classification != LegacyJournalClassification::Clear)
            .then(|| format!("legacy transfer journal: {:?}", journal.classification));
        let mut matched_journal_row = false;
        for row in &snapshot.rows {
            let raw = &migration.player_records[&row.state.row_id];
            let descriptor = PhysicalDescriptor::from_gdia(row, raw);
            let mode = match descriptor.hardcore {
                Some(true) => "hardcore",
                Some(false) => "softcore",
                None => "unknown",
            };
            *report.hardcore_distribution.entry(mode.into()).or_default() += 1;
            *report
                .mod_distribution
                .entry(descriptor.normalized_mod())
                .or_default() += 1;
            report.valid_quantity_total += u64::from(descriptor.stack_count.unwrap_or_default());
            let affected = journal_reason.is_some()
                && journal.affected_row.is_none_or(|id| id == row.state.row_id);
            let row_reason = row.unresolved_reason.or_else(|| {
                (row.availability == Availability::UnsupportedStack)
                    .then_some("unsupported GDIA stack quantity")
            });
            let state = if row.availability == Availability::Available && !affected {
                report.imported_available += 1;
                ItemState::Available
            } else {
                report.imported_quarantined += 1;
                ItemState::Quarantined
            };
            let item_id = migrated_id(source_id, row.state.row_id, &row.incarnation);
            let mut item = VaultItem::new(item_id, descriptor, state, now)?;
            item.display_name = row.display_name().map(str::to_owned);
            item.rarity = row.rarity.clone();
            item.level_requirement = row.level_requirement;
            item.unresolved_reason =
                match (row_reason, journal_reason.as_deref().filter(|_| affected)) {
                    (Some(row), Some(journal)) => Some(format!("{row}; {journal}")),
                    (row, journal) => row.or(journal).map(str::to_owned),
                };
            insert_item(&tx, &item)?;
            let raw_record = serde_json::to_vec(&json!({
                "player_item": raw,
                "database_item_id": row.database_item_id,
                "database_name": row.database_name,
                "row_fingerprint": row.row_fingerprint,
                "presentation_hash": row.presentation_hash,
            }))?;
            tx.execute(
                "INSERT INTO item_origin VALUES (?1, ?2, ?3, ?4)",
                params![
                    item.item_id,
                    source_id,
                    format!("{}:{}", row.state.row_id, row.incarnation),
                    raw_record
                ],
            )?;
            let capture_id = allocated_id(&tx)?;
            tx.execute(
                "INSERT INTO replica_capture (capture_id, item_id, content_hash, source, captured_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![capture_id, item.item_id, item.content_hash.as_slice(), source_id, now],
            )?;
            let mut insert_line =
                tx.prepare_cached("INSERT INTO replica_line VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for (ordinal, line) in row.replica_lines.iter().enumerate() {
                report.imported_replica_lines += insert_line.execute(params![
                    capture_id,
                    ordinal,
                    line.replica_id,
                    line.line_id,
                    line.kind,
                    line.text
                ])? as u64;
            }
            if let Some(reason) = journal_reason.as_deref().filter(|_| affected) {
                matched_journal_row = true;
                reconciliation(
                    &tx,
                    Some(&item.item_id),
                    None,
                    Some(&report.migration_id),
                    reason,
                    raw_record.as_slice(),
                )?;
            }
        }
        let mut insert_evidence = tx.prepare_cached(
            "INSERT INTO legacy_evidence (migration_id, kind, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for line in &migration.orphan_replica_lines {
            insert_evidence.execute(params![
                report.migration_id,
                "orphan_replica_line",
                line.to_string(),
                now
            ])?;
        }
        for (table, records) in &migration.legacy_tables {
            for record in records {
                insert_evidence.execute(params![
                    report.migration_id,
                    table,
                    record.to_string(),
                    now
                ])?;
            }
        }
        for (name, value) in &journal.files {
            let evidence = json!({"relative_path": name, "raw": value});
            insert_evidence.execute(params![
                report.migration_id,
                "queue_file",
                evidence.to_string(),
                now
            ])?;
        }
        drop(insert_evidence);
        if let Some(reason) = &journal_reason {
            let evidence =
                serde_json::to_vec(&json!({"classification": report.journal_classification,
                "legacy_row_id": journal.affected_row}))?;
            if !matched_journal_row {
                reconciliation(
                    &tx,
                    None,
                    None,
                    Some(&report.migration_id),
                    reason,
                    &evidence,
                )?;
            }
        }
        verify_counts(&tx, &report)?;
        tx.execute(
            "UPDATE migration_run SET status = 'complete', completed_at = ?1, stats = ?2
             WHERE migration_id = ?3",
            params![
                now_ms(),
                serde_json::to_string(&report)?,
                report.migration_id
            ],
        )?;
        if report.legacy_player_item_count > 0 {
            bump_inventory_revision(&tx)?;
        }
        tx.commit()?;
        Ok(report)
    }
}

fn verify_counts(tx: &rusqlite::Connection, report: &MigrationReport) -> Result<()> {
    let origin_count: u64 = tx.query_row(
        "SELECT count(*) FROM item_origin WHERE source_id = ?1",
        [&report.source_id],
        |row| row.get(0),
    )?;
    let lines: u64 = tx.query_row(
        "SELECT count(*) FROM replica_line l JOIN replica_capture c USING (capture_id)
         JOIN item_origin o ON o.item_id = c.item_id AND o.source_id = c.source
         WHERE o.source_id = ?1",
        [&report.source_id],
        |row| row.get(0),
    )?;
    let evidence_count = |kind| {
        tx.query_row(
            "SELECT count(*) FROM legacy_evidence WHERE migration_id = ?1 AND kind = ?2",
            params![report.migration_id, kind],
            |row| row.get::<_, u64>(0),
        )
    };
    ensure!(
        report.legacy_player_item_count == origin_count
            && origin_count == report.imported_available + report.imported_quarantined,
        "migration physical count mismatch"
    );
    ensure!(
        lines == report.imported_replica_lines
            && evidence_count("orphan_replica_line")? == report.retained_orphan_replica_lines
            && lines + report.retained_orphan_replica_lines == report.legacy_replica_line_count,
        "migration replica count mismatch"
    );
    ensure!(
        evidence_count("queue_file")? == report.legacy_queue_evidence_count,
        "migration queue evidence count mismatch"
    );
    Ok(())
}

fn read_journal(
    directory: Option<&Path>,
    reader: &mut GdiaSqliteReader,
    rows: &[gd_inventory::sqlite::GdiaRow],
) -> Result<JournalEvidence> {
    let Some(directory) = directory else {
        return Ok(JournalEvidence {
            classification: LegacyJournalClassification::Clear,
            files: BTreeMap::new(),
            affected_row: None,
        });
    };
    let root = if directory.join("itemqueue").is_dir() {
        directory.join("itemqueue")
    } else {
        directory.to_owned()
    };
    let files = queue_files(&root)?;
    let affected_row = files
        .get("standalone-viewer-transfer.json")
        .and_then(|value| value.as_str())
        .and_then(|raw| serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).ok())
        .and_then(|value| value["ItemId"].as_i64())
        .filter(|value| *value > 0);
    // The strict observer is useful for identity checking when the selected
    // row is representable. Corrupt integers are already migration evidence.
    let can_check_row = affected_row.is_some_and(|id| {
        rows.iter()
            .find(|row| row.state.row_id == id)
            .is_none_or(|row| {
                row.unresolved_reason
                    .is_none_or(|reason| !reason.starts_with("out-of-range"))
            })
    });
    let classification = classify_legacy_journal(&root, can_check_row.then_some(reader))?;
    ensure!(
        queue_files(&root)? == files,
        "GDIA queue changed during migration capture"
    );
    Ok(JournalEvidence {
        classification,
        files,
        affected_row,
    })
}

fn queue_files(root: &Path) -> Result<BTreeMap<String, Value>> {
    let mut files = BTreeMap::new();
    let mut directories = vec![PathBuf::new()];
    while let Some(relative) = directories.pop() {
        let listing = match fs::read_dir(root.join(&relative)) {
            Ok(listing) => listing,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && relative.as_os_str().is_empty() =>
            {
                continue;
            }
            Err(error) => return Err(error).context("read legacy GDIA queue"),
        };
        for entry in listing {
            let entry = entry?;
            let kind = entry.file_type()?;
            let relative = relative.join(entry.file_name());
            let key = relative
                .to_str()
                .context("non-UTF-8 legacy queue path")?
                .to_owned();
            if kind.is_symlink() {
                files.insert(
                    key,
                    json!({"symlink": fs::read_link(entry.path())?.to_string_lossy()}),
                );
            } else if kind.is_dir() {
                directories.push(relative);
            } else if kind.is_file() {
                let bytes = fs::read(entry.path())?;
                let value = match String::from_utf8(bytes) {
                    Ok(text) => json!(text),
                    Err(error) => json!({"bytes": error.into_bytes()}),
                };
                files.insert(key, value);
            }
        }
    }
    Ok(files)
}
