mod clipboard;
mod ds_store;
mod presence;
mod transfer;
mod trash;

pub use clipboard::{PasteSource, paste_files_into_dir, paste_sources_into_dir};
pub use ds_store::ds_store_put_back_path;
pub use presence::Presence;
pub use trash::{
    TrashedItem, delete_permanently, delete_permanently_batch, is_trash_dir_path,
    is_trash_entry_path, restore_from_trash, restore_from_trash_verified, trash_items,
    trash_items_batch,
};

use objc2::rc::Retained;
use objc2_foundation::{NSError, NSPOSIXErrorDomain, NSURL, NSUnderlyingErrorKey};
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

/// Find the closest accessible entry when a protected parent hides the requested file.
/// # Errors
/// Reports unexpected filesystem errors or an inaccessible root.
pub fn existing_or_ancestor(path: &Path) -> io::Result<&Path> {
    let mut candidate = path;
    loop {
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Ok(candidate),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                candidate = candidate.parent().ok_or(e)?;
            }
            Err(e) => return Err(e),
        }
    }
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

/// Preserve the original objects and selection order, including their verified
/// identities. Only parent paths are resolved, never the final symlink.
#[must_use]
pub fn top_level<T>(items: &[T], path: impl Fn(&T) -> &Path) -> (Vec<&T>, Vec<PathBuf>) {
    let Some(result) = top_level_until(items, path, || false) else {
        unreachable!("unconditional selection")
    };
    result
}

/// Cancellation discards the entire plan before any file operation starts.
/// An in-flight filesystem call finishes before the next cancellation check.
#[must_use]
pub fn top_level_until<T>(
    items: &[T],
    path: impl Fn(&T) -> &Path,
    mut cancelled: impl FnMut() -> bool,
) -> Option<(Vec<&T>, Vec<PathBuf>)> {
    let mut parents = std::collections::HashMap::new();
    // Keep subtrees adjacent while collecting paths, avoiding one uninterruptible
    // sort. Equal canonical paths retain the first selected identity.
    let mut keys = std::collections::BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        if cancelled() {
            return None;
        }
        let p = path(item);
        let key = if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            // Unresolvable parents keep their spelling for the per-item
            // error report when the transfer validates each source.
            parents
                .entry(parent)
                .or_insert_with(|| parent.canonicalize().unwrap_or_else(|_| parent.to_owned()))
                .join(name)
        } else {
            p.to_owned()
        };
        keys.entry(key).or_insert(i);
    }

    let mut keep = vec![false; items.len()];
    let mut covered: Option<&Path> = None;
    let mut ordered = keys.iter().peekable();
    while let Some((key, &i)) = ordered.next() {
        if cancelled() {
            return None;
        }
        if covered.is_some_and(|p| key.starts_with(p)) {
            continue;
        }
        keep[i] = true;
        let has_children = ordered
            .peek()
            .is_some_and(|(next, _)| next.starts_with(key));
        covered = (has_children && fs::symlink_metadata(path(&items[i])).is_ok_and(|m| m.is_dir()))
            .then_some(key);
    }

    let mut selected = Vec::new();
    let mut skipped = Vec::new();
    for (item, keep) in items.iter().zip(keep) {
        if cancelled() {
            return None;
        }
        if keep {
            selected.push(item);
        } else {
            skipped.push(path(item).to_owned());
        }
    }
    Some((selected, skipped))
}

/// Returns the top-level selection and the skipped duplicates and descendants.
#[must_use]
pub fn prune_descendant_paths(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (kept, skipped) = top_level(paths, PathBuf::as_path);
    (kept.into_iter().cloned().collect(), skipped)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub inode: u64,
    pub created: i64,
    pub device: u64,
}

/// Keep the indexed identity paired with its path when pruning nested selections.
#[must_use]
pub fn top_level_targets(targets: &[Target]) -> (Vec<&Target>, Vec<PathBuf>) {
    top_level(targets, |target| &target.path)
}

impl Target {
    fn matches(&self, m: &fs::Metadata) -> bool {
        m.ino() == self.inode
            && m.dev() == self.device
            && crate::apfs::normalize_birthtime(m.st_birthtime()) == self.created
    }

    /// # Errors
    /// Rejects paths that no longer refer to the indexed object.
    pub fn verify(&self) -> io::Result<fs::Metadata> {
        let m = fs::symlink_metadata(&self.path)?;
        if !self.matches(&m) {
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
    use super::{existing_or_ancestor, protected, test_target};
    use std::{fs, io, os::unix::fs::symlink, path::Path};

    #[test]
    fn overlapping_selections_keep_original_identity_and_component_boundaries() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let outer = root.join("a");
        fs::create_dir_all(outer.join("inside"))?;
        let child = outer.join("inside/leaf");
        fs::write(&child, b"test")?;
        let link = root.join("alias");
        symlink(&outer, &link)?;
        let sibling = root.join("a.old");
        fs::write(&sibling, b"other")?;
        let inputs = [
            child.clone(),
            sibling.clone(),
            link.clone(),
            outer.clone(),
            link.join("inside/leaf"),
            outer.clone(),
            outer.join("inside"),
        ];
        let (kept, skipped) = super::top_level(&inputs, std::path::PathBuf::as_path);
        assert_eq!(kept, [&sibling, &link, &outer]);
        assert!(std::ptr::eq(kept[2], &raw const inputs[3]));
        assert_eq!(
            skipped,
            [
                child,
                link.join("inside/leaf"),
                outer.clone(),
                outer.join("inside")
            ]
        );
        Ok(())
    }

    #[test]
    fn cancelling_selection_preparation_never_returns_a_partial_plan() -> io::Result<()> {
        use std::{cell::Cell, path::PathBuf};

        let tmp = tempfile::tempdir()?;
        let paths: Vec<_> = (0..128)
            .map(|n| tmp.path().join(format!("parent-{n}/file")))
            .collect();
        let visited = Cell::new(0);
        let plan = super::top_level_until(
            &paths,
            |path| {
                visited.set(visited.get() + 1);
                path.as_path()
            },
            || visited.get() == 4,
        );
        assert!(plan.is_none());
        assert_eq!(visited.get(), 4);

        // Cancel during ordered pruning and while restoring input order.
        for limit in [paths.len() + 3, paths.len() * 2 + 3] {
            let mut checks = 0;
            let plan = super::top_level_until(&paths, PathBuf::as_path, || {
                checks += 1;
                checks == limit
            });
            assert!(plan.is_none());
            assert_eq!(checks, limit);
        }
        Ok(())
    }

    #[test]
    fn reveal_resolves_only_a_missing_suffix_and_preserves_symlinks() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let link = root.join("unavailable");
        symlink(root.join("missing"), &link)?;
        assert_eq!(existing_or_ancestor(&link)?, link);
        assert_eq!(existing_or_ancestor(&link.join("child"))?, link);
        assert_eq!(existing_or_ancestor(&root.join("missing/child"))?, root);
        Ok(())
    }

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
