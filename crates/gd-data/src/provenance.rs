//! Data provenance: file hashes, game version detection, and the rendered
//! provenance block emitted by every data import.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use sha2::{Digest, Sha256};

/// SHA-256 of `bytes` as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Raw SHA-256 of `bytes`.
pub fn sha256_raw(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// SHA-256 of a file's bytes as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    Ok(sha256_hex(&bytes))
}

/// Steam app ids of the base game and its expansions. The base game id
/// locates the install; the buildid of that app identifies the exact build.
pub const BASE_APPID: u32 = 219_990;

/// Version of the Steam `appmanifest_<appid>.acf` keys the build is tracked
/// under. `publicbuildid` is preferred; older manifests only carry `buildid`.
/// Parse a Steam appmanifest file for the build-identifying keys.
/// The format is a simple `"key" "value"` line grammar; keys nest under
/// quoted section headers which are ignored. `publicbuildid` is preferred
/// over `buildid` when both are present.
pub fn steam_buildid(manifest: &str) -> Option<String> {
    let mut buildid = None;
    let mut publicbuildid = None;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('"') {
            continue;
        }
        let mut tokens = trimmed.split('"').filter(|t| !t.trim().is_empty());
        let (Some(key), Some(value)) = (tokens.next(), tokens.next()) else {
            continue;
        };
        match key {
            "buildid" | "publicbuildid" => {
                let slot = if key == "publicbuildid" {
                    &mut publicbuildid
                } else {
                    &mut buildid
                };
                if slot.is_none() {
                    *slot = Some(value.to_string());
                }
            }
            _ => {}
        }
    }
    publicbuildid.or(buildid)
}

/// Version string from a PE image's `VS_VERSION_INFO` resource
/// (`FileVersion` field), if the binary carries one. The installed binaries
/// only ship a stub version resource, so callers should fall back to
/// [`steam_buildid`] and then "unknown".
pub fn pe_file_version(path: &Path) -> Result<Option<String>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    Ok(pe_file_version_bytes(&bytes))
}

fn pe_file_version_bytes(data: &[u8]) -> Option<String> {
    let pe_offset = u32_at(data, 0x3C)? as usize;
    if data.get(pe_offset..pe_offset + 4)? != b"PE\0\0" {
        return None;
    }
    let num_sections = u16_at(data, pe_offset + 6)? as usize;
    let opt_magic = u16_at(data, pe_offset + 24)?;
    let opt_size = u16_at(data, pe_offset + 20)? as usize;
    // Data directories: PE32 starts at +96, PE32+ at +112; resources are the
    // third entry (index 2).
    let dd = match opt_magic {
        0x10b => pe_offset + 24 + 96,
        0x20b => pe_offset + 24 + 112,
        _ => return None,
    };
    let res_rva = u32_at(data, dd + 2 * 8)? as usize;
    let sections = PeSections::new(data, pe_offset + 24 + opt_size, num_sections)?;
    let root = sections.to_offset(res_rva)?;
    for (type_id, type_off) in resource_entries(data, root) {
        if type_id != 16 {
            continue; // RT_VERSION
        }
        let lang_off = sections.to_offset(res_rva + type_off as usize)?;
        for (_, lang_off2) in resource_entries(data, lang_off) {
            let desc_off = sections.to_offset(res_rva + lang_off2 as usize)?;
            let (data_rva, size) = (
                u32_at(data, desc_off)? as usize,
                u32_at(data, desc_off + 4)? as usize,
            );
            if size == 0 {
                continue;
            }
            let vs_off = sections.to_offset(data_rva)?;
            let vs = data.get(vs_off..vs_off + size)?;
            if let Some(v) = vs_version_info(vs) {
                return Some(v);
            }
        }
    }
    None
}

struct PeSections {
    /// (virtual_address, raw_offset, virtual_size, raw_size)
    table: Vec<(usize, usize, usize, usize)>,
}

impl PeSections {
    fn new(data: &[u8], table_off: usize, count: usize) -> Option<Self> {
        let mut table = Vec::with_capacity(count);
        for i in 0..count {
            let e = table_off + i * 40;
            table.push((
                u32_at(data, e + 12)? as usize,
                u32_at(data, e + 20)? as usize,
                u32_at(data, e + 8)? as usize,
                u32_at(data, e + 16)? as usize,
            ));
        }
        Some(Self { table })
    }

    fn to_offset(&self, rva: usize) -> Option<usize> {
        self.table
            .iter()
            .find(|(va, _, vsz, rawsz)| *va <= rva && rva < va + vsz.max(rawsz))
            .map(|(va, raw, _, _)| raw + (rva - va))
    }
}

