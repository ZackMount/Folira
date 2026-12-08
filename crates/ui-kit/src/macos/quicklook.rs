//! Native macOS Quick Look integration via `QuickLookUI.framework` (`QLPreviewPanel`).
//!
//! Replaces the debug CLI `/usr/bin/qlmanage -p` with the same `AppKit` preview panel Finder uses:
//! - No `[DEBUG]` window title prefix
//! - No extra `qlmanage` icon in the Dock
//! - Native media autoplay (audio & video), Markup, Share, and Open With controls
//! - Multi-item preview navigation and seamless live reload on selection changes

use block2::RcBlock;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol},
};
use objc2_app_kit::{NSApplication, NSEvent, NSEventType, NSResponder, NSWindow};
use objc2_foundation::{NSOperationQueue, NSURL};
use std::{
    cell::{Cell, RefCell},
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[link(name = "QuickLookUI", kind = "framework")]
unsafe extern "C" {}

static QL_SEQ: AtomicU64 = AtomicU64::new(0);
static QL_WANT_OPEN: AtomicBool = AtomicBool::new(false);

thread_local! {
    static QL_CONTROLLER: RefCell<Option<Retained<QuickLookController>>> = const { RefCell::new(None) };
    static QL_URLS: RefCell<Vec<Retained<NSURL>>> = const { RefCell::new(Vec::new()) };
    static QL_PATHS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    #[unsafe(super(NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FoliraQuickLookController"]
    struct QuickLookController;

    unsafe impl NSObjectProtocol for QuickLookController {}

    impl QuickLookController {
        #[unsafe(method(acceptsPreviewPanelControl:))]
        fn accepts_preview_panel_control(&self, _panel: *mut AnyObject) -> Bool {
            Bool::YES
        }

        #[unsafe(method(beginPreviewPanelControl:))]
        fn begin_preview_panel_control(&self, panel: *mut AnyObject) {
            if panel.is_null() {
                return;
            }
            // SAFETY: AppKit invokes `beginPreviewPanelControl:` on the main thread with a live
            // `QLPreviewPanel`. `self` implements all required data-source and delegate selectors.
            unsafe {
                let _: () = msg_send![panel, setDataSource: self];
                let _: () = msg_send![panel, setDelegate: self];
            }
        }

        #[unsafe(method(endPreviewPanelControl:))]
        fn end_preview_panel_control(&self, panel: *mut AnyObject) {
            QL_WANT_OPEN.store(false, Ordering::Release);
            if panel.is_null() {
                return;
            }
            // SAFETY: AppKit invokes `endPreviewPanelControl:` on the main thread with a live
            // `QLPreviewPanel`. Clearing dataSource/delegate detaches cleanly before panel close.
            unsafe {
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![panel, setDataSource: nil];
                let _: () = msg_send![panel, setDelegate: nil];
            }
        }

        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn number_of_preview_items(&self, _panel: *mut AnyObject) -> isize {
            QL_URLS.with(|urls| urls.borrow().len().cast_signed())
        }

        #[unsafe(method(previewPanel:previewItemAtIndex:))]
        fn preview_item_at_index(&self, _panel: *mut AnyObject, index: isize) -> *mut AnyObject {
            if index < 0 {
                return std::ptr::null_mut();
            }
            QL_URLS.with(|urls| {
                let list = urls.borrow();
                list.get(index as usize).map_or(std::ptr::null_mut(), |url| {
                    // `NSURL` natively conforms to `QLPreviewItem` on macOS. Autoreleasing a
                    // retained clone keeps the returned object valid even if `QL_URLS` updates
                    // on the very next frame.
                    Retained::autorelease_return(url.clone()).cast::<AnyObject>()
                })
            })
        }

        #[unsafe(method(previewPanel:handleEvent:))]
        fn handle_event(&self, _panel: *mut AnyObject, event: *mut NSEvent) -> Bool {
            if event.is_null() {
                return Bool::NO;
            }
            // SAFETY: AppKit delivers a live `NSEvent` on the main thread.
            let ev = unsafe { &*event };
            let kind = ev.r#type();
            if kind != NSEventType::KeyDown && kind != NSEventType::KeyUp {
                return Bool::NO;
            }
            let code = ev.keyCode();
            // Forward Up/Down (126/125) and single-item Left/Right (123/124) key down/up events
            // to the main Folira window so arrow keys navigate the list and live-update Quick Look
            // like Finder without leaving egui with stuck key state.
            let single = QL_URLS.with(|u| u.borrow().len() <= 1);
            if (matches!(code, 125 | 126) || (single && matches!(code, 123 | 124)))
                && let Some(mtm) = MainThreadMarker::new()
            {
                let app = NSApplication::sharedApplication(mtm);
                if let Some(win) = app.mainWindow() {
                    win.sendEvent(ev);
                    return Bool::YES;
                }
            }
            Bool::NO
        }
    }
);

impl QuickLookController {
    fn shared(mtm: MainThreadMarker) -> Retained<Self> {
        QL_CONTROLLER.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some(existing) = guard.as_ref() {
                return existing.clone();
            }
            // SAFETY: `QuickLookController` has no ivars; standard `NSResponder` `init` is valid
            // on the AppKit main thread.
            let created: Retained<Self> = unsafe { msg_send![mtm.alloc::<Self>(), init] };
            *guard = Some(created.clone());
            created
        })
    }
}

