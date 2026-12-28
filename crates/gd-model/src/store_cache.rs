//! On-disk cache of the parsed [`Store`], keyed by the data fingerprint.
//!
//! Every process that loads the game database set re-parses the `.arz`/
//! `.arc` archives (~82k records, minutes); the parsed store is identical as
//! long as the underlying data files are unchanged, so it is cached on disk
//! and reused across processes and runs.
//!
//! Cache key: SHA-256 over the canonical lines of
//! - the data fingerprint (`DataProvenance::fingerprint`: SHA-256 of
//!   the sorted `tag:sha256` lines of every loaded `.arz`/`.arc` plus the
//!   game executable),
//! - the detected expansion set,
//! - the game version string,
//! - the compact flag (compact loads drop zero-valued scalar fields, so a
//!   compact store and a full store are different objects),
//! - [`STORE_CACHE_VERSION`] (bumped whenever the serialized Store schema
//!   changes).
//!
//! A changed input names a different file, so the old file is never
//! consulted: invalidation is re-parse-by-construction. The cache file is
//! `store-{key}.bin` in the cache directory.
//!
//! File format: a self-authenticating envelope around a bincode payload:
//! `MAGIC + format_version + key_prefix + payload_len + sha256(payload) +
//! payload`. The decoder verifies the envelope *before* running bincode, so
//! a truncated, corrupted, or tampered file is rejected without ever
//! decoding untrusted bytes (a raw bincode decoder would honor an
//! adversarial collection-length field by allocating before any byte-limit
//! check). A rejected file is a cache miss: the load re-parses and
//! overwrites the file, healing it.
//!
//! Writes are atomic (temp file in the same directory + fsync + rename), so
//! concurrent processes loading the same store never observe a partial file;
//! the last writer wins with identical content.
//!
//! Cache directory: `$GDMM_CACHE_DIR` when set, else `~/Library/Caches/gdmm`
//! on macOS, else `$XDG_CACHE_HOME/gdmm` or `~/.cache/gdmm`. Set
//! `GDMM_NO_CACHE` (any value other than empty or "0") to disable the cache
//! entirely, for tests and debugging.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gd_data::provenance::{DataProvenance, sha256_hex, sha256_raw};

use crate::store::Store;

/// Bump whenever the serialized [`Store`] schema or ARZ admission semantics
/// change. The cache key embeds it, so a bump names new files and forces a re-parse.
pub const STORE_CACHE_VERSION: u32 = 2;

/// File magic and envelope format version (bump only for the envelope
/// layout, not for Store schema changes).
const MAGIC: [u8; 8] = *b"GDMMSTR0";
const FORMAT_VERSION: u32 = 1;

/// Envelope size: magic + format version + key prefix + payload length +
/// payload checksum. The payload follows.
const HEADER_LEN: usize = 8 + 4 + 8 + 8 + 32;

/// Upper bound on a cache payload. The real stores are tens to a few hundred
/// MB; anything beyond this is not a store we wrote.
const MAX_PAYLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Cache configuration: where to read/write and whether the cache is
/// enabled. Read from the environment by [`CacheConfig::from_env`]; callers
/// construct it directly to pin a directory (tests use a temporary one).
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// Cache directory, or `None` when no cache location is available.
    pub dir: Option<PathBuf>,
    /// When false the cache is neither read nor written.
    pub enabled: bool,
}

impl CacheConfig {
    /// `$GDMM_CACHE_DIR` overrides the platform default. `GDMM_NO_CACHE`
    /// disables the cache when set to anything other than empty or "0".
    pub fn from_env() -> Self {
        let enabled = match std::env::var("GDMM_NO_CACHE") {
            Ok(value) => value.is_empty() || value == "0",
            Err(_) => true,
        };
        let dir = match std::env::var_os("GDMM_CACHE_DIR") {
            Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
            _ => default_cache_dir(),
        };
        CacheConfig { dir, enabled }
    }
}

/// Platform default cache directory (pure for unit testing): macOS uses
/// `~/Library/Caches/gdmm`; elsewhere `$XDG_CACHE_HOME/gdmm` or
/// `~/.cache/gdmm`. `None` when no home is available.
pub fn resolve_cache_dir(
    home: Option<&Path>,
    xdg_cache_home: Option<&Path>,
    macos: bool,
) -> Option<PathBuf> {
    if macos {
        return home.map(|h| h.join("Library/Caches/gdmm"));
    }
    xdg_cache_home
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("gdmm"))
        .or_else(|| home.map(|h| h.join(".cache/gdmm")))
}

fn default_cache_dir() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(local).join("gdmm").join("cache"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(profile).join(".cache").join("gdmm"));
        }
    }
    resolve_cache_dir(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .as_deref()
            .map(Path::new),
        std::env::var_os("XDG_CACHE_HOME").as_deref().map(Path::new),
        cfg!(target_os = "macos"),
    )
}

