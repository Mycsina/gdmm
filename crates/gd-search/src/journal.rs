//! M21c: the optional compressed archive event journal — one JSON line per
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_writes_compressed_lines_and_round_trips() {
        use std::io::Read;
        let path = std::env::temp_dir().join(format!("gdmm-journal-{}.lz4", std::process::id()));
        let mut j = Journal::create(&path).expect("journal");
        let p = crate::archive::ArchivePoint::new([1.0; 8]);
        let delta = crate::archive::ArchiveDelta {
            inserted_cell: vec![1; 8],
            replaced: Some(crate::archive::ArchiveEntry {
                hash: 6,
                build: gd_evaluator::build::Build::default(),
                point: p,
            }),
            removed_by_dominance: vec![crate::archive::ArchiveEntry {
                hash: 5,
                build: gd_evaluator::build::Build::default(),
                point: p,
            }],
            net_len_change: -1,
        };
        let evicted = crate::archive::ArchiveEntry {
            hash: 4,
            build: gd_evaluator::build::Build::default(),
            point: p,
        };
        j.write_accepted(2, 7, &p, &delta, Some(&evicted));
        let mut rejected = p;
        rejected.values[crate::archive::Dimension::Dps as usize] = f32::NAN;
        j.write_rejected(0, 8, &rejected, crate::archive::ArchiveRejection::NonFinite);
        drop(j);
        let bytes = std::fs::read(&path).expect("read journal");
        let mut decoder = lz4_flex::frame::FrameDecoder::new(&bytes[..]);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).expect("decode");
        let text = String::from_utf8(out).expect("utf8");
        for line in text.lines() {
            serde_json::from_str::<serde_json::Value>(line).expect("valid JSON journal event");
        }
        assert!(text.contains("\"chain\":2") && text.contains("\"accepted\":true"));
        assert!(text.contains("\"replaced\":\"0000000000000006\""));
        assert!(text.contains("\"removed_by_dominance\":[\"0000000000000005\"]"));
        assert!(text.contains("\"net_len_change\":-1"));
        assert!(text.contains("\"evicted\":\"0000000000000004\""));
        assert!(text.contains("\"chain\":0") && text.contains("\"accepted\":false"));
        assert!(text.contains("\"rejection\":\"non-finite\""));
        assert!(text.contains("\"dps\":\"NaN\""));
        std::fs::remove_file(&path).ok();
    }
}
