//! On-disk cache of the parsed [`Store`], keyed by the M1 data fingerprint.
//!
//! Every process that loads the game database set re-parses the `.arz`/
//! `.arc` archives (~82k records, minutes); the parsed store is identical as
//! long as the underlying data files are unchanged, so it is cached on disk
//! and reused across processes and runs.
//!
//! Cache key: SHA-256 over the canonical lines of
//! - the M1 data fingerprint (`DataProvenance::fingerprint()`: SHA-256 of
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

/// Bump whenever the serialized [`Store`] schema changes. The cache key
/// embeds it, so a bump names new files and forces a re-parse.
pub const STORE_CACHE_VERSION: u32 = 1;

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
    resolve_cache_dir(
        std::env::var_os("HOME").as_deref().map(Path::new),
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

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::provenance::DataFile;
    use gd_data::record::{Field, FieldValue, Record};
    use std::collections::HashMap;

    fn provenance(expansions: &str, version: &str, arz: &[(&str, &str)]) -> DataProvenance {
        DataProvenance {
            game_version: version.to_string(),
            expansions: expansions.to_string(),
            arz: arz
                .iter()
                .map(|(tag, hash)| DataFile {
                    tag: tag.to_string(),
                    path: String::new(),
                    sha256: hash.to_string(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn cache_key_is_stable_and_input_sensitive() {
        let a = provenance(
            "base+GDX1",
            "steam-build-1",
            &[("root", "aaa"), ("gdx1", "bbb")],
        );
        // Same files in a different order: the fingerprint sorts, so the key
        // is stable.
        let same = provenance(
            "base+GDX1",
            "steam-build-1",
            &[("gdx1", "bbb"), ("root", "aaa")],
        );
        assert_eq!(cache_key(&a, true), cache_key(&same, true));
        // The compact flag changes the store content: different key.
        assert_ne!(cache_key(&a, true), cache_key(&a, false));
        // Each input change renames the file (invalidation by re-parse).
        let expansions = provenance(
            "base+GDX1+GDX2",
            "steam-build-1",
            &[("root", "aaa"), ("gdx1", "bbb")],
        );
        assert_ne!(cache_key(&a, true), cache_key(&expansions, true));
        let version = provenance(
            "base+GDX1",
            "steam-build-2",
            &[("root", "aaa"), ("gdx1", "bbb")],
        );
        assert_ne!(cache_key(&a, true), cache_key(&version, true));
        let file = provenance(
            "base+GDX1",
            "steam-build-1",
            &[("root", "aaa"), ("gdx1", "ccc")],
        );
        assert_ne!(cache_key(&a, true), cache_key(&file, true));
        let missing = provenance("base+GDX1", "steam-build-1", &[("root", "aaa")]);
        assert_ne!(cache_key(&a, true), cache_key(&missing, true));
    }

    #[test]
    fn cache_key_embeds_the_store_version() {
        let p = provenance("base", "v", &[]);
        let base = cache_key(&p, true);
        let bumped = key_from_lines(&[
            p.fingerprint(),
            "expansions:base".to_string(),
            "game_version:v".to_string(),
            "compact:true".to_string(),
            format!("store_cache_version:{}", STORE_CACHE_VERSION + 1),
        ]);
        assert_ne!(
            base, bumped,
            "a Store schema bump must rename the cache file"
        );
    }

    fn tiny_store() -> Store {
        Store {
            records: HashMap::from([(
                "records/test.dbr".to_string(),
                Record {
                    path: "records/test.dbr".to_string(),
                    type_name: "SkillTree".to_string(),
                    fields: vec![
                        Field {
                            name: "offensivePhysicalMin".to_string(),
                            values: vec![FieldValue::Float(1.5), FieldValue::Float(2.5)],
                        },
                        Field {
                            name: "skillMaxLevel".to_string(),
                            values: vec![FieldValue::UInt(12)],
                        },
                        Field {
                            name: "buffSkillName".to_string(),
                            values: vec![FieldValue::Str("records/skills/x.dbr".to_string())],
                        },
                        Field {
                            name: "mixed".to_string(),
                            values: vec![
                                FieldValue::Float(0.0),
                                FieldValue::UInt(0),
                                FieldValue::Str(String::new()),
                            ],
                        },
                    ],
                },
            )]),
            tags: HashMap::from([("tagTest".to_string(), "hello".to_string())]),
            anim_durations: HashMap::new(),
            duplicate_paths: 2,
            parse_errors: 1,
            provenance: provenance("base", "v", &[("root", "abc")]),
        }
    }

    #[test]
    fn encode_decode_roundtrip_preserves_the_store() {
        let store = tiny_store();
        let key = cache_key(&store.provenance, true);
        let bytes = encode_store(&store, &key).unwrap();
        let decoded = decode_store(&bytes, &key).unwrap();
        assert_eq!(decoded, store);
    }

    #[test]
    fn animation_durations_are_not_cached() {
        let mut store = tiny_store();
        store.anim_durations.insert("FastThrow".to_string(), 0.576);
        let key = cache_key(&store.provenance, true);
        let bytes = encode_store(&store, &key).unwrap();
        let decoded = decode_store(&bytes, &key).unwrap();
        assert!(
            decoded.anim_durations.is_empty(),
            "anim durations must be rebuilt on load, not cached"
        );
        let mut expected = store;
        expected.anim_durations = HashMap::new();
        assert_eq!(decoded, expected);
    }

    #[test]
    fn corrupted_and_misnamed_cache_files_are_rejected() {
        let store = tiny_store();
        let key = cache_key(&store.provenance, true);
        let bytes = encode_store(&store, &key).unwrap();

        // Wrong magic.
        let mut bad = bytes.clone();
        bad[0] ^= 0xFF;
        assert!(decode_store(&bad, &key).is_err());
        // Truncated (simulated interrupted write or partial copy).
        assert!(decode_store(&bytes[..bytes.len() / 2], &key).is_err());
        assert!(decode_store(&bytes[..HEADER_LEN - 1], &key).is_err());
        // A cache file copied under another data set's name.
        let other_key = cache_key(&provenance("base", "v2", &[("root", "abc")]), true);
        assert_ne!(other_key, key);
        assert!(decode_store(&bytes, &other_key).is_err());
        // Any payload bit flip fails the checksum.
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(decode_store(&bad, &key).is_err());
        // The header lies about the payload length.
        let mut bad = bytes.clone();
        bad[20..28].copy_from_slice(&0u64.to_le_bytes());
        assert!(decode_store(&bad, &key).is_err());
        // An absurd length (a raw bincode decode would allocate on this
        // before any bound could stop it).
        let mut bad = bytes.clone();
        bad[20..28].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(decode_store(&bad, &key).is_err());
        // Trailing garbage is a length mismatch.
        let mut bad = bytes.clone();
        bad.extend_from_slice(&[0u8; 16]);
        assert!(decode_store(&bad, &key).is_err());
        // Empty input and random noise with a matching magic prefix.
        assert!(decode_store(&[], &key).is_err());
        let mut noise = Vec::new();
        noise.extend_from_slice(&MAGIC);
        noise.extend_from_slice(&[0xAB; 300]);
        assert!(decode_store(&noise, &key).is_err());
    }

    #[test]
    fn read_write_roundtrip_is_atomic_and_missing_files_are_misses() {
        let dir =
            std::env::temp_dir().join(format!("gdmm-store-cache-test-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let store = tiny_store();
        let key = cache_key(&store.provenance, true);
        assert!(matches!(read_cache(&dir, &key), CacheLookup::Miss(_)));

        write_cache(&dir, &key, &store).unwrap();
        // The directory was created and holds exactly the cache file (no
        // temp-file litter after a successful write).
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![file_name(&key)]);
        match read_cache(&dir, &key) {
            CacheLookup::Hit(loaded) => assert_eq!(*loaded, store),
            CacheLookup::Miss(reason) => panic!("write then read must hit: {reason}"),
        }

        // Overwriting is idempotent.
        write_cache(&dir, &key, &store).unwrap();
        assert!(matches!(read_cache(&dir, &key), CacheLookup::Hit(_)));

        // A corrupted file is a miss; the caller rewrites (heals) it.
        std::fs::write(cache_path(&dir, &key), b"garbage").unwrap();
        assert!(matches!(read_cache(&dir, &key), CacheLookup::Miss(_)));
        write_cache(&dir, &key, &store).unwrap();
        assert!(matches!(read_cache(&dir, &key), CacheLookup::Hit(_)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cache_dir_resolution_prefers_override_then_platform() {
        assert_eq!(
            resolve_cache_dir(Some(Path::new("/home/u")), Some(Path::new("/xdg")), false),
            Some(PathBuf::from("/xdg/gdmm"))
        );
        assert_eq!(
            resolve_cache_dir(Some(Path::new("/home/u")), Some(Path::new("")), false),
            Some(PathBuf::from("/home/u/.cache/gdmm"))
        );
        assert_eq!(
            resolve_cache_dir(Some(Path::new("/home/u")), None, false),
            Some(PathBuf::from("/home/u/.cache/gdmm"))
        );
        assert_eq!(
            resolve_cache_dir(Some(Path::new("/home/u")), Some(Path::new("/xdg")), true),
            Some(PathBuf::from("/home/u/Library/Caches/gdmm"))
        );
        assert_eq!(
            resolve_cache_dir(None, Some(Path::new("/xdg")), false),
            Some(PathBuf::from("/xdg/gdmm"))
        );
        assert_eq!(resolve_cache_dir(None, None, false), None);
    }

    /// Restores an environment variable on drop, so a failing test cannot
    /// leak its values into the rest of the binary.
    struct EnvGuard(&'static str, Option<std::ffi::OsString>);

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> EnvGuard {
            let previous = std::env::var_os(key);
            unsafe { std::env::set_var(key, value) };
            EnvGuard(key, previous)
        }

        fn remove(key: &'static str) -> EnvGuard {
            let previous = std::env::var_os(key);
            unsafe { std::env::remove_var(key) };
            EnvGuard(key, previous)
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.1 {
                Some(value) => unsafe { std::env::set_var(self.0, value) },
                None => unsafe { std::env::remove_var(self.0) },
            }
        }
    }

    #[test]
    fn cache_config_reads_the_environment() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _dir_guard = EnvGuard::set("GDMM_CACHE_DIR", "/tmp/gdmm-override");
        let _no_cache_guard = EnvGuard::remove("GDMM_NO_CACHE");
        let cfg = CacheConfig::from_env();
        assert_eq!(cfg.dir.as_deref(), Some(Path::new("/tmp/gdmm-override")));
        assert!(cfg.enabled);

        let _no_cache = EnvGuard::set("GDMM_NO_CACHE", "1");
        let cfg = CacheConfig::from_env();
        assert!(!cfg.enabled, "GDMM_NO_CACHE=1 disables the cache");

        let _no_cache = EnvGuard::set("GDMM_NO_CACHE", "true");
        let cfg = CacheConfig::from_env();
        assert!(!cfg.enabled);

        let _no_cache = EnvGuard::set("GDMM_NO_CACHE", "0");
        let cfg = CacheConfig::from_env();
        assert!(cfg.enabled, "GDMM_NO_CACHE=0 keeps the cache enabled");
    }

    #[test]
    fn default_cache_dir_uses_the_platform_location() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _home_guard = EnvGuard::set("HOME", "/home/test-user");
        let _xdg_guard = EnvGuard::remove("XDG_CACHE_HOME");
        let cfg = CacheConfig::from_env();
        let expected = if cfg!(target_os = "macos") {
            "/home/test-user/Library/Caches/gdmm"
        } else {
            "/home/test-user/.cache/gdmm"
        };
        assert_eq!(cfg.dir.as_deref(), Some(Path::new(expected)));
    }

    /// The two environment tests mutate process-global env vars; serialize
    /// them so their values cannot leak into each other.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
