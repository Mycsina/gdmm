use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use lz4_flex::block;

/// Maximum expansion ratio of the LZ4 block format: a single compressed byte
/// can encode at most 255 bytes of output. Parts or archives that claim to
/// reconstruct more than this (scaled by the input we actually hold) are
/// malformed and rejected instead of forcing huge allocations.
const LZ4_MAX_RATIO: u64 = 255;
/// Fixed slack added to the ratio bounds, mirroring the length-extension
/// overhead of the LZ4 block format.
const LZ4_SLACK: u64 = 4096;

/// Size in bytes of one file part entry in the parts table.
const PART_ENTRY: usize = 12;
/// Size in bytes of one table-of-contents entry.
const TOC_ENTRY: usize = 44;
/// Size in bytes of the ARC header.
const HEADER_SIZE: usize = 28;

#[derive(Debug, Clone)]
pub struct ArcEntry {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ArcArchive {
    pub entries: Vec<ArcEntry>,
}

fn u32_at(data: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(p..p + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], p: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(p..p + 8)?.try_into().ok()?))
}

#[derive(Debug, Clone)]
struct Toc {
    len_decomp: u32,
    num_parts: u32,
    index: u32,
}

#[derive(Debug, Clone, Default)]
struct ArcIndexData {
    /// File parts: {offset, len_comp, len_decomp} x rec_num.
    parts: Vec<(u32, u32, u32)>,
    /// File names, aligned with `tocs` (files without data have neither).
    names: Vec<String>,
    tocs: Vec<Toc>,
}

/// Parse the index region of an ARC v3 archive: the header, the parts table,
/// the name table, and the table of contents. The region must start at the
/// beginning of the archive file.
fn parse_index(data: &[u8]) -> Result<ArcIndexData, String> {
    let header = |p: usize| u32_at(data, p).ok_or_else(|| "ARC header truncated".to_string());
    let _unknown = header(0)?;
    let version = header(4)?;
    let num_files = header(8)? as usize;
    let rec_num = header(12)? as usize;
    let rec_size = header(16)? as usize;
    let str_size = header(20)? as usize;
    let rec_offset = header(24)? as usize;
    if version != 3 {
        return Err(format!("unsupported ARC version {version}"));
    }

    // Validate every header-derived region against the input before any
    // slicing or any allocation keyed on a header count. This bounds every
    // count by the size of the region it describes and makes the slices below
    // in-bounds by construction.
    let parts_len = rec_num
        .checked_mul(PART_ENTRY)
        .ok_or("ARC parts table size overflow")?;
    let parts_end = rec_offset
        .checked_add(parts_len)
        .ok_or("ARC parts table offset overflow")?;
    let names_start = rec_offset
        .checked_add(rec_size)
        .ok_or("ARC name table offset overflow")?;
    let names_end = names_start
        .checked_add(str_size)
        .ok_or("ARC name table size overflow")?;
    let toc_end = names_end
        .checked_add(
            num_files
                .checked_mul(TOC_ENTRY)
                .ok_or("ARC TOC size overflow")?,
        )
        .ok_or("ARC TOC offset overflow")?;
    if parts_end > data.len() {
        return Err("ARC parts table overruns file".into());
    }
    if names_end > data.len() {
        return Err("ARC name table overruns file".into());
    }
    if toc_end > data.len() {
        return Err("ARC TOC overruns file".into());
    }

    // File parts: {offset, len_comp, len_decomp} x rec_num.
    let mut parts = Vec::with_capacity(rec_num);
    {
        let mut p = rec_offset;
        for _ in 0..rec_num {
            let offset = u32_at(data, p).ok_or("ARC parts overrun")?;
            let len_comp = u32_at(data, p + 4).ok_or("ARC parts overrun")?;
            let len_decomp = u32_at(data, p + 8).ok_or("ARC parts overrun")?;
            p += PART_ENTRY;
            parts.push((offset, len_comp, len_decomp));
        }
    }

    // File names: NUL-terminated strings inside the name table. Files without
    // any data carry a TOC entry but no name, so the name list is read until
    // the table is exhausted rather than up to num_files.
    let mut names = Vec::with_capacity(num_files);
    {
        let mut p = names_start;
        while p < names_end {
            let z = match data[p..names_end].iter().position(|&b| b == 0) {
                Some(z) => z,
                None => break,
            };
            names.push(String::from_utf8_lossy(&data[p..p + z]).into_owned());
            p += z + 1;
        }
    }

    // Table of contents: TOC_ENTRY bytes per file. Entries without data are
    // dropped so that they stay aligned with the name list (which likewise has
    // no entry for them); otherwise a zero-length file would shift every
    // following name onto the wrong TOC.
    let mut tocs = Vec::with_capacity(num_files);
    {
        let mut p = names_end;
        for _ in 0..num_files {
            let _type = u32_at(data, p).ok_or("ARC toc overrun")?;
            let _offset = u32_at(data, p + 4).ok_or("ARC toc overrun")?;
            let _len_comp = u32_at(data, p + 8).ok_or("ARC toc overrun")?;
            let len_decomp = u32_at(data, p + 12).ok_or("ARC toc overrun")?;
            let _unknown = u32_at(data, p + 16).ok_or("ARC toc overrun")?;
            let _file_time = u64_at(data, p + 20).ok_or("ARC toc overrun")?;
            let num_parts = u32_at(data, p + 28).ok_or("ARC toc overrun")?;
            let index = u32_at(data, p + 32).ok_or("ARC toc overrun")?;
            p += TOC_ENTRY;
            if len_decomp > 0 {
                tocs.push(Toc {
                    len_decomp,
                    num_parts,
                    index,
                });
            }
        }
    }
    if names.len() != tocs.len() {
        return Err(format!(
            "ARC name/TOC mismatch: {} names for {} files with data",
            names.len(),
            tocs.len()
        ));
    }

    Ok(ArcIndexData { parts, names, tocs })
}

