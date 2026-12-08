use super::{Target, protected, unique_dest_path, url};
use objc2::rc::Retained;
use objc2_foundation::{NSFileManager, NSURL};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

fn strip_prefix_ci<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = bytes.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &bytes[prefix.len()..])
}

fn normalized_posix_bytes(path: &Path) -> &[u8] {
    let raw = path.as_os_str().as_encoded_bytes();
    let trimmed = raw.strip_suffix(b"/").unwrap_or(raw);
    strip_prefix_ci(trimmed, b"/System/Volumes/Data")
        .filter(|rest| rest.is_empty() || rest.starts_with(b"/"))
        .unwrap_or(trimmed)
}

/// Returns `true` when `path` is a macOS Trash root directory (`~/.Trash`, `/.Trashes`,
/// `/Volumes/<vol>/.Trashes`, or `/Volumes/<vol>/.Trashes/<uid>`).
#[must_use]
pub fn is_trash_dir_path(path: &Path) -> bool {
    let norm = normalized_posix_bytes(path);
    if norm.eq_ignore_ascii_case(b"/.Trashes") {
        return true;
    }
    if let Some(rest) = strip_prefix_ci(norm, b"/.Trashes/")
        && !rest.is_empty()
        && !rest.contains(&b'/')
    {
        return true;
    }
    if let Some(after_users) = strip_prefix_ci(norm, b"/Users/")
        && let Some(slash) = after_users.iter().position(|&b| b == b'/')
        && slash > 0
        && after_users[slash..].eq_ignore_ascii_case(b"/.Trash")
    {
        return true;
    }
    if let Some(after_vols) = strip_prefix_ci(norm, b"/Volumes/")
        && let Some(slash) = after_vols.iter().position(|&b| b == b'/')
        && slash > 0
    {
        let tail = &after_vols[slash..];
        if tail.eq_ignore_ascii_case(b"/.Trashes") {
            return true;
        }
        if let Some(rest) = strip_prefix_ci(tail, b"/.Trashes/")
            && !rest.is_empty()
            && !rest.contains(&b'/')
        {
            return true;
        }
    }
    false
}

/// Returns `true` when `path` points strictly inside a macOS Trash folder (never the Trash root
/// folder itself), safe for permanent deletion or Put Back resolution.
#[must_use]
pub fn is_trash_entry_path(path: &Path) -> bool {
    let norm = normalized_posix_bytes(path);
    if let Some(rest) = strip_prefix_ci(norm, b"/.Trashes/")
        && let Some(slash) = rest.iter().position(|&b| b == b'/')
        && slash > 0
        && slash + 1 < rest.len()
    {
        return true;
    }
    if let Some(after_users) = strip_prefix_ci(norm, b"/Users/")
        && let Some(slash) = after_users.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(rest) = strip_prefix_ci(&after_users[slash..], b"/.Trash/")
        && !rest.is_empty()
    {
        return true;
    }
    if let Some(after_vols) = strip_prefix_ci(norm, b"/Volumes/")
        && let Some(slash) = after_vols.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(rest) = strip_prefix_ci(&after_vols[slash..], b"/.Trashes/")
        && let Some(uid_slash) = rest.iter().position(|&b| b == b'/')
        && uid_slash > 0
        && uid_slash + 1 < rest.len()
    {
        return true;
    }
    false
}

/// Metadata recorded when moving an item to macOS Trash so Folira can preserve its original
/// position in Treemap/lists and restore or permanently delete it safely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashedItem {
    pub original_path: PathBuf,
    pub trash_path: PathBuf,
    pub inode: u64,
    pub device: u64,
    pub created: i64,
}

/// # Errors
/// Checks identity, mount boundaries and protected components at confirmation.
/// The final symlink, if any, is itself the item moved to Trash. Returns each moved item's
/// original path and resulting macOS Trash destination path.
pub fn trash_items(items: &[Target]) -> io::Result<Vec<TrashedItem>> {
    for item in items {
        let path = &item.path;
        let parent = path.parent().ok_or(io::ErrorKind::PermissionDenied)?;
        let canonical = parent
            .canonicalize()?
            .join(path.file_name().ok_or(io::ErrorKind::PermissionDenied)?);
        if !path.is_absolute()
            || protected(path)
            || protected(&canonical)
            || canonical != *path
            || fs::metadata(parent)?.dev() != item.device
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                path.display().to_string(),
            ));
        }
    }
    let manager = NSFileManager::defaultManager();
    let mut moved = Vec::with_capacity(items.len());
    for item in items {
        let path = &item.path;
        item.verify()?;
        let mut resulting: Option<Retained<NSURL>> = None;
        manager
            .trashItemAtURL_resultingItemURL_error(&*url(path)?, Some(&mut resulting))
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        let trash_path = resulting
            .and_then(|u| u.filePathURL().or(Some(u)))
            .and_then(|u| u.path())
            .map(|p| PathBuf::from(p.to_string()))
            .ok_or_else(|| {
                io::Error::other(format!("{}: missing Trash destination", path.display()))
            })?;
        moved.push(TrashedItem {
            original_path: path.clone(),
            trash_path,
            inode: item.inode,
            device: item.device,
            created: item.created,
        });
    }
    Ok(moved)
}