/// Resource directory entries as (name_or_id, offset_to_child_or_data).
fn resource_entries(data: &[u8], dir_off: usize) -> Vec<(u32, u32)> {
    let count = (u16_at(data, dir_off + 12).unwrap_or(0) + u16_at(data, dir_off + 14).unwrap_or(0))
        as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = dir_off + 16 + i * 8;
        let (Some(name_id), Some(child)) = (u32_at(data, e), u32_at(data, e + 4)) else {
            break;
        };
        out.push((name_id, child & 0x7FFF_FFFF));
    }
    out
}

/// Extract `FileVersion` (e.g. "1.3.0.2") from a `VS_VERSION_INFO` blob.
fn vs_version_info(vs: &[u8]) -> Option<String> {
    let total = u16_at(vs, 0)? as usize;
    let vs = vs.get(..total.min(vs.len()))?;
    let value_len = u16_at(vs, 2)? as usize;
    if value_len < 52 {
        return None;
    }
    let value_off = (6 + 16 + 3) & !3;
    if u32_at(vs, value_off)? != 0xFEEF_04BD {
        return None;
    }
    let (ms, ls) = (u32_at(vs, value_off + 8)?, u32_at(vs, value_off + 12)?);
    Some(format!(
        "{}.{}.{}.{}",
        ms >> 16,
        ms & 0xFFFF,
        ls >> 16,
        ls & 0xFFFF
    ))
}

fn u16_at(data: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(p..p + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(p..p + 4)?.try_into().ok()?))
}

/// One loaded data file: the archive tag, its path, and its SHA-256.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DataFile {
    pub tag: String,
    pub path: String,
    pub sha256: String,
}

impl DataFile {
    pub fn hash(tag: &str, path: &Path) -> Option<DataFile> {
        if !path.is_file() {
            return None;
        }
        Some(DataFile {
            tag: tag.to_string(),
            path: path.display().to_string(),
            sha256: sha256_file(path).ok()?,
        })
    }
}

/// The full provenance block of a data import: game version + executable
/// hash, one SHA-256 per loaded .arz/.arc, the detected expansion set, and
/// record counts by template.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DataProvenance {
    /// Game version string: PE resource version, Steam buildid, or "unknown".
    pub game_version: String,
    /// Where `game_version` came from: "pe-resource", "steam-manifest", or
    /// "none".
    pub version_source: String,
    /// SHA-256 of the game executable.
    pub exe_sha256: String,
    /// Loaded .arz databases, in load order.
    pub arz: Vec<DataFile>,
    /// Loaded .arc text archives, in load order.
    pub arcs: Vec<DataFile>,
    /// Expansion set label, e.g. "base+GDX1+GDX2+GDX3(FoA)".
    pub expansions: String,
    /// Record counts by template (type_name), sorted by template name.
    pub records_by_template: BTreeMap<String, usize>,
    /// Total number of records across all loaded databases.
    pub total_records: usize,
    /// Parse/normalization errors with the failing record path and reason.
    pub parse_errors: Vec<String>,
}

impl DataProvenance {
    /// Stable fingerprint of the loaded data: SHA-256 of the sorted
    /// `tag:sha256` lines of every loaded archive plus the executable hash.
    pub fn fingerprint(&self) -> String {
        let mut lines: Vec<String> = self
            .arz
            .iter()
            .chain(self.arcs.iter())
            .map(|f| format!("{}:{}", f.tag, f.sha256))
            .collect();
        lines.push(format!("exe:{}", self.exe_sha256));
        lines.sort();
        sha256_hex(lines.join("\n").as_bytes())
    }

    /// The provenance block as text.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "== provenance ==");
        let _ = writeln!(
            out,
            "game version: {} (source: {})",
            self.game_version, self.version_source
        );
        let _ = writeln!(out, "executable sha256: {}", self.exe_sha256);
        let _ = writeln!(out, "data fingerprint: {}", self.fingerprint());
        for f in &self.arz {
            let _ = writeln!(out, "arz {:5} {}", f.tag, f.sha256);
        }
        for f in &self.arcs {
            let _ = writeln!(out, "arc {:5} {}", f.tag, f.sha256);
        }
        let _ = writeln!(out, "expansions: {}", self.expansions);
        let _ = writeln!(out, "records: {}", self.total_records);
        for (template, count) in &self.records_by_template {
            let label = if template.is_empty() {
                "<empty>"
            } else {
                template
            };
            let _ = writeln!(out, "  {label:32} {count}");
        }
        if !self.parse_errors.is_empty() {
            let _ = writeln!(out, "parse errors: {}", self.parse_errors.len());
            for e in &self.parse_errors {
                let _ = writeln!(out, "  {e}");
            }
        }
        out
    }
}

