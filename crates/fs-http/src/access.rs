use crate::{BAD, DENIED, Error, MISSING, Result};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const STAGING: &str = ".folira-upload-";
const OPEN: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);
#[derive(Clone)]
pub struct SharedRoot {
    pub id: u32,
    pub alias: String,
    pub allow_upload: bool,
    canonical: PathBuf,
    dir: Arc<File>,
    identity: (u64, u64),
}
impl SharedRoot {
    /// # Errors
    /// Rejects inaccessible directories, invalid aliases and unconfirmed volume roots.
    pub fn new(
        id: u32,
        alias: String,
        path: &Path,
        allow_upload: bool,
        confirm_volume: bool,
    ) -> io::Result<Self> {
        let canonical = path.canonicalize()?;
        if !component(&alias) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid share name",
            ));
        }
        let dir = open_root(&canonical)?;
        let meta = dir.metadata()?;
        if !confirm_volume && is_volume(&canonical, &meta)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "volume sharing requires confirmation",
            ));
        }
        Ok(Self {
            id,
            alias,
            allow_upload,
            canonical,
            dir: Arc::new(dir),
            identity: (meta.dev(), meta.ino()),
        })
    }
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.canonical
    }
    pub(crate) fn check(&self) -> Result<()> {
        let m = open_root(&self.canonical)?.metadata()?;
        if (m.dev(), m.ino()) != self.identity {
            return Err(DENIED);
        }
        Ok(())
    }
    /// # Errors
    /// Reports canonicalization and mount metadata errors.
    pub fn volume_root(path: &Path) -> io::Result<bool> {
        let p = path.canonicalize()?;
        is_volume(&p, &p.metadata()?)
    }
}
fn open_root(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)
}
fn is_volume(path: &Path, m: &Metadata) -> io::Result<bool> {
    match path.parent() {
        None => Ok(true),
        Some(p) => Ok(p.metadata()?.dev() != m.dev()),
    }
}
pub(crate) fn component(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
        && !s
            .as_bytes()
            .get(..STAGING.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(STAGING.as_bytes()))
        && s.len() <= 1024
}
pub(crate) struct SafePath {
    pub file: File,
    pub relative: String,
    pub meta: Metadata,
}
pub(crate) struct Children(fs::Dir);
impl Iterator for Children {
    type Item = Result<String>;
    fn next(&mut self) -> Option<Self::Item> {
        for row in self.0.by_ref() {
            let row = match row {
                Ok(entry) => entry,
                Err(e) => return Some(Err(e.into())),
            };
            if let Some(name) = OsStr::from_bytes(row.file_name().to_bytes()).to_str()
                && component(name)
            {
                return Some(Ok(name.to_owned()));
            }
        }
        None
    }
}
impl SafePath {
    pub fn children(&self) -> Result<Children> {
        if !self.meta.is_dir() {
            return Err(BAD);
        }
        Ok(Children(fs::Dir::read_from(&self.file)?))
    }
    pub fn stat(&self, name: &str) -> Result<Option<fs::Stat>> {
        let stat = fs::statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !matches!(
            FileType::from_raw_mode(stat.st_mode),
            FileType::Directory | FileType::RegularFile
        ) {
            return Ok(None);
        }
        Ok(Some(stat))
    }
    pub fn relative_child(&self, name: &str) -> String {
        if self.relative.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.relative)
        }
    }
    pub fn child(&self, name: &str) -> Result<Option<Self>> {
        if self.stat(name)?.is_none() {
            return Ok(None);
        }

        let file = File::from(fs::openat(&self.file, name, OPEN, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_dir() && !meta.is_file() {
            return Err(DENIED);
        }
        let relative = self.relative_child(name);
        Ok(Some(Self {
            file,
            relative,
            meta,
        }))
    }
}
// Pin the authorized directory and walk from open descriptors. A concurrent
// replacement cannot redirect later reads through a newly installed symlink.
pub(crate) fn resolve_allowed_path(root: &SharedRoot, path: &str) -> Result<SafePath> {
    if path.len() > 4096 {
        return Err(BAD);
    }
    if !path.is_empty() && !path.split('/').all(component) {
        return Err(DENIED);
    }
    root.check()?;
    let file = root.dir.try_clone()?;
    let meta = file.metadata()?;
    let mut safe = SafePath {
        file,
        relative: String::new(),
        meta,
    };
    if !path.is_empty() {
        for name in path.split('/') {
            safe = safe.child(name)?.ok_or(DENIED)?;
        }
    }
    Ok(safe)
}
pub(crate) fn visible<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(p) => Ok(Some(p)),
        Err(e) if e.0 == DENIED.0 || e.0 == MISSING.0 => Ok(None),
        Err(Error(code)) => Err(Error(code)),
    }
}
