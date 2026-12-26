//! Discover the physical GDIA tables and project only known columns.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use rusqlite::Connection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaCompatibility {
    Compatible,
    CompatibleLegacy,
    UnsupportedSchema,
}

/// Column and related-table presence. A projected SQL NULL must be interpreted
/// alongside this metadata to distinguish missing columns from stored NULLs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldAvailability {
    pub ascendant: bool,
    pub ascendant_2h: bool,
    pub seed_rerolls: bool,
    pub affix_rerolls: bool,
}

impl FieldAvailability {
    pub(crate) fn has_expansion_fields(&self) -> bool {
        self.ascendant && self.ascendant_2h && self.seed_rerolls && self.affix_rerolls
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdiaSchema {
    pub journal_mode: String,
    pub schema_version: i64,
    pub database_path: String,
    pub indexes: BTreeMap<String, String>,
    pub compatibility: SchemaCompatibility,
    pub field_availability: FieldAvailability,
    pub has_database_items: bool,
    pub has_replica_lines: bool,
    pub has_deleted_markers: bool,
    pub issues: Vec<String>,
    columns: BTreeMap<&'static str, BTreeSet<String>>,
}

const REQUIRED: &[&str] = &[
    "id",
    "baserecord",
    "prefixrecord",
    "suffixrecord",
    "modifierrecord",
    "transmuterecord",
    "seed",
    "materiarecord",
    "reliccompletionbonusrecord",
    "relicseed",
    "enchantmentrecord",
    "enchantmentseed",
    "materiacombines",
    "unknown",
    "stackcount",
    "mod",
    "ishardcore",
    "cloudid",
    "created_at",
];
const OPTIONAL: &[&str] = &[
    "rerollsused",
    "affixrerollsused",
    "ascendantaffixnamerecord",
    "ascendantaffix2hnamerecord",
    "cloud_hassync",
    "name",
    "rarity",
    "prefixrarity",
    "levelrequirement",
];

impl GdiaSchema {
    pub fn discover(connection: &Connection) -> Result<Self> {
        let journal_mode = connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        let schema_version =
            connection.pragma_query_value(None, "schema_version", |row| row.get(0))?;
        let database_path = connection.query_row(
            "SELECT file FROM pragma_database_list WHERE name = 'main'",
            [],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare(
            "SELECT type, lower(name), lower(tbl_name) FROM main.sqlite_schema
             WHERE type IN ('table', 'index')",
        )?;
        let mut tables = BTreeSet::new();
        let mut indexes = BTreeMap::new();
        const TABLES: [&str; 5] = [
            "playeritem",
            "databaseitem_v2",
            "replicaitem2",
            "replicaitemrow",
            "deletedplayeritem_v3",
        ];
        let mut objects = statement.query([])?;
        while let Some(object) = objects.next()? {
            let kind: String = object.get(0)?;
            let name: String = object.get(1)?;
            let table: String = object.get(2)?;
            if TABLES.contains(&table.as_str()) {
                if kind == "table" {
                    tables.insert(name);
                } else {
                    indexes.insert(name, table);
                }
            }
        }
        let mut columns = BTreeMap::new();
        for table in TABLES {
            let names = if tables.contains(table) {
                let mut statement =
                    connection.prepare("SELECT lower(name) FROM pragma_table_info(?1, 'main')")?;
                statement
                    .query_map([table], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            } else {
                BTreeSet::new()
            };
            columns.insert(table, names);
        }
        let has = |table, fields: &[&str]| {
            let names: &BTreeSet<String> = &columns[table];
            fields.iter().all(|field| names.contains(*field))
        };
        let player = &columns["playeritem"];
        let mut issues: Vec<_> = REQUIRED
            .iter()
            .filter(|field| !player.contains(**field))
            .map(|field| format!("PlayerItem.{field} is missing"))
            .collect();
        let supported = issues.is_empty();
        let field_availability = FieldAvailability {
            ascendant: player.contains("ascendantaffixnamerecord"),
            ascendant_2h: player.contains("ascendantaffix2hnamerecord"),
            seed_rerolls: player.contains("rerollsused"),
            affix_rerolls: player.contains("affixrerollsused"),
        };
        for field in OPTIONAL {
            if !player.contains(*field) {
                issues.push(format!("optional PlayerItem.{field} is missing"));
            }
        }
        let has_database_items = has(
            "databaseitem_v2",
            &["id_databaseitem", "baserecord", "name"],
        );
        let has_replica_lines = has("replicaitem2", &["id", "playeritemid"])
            && has("replicaitemrow", &["id", "replicaitemid", "type", "text"]);
        let has_deleted_markers = has("deletedplayeritem_v3", &["id"]);
        for (available, name) in [
            (has_database_items, "DatabaseItem_v2"),
            (has_replica_lines, "ReplicaItem2/ReplicaItemRow"),
            (has_deleted_markers, "deletedplayeritem_v3"),
        ] {
            if !available {
                issues.push(format!("optional {name} projection is unavailable"));
            }
        }
        let compatibility = if !supported {
            SchemaCompatibility::UnsupportedSchema
        } else if issues.is_empty() {
            SchemaCompatibility::Compatible
        } else {
            SchemaCompatibility::CompatibleLegacy
        };
        Ok(Self {
            journal_mode,
            schema_version,
            database_path,
            indexes,
            compatibility,
            field_availability,
            has_database_items,
            has_replica_lines,
            has_deleted_markers,
            issues,
            columns,
        })
    }

    pub(crate) fn player_query(&self) -> String {
        let mut fields: Vec<_> = REQUIRED
            .iter()
            .chain(OPTIONAL)
            .map(|&field| {
                if !self.columns["playeritem"].contains(field) {
                    format!("NULL AS {field}")
                } else if field == "reliccompletionbonusrecord" {
                    format!("CAST(p.{field} AS TEXT) AS {field}")
                } else {
                    format!("p.{field} AS {field}")
                }
            })
            .collect();
        let join = if self.has_database_items {
            fields.extend(["d.id_databaseitem".into(), "d.name AS database_name".into()]);
            " LEFT JOIN main.DatabaseItem_v2 AS d ON d.baserecord = p.baserecord"
        } else {
            fields.extend([
                "NULL AS id_databaseitem".into(),
                "NULL AS database_name".into(),
            ]);
            ""
        };
        format!(
            "SELECT {} FROM main.PlayerItem AS p{join}",
            fields.join(", ")
        )
    }

    pub(crate) fn table_columns(&self) -> &BTreeMap<&'static str, BTreeSet<String>> {
        &self.columns
    }
}
