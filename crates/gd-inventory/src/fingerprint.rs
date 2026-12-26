//! Versioned SHA-256 fingerprints of decoded GDIA data.

use sha2::{Digest, Sha256};

use crate::{
    schema::GdiaSchema,
    sqlite::{GdiaRow, GdiaRowState},
};

/// SQLite may store a u32 seed as either a positive INTEGER or a signed
/// 32-bit INTEGER with the same bits.
pub fn normalize_seed(value: i64) -> Option<u32> {
    u32::try_from(value)
        .ok()
        .or_else(|| i32::try_from(value).ok().map(|seed| seed as u32))
}

pub(crate) struct Encoder(Sha256);

impl Encoder {
    pub(crate) fn new(domain: &'static [u8]) -> Self {
        Self(Sha256::new_with_prefix(domain))
    }

    pub(crate) fn string(&mut self, value: &str) {
        self.u64(value.len() as u64);
        self.0.update(value.as_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.0.update(value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.0.update(value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.0.update(value.to_le_bytes());
    }

    fn byte(&mut self, value: u8) {
        self.0.update([value]);
    }

    fn optional<T>(&mut self, value: Option<T>, encode: impl FnOnce(&mut Self, T)) {
        self.byte(u8::from(value.is_some()));
        if let Some(value) = value {
            encode(self, value);
        }
    }

    pub(crate) fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

pub(crate) fn incarnation(source_id: &str, row: &GdiaRowState, observed_lifetime: u64) -> String {
    let mut hash = Encoder::new(b"gdia.incarnation.v1\0");
    hash.string(source_id);
    hash.i64(row.row_id);
    hash.optional(row.cloud_id.as_deref(), Encoder::string);
    hash.optional(row.created_at, Encoder::i64);
    hash.u64(observed_lifetime);
    hash.finish()
}

/// Hashes the transfer fields in specification order. Optional values carry a
/// one-byte presence tag. Seed integers are encoded as canonical u32 bits.
pub fn row_fingerprint(source_id: &str, incarnation: &str, row: &GdiaRowState) -> String {
    let mut hash = Encoder::new(b"gdia.row.v1\0");
    hash.string(source_id);
    hash.i64(row.row_id);
    hash.string(incarnation);
    hash.optional(row.cloud_id.as_deref(), Encoder::string);
    hash.optional(row.created_at, Encoder::i64);
    hash.optional(row.is_hardcore, |hash, hc| hash.byte(u8::from(hc)));
    for record in [
        &row.mod_label,
        &row.base,
        &row.prefix,
        &row.suffix,
        &row.modifier,
        &row.transmute,
    ] {
        hash.optional(record.as_deref(), Encoder::string);
    }
    hash.optional(row.item_seed, Encoder::u32);
    hash.optional(row.component.as_deref(), Encoder::string);
    hash.optional(row.completion_bonus.as_deref(), Encoder::string);
    hash.optional(row.component_seed, Encoder::u32);
    hash.optional(row.augment.as_deref(), Encoder::string);
    hash.optional(row.augment_seed, Encoder::u32);
    hash.optional(row.materia_combines, Encoder::i64);
    hash.optional(row.unknown, Encoder::i64);
    hash.optional(row.stack_count, Encoder::u32);
    hash.optional(row.ascendant.as_deref(), Encoder::string);
    hash.optional(row.ascendant_2h.as_deref(), Encoder::string);
    hash.optional(row.seed_rerolls, Encoder::u32);
    hash.optional(row.affix_rerolls, Encoder::u32);
    let fields = &row.field_availability;
    for present in [
        fields.ascendant,
        fields.ascendant_2h,
        fields.seed_rerolls,
        fields.affix_rerolls,
    ] {
        hash.byte(u8::from(present));
    }
    hash.finish()
}

pub fn presentation_hash(row: &GdiaRow) -> String {
    let mut hash = Encoder::new(b"gdia.presentation-row.v1\0");
    hash.i64(row.state.row_id);
    hash.optional(row.name.as_deref(), Encoder::string);
    hash.optional(row.database_name.as_deref(), Encoder::string);
    hash.optional(row.rarity.as_deref(), Encoder::string);
    hash.optional(row.prefix_rarity, Encoder::i64);
    hash.optional(row.level_requirement, |hash, level| {
        hash.u64(level.to_bits())
    });
    hash.u64(row.replica_lines.len() as u64);
    for line in &row.replica_lines {
        hash.i64(line.replica_id);
        hash.i64(line.line_id);
        hash.optional(line.kind, Encoder::i64);
        hash.optional(line.text.as_deref(), Encoder::string);
    }
    hash.finish()
}

/// Snapshot transfer identity. Rows must be ordered by physical row ID.
pub fn inventory_hash(source_id: &str, rows: &[GdiaRow]) -> String {
    let mut hash = Encoder::new(b"gdia.inventory.v1\0");
    hash.string(source_id);
    hash.u64(rows.len() as u64);
    for row in rows {
        hash.string(&row.row_fingerprint);
        hash.string(&row.normalized_mod);
        hash.byte(row.availability.fingerprint_tag());
    }
    hash.finish()
}

pub(crate) fn snapshot_presentation_hash(source_id: &str, rows: &[GdiaRow]) -> String {
    let mut hash = Encoder::new(b"gdia.presentation.v1\0");
    hash.string(source_id);
    hash.u64(rows.len() as u64);
    for row in rows {
        hash.string(&row.presentation_hash);
    }
    hash.finish()
}

pub(crate) fn schema_hash(schema: &GdiaSchema) -> String {
    let mut hash = Encoder::new(b"gdia.schema.v1\0");
    for (table, columns) in schema.table_columns() {
        hash.string(table);
        hash.u64(columns.len() as u64);
        for column in columns {
            hash.string(column);
        }
    }
    hash.finish()
}
