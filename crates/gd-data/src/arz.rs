use crate::record::{Field, FieldValue, Record};
use lz4_flex::block;

/// Byte offsets of the ARZ v3 header fields (24 bytes total).
const HEADER_LEN: usize = 24;
/// The LZ4 data of each record starts `DATA_SKIP` bytes after the record's
/// `offset`, i.e. right after the file header (verified: chunks are contiguous
/// and the first chunk starts at byte 24).
const DATA_SKIP: u64 = 24;
/// Maximum expansion ratio of the LZ4 block format. A record whose declared
/// decompressed size exceeds this relative to its compressed size is malformed
/// and must not trigger a huge allocation.
const LZ4_MAX_RATIO: u64 = 255;
const LZ4_SLACK: u64 = 4096;
/// Minimum size in bytes of a record table entry: path index, length-prefixed
/// type name (possibly empty), the three sizes and the trailing metadata.
const MIN_RECORD_ENTRY: usize = 28;

pub struct ArzStats {
    pub string_count: usize,
    pub decompressed_bytes: u64,
    pub errors: Vec<String>,
}

pub struct ArzDatabase {
    pub records: Vec<Record>,
    pub stats: ArzStats,
}

fn u16_at(data: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(p..p + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(p..p + 4)?.try_into().ok()?))
}

fn read_checked_string(data: &[u8], p: &mut usize) -> Option<String> {
    let len = u32_at(data, *p)? as usize;
    *p += 4;
    let s = data.get(*p..*p + len)?;
    *p += len;
    Some(String::from_utf8_lossy(s).into_owned())
}

/// Parse a string table: repeated blocks of {u32 count, count x length-prefixed strings}.
fn parse_string_table(data: &[u8]) -> Result<Vec<String>, String> {
    let mut strings = Vec::new();
    let mut p = 0usize;
    while p < data.len() {
        if data.len() - p < 4 {
            return Err("truncated string table block header".into());
        }
        let count = u32_at(data, p).unwrap() as usize;
        p += 4;
        // Every string needs at least 4 bytes (its length prefix), so a count
        // larger than what the remaining bytes could possibly hold is bogus.
        if count > (data.len() - p) / 4 {
            return Err("string table block count exceeds its data".into());
        }
        for _ in 0..count {
            let s = read_checked_string(data, &mut p)
                .ok_or_else(|| "string table overruns its declared size".to_string())?;
            strings.push(s);
        }
    }
    Ok(strings)
}

struct TableEntry {
    path_idx: u32,
    type_name: String,
    offset: u32,
    comp: u32,
    uncomp: u32,
}

fn parse_record_table(
    data: &[u8],
    start: usize,
    count: usize,
    strings: &[String],
) -> Result<Vec<TableEntry>, String> {
    if start > data.len() {
        return Err("record table starts past the end of the file".into());
    }
    // Every entry occupies at least MIN_RECORD_ENTRY bytes, so a count larger
    // than the remaining data can describe is bogus and must not drive a huge
    // allocation.
    if count > (data.len() - start) / MIN_RECORD_ENTRY {
        return Err(format!(
            "record table count {count} exceeds the data available for it"
        ));
    }
    let mut out = Vec::with_capacity(count);
    let mut p = start;
    for _ in 0..count {
        let path_idx = u32_at(data, p).ok_or("record table overrun (path index)")?;
        p += 4;
        let type_name =
            read_checked_string(data, &mut p).ok_or("record table overrun (type name)")?;
        if type_name.len() > 1024 {
            return Err(format!(
                "implausible record type name length {}",
                type_name.len()
            ));
        }
        let offset = u32_at(data, p).ok_or("record table overrun (offset)")?;
        let comp = u32_at(data, p + 4).ok_or("record table overrun (comp)")?;
        let uncomp = u32_at(data, p + 8).ok_or("record table overrun (uncomp)")?;
        p += 12;
        // 8 bytes of record metadata (hash + offset of a secondary index); unused.
        p += 8;
        if path_idx as usize >= strings.len() {
            return Err(format!("record path index {path_idx} out of range"));
        }
        out.push(TableEntry {
            path_idx,
            type_name,
            offset,
            comp,
            uncomp,
        });
    }
    Ok(out)
}

