use super::Target;
use std::{
    fs, io,
    os::{macos::fs::MetadataExt as _, unix::fs::OpenOptionsExt as _},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Missing,
    Replaced,
    Denied,
    Offline,
}

impl Target {
    /// Check an indexed item without opening file contents or following a leaf symlink.
    /// # Errors
    /// Reports I/O failures that do not establish presence or absence.
    pub fn presence(&self, root: &Self, check_directory: bool) -> io::Result<Presence> {
        use io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
        let missing = match self.inspect(check_directory) {
            Ok(true) => return Ok(Presence::Present),
            Ok(false) => Presence::Replaced,
            Err(e) if e.kind() == PermissionDenied => return Ok(Presence::Denied),
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Presence::Missing,
            Err(e) if offline(&e) => return Ok(Presence::Offline),
            Err(e) => return Err(e),
        };
        // An ejected volume can leave an empty mount point with the very same path.
        match fs::symlink_metadata(&root.path) {
            Ok(m) if root.matches(&m) => Ok(missing),
            Ok(_) => Ok(Presence::Offline),
            Err(e) if e.kind() == PermissionDenied => Ok(Presence::Denied),
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) || offline(&e) => {
                Ok(Presence::Offline)
            }
            Err(e) => Err(e),
        }
    }

    fn inspect(&self, check_directory: bool) -> io::Result<bool> {
        let metadata = fs::symlink_metadata(&self.path)?;
        if !self.matches(&metadata) {
            return Ok(false);
        }
        // A directory may allow stat but deny enumeration. Never hydrate a placeholder.
        if check_directory && metadata.is_dir() && metadata.st_flags() & 0x4000_0000 == 0 {
            let dir = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&self.path)?;
            return Ok(self.matches(&dir.metadata()?));
        }
        Ok(true)
    }
}

fn offline(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENODEV | libc::ENXIO | libc::ESTALE | libc::ENOTCONN)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::test_target;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn distinguishes_replacement_removal_and_detached_root() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let volume = tmp.path().join("volume");
        fs::create_dir(&volume)?;
        let root = test_target(&volume)?;
        let path = volume.join("note");
        fs::write(&path, "old")?;
        let item = test_target(&path)?;
        assert_eq!(item.presence(&root, false)?, Presence::Present);
        fs::rename(&path, volume.join("old"))?;
        assert_eq!(item.presence(&root, true)?, Presence::Missing);
        fs::write(&path, "new")?;
        assert_eq!(item.presence(&root, true)?, Presence::Replaced);
        assert!(item.verify().is_err());
        fs::rename(&volume, tmp.path().join("unmounted"))?;
        assert_eq!(root.presence(&root, true)?, Presence::Offline);
        fs::create_dir(&volume)?;
        assert_eq!(item.presence(&root, false)?, Presence::Offline);
        Ok(())
    }

    #[test]
    fn dangling_links_and_inaccessible_directories_are_not_missing() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = test_target(tmp.path())?;
        let link = tmp.path().join("link");
        symlink("nowhere", &link)?;
        assert_eq!(
            test_target(&link)?.presence(&root, true)?,
            Presence::Present
        );
        let dir = tmp.path().join("folder");
        fs::create_dir(&dir)?;
        let folder = test_target(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000))?;
        let access = folder.presence(&root, true);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        if fs::metadata(tmp.path())?.uid() != 0 {
            assert_eq!(access?, Presence::Denied);
        }
        assert_eq!(folder.presence(&root, true)?, Presence::Present);
        Ok(())
    }
}
