use objc2_foundation::{NSString, NSURL};
use std::{fs::File, io, path::Path};

#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    LikelyGranted,
    Denied,
    Unknown,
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

/// # Errors
/// Reports refusal to open System Settings.
pub fn open_settings() -> io::Result<()> {
    let s = NSString::from_str(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
    );
    let url = NSURL::URLWithString(&s).ok_or_else(|| io::Error::other("invalid settings URL"))?;
    crate::actions::open(&url)
}