/// Relative game paths of the executable candidates (root launcher, then the
/// 64-bit game binary) in preference order.
pub const EXECUTABLES: [&str; 2] = ["x64/Grim Dawn.exe", "Grim Dawn.exe"];

/// Build a provenance block for a game directory: hash every listed data
/// file, detect the game version (PE resource, then Steam buildid, then
/// "unknown"), and label the detected expansion set.
pub fn collect<P: AsRef<Path>>(
    game_dir: &Path,
    arz_files: &[(&str, P)],
    arc_files: &[(&str, P)],
) -> DataProvenance {
    let (game_version, version_source) = detect_version(game_dir);
    let mut provenance = DataProvenance {
        game_version,
        version_source: version_source.to_string(),
        exe_sha256: String::new(),
        expansions: expansion_set(game_dir),
        ..Default::default()
    };
    for (tag, path) in arz_files {
        if let Some(f) = DataFile::hash(tag, path.as_ref()) {
            provenance.arz.push(f);
        }
    }
    for (tag, path) in arc_files {
        if let Some(f) = DataFile::hash(tag, path.as_ref()) {
            provenance.arcs.push(f);
        }
    }
    provenance.exe_sha256 = sha256_file(&game_dir.join(EXECUTABLES[0]))
        .or_else(|_| sha256_file(&game_dir.join(EXECUTABLES[1])))
        .unwrap_or_default();
    provenance
}

/// Game version detection: the executable's PE version resource if it carries
/// one, otherwise the Steam manifest buildid of the base app, otherwise
/// "unknown".
fn detect_version(game_dir: &Path) -> (String, &'static str) {
    for rel in EXECUTABLES {
        let path = game_dir.join(rel);
        if let Ok(Some(version)) = pe_file_version(&path) {
            return (version, "pe-resource");
        }
    }
    let steam_apps = game_dir
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join(format!("appmanifest_{BASE_APPID}.acf")));
    if let Some(manifest_path) = steam_apps
        && manifest_path.is_file()
        && let Ok(manifest) = std::fs::read_to_string(&manifest_path)
        && let Some(buildid) = steam_buildid(&manifest)
    {
        return (format!("steam-build-{buildid}"), "steam-manifest");
    }
    ("unknown".to_string(), "none")
}