fn parse_fields(
    data: &[u8],
    strings: &[String],
    path: &str,
    errors: &mut Vec<String>,
) -> (Vec<Field>, bool) {
    let mut fields = Vec::new();
    let mut had_error = false;
    let mut p = 0usize;
    while p < data.len() {
        let (Some(a), Some(b)) = (data.get(p..p + 2), data.get(p + 2..p + 4)) else {
            errors.push(format!("{path}: truncated field header at offset {p}"));
            had_error = true;
            break;
        };
        let (typ, count) = (
            i16::from_le_bytes(a.try_into().unwrap()),
            u16::from_le_bytes(b.try_into().unwrap()),
        );
        p += 4;
        let name_idx = match u32_at(data, p) {
            Some(v) => v,
            None => {
                errors.push(format!("{path}: truncated field name index at offset {p}"));
                had_error = true;
                break;
            }
        };
        p += 4;
        let name = match strings.get(name_idx as usize) {
            Some(s) => s.clone(),
            None => {
                errors.push(format!("{path}: field name index {name_idx} out of range"));
                had_error = true;
                format!("<string {name_idx}>")
            }
        };
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let v = match u32_at(data, p) {
                Some(v) => v,
                None => {
                    errors.push(format!("{path}: field {name} overruns record data"));
                    had_error = true;
                    break;
                }
            };
            p += 4;
            values.push(match typ {
                1 => FieldValue::Float(f32::from_bits(v)),
                2 => match strings.get(v as usize) {
                    Some(s) => FieldValue::Str(s.clone()),
                    None => {
                        errors.push(format!(
                            "{path}: field {name} string index {v} out of range"
                        ));
                        had_error = true;
                        FieldValue::Str(format!("<string {v}>"))
                    }
                },
                _ => FieldValue::UInt(v),
            });
        }
        fields.push(Field { name, values });
    }
    (fields, had_error)
}

