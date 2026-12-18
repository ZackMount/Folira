use super::{
    BatchOutcome, ItemFailure, Target, protected_for_move, top_level,
    transfer::{cross_volume_move_with, ns_copy_item, ns_move_item, ns_remove_item},
    unique_dest_path,
};
use objc2_foundation::NSFileManager;
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// One source item submitted to [`paste_sources_into_dir`], optionally bound to an indexed
/// `(inode, device, created)` [`Target`] identity check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteSource {
    pub path: PathBuf,
    pub identity: Option<Target>,
}

impl From<PathBuf> for PasteSource {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            identity: None,
        }
    }
}

fn validate_paste_item(
    src: &PasteSource,
    dest_canon: &Path,
    move_items: bool,
) -> io::Result<Option<(fs::Metadata, OsString)>> {
    let meta = match &src.identity {
        Some(target) if target.path != src.path => {
            return Err(io::Error::other(format!(
                "File changed: {}",
                src.path.display()
            )));
        }
        Some(target) => target.verify()?,
        None => fs::symlink_metadata(&src.path)?,
    };
    let file_name = src.path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            src.path.display().to_string(),
        )
    })?;
    let parent_canon = src
        .path
        .parent()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                src.path.display().to_string(),
            )
        })?
        .canonicalize()?;
    let src_canon = parent_canon.join(file_name);
    if move_items && (protected_for_move(&src.path) || protected_for_move(&src_canon)) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            src.path.display().to_string(),
        ));
    }
    if meta.is_dir() {
        let dir_canon = src.path.canonicalize()?;
        if dest_canon == dir_canon || dest_canon.starts_with(&dir_canon) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "cannot paste directory {} into itself or a descendant",
                    src.path.display()
                ),
            ));
        }
    }
    if move_items && parent_canon == dest_canon {
        return Ok(None);
    }
    Ok(Some((meta, file_name.to_os_string())))
}

fn execute_paste_item(
    manager: &NSFileManager,
    src: &Path,
    meta: &fs::Metadata,
    file_name: &OsStr,
    (dest_canon, dest_dev): (&Path, u64),
    move_items: bool,
    cancel: &AtomicBool,
) -> io::Result<PathBuf> {
    let is_dir = meta.is_dir();
    let cross_volume = move_items && meta.dev() != dest_dev;
    for attempt in 0..16u8 {
        let dst = unique_dest_path(dest_canon, file_name, is_dir);
        let res = if cross_volume {
            cross_volume_move_with(
                src,
                meta,
                &dst,
                cancel,
                |s, d| ns_copy_item(manager, s, d),
                |s| ns_remove_item(manager, s),
            )
        } else if move_items {
            ns_move_item(manager, src, &dst)
        } else {
            ns_copy_item(manager, src, &dst)
        };
        match res {
            Ok(()) => return Ok(dst),
            // A concurrent creator claimed the name. Other failures may have left
            // a partial copy and must not trigger another attempt.
            Err(err)
                if attempt + 1 < 16
                    && err.kind() == io::ErrorKind::AlreadyExists
                    && !cross_volume => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "could not allocate unique destination for {}",
            src.display()
        ),
    ))
}

/// Copy (APFS copy-on-write clone) or move `sources` into `dest_dir` with parent+child
/// deduplication, optional identity verification, collision-free Finder-style naming, explicit
/// copy-verify-delete safety for cross-volume moves, cancellation, and per-item outcome reporting.
///
/// # Errors
/// Returns an immediate batch-level error only when `sources` is empty or `dest_dir` is invalid /
/// not a directory; per-item errors are captured inside [`BatchOutcome::failed`].
pub fn paste_sources_into_dir(
    sources: &[PasteSource],
    dest_dir: &Path,
    move_items: bool,
    cancel: &AtomicBool,
) -> io::Result<BatchOutcome<PathBuf>> {
    if sources.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no source files to paste",
        ));
    }
    let dest_canon = dest_dir.canonicalize()?;
    let dest_meta = fs::metadata(&dest_canon)?;
    if !dest_meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "paste destination is not a directory",
        ));
    }
    let dest_dev = dest_meta.dev();

    let (active_sources, skipped) = top_level(sources, |source| &source.path);
    let mut outcome = BatchOutcome {
        skipped,
        ..BatchOutcome::default()
    };
    let manager = NSFileManager::defaultManager();
    for (idx, src) in active_sources.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            for rem in &active_sources[idx..] {
                outcome.cancelled.push(rem.path.clone());
            }
            break;
        }
        match validate_paste_item(src, &dest_canon, move_items) {
            Ok(None) => outcome.skipped.push(src.path.clone()),
            Ok(Some((meta, file_name))) => {
                match execute_paste_item(
                    &manager,
                    &src.path,
                    &meta,
                    &file_name,
                    (&dest_canon, dest_dev),
                    move_items,
                    cancel,
                ) {
                    Ok(dst) => outcome.succeeded.push(dst),
                    Err(err)
                        if err.kind() == io::ErrorKind::Interrupted
                            && cancel.load(Ordering::Relaxed) =>
                    {
                        outcome.cancelled.push(src.path.clone());
                    }
                    Err(err) => outcome
                        .failed
                        .push(ItemFailure::from_io(src.path.clone(), &err)),
                }
            }
            Err(err) => outcome
                .failed
                .push(ItemFailure::from_io(src.path.clone(), &err)),
        }
    }
    Ok(outcome)
}

