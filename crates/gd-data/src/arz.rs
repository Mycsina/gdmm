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
) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut p = 0usize;
    while let (Some(a), Some(b)) = (data.get(p..p + 2), data.get(p + 2..p + 4)) {
        let (typ, count) = (
            i16::from_le_bytes(a.try_into().unwrap()),
            u16::from_le_bytes(b.try_into().unwrap()),
        );
        p += 4;
        let name_idx = match u32_at(data, p) {
            Some(v) => v,
            None => break,
        };
        p += 4;
        let name = strings
            .get(name_idx as usize)
            .cloned()
            .unwrap_or_else(|| format!("<string {name_idx}>"));
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let v = match u32_at(data, p) {
                Some(v) => v,
                None => {
                    errors.push(format!("{path}: field {name} overruns record data"));
                    break;
                }
            };
            p += 4;
            values.push(match typ {
                1 => FieldValue::Float(f32::from_bits(v)),
                2 => match strings.get(v as usize) {
                    Some(s) => FieldValue::Str(s.clone()),
                    None => FieldValue::Str(format!("<string {v}>")),
                },
                _ => FieldValue::UInt(v),
            });
        }
        fields.push(Field { name, values });
    }
    fields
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
            Vec::new()
        } else if end > data.len() {
            errors.push(format!("{path}: record data out of bounds"));
            Vec::new()
        } else if e.uncomp as u64 > e.comp as u64 * LZ4_MAX_RATIO + LZ4_SLACK {
            errors.push(format!(
                "{path}: record expands beyond the {LZ4_MAX_RATIO}:1 LZ4 bound"
            ));
            Vec::new()
        } else {
            match block::decompress(&data[start..end], e.uncomp as usize) {
                Ok(v) if v.len() == e.uncomp as usize => v,
                Ok(v) => {
                    errors.push(format!(
                        "{path}: record decompressed to {} bytes, expected {}",
                        v.len(),
                        e.uncomp
                    ));
                    Vec::new()
                }
                Err(err) => {
                    errors.push(format!("{path}: LZ4 decode failed: {err}"));
                    Vec::new()
                }
            }
        };
        decompressed_bytes += uncompressed.len() as u64;
        let fields = parse_fields(&uncompressed, &strings, &path, &mut errors);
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
