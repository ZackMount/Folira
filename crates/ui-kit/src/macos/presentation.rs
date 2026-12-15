use super::{
    APP_HIDDEN, activate_immediately, app, dock, has_visible_window, is_auto_reopen_suppressed,
    is_hidden, main_window_title, set_hidden_state, set_main_window_title, summon_open, titled,
};
use block2::RcBlock;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSApplicationDidBecomeActiveNotification, NSApplicationDidHideNotification,
    NSApplicationDidResignActiveNotification, NSApplicationDidUnhideNotification,
    NSWindowDidChangeOcclusionStateNotification, NSWindowDidDeminiaturizeNotification,
    NSWindowDidMiniaturizeNotification, NSWindowOcclusionState, NSWorkspace,
    NSWorkspaceDidMountNotification, NSWorkspaceDidRenameVolumeNotification,
    NSWorkspaceDidUnmountNotification, NSWorkspaceDidWakeNotification,
};
use objc2_foundation::{
    NSAppleEventManager, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter,
    NSString,
};
use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

const K_CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const K_AE_REOPEN_APPLICATION: u32 = u32::from_be_bytes(*b"rapp");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Presentation {
    Occluded,
    Inactive,
    Active,
}
static STATE: AtomicU8 = AtomicU8::new(Presentation::Active as u8);
static CALLBACK: OnceLock<Box<dyn Fn(Presentation) + Send + Sync>> = OnceLock::new();
static ROOT_CTX: OnceLock<egui::Context> = OnceLock::new();

thread_local! {
    static REOPEN_HANDLER: RefCell<Option<Retained<ReopenHandler>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FoliraReopenHandler"]
    struct ReopenHandler;

    unsafe impl NSObjectProtocol for ReopenHandler {}

    impl ReopenHandler {
        #[unsafe(method(handleReopen:withReplyEvent:))]
        fn handle_reopen(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
            reopen_from_system();
        }
    }
);

impl ReopenHandler {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `ReopenHandler` has no ivars; standard `NSObject` `init` is valid on main thread.
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

pub(super) fn request_root_repaint() {
    if let Some(ctx) = ROOT_CTX.get() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Register (or re-confirm) our `kAEReopenApplication` (`'aevt'/'rapp'`) Apple Event handler so
/// clicking the Dock icon or relaunching from Spotlight/Finder always reopens the main window on
/// the very first click — even when the app is already active with zero visible windows.
pub fn ensure_reopen_handler(main_title: &str) {
    set_main_window_title(main_title);
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let handler = REOPEN_HANDLER.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| ReopenHandler::new(mtm))
            .clone()
    });
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: `handler` is retained for the lifetime of the main thread and implements
    // `handleReopen:withReplyEvent:` with the exact two-object Apple Event handler ABI.
    unsafe {
        let _: () = msg_send![
            &*manager,
            setEventHandler: &*handler,
            andSelector: sel!(handleReopen:withReplyEvent:),
            forEventClass: K_CORE_EVENT_CLASS,
            andEventID: K_AE_REOPEN_APPLICATION,
        ];
    }
}

#[must_use]
pub fn presentation() -> Presentation {
    match STATE.load(Ordering::Acquire) {
        0 => Presentation::Occluded,
        1 => Presentation::Inactive,
        _ => Presentation::Active,
    }
}
#[must_use]
pub fn presented_windows() -> Vec<String> {
    let app = app();
    if APP_HIDDEN.load(Ordering::Acquire) || app.isHidden() {
        return Vec::new();
    }
    app.windows()
        .iter()
        .filter(|w| {
            w.isVisible()
                && !w.isMiniaturized()
                && w.occlusionState().contains(NSWindowOcclusionState::Visible)
        })
        .filter_map(|w| {
            let title = w.title();
            (!title.is_empty()).then(|| title.to_string())
        })
        .collect()
}
pub(super) fn publish_presentation() {
    let Some(callback) = CALLBACK.get() else {
        return;
    };
    let app = app();
    let visible = !presented_windows().is_empty();
    let state = if !visible {
        Presentation::Occluded
    } else if app.isActive() {
        Presentation::Active
    } else {
        Presentation::Inactive
    };
    if STATE.swap(state as u8, Ordering::AcqRel) != state as u8 {
        callback(state);
    }
}

fn reopen_from_system() {
    let title = main_window_title();
    if title.is_empty() {
        return;
    }
    let app = app();
    let main_visible =
        titled(title).is_some_and(|w| w.isVisible() && !w.isMiniaturized() && w.isOnActiveSpace());
    if main_visible && !app.isHidden() && !is_hidden() {
        // Main window is already visible; raise/activate the app without burying Preferences.
        activate_immediately(&app);
        publish_presentation();
        request_root_repaint();
    } else {
        summon_open(title);
    }
}