fn ql_panel_class() -> io::Result<&'static AnyClass> {
    AnyClass::get(c"QLPreviewPanel")
        .ok_or_else(|| io::Error::other("QuickLookUI QLPreviewPanel class unavailable"))
}

fn shared_panel_if_exists() -> Option<*mut AnyObject> {
    let cls = AnyClass::get(c"QLPreviewPanel")?;
    // SAFETY: `sharedPreviewPanelExists` and `sharedPreviewPanel` are standard `QLPreviewPanel`
    // class methods invoked on the AppKit main thread.
    unsafe {
        let exists: Bool = msg_send![cls, sharedPreviewPanelExists];
        if !exists.as_bool() {
            return None;
        }
        let panel: *mut AnyObject = msg_send![cls, sharedPreviewPanel];
        (!panel.is_null()).then_some(panel)
    }
}

fn panel_is_visible(panel: *mut AnyObject) -> bool {
    if panel.is_null() {
        return false;
    }
    // SAFETY: `panel` is a live `QLPreviewPanel` (subclass of `NSPanel`/`NSWindow`) on main thread.
    unsafe {
        let visible: Bool = msg_send![panel, isVisible];
        visible.as_bool()
    }
}

fn link_next_responder(host: &NSResponder, controller: &QuickLookController) {
    let target_ptr = std::ptr::from_ref::<NSResponder>(controller);
    if std::ptr::from_ref(host) == target_ptr {
        return;
    }
    let mut cur: Retained<NSResponder> = {
        // SAFETY: `host` is a live AppKit `NSResponder` accessed on the main thread.
        let Some(next) = (unsafe { host.nextResponder() }) else {
            // SAFETY: Attaching a live main-thread `NSResponder` at the tail of the chain.
            unsafe { host.setNextResponder(Some(controller)) };
            return;
        };
        if std::ptr::from_ref(&*next) == target_ptr {
            return;
        }
        next
    };
    for _ in 0..16 {
        // SAFETY: `cur` is a live `Retained<NSResponder>` on the main thread.
        let Some(next) = (unsafe { cur.nextResponder() }) else {
            // SAFETY: Appending `controller` at the tail preserves all existing responders with no cycle.
            unsafe { cur.setNextResponder(Some(controller)) };
            return;
        };
        if std::ptr::from_ref(&*next) == target_ptr {
            return;
        }
        cur = next;
    }
}

fn attach_to_responder_chain(mtm: MainThreadMarker, controller: &QuickLookController) {
    let app = NSApplication::sharedApplication(mtm);
    let ql_cls = AnyClass::get(c"QLPreviewPanel");
    let is_ql_panel = |w: &NSWindow| {
        ql_cls.is_some_and(|c| {
            // SAFETY: `isKindOfClass:` is a standard `NSObject` method on a live `NSWindow`.
            let yes: Bool = unsafe { msg_send![w, isKindOfClass: c] };
            yes.as_bool()
        })
    };
    for win in [app.keyWindow(), app.mainWindow()].into_iter().flatten() {
        if !is_ql_panel(&win) {
            link_next_responder(&win, controller);
        }
    }
    link_next_responder(&app, controller);
}

