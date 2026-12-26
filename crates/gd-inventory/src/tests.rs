use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    Availability, GdiaSqliteReader, LegacyJournalClassification as JournalClass,
    SchemaCompatibility, classify_legacy_journal, fingerprint,
    legacy_journal::classify_mapped_legacy_journal,
};

struct Fixture {
    dir: TempDir,
    path: PathBuf,
    writer: Connection,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("userdata #?.db");
        #[cfg(windows)]
        let path = dir.path().join("userdata #.db");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE PlayerItem (
                Id INTEGER PRIMARY KEY, baserecord TEXT, PrefixRecord TEXT, SuffixRecord TEXT,
                ModifierRecord TEXT, TransmuteRecord TEXT, Seed INTEGER, MateriaRecord TEXT,
                RelicCompletionBonusRecord NUMERIC, RelicSeed INTEGER, EnchantmentRecord TEXT,
                EnchantmentSeed INTEGER, MateriaCombines INTEGER, UNKNOWN INTEGER, StackCount INTEGER,
                RerollsUsed INTEGER, AffixRerollsUsed INTEGER, AscendantAffixNameRecord TEXT,
                AscendantAffix2hNameRecord TEXT, Mod TEXT, IsHardcore INTEGER, cloudid TEXT,
                cloud_hassync INTEGER, created_at INTEGER, Name TEXT, Rarity TEXT, PrefixRarity INTEGER,
                LevelRequirement REAL
             );
             CREATE TABLE DatabaseItem_v2 (id_databaseitem INTEGER PRIMARY KEY, baserecord TEXT UNIQUE, name TEXT);
             CREATE TABLE ReplicaItem2 (Id INTEGER PRIMARY KEY, playeritemid INTEGER);
             CREATE TABLE ReplicaItemRow (Id INTEGER PRIMARY KEY, replicaitemid INTEGER, Type INTEGER, Text TEXT);
             CREATE TABLE deletedplayeritem_v3 (id TEXT PRIMARY KEY);
             INSERT INTO DatabaseItem_v2 VALUES (1, 'records/ring.dbr', 'Ring');",
        ).unwrap();
        Self { dir, path, writer }
    }

    fn add(&self, id: i64) {
        self.writer.execute(
            "INSERT INTO PlayerItem (Id, baserecord, Seed, StackCount, IsHardcore, RelicSeed, EnchantmentSeed, RerollsUsed, AffixRerollsUsed)
             VALUES (?1, 'records/ring.dbr', -1, 1, 0, 0, 0, 0, 0)", [id],
        ).unwrap();
    }

    fn read_only(&self) -> GdiaSqliteReader {
        GdiaSqliteReader::open(&self.path).unwrap()
    }

    fn queue(&self) -> PathBuf {
        let root = self.dir.path().join("itemqueue");
        for directory in ["outgoing/sc", "deleted/sc", "ingoing"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        root
    }
}

#[test]
fn wal_commits_are_visible_and_uncommitted_rows_are_excluded() {
    let fixture = Fixture::new();
    fixture.add(1);
    let main_file = fs::read(&fixture.path).unwrap();
    let mut reader = fixture.read_only();
    assert_eq!(reader.schema().unwrap().journal_mode, "wal");
    fixture.writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    fixture.add(2);
    let snapshot = reader.read_snapshot("installation").unwrap();
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].state.row_id, 1);
    assert!(!snapshot.changed_during_read);
    fixture.writer.execute_batch("COMMIT").unwrap();
    let newer = reader.read_snapshot("installation").unwrap();
    assert_eq!(newer.rows.len(), 2);
    assert_ne!(snapshot.data_version_after, newer.data_version_before);
    assert_eq!(main_file, fs::read(&fixture.path).unwrap());

    // Closing a reader also must not checkpoint a committed WAL.
    let wal = fixture.path.with_file_name(format!(
        "{}-wal",
        fixture.path.file_name().unwrap().to_string_lossy()
    ));
    let wal_before = fs::read(&wal).unwrap();
    drop(reader);
    assert_eq!(fs::read(wal).unwrap(), wal_before);
    assert_eq!(fs::read(&fixture.path).unwrap(), main_file);
}

