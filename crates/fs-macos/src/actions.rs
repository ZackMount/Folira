mod clipboard;
mod ds_store;
mod transfer;
mod trash;

pub use clipboard::{
    ClipboardFiles, PasteSource, clear_cut_marker, copy_files_to_pasteboard,
    cut_files_to_pasteboard, has_pasteboard_files, paste_files_into_dir, paste_sources_into_dir,
    read_files_from_pasteboard,
};
pub use ds_store::ds_store_put_back_path;
pub use trash::{
    TrashedItem, delete_permanently, delete_permanently_batch, is_trash_dir_path,
    is_trash_entry_path, restore_from_trash, restore_from_trash_verified, trash_items,
    trash_items_batch,
};

use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSError, NSPOSIXErrorDomain, NSURL, NSUnderlyingErrorKey};
use std::{
    ffi::OsStr,
    fs, io,
    os::{
        macos::fs::MetadataExt as MacMetadata,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

fn url(path: &Path) -> io::Result<Retained<NSURL>> {
    NSURL::from_file_path(path).ok_or_else(|| io::Error::other("invalid file URL"))
}

pub(crate) fn open(url: &NSURL) -> io::Result<()> {
    let ws = NSWorkspace::sharedWorkspace();
    if ws.openURL(url) {
        return Ok(());
    }
    // When no application is registered for a document/package (e.g. a `.hdd` VM bundle),
    // Launch Services already presents macOS's native "no application set to open" alert.
    if ws.URLForApplicationToOpenURL(url).is_none() {
        return Ok(());
    }
    Err(io::Error::other("Launch Services rejected URL"))
}

/// # Errors
/// Reports invalid paths and Launch Services refusal.
pub fn open_path(path: &Path) -> io::Result<()> {
    open(&*url(path)?)
}

/// # Errors
/// Reports invalid file URLs.
pub fn reveal_in_finder(paths: &[PathBuf]) -> io::Result<()> {
    let urls = paths
        .iter()
        .map(|p| url(p))
        .collect::<io::Result<Vec<_>>>()?;
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&urls));
    Ok(())
}

/// Reveal `path` in Finder, falling back to the nearest readable ancestor when `path`
/// itself sits inside an unreadable parent directory.
///
/// # Errors
/// Reports invalid file URLs.
pub fn reveal_existing_or_ancestor(path: &Path) -> io::Result<()> {
    let mut candidate = path;
    while fs::symlink_metadata(candidate).is_err() {
        let Some(parent) = candidate.parent() else {
            break;
        };
        candidate = parent;
    }
    reveal_in_finder(&[candidate.to_path_buf()])
}

fn split_copy_name(file_name: &str, is_dir: bool) -> (&str, Option<&str>) {
    if is_dir {
        return (file_name, None);
    }
    match file_name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < file_name.len() => {
            (&file_name[..idx], Some(&file_name[idx..]))
        }
        _ => (file_name, None),
    }
}