/// The canonical key lines for a store load. Any change renames the cache
/// file.
fn key_lines(provenance: &DataProvenance, compact: bool) -> Vec<String> {
    vec![
        provenance.fingerprint(),
        format!("expansions:{}", provenance.expansions),
        format!("game_version:{}", provenance.game_version),
        format!("compact:{compact}"),
        format!("store_cache_version:{STORE_CACHE_VERSION}"),
    ]
}

/// SHA-256 of the given canonical key lines.
pub fn key_from_lines(lines: &[String]) -> String {
    sha256_hex(lines.join("\n").as_bytes())
}

/// Cache key for a store load: SHA-256 of the canonical key lines.
pub fn cache_key(provenance: &DataProvenance, compact: bool) -> String {
    key_from_lines(&key_lines(provenance, compact))
}

/// Cache file name for a key.
pub fn file_name(key: &str) -> String {
    format!("store-{key}.bin")
}

/// Full cache file path for a key within `dir`.
pub fn cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(file_name(key))
}

/// First 8 bytes of the key, embedded in the file header so a cache file
/// copied under the wrong name is rejected.
fn key_prefix(key: &str) -> u64 {
    u64::from_str_radix(&key[..16], 16).unwrap_or(0)
}

/// Encode a store into the self-authenticating cache format.
pub fn encode_store(store: &Store, key: &str) -> Result<Vec<u8>> {
    let payload = bincode::serde::encode_to_vec(store, bincode::config::standard())
        .map_err(|e| anyhow::anyhow!("encoding store: {e}"))?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&key_prefix(key).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&sha256_raw(&payload));
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a cache file, verifying the envelope before touching the payload.
/// Any malformed input is an error; the caller treats it as a cache miss.
pub fn decode_store(bytes: &[u8], key: &str) -> Result<Store> {
    if bytes.len() < HEADER_LEN {
        return Err(anyhow::anyhow!("truncated header ({} bytes)", bytes.len()));
    }
    if bytes[..8] != MAGIC {
        return Err(anyhow::anyhow!("bad magic"));
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if version != FORMAT_VERSION {
        return Err(anyhow::anyhow!("unsupported format version {version}"));
    }
    if u64::from_le_bytes(bytes[12..20].try_into().unwrap()) != key_prefix(key) {
        return Err(anyhow::anyhow!("cache file key mismatch"));
    }
    let payload_len = u64::from_le_bytes(bytes[20..28].try_into().unwrap());
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err(anyhow::anyhow!("payload too large ({payload_len} bytes)"));
    }
    let payload = &bytes[HEADER_LEN..];
    if payload.len() as u64 != payload_len {
        return Err(anyhow::anyhow!(
            "payload length mismatch (header {payload_len}, file {})",
            payload.len()
        ));
    }
    if sha256_raw(payload) != bytes[28..60] {
        return Err(anyhow::anyhow!("payload checksum mismatch"));
    }
    bincode::serde::decode_from_slice::<Store, _>(payload, bincode::config::standard())
        .map(|(store, _)| store)
        .map_err(|e| anyhow::anyhow!("decoding store: {e}"))
}

/// Outcome of a cache lookup.
pub enum CacheLookup {
    /// A valid store was read from the cache.
    Hit(Box<Store>),
    /// No usable cache file: `reason` explains why.
    Miss(String),
}

/// Read and decode the cache file for `key`. Any missing, malformed, or
/// mismatched file is a miss (the caller re-parses and rewrites the file).
pub fn read_cache(dir: &Path, key: &str) -> CacheLookup {
    let path = cache_path(dir, key);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return CacheLookup::Miss(format!("no cache file at {}", path.display()));
        }
        Err(e) => return CacheLookup::Miss(format!("reading {}: {e}", path.display())),
    };
    match decode_store(&bytes, key) {
        Ok(store) => CacheLookup::Hit(Box::new(store)),
        Err(e) => CacheLookup::Miss(format!("{} ({e})", path.display())),
    }
}

/// Atomically write the cache file for `key`: serialize, write a temp file
/// in the same directory, fsync, and rename over the final path. Any failure
/// leaves the previous file (or nothing) in place; callers ignore errors —
/// a cache write must never fail the load.
pub fn write_cache(dir: &Path, key: &str, store: &Store) -> Result<()> {
    let bytes = encode_store(store, key)?;
    fs::create_dir_all(dir).with_context(|| format!("creating cache dir {}", dir.display()))?;
    let path = cache_path(dir, key);
    let tmp = dir.join(format!("{}.tmp-{}", file_name(key), std::process::id()));
    let result = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(&bytes).and_then(|()| f.sync_all()).map(|()| f))
        .and_then(|_| fs::rename(&tmp, &path));
    if result.is_err() {
        fs::remove_file(&tmp).ok();
    }
    result.with_context(|| format!("writing cache {}", path.display()))
}
