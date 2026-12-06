use objc2_foundation::{NSString, NSURL};
use std::{fs::File, io, path::Path};
#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    LikelyGranted,
    Denied,
    Unknown,
}
/// # Errors
/// Propagates unexpected failures at protected locations.
pub fn probe(home: &Path) -> io::Result<Access> {
    let mut state = Access::Unknown;
    for p in [
        "Library/Application Support/com.apple.TCC/TCC.db",
        "Library/Safari",
    ] {
        match File::open(home.join(p)) {
            Ok(_file) => state = Access::LikelyGranted,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(Access::Denied),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(state)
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
