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
/// hash, one SHA-256 per loaded.arz/.arc, the detected expansion set, and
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
    /// Loaded.arz databases, in load order.
    pub arz: Vec<DataFile>,
    /// Loaded.arc text archives, in load order.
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
