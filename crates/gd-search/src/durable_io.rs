//! Durable atomic replacement for checkpoint and final archive files.
//!
//! The writer creates a unique temporary file beside the destination with
//! `create_new`, writes and flushes the complete payload, calls `sync_all` on
//! the file, and atomically renames it over the destination. On Unix it then
//! opens and syncs the parent directory so the rename itself is durable. The
//! stable Rust standard library has no portable Windows directory-sync API,
//! so Windows stops after the same-directory atomic rename; every file and
//! rename error is still returned, but crash durability of the directory
//! entry is not claimed there.
//!
//! Rename is the commit boundary. Failures through rename leave an existing
//! destination byte-for-byte unchanged. A parent-directory sync failure is
//! post-commit: the destination is the complete new file, the error is
//! returned, and the caller must treat the operation as failed because the
//! rename's persistence across sudden power loss is unknown.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const MAX_TEMP_ATTEMPTS: usize = 128;

/// Serialize a value as pretty JSON and durably replace `path` with it.
/// Serialization completes before any destination-side filesystem mutation,
/// so a serialization error cannot replace a valid checkpoint with an error
/// document or partial JSON.
pub fn write_json_pretty<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let payload = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("serialize {}: {error}", path.display()))?;
    durable_atomic_write(path, &payload)
        .map_err(|error| format!("durable write {}: {error}", path.display()))
}

/// Durably and atomically replace `path` with `payload`.
pub fn durable_atomic_write(path: &Path, payload: &[u8]) -> io::Result<()> {
    durable_atomic_write_with(&StdAtomicWrite, path, payload)
}

pub(crate) trait AtomicWriteOps {
    type File: Write;

    fn create_new(&self, path: &Path) -> io::Result<Self::File>;
    fn sync_file(&self, file: &Self::File) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn sync_parent(&self, parent: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
}

struct StdAtomicWrite;

impl AtomicWriteOps for StdAtomicWrite {
    type File = File;

    fn create_new(&self, path: &Path) -> io::Result<Self::File> {
        OpenOptions::new().write(true).create_new(true).open(path)
    }

    fn sync_file(&self, file: &Self::File) -> io::Result<()> {
        file.sync_all()
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    #[cfg(unix)]
    fn sync_parent(&self, parent: &Path) -> io::Result<()> {
        File::open(parent)?.sync_all()
    }

    #[cfg(windows)]
    fn sync_parent(&self, _parent: &Path) -> io::Result<()> {
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn sync_parent(&self, _parent: &Path) -> io::Result<()> {
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

pub(crate) fn durable_atomic_write_with<O: AtomicWriteOps>(
    ops: &O,
    path: &Path,
    payload: &[u8],
) -> io::Result<()> {
    let file_name = path
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("destination has no file name: {}", path.display()),
            )
        })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (temp_path, mut temp_file) = create_unique_temp(ops, parent, file_name, path)?;

    if let Err(error) = temp_file.write_all(payload) {
        drop(temp_file);
        return Err(cleanup_after_failure(
            ops,
            &temp_path,
            stage_error("write", path, error),
        ));
    }
    if let Err(error) = temp_file.flush() {
        drop(temp_file);
        return Err(cleanup_after_failure(
            ops,
            &temp_path,
            stage_error("flush", path, error),
        ));
    }
    if let Err(error) = ops.sync_file(&temp_file) {
        drop(temp_file);
        return Err(cleanup_after_failure(
            ops,
            &temp_path,
            stage_error("file sync_all", path, error),
        ));
    }
    drop(temp_file);
    if let Err(error) = ops.rename(&temp_path, path) {
        return Err(cleanup_after_failure(
            ops,
            &temp_path,
            stage_error("atomic rename", path, error),
        ));
    }
    if let Err(error) = ops.sync_parent(parent) {
        return Err(cleanup_after_failure(
            ops,
            &temp_path,
            stage_error("parent directory sync_all", path, error),
        ));
    }
    Ok(())
}

fn create_unique_temp<O: AtomicWriteOps>(
    ops: &O,
    parent: &Path,
    file_name: &std::ffi::OsStr,
    destination: &Path,
) -> io::Result<(PathBuf, O::File)> {
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut temp_name = OsString::from(".");
        temp_name.push(file_name);
        temp_name.push(format!(".tmp.{}.{sequence}", std::process::id()));
        let temp_path = parent.join(temp_name);
        match ops.create_new(&temp_path) {
            Ok(file) => return Ok((temp_path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(stage_error("create_new temporary file", destination, error)),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "create_new temporary file for {} exhausted {MAX_TEMP_ATTEMPTS} unique names",
            destination.display()
        ),
    ))
}

fn stage_error(stage: &str, destination: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{stage} for {} failed: {error}", destination.display()),
    )
}

fn cleanup_after_failure<O: AtomicWriteOps>(
    ops: &O,
    temp_path: &Path,
    primary: io::Error,
) -> io::Error {
    match ops.remove_file(temp_path) {
        Ok(()) => primary,
        Err(error) if error.kind() == io::ErrorKind::NotFound => primary,
        Err(error) => io::Error::new(
            primary.kind(),
            format!(
                "{primary}; cleanup of temporary file {} failed: {error}",
                temp_path.display()
            ),
        ),
    }
}
