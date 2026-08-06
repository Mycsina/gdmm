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

    /// Record one insert event (accepted or rejected; the evicted entry's
    /// hash when the cap forced an eviction).
    pub fn write_insert(
        &mut self,
        chain: usize,
        hash: u64,
        point: &crate::archive::ArchivePoint,
        accepted: bool,
        evicted: Option<u64>,
    ) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        let values: Vec<String> = crate::archive::DIMENSIONS
            .iter()
            .map(|d| format!("\"{}\":{}", d.name(), point.value(*d)))
            .collect();
        let line = format!(
            "{{\"chain\":{chain},\"hash\":\"{hash:016x}\",\"accepted\":{accepted},\"evicted\":{},\"point\":{{{}}}}}\n",
            evicted
                .map(|h| format!("\"{h:016x}\""))
                .unwrap_or_else(|| "null".to_string()),
            values.join(",")
        );
        let _ = writer.write_all(line.as_bytes());
        let _ = writer.flush();
    }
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
        j.write_insert(2, 7, &p, true, None);
        j.write_insert(0, 8, &p, false, Some(7));
        drop(j);
        let bytes = std::fs::read(&path).expect("read journal");
        let mut decoder = lz4_flex::frame::FrameDecoder::new(&bytes[..]);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).expect("decode");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("\"chain\":2") && text.contains("\"accepted\":true"));
        assert!(text.contains("\"evicted\":\"0000000000000007\""));
        assert!(text.contains("\"chain\":0") && text.contains("\"accepted\":false"));
        std::fs::remove_file(&path).ok();
    }
}
