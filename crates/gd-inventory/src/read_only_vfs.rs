//! SQLite's read-only main-file flag still permits creating a WAL and its
//! shared-memory index. Enforce the observer's file policy at the VFS boundary.

use std::{
    ffi::{c_char, c_int},
    path::Path,
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicPtr, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, ffi};

const NAME: &std::ffi::CStr = c"gdmm-inventory-read-only";
static NATIVE: AtomicPtr<ffi::sqlite3_vfs> = AtomicPtr::new(ptr::null_mut());
static REGISTERED: OnceLock<c_int> = OnceLock::new();

pub(crate) fn open(path: &Path) -> Result<Connection> {
    let code = *REGISTERED.get_or_init(register);
    ensure!(
        code == ffi::SQLITE_OK,
        "register GDIA read-only SQLite VFS: SQLite error {code}"
    );
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE
        | OpenFlags::SQLITE_OPEN_URI;
    Ok(Connection::open_with_flags_and_vfs(
        database_uri(path)?,
        flags,
        NAME.to_str()?,
    )?)
}

fn register() -> c_int {
    // SQLite owns the native VFS for the process lifetime. The copy keeps its
    // native callbacks and app data. SQLite mutates the registered list link,
    // so the registered allocation remains exclusively owned by SQLite.
    unsafe {
        let native = ffi::sqlite3_vfs_find(ptr::null());
        if native.is_null() || (*native).xOpen.is_none() {
            return ffi::SQLITE_ERROR;
        }
        NATIVE.store(native, Ordering::Release);
        let mut vfs = Box::new(ptr::read(native));
        vfs.zName = NAME.as_ptr();
        vfs.pNext = ptr::null_mut();
        vfs.xOpen = Some(open_existing);
        vfs.xDelete = Some(deny_delete);
        let raw = Box::into_raw(vfs);
        let code = ffi::sqlite3_vfs_register(raw, 0);
        if code != ffi::SQLITE_OK {
            drop(Box::from_raw(raw));
        }
        code
    }
}

unsafe extern "C" fn open_existing(
    _vfs: *mut ffi::sqlite3_vfs,
    path: *const c_char,
    file: *mut ffi::sqlite3_file,
    flags: c_int,
    actual_flags: *mut c_int,
) -> c_int {
    if path.is_null() || flags & ffi::SQLITE_OPEN_DELETEONCLOSE != 0 {
        return ffi::SQLITE_CANTOPEN;
    }
    let allowed = flags & (ffi::SQLITE_OPEN_MAIN_DB | ffi::SQLITE_OPEN_WAL);
    if allowed == 0 {
        return ffi::SQLITE_CANTOPEN;
    }
    let flags = (flags & !(ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE))
        | ffi::SQLITE_OPEN_READONLY;
    let native = NATIVE.load(Ordering::Acquire);
    // Registration verified the native callback and publishes it before
    // SQLite can invoke this wrapper. SQLite supplies valid VFS arguments.
    unsafe {
        if let Some(open) = (*native).xOpen {
            open(native, path, file, flags, actual_flags)
        } else {
            ffi::SQLITE_CANTOPEN
        }
    }
}

unsafe extern "C" fn deny_delete(
    _vfs: *mut ffi::sqlite3_vfs,
    _path: *const c_char,
    _sync_directory: c_int,
) -> c_int {
    ffi::SQLITE_READONLY
}

fn database_uri(path: &Path) -> Result<String> {
    use std::fmt::Write as _;

    let path = path.to_str().context("GDIA database path is not UTF-8")?;
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    let mut uri = String::from("file:");
    // Preserve path separators and Windows drive syntax, and escape all URI
    // delimiters so the filename cannot supply SQLite connection options.
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}")?;
        }
    }
    uri.push_str("?mode=ro&readonly_shm=1");
    Ok(uri)
}
