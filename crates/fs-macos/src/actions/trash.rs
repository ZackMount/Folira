use super::{
    BatchOutcome, FailureReason, ItemFailure, Target, canonical_parent_join, ns_error_to_io,
    protected, prune_descendant_paths, transfer::cross_volume_move_with, unique_dest_path, url,
};
use objc2::rc::Retained;
use objc2_foundation::{NSFileManager, NSURL};
use std::{
    fs, io,
    os::{macos::fs::MetadataExt as MacMetadata, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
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

fn dedup_targets(items: &[Target]) -> (Vec<&Target>, Vec<PathBuf>) {
    let raw_paths: Vec<PathBuf> = items.iter().map(|t| t.path.clone()).collect();
    let (kept, pruned) = prune_descendant_paths(&raw_paths);
    let kept_norms: Vec<PathBuf> = kept.iter().map(|p| canonical_parent_join(p)).collect();
    let mut used = vec![false; kept_norms.len()];
    let mut selected = Vec::with_capacity(kept.len());
    for item in items {
        let norm = canonical_parent_join(&item.path);
        if let Some(pos) = kept_norms
            .iter()
            .enumerate()
            .position(|(i, k)| !used[i] && *k == norm)
        {
            used[pos] = true;
            selected.push(item);
        }
    }
    (selected, pruned)
}

fn validate_trash_target(item: &Target, require_in_trash: bool) -> io::Result<PathBuf> {
    let path = &item.path;
    let parent = path.parent().ok_or(io::ErrorKind::PermissionDenied)?;
    let canonical = parent
        .canonicalize()?
        .join(path.file_name().ok_or(io::ErrorKind::PermissionDenied)?);
    let path_ok = if require_in_trash {
        is_trash_entry_path(&canonical)
    } else {
        canonical == *path
    };
    if !path.is_absolute()
        || !path_ok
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
    Ok(canonical)
}

/// Move verified items to macOS Trash with parent+child deduplication, cancellation support, and
/// per-item outcome reporting (never discarding previously trashed items when a later item fails).
#[must_use]
pub fn trash_items_batch(items: &[Target], cancel: &AtomicBool) -> BatchOutcome<TrashedItem> {
    let (selected, pruned) = dedup_targets(items);
    let mut outcome = BatchOutcome {
        skipped: pruned,
        ..BatchOutcome::default()
    };
    let manager = NSFileManager::defaultManager();
    for (idx, item) in selected.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            for rem in &selected[idx..] {
                outcome.cancelled.push(rem.path.clone());
            }
            break;
        }
        if let Err(err) = validate_trash_target(item, false) {
            outcome
                .failed
                .push(ItemFailure::from_io(item.path.clone(), &err));
            continue;
        }
        let path = &item.path;
        let Ok(file_url) = url(path) else {
            outcome.failed.push(ItemFailure {
                path: path.clone(),
                kind: io::ErrorKind::InvalidInput,
                reason: FailureReason::Other,
                message: "invalid file URL".into(),
            });
            continue;
        };
        let mut resulting: Option<Retained<NSURL>> = None;
        match manager.trashItemAtURL_resultingItemURL_error(&file_url, Some(&mut resulting)) {
            Ok(()) => {
                let trash_path = resulting
                    .and_then(|u| u.filePathURL().or(Some(u)))
                    .and_then(|u| u.path())
                    .map(|p| PathBuf::from(p.to_string()));
                if let Some(trash_path) = trash_path {
                    outcome.succeeded.push(TrashedItem {
                        original_path: path.clone(),
                        trash_path,
                        inode: item.inode,
                        device: item.device,
                        created: item.created,
                    });
                } else {
                    outcome.failed.push(ItemFailure {
                        path: path.clone(),
                        kind: io::ErrorKind::Other,
                        reason: FailureReason::Other,
                        message: "missing Trash destination".into(),
                    });
                }
            }
            Err(e) => {
                let io_err = ns_error_to_io(&path.display().to_string(), &e);
                outcome
                    .failed
                    .push(ItemFailure::from_io(path.clone(), &io_err));
            }
        }
    }
    outcome
}

/// # Errors
/// Checks identity, mount boundaries and protected components at confirmation.
/// The final symlink, if any, is itself the item moved to Trash. Returns each moved item's
/// original path and resulting macOS Trash destination path.
pub fn trash_items(items: &[Target]) -> io::Result<Vec<TrashedItem>> {
    for item in items {
        validate_trash_target(item, false)?;
    }
    let cancel = AtomicBool::new(false);
    let outcome = trash_items_batch(items, &cancel);
    if let Some(err) = outcome.summary_error() {
        return Err(err);
    }
    Ok(outcome.succeeded)
}

