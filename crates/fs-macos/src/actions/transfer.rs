use super::ns_error_to_io;
use objc2_foundation::NSFileManager;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Tree {
    layout: blake3::Hash,
    revision: blake3::Hash,
}

fn hash_path(hash: &mut blake3::Hasher, path: &Path) {
    let bytes = path.as_os_str().as_encoded_bytes();
    hash.update(&bytes.len().to_le_bytes()).update(bytes);
}

// Copies have different inodes and timestamps. Compare the layout across
// volumes and the stronger revision only against the original tree.
fn tree_fingerprint(root: &Path, cancel: &AtomicBool) -> io::Result<Tree> {
    let mut layout = blake3::Hasher::new();
    let mut revision = blake3::Hasher::new();
    let mut stack = vec![root.to_path_buf()];
    let mut names = Vec::new();
    while let Some(dir) = stack.pop() {
        check_cancel(cancel)?;
        names.clear();
        for entry in fs::read_dir(&dir)? {
            check_cancel(cancel)?;
            names.push(entry?.file_name());
        }
        // Directory enumeration order can differ on the destination volume.
        names.sort_unstable();
        for name in &names {
            check_cancel(cancel)?;
            let path = dir.join(name);
            let meta = fs::symlink_metadata(&path)?;
            hash_path(
                &mut layout,
                path.strip_prefix(root).expect("entry under root"),
            );
            layout.update(&(meta.mode() & u32::from(libc::S_IFMT)).to_le_bytes());
            revision
                .update(&meta.dev().to_le_bytes())
                .update(&meta.ino().to_le_bytes())
                .update(&meta.mtime().to_le_bytes())
                .update(&meta.mtime_nsec().to_le_bytes())
                .update(&meta.ctime().to_le_bytes())
                .update(&meta.ctime_nsec().to_le_bytes());
            if meta.is_symlink() {
                hash_path(&mut layout, &fs::read_link(&path)?);
            } else if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                layout.update(&meta.len().to_le_bytes());
            }
        }
    }
    Ok(Tree {
        layout: layout.finalize(),
        revision: revision.finalize(),
    })
}

struct SourceSnapshot {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    kind: SourceKind,
}

enum SourceKind {
    File,
    Symlink(PathBuf),
    Dir(Tree),
    Other,
}

impl SourceSnapshot {
    fn capture(src: &Path, meta: &fs::Metadata, cancel: &AtomicBool) -> io::Result<Self> {
        let ft = meta.file_type();
        let kind = if ft.is_symlink() {
            SourceKind::Symlink(fs::read_link(src)?)
        } else if ft.is_file() {
            SourceKind::File
        } else if ft.is_dir() {
            SourceKind::Dir(tree_fingerprint(src, cancel)?)
        } else {
            SourceKind::Other
        };
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            kind,
        })
    }

    fn verify_destination(&self, dst: &Path, cancel: &AtomicBool) -> io::Result<fs::Metadata> {
        let dst_meta = fs::symlink_metadata(dst)?;
        let dst_ft = dst_meta.file_type();
        match &self.kind {
            SourceKind::Symlink(target) => {
                if !dst_ft.is_symlink() {
                    return Err(io::Error::other("copied symlink changed file type"));
                }
                if &fs::read_link(dst)? != target {
                    return Err(io::Error::other("copied symlink target mismatch"));
                }
            }
            SourceKind::File => {
                if !dst_ft.is_file() || dst_meta.len() != self.len {
                    return Err(io::Error::other("copied file size mismatch"));
                }
            }
            SourceKind::Dir(src_fp) => {
                if !dst_ft.is_dir() {
                    return Err(io::Error::other("copied directory changed file type"));
                }
                if tree_fingerprint(dst, cancel)?.layout != src_fp.layout {
                    return Err(io::Error::other("copied directory contents mismatch"));
                }
            }
            SourceKind::Other => {}
        }
        Ok(dst_meta)
    }

    fn verify_root(&self, src: &Path) -> io::Result<()> {
        let now = fs::symlink_metadata(src)?;
        let same_stat = now.dev() == self.dev
            && now.ino() == self.ino
            && now.len() == self.len
            && now.mtime() == self.mtime
            && now.mtime_nsec() == self.mtime_nsec
            && now.ctime() == self.ctime
            && now.ctime_nsec() == self.ctime_nsec;
        if !same_stat {
            return Err(io::Error::other(format!(
                "Source changed during copy: {}",
                src.display()
            )));
        }
        Ok(())
    }

    fn verify_source_unchanged(&self, src: &Path, cancel: &AtomicBool) -> io::Result<()> {
        self.verify_root(src)?;
        match &self.kind {
            SourceKind::Symlink(target) if &fs::read_link(src)? != target => Err(io::Error::other(
                format!("Source changed during copy: {}", src.display()),
            )),
            SourceKind::Dir(src_fp) if tree_fingerprint(src, cancel)? != *src_fp => Err(
                io::Error::other(format!("Source changed during copy: {}", src.display())),
            ),
            _ => Ok(()),
        }
    }
}

