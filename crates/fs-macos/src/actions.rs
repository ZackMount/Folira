use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting, NSWorkspace};
use objc2_foundation::{NSArray, NSFileManager, NSURL};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, Command},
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
/// # Errors
/// Reports invalid paths or a rejected pasteboard write.
pub fn copy_files_to_pasteboard(paths: &[PathBuf]) -> io::Result<()> {
    let urls = paths
        .iter()
        .map(|p| url(p).map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained))
        .collect::<io::Result<Vec<_>>>()?;
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    if board.writeObjects(&NSArray::from_retained_slice(&urls)) {
        Ok(())
    } else {
        Err(io::Error::other("pasteboard write failed"))
    }
}
#[derive(Default)]
pub struct QuickLook(Option<(Child, PathBuf)>);
impl QuickLook {
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.0.is_some()
    }
    /// # Errors
    /// Reports launch or previous preview shutdown failures.
    pub fn quick_look(&mut self, path: &Path) -> io::Result<()> {
        self.reap()?;
        let same = self.0.as_ref().is_some_and(|(_, p)| p == path);
        self.close()?;
        if same {
            return Ok(());
        }
        self.0 = Some((
            Command::new("/usr/bin/qlmanage")
                .arg("-p")
                .arg(path)
                .spawn()?,
            path.to_owned(),
        ));
        Ok(())
    }
    /// # Errors
    /// Collects a completed preview and reports abnormal exit.
    pub fn reap(&mut self) -> io::Result<()> {
        if let Some((child, _)) = self.0.as_mut()
            && let Some(status) = child.try_wait()?
        {
            self.0 = None;
            if !status.success() {
                return Err(io::Error::other(format!("Quick Look exited {status}")));
            }
        }
        Ok(())
    }
    /// # Errors
    /// Reports process control and abnormal exit errors.
    pub fn close(&mut self) -> io::Result<()> {
        if let Some((child, _path)) = self.0.as_mut() {
            let status = child.try_wait()?;
            if status.is_none() {
                child.kill()?;
                child.wait()?;
            }
            self.0 = None;
            if let Some(code) = status
                && !code.success()
            {
                return Err(io::Error::other(format!("Quick Look exited {code}")));
            }
        }
        Ok(())
    }
}
impl Drop for QuickLook {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            eprintln!("Quick Look: {e}");
        }
    }
}

use std::{
    fs,
    os::{
        macos::fs::MetadataExt as MacMetadata,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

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
        if m.ino() != self.inode || m.dev() != self.device || m.st_birthtime() != self.created {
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
/// # Errors
/// Checks identity, mount boundaries and protected components at confirmation.
/// The final symlink, if any, is itself the item moved to Trash.
pub fn trash_items(items: &[Target]) -> io::Result<()> {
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
    for item in items {
        let path = &item.path;
        item.verify()?;
        manager
            .trashItemAtURL_resultingItemURL_error(&*url(path)?, None)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Target, protected};
    use std::{
        fs, io,
        os::{
            macos::fs::MetadataExt as MacMetadata,
            unix::fs::{MetadataExt, symlink},
        },
        path::Path,
    };
    fn target(path: &Path) -> io::Result<Target> {
        let m = fs::symlink_metadata(path)?;
        Ok(Target {
            path: path.into(),
            inode: m.ino(),
            device: m.dev(),
            created: m.st_birthtime(),
        })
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
        let old = target(&file)?;
        assert!(old.preview()?.is_some());
        fs::rename(&file, root.join("previous"))?;
        fs::write(&file, b"new")?;
        assert!(old.verify().is_err());
        assert!(old.preview().is_err());
        let link = root.join("link");
        symlink(&file, &link)?;
        assert!(target(&link)?.preview()?.is_none());
        Ok(())
    }
}
