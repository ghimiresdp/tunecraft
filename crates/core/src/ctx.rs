//! Access to the system through a root directory.
//!
//! Every read and write goes through [`Ctx::path`], so the same code runs
//! against `/` on a real machine and against a fixture directory in tests or
//! with `tune --root <dir>`.

use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::platform::{self, Backend, Platform};

pub struct Ctx {
    sysroot: PathBuf,
    platform: Platform,
    backend: Option<Box<dyn Backend>>,
}

impl Ctx {
    pub fn new(sysroot: impl Into<PathBuf>) -> Result<Self> {
        let sysroot = sysroot.into();
        if !sysroot.is_dir() {
            return Err(Error::io(
                &sysroot,
                io::Error::new(io::ErrorKind::NotFound, "root directory not found"),
            ));
        }
        let platform = Platform::detect(&sysroot);
        let backend = platform::backend_for(platform.init);
        Ok(Self {
            sysroot,
            platform,
            backend,
        })
    }

    /// The running system.
    pub fn host() -> Result<Self> {
        Self::new("/")
    }

    pub fn sysroot(&self) -> &Path {
        &self.sysroot
    }

    pub fn is_host(&self) -> bool {
        self.sysroot == Path::new("/")
    }

    pub fn platform(&self) -> &Platform {
        &self.platform
    }

    /// The backend for the detected init system. Reading works without one;
    /// planning changes does not.
    pub fn backend(&self) -> Result<&dyn Backend> {
        self.backend
            .as_deref()
            .ok_or_else(|| Error::NoBackend(self.platform.init.to_string()))
    }

    /// Map an absolute system path into the root directory.
    pub fn path(&self, abs: impl AsRef<Path>) -> PathBuf {
        rooted(&self.sysroot, abs.as_ref())
    }

    pub fn exists(&self, abs: impl AsRef<Path>) -> bool {
        self.path(abs).exists()
    }

    /// Read a file; `None` if it does not exist.
    pub fn read(&self, abs: impl AsRef<Path>) -> Result<Option<String>> {
        let abs = abs.as_ref();
        match std::fs::read_to_string(self.path(abs)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::io(abs, e)),
        }
    }

    pub fn read_trimmed(&self, abs: impl AsRef<Path>) -> Result<Option<String>> {
        Ok(self.read(abs)?.map(|s| s.trim().to_owned()))
    }

    /// File names in a directory, sorted; empty if the directory is missing.
    pub fn read_dir_names(&self, abs: impl AsRef<Path>) -> Result<Vec<String>> {
        let abs = abs.as_ref();
        let entries = match std::fs::read_dir(self.path(abs)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io(abs, e)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Error::io(abs, e))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }
}

pub(crate) fn rooted(root: &Path, abs: &Path) -> PathBuf {
    root.join(abs.strip_prefix("/").unwrap_or(abs))
}
