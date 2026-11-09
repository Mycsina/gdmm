//! the optional compressed archive event journal — one JSON line per
//! shared-archive mutation, written into an lz4 frame stream so a long run
//! never grows the journal unboundedly on disk. Purely diagnostic: the
//! search never reads it back.

use std::io::{BufWriter, Write};
use std::path::Path;

/// The journal: a buffered writer behind an lz4 frame encoder.
pub struct Journal {
    writer: Option<lz4_flex::frame::FrameEncoder<BufWriter<std::fs::File>>>,
}

impl Journal {
    /// Create (or fail on) the journal file.
    pub fn create(path: &Path) -> Result<Self, String> {
        let file =
            std::fs::File::create(path).map_err(|e| format!("journal {}: {e}", path.display()))?;
        let writer = lz4_flex::frame::FrameEncoder::new(BufWriter::new(file));
        Ok(Self {
            writer: Some(writer),
        })
    }

    /// Record an accepted insertion with its archive-semantic delta and any
    /// separate capacity eviction.
    pub fn write_accepted(
        &mut self,
        chain: usize,
        hash: u64,
        point: &crate::archive::ArchivePoint,
        delta: &crate::archive::ArchiveDelta,
        capacity_evicted: Option<&crate::archive::ArchiveEntry>,
    ) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        let replaced = optional_hash(delta.replaced.as_ref());
        let dominated = hash_list(&delta.removed_by_dominance);
        let evicted = optional_hash(capacity_evicted);
        let line = format!(
            "{{\"chain\":{chain},\"hash\":\"{hash:016x}\",\"accepted\":true,\"rejection\":null,\"inserted_cell\":{:?},\"replaced\":{replaced},\"removed_by_dominance\":{dominated},\"net_len_change\":{},\"evicted\":{evicted},\"point\":{{{}}}}}\n",
            delta.inserted_cell,
            delta.net_len_change,
            point_values(point)
        );
        let _ = writer.write_all(line.as_bytes());
        let _ = writer.flush();
    }

    /// Record a rejected insertion. Rejection events carry no mutation delta.
    pub fn write_rejected(
        &mut self,
        chain: usize,
        hash: u64,
        point: &crate::archive::ArchivePoint,
        reason: crate::archive::ArchiveRejection,
    ) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        let line = format!(
            "{{\"chain\":{chain},\"hash\":\"{hash:016x}\",\"accepted\":false,\"rejection\":\"{}\",\"inserted_cell\":null,\"replaced\":null,\"removed_by_dominance\":[],\"net_len_change\":0,\"evicted\":null,\"point\":{{{}}}}}\n",
            reason.name(),
            point_values(point)
        );
        let _ = writer.write_all(line.as_bytes());
        let _ = writer.flush();
    }
}

fn point_values(point: &crate::archive::ArchivePoint) -> String {
    crate::archive::DIMENSIONS
        .iter()
        .map(|d| {
            let value = point.value(*d);
            let value = if value.is_finite() {
                value.to_string()
            } else if value.is_nan() {
                "\"NaN\"".to_string()
            } else if value.is_sign_positive() {
                "\"Infinity\"".to_string()
            } else {
                "\"-Infinity\"".to_string()
            };
            format!("\"{}\":{value}", d.name())
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn optional_hash(entry: Option<&crate::archive::ArchiveEntry>) -> String {
    entry
        .map(|entry| format!("\"{:016x}\"", entry.hash))
        .unwrap_or_else(|| "null".to_string())
}

fn hash_list(entries: &[crate::archive::ArchiveEntry]) -> String {
    let hashes = entries
        .iter()
        .map(|entry| format!("\"{:016x}\"", entry.hash))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{hashes}]")
}

impl Drop for Journal {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.finish();
        }
    }
}