fn publish(staged: &Path, destination: &Path) -> io::Result<()> {
    match renameat_with(CWD, staged, CWD, destination, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Some external filesystems lack RENAME_EXCL. FileManager also
        // refuses an existing destination, unlike std::fs::rename.
        Err(rustix::io::Errno::NOTSUP) => {
            ns_move_item(&NSFileManager::defaultManager(), staged, destination)
        }
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn cross_volume_move_with<FCopy, FRemove>(
    src: &Path,
    src_meta: &fs::Metadata,
    dst: &Path,
    cancel: &AtomicBool,
    copy_fn: FCopy,
    remove_src_fn: FRemove,
) -> io::Result<()>
where
    FCopy: FnOnce(&Path, &Path) -> io::Result<()>,
    FRemove: FnOnce(&Path) -> io::Result<()>,
{
    check_cancel(cancel)?;
    let snapshot = SourceSnapshot::capture(src, src_meta, cancel)?;
    let parent = dst.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // A failed copy never owns the public destination name. Only clean up
    // inside our private directory on the same volume as the final item.
    let transaction = tempfile::Builder::new()
        .prefix(".folira-move-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let staged = transaction
        .path()
        .join(dst.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    copy_fn(src, &staged)?;
    check_cancel(cancel)?;
    let copied = snapshot.verify_destination(&staged, cancel)?;
    snapshot.verify_source_unchanged(src, cancel)?;
    check_cancel(cancel)?;
    publish(&staged, dst)?;
    let published = fs::symlink_metadata(dst)?;
    if (published.dev(), published.ino()) != (copied.dev(), copied.ino()) {
        return Err(io::Error::other("Destination changed during move"));
    }
    snapshot.verify_root(src)?;
    remove_src_fn(src).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "copied to {} but failed to remove source {}: {err}",
                dst.display(),
                src.display()
            ),
        )
    })
}

pub(crate) fn ns_copy_item(manager: &NSFileManager, src: &Path, dst: &Path) -> io::Result<()> {
    manager
        .copyItemAtURL_toURL_error(&*super::url(src)?, &*super::url(dst)?)
        .map_err(|e| ns_error_to_io(&format!("{} -> {}", src.display(), dst.display()), &e))
}

pub(crate) fn ns_move_item(manager: &NSFileManager, src: &Path, dst: &Path) -> io::Result<()> {
    manager
        .moveItemAtURL_toURL_error(&*super::url(src)?, &*super::url(dst)?)
        .map_err(|e| ns_error_to_io(&format!("{} -> {}", src.display(), dst.display()), &e))
}

pub(crate) fn ns_remove_item(manager: &NSFileManager, path: &Path) -> io::Result<()> {
    manager
        .removeItemAtURL_error(&*super::url(path)?)
        .map_err(|e| ns_error_to_io(&path.display().to_string(), &e))
}