/// Restore a trashed file or folder back to its original location on disk, optionally verifying
/// its `(inode, device, created)` identity before moving, recreating missing parent directories,
/// and never overwriting existing items.
///
/// # Errors
/// Rejects paths outside macOS Trash, identity mismatches, protected destinations, missing items,
/// or filesystem move failures.
pub fn restore_from_trash_verified(
    trash_path: &Path,
    original_path: &Path,
    expected: Option<&Target>,
) -> io::Result<PathBuf> {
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
    if let Some(target) = expected
        && (meta.ino() != target.inode
            || meta.dev() != target.device
            || crate::apfs::normalize_birthtime(meta.st_birthtime()) != target.created)
    {
        return Err(io::Error::other(format!(
            "Trashed item changed: {}",
            trash_canon.display()
        )));
    }
    let dest_parent = original_path
        .parent()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    if !dest_parent.exists() {
        fs::create_dir_all(dest_parent)?;
    }
    let dest_parent_canon = dest_parent.canonicalize()?;
    let dest_dev = fs::metadata(&dest_parent_canon)?.dev();
    let orig_name = original_path
        .file_name()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    let dst = unique_dest_path(&dest_parent_canon, orig_name, meta.is_dir());
    let manager = NSFileManager::defaultManager();
    if meta.dev() == dest_dev {
        manager
            .moveItemAtURL_toURL_error(&*url(&trash_canon)?, &*url(&dst)?)
            .map_err(|e| {
                ns_error_to_io(
                    &format!("{} -> {}", trash_canon.display(), dst.display()),
                    &e,
                )
            })?;
    } else {
        cross_volume_move_with(
            &trash_canon,
            &meta,
            &dst,
            |s, d| {
                manager
                    .copyItemAtURL_toURL_error(&*url(s)?, &*url(d)?)
                    .map_err(|e| ns_error_to_io(&format!("{} -> {}", s.display(), d.display()), &e))
            },
            |s| {
                manager
                    .removeItemAtURL_error(&*url(s)?)
                    .map_err(|e| ns_error_to_io(&s.display().to_string(), &e))
            },
        )?;
    }
    Ok(dst)
}

/// Restore a trashed file or folder back to its original location on disk, recreating missing
/// parent directories if needed and avoiding overwriting existing items via Finder-style renaming.
///
/// # Errors
/// Rejects paths outside macOS Trash, missing items, or filesystem move failures.
pub fn restore_from_trash(trash_path: &Path, original_path: &Path) -> io::Result<PathBuf> {
    restore_from_trash_verified(trash_path, original_path, None)
}

/// Permanently delete verified items strictly inside macOS Trash (irreversible), with parent+child
/// deduplication, cancellation support, and per-item reporting so already-deleted items are never
/// lost if a later item fails.
#[must_use]
pub fn delete_permanently_batch(items: &[Target], cancel: &AtomicBool) -> BatchOutcome<Target> {
    let (selected, pruned) = dedup_targets(items);
    let mut outcome = BatchOutcome {
        skipped: pruned,
        ..BatchOutcome::default()
    };
    let manager = NSFileManager::defaultManager();
    for (idx, item) in selected.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            for rem in &selected[idx..] {
                outcome.cancelled.push(rem.path.clone());
            }
            break;
        }
        let canonical = match validate_trash_target(item, true) {
            Ok(p) => p,
            Err(err) => {
                outcome
                    .failed
                    .push(ItemFailure::from_io(item.path.clone(), &err));
                continue;
            }
        };
        let Ok(file_url) = url(&canonical) else {
            outcome.failed.push(ItemFailure {
                path: item.path.clone(),
                kind: io::ErrorKind::InvalidInput,
                reason: FailureReason::Other,
                message: "invalid file URL".into(),
            });
            continue;
        };
        match manager.removeItemAtURL_error(&file_url) {
            Ok(()) => outcome.succeeded.push((*item).clone()),
            Err(e) => {
                let io_err = ns_error_to_io(&item.path.display().to_string(), &e);
                outcome
                    .failed
                    .push(ItemFailure::from_io(item.path.clone(), &io_err));
            }
        }
    }
    outcome
}

/// Permanently delete verified items strictly inside macOS Trash (irreversible).
///
/// # Errors
/// Rejects any item outside macOS Trash, any protected path, or any item whose inode/device/birth
/// time no longer matches the confirmed snapshot.
pub fn delete_permanently(items: &[Target]) -> io::Result<()> {
    for item in items {
        validate_trash_target(item, true)?;
    }
    let cancel = AtomicBool::new(false);
    let outcome = delete_permanently_batch(items, &cancel);
    if let Some(err) = outcome.summary_error() {
        return Err(err);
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