fn validate_paths(paths: &[PathBuf]) -> io::Result<()> {
    if paths
        .iter()
        .any(|p| p.is_absolute() && NSURL::from_file_path(p).is_some())
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Quick Look received no valid file URLs",
        ))
    }
}

fn set_items(paths: &[PathBuf]) -> io::Result<()> {
    let urls: Vec<Retained<NSURL>> = paths
        .iter()
        .filter(|p| p.is_absolute())
        .filter_map(NSURL::from_file_path)
        .collect();
    if urls.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Quick Look received no valid file URLs",
        ));
    }
    QL_URLS.with(|slot| *slot.borrow_mut() = urls);
    QL_PATHS.with(|slot| *slot.borrow_mut() = paths.to_vec());
    Ok(())
}

fn same_paths(paths: &[PathBuf]) -> bool {
    QL_PATHS.with(|slot| *slot.borrow() == paths)
}

fn bind_and_reload(panel: *mut AnyObject, controller: &QuickLookController) {
    // SAFETY: `panel` is the live `QLPreviewPanel` singleton on the main thread; `controller` is
    // kept alive in `QL_CONTROLLER` for the application's lifetime.
    unsafe {
        let _: () = msg_send![panel, updateController];
        let current: *mut AnyObject = msg_send![panel, currentController];
        if current.is_null() {
            let _: () = msg_send![panel, setDataSource: controller];
            let _: () = msg_send![panel, setDelegate: controller];
        }
        let _: () = msg_send![panel, reloadData];
        let _: () = msg_send![panel, setCurrentPreviewItemIndex: 0_isize];
        let _: () = msg_send![panel, refreshCurrentPreviewItem];
    }
}

fn close_now() {
    QL_WANT_OPEN.store(false, Ordering::Release);
    if let Some(panel) = shared_panel_if_exists()
        && panel_is_visible(panel)
    {
        // SAFETY: `orderOut:` is a standard `NSWindow` method on the main thread.
        unsafe {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![panel, orderOut: nil];
        }
    }
    QL_URLS.with(|slot| slot.borrow_mut().clear());
    QL_PATHS.with(|slot| slot.borrow_mut().clear());
}

fn open_or_reload_now(mtm: MainThreadMarker, paths: &[PathBuf]) {
    if set_items(paths).is_err() {
        QL_WANT_OPEN.store(false, Ordering::Release);
        return;
    }
    let controller = QuickLookController::shared(mtm);
    attach_to_responder_chain(mtm, &controller);
    let Ok(cls) = ql_panel_class() else {
        QL_WANT_OPEN.store(false, Ordering::Release);
        return;
    };
    // SAFETY: `sharedPreviewPanel` and `makeKeyAndOrderFront:` are standard `QLPreviewPanel`
    // methods invoked on the AppKit main thread outside `winit::EventHandler::handle_event`.
    let panel: *mut AnyObject = unsafe { msg_send![cls, sharedPreviewPanel] };
    if panel.is_null() {
        QL_WANT_OPEN.store(false, Ordering::Release);
        return;
    }
    // SAFETY: `panel` was verified non-null on the main thread; `makeKeyAndOrderFront:` is a
    // standard `NSWindow` selector.
    unsafe {
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![panel, makeKeyAndOrderFront: nil];
    }
    bind_and_reload(panel, &controller);
}

