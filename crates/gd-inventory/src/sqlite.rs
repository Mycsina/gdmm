//! Persistent, read-only observer of a single GDIA database lineage.

use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, Metadata},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use gd_model::inventory::{
    InventorySnapshot, InventorySource, OwnedItemInstance, UnresolvedItem, normalize_mod_label,
};
use rusqlite::{
    Connection, OptionalExtension, Row, TransactionBehavior,
    types::{Type, ValueRef},
};

use crate::{
    fingerprint::{self, normalize_seed},
    read_only_vfs,
    schema::{FieldAvailability, GdiaSchema, SchemaCompatibility},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    UnsupportedStack,
    Unresolved,
}

impl Availability {
    pub(crate) fn fingerprint_tag(self) -> u8 {
        match self {
            Self::Available => 0,
            Self::UnsupportedStack => 1,
            Self::Unresolved => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStrength {
    Observed,
}

/// Nullable transfer fields from the physical row. The three seeds here have
/// canonical u32 representations. Their original INTEGERs are kept on GdiaRow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdiaRowState {
    pub row_id: i64,
    pub cloud_id: Option<String>,
    pub created_at: Option<i64>,
    pub is_hardcore: Option<bool>,
    pub mod_label: Option<String>,
    pub base: Option<String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub modifier: Option<String>,
    pub transmute: Option<String>,
    pub item_seed: Option<u32>,
    pub component: Option<String>,
    pub completion_bonus: Option<String>,
    pub component_seed: Option<u32>,
    pub augment: Option<String>,
    pub augment_seed: Option<u32>,
    pub materia_combines: Option<i64>,
    pub unknown: Option<i64>,
    pub stack_count: Option<u32>,
    pub ascendant: Option<String>,
    pub ascendant_2h: Option<String>,
    pub seed_rerolls: Option<u32>,
    pub affix_rerolls: Option<u32>,
    pub field_availability: FieldAvailability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSeeds {
    pub item: Option<i64>,
    pub component: Option<i64>,
    pub augment: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaLine {
    pub replica_id: i64,
    pub line_id: i64,
    pub kind: Option<i64>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GdiaRow {
    pub state: GdiaRowState,
    pub raw_seeds: RawSeeds,
    pub raw_is_hardcore: Option<i64>,
    pub normalized_mod: String,
    pub database_item_id: Option<i64>,
    pub name: Option<String>,
    pub database_name: Option<String>,
    pub rarity: Option<String>,
    pub prefix_rarity: Option<i64>,
    pub level_requirement: Option<f64>,
    pub cloud_has_sync: Option<i64>,
    pub replica_lines: Vec<ReplicaLine>,
    pub availability: Availability,
    pub unresolved_reason: Option<&'static str>,
    pub incarnation: String,
    pub identity_strength: IdentityStrength,
    pub row_fingerprint: String,
    pub presentation_hash: String,
}

impl GdiaRow {
    /// An observed live identity, scoped to the caller's source generation.
    pub fn instance_id(&self, source_id: &str) -> String {
        format!(
            "gdia:{source_id}:{}:{}",
            self.state.row_id, self.incarnation
        )
    }

    pub fn display_name(&self) -> Option<&str> {
        self.name
            .as_deref()
            .filter(|name| !name.is_empty())
            .or(self.database_name.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GdiaLiveSnapshot {
    /// Caller-assigned identity for this database generation. Supply a new ID
    /// after a backup restore, bottle switch, or database replacement.
    pub source_id: String,
    pub snapshot_revision: u64,
    pub captured_at: SystemTime,
    pub schema: GdiaSchema,
    pub rows: Vec<GdiaRow>,
    pub deleted_cloud_ids: Vec<String>,
    pub data_version_before: i64,
    pub data_version_after: i64,
    pub changed_during_read: bool,
    pub inventory_hash: String,
    pub presentation_hash: String,
    pub schema_hash: String,
}

impl GdiaLiveSnapshot {
    /// The model's existing GDIA variant stores the snapshot content hash.
    /// Use the live rows for stable observed identities, nullable fields, and
    /// transfer eligibility. Legacy rows with missing expansion columns are
    /// unresolved here because the model cannot express field availability.
    pub fn to_inventory_snapshot(&self) -> InventorySnapshot {
        let mut inventory = InventorySnapshot::default();
        inventory.add_source("gdia", &self.inventory_hash);
        for row in &self.rows {
            let item = &row.state;
            let source = InventorySource::Gdia {
                db_sha256: self.inventory_hash.clone(),
                gdia_id: item.row_id,
            };
            let base_record = item.base.clone().unwrap_or_default();
            let reason = row.unresolved_reason.or_else(|| {
                (!item.field_availability.has_expansion_fields())
                    .then_some("legacy GDIA schema omits physical roll fields")
            });
            if let Some(reason) = reason {
                inventory.add_unresolved(UnresolvedItem {
                    source: Some(source),
                    base_record,
                    reason: reason.into(),
                });
                continue;
            }
            inventory.add_item(OwnedItemInstance {
                instance_id: source.instance_id(),
                source,
                position: None,
                base_record,
                prefix_record: item.prefix.clone().unwrap_or_default(),
                suffix_record: item.suffix.clone().unwrap_or_default(),
                modifier_record: item.modifier.clone().unwrap_or_default(),
                transmute_record: item.transmute.clone().unwrap_or_default(),
                component_record: item.component.clone().unwrap_or_default(),
                relic_completion_bonus_record: item.completion_bonus.clone().unwrap_or_default(),
                augment_record: item.augment.clone().unwrap_or_default(),
                ascended_affix_record: item.ascendant.clone().unwrap_or_default(),
                ascended_affix_2h_record: item.ascendant_2h.clone().unwrap_or_default(),
                item_seed: item.item_seed.unwrap_or_default(),
                component_seed: item.component_seed.unwrap_or_default(),
                augment_seed: item.augment_seed.unwrap_or_default(),
                seed_rerolls: item.seed_rerolls.unwrap_or_default(),
                affix_rerolls: item.affix_rerolls.unwrap_or_default(),
                stack_count: item.stack_count.unwrap_or_default(),
                is_hardcore: item.is_hardcore,
                mod_name: Some(row.normalized_mod.clone()),
            });
        }
        inventory
    }
}

/// Migration-only evidence read in the same SQLite transaction as the live rows.
#[derive(Debug)]
pub struct GdiaMigrationSnapshot {
    pub snapshot: GdiaLiveSnapshot,
    pub player_records: BTreeMap<i64, serde_json::Value>,
    pub orphan_replica_lines: Vec<serde_json::Value>,
    pub legacy_tables: BTreeMap<String, Vec<serde_json::Value>>,
    pub schema_objects: Vec<serde_json::Value>,
}

#[derive(Default)]
struct MigrationEvidence {
    player_records: BTreeMap<i64, serde_json::Value>,
    orphan_replica_lines: Vec<serde_json::Value>,
    legacy_tables: BTreeMap<String, Vec<serde_json::Value>>,
    schema_objects: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileChangeStamp {
    main_len: u64,
    main_modified: Option<SystemTime>,
    main_change_counter: [u8; 4],
    wal: Option<WalStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WalStamp {
    len: u64,
    modified: Option<SystemTime>,
    head: Vec<u8>,
    tail: Vec<u8>,
}

pub struct GdiaSqliteReader {
    connection: Connection,
    path: PathBuf,
    file: Metadata,
    source_id: Option<String>,
    revision: u64,
    last_stamp: Option<FileChangeStamp>,
    observed_rows: HashMap<i64, ObservedRow>,
}

struct ObservedRow {
    anchor: String,
    lifetime: u64,
    last_seen: u64,
}

impl GdiaSqliteReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = std::path::absolute(path.as_ref())?;
        let file = fs::metadata(&path)
            .with_context(|| format!("inspect GDIA database {}", path.display()))?;
        ensure!(file.is_file(), "GDIA database is not a regular file");
        let connection = read_only_vfs::open(&path)
            .with_context(|| format!("open GDIA database read-only at {}", path.display()))?;
        connection.execute_batch(
            "PRAGMA query_only = ON; PRAGMA busy_timeout = 750; PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY;",
        )?;
        let reader = Self {
            connection,
            path,
            file,
            source_id: None,
            revision: 0,
            last_stamp: None,
            observed_rows: HashMap::new(),
        };
        reader.check_file()?;
        Ok(reader)
    }

    pub fn schema(&self) -> Result<GdiaSchema> {
        self.check_file()?;
        let transaction = self.connection.unchecked_transaction()?;
        let schema = GdiaSchema::discover(&transaction)?;
        transaction.commit()?;
        self.check_file()?;
        Ok(schema)
    }

    /// This version counter is meaningful only on this observer connection.
    pub fn data_version(&self) -> Result<i64> {
        self.check_file()?;
        Ok(self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    pub fn read_snapshot(&mut self, source_id: &str) -> Result<GdiaLiveSnapshot> {
        for delay in [100, 300] {
            match self.read_snapshot_with(source_id, || {}) {
                Err(error) if is_busy(&error) => std::thread::sleep(Duration::from_millis(delay)),
                result => return result,
            }
        }
        self.read_snapshot_with(source_id, || {})
    }

    pub(crate) fn read_snapshot_with(
        &mut self,
        source_id: &str,
        after_physical_rows: impl FnOnce(),
    ) -> Result<GdiaLiveSnapshot> {
        self.read_snapshot_internal(source_id, after_physical_rows, None)
    }

    /// Retain the original storage values and quarantine unrepresentable
    /// integers. The normal live observer continues to reject these values.
    pub fn read_migration_snapshot(&mut self, source_id: &str) -> Result<GdiaMigrationSnapshot> {
        let mut evidence = MigrationEvidence::default();
        let snapshot = self.read_snapshot_internal(source_id, || {}, Some(&mut evidence))?;
        Ok(GdiaMigrationSnapshot {
            snapshot,
            player_records: evidence.player_records,
            orphan_replica_lines: evidence.orphan_replica_lines,
            legacy_tables: evidence.legacy_tables,
            schema_objects: evidence.schema_objects,
        })
    }

    /// Check that the underlying database and WAL files are still on the same
    /// file lineage and have not changed on disk since the last snapshot read.
    pub fn is_unchanged_since_last_read(&self) -> Result<bool> {
        self.check_file()?;
        let Some(last) = &self.last_stamp else {
            return Ok(true);
        };
        Ok(self.file_change_stamp()? == *last)
    }

    fn file_change_stamp(&self) -> Result<FileChangeStamp> {
        use std::io::{Read, Seek, SeekFrom};

        let meta = fs::metadata(&self.path).context("stat GDIA database")?;
        let mut main_change_counter = [0u8; 4];
        if meta.len() >= 28 {
            let mut f = fs::File::open(&self.path).context("read GDIA database header")?;
            f.seek(SeekFrom::Start(24))?;
            f.read_exact(&mut main_change_counter)?;
        }
        let mut wal_os = self.path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_path = PathBuf::from(wal_os);
        let wal = match fs::metadata(&wal_path) {
            Ok(wmeta) if wmeta.is_file() => {
                let len = wmeta.len();
                let mut head = Vec::new();
                let mut tail = Vec::new();
                if len > 0 {
                    let mut wf = fs::File::open(&wal_path).context("read GDIA WAL header")?;
                    let head_len = len.min(4096) as usize;
                    head.resize(head_len, 0);
                    wf.read_exact(&mut head)?;
                    if len > 4096 {
                        let tail_len = len.min(4096) as usize;
                        tail.resize(tail_len, 0);
                        wf.seek(SeekFrom::Start(len - tail_len as u64))?;
                        wf.read_exact(&mut tail)?;
                    }
                }
                Some(WalStamp {
                    len,
                    modified: wmeta.modified().ok(),
                    head,
                    tail,
                })
            }
            _ => None,
        };
        Ok(FileChangeStamp {
            main_len: meta.len(),
            main_modified: meta.modified().ok(),
            main_change_counter,
            wal,
        })
    }

    fn read_snapshot_internal(
        &mut self,
        source_id: &str,
        after_physical_rows: impl FnOnce(),
        migration: Option<&mut MigrationEvidence>,
    ) -> Result<GdiaLiveSnapshot> {
        ensure!(!source_id.trim().is_empty(), "GDIA source ID is empty");
        ensure!(
            self.source_id
                .as_deref()
                .is_none_or(|previous| previous == source_id),
            "GDIA observer already belongs to a different source generation"
        );
        let stamp_before = self.file_change_stamp()?;
        let data_version_before = self.data_version()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        let schema = GdiaSchema::discover(&transaction)?;
        check_schema(&schema)?;
        let mut rows = {
            let mut statement = transaction.prepare(&(schema.player_query() + " ORDER BY p.Id"))?;
            statement
                .query_map([], |row| read_player_row(row, &schema, migration.is_some()))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        ensure!(
            rows.windows(2)
                .all(|pair| pair[0].state.row_id < pair[1].state.row_id),
            "GDIA physical projection contains duplicate row IDs"
        );
        after_physical_rows();
        if let Some(evidence) = migration {
            read_migration_evidence(&transaction, &schema, &mut rows, evidence)?;
        } else if schema.has_replica_lines {
            read_replicas(&transaction, &mut rows)?;
        }
        let deleted_cloud_ids = if schema.has_deleted_markers {
            let mut statement =
                transaction.prepare("SELECT id FROM main.deletedplayeritem_v3 ORDER BY id")?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        };
        transaction.commit()?;
        let data_version_after = self.data_version()?;
        let stamp_after = self.file_change_stamp()?;
        let changed_during_read =
            data_version_before != data_version_after && stamp_before != stamp_after;
        self.last_stamp = Some(stamp_after);
        let captured_at = SystemTime::now();
        self.source_id.get_or_insert_with(|| source_id.to_owned());
        let revision = self.revision + 1;
        for row in &mut rows {
            let anchor = fingerprint::incarnation(source_id, &row.state, 0);
            let observed = self
                .observed_rows
                .entry(row.state.row_id)
                .or_insert_with(|| ObservedRow {
                    anchor: anchor.clone(),
                    lifetime: 0,
                    last_seen: self.revision,
                });
            if observed.last_seen != self.revision || observed.anchor != anchor {
                observed.lifetime += 1;
                observed.anchor = anchor;
            }
            observed.last_seen = revision;
            row.incarnation = fingerprint::incarnation(source_id, &row.state, observed.lifetime);
            row.row_fingerprint =
                fingerprint::row_fingerprint(source_id, &row.incarnation, &row.state);
            row.presentation_hash = fingerprint::presentation_hash(row);
        }
        self.revision = revision;
        Ok(GdiaLiveSnapshot {
            source_id: source_id.into(),
            snapshot_revision: revision,
            captured_at,
            inventory_hash: fingerprint::inventory_hash(source_id, &rows),
            presentation_hash: fingerprint::snapshot_presentation_hash(source_id, &rows),
            schema_hash: fingerprint::schema_hash(&schema),
            rows,
            schema,
            deleted_cloud_ids,
            data_version_before,
            data_version_after,
            changed_during_read,
        })
    }

    pub(crate) fn read_player(&mut self, item_id: i64) -> Result<Option<GdiaRow>> {
        self.check_file()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        let schema = GdiaSchema::discover(&transaction)?;
        check_schema(&schema)?;
        let item = transaction
            .query_row(
                &(schema.player_query() + " WHERE p.Id = ?1"),
                [item_id],
                |row| read_player_row(row, &schema, false),
            )
            .optional()?;
        transaction.commit()?;
        self.check_file()?;
        Ok(item)
    }

    fn check_file(&self) -> Result<()> {
        let current = fs::metadata(&self.path).context("inspect GDIA database lineage")?;
        ensure!(
            same_file(&self.file, &current),
            "GDIA database file was replaced"
        );
        Ok(())
    }
}

#[cfg(unix)]
fn same_file(previous: &Metadata, current: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    previous.dev() == current.dev() && previous.ino() == current.ino()
}

#[cfg(not(unix))]
fn same_file(previous: &Metadata, current: &Metadata) -> bool {
    matches!((previous.created(), current.created()), (Ok(old), Ok(new)) if old == new)
        || (previous.created().is_err() && current.created().is_err())
}

fn is_busy(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(code, _))
            if matches!(code.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn check_schema(schema: &GdiaSchema) -> Result<()> {
    ensure!(
        schema.compatibility != SchemaCompatibility::UnsupportedSchema,
        "unsupported GDIA schema: {}",
        schema.issues.join(", ")
    );
    Ok(())
}

fn read_player_row(
    row: &Row<'_>,
    schema: &GdiaSchema,
    migration: bool,
) -> rusqlite::Result<GdiaRow> {
    let seed = |column, raw: Option<i64>| {
        if migration {
            Ok(raw.and_then(normalize_seed))
        } else {
            read_seed(row, column, raw)
        }
    };
    let count = |column| {
        if migration {
            Ok(row
                .get::<_, Option<i64>>(column)?
                .and_then(|n| u32::try_from(n).ok()))
        } else {
            read_count(row, column)
        }
    };
    let raw_seeds = RawSeeds {
        item: row.get("seed")?,
        component: row.get("relicseed")?,
        augment: row.get("enchantmentseed")?,
    };
    let raw_is_hardcore = row.get("ishardcore")?;
    let state = GdiaRowState {
        row_id: read_id(row, "id")?,
        cloud_id: row.get("cloudid")?,
        created_at: row.get("created_at")?,
        is_hardcore: match raw_is_hardcore {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        mod_label: row.get("mod")?,
        base: row.get("baserecord")?,
        prefix: row.get("prefixrecord")?,
        suffix: row.get("suffixrecord")?,
        modifier: row.get("modifierrecord")?,
        transmute: row.get("transmuterecord")?,
        item_seed: seed("seed", raw_seeds.item)?,
        component: row.get("materiarecord")?,
        completion_bonus: row.get("reliccompletionbonusrecord")?,
        component_seed: seed("relicseed", raw_seeds.component)?,
        augment: row.get("enchantmentrecord")?,
        augment_seed: seed("enchantmentseed", raw_seeds.augment)?,
        materia_combines: row.get("materiacombines")?,
        unknown: row.get("unknown")?,
        stack_count: count("stackcount")?,
        ascendant: row.get("ascendantaffixnamerecord")?,
        ascendant_2h: row.get("ascendantaffix2hnamerecord")?,
        seed_rerolls: count("rerollsused")?,
        affix_rerolls: count("affixrerollsused")?,
        field_availability: schema.field_availability.clone(),
    };
    let database_item_id = read_optional_id(row, "id_databaseitem")?;
    let has_record = |record: Option<&str>| record.is_some_and(|record| !record.trim().is_empty());
    let invalid_seed = [raw_seeds.item, raw_seeds.component, raw_seeds.augment]
        .into_iter()
        .flatten()
        .any(|seed| normalize_seed(seed).is_none());
    let invalid_count = migration
        && [
            (state.stack_count, row.get::<_, Option<i64>>("stackcount")?),
            (
                state.seed_rerolls,
                row.get::<_, Option<i64>>("rerollsused")?,
            ),
            (
                state.affix_rerolls,
                row.get::<_, Option<i64>>("affixrerollsused")?,
            ),
        ]
        .into_iter()
        .any(|(normalized, raw)| normalized.is_none() && raw.is_some());
    let unresolved_reason = if invalid_seed {
        Some("out-of-range GDIA roll seed")
    } else if invalid_count {
        Some("out-of-range GDIA stack count or reroll counter")
    } else if !has_record(state.base.as_deref()) {
        Some("empty GDIA base record")
    } else if database_item_id.is_none() {
        Some("unresolved in GDIA DatabaseItem_v2")
    } else if state.is_hardcore.is_none() {
        Some("unknown GDIA character mode")
    } else if state.stack_count.unwrap_or_default() == 0 {
        Some("missing or zero GDIA stack count")
    } else if state.item_seed.is_none()
        || (has_record(state.component.as_deref()) && state.component_seed.is_none())
        || (has_record(state.augment.as_deref()) && state.augment_seed.is_none())
    {
        Some("missing GDIA roll seed")
    } else {
        None
    };
    let availability = if unresolved_reason.is_some() {
        Availability::Unresolved
    } else if state.stack_count == Some(1) {
        Availability::Available
    } else {
        Availability::UnsupportedStack
    };
    Ok(GdiaRow {
        normalized_mod: normalize_mod_label(state.mod_label.as_deref()).to_ascii_lowercase(),
        state,
        raw_seeds,
        raw_is_hardcore,
        database_item_id,
        name: row.get("name")?,
        database_name: row.get("database_name")?,
        rarity: row.get("rarity")?,
        prefix_rarity: row.get("prefixrarity")?,
        level_requirement: row.get("levelrequirement")?,
        cloud_has_sync: row.get("cloud_hassync")?,
        replica_lines: Vec::new(),
        availability,
        unresolved_reason,
        incarnation: String::new(),
        identity_strength: IdentityStrength::Observed,
        row_fingerprint: String::new(),
        presentation_hash: String::new(),
    })
}

fn read_seed(row: &Row<'_>, column: &str, raw: Option<i64>) -> rusqlite::Result<Option<u32>> {
    raw.map(|value| normalize_seed(value).ok_or_else(|| range_error(row, column, value)))
        .transpose()
}

fn read_count(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<u32>> {
    row.get::<_, Option<i64>>(column)?
        .map(|value| u32::try_from(value).map_err(|_| range_error(row, column, value)))
        .transpose()
}

fn read_id(row: &Row<'_>, column: &str) -> rusqlite::Result<i64> {
    let value = row.get(column)?;
    if value < 0 {
        return Err(range_error(row, column, value));
    }
    Ok(value)
}

fn read_optional_id(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<i64>> {
    let value = row.get::<_, Option<i64>>(column)?;
    if let Some(value) = value.filter(|value| *value < 0) {
        return Err(range_error(row, column, value));
    }
    Ok(value)
}

fn range_error(row: &Row<'_>, column: &str, value: i64) -> rusqlite::Error {
    let index = row
        .as_ref()
        .column_index(column)
        .expect("known projection column");
    rusqlite::Error::FromSqlConversionFailure(
        index,
        Type::Integer,
        format!("GDIA {column} integer out of range: {value}").into(),
    )
}

fn read_replicas(connection: &Connection, rows: &mut [GdiaRow]) -> Result<()> {
    let mut statement = connection.prepare(
        "SELECT r.playeritemid, r.Id AS replica_id, x.Id AS line_id, x.Type, x.Text
         FROM main.ReplicaItem2 AS r
         JOIN main.PlayerItem AS p ON p.Id = r.playeritemid
         JOIN main.ReplicaItemRow AS x ON x.replicaitemid = r.Id
         ORDER BY r.playeritemid, x.Id",
    )?;
    let mut query = statement.query([])?;
    let mut rows = rows.iter_mut().peekable();
    while let Some(line) = query.next()? {
        let row_id = read_id(line, "playeritemid")?;
        while rows.peek().is_some_and(|row| row.state.row_id < row_id) {
            rows.next();
        }
        let Some(row) = rows.peek_mut().filter(|row| row.state.row_id == row_id) else {
            bail!("replica refers to missing physical GDIA row {row_id}");
        };
        row.replica_lines.push(ReplicaLine {
            replica_id: read_id(line, "replica_id")?,
            line_id: read_id(line, "line_id")?,
            kind: line.get(3)?,
            text: line.get(4)?,
        });
    }
    Ok(())
}

fn read_migration_evidence(
    connection: &Connection,
    schema: &GdiaSchema,
    rows: &mut [GdiaRow],
    evidence: &mut MigrationEvidence,
) -> Result<()> {
    let mut statement = connection.prepare("SELECT * FROM main.PlayerItem ORDER BY Id")?;
    let mut raw = statement.query([])?;
    while let Some(row) = raw.next()? {
        let id = row.get("Id")?;
        ensure!(
            evidence
                .player_records
                .insert(id, raw_record(row)?)
                .is_none(),
            "duplicate physical GDIA row ID {id}"
        );
    }
    ensure!(
        evidence.player_records.len() == rows.len(),
        "GDIA projection lost physical rows"
    );

    let mut statement = connection
        .prepare("SELECT type, name, tbl_name, sql FROM main.sqlite_schema ORDER BY type, name")?;
    evidence.schema_objects = statement
        .query_map([], raw_record)?
        .collect::<rusqlite::Result<_>>()?;

    for table in [
        "PlayerItemRecord",
        "ReplicaItem2",
        "ComputedItemStat",
        "DatabaseItem_v2",
        "DatabaseItemStat_v2",
        "deletedplayeritem_v3",
        "buddyitems_v6",
        "BuddySubscription",
    ] {
        if evidence.schema_objects.iter().any(|entry| {
            entry["type"] == "table"
                && entry["name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(table))
        }) {
            // Fixed list of tables owned by the legacy schema.
            let mut statement = connection.prepare(&format!("SELECT * FROM main.{table}"))?;
            let mut records = statement
                .query_map([], raw_record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            records.sort_by_cached_key(serde_json::Value::to_string);
            evidence.legacy_tables.insert(table.into(), records);
        }
    }

    let replica_table = evidence.schema_objects.iter().any(|entry| {
        entry["type"] == "table"
            && entry["name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("ReplicaItemRow"))
    });
    if schema.has_replica_lines {
        let mut statement = connection.prepare(
            "SELECT x.*, r.playeritemid AS migration_player_id, r.Id AS migration_replica_id
             FROM main.ReplicaItemRow AS x
             LEFT JOIN main.ReplicaItem2 AS r ON x.replicaitemid = r.Id
             ORDER BY x.Id",
        )?;
        let mut lines = statement.query([])?;
        while let Some(line) = lines.next()? {
            let item_index = line
                .get::<_, i64>("migration_player_id")
                .ok()
                .and_then(|id| rows.binary_search_by_key(&id, |row| row.state.row_id).ok());
            let parsed = || -> rusqlite::Result<ReplicaLine> {
                Ok(ReplicaLine {
                    replica_id: read_id(line, "migration_replica_id")?,
                    line_id: read_id(line, "Id")?,
                    kind: line.get("Type")?,
                    text: line.get("Text")?,
                })
            };
            if let (Some(index), Ok(parsed)) = (item_index, parsed()) {
                rows[index].replica_lines.push(parsed);
            } else {
                evidence.orphan_replica_lines.push(raw_record(line)?);
            }
        }
        let count: usize =
            connection.query_row("SELECT count(*) FROM main.ReplicaItemRow", [], |row| {
                row.get(0)
            })?;
        ensure!(
            count
                == evidence.orphan_replica_lines.len()
                    + rows
                        .iter()
                        .map(|row| row.replica_lines.len())
                        .sum::<usize>(),
            "GDIA replica projection changed line multiplicity"
        );
    } else if replica_table {
        let mut statement = connection.prepare("SELECT * FROM main.ReplicaItemRow")?;
        evidence.orphan_replica_lines = statement
            .query_map([], raw_record)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        evidence
            .orphan_replica_lines
            .sort_by_cached_key(serde_json::Value::to_string);
    }
    Ok(())
}

fn raw_record(row: &Row<'_>) -> rusqlite::Result<serde_json::Value> {
    use serde_json::{Value, json};
    let mut record = serde_json::Map::new();
    for index in 0..row.as_ref().column_count() {
        let value = match row.get_ref(index)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(value) => json!(value),
            ValueRef::Real(value) => json!({"real_bits": format!("{:016x}", value.to_bits())}),
            ValueRef::Text(value) => match std::str::from_utf8(value) {
                Ok(value) => json!(value),
                Err(_) => json!({"text_bytes": value}),
            },
            ValueRef::Blob(value) => json!({"blob_bytes": value}),
        };
        record.insert(row.as_ref().column_name(index)?.to_ascii_lowercase(), value);
    }
    Ok(Value::Object(record))
}
