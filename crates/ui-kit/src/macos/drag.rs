//! Native macOS Finder-compatible file drag-and-drop and `.app` bundle discovery.
//!
//! Writes standardized path-based `public.file-url` strings (`file:///...`) onto per-item
//! `NSPasteboardItem`s plus legacy `NSFilenamesPboardType` onto the dragging pasteboard, so
//! Finder, QQ, `WeChat`, Electron, Qt, and browser drop targets always receive real files rather
//! than opaque `file:///.file/id=...` file-reference URLs.

use block2::RcBlock;
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardWriting,
    NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSBundle, NSOperationQueue, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// How Folira negotiates macOS drag-and-drop transfers with external drop targets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DragTransferMode {
    /// Transfer the actual file via `NSDragOperation::Copy` (default; works seamlessly with
    /// QQ, `WeChat`, browsers, chat apps, and Finder copy).
    #[default]
    Copy,
    /// Offer `Move | Copy | Generic` (Finder moves on the same volume and copies elsewhere).
    Move,
    /// Offer a file reference/alias via `NSDragOperation::Link`.
    Reference,
}

impl DragTransferMode {
    #[must_use]
    pub const fn operation_mask(self) -> NSDragOperation {
        match self {
            Self::Copy => NSDragOperation::Copy,
            Self::Move => NSDragOperation::Move
                .union(NSDragOperation::Copy)
                .union(NSDragOperation::Generic),
            Self::Reference => NSDragOperation::Link,
        }
    }
}

/// Mask used exclusively when dragging `Folira.app` into System Settings -> Full Disk Access.
const SYSTEM_SETTINGS_DRAG_MASK: NSDragOperation = NSDragOperation::Copy
    .union(NSDragOperation::Generic)
    .union(NSDragOperation::Link);

static ACTIVE_DRAG_MASK: AtomicUsize = AtomicUsize::new(NSDragOperation::Copy.0);

thread_local! {
    static DRAG_SOURCE: RefCell<Option<Retained<DragSource>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FoliraFileDragSource"]
    struct DragSource;

    unsafe impl NSObjectProtocol for DragSource {}

    unsafe impl NSDraggingSource for DragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn dragging_session_source_operation_mask(
            &self,
            _session: &NSDraggingSession,
            context: NSDraggingContext,
        ) -> NSDragOperation {
            if context == NSDraggingContext::WithinApplication {
                NSDragOperation::None
            } else {
                NSDragOperation(ACTIVE_DRAG_MASK.load(Ordering::Acquire))
            }
        }
    }
);

impl DragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `DragSource` has no instance variables; standard NSObject `init` is valid.
        unsafe { objc2::msg_send![mtm.alloc::<Self>(), init] }
    }
}

fn standardized_file_url_string(path: &Path) -> Option<Retained<NSString>> {
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath_isDirectory(&ns_path, path.is_dir());
    let std_url = url.standardizedURL().unwrap_or(url);
    std_url.absoluteString()
}

fn file_pasteboard_item(path: &Path) -> Option<Retained<NSPasteboardItem>> {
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

fn append_legacy_filenames(board: &NSPasteboard, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let ns_paths: Vec<Retained<NSString>> = paths
        .iter()
        .map(|p| NSString::from_str(&p.to_string_lossy()))
        .collect();
    let arr = NSArray::from_retained_slice(&ns_paths);
    let filenames_type = NSString::from_str("NSFilenamesPboardType");
    let types = NSArray::from_retained_slice(std::slice::from_ref(&filenames_type));
    // SAFETY: `addTypes:owner:` and `setPropertyList:forType:` are standard `NSPasteboard`
    // methods; `NSArray<NSString>` is a valid property list for `NSFilenamesPboardType`.
    unsafe {
        let _ = board.addTypes_owner(&types, None);
        let _ = board.setPropertyList_forType(&arr, &filenames_type);
    }
}

/// Return the enclosing `.app` bundle path when running inside a packaged macOS app,
/// falling back to the current executable path during `cargo run`.
#[must_use]
pub fn current_app_bundle() -> Option<PathBuf> {
    let bundle = NSBundle::mainBundle();
    let url = bundle.bundleURL();
    let path = url.path().map(|s| PathBuf::from(s.to_string()))?;
    if path.extension().is_some_and(|e| e == "app") {
        Some(path)
    } else {
        std::env::current_exe().ok()
    }
}

/// Select `path` inside Finder.
pub fn reveal_in_finder(path: &Path) {
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&ns_path);
    let urls = NSArray::from_retained_slice(&[url]);
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
}