/// Restore a trashed file or folder back to its original location on disk, recreating missing
/// parent directories if needed and avoiding overwriting existing items via Finder-style renaming.
///
/// # Errors
/// Rejects paths outside macOS Trash, missing items, or filesystem move failures.
pub fn restore_from_trash(trash_path: &Path, original_path: &Path) -> io::Result<PathBuf> {
    if !trash_path.is_absolute() || !original_path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            trash_path.display().to_string(),
        ));
    }
    let trash_parent = trash_path.parent().ok_or(io::ErrorKind::PermissionDenied)?;
    let trash_name = trash_path
        .file_name()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    let trash_canon = trash_parent.canonicalize()?.join(trash_name);
    if !is_trash_entry_path(&trash_canon) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            trash_path.display().to_string(),
        ));
    }
    if protected(original_path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            original_path.display().to_string(),
        ));
    }
    let meta = fs::symlink_metadata(&trash_canon)?;
    let dest_parent = original_path
        .parent()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    if !dest_parent.exists() {
        fs::create_dir_all(dest_parent)?;
    }
    let dest_parent_canon = dest_parent.canonicalize()?;
    let orig_name = original_path
        .file_name()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    let dst = unique_dest_path(&dest_parent_canon, orig_name, meta.is_dir());
    let manager = NSFileManager::defaultManager();
    manager
        .moveItemAtURL_toURL_error(&*url(&trash_canon)?, &*url(&dst)?)
        .map_err(|e| {
            io::Error::other(format!(
                "{} -> {}: {e}",
                trash_canon.display(),
                dst.display()
            ))
        })?;
    Ok(dst)
}

/// Permanently delete verified items strictly inside macOS Trash (irreversible).
///
/// # Errors
/// Rejects any item outside macOS Trash, any protected path, or any item whose inode/device/birth
/// time no longer matches the confirmed snapshot.
pub fn delete_permanently(items: &[Target]) -> io::Result<()> {
    let mut verified_paths = Vec::with_capacity(items.len());
    for item in items {
        let path = &item.path;
        let parent = path.parent().ok_or(io::ErrorKind::PermissionDenied)?;
        let canonical = parent
            .canonicalize()?
            .join(path.file_name().ok_or(io::ErrorKind::PermissionDenied)?);
        if !path.is_absolute()
            || !is_trash_entry_path(&canonical)
            || protected(path)
            || protected(&canonical)
            || fs::metadata(parent)?.dev() != item.device
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                path.display().to_string(),
            ));
        }
        item.verify()?;
        verified_paths.push(canonical);
    }
    let manager = NSFileManager::defaultManager();
    for path in verified_paths {
        manager
            .removeItemAtURL_error(&*url(&path)?)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{delete_permanently, is_trash_dir_path, is_trash_entry_path};
    use std::{fs, io, path::Path};

    #[test]
    fn trash_path_classification_and_permanent_delete_safety() -> io::Result<()> {
        assert!(is_trash_dir_path(Path::new("/Users/zack/.Trash")));
        assert!(is_trash_dir_path(Path::new(
            "/System/Volumes/Data/Users/zack/.Trash"
        )));
        assert!(is_trash_dir_path(Path::new(
            "/Volumes/External/.Trashes/501"
        )));
        assert!(!is_trash_entry_path(Path::new("/Users/zack/.Trash")));
        assert!(!is_trash_entry_path(Path::new(
            "/Volumes/External/.Trashes/501"
        )));
        assert!(is_trash_entry_path(Path::new(
            "/Users/zack/.Trash/video.mp4"
        )));
        assert!(is_trash_entry_path(Path::new(
            "/Volumes/External/.Trashes/501/dir/clip.mov"
        )));
        assert!(!is_trash_entry_path(Path::new(
            "/Users/zack/Documents/.Trash/keep.txt"
        )));

        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let live = root.join("important.bin");
        fs::write(&live, b"precious")?;
        let t = super::super::test_target(&live)?;
        let err = delete_permanently(&[t]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            live.exists(),
            "permanent delete must reject non-Trash files"
        );
        Ok(())
    }
}