#[test]
fn concurrent_commit_is_detected_without_mixing_physical_and_replica_states() {
    let fixture = Fixture::new();
    fixture.add(1);
    fixture
        .writer
        .execute_batch(
            "INSERT INTO ReplicaItem2 VALUES (10, 1);
         INSERT INTO ReplicaItemRow VALUES (11, 10, 1, 'before');
         INSERT INTO deletedplayeritem_v3 VALUES ('old');",
        )
        .unwrap();
    let mut reader = fixture.read_only();
    let snapshot = reader
        .read_snapshot_with("installation", || {
            fixture
                .writer
                .execute_batch(
                    "BEGIN;
             DELETE FROM PlayerItem;
             UPDATE ReplicaItemRow SET Text = 'after';
             DELETE FROM deletedplayeritem_v3;
             INSERT INTO deletedplayeritem_v3 VALUES ('new');
             COMMIT;",
                )
                .unwrap();
        })
        .unwrap();
    assert!(snapshot.changed_during_read);
    assert_ne!(snapshot.data_version_before, snapshot.data_version_after);
    assert_eq!(
        snapshot.rows[0].replica_lines[0].text.as_deref(),
        Some("before")
    );
    assert_eq!(snapshot.deleted_cloud_ids, ["old"]);
    let latest = reader.read_snapshot("installation").unwrap();
    assert!(latest.rows.is_empty());
    assert_eq!(latest.deleted_cloud_ids, ["new"]);
    assert!(!latest.changed_during_read);
}

#[test]
fn missing_expansion_columns_are_distinct_from_stored_null_and_zero() {
    let fixture = Fixture::new();
    fixture.add(1);
    let mut reader = fixture.read_only();
    let current = reader.read_snapshot("installation").unwrap();
    let row = &current.rows[0];
    assert_eq!(
        current.schema.compatibility,
        SchemaCompatibility::Compatible
    );
    assert!(row.state.field_availability.affix_rerolls);
    assert_eq!(row.state.affix_rerolls, Some(0));

    fixture
        .writer
        .execute_batch("UPDATE PlayerItem SET AffixRerollsUsed = NULL;")
        .unwrap();
    let null = reader.read_snapshot("installation").unwrap();
    assert!(null.rows[0].state.field_availability.affix_rerolls);
    assert_eq!(null.rows[0].state.affix_rerolls, None);

    fixture
        .writer
        .execute_batch(
            "ALTER TABLE PlayerItem DROP COLUMN AffixRerollsUsed;
         ALTER TABLE PlayerItem DROP COLUMN AscendantAffix2hNameRecord;
         ALTER TABLE PlayerItem ADD COLUMN \"affixrerollsused), --\" INTEGER;",
        )
        .unwrap();
    let legacy = reader.read_snapshot("installation").unwrap();
    assert_eq!(
        legacy.schema.compatibility,
        SchemaCompatibility::CompatibleLegacy
    );
    assert!(legacy.rows[0].state.field_availability.ascendant);
    assert!(!legacy.rows[0].state.field_availability.ascendant_2h);
    assert!(!legacy.rows[0].state.field_availability.affix_rerolls);
    assert_eq!(legacy.rows[0].state.affix_rerolls, None);
    assert_ne!(legacy.rows[0].row_fingerprint, null.rows[0].row_fingerprint);
    assert_ne!(null.rows[0].row_fingerprint, row.row_fingerprint);
    assert_ne!(legacy.schema_hash, null.schema_hash);
    assert_eq!(legacy.to_inventory_snapshot().unresolved.len(), 1);
}