pub fn parse_arz(data: &[u8]) -> Result<ArzDatabase, String> {
    if data.len() < HEADER_LEN {
        return Err("file too small for ARZ header".into());
    }
    let unknown = u16_at(data, 0).unwrap();
    let version = u16_at(data, 2).unwrap();
    let record_table_start = u32_at(data, 4).unwrap() as u64;
    let record_table_count = u32_at(data, 12).unwrap();
    let string_table_start = u32_at(data, 16).unwrap() as u64;
    let string_table_size = u32_at(data, 20).unwrap() as u64;
    if unknown != 2 || version != 3 {
        return Err(format!(
            "unsupported ARZ header: unknown={unknown} version={version}"
        ));
    }
    let str_end = string_table_start
        .checked_add(string_table_size)
        .ok_or("string table offsets overflow")?;
    if str_end > data.len() as u64 {
        return Err(format!(
            "string table overruns file: end={str_end} len={}",
            data.len()
        ));
    }
    let strings = parse_string_table(&data[string_table_start as usize..str_end as usize])?;
    let entries = parse_record_table(
        data,
        record_table_start as usize,
        record_table_count as usize,
        &strings,
    )?;

    let mut records = Vec::with_capacity(entries.len());
    let mut errors = Vec::new();
    let mut decompressed_bytes = 0u64;

    for e in entries {
        let start = e.offset as u64 + DATA_SKIP;
        let end = start + e.comp as u64;
        let (start, end) = (start as usize, end as usize);
        let path = strings[e.path_idx as usize].clone();
        let uncompressed = if e.comp == 0 {
            if e.uncomp != 0 {
                errors.push(format!(
                    "{path}: zero compressed bytes with non-zero uncompressed length {}",
                    e.uncomp
                ));
                continue;
            }
            Vec::new()
        } else if end > data.len() {
            errors.push(format!("{path}: record data out of bounds"));
            continue;
        } else if e.uncomp as u64 > e.comp as u64 * LZ4_MAX_RATIO + LZ4_SLACK {
            errors.push(format!(
                "{path}: record expands beyond the {LZ4_MAX_RATIO}:1 LZ4 bound"
            ));
            continue;
        } else {
            match block::decompress(&data[start..end], e.uncomp as usize) {
                Ok(v) if v.len() == e.uncomp as usize => v,
                Ok(v) => {
                    errors.push(format!(
                        "{path}: record decompressed to {} bytes, expected {}",
                        v.len(),
                        e.uncomp
                    ));
                    continue;
                }
                Err(err) => {
                    errors.push(format!("{path}: LZ4 decode failed: {err}"));
                    continue;
                }
            }
        };
        decompressed_bytes += uncompressed.len() as u64;
        let (fields, had_error) = parse_fields(&uncompressed, &strings, &path, &mut errors);
        if had_error {
            continue;
        }
        records.push(Record {
            path,
            type_name: e.type_name,
            fields,
        });
    }

    Ok(ArzDatabase {
        records,
        stats: ArzStats {
            string_count: strings.len(),
            decompressed_bytes,
            errors,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_arz(strings: &[&str], entries: &[(&str, &str, Vec<u8>, u32)]) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_LEN];
        let mut table = Vec::new();
        for (path, type_name, compressed, uncomp) in entries {
            let path_idx = strings.iter().position(|s| s == path).unwrap() as u32;
            let data_offset = (out.len() - DATA_SKIP as usize) as u32;
            out.extend_from_slice(compressed);
            table.extend_from_slice(&path_idx.to_le_bytes());
            table.extend_from_slice(&(type_name.len() as u32).to_le_bytes());
            table.extend_from_slice(type_name.as_bytes());
            table.extend_from_slice(&data_offset.to_le_bytes());
            table.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            table.extend_from_slice(&uncomp.to_le_bytes());
            table.extend_from_slice(&[0u8; 8]);
        }
        let record_table_start = out.len() as u32;
        let record_table_size = table.len() as u32;
        out.extend_from_slice(&table);

        let string_table_start = out.len() as u32;
        let mut str_table = Vec::new();
        str_table.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        for s in strings {
            str_table.extend_from_slice(&(s.len() as u32).to_le_bytes());
            str_table.extend_from_slice(s.as_bytes());
        }
        let string_table_size = str_table.len() as u32;
        out.extend_from_slice(&str_table);

        out[0..2].copy_from_slice(&2u16.to_le_bytes());
        out[2..4].copy_from_slice(&3u16.to_le_bytes());
        out[4..8].copy_from_slice(&record_table_start.to_le_bytes());
        out[8..12].copy_from_slice(&record_table_size.to_le_bytes());
        out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        out[16..20].copy_from_slice(&string_table_start.to_le_bytes());
        out[20..24].copy_from_slice(&string_table_size.to_le_bytes());
        out
    }

    #[test]
    fn corrupt_lz4_record_is_not_emitted_as_empty_record() {
        let mut field_bytes = Vec::new();
        field_bytes.extend_from_slice(&1i16.to_le_bytes()); // Float
        field_bytes.extend_from_slice(&1u16.to_le_bytes()); // count = 1
        field_bytes.extend_from_slice(&2u32.to_le_bytes()); // name_idx = "characterLife"
        field_bytes.extend_from_slice(&100.0f32.to_bits().to_le_bytes());
        let good_comp = block::compress(&field_bytes);
        let bad_comp = vec![0xFF, 0xFF, 0xFF, 0xFF];

        let raw = build_arz(
            &["records/good.dbr", "records/corrupt.dbr", "characterLife"],
            &[
                (
                    "records/good.dbr",
                    "Item",
                    good_comp,
                    field_bytes.len() as u32,
                ),
                ("records/corrupt.dbr", "Item", bad_comp, 64),
            ],
        );
        let db = parse_arz(&raw).unwrap();
        assert_eq!(db.records.len(), 1);
        assert_eq!(db.records[0].path, "records/good.dbr");
        assert_eq!(db.stats.errors.len(), 1);
        assert!(db.stats.errors[0].contains("records/corrupt.dbr"));
    }
}
