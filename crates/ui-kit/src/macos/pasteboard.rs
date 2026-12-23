use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardTypeFileURL,
    NSPasteboardTypeString, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSString, NSURL};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

const FILENAMES_PBOARD_TYPE: &str = "NSFilenamesPboardType";
const CONCEALED: &str = "org.nspasteboard.ConcealedType";

/// Keeps locally scoped secrets off Universal Clipboard and marks them for
/// clipboard managers that honor the concealed type.
///
/// # Errors
/// Returns an error if `AppKit` cannot create or publish the clipboard item.
pub fn write_sensitive_text(text: &str) -> io::Result<()> {
    sensitive_text_to(&NSPasteboard::generalPasteboard(), text)
}

fn sensitive_text_to(board: &NSPasteboard, text: &str) -> io::Result<()> {
    let item = NSPasteboardItem::new();
    // SAFETY: NSPasteboardTypeString is an immutable AppKit constant.
    let ty = unsafe { NSPasteboardTypeString };
    if !item.setString_forType(&NSString::from_str(text), ty)
        || !item.setString_forType(&NSString::from_str(""), &NSString::from_str(CONCEALED))
    {
        return Err(io::Error::other(
            "Could not prepare a private clipboard item",
        ));
    }
    let writer = ProtocolObject::<dyn NSPasteboardWriting>::from_retained(item);
    board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    if !board.writeObjects(&NSArray::from_retained_slice(&[writer])) {
        return Err(io::Error::other("Could not copy to the local clipboard"));
    }
    Ok(())
}

pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    pub cut: Option<(isize, String)>,
}

pub(super) fn standardized_file_url_string(path: &Path) -> Option<Retained<NSString>> {
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath_isDirectory(&ns_path, path.is_dir());
    let std_url = url.standardizedURL().unwrap_or(url);
    std_url.absoluteString()
}

pub(super) fn file_pasteboard_item(path: &Path) -> Option<Retained<NSPasteboardItem>> {
    let url_str = standardized_file_url_string(path)?;
    let item = NSPasteboardItem::new();
    // SAFETY: `NSPasteboardTypeFileURL` is an immutable process-lifetime AppKit constant.
    let file_url_type = unsafe { NSPasteboardTypeFileURL };
    if item.setString_forType(&url_str, file_url_type) {
        Some(item)
    } else {
        None
    }
}

pub(super) fn append_legacy_filenames(
    board: &NSPasteboard,
    paths: &[PathBuf],
    marker: Option<(&str, &str)>,
) -> io::Result<()> {
    let names: Vec<_> = paths
        .iter()
        .map(|p| NSString::from_str(&p.to_string_lossy()))
        .collect();
    let filenames = NSArray::from_retained_slice(&names);
    let filenames_type = NSString::from_str(FILENAMES_PBOARD_TYPE);
    let marker = marker.map(|(kind, payload)| (NSString::from_str(kind), payload));
    let mut types = vec![filenames_type.clone()];
    types.extend(marker.iter().map(|(kind, _)| kind.clone()));
    let types = NSArray::from_retained_slice(&types);
    // SAFETY: No owner is passed and the NSArray of retained NSStrings is a
    // valid property list. All the objects live through both synchronous calls.
    let written = unsafe {
        board.addTypes_owner(&types, None);
        board.setPropertyList_forType(&filenames, &filenames_type)
    };
    if !written {
        return Err(io::Error::other("pasteboard filenames write failed"));
    }
    if let Some((kind, payload)) = marker
        && !board.setString_forType(&NSString::from_str(payload), &kind)
    {
        return Err(io::Error::other("pasteboard marker write failed"));
    }
    Ok(())
}