/// Copy (APFS copy-on-write clone) or move `sources` into `dest_dir`, resolving filename collisions
/// cleanly in Finder style (`name copy.ext`, `name copy 2.ext`) without overwriting existing items.
///
/// # Errors
/// Rejects missing sources, non-directory destinations, directory self-containment cycles,
/// moving protected macOS system paths, or filesystem copy/move errors.
pub fn paste_files_into_dir(
    sources: &[PathBuf],
    dest_dir: &Path,
    move_items: bool,
) -> io::Result<Vec<PathBuf>> {
    let wrapped: Vec<PasteSource> = sources.iter().cloned().map(PasteSource::from).collect();
    let cancel = AtomicBool::new(false);
    let outcome = paste_sources_into_dir(&wrapped, dest_dir, move_items, &cancel)?;
    if let Some(err) = outcome.summary_error() {
        return Err(err);
    }
    Ok(outcome.succeeded)
}

#[cfg(test)]
mod tests {
    use super::super::transfer::cross_volume_move_with;
    use super::paste_files_into_dir;
    use std::sync::atomic::AtomicBool;
    use std::{fs, io};

    #[test]
    fn paste_copy_resolves_collisions_and_move_relocates_safely() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir)?;
        fs::create_dir_all(&dst_dir)?;

        let doc = src_dir.join("notes.txt");
        let dot = src_dir.join(".env");
        let folder = src_dir.join("bundle");
        fs::write(&doc, b"hello")?;
        fs::write(&dot, b"KEY=1")?;
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("nested.bin"), b"123")?;

        // 1. Copy into same directory generates Finder-style `copy` names.
        let dup1 =
            paste_files_into_dir(&[doc.clone(), dot.clone(), folder.clone()], &src_dir, false)?;
        assert_eq!(
            dup1[0].file_name().and_then(|n| n.to_str()),
            Some("notes copy.txt")
        );
        assert_eq!(
            dup1[1].file_name().and_then(|n| n.to_str()),
            Some(".env copy")
        );
        assert_eq!(
            dup1[2].file_name().and_then(|n| n.to_str()),
            Some("bundle copy")
        );
        assert_eq!(fs::read(&dup1[0])?, b"hello");
        assert_eq!(fs::read(dup1[2].join("nested.bin"))?, b"123");

        let dup2 = paste_files_into_dir(std::slice::from_ref(&doc), &src_dir, false)?;
        assert_eq!(
            dup2[0].file_name().and_then(|n| n.to_str()),
            Some("notes copy 2.txt")
        );

        // 2. Cutting and pasting into the exact same directory is a clean no-op.
        let same_move = paste_files_into_dir(std::slice::from_ref(&doc), &src_dir, true)?;
        assert_eq!(same_move, Vec::<std::path::PathBuf>::new());
        assert!(doc.exists());

        // 3. Moving into another directory relocates the original without duplicating.
        let moved = paste_files_into_dir(std::slice::from_ref(&doc), &dst_dir, true)?;
        assert_eq!(moved, vec![dst_dir.join("notes.txt")]);
        assert!(!doc.exists());
        assert_eq!(fs::read(&moved[0])?, b"hello");

        // 4. Pasting a directory into itself or its descendant is rejected before any mutation.
        let child = folder.join("sub");
        fs::create_dir_all(&child)?;
        assert!(paste_files_into_dir(std::slice::from_ref(&folder), &folder, false).is_err());
        assert!(paste_files_into_dir(std::slice::from_ref(&folder), &child, false).is_err());
        Ok(())
    }

    #[test]
    fn cross_volume_move_preserves_source_on_copy_or_verify_failure() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let src = root.join("important.bin");
        let dst = root.join("moved.bin");
        fs::write(&src, b"critical payload 12345")?;
        let meta = fs::symlink_metadata(&src)?;

        // 1. Copy fails mid-way (simulated ENOSPC) after writing partial destination ->
        // partial destination is cleaned up and source stays intact.
        let err = cross_volume_move_with(
            &src,
            &meta,
            &dst,
            &AtomicBool::new(false),
            |_s, d| {
                fs::write(d, b"partial")?;
                Err(io::Error::from_raw_os_error(libc::ENOSPC))
            },
            |_s| panic!("source must never be deleted when copy fails"),
        )
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::ENOSPC));
        assert!(src.exists(), "source must remain intact on ENOSPC");
        assert_eq!(fs::read(&src)?, b"critical payload 12345");
        assert!(!dst.exists(), "partial destination must be removed");

        // 2. Copy claims Ok but writes truncated file -> verify fails, partial dst removed,
        // source untouched.
        let err = cross_volume_move_with(
            &src,
            &meta,
            &dst,
            &AtomicBool::new(false),
            |_s, d| fs::write(d, b"short"),
            |_s| panic!("source must never be deleted when verification fails"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("mismatch"));
        assert!(src.exists());
        assert!(!dst.exists());

        // 3. Copy + verify succeed, source delete fails -> error reported explicitly, dst preserved.
        let err = cross_volume_move_with(
            &src,
            &meta,
            &dst,
            &AtomicBool::new(false),
            |s, d| fs::copy(s, d).map(|_| ()),
            |_s| Err(io::Error::new(io::ErrorKind::PermissionDenied, "ro parent")),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("failed to remove source"));
        assert!(src.exists());
        assert_eq!(fs::read(&dst)?, b"critical payload 12345");
        fs::remove_file(&dst)?;

        // 4. Full copy -> verify -> delete succeeds for file and nested directory.
        cross_volume_move_with(
            &src,
            &meta,
            &dst,
            &AtomicBool::new(false),
            |s, d| fs::copy(s, d).map(|_| ()),
            |s| fs::remove_file(s),
        )?;
        assert!(!src.exists());
        assert_eq!(fs::read(&dst)?, b"critical payload 12345");
        Ok(())
    }
}
