//! Directory-relative operations keep validation and access on the same
//! directory even if a pathname is replaced between those operations.

use std::{
    ffi::{CString, OsStr, c_char, c_int, c_uint},
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Component, Path},
};

use anyhow::{Result, ensure};

#[cfg(target_os = "macos")]
const FLAGS: (c_int, c_int, c_int, c_int, c_int, c_int) =
    (0x100000, 0x100, 0x1000000, 0x200, 0x800, 4);
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const FLAGS: (c_int, c_int, c_int, c_int, c_int, c_int) =
    (0x4000, 0x8000, 0x80000, 0x40, 0x80, 0x800);
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
const FLAGS: (c_int, c_int, c_int, c_int, c_int, c_int) =
    (0x10000, 0x20000, 0x80000, 0x40, 0x80, 0x800);

const O_DIRECTORY: c_int = FLAGS.0;
const O_NOFOLLOW: c_int = FLAGS.1;
const O_CLOEXEC: c_int = FLAGS.2;
const O_CREAT: c_int = FLAGS.3;
const O_EXCL: c_int = FLAGS.4;
const O_NONBLOCK: c_int = FLAGS.5;
const O_WRONLY: c_int = 1;
const O_RDWR: c_int = 2;

unsafe extern "C" {
    fn openat(directory: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
    fn mkdirat(directory: c_int, path: *const c_char, mode: c_uint) -> c_int;
    fn unlinkat(directory: c_int, path: *const c_char, flags: c_int) -> c_int;
    fn renameat(old: c_int, name: *const c_char, new: c_int, target: *const c_char) -> c_int;
    #[cfg(target_os = "macos")]
    fn renameatx_np(
        old: c_int,
        name: *const c_char,
        new: c_int,
        target: *const c_char,
        flags: c_uint,
    ) -> c_int;
    #[cfg(target_os = "linux")]
    fn renameat2(
        old: c_int,
        name: *const c_char,
        new: c_int,
        target: *const c_char,
        flags: c_uint,
    ) -> c_int;
}

pub(super) struct Directory(File);

impl Directory {
    pub(super) fn private_root(path: &Path) -> Result<Self> {
        let full = std::path::absolute(path)?;
        let parent = full
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or_else(|| anyhow::anyhow!("mailbox cannot use the filesystem root"))?;
        let leaf = full
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("mailbox root must name a directory"))?;
        let canonical_parent = parent.canonicalize()?;
        let mut parts = canonical_parent.components().peekable();
        ensure!(
            parts.next() == Some(Component::RootDir),
            "mailbox root must be absolute"
        );
        let mut directory = Self(File::open("/")?);
        for component in parts {
            let Component::Normal(name) = component else {
                anyhow::bail!("mailbox path contains a non-directory component");
            };
            directory = directory.child(name, false, false)?;
        }
        directory.child(leaf, true, true)
    }

    pub(super) fn subdir(&self, name: &str, create: bool) -> Result<Self> {
        self.child(OsStr::new(name), create, true)
    }

    fn child(&self, name: &OsStr, create: bool, private: bool) -> Result<Self> {
        let name = c_name(name)?;
        if create {
            // The path is one nul-terminated component anchored at an open directory.
            let opened = unsafe { mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o700) };
            match status(opened) {
                Ok(()) => self.sync()?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let child = self.open(&name, O_DIRECTORY, 0)?;
        if private {
            ensure!(
                child.metadata()?.permissions().mode() & 0o077 == 0,
                "mailbox directory is accessible to another user"
            );
        }
        Ok(Self(child))
    }

    pub(super) fn open_message(&self, name: &str) -> Result<Option<File>> {
        match self.open(&c_name(OsStr::new(name))?, O_NONBLOCK, 0) {
            Ok(file) => {
                ensure!(
                    file.metadata()?.is_file(),
                    "mailbox message must be a regular file"
                );
                Ok(Some(file))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn open_lock(&self, name: &str) -> Result<File> {
        let file = self.open(
            &c_name(OsStr::new(name))?,
            O_RDWR | O_CREAT | O_NONBLOCK,
            0o600,
        )?;
        ensure!(file.metadata()?.is_file(), "invalid mailbox lock");
        Ok(file)
    }

    pub(super) fn create_file(&self, name: &str) -> io::Result<File> {
        self.open(
            &c_name(OsStr::new(name))?,
            O_WRONLY | O_CREAT | O_EXCL,
            0o600,
        )
    }

    pub(super) fn rename(&self, name: &str, target: &str, replace: bool) -> io::Result<()> {
        let name = c_name(OsStr::new(name))?;
        let target = c_name(OsStr::new(target))?;
        let fd = self.0.as_raw_fd();
        // Both components are nul-terminated and the directory FD stays live.
        let result = unsafe {
            if replace {
                renameat(fd, name.as_ptr(), fd, target.as_ptr())
            } else {
                #[cfg(target_os = "macos")]
                {
                    renameatx_np(fd, name.as_ptr(), fd, target.as_ptr(), 4)
                } // RENAME_EXCL
                #[cfg(target_os = "linux")]
                {
                    renameat2(fd, name.as_ptr(), fd, target.as_ptr(), 1)
                } // RENAME_NOREPLACE
            }
        };
        status(result)
    }

    pub(super) fn remove_temp(&self, name: &str) {
        if let Ok(name) = c_name(OsStr::new(name)) {
            // The staging component is anchored in the opened directory.
            unsafe { unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) };
        }
    }

    pub(super) fn duplicate(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        self.0.sync_all()
    }

    fn open(&self, name: &CString, flags: c_int, mode: c_uint) -> io::Result<File> {
        // NOFOLLOW is enforced within openat, including the final component.
        let fd = unsafe {
            openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags | O_NOFOLLOW | O_CLOEXEC,
                mode,
            )
        };
        if fd == -1 {
            Err(io::Error::last_os_error())
        } else {
            // A successful openat returns an owned descriptor.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn status(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