fn write_files_to_board(
    board: &NSPasteboard,
    paths: &[PathBuf],
    marker: Option<(&str, &str)>,
) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty file list",
        ));
    }
    let mut writers = Vec::with_capacity(paths.len());
    for path in paths {
        let item = file_pasteboard_item(path)
            .ok_or_else(|| io::Error::other("pasteboard file URL write failed"))?;
        // Clipboard items also carry the filename as text. Drag items omit
        // this representation so receiving apps attach files instead.
        let name = path
            .file_name()
            .map_or_else(|| path.to_string_lossy(), OsStr::to_string_lossy);
        // SAFETY: NSPasteboardTypeString is an immutable process-lifetime AppKit constant.
        let text_type = unsafe { NSPasteboardTypeString };
        if !item.setString_forType(&NSString::from_str(&name), text_type) {
            return Err(io::Error::other("pasteboard name write failed"));
        }
        writers.push(ProtocolObject::<dyn NSPasteboardWriting>::from_retained(
            item,
        ));
    }
    board.clearContents();
    if !board.writeObjects(&NSArray::from_retained_slice(&writers)) {
        return Err(io::Error::other("pasteboard write failed"));
    }
    append_legacy_filenames(board, paths, marker)
}

fn board_has_files(board: &NSPasteboard) -> bool {
    // SAFETY: `NSPasteboardTypeFileURL` is an immutable process-lifetime AppKit constant.
    let file_url_ty = unsafe { NSPasteboardTypeFileURL };
    let file_types = NSArray::from_slice(&[file_url_ty]);
    if board.canReadItemWithDataConformingToTypes(&file_types) {
        return true;
    }
    let legacy = NSString::from_str(FILENAMES_PBOARD_TYPE);
    board
        .types()
        .is_some_and(|types| (0..types.count()).any(|i| *types.objectAtIndex(i) == *legacy))
}

fn read_files_from_board(board: &NSPasteboard, marker: &str) -> io::Result<ClipboardFiles> {
    let revision = board.changeCount();
    let cut = board
        .stringForType(&NSString::from_str(marker))
        .map(|payload| (revision, payload.to_string()));
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push_unique = |paths: &mut Vec<PathBuf>, path: PathBuf| {
        if !path.as_os_str().is_empty() && seen.insert(path.clone()) {
            paths.push(path);
        }
    };
    // SAFETY: `NSPasteboardTypeFileURL` is an immutable process-lifetime AppKit constant.
    let file_url_ty = unsafe { NSPasteboardTypeFileURL };
    if let Some(items) = board.pasteboardItems() {
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            if let Some(raw) = item.stringForType(file_url_ty)
                && let Some(parsed) = NSURL::URLWithString(&raw)
                && parsed.isFileURL()
                && let Some(p) = parsed.filePathURL().unwrap_or(parsed).path()
            {
                push_unique(&mut paths, PathBuf::from(p.to_string()));
            }
        }
    }
    if paths.is_empty()
        && let Some(plist) = board.propertyListForType(&NSString::from_str(FILENAMES_PBOARD_TYPE))
        && let Some(arr) = plist.downcast_ref::<NSArray>()
    {
        for i in 0..arr.count() {
            let obj = arr.objectAtIndex(i);
            if let Some(s) = obj.downcast_ref::<NSString>() {
                push_unique(&mut paths, PathBuf::from(s.to_string()));
            }
        }
    }
    if board.changeCount() != revision {
        return Err(io::Error::other("pasteboard changed while reading files"));
    }
    Ok(ClipboardFiles { paths, cut })
}

/// # Errors
/// Reports an invalid file or rejected pasteboard representation.
pub fn write_files(paths: &[PathBuf], marker: Option<(&str, &str)>) -> io::Result<()> {
    write_files_to_board(&NSPasteboard::generalPasteboard(), paths, marker)
}

#[must_use]
pub fn has_files() -> bool {
    board_has_files(&NSPasteboard::generalPasteboard())
}

/// # Errors
/// Reports a pasteboard change while reading the list and its cut marker.
pub fn read_files(marker: &str) -> io::Result<ClipboardFiles> {
    read_files_from_board(&NSPasteboard::generalPasteboard(), marker)
}

fn clear_revision(board: &NSPasteboard, revision: isize) {
    // A completed move must not clear a newer clipboard, even another cut.
    if board.changeCount() == revision {
        board.clearContents();
    }
}

pub fn clear_if_unchanged(revision: isize) {
    clear_revision(&NSPasteboard::generalPasteboard(), revision);
}

#[cfg(test)]
pub(super) struct TestBoard(Retained<NSPasteboard>);

#[cfg(test)]
impl TestBoard {
    pub(super) fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        // Concurrent calls to pasteboardWithUniqueName returned the same
        // board on macOS 27.3. Distinguish both test processes and calls.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("com.folira.desktop.tests.{}.{id}", std::process::id());
        Self(NSPasteboard::pasteboardWithName(&NSString::from_str(&name)))
    }
}

