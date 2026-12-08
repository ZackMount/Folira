use objc2_foundation::{NSString, NSURL};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    LikelyGranted,
    Denied,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderAccess {
    Granted,
    Denied,
    NotFound,
    Error,
}

/// Standard macOS TCC-protected user folders that trigger a system permission dialog
/// on first access when Full Disk Access is not granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtectedFolder {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Movies,
    ICloudDrive,
    CloudStorage,
}

impl ProtectedFolder {
    pub const ALL: [Self; 8] = [
        Self::Desktop,
        Self::Documents,
        Self::Downloads,
        Self::Pictures,
        Self::Music,
        Self::Movies,
        Self::ICloudDrive,
        Self::CloudStorage,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Documents => "documents",
            Self::Downloads => "downloads",
            Self::Pictures => "pictures",
            Self::Music => "music",
            Self::Movies => "movies",
            Self::ICloudDrive => "icloud",
            Self::CloudStorage => "cloud_storage",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    #[must_use]
    pub fn path(self, home: &Path) -> PathBuf {
        match self {
            Self::Desktop => home.join("Desktop"),
            Self::Documents => home.join("Documents"),
            Self::Downloads => home.join("Downloads"),
            Self::Pictures => home.join("Pictures"),
            Self::Music => home.join("Music"),
            Self::Movies => home.join("Movies"),
            Self::ICloudDrive => home.join("Library/Mobile Documents"),
            Self::CloudStorage => home.join("Library/CloudStorage"),
        }
    }

    /// Match a path against a standard protected folder under `home` (either the folder itself
    /// or any descendant inside it).
    #[must_use]
    pub fn containing(path: &Path, home: &Path) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|folder| path.starts_with(folder.path(home)))
    }
}

/// Returns `true` for macOS protected media library bundles (Photos / Music / TV) that can
/// trigger separate Photos/Media TCC prompts when traversed without Full Disk Access.
#[must_use]
pub fn is_media_library_bundle(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    ext.eq_ignore_ascii_case("photoslibrary")
        || ext.eq_ignore_ascii_case("photolibrary")
        || ext.eq_ignore_ascii_case("musiclibrary")
        || ext.eq_ignore_ascii_case("tvlibrary")
}

/// Returns `true` if `path` is at or inside any `/Users/<user>/<TCC folder>` subtree
/// protected by macOS Files & Folders / Media TCC.
#[must_use]
pub fn is_protected_user_path(path: &Path) -> bool {
    let mut comps = path.components();
    if comps.next() != Some(Component::RootDir) {
        return false;
    }
    if comps.next().and_then(|c| c.as_os_str().to_str()) != Some("Users") {
        return false;
    }
    if comps.next().is_none() {
        return false;
    }
    let Some(top) = comps.next().and_then(|c| c.as_os_str().to_str()) else {
        return false;
    };
    if matches!(
        top,
        "Desktop" | "Documents" | "Downloads" | "Pictures" | "Music" | "Movies"
    ) {
        return true;
    }
    if top == "Library"
        && let Some(sub) = comps.next().and_then(|c| c.as_os_str().to_str())
    {
        return matches!(sub, "Mobile Documents" | "CloudStorage");
    }
    false
}

/// Returns `true` for external/removable/network mounts under `/Volumes/<name>`.
#[must_use]
pub fn is_removable_volume_path(path: &Path) -> bool {
    let mut comps = path.components();
    if comps.next() != Some(Component::RootDir) {
        return false;
    }
    if comps.next().and_then(|c| c.as_os_str().to_str()) != Some("Volumes") {
        return false;
    }
    matches!(comps.next().and_then(|c| c.as_os_str().to_str()), Some(name) if name != ".timemachine")
}