#[cfg(test)]
mod tests {
    use super::cross_volume_move_with;
    use crate::actions::FailureReason;
    use std::{fs, io, sync::atomic::AtomicBool};

    #[test]
    fn interrupted_or_contended_publication_preserves_both_originals() -> io::Result<()> {
        for interrupted in [false, true] {
            let tmp = tempfile::tempdir()?;
            let src = tmp.path().join("source");
            let dst = tmp.path().join("destination");
            fs::write(&src, b"original")?;
            let cancel = AtomicBool::new(false);
            let error = cross_volume_move_with(
                &src,
                &fs::symlink_metadata(&src)?,
                &dst,
                &cancel,
                |s, staged| {
                    fs::copy(s, staged)?;
                    assert!(!dst.exists());
                    fs::write(&dst, b"concurrent")?;
                    cancel.store(interrupted, std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                },
                |_| panic!("unpublished move must keep the source"),
            )
            .unwrap_err();
            assert_eq!(
                error.kind(),
                if interrupted {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::AlreadyExists
                }
            );
            assert_eq!(fs::read(src)?, b"original");
            assert_eq!(fs::read(dst)?, b"concurrent");
            assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
        }
        Ok(())
    }

    #[test]
    fn failed_copy_leaves_a_concurrent_destination_intact() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("destination");
        fs::write(&src, b"source")?;
        let err = cross_volume_move_with(
            &src,
            &fs::symlink_metadata(&src)?,
            &dst,
            &AtomicBool::new(false),
            |_, _| {
                fs::create_dir(&dst)?;
                fs::write(dst.join("unrelated"), b"keep me")?;
                Err(io::ErrorKind::AlreadyExists.into())
            },
            |_| panic!("failed copy must keep its source"),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dst.join("unrelated"))?, b"keep me");
        assert_eq!(fs::read(src)?, b"source");
        Ok(())
    }

    #[test]
    fn nested_same_size_replacement_cancels_a_directory_move() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("destination");
        fs::create_dir_all(src.join("nested"))?;
        fs::write(src.join("nested/file"), b"old")?;
        let result = cross_volume_move_with(
            &src,
            &fs::symlink_metadata(&src)?,
            &dst,
            &AtomicBool::new(false),
            |source, copy| {
                fs::create_dir_all(copy.join("nested"))?;
                fs::copy(source.join("nested/file"), copy.join("nested/file"))?;
                fs::write(tmp.path().join("new"), b"new")?;
                fs::rename(tmp.path().join("new"), source.join("nested/file"))
            },
            |_| panic!("a modified subtree must not be removed"),
        );
        assert_eq!(
            FailureReason::classify(&result.unwrap_err()),
            FailureReason::SourceChanged
        );
        assert_eq!(fs::read(src.join("nested/file"))?, b"new");
        assert!(!dst.exists());
        Ok(())
    }

    #[test]
    fn cross_volume_move_aborts_and_preserves_source_when_modified_mid_copy() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let src = root.join("live_doc.txt");
        let dst = root.join("moved_doc.txt");
        fs::write(&src, b"original-version-1")?;
        let pre_meta = fs::symlink_metadata(&src)?;

        // Copy finishes with v1 bytes, while another process updates `src` to v2 mid-flight.
        let err = cross_volume_move_with(
            &src,
            &pre_meta,
            &dst,
            &AtomicBool::new(false),
            |s, d| {
                fs::copy(s, d)?;
                fs::write(s, b"updated-version-2-newer-data")?;
                Ok(())
            },
            |_s| panic!("updated source must NEVER be deleted after mid-copy mutation"),
        )
        .unwrap_err();
        assert_eq!(FailureReason::classify(&err), FailureReason::SourceChanged);
        assert!(src.exists(), "updated source must remain intact");
        assert_eq!(fs::read(&src)?, b"updated-version-2-newer-data");
        assert!(!dst.exists(), "stale destination copy must be cleaned up");
        Ok(())
    }
}
