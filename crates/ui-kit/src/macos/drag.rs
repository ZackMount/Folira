//! Native macOS Finder-compatible `.app` file drag-and-drop and bundle discovery.
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSPasteboardWriting, NSWorkspace,
};
use objc2_foundation::{NSArray, NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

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
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy | NSDragOperation::Link | NSDragOperation::Generic
        }
    }
);

impl DragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `DragSource` has no instance variables; standard NSObject `init` is valid.
        unsafe { objc2::msg_send![mtm.alloc::<Self>(), init] }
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
    begin_files_drag(window_title, &[path.to_path_buf()])
}

/// Start a native macOS `AppKit` `NSDraggingSession` carrying one or more file URLs so the
/// user can drag files directly from Folira into Finder, chat apps, editors, or Trash.
#[must_use]
pub fn begin_files_drag(window_title: &str, paths: &[PathBuf]) -> bool {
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
    let workspace = NSWorkspace::sharedWorkspace();
    let mut drag_items = Vec::with_capacity(paths.len().min(64));
    for (idx, path) in paths.iter().take(64).enumerate() {
        let ns_path = NSString::from_str(&path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*url);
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
    }
    let items = NSArray::from_retained_slice(&drag_items);
    // Keep the drag source pinned for the main thread's lifetime so AppKit always has a live delegate.
    let source = DRAG_SOURCE.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| DragSource::new(mtm))
            .clone()
    });
    let source_proto: &ProtocolObject<dyn NSDraggingSource> = ProtocolObject::from_ref(&*source);
    let _session = view.beginDraggingSessionWithItems_event_source(&items, &event, source_proto);
    true
}