/// Probe macOS Full Disk Access strictly against Apple's TCC databases rather than another
/// app's data container (like `~/Library/Safari`), which avoids triggering macOS 14+
/// "Folira tried to access data from other apps" notifications when FDA is not yet granted.
///
/// # Errors
/// Propagates unexpected I/O failures unrelated to TCC permission denials.
pub fn probe(home: &Path) -> io::Result<Access> {
    let user_tcc = home.join("Library/Application Support/com.apple.TCC/TCC.db");
    let candidates = [
        Path::new("/Library/Application Support/com.apple.TCC/TCC.db"),
        user_tcc.as_path(),
    ];
    let mut state = Access::Unknown;
    for path in candidates {
        match File::open(path) {
            Ok(_file) => state = Access::LikelyGranted,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(Access::Denied),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(state)
}

#[must_use]
pub(crate) fn has_full_disk_access() -> bool {
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    matches!(probe(&home), Ok(Access::LikelyGranted))
}

/// Explicitly check/request access to a single directory by opening it and reading at most one
/// entry. Call ONLY from a background thread after informing the user that macOS may present
/// a system permission prompt for `path`.
#[must_use]
pub fn request_folder_access(path: &Path) -> FolderAccess {
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(path);
    match opened {
        Ok(_dir) => match fs::read_dir(path) {
            Ok(mut entries) => match entries.next() {
                Some(Err(e)) if e.kind() == io::ErrorKind::PermissionDenied => FolderAccess::Denied,
                Some(Err(_)) => FolderAccess::Error,
                Some(Ok(_)) | None => FolderAccess::Granted,
            },
            Err(e) => classify_folder_error(&e),
        },
        Err(e) => classify_folder_error(&e),
    }
}

fn classify_folder_error(err: &io::Error) -> FolderAccess {
    match err.kind() {
        io::ErrorKind::PermissionDenied => FolderAccess::Denied,
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FolderAccess::NotFound,
        _ => FolderAccess::Error,
    }
}

/// Detect whether `path` exists as a directory using `lstat` on its path (which inspects the
/// parent directory entry without opening the protected directory itself).
#[must_use]
pub fn directory_exists_silent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Open macOS System Settings -> Privacy & Security -> Full Disk Access.
///
/// # Errors
/// Reports refusal to open System Settings.
pub fn open_settings() -> io::Result<()> {
    open_privacy_pane("Privacy_AllFiles")
}

/// Open macOS System Settings -> Privacy & Security -> Files & Folders.
///
/// # Errors
/// Reports refusal to open System Settings.
pub fn open_files_and_folders_settings() -> io::Result<()> {
    open_privacy_pane("Privacy_FilesAndFolders")
}

fn open_privacy_pane(anchor: &str) -> io::Result<()> {
    let url_str = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    let s = NSString::from_str(&url_str);
    let url = NSURL::URLWithString(&s).ok_or_else(|| io::Error::other("invalid settings URL"))?;
    crate::actions::open(&url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_protected_user_and_media_paths() {
        let home = Path::new("/Users/alice");
        assert!(is_protected_user_path(Path::new("/Users/alice/Documents")));
        assert!(is_protected_user_path(Path::new(
            "/Users/alice/Documents/report.pdf"
        )));
        assert!(is_protected_user_path(Path::new("/Users/alice/Music")));
        assert!(is_protected_user_path(Path::new("/Users/alice/Movies")));
        assert!(is_protected_user_path(Path::new("/Users/alice/Pictures")));
        assert!(is_protected_user_path(Path::new(
            "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs"
        )));
        assert!(is_protected_user_path(Path::new(
            "/Users/alice/Library/CloudStorage/OneDrive"
        )));
        assert!(!is_protected_user_path(Path::new("/Users/alice/Projects")));
        assert!(!is_protected_user_path(Path::new("/Applications")));
        assert_eq!(
            ProtectedFolder::containing(Path::new("/Users/alice/Movies/clip.mov"), home),
            Some(ProtectedFolder::Movies)
        );
        assert!(is_media_library_bundle(Path::new(
            "/Users/alice/Pictures/Photos Library.photoslibrary"
        )));
        assert!(is_media_library_bundle(Path::new(
            "/Users/alice/Music/Music/Music Library.musiclibrary"
        )));
        assert!(!is_media_library_bundle(Path::new(
            "/Users/alice/Pictures/vacation"
        )));
        assert!(is_removable_volume_path(Path::new("/Volumes/ExternalSSD")));
        assert!(!is_removable_volume_path(Path::new(
            "/Volumes/.timemachine"
        )));
    }
}