/// Expansion set label from the presence of each expansion database.
pub fn expansion_set(game_dir: &Path) -> String {
    let mut out = String::from("base");
    if game_dir.join("gdx1/database/GDX1.arz").is_file() {
        out.push_str("+GDX1");
    }
    if game_dir.join("gdx2/database/GDX2.arz").is_file() {
        out.push_str("+GDX2");
    }
    if game_dir.join("gdx3/database/GDX3.arz").is_file() {
        out.push_str("+GDX3(FoA)");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_of_file_matches_bytes() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("gdmm-sha-test-{}.bin", std::process::id()));
        std::fs::write(&path, b"file content").unwrap();
        let digest = sha256_file(&path).unwrap();
        assert_eq!(digest, sha256_hex(b"file content"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn steam_buildid_reads_publicbuildid_preferring_it() {
        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"219990\"\n\t\"buildid\"\t\t\"123\"\n\t\"publicbuildid\"\t\t\"456\"\n}";
        assert_eq!(steam_buildid(manifest).as_deref(), Some("456"));
        let minimal = "\"buildid\"\t\t\"24512838\"";
        assert_eq!(steam_buildid(minimal).as_deref(), Some("24512838"));
        assert_eq!(steam_buildid("no build here"), None);
    }

    #[test]
    fn pe_version_resources_parse() {
        // A minimal PE32 image with an RT_VERSION resource. Layout: DOS
        // header, PE header, one section, then the resource tree and the
        // version blob in the section's raw data.
        const SECTION_RAW: usize = 0x400;
        const RES_RVA: u32 = 0x1000;

        // VS_VERSIONINFO with FileVersion = 1.2.3.4.
        fn version_blob() -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&0x4Eu16.to_le_bytes()); // wLength (fixed below)
            v.extend_from_slice(&52u16.to_le_bytes()); // wValueLength
            v.extend_from_slice(&0u16.to_le_bytes()); // wType
            v.extend_from_slice(b"VS_VERSION_INFO\0");
            let value_off = (6 + 16 + 3) & !3;
            while v.len() < value_off {
                v.push(0);
            }
            v.extend_from_slice(&0xFEEF_04BDu32.to_le_bytes()); // signature
            v.extend_from_slice(&[0u8; 4]);
            v.extend_from_slice(&((1u32 << 16) | 2).to_le_bytes()); // MS: 1.2
            v.extend_from_slice(&((3u32 << 16) | 4).to_le_bytes()); // LS: 3.4
            v.extend_from_slice(&[0u8; 36]);
            let wlen = v.len() as u16;
            v[0..2].copy_from_slice(&wlen.to_le_bytes());
            v
        }

        let blob = version_blob();
        let mut exe = vec![0u8; SECTION_RAW + 0x200];
        // The PE32 optional header is 0xE0 bytes; the resource data directory
        // lives at 0x80 (PE) + 24 (COFF) + 0xE0 + 96 + 16 = 0x1D8.
        let mut pe = vec![0u8; 0x200];
        // DOS header.
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        // PE signature + COFF header.
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x14Cu16.to_le_bytes()); // machine
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // number of sections
        pe[0x94..0x96].copy_from_slice(&0xE0u16.to_le_bytes()); // optional header size
        // Optional header (PE32), magic at 0x98.
        pe[0x98..0x9A].copy_from_slice(&0x10Bu16.to_le_bytes());
        // Data directory 2 (resources) at 0x98 + 96 + 16.
        let dd = 0x98 + 96 + 16;
        pe[dd..dd + 4].copy_from_slice(&RES_RVA.to_le_bytes());
        pe[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
        // Section table at 0x98 + 0xE0.
        let st = 0x98 + 0xE0;
        pe[st..st + 8].copy_from_slice(b".rsrc\0\0\0");
        pe[st + 8..st + 12].copy_from_slice(&0x200u32.to_le_bytes()); // virtual size
        pe[st + 12..st + 16].copy_from_slice(&RES_RVA.to_le_bytes()); // virtual address
        pe[st + 16..st + 20].copy_from_slice(&0x200u32.to_le_bytes()); // raw size
        pe[st + 20..st + 24].copy_from_slice(&(SECTION_RAW as u32).to_le_bytes()); // raw offset
        exe[..pe.len()].copy_from_slice(&pe);

        // Type directory at SECTION_RAW: one entry, type 16 (RT_VERSION).
        exe[SECTION_RAW + 14..SECTION_RAW + 16].copy_from_slice(&1u16.to_le_bytes());
        exe[SECTION_RAW + 16..SECTION_RAW + 20].copy_from_slice(&16u32.to_le_bytes());
        exe[SECTION_RAW + 20..SECTION_RAW + 24].copy_from_slice(&0x8000_0020u32.to_le_bytes()); // child dir at +0x20
        // Language directory at +0x20: one entry, id 0.
        exe[SECTION_RAW + 0x20 + 14..SECTION_RAW + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
        exe[SECTION_RAW + 0x20 + 16..SECTION_RAW + 0x20 + 20].copy_from_slice(&0u32.to_le_bytes());
        exe[SECTION_RAW + 0x20 + 20..SECTION_RAW + 0x20 + 24]
            .copy_from_slice(&0x8000_0040u32.to_le_bytes()); // data entry at +0x40
        // Data entry at +0x40 -> blob at RVA 0x1100 (raw SECTION_RAW + 0x100).
        exe[SECTION_RAW + 0x40..SECTION_RAW + 0x44].copy_from_slice(&0x1100u32.to_le_bytes());
        exe[SECTION_RAW + 0x44..SECTION_RAW + 0x48]
            .copy_from_slice(&(blob.len() as u32).to_le_bytes());
        exe[SECTION_RAW + 0x100..SECTION_RAW + 0x100 + blob.len()].copy_from_slice(&blob);

        assert_eq!(pe_file_version_bytes(&exe).as_deref(), Some("1.2.3.4"));
        assert_eq!(pe_file_version_bytes(&[0u8; 0x100]), None);
        assert_eq!(pe_file_version_bytes(&[]), None);
    }

    #[test]
    fn fingerprint_is_stable_and_order_independent() {
        let mk = |hashes: Vec<(&str, &str)>| {
            let mut p = DataProvenance {
                arz: hashes
                    .iter()
                    .map(|(t, h)| DataFile {
                        tag: t.to_string(),
                        path: String::new(),
                        sha256: h.to_string(),
                    })
                    .collect(),
                ..Default::default()
            };
            p.arz.sort_by(|a, b| a.tag.cmp(&b.tag));
            p
        };
        let a = mk(vec![("root", "aaa"), ("gdx1", "bbb")]);
        let b = mk(vec![("gdx1", "bbb"), ("root", "aaa")]);
        assert_eq!(a.fingerprint(), b.fingerprint());
    }
}