#[test]
fn reads_exact_seeds_nullable_completion_and_each_physical_copy() {
    let fixture = Fixture::new();
    for id in 1..=5 {
        fixture.add(id);
    }
    fixture
        .writer
        .execute_batch(
            "UPDATE PlayerItem SET IsHardcore = 1, Mod = '  Dawn of Masteries  ',
           RelicCompletionBonusRecord = 'records/bonus.dbr', StackCount = 3,
           RelicSeed = -2147483648, EnchantmentSeed = 4294967295 WHERE Id = 3;
         UPDATE PlayerItem SET baserecord = '' WHERE Id = 4;
         UPDATE PlayerItem SET baserecord = 'missing.dbr' WHERE Id = 5;
         INSERT INTO ReplicaItem2 VALUES (30, 3), (40, NULL);
         INSERT INTO ReplicaItemRow VALUES
           (32, 30, 2, 'second'), (31, 30, 1, 'first'), (41, 40, 1, 'buddy');",
        )
        .unwrap();
    let live = fixture.read_only().read_snapshot("installation").unwrap();
    assert_eq!(live.rows.len(), 5);
    assert_eq!(live.rows[0].state.item_seed, Some(u32::MAX));
    assert_eq!(live.rows[0].raw_seeds.item, Some(-1));
    assert_eq!(live.rows[0].state.completion_bonus, None);
    assert!(live.rows[0].replica_lines.is_empty());
    assert_ne!(live.rows[0].row_fingerprint, live.rows[1].row_fingerprint);
    let stack = &live.rows[2];
    assert_eq!(stack.availability, Availability::UnsupportedStack);
    assert_eq!(
        stack.state.mod_label.as_deref(),
        Some("  Dawn of Masteries  ")
    );
    assert_eq!(stack.state.component_seed, Some(1 << 31));
    assert_eq!(stack.state.augment_seed, Some(u32::MAX));
    assert_eq!(
        stack.state.completion_bonus.as_deref(),
        Some("records/bonus.dbr")
    );
    assert_eq!(
        stack
            .replica_lines
            .iter()
            .map(|line| line.line_id)
            .collect::<Vec<_>>(),
        [31, 32]
    );
    assert!(
        live.rows[3..]
            .iter()
            .all(|row| row.availability == Availability::Unresolved)
    );

    let model = live.to_inventory_snapshot();
    assert_eq!(model.source_fingerprints["gdia"], live.inventory_hash);
    assert_eq!(model.items.len(), 3);
    assert_eq!(model.unresolved.len(), 2);
    assert_ne!(model.items[0].instance_id, model.items[1].instance_id);
    assert_eq!(model.items[0].mod_name.as_deref(), Some(""));
    assert_eq!(model.items[2].is_hardcore, Some(true));
    assert_eq!(
        model.items[2].mod_name.as_deref(),
        Some("dawn of masteries")
    );
    assert_eq!(model.items[2].stack_count, 3);
    assert_eq!(model.items[2].component_seed, 1 << 31);
    assert_eq!(
        model.items[2].relic_completion_bonus_record,
        "records/bonus.dbr"
    );
}

#[test]
fn invalid_quantities_and_seeds_fail_closed_without_poisoning_the_reader() {
    let fixture = Fixture::new();
    fixture.add(1);
    let mut reader = fixture.read_only();
    for (column, bad, good) in [
        ("Seed", "-2147483649", "-1"),
        ("RelicSeed", "4294967296", "0"),
        ("EnchantmentSeed", "1.25", "0"),
        ("StackCount", "-1", "1"),
        ("AffixRerollsUsed", "-1", "0"),
        ("Id", "-1", "1"),
    ] {
        fixture
            .writer
            .execute_batch(&format!("UPDATE PlayerItem SET {column} = {bad}"))
            .unwrap();
        assert!(
            reader.read_snapshot("installation").is_err(),
            "{column} = {bad}"
        );
        fixture
            .writer
            .execute_batch(&format!("UPDATE PlayerItem SET {column} = {good}"))
            .unwrap();
        assert!(reader.read_snapshot("installation").is_ok());
    }
    fixture
        .writer
        .execute_batch("UPDATE PlayerItem SET StackCount = NULL;")
        .unwrap();
    assert_eq!(
        reader.read_snapshot("installation").unwrap().rows[0].availability,
        Availability::Unresolved
    );
    fixture
        .writer
        .execute_batch("UPDATE PlayerItem SET StackCount = 0;")
        .unwrap();
    assert_eq!(
        reader.read_snapshot("installation").unwrap().rows[0].availability,
        Availability::Unresolved
    );
}