/// Decompress one named entry from parsed index tables.
///
/// `data` is the whole archive buffer for [`parse_arc`], or a lazily-read
/// part for [`ArcIndex::get`].
fn entry_bytes(
    index: &ArcIndexData,
    name: &str,
    mut read_part: impl FnMut(u32, u32) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let toc = index
        .tocs
        .get(
            index
                .names
                .iter()
                .position(|n| n == name)
                .ok_or(format!("ARC file {name}: not in archive"))?,
        )
        .ok_or(format!("ARC file {name}: no TOC entry"))?;
    let parts_start = toc.index as usize;
    let parts_end = parts_start
        .checked_add(toc.num_parts as usize)
        .ok_or("ARC file {name}: parts index overflow")?;
    if parts_end > index.parts.len() {
        return Err(format!("ARC file {name}: parts index out of range"));
    }
    let file_parts = &index.parts[parts_start..parts_end];

    // The TOC's decompressed length must equal the sum of its parts'
    // decompressed lengths, and no single compressed part may exceed the
    // LZ4 expansion bound for its compressed size.
    let mut declared = 0u64;
    for &(_, pcomp, pdecomp) in file_parts {
        let pdecomp = pdecomp as u64;
        let pcomp = pcomp as u64;
        if pcomp != pdecomp
            && pdecomp
                > pcomp
                    .saturating_mul(LZ4_MAX_RATIO)
                    .saturating_add(LZ4_SLACK)
        {
            return Err(format!(
                "ARC file {name}: part expands beyond the {LZ4_MAX_RATIO}:1 LZ4 bound"
            ));
        }
        declared = declared
            .checked_add(pdecomp)
            .ok_or("ARC file {name}: part sizes overflow")?;
    }
    if declared != toc.len_decomp as u64 {
        return Err(format!(
            "ARC file {name}: TOC size {} does not match its parts ({declared})",
            toc.len_decomp
        ));
    }

    let mut out = Vec::with_capacity(toc.len_decomp as usize);
    for &(poff, pcomp, pdecomp) in file_parts {
        let chunk = read_part(poff, pcomp)?;
        if chunk.len() != pcomp as usize {
            return Err(format!("ARC file {name}: short part read"));
        }
        if pcomp == pdecomp {
            out.extend_from_slice(&chunk);
        } else {
            let decoded = block::decompress(&chunk, pdecomp as usize)
                .map_err(|e| format!("ARC file {name}: LZ4 decode failed: {e}"))?;
            if decoded.len() != pdecomp as usize {
                return Err(format!(
                    "ARC file {name}: part decompressed to {} bytes, expected {pdecomp}",
                    decoded.len()
                ));
            }
            out.extend_from_slice(&decoded);
        }
    }
    Ok(out)
}

