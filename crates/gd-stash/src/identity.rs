use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rusqlite::Connection;
use sha2::{Digest, Sha256};

pub(crate) fn hash(bytes: impl AsRef<[u8]>) -> [u8; 32] {
    Sha256::digest(bytes.as_ref()).into()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").expect("write to String");
    }
    result
}

fn uuid(mut bytes: [u8; 16], version: u8) -> String {
    bytes[6] = (bytes[6] & 15) | (version << 4);
    bytes[8] = (bytes[8] & 63) | 128;
    let value = hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &value[..8],
        &value[8..12],
        &value[12..16],
        &value[16..20],
        &value[20..]
    )
}

pub(crate) fn migrated_id(source: &str, row: i64, incarnation: &str) -> String {
    // Length-prefixed namespace and source avoid delimiter collisions. Version
    // 8 marks the SHA-256 name-based layout as application-defined (RFC 9562).
    let mut digest = Sha256::new();
    digest.update(b"gdmm.vault.gdia.v1\0");
    digest.update((source.len() as u64).to_be_bytes());
    digest.update(source);
    digest.update(row.to_be_bytes());
    digest.update(incarnation);
    let digest = digest.finalize();
    uuid(digest[..16].try_into().expect("SHA-256 length"), 8)
}

pub(crate) fn allocated_id(connection: &Connection) -> Result<String> {
    let random: Vec<u8> = connection.query_row("SELECT randomblob(16)", [], |row| row.get(0))?;
    Ok(uuid(random.as_slice().try_into()?, 4))
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}