#[test]
fn optional_tables_and_unsupported_schema_are_discovered_without_fabricating_data() {
    let fixture = Fixture::new();
    fixture.add(1);
    fixture.writer.execute_batch(
        "DROP TABLE DatabaseItem_v2;
         CREATE VIEW DatabaseItem_v2 AS SELECT 1 AS id_databaseitem, 'records/ring.dbr' AS baserecord, 'Fake' AS name;
         DROP TABLE ReplicaItemRow;
         DROP TABLE deletedplayeritem_v3;",
    ).unwrap();
    let mut reader = fixture.read_only();
    let snapshot = reader.read_snapshot("installation").unwrap();
    assert_eq!(
        snapshot.schema.compatibility,
        SchemaCompatibility::CompatibleLegacy
    );
    assert_eq!(snapshot.rows[0].availability, Availability::Unresolved);
    assert!(snapshot.deleted_cloud_ids.is_empty());
    fixture
        .writer
        .execute_batch("ALTER TABLE PlayerItem DROP COLUMN Seed")
        .unwrap();
    assert_eq!(
        reader.schema().unwrap().compatibility,
        SchemaCompatibility::UnsupportedSchema
    );
    assert!(
        reader
            .read_snapshot("installation")
            .unwrap_err()
            .to_string()
            .contains("seed")
    );
}

#[test]
fn presentation_changes_do_not_change_transfer_identity_and_observed_id_reuse_does() {
    let fixture = Fixture::new();
    fixture.add(1);
    let mut reader = fixture.read_only();
    let initial = reader.read_snapshot("installation").unwrap();
    fixture
        .writer
        .execute_batch(
            "UPDATE PlayerItem SET Name = 'Localized', cloud_hassync = 1, Seed = 4294967295;
         INSERT INTO ReplicaItem2 VALUES (2, 1);
         INSERT INTO ReplicaItemRow VALUES (3, 2, 1, 'late');",
        )
        .unwrap();
    let updated = reader.read_snapshot("installation").unwrap();
    assert_eq!(initial.inventory_hash, updated.inventory_hash);
    assert_ne!(initial.presentation_hash, updated.presentation_hash);
    assert_eq!(updated.rows[0].display_name(), Some("Localized"));
    let mut state = updated.rows[0].state.clone();
    state.prefix = Some(String::new());
    assert_ne!(
        fingerprint::row_fingerprint("installation", &updated.rows[0].incarnation, &state),
        updated.rows[0].row_fingerprint,
    );

    fixture
        .writer
        .execute_batch("DELETE FROM PlayerItem")
        .unwrap();
    assert!(
        reader
            .read_snapshot("installation")
            .unwrap()
            .rows
            .is_empty()
    );
    fixture.add(1);
    let reused = reader.read_snapshot("installation").unwrap();
    assert_ne!(reused.rows[0].incarnation, initial.rows[0].incarnation);
    assert_ne!(reused.inventory_hash, initial.inventory_hash);
}