/// Defer `QLPreviewPanel` mutations onto `NSOperationQueue::mainQueue()` so `AppKit` executes them
/// on a top-level runloop turn after `winit::EventHandler::handle_event` returns. Calling
/// `makeKeyAndOrderFront:` + `refreshCurrentPreviewItem` synchronously inside `App::update` lets
/// Quick Look's internal `-[NSApplication nextEventMatchingMask:...]` spin fire `winit`'s queued
/// `CFRunLoopPerformBlock` closures re-entrantly while `EventHandler` is still borrowed (`SIGABRT`).
fn enqueue_main(seq: u64, task: impl FnOnce(MainThreadMarker) + 'static) {
    let slot = Cell::new(Some(task));
    let block = RcBlock::new(move || {
        if QL_SEQ.load(Ordering::Acquire) != seq {
            return;
        }
        if let Some(mtm) = MainThreadMarker::new()
            && let Some(run) = slot.take()
        {
            run(mtm);
        }
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` retains the
    // block until it executes on the AppKit main thread.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

/// Returns `true` when the native `QLPreviewPanel` is visible or scheduled to open.
#[must_use]
pub fn is_open() -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    QL_WANT_OPEN.load(Ordering::Acquire) || shared_panel_if_exists().is_some_and(panel_is_visible)
}

/// Toggle the native macOS Quick Look panel for `paths`.
///
/// - If Quick Look is currently open showing the exact same `paths`, closes it cleanly.
/// - If Quick Look is open showing different items, switches immediately in place.
/// - If Quick Look is closed, opens the native panel with media autoplay enabled.
///
/// Actual `QLPreviewPanel` presentation runs on the next main-queue turn so Quick Look's internal
/// runloop spin never re-enters `winit`'s active event handler.
///
/// # Errors
/// Returns an error if called off the main thread, `QuickLookUI` is unavailable, or `paths`
/// contains no valid file URLs.
pub fn toggle(paths: &[PathBuf]) -> io::Result<()> {
    let _mtm = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("Quick Look must run on the main thread"))?;
    let _cls = ql_panel_class()?;
    let closing =
        shared_panel_if_exists().is_some_and(|panel| panel_is_visible(panel) && same_paths(paths));
    if closing {
        close();
        return Ok(());
    }
    validate_paths(paths)?;
    let owned = paths.to_vec();
    QL_WANT_OPEN.store(true, Ordering::Release);
    let seq = QL_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    enqueue_main(seq, move |mtm| {
        if shared_panel_if_exists()
            .is_some_and(|panel| panel_is_visible(panel) && same_paths(&owned))
        {
            close_now();
        } else {
            open_or_reload_now(mtm, &owned);
        }
    });
    Ok(())
}

/// Live-update the Quick Look preview items when selection changes while the panel is open.
/// Does nothing when Quick Look is closed.
///
/// # Errors
/// Returns an error if `paths` contains no valid file URLs while the panel is open.
pub fn update_if_open(paths: &[PathBuf]) -> io::Result<()> {
    if MainThreadMarker::new().is_none() || paths.is_empty() || !is_open() || same_paths(paths) {
        return Ok(());
    }
    validate_paths(paths)?;
    let owned = paths.to_vec();
    let seq = QL_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    enqueue_main(seq, move |mtm| {
        let visible = shared_panel_if_exists().is_some_and(panel_is_visible);
        if !visible && !QL_WANT_OPEN.load(Ordering::Acquire) {
            return;
        }
        if same_paths(&owned) {
            return;
        }
        if visible {
            if set_items(&owned).is_err() {
                return;
            }
            if let Some(panel) = shared_panel_if_exists() {
                let controller = QuickLookController::shared(mtm);
                attach_to_responder_chain(mtm, &controller);
                bind_and_reload(panel, &controller);
            }
        } else {
            open_or_reload_now(mtm, &owned);
        }
    });
    Ok(())
}

/// Close the native Quick Look panel asynchronously on the main queue (safe inside `App::update`).
pub fn close() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    QL_WANT_OPEN.store(false, Ordering::Release);
    let seq = QL_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    enqueue_main(seq, |_| close_now());
}

/// Close the native Quick Look panel synchronously during process shutdown (`App::on_exit`).
pub fn close_sync() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    QL_SEQ.fetch_add(1, Ordering::AcqRel);
    close_now();
}

#[cfg(test)]
mod tests {
    use super::validate_paths;
    use std::path::PathBuf;

    #[test]
    fn validate_paths_rejects_empty_and_relative_paths() {
        assert!(validate_paths(&[]).is_err());
        assert!(validate_paths(&[PathBuf::from("relative/file.txt")]).is_err());
        assert!(validate_paths(&[PathBuf::from("/tmp/example.txt")]).is_ok());
    }
}
