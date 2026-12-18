//! Launch Services and Finder handoff for the `AppKit` host.
use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use std::{io, path::Path};

fn file_url(path: &Path) -> io::Result<Retained<NSURL>> {
    NSURL::from_file_path(path).ok_or_else(|| io::Error::other("invalid file URL"))
}

/// # Errors
/// Reports malformed URLs and Launch Services refusal.
pub fn open_url(value: &str) -> io::Result<()> {
    let url = NSURL::URLWithString(&NSString::from_str(value))
        .ok_or_else(|| io::Error::other("invalid URL"))?;
    if NSWorkspace::sharedWorkspace().openURL(&url) {
        Ok(())
    } else {
        Err(io::Error::other("Launch Services rejected URL"))
    }
}

fn open(url: &NSURL) -> io::Result<()> {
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
    open(&*file_url(path)?)
}

/// # Errors
/// Reports invalid file URLs.
pub fn reveal_in_finder(paths: &[impl AsRef<Path>]) -> io::Result<()> {
    let urls = paths
        .iter()
        .map(|p| file_url(p.as_ref()))
        .collect::<io::Result<Vec<_>>>()?;
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&urls));
    Ok(())
}

/// System Settings may use a different language from the host application.
#[must_use]
pub fn privacy_label(key: &str, fallback: &str) -> String {
    let Some(bundle) = NSBundle::bundleWithPath(&NSString::from_str(
        "/System/Library/ExtensionKit/Extensions/SecurityPrivacyExtension.appex",
    )) else {
        return fallback.to_owned();
    };
    bundle
        .localizedStringForKey_value_table(
            &NSString::from_str(key),
            Some(&NSString::from_str(fallback)),
            Some(&NSString::from_str("Localizable")),
        )
        .to_string()
}