fn install_app_observers(ctx: &egui::Context) {
    let center = NSNotificationCenter::defaultCenter();
    let hide_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        let app = app();
        if app.isHidden() {
            set_hidden_state(true);
            dock::request_policy(
                &app,
                dock::desired_dock_visible(true),
                dock::PolicyTiming::Debounced,
            );
        }
    });
    let unhide_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        if is_auto_reopen_suppressed() {
            return;
        }
        if APP_HIDDEN.load(Ordering::Acquire) || !has_visible_window(&app()) {
            reopen_from_system();
        } else {
            publish_presentation();
            request_root_repaint();
        }
    });
    let active_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        if !is_auto_reopen_suppressed()
            && (APP_HIDDEN.load(Ordering::Acquire) || !has_visible_window(&app()))
        {
            reopen_from_system();
        } else {
            publish_presentation();
            request_root_repaint();
        }
    });
    let occlusion_ctx = ctx.clone();
    let state_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        publish_presentation();
        if presentation() == Presentation::Occluded {
            crate::text::release_retired(&occlusion_ctx);
        } else {
            occlusion_ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
    // SAFETY: Notification names are valid static AppKit constants; `queue: None` delivers on
    // the posting thread and forgetting tokens keeps them registered for process lifetime.
    unsafe {
        for (name, block) in [
            (NSApplicationDidHideNotification, &hide_block),
            (NSApplicationDidUnhideNotification, &unhide_block),
            (NSApplicationDidBecomeActiveNotification, &active_block),
        ] {
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                block,
            ));
        }
        for name in [
            NSWindowDidChangeOcclusionStateNotification,
            NSWindowDidMiniaturizeNotification,
            NSWindowDidDeminiaturizeNotification,
            NSApplicationDidResignActiveNotification,
        ] {
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &state_block,
            ));
        }
    }
}

/// Install process-wide native macOS observers for appearance changes, Dock reopen events,
/// app hide/unhide transitions, system time, wake and volume changes.
/// # Panics
/// Install once on the `AppKit` main thread.
pub fn observe_system(
    ctx: &egui::Context,
    main_title: &str,
    on_visibility: impl Fn(Presentation) + Send + Sync + 'static,
    on_mounts_changed: impl Fn() + Send + Sync + 'static,
    on_time_changed: impl Fn() + Send + Sync + 'static,
) {
    let ctx = ctx.clone();
    assert!(ROOT_CTX.set(ctx.clone()).is_ok());
    assert!(CALLBACK.set(Box::new(on_visibility)).is_ok());
    ensure_reopen_handler(main_title);
    install_app_observers(&ctx);

    let theme_ctx = ctx.clone();
    let theme_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        // AppKit updates `effectiveAppearance` right after the distributed theme notification;
        // request an immediate repaint plus one short follow-up so the resolved palette catches it.
        if presentation() != Presentation::Occluded {
            theme_ctx.request_repaint();
            theme_ctx.request_repaint_after(Duration::from_millis(120));
        }
    });
    let theme_name = NSString::from_str("AppleInterfaceThemeChangedNotification");
    let dist = NSDistributedNotificationCenter::defaultCenter();

    let on_mounts_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(on_mounts_changed);
    let mount_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        on_mounts_changed();
    });
    let time_block = RcBlock::new(move |_note: NonNull<NSNotification>| on_time_changed());
    let center = NSNotificationCenter::defaultCenter();
    let ws_center = NSWorkspace::sharedWorkspace().notificationCenter();

    // SAFETY: Notification names are valid static AppKit constants or retained `NSString`s;
    // `queue: None` delivers on the posting thread and forgetting tokens keeps them registered
    // for the lifetime of the application.
    unsafe {
        std::mem::forget(dist.addObserverForName_object_queue_usingBlock(
            Some(&theme_name),
            None,
            None,
            &theme_block,
        ));
        for name in [
            "NSSystemClockDidChangeNotification",
            "NSSystemTimeZoneDidChangeNotification",
        ] {
            let name = NSString::from_str(name);
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(
                Some(&name),
                None,
                None,
                &time_block,
            ));
        }
        std::mem::forget(ws_center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            None,
            &time_block,
        ));
        for name in [
            NSWorkspaceDidMountNotification,
            NSWorkspaceDidUnmountNotification,
            NSWorkspaceDidRenameVolumeNotification,
        ] {
            std::mem::forget(ws_center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &mount_block,
            ));
        }
    }
    publish_presentation();
}