#[cfg(test)]
impl std::ops::Deref for TestBoard {
    type Target = NSPasteboard;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestBoard {
    fn drop(&mut self) {
        // SAFETY: This retained board has a private test-only name. AppKit
        // declares releaseGlobally as a parameterless oneway void method.
        unsafe { objc2::msg_send![&*self.0, releaseGlobally] }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FILENAMES_PBOARD_TYPE, board_has_files, clear_revision, read_files_from_board,
        write_files_to_board,
    };
    use objc2_app_kit::{NSPasteboardTypeFileURL, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    use std::{fs, io};

    const MARKER: &str = "test.files.cut";

    #[test]
    fn private_boards_are_distinct_and_keep_their_own_contents() -> io::Result<()> {
        let a = super::TestBoard::new();
        let b = super::TestBoard::new();
        assert_ne!(a.name(), b.name());
        super::sensitive_text_to(&a, "first")?;
        super::sensitive_text_to(&b, "second")?;
        drop(b);
        // SAFETY: NSPasteboardTypeString is an immutable AppKit constant.
        let text = unsafe { NSPasteboardTypeString };
        assert_eq!(
            a.stringForType(text).expect("first board").to_string(),
            "first"
        );
        Ok(())
    }

    #[test]
    fn private_clipboard_preserves_the_text_and_concealed_marker() -> io::Result<()> {
        let board = super::TestBoard::new();
        super::sensitive_text_to(&board, "config\nsecond line")?;
        let items = board.pasteboardItems().expect("items");
        assert_eq!(items.count(), 1);
        let item = items.firstObject().expect("private text item");
        // SAFETY: NSPasteboardTypeString is an immutable AppKit constant.
        let plain = unsafe { NSPasteboardTypeString };
        assert_eq!(
            item.stringForType(plain).expect("text").to_string(),
            "config\nsecond line"
        );
        assert!(
            item.stringForType(&NSString::from_str(super::CONCEALED))
                .is_some()
        );
        board.clearContents();
        Ok(())
    }

    #[test]
    fn pasteboard_copy_and_cut_round_trip_standardized_urls_and_filenames() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let a = root.join("report final.pdf");
        let b = root.join("附件.zip");
        fs::write(&a, b"pdf")?;
        fs::write(&b, b"zip")?;

        let board = super::TestBoard::new();
        board.clearContents();
        assert!(!board_has_files(&board));

        write_files_to_board(&board, &[a.clone(), b.clone()], None)?;
        assert!(board_has_files(&board));
        // SAFETY: Static AppKit pasteboard type constants.
        let (file_ty, str_ty) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString) };
        let items = board.pasteboardItems().expect("items");
        assert_eq!(items.count(), 2);
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            let u = item.stringForType(file_ty).expect("file url").to_string();
            assert!(u.starts_with("file:///"), "expected path URL: {u}");
            assert!(!u.contains("/.file/id="), "reference URL leaked: {u}");
        }
        assert!(board.stringForType(str_ty).is_some());
        assert!(
            board
                .propertyListForType(&NSString::from_str(FILENAMES_PBOARD_TYPE))
                .is_some()
        );
        let copied = read_files_from_board(&board, MARKER)?;
        assert!(copied.cut.is_none());
        assert_eq!(copied.paths, vec![a.clone(), b.clone()]);

        write_files_to_board(
            &board,
            std::slice::from_ref(&a),
            Some((MARKER, "identity-data")),
        )?;
        let cut = read_files_from_board(&board, MARKER)?;
        let (revision, payload) = cut.cut.expect("cut revision");
        assert_eq!(payload, "identity-data");
        assert_eq!(cut.paths, vec![a]);
        write_files_to_board(
            &board,
            std::slice::from_ref(&b),
            Some((MARKER, "identity-data")),
        )?;
        clear_revision(&board, revision);
        let newer = read_files_from_board(&board, MARKER)?;
        assert_eq!(newer.paths, vec![b]);
        clear_revision(&board, newer.cut.expect("new cut").0);
        assert!(!board_has_files(&board));
        Ok(())
    }
}
