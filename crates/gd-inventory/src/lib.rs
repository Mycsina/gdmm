//! Read-only GDIA inventory snapshots and StandaloneViewer recovery evidence.

pub mod fingerprint;
pub mod legacy_journal;
pub mod schema;
pub mod sqlite;

mod read_only_vfs;

pub use legacy_journal::{LegacyJournalClassification, classify_legacy_journal};
pub use schema::{FieldAvailability, GdiaSchema, SchemaCompatibility};
pub use sqlite::{Availability, GdiaLiveSnapshot, GdiaSqliteReader};

#[cfg(test)]
mod tests;