/// Start a genuine macOS `AppKit` `NSDraggingSession` carrying `path` as a file URL,
/// allowing the user to drop `Folira.app` straight into System Settings -> Full Disk Access.
#[must_use]
pub fn begin_file_drag(window_title: &str, path: &Path) -> bool {
    begin_files_drag_with_mask(
        window_title,
        &[path.to_path_buf()],
        SYSTEM_SETTINGS_DRAG_MASK,
    )
}

/// Start a native macOS `AppKit` `NSDraggingSession` carrying one or more real files so the
/// user can drag files directly from Folira into QQ, `WeChat`, Finder, browsers, editors, or Trash.
#[must_use]
pub fn begin_files_drag(window_title: &str, paths: &[PathBuf], mode: DragTransferMode) -> bool {
    begin_files_drag_with_mask(window_title, paths, mode.operation_mask())
}

fn begin_files_drag_with_mask(
    window_title: &str,
    paths: &[PathBuf],
    mask: NSDragOperation,
) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(event) = app.currentEvent() else {
        return false;
    };
    let Some(window) = super::titled(window_title).or_else(|| app.keyWindow()) else {
        return false;
    };
    let Some(view) = window.contentView() else {
        return false;
    };
    let loc = view.convertPoint_fromView(event.locationInWindow(), None);
    let owned_paths: Vec<PathBuf> = paths.iter().take(64).cloned().collect();
    // Defer `beginDraggingSessionWithItems:event:source:` onto the main queue so AppKit
    // initiates drag tracking outside `winit::EventHandler::handle_event`.
    let task = Cell::new(Some((view, event, owned_paths)));
    let block = RcBlock::new(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some((view, event, owned_paths)) = task.take() else {
            return;
        };
        let workspace = NSWorkspace::sharedWorkspace();
        let mut drag_items = Vec::with_capacity(owned_paths.len());
        let mut valid_paths = Vec::with_capacity(owned_paths.len());
        for (idx, path) in owned_paths.iter().enumerate() {
            let Some(pb_item) = file_pasteboard_item(path) else {
                continue;
            };
            let ns_path = NSString::from_str(&path.to_string_lossy());
            let writer: &ProtocolObject<dyn NSPasteboardWriting> =
                ProtocolObject::from_ref(&*pb_item);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
            let icon = workspace.iconForFile(&ns_path);
            let stack = (idx.min(4) as f64) * 3.0;
            let frame = NSRect::new(
                NSPoint::new(loc.x - 24. + stack, loc.y - 24. - stack),
                NSSize::new(48., 48.),
            );
            let icon_obj: &AnyObject = icon.as_ref();
            // SAFETY: `icon` is a valid `NSImage` accepted as `NSDraggingItem`'s contents object.
            unsafe { item.setDraggingFrame_contents(frame, Some(icon_obj)) };
            drag_items.push(item);
            valid_paths.push(path.clone());
        }
        if drag_items.is_empty() {
            return;
        }
        let items = NSArray::from_retained_slice(&drag_items);
        // Keep the drag source pinned for the main thread's lifetime so AppKit always has a live delegate.
        let source = DRAG_SOURCE.with(|slot| {
            slot.borrow_mut()
                .get_or_insert_with(|| DragSource::new(mtm))
                .clone()
        });
        ACTIVE_DRAG_MASK.store(mask.0, Ordering::Release);
        let source_proto: &ProtocolObject<dyn NSDraggingSource> =
            ProtocolObject::from_ref(&*source);
        let session = view.beginDraggingSessionWithItems_event_source(&items, &event, source_proto);
        append_legacy_filenames(&session.draggingPasteboard(), &valid_paths);
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` retains
    // captured AppKit objects until execution completes on the main thread.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        DragTransferMode, append_legacy_filenames, file_pasteboard_item,
        standardized_file_url_string,
    };
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSDragOperation, NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString,
        NSPasteboardWriting,
    };
    use objc2_foundation::{NSArray, NSString};

    #[test]
    fn drag_transfer_modes_expose_exact_appkit_masks() {
        assert_eq!(DragTransferMode::default(), DragTransferMode::Copy);
        assert_eq!(
            DragTransferMode::Copy.operation_mask(),
            NSDragOperation::Copy
        );
        assert_eq!(
            DragTransferMode::Move.operation_mask(),
            NSDragOperation::Move
                .union(NSDragOperation::Copy)
                .union(NSDragOperation::Generic)
        );
        assert_eq!(
            DragTransferMode::Reference.operation_mask(),
            NSDragOperation::Link
        );
        assert!(
            !DragTransferMode::Copy
                .operation_mask()
                .contains(NSDragOperation::Link)
        );
    }

    #[test]
    fn drag_pasteboard_writes_path_file_urls_and_legacy_filenames_without_reference_urls()
    -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let a = dir.path().join("hello world.txt");
        let b = dir.path().join("文档.pdf");
        std::fs::write(&a, b"a")?;
        std::fs::write(&b, b"b")?;
        let paths = vec![a.clone(), b.clone()];

        for p in &paths {
            let url = standardized_file_url_string(p)
                .expect("file URL")
                .to_string();
            assert!(url.starts_with("file:///"), "expected path URL, got {url}");
            assert!(
                !url.contains("/.file/id="),
                "must never emit opaque file-reference URL: {url}"
            );
        }

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let writers: Vec<_> = paths
            .iter()
            .map(|p| {
                let item = file_pasteboard_item(p).expect("pasteboard item");
                ProtocolObject::<dyn NSPasteboardWriting>::from_retained(item)
            })
            .collect();
        assert!(board.writeObjects(&NSArray::from_retained_slice(&writers)));
        append_legacy_filenames(&board, &paths);

        // 1. Both standardized `public.file-url` items survive alongside legacy filenames.
        let items = board.pasteboardItems().expect("pasteboard items");
        assert_eq!(items.len(), 2);
        // SAFETY: `NSPasteboardTypeFileURL` and `NSPasteboardTypeString` are static AppKit constants.
        let (file_url_ty, str_ty) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString) };
        for item in &items {
            let u = item
                .stringForType(file_url_ty)
                .expect("public.file-url")
                .to_string();
            assert!(u.starts_with("file:///"), "unexpected URL {u}");
            assert!(!u.contains("/.file/id="), "reference URL leaked: {u}");
            // Drag pasteboard omits plain text so chat/editor targets attach the file, not its name.
            assert!(item.stringForType(str_ty).is_none());
        }

        // 2. Legacy `NSFilenamesPboardType` contains both raw POSIX paths for QQ/WeChat/Electron/Qt.
        let plist = board
            .propertyListForType(&NSString::from_str("NSFilenamesPboardType"))
            .expect("NSFilenamesPboardType plist");
        let raw_arr = plist
            .downcast_ref::<NSArray>()
            .expect("NSArray of filenames");
        assert_eq!(raw_arr.len(), 2);
        let first = raw_arr
            .objectAtIndex(0)
            .downcast_ref::<NSString>()
            .expect("NSString")
            .to_string();
        let second = raw_arr
            .objectAtIndex(1)
            .downcast_ref::<NSString>()
            .expect("NSString")
            .to_string();
        assert_eq!(first, a.to_string_lossy());
        assert_eq!(second, b.to_string_lossy());

        // 3. Modern Cocoa `readObjectsForClasses:@[[NSURL class]]` also resolves both file URLs.
        let cls = objc2::class!(NSURL);
        let classes = NSArray::from_slice(&[cls]);
        // SAFETY: `NSURL` implements `NSPasteboardReading`; `options: None` reads all file URLs.
        let read_objs = unsafe { board.readObjectsForClasses_options(&classes, None) }
            .expect("NSURL pasteboard objects");
        assert_eq!(read_objs.len(), 2);
        let resolved: Vec<String> = read_objs
            .iter()
            .map(|o| {
                o.downcast_ref::<objc2_foundation::NSURL>()
                    .expect("NSURL")
                    .path()
                    .expect("file path")
                    .to_string()
            })
            .collect();
        assert_eq!(
            resolved,
            vec![
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
            ]
        );
        Ok(())
    }
}