#[test]
fn read_only_reader_does_not_create_a_database_or_missing_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.db");
    assert!(GdiaSqliteReader::open(&missing).is_err());
    assert!(!missing.exists());

    let fixture = Fixture::new();
    let path = fixture.path.clone();
    drop(fixture.writer);
    let size = fs::read_dir(fixture.dir.path()).unwrap().count();
    let mut reader = GdiaSqliteReader::open(&path).unwrap();
    // The bundled SQLite needs its WAL sidecars in this case.
    assert!(reader.read_snapshot("installation").is_err());
    drop(reader);
    assert_eq!(fs::read_dir(fixture.dir.path()).unwrap().count(), size);

    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode = DELETE")
        .unwrap();
    drop(writer);
    let mut reader = GdiaSqliteReader::open(&path).unwrap();
    assert!(
        reader
            .read_snapshot("installation")
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(fs::read_dir(fixture.dir.path()).unwrap().count(), size);
}

#[test]
fn checkpoint_does_not_change_fingerprints_and_source_generations_cannot_mix() {
    let fixture = Fixture::new();
    fixture.add(1);
    let mut reader = fixture.read_only();
    let first = reader.read_snapshot("installation").unwrap();
    fixture
        .writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            assert_eq!(row.get::<_, i64>(0)?, 0);
            Ok(())
        })
        .unwrap();
    let second = reader.read_snapshot("installation").unwrap();
    assert_eq!(first.inventory_hash, second.inventory_hash);
    assert_eq!(first.presentation_hash, second.presentation_hash);
    assert_eq!(first.schema_hash, second.schema_hash);
    assert_eq!(
        first.rows[0].instance_id("installation"),
        second.rows[0].instance_id("installation")
    );
    assert!(reader.read_snapshot("different-generation").is_err());
}

#[cfg(unix)]
#[test]
fn reader_detects_database_replacement_at_the_same_path() {
    let fixture = Fixture::new();
    fixture.add(1);
    let mut reader = fixture.read_only();
    reader.read_snapshot("installation").unwrap();
    let replacement = fixture.dir.path().join("replacement.db");
    Connection::open(&replacement)
        .unwrap()
        .execute_batch("CREATE TABLE unrelated (id INTEGER)")
        .unwrap();
    fs::rename(replacement, &fixture.path).unwrap();
    assert!(
        reader
            .read_snapshot("installation")
            .unwrap_err()
            .to_string()
            .contains("replaced")
    );
}

const LEGACY_CSV: &str = ";0;records/ring.dbr;;;-1;0;;;;0;;0;;;;0";

fn journal(root: &Path) -> Value {
    json!({
        "ItemId": 1,
        "Fingerprint": LEGACY_CSV,
        "QueuePath": root.join("outgoing/sc/item.csv"),
        "PublishedUtc": "2026-12-26T14:00:00Z",
        "State": 0,
        "AcknowledgementPath": null,
        "DeletedBefore": [root.join("deleted/sc/old.csv")]
    })
}

fn write_journal(root: &Path, journal: &Value) {
    fs::write(
        root.join("standalone-viewer-transfer.json"),
        journal.to_string(),
    )
    .unwrap();
}

#[test]
fn classifies_pending_queue_evidence_and_does_not_remove_it() {
    let fixture = Fixture::new();
    let root = fixture.queue();
    let classify = || classify_legacy_journal(&root, None).unwrap();
    assert_eq!(classify(), JournalClass::Clear);
    let temp_journal = root.join("standalone-viewer-transfer.json.tmp-interrupted");
    fs::write(&temp_journal, "{").unwrap();
    assert_eq!(classify(), JournalClass::InvalidJournal);
    fs::remove_file(temp_journal).unwrap();

    write_journal(&root, &journal(&root));
    fs::write(root.join("deleted/sc/old.csv"), LEGACY_CSV).unwrap();
    assert_eq!(classify(), JournalClass::PendingUnknown);
    let outgoing = root.join("outgoing/sc/item.csv");
    fs::write(&outgoing, format!("\u{feff}{LEGACY_CSV}\r\n")).unwrap();
    assert_eq!(classify(), JournalClass::PendingQueued);
    assert!(outgoing.exists());
    fs::remove_file(outgoing).unwrap();
    let returned = root.join("ingoing/returned.csv");
    fs::write(&returned, LEGACY_CSV).unwrap();
    assert_eq!(classify(), JournalClass::PendingReturned);
    fs::remove_file(returned).unwrap();
    fs::write(root.join("deleted/sc/new.csv"), LEGACY_CSV).unwrap();
    assert_eq!(classify(), JournalClass::PendingDeliveryObserved);
    fs::write(root.join("deleted/sc/another.csv"), LEGACY_CSV).unwrap();
    assert_eq!(classify(), JournalClass::PendingAmbiguous);
    assert!(root.join("standalone-viewer-transfer.json").exists());
    assert_eq!(fs::read_dir(root.join("deleted/sc")).unwrap().count(), 3);
}