/// Parse an ARC v3 archive (used for Text_EN.arc, Items.arc, ...).
pub fn parse_arc(data: &[u8]) -> Result<ArcArchive, String> {
    let index = parse_index(data)?;

    // The whole archive may not reconstruct more than the LZ4 expansion limit
    // applied to the input size: a hostile header must not be able to force
    // unbounded memory via overlapping parts or inflated sizes.
    let max_total = (data.len() as u64)
        .saturating_mul(LZ4_MAX_RATIO)
        .saturating_add(LZ4_SLACK);
    let mut total_reconstructed: u64 = 0;

    let mut entries = Vec::with_capacity(index.tocs.len());
    for name in &index.names {
        let data_out = entry_bytes(&index, name, |start, len_comp| {
            let start = start as usize;
            let end = start
                .checked_add(len_comp as usize)
                .ok_or("ARC part range overflow")?;
            if end > data.len() {
                return Err(format!("ARC file {name}: part data out of bounds"));
            }
            Ok(data[start..end].to_vec())
        })?;
        total_reconstructed = total_reconstructed
            .checked_add(data_out.len() as u64)
            .ok_or("ARC total reconstructed size overflow")?;
        if total_reconstructed > max_total {
            return Err("ARC total reconstructed size exceeds the LZ4 expansion bound".into());
        }
        entries.push(ArcEntry {
            name: name.clone(),
            data: data_out,
        });
    }

    Ok(ArcArchive { entries })
}

/// A lazy ARC v3 reader: only the index region (header, parts table, name
/// table, TOC) is held in memory; entry payloads are seeked and decompressed
/// on demand.
///
/// Used for large archives (e.g. Creatures.arc, ~460 MB) where materializing
/// every entry at load time would waste memory for the handful of files the
/// model needs (player cast animations).
pub struct ArcIndex {
    file: File,
    index: ArcIndexData,
}

impl ArcIndex {
    pub fn open(path: &Path) -> Result<ArcIndex, String> {
        let mut file = File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
        let len = file
            .metadata()
            .map_err(|e| format!("stat {}: {e}", path.display()))?
            .len();

        let mut header = [0u8; HEADER_SIZE];
        file.read_exact(&mut header)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        let num_files = u32_at(&header, 8).ok_or("ARC header truncated")? as usize;
        let rec_size = u32_at(&header, 16).ok_or("ARC header truncated")? as usize;
        let str_size = u32_at(&header, 20).ok_or("ARC header truncated")? as usize;
        let rec_offset = u32_at(&header, 24).ok_or("ARC header truncated")? as usize;

        let region_end = rec_offset
            .checked_add(rec_size)
            .and_then(|v| v.checked_add(str_size))
            .and_then(|v| {
                num_files
                    .checked_mul(TOC_ENTRY)
                    .and_then(|t| v.checked_add(t))
            })
            .ok_or("ARC index region size overflow")?;
        if region_end as u64 > len {
            return Err("ARC index region overruns file".into());
        }

        // Read the whole index region (header + parts table + names + TOC)
        // from the start of the file and parse it exactly like `parse_arc`.
        file.seek(SeekFrom::Start(0))
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        let mut region = vec![0u8; region_end];
        file.read_exact(&mut region)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        let index = parse_index(&region)?;
        Ok(ArcIndex { file, index })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index.names.iter().any(|n| n == name)
    }