fn unique_dest_path(dest_dir: &Path, file_name: &OsStr, is_dir: bool) -> PathBuf {
    let initial = dest_dir.join(file_name);
    if fs::symlink_metadata(&initial).is_err() {
        return initial;
    }
    let name_str = file_name.to_string_lossy();
    let (stem, ext) = split_copy_name(&name_str, is_dir);
    let ext_suffix = ext.unwrap_or("");
    for index in 1..10_000_u32 {
        let candidate_name = if index == 1 {
            format!("{stem} copy{ext_suffix}")
        } else {
            format!("{stem} copy {index}{ext_suffix}")
        };
        let candidate = dest_dir.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dest_dir.join(format!(
        "{stem} copy {}{ext_suffix}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    ))
}

/// Translate a Foundation `NSError` (checking both Cocoa error codes and nested
/// `NSPOSIXErrorDomain` underlying errors) into an `io::Error` preserving `ErrorKind`.
pub(crate) fn ns_error_to_io(context: &str, err: &NSError) -> io::Error {
    let mut cur: Option<Retained<NSError>>;
    let mut current: &NSError = err;
    for _ in 0..4 {
        let domain = current.domain();
        let code = current.code();
        // SAFETY: `NSPOSIXErrorDomain` is an immutable Foundation constant.
        let posix_domain = unsafe { NSPOSIXErrorDomain };
        if &*domain == posix_domain {
            let kind = io::Error::from_raw_os_error(code as i32).kind();
            return io::Error::new(kind, format!("{context}: {err}"));
        }
        let cocoa_kind = match code {
            4 | 260 => Some(io::ErrorKind::NotFound),
            257 | 513 | 642 => Some(io::ErrorKind::PermissionDenied),
            516 => Some(io::ErrorKind::AlreadyExists),
            640 => Some(io::ErrorKind::StorageFull),
            _ => None,
        };
        if let Some(kind) = cocoa_kind {
            return io::Error::new(kind, format!("{context}: {err}"));
        }
        // SAFETY: `NSUnderlyingErrorKey` is an immutable Foundation dictionary key.
        let underlying_key = unsafe { NSUnderlyingErrorKey };
        let next = current
            .userInfo()
            .objectForKey(underlying_key)
            .and_then(|obj| obj.downcast::<NSError>().ok());
        if let Some(next_err) = next {
            cur = Some(next_err);
            current = cur.as_deref().expect("just inserted");
        } else {
            break;
        }
    }
    io::Error::other(format!("{context}: {err}"))
}

/// High-level reason classification for per-item file operation failures so GUI notifications
/// can present accurate, localized messages without leaking opaque OS error numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    PermissionDenied,
    NotFound,
    OutOfSpace,
    AlreadyExists,
    TargetChanged,
    SourceChanged,
    InvalidCycle,
    Other,
}

impl FailureReason {
    #[must_use]
    pub fn classify(err: &io::Error) -> Self {
        let msg = err.to_string();
        if msg.contains("Source changed during copy") {
            return Self::SourceChanged;
        }
        if msg.contains("File changed:") || msg.contains("Trashed item changed:") {
            return Self::TargetChanged;
        }
        if msg.contains("into itself or a descendant") {
            return Self::InvalidCycle;
        }
        if err.raw_os_error() == Some(libc::ENOSPC) || err.kind() == io::ErrorKind::StorageFull {
            return Self::OutOfSpace;
        }
        match err.kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            _ => Self::Other,
        }
    }
}

/// Per-item error recorded during a batch file operation without discarding already-completed items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFailure {
    pub path: PathBuf,
    pub kind: io::ErrorKind,
    pub reason: FailureReason,
    pub message: String,
}

impl ItemFailure {
    pub(crate) fn from_io(path: PathBuf, err: &io::Error) -> Self {
        Self {
            path,
            kind: err.kind(),
            reason: FailureReason::classify(err),
            message: err.to_string(),
        }
    }
}

/// Structured outcome for batch copy, move, trash, restore, and permanent-delete operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchOutcome<T> {
    pub succeeded: Vec<T>,
    pub failed: Vec<ItemFailure>,
    pub skipped: Vec<PathBuf>,
    pub cancelled: Vec<PathBuf>,
}

impl<T> Default for BatchOutcome<T> {
    fn default() -> Self {
        Self {
            succeeded: Vec::new(),
            failed: Vec::new(),
            skipped: Vec::new(),
            cancelled: Vec::new(),
        }
    }
}

impl<T> BatchOutcome<T> {
    #[must_use]
    pub const fn has_failures(&self) -> bool {
        !self.failed.is_empty()
    }

    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.failed.is_empty() && self.cancelled.is_empty()
    }

    /// Build a single `io::Error` summarizing all item failures, or `None` when none occurred.
    #[must_use]
    pub fn summary_error(&self) -> Option<io::Error> {
        let first = self.failed.first()?;
        let msg = if self.failed.len() == 1 {
            format!("{}: {}", first.path.display(), first.message)
        } else {
            format!(
                "{} items failed (first: {}: {})",
                self.failed.len(),
                first.path.display(),
                first.message
            )
        };
        Some(io::Error::new(first.kind, msg))
    }
}

/// Normalize a path by canonicalizing its parent directory while preserving the final component
/// verbatim (so symlinks are never dereferenced). Falls back to `path` if parent cannot be resolved.
pub(crate) fn canonical_parent_join(path: &Path) -> PathBuf {
    let Some(parent) = path.parent() else {
        return path.to_path_buf();
    };
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    parent
        .canonicalize()
        .map_or_else(|_| path.to_path_buf(), |canon| canon.join(name))
}