#[test]
fn verifies_acknowledged_row_with_the_legacy_signed_csv_and_keeps_database_intact() {
    let fixture = Fixture::new();
    fixture.add(1);
    let root = fixture.queue();
    let mut journal = journal(&root);
    journal["State"] = json!(1);
    journal["AcknowledgementPath"] = json!(root.join("deleted/sc/ack.csv"));
    write_journal(&root, &journal);
    let mut reader = fixture.read_only();
    let classify =
        |reader: &mut GdiaSqliteReader| classify_legacy_journal(&root, Some(reader)).unwrap();
    assert_eq!(
        classify(&mut reader),
        JournalClass::AcknowledgedCleanupOutstanding
    );
    assert_eq!(reader.read_snapshot("installation").unwrap().rows.len(), 1);
    fixture
        .writer
        .execute_batch("UPDATE PlayerItem SET Seed = 123")
        .unwrap();
    assert_eq!(classify(&mut reader), JournalClass::IdentityConflict);
    fixture
        .writer
        .execute_batch("DELETE FROM PlayerItem")
        .unwrap();
    assert_eq!(classify(&mut reader), JournalClass::AcknowledgedRowAbsent);
    assert_eq!(
        fs::read_to_string(root.join("standalone-viewer-transfer.json")).unwrap(),
        journal.to_string()
    );
}

#[test]
fn validates_journal_paths_before_reading_any_evidence() {
    let fixture = Fixture::new();
    let root = fixture.queue();
    let classify = || classify_legacy_journal(&root, None).unwrap();
    let mut journal = journal(&root);
    journal["State"] = json!(2);
    write_journal(&root, &journal);
    assert_eq!(classify(), JournalClass::InvalidJournal);
    journal["State"] = json!(0);
    journal["PublishedUtc"] = json!("2026-02-29T14:00:00Z");
    write_journal(&root, &journal);
    assert_eq!(classify(), JournalClass::InvalidJournal);
    journal["PublishedUtc"] = json!("2026-12-26T14:00:00.1234567Z");
    journal["QueuePath"] = json!(root.join("outgoing/../deleted/sc/old.csv"));
    write_journal(&root, &journal);
    assert_eq!(classify(), JournalClass::InvalidJournal);
    journal["QueuePath"] = json!(r"C:\EvilSoft\IAGD\itemqueue\outgoing\sc\item.csv");
    journal["DeletedBefore"] = json!([r"C:\EvilSoft\IAGD\itemqueue\deleted\sc\old.csv"]);
    write_journal(&root, &journal);
    fs::write(root.join("outgoing/sc/item.csv"), LEGACY_CSV).unwrap();
    assert_eq!(classify(), JournalClass::InvalidJournal);
    assert_eq!(
        classify_mapped_legacy_journal(&root, r"c:\evilsoft\iagd\itemqueue", None).unwrap(),
        JournalClass::PendingQueued,
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = fixture.dir.path().join("outside.csv");
        fs::write(&outside, LEGACY_CSV).unwrap();
        let path = root.join("outgoing/sc/link.csv");
        symlink(outside, &path).unwrap();
        journal["QueuePath"] = json!(path);
        journal["DeletedBefore"] = json!([]);
        write_journal(&root, &journal);
        assert_eq!(classify(), JournalClass::InvalidJournal);
    }
}