    /// Decompress a named entry on demand.
    pub fn get(&self, name: &str) -> Result<Vec<u8>, String> {
        let mut file = &self.file;
        entry_bytes(&self.index, name, |start, len_comp| {
            let len_comp = len_comp as usize;
            let mut chunk = vec![0u8; len_comp];
            file.seek(SeekFrom::Start(start as u64))
                .map_err(|e| format!("ARC seek: {e}"))?;
            file.read_exact(&mut chunk)
                .map_err(|e| format!("ARC read: {e}"))?;
            Ok(chunk)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lz4_flex::block;

    /// Build a small, valid ARC v3 archive from raw file payloads.
    ///
    /// Mirrors the real format: empty payloads get a TOC entry with no data
    /// (and no name), non-empty ones get a stored-uncompressed part plus a
    /// name. Layout: header, parts table, name table, TOC, data.
    fn build_arc(payloads: &[&[u8]]) -> Vec<u8> {
        let num_files = payloads.len();
        let mut names = Vec::new();
        let mut toc = Vec::new();
        let mut part_index = 0usize;
        for (i, payload) in payloads.iter().enumerate() {
            if !payload.is_empty() {
                names.extend_from_slice(format!("file{i}").as_bytes());
                names.push(0);
            }
            let mut e = [0u8; TOC_ENTRY];
            e[0..4].copy_from_slice(&1u32.to_le_bytes());
            e[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            e[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            e[32..36].copy_from_slice(&(part_index as u32).to_le_bytes());
            if !payload.is_empty() {
                e[28..32].copy_from_slice(&1u32.to_le_bytes());
                part_index += 1;
            }
            toc.extend_from_slice(&e);
        }

        let rec_offset = 28usize;
        let rec_size = payloads.iter().filter(|p| !p.is_empty()).count() * PART_ENTRY;
        let names_start = rec_offset + rec_size;
        let str_size = names.len();
        let data_base = names_start + str_size + toc.len();

        let mut parts: Vec<(u32, u32, u32)> = Vec::new();
        let mut body = Vec::new();
        for (i, payload) in payloads.iter().enumerate() {
            if payload.is_empty() {
                continue;
            }
            let off = (data_base + body.len()) as u32;
            body.extend_from_slice(payload);
            parts.push((off, payload.len() as u32, payload.len() as u32));
            let base = i * TOC_ENTRY;
            toc[base + 8..base + 12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            toc[base + 12..base + 16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        }

        let mut out = Vec::new();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(num_files as u32).to_le_bytes());
        out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        out.extend_from_slice(&(rec_size as u32).to_le_bytes());
        out.extend_from_slice(&(str_size as u32).to_le_bytes());
        out.extend_from_slice(&(rec_offset as u32).to_le_bytes());
        assert_eq!(out.len(), rec_offset);
        for &(o, c, u) in &parts {
            out.extend_from_slice(&o.to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&names);
        out.extend_from_slice(&toc);
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn parses_valid_arc() {
        let arc = build_arc(&[b"hello world", b"", b"third payload"]);
        let parsed = parse_arc(&arc).expect("valid ARC parses");
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].name, "file0");
        assert_eq!(parsed.entries[0].data, b"hello world");
        assert_eq!(parsed.entries[1].name, "file2");
        assert_eq!(parsed.entries[1].data, b"third payload");
    }

    fn write_temp_arc(payloads: &[&[u8]]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("gdmm-arc-index-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("arc_{}.arc", std::process::id()));
        std::fs::write(&path, build_arc(payloads)).unwrap();
        path
    }

    #[test]
    fn arc_index_reads_entries_on_demand() {
        let path = write_temp_arc(&[b"hello world", b"", b"third payload"]);
        let index = ArcIndex::open(&path).expect("valid ARC index parses");
        assert!(index.contains("file0"));
        assert!(index.contains("file2"));
        assert!(!index.contains("file1"));
        assert!(!index.contains("missing"));
        assert_eq!(index.get("file0").unwrap(), b"hello world");
        assert_eq!(index.get("file2").unwrap(), b"third payload");
        let err = index.get("missing").expect_err("missing entry errors");
        assert!(err.contains("not in archive"), "{err}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn arc_index_decompresses_compressed_parts() {
        let payload = vec![0u8; 1 << 14];
        let compressed = block::compress(&payload);
        let mut arc = build_arc(&[b"x", &payload]);
        let toc_start = 28 + 2 * PART_ENTRY + "file0\0file1\0".len();
        let data_start = toc_start + 2 * TOC_ENTRY;
        // Rewrite the second file's part as compressed bytes and adjust the
        // TOC sizes, mirroring `parses_compressed_part` for two files.
        let part = 28 + PART_ENTRY;
        arc[part..part + 4].copy_from_slice(&(data_start as u32).to_le_bytes());
        arc[part + 4..part + 8].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
        arc[part + 8..part + 12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        arc[toc_start + TOC_ENTRY + 8..toc_start + TOC_ENTRY + 12]
            .copy_from_slice(&(compressed.len() as u32).to_le_bytes());
        arc[toc_start + TOC_ENTRY + 12..toc_start + TOC_ENTRY + 16]
            .copy_from_slice(&(payload.len() as u32).to_le_bytes());
        arc.truncate(data_start);
        arc.extend_from_slice(&compressed);

        let path = std::env::temp_dir().join(format!("arc_comp_{}.arc", std::process::id()));
        std::fs::write(&path, &arc).unwrap();
        let index = ArcIndex::open(&path).expect("compressed ARC index parses");
        assert_eq!(index.get("file1").unwrap(), payload);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn arc_index_rejects_truncated_file() {
        let path = std::env::temp_dir().join(format!("arc_bad_{}.arc", std::process::id()));
        std::fs::write(&path, [0u8; 10]).unwrap();
        assert!(ArcIndex::open(&path).is_err());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn parses_compressed_part() {
        let payload = vec![0u8; 1 << 14];
        let compressed = block::compress(&payload);
        assert!(compressed.len() < payload.len());

        // One file whose stored part is replaced with compressed bytes, with
        // the TOC sizes adjusted accordingly.
        let mut arc = build_arc(&[b"x"]);
        let toc_start = 28 + PART_ENTRY + "file0\0".len();
        let data_start = toc_start + TOC_ENTRY;
        let part = 28usize;
        arc[part..part + 4].copy_from_slice(&(data_start as u32).to_le_bytes());
        arc[part + 4..part + 8].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
        arc[part + 8..part + 12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        arc[toc_start + 8..toc_start + 12]
            .copy_from_slice(&(compressed.len() as u32).to_le_bytes());
        arc[toc_start + 12..toc_start + 16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        arc.truncate(data_start);
        arc.extend_from_slice(&compressed);

        let parsed = parse_arc(&arc).expect("compressed ARC parses");
        assert_eq!(parsed.entries[0].data, payload);
    }

    #[test]
    fn zero_length_entries_keep_name_toc_alignment() {
        let arc = build_arc(&[b"", b"first", b"", b"second", b""]);
        let parsed = parse_arc(&arc).expect("ARC with zero-length entries parses");
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].name, "file1");
        assert_eq!(parsed.entries[0].data, b"first");
        assert_eq!(parsed.entries[1].name, "file3");
        assert_eq!(parsed.entries[1].data, b"second");
    }

    #[test]
    fn truncated_header_errors() {
        assert!(parse_arc(&[]).is_err());
        assert!(parse_arc(&[0u8; 10]).is_err());
        assert!(parse_arc(&[0u8; 27]).is_err());
    }

    #[test]
    fn parts_table_overruns_file_errors() {
        let mut arc = build_arc(&[b"x"]);
        // rec_num claims far more parts than the file can hold.
        arc[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn name_table_overruns_file_errors() {
        let mut arc = build_arc(&[b"x"]);
        // str_size pushes the name table beyond the end of the file.
        arc[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn toc_overruns_file_errors() {
        let mut arc = build_arc(&[b"x"]);
        // num_files claims more TOC entries than the file can hold.
        arc[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn name_table_missing_terminator_errors() {
        let mut arc = build_arc(&[b"x"]);
        // Overwrite the NUL that terminates "file0".
        let names_start = 28 + PART_ENTRY;
        arc[names_start + 5] = b'a';
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn part_data_out_of_bounds_errors() {
        let mut arc = build_arc(&[b"x", b"y"]);
        // Point the second file's part past the end of the data.
        let part_off = 28 + PART_ENTRY;
        arc[part_off..part_off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn parts_index_out_of_range_errors() {
        let mut arc = build_arc(&[b"x", b"y"]);
        // Second TOC entry references a part index beyond the parts table.
        let toc_start = 28 + 2 * PART_ENTRY + "file0\0file1\0".len();
        arc[toc_start + TOC_ENTRY + 32..toc_start + TOC_ENTRY + 36]
            .copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn toc_size_mismatch_with_parts_errors() {
        let mut arc = build_arc(&[b"payload"]);
        // TOC claims a bigger decompressed size than the part provides.
        let toc_start = 28 + PART_ENTRY + "file0\0".len();
        arc[toc_start + 12..toc_start + 16].copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(parse_arc(&arc).is_err());
    }

    #[test]
    fn part_beyond_lz4_ratio_bound_errors() {
        let mut arc = build_arc(&[b"tiny"]);
        let toc_start = 28 + PART_ENTRY + "file0\0".len();
        let data_start = toc_start + TOC_ENTRY;
        let part = 28usize;
        // A single compressed part: 1 byte in, 1 MiB out is beyond 255:1.
        arc[part..part + 4].copy_from_slice(&(data_start as u32).to_le_bytes());
        arc[part + 4..part + 8].copy_from_slice(&1u32.to_le_bytes());
        arc[part + 8..part + 12].copy_from_slice(&(1u32 << 20).to_le_bytes());
        arc[toc_start + 8..toc_start + 12].copy_from_slice(&1u32.to_le_bytes());
        arc[toc_start + 12..toc_start + 16].copy_from_slice(&(1u32 << 20).to_le_bytes());
        arc.truncate(data_start);
        arc.push(0);
        let err = parse_arc(&arc).expect_err("ratio bound rejects the part");
        assert!(err.contains("LZ4 bound"), "{err}");
    }

    #[test]
    fn total_reconstructed_bound_errors() {
        // Overlapping parts may inflate the declared sizes, but the sum across
        // the whole archive must stay within the input-derived LZ4 bound.
        let payload = vec![0u8; 1 << 16];
        let compressed = block::compress(&payload);
        assert!(compressed.len() < payload.len());

        let num_files = 4usize;
        let names: Vec<u8> = (0..num_files)
            .flat_map(|i| format!("f{i}\0").into_bytes())
            .collect();
        let mut toc = Vec::new();
        for i in 0..num_files {
            let mut e = [0u8; TOC_ENTRY];
            e[0..4].copy_from_slice(&1u32.to_le_bytes());
            e[8..12].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
            e[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            e[28..32].copy_from_slice(&1u32.to_le_bytes());
            e[32..36].copy_from_slice(&(i as u32).to_le_bytes());
            toc.extend_from_slice(&e);
        }
        let rec_offset = 28usize;
        let rec_size = num_files * PART_ENTRY;
        let names_start = rec_offset + rec_size;
        let str_size = names.len();
        let data_start = names_start + str_size + toc.len();

        let mut arc = Vec::new();
        arc.extend_from_slice(&0u32.to_le_bytes());
        arc.extend_from_slice(&3u32.to_le_bytes());
        arc.extend_from_slice(&(num_files as u32).to_le_bytes());
        arc.extend_from_slice(&(num_files as u32).to_le_bytes());
        arc.extend_from_slice(&(rec_size as u32).to_le_bytes());
        arc.extend_from_slice(&(str_size as u32).to_le_bytes());
        arc.extend_from_slice(&(rec_offset as u32).to_le_bytes());
        // Every file references the same compressed bytes, overlapping.
        for _ in 0..num_files {
            arc.extend_from_slice(&(data_start as u32).to_le_bytes());
            arc.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            arc.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        }
        arc.extend_from_slice(&names);
        arc.extend_from_slice(&toc);
        arc.extend_from_slice(&compressed);
        assert_eq!(data_start, 28 + rec_size + names.len() + toc.len());

        let err = parse_arc(&arc).expect_err("archive-wide bound rejects overlap inflation");
        assert!(err.contains("reconstructed"), "{err}");
    }
}
