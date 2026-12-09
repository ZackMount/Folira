use super::ns_error_to_io;
use objc2_foundation::NSFileManager;
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Recursively compute `(files, dirs, symlinks, regular_bytes)` without following symlinks so
/// cross-volume moves can verify copy completeness and detect mid-copy source mutations before
/// removing the source.
fn tree_fingerprint(root: &Path) -> io::Result<(u64, u64, u64, u64)> {
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut links = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                links += 1;
            } else if ft.is_dir() {
                dirs += 1;
                stack.push(path);
            } else if ft.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    Ok((files, dirs, links, bytes))
}

/// Pre-copy snapshot of a source item so cross-volume moves verify BOTH that the destination copy
/// is complete AND that the source did not change mid-copy before removing the source.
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
    Dir((u64, u64, u64, u64)),
    Other,
}

impl SourceSnapshot {
    fn capture(src: &Path, meta: &fs::Metadata) -> io::Result<Self> {
        let ft = meta.file_type();
        let kind = if ft.is_symlink() {
            SourceKind::Symlink(fs::read_link(src)?)
        } else if ft.is_file() {
            SourceKind::File
        } else if ft.is_dir() {
            SourceKind::Dir(tree_fingerprint(src)?)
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

    fn verify_destination(&self, dst: &Path) -> io::Result<()> {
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
                if tree_fingerprint(dst)? != *src_fp {
                    return Err(io::Error::other("copied directory contents mismatch"));
                }
            }
            SourceKind::Other => {}
        }
        Ok(())
    }

    fn verify_source_unchanged(&self, src: &Path) -> io::Result<()> {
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
        match &self.kind {
            SourceKind::Symlink(target) if &fs::read_link(src)? != target => Err(io::Error::other(
                format!("Source changed during copy: {}", src.display()),
            )),
            SourceKind::Dir(src_fp) if tree_fingerprint(src)? != *src_fp => Err(io::Error::other(
                format!("Source changed during copy: {}", src.display()),
            )),
            _ => Ok(()),
        }
    }
}

fn remove_partial_dest(dst: &Path) {
    if let Ok(meta) = fs::symlink_metadata(dst) {
        if meta.is_dir() {
            let _ = fs::remove_dir_all(dst);
        } else {
            let _ = fs::remove_file(dst);
        }
    }
}

/// Execute an explicit 2-phase cross-volume move: snapshot source -> copy -> verify destination ->
/// re-verify source unchanged -> delete source. On copy, destination verification, or mid-copy
/// source modification failure, cleans up the destination copy and NEVER deletes `src`.
pub(crate) fn cross_volume_move_with<FCopy, FRemove>(
    src: &Path,
    src_meta: &fs::Metadata,
    dst: &Path,
    copy_fn: FCopy,
    remove_src_fn: FRemove,
) -> io::Result<()>
where
    FCopy: FnOnce(&Path, &Path) -> io::Result<()>,
    FRemove: FnOnce(&Path) -> io::Result<()>,
{
    let snapshot = SourceSnapshot::capture(src, src_meta)?;
    if let Err(err) = copy_fn(src, dst) {
        remove_partial_dest(dst);
        return Err(err);
    }
    if let Err(err) = snapshot.verify_destination(dst) {
        remove_partial_dest(dst);
        return Err(err);
    }
    if let Err(err) = snapshot.verify_source_unchanged(src) {
        remove_partial_dest(dst);
        return Err(err);
    }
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
    use std::{fs, io};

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