/// Deduplicate identical paths and remove entries that are descendants of another selected
/// directory so batch copy/move/trash/delete never double-processes nested selections.
///
/// Returns `(top_level, pruned)`.
#[must_use]
pub fn prune_descendant_paths(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut keys: Vec<(usize, PathBuf, bool)> = paths
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let norm = canonical_parent_join(p);
            let is_real_dir = fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
            (idx, norm, is_real_dir)
        })
        .collect();
    // Sort parents before descendants while keeping deterministic order for siblings.
    keys.sort_by(|a, b| {
        a.1.components()
            .count()
            .cmp(&b.1.components().count())
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut kept_dirs: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut keep_flags = vec![false; paths.len()];
    for (idx, norm, is_real_dir) in keys {
        let duplicate = seen.iter().any(|s| s == &norm);
        let under_kept = kept_dirs
            .iter()
            .any(|dir| norm != *dir && norm.starts_with(dir));
        if duplicate || under_kept {
            continue;
        }
        keep_flags[idx] = true;
        if is_real_dir {
            kept_dirs.push(norm.clone());
        }
        seen.push(norm);
    }

    let mut top_level = Vec::new();
    let mut pruned = Vec::new();
    for (idx, path) in paths.iter().enumerate() {
        if keep_flags[idx] {
            top_level.push(path.clone());
        } else {
            pruned.push(path.clone());
        }
    }
    (top_level, pruned)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub inode: u64,
    pub created: i64,
    pub device: u64,
}

impl Target {
    /// # Errors
    /// Rejects paths that no longer refer to the indexed object.
    pub fn verify(&self) -> io::Result<fs::Metadata> {
        let m = fs::symlink_metadata(&self.path)?;
        if m.ino() != self.inode
            || m.dev() != self.device
            || crate::apfs::normalize_birthtime(m.st_birthtime()) != self.created
        {
            return Err(io::Error::other(format!(
                "File changed: {}",
                self.path.display()
            )));
        }
        Ok(m)
    }

    /// # Errors
    /// Never follow a symlink, open a special file or hydrate a cloud placeholder for preview.
    pub fn preview(&self) -> io::Result<Option<fs::File>> {
        let m = self.verify()?;
        if !m.is_file() || m.st_flags() & 0x4000_0000 != 0 {
            return Ok(None);
        }
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&self.path)?;
        let actual = f.metadata()?;
        if actual.dev() != self.device
            || actual.ino() != self.inode
            || !actual.is_file()
            || actual.st_flags() & 0x4000_0000 != 0
        {
            return Err(io::Error::other("preview target changed"));
        }
        Ok(Some(f))
    }
}

fn protected_for_move(path: &Path) -> bool {
    if path.starts_with("/private/tmp/")
        || path.starts_with("/tmp/")
        || path.starts_with("/private/var/folders/")
        || path.starts_with("/var/folders/")
    {
        return false;
    }
    protected(path)
}

fn protected(path: &Path) -> bool {
    let mut components = path.components().skip(1);
    let Some(first) = components.next() else {
        return true;
    };
    let name = first.as_os_str().as_encoded_bytes();
    [
        b"System".as_slice(),
        b"usr",
        b"bin",
        b"sbin",
        b"dev",
        b"etc",
        b"var",
        b"private",
        b"Library",
    ]
    .iter()
    .any(|n| name.eq_ignore_ascii_case(n))
        || ([b"Users".as_slice(), b"Applications", b"Volumes"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
            && components.next().is_none())
}

#[cfg(test)]
fn test_target(path: &Path) -> io::Result<Target> {
    let m = fs::symlink_metadata(path)?;
    Ok(Target {
        path: path.into(),
        inode: m.ino(),
        device: m.dev(),
        created: crate::apfs::normalize_birthtime(m.st_birthtime()),
    })
}

#[cfg(test)]
mod tests {
    use super::{protected, test_target};
    use std::{fs, io, os::unix::fs::symlink, path::Path};

    #[test]
    fn protected_components_are_case_insensitive() {
        for p in [
            "/",
            "/System/Library",
            "/sYsTeM/foo",
            "/usr/local",
            "/bin/sh",
            "/sbin",
            "/Volumes",
            "/Users",
            "/Library",
        ] {
            assert!(protected(Path::new(p)), "{p}");
        }
        assert!(!protected(Path::new("/Users/example/Documents/System.txt")));
        assert!(!protected(Path::new("/Systematic/report")));
    }

    #[test]
    fn replacement_and_link_do_not_preview_the_wrong_object() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let file = root.join("item");
        fs::write(&file, b"old")?;
        let old = test_target(&file)?;
        assert!(old.preview()?.is_some());
        fs::rename(&file, root.join("previous"))?;
        fs::write(&file, b"new")?;
        assert!(old.verify().is_err());
        assert!(old.preview().is_err());
        let link = root.join("link");
        symlink(&file, &link)?;
        assert!(test_target(&link)?.preview()?.is_none());
        Ok(())
    }
}
