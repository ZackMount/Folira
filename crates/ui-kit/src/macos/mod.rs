//! The close, minimize and zoom buttons macOS draws over the Editor's own bar. Their size, spacing and resting place
//! differ between macOS versions, so nothing here assumes them: the buttons are measured in the running system and
//! moved onto the middle line of the bar they sit on.
pub mod drag;
pub mod menu;
pub mod panel;
pub mod quicklook;
pub mod symbols;
pub mod text;

use block2::RcBlock;
use objc2::{MainThreadMarker, msg_send, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
};
use objc2_foundation::NSOperationQueue;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

static APP_HIDDEN: AtomicBool = AtomicBool::new(false);
static MAIN_DISMISSING: AtomicBool = AtomicBool::new(false);
static SUPPRESS_AUTO_REOPEN_DEPTH: AtomicU32 = AtomicU32::new(0);
static OPEN_EPOCH: AtomicU64 = AtomicU64::new(0);
static MAIN_WINDOW_TITLE: OnceLock<String> = OnceLock::new();

mod chrome;
mod dock;
mod presentation;
mod transition;

pub use chrome::{
    WindowHeightUpdate, align, align_named, focus_named, set_floating_named, set_window_background,
    set_window_height_named, window,
};
use dock::desired_dock_visible;
pub use dock::{dock_visible_for, set_dock_policy};
use presentation::publish_presentation;
pub use presentation::{
    Presentation, ensure_reopen_handler, observe_system, presentation, presented_windows,
};
pub(crate) use transition::{dismiss_named_animated, present_named_animated, set_window_motion};

fn set_hidden_state(hidden: bool) {
    APP_HIDDEN.store(hidden, Ordering::Release);
    publish_presentation();
}

/// Immediately grant keyboard focus even when invoked from a global Carbon hotkey on macOS 14+
/// (where cooperative `NSApplication::activate` can stall or defer focus transfer).
fn activate_immediately(app: &NSApplication) {
    // SAFETY: `activateIgnoringOtherApps:` is a standard `NSApplication` selector on macOS
    // executed on the AppKit main thread.
    unsafe {
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
    }
}

fn configure_instant_window(window: &NSWindow) {
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    let mut behavior = window.collectionBehavior();
    behavior.remove(NSWindowCollectionBehavior::CanJoinAllSpaces);
    behavior.insert(NSWindowCollectionBehavior::MoveToActiveSpace);
    window.setCollectionBehavior(behavior);
}

/// A window of this application by its title; the windows egui opens for detached panels have no other name.
fn titled(title: &str) -> Option<Retained<NSWindow>> {
    let main_thread = MainThreadMarker::new()?;
    NSApplication::sharedApplication(main_thread)
        .windows()
        .iter()
        .find(|window| window.title().to_string() == title)
}

fn app() -> Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread"))
}

/// # Errors
/// Reports an appearance that `AppKit` cannot classify.
pub fn dark() -> std::io::Result<bool> {
    use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
    use objc2_foundation::NSArray;
    // SAFETY: Both immutable AppKit appearance constants have process lifetime.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    app()
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]))
        .map(|name| *name == *dark)
        .ok_or_else(|| std::io::Error::other("unknown AppKit appearance"))
}

/// Returns macOS preferred BCP-47 language identifiers in priority order
/// (e.g. `["ja-JP", "en-US"]` or `["zh-Hans-CN", "en-US"]`).
#[must_use]
pub fn preferred_languages() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|lang| lang.to_string())
        .collect()
}

pub(super) fn set_main_window_title(title: &str) {
    if !title.is_empty() {
        let _ = MAIN_WINDOW_TITLE.set(title.to_owned());
    }
}

pub(super) fn main_window_title() -> &'static str {
    MAIN_WINDOW_TITLE.get().map_or("", String::as_str)
}

pub(super) fn has_visible_window(app: &NSApplication) -> bool {
    app.windows()
        .iter()
        .any(|w| w.isVisible() && !w.isMiniaturized() && !w.title().to_string().is_empty())
}

#[must_use]
pub fn is_key_window(title: &str) -> bool {
    titled(title).is_some_and(|w| w.isVisible() && w.isKeyWindow())
}

#[must_use]
pub fn is_hidden() -> bool {
    APP_HIDDEN.load(Ordering::Relaxed)
}

pub fn mark_hidden(hidden: bool) {
    set_hidden_state(hidden);
}

pub(super) fn is_auto_reopen_suppressed() -> bool {
    SUPPRESS_AUTO_REOPEN_DEPTH.load(Ordering::Acquire) > 0
}

pub(super) fn suppress_auto_reopen_for_turn() {
    SUPPRESS_AUTO_REOPEN_DEPTH.fetch_add(1, Ordering::AcqRel);
    let clear = RcBlock::new(|| {
        SUPPRESS_AUTO_REOPEN_DEPTH.fetch_sub(1, Ordering::AcqRel);
    });
    // SAFETY: Decrements the suppression guard on the next main-queue runloop turn after
    // AppKit delivers synchronous/queued activation notifications for this transition.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&clear);
    }
}

fn restore_dock_if_enabled(app: &NSApplication) {
    dock::request_policy(app, desired_dock_visible(false), false);
}

/// Close/dismiss the main window with a GPU fade + scale transition; if no other titled windows
/// remain open, yield focus to the previous app and update Dock presence per `hide_on_close`.
pub fn hide_main(title: &str) {
    let app = app();
    let has_other_visible = app.windows().iter().any(|w| {
        w.isVisible()
            && !w.isMiniaturized()
            && !w.title().to_string().is_empty()
            && w.title().to_string() != title
    });
    if !has_other_visible && is_hidden() {
        return;
    }
    if MAIN_DISMISSING.swap(true, Ordering::AcqRel) {
        return;
    }
    let target = titled(title).filter(|w| w.isVisible());
    if target.is_none() {
        MAIN_DISMISSING.store(false, Ordering::Release);
        if !has_other_visible {
            set_hidden_state(true);
            app.hide(None);
            dock::request_policy(&app, desired_dock_visible(true), true);
            publish_presentation();
        }
        return;
    }
    let epoch = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    if !has_other_visible {
        set_hidden_state(true);
    }
    let windows: Vec<_> = target.into_iter().collect();
    transition::dismiss_animated(windows, epoch, move || {
        MAIN_DISMISSING.store(false, Ordering::Release);
        let app = self::app();
        if has_visible_window(&app) {
            publish_presentation();
        } else {
            app.hide(None);
            dock::request_policy(&app, desired_dock_visible(true), true);
            publish_presentation();
        }
    });
}

pub fn hide() {
    // Pressing `⌘W` or the global hotkey rapidly while a fade-out is already in flight (or
    // when already hidden) must be strictly idempotent so we never restart `dismiss_animated`
    // or churn AppKit hide / Dock activation-policy transitions.
    if APP_HIDDEN.swap(true, Ordering::AcqRel) {
        return;
    }
    MAIN_DISMISSING.store(false, Ordering::Release);
    publish_presentation();
    let app = app();
    let epoch = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let windows: Vec<_> = app
        .windows()
        .iter()
        .filter(|w| w.isVisible() && !w.title().to_string().is_empty())
        .collect();
    transition::dismiss_animated(windows, epoch, move || {
        let app = self::app();
        app.hide(None);
        dock::request_policy(&app, desired_dock_visible(true), true);
        publish_presentation();
    });
}

/// After an auxiliary window (Preferences / FDA Guide) closes, sync hidden and Dock state when
/// no titled windows remain visible on screen.
pub fn sync_after_auxiliary_close() {
    let app = app();
    if !has_visible_window(&app) {
        set_hidden_state(true);
        dock::request_policy(&app, desired_dock_visible(true), true);
    }
}

fn schedule_reopen_confirm(epoch: u64, title: String) {
    // On macOS 14+, transitioning from hidden or Accessory -> Regular during a Dock click can
    // finish asynchronously on the next runloop pass and swallow the synchronous order-front.
    // Re-confirm once on the main queue so the first Dock click always presents and focuses.
    let block = RcBlock::new(move || {
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch || is_hidden() {
            return;
        }
        let app = app();
        let needs_present = app.isHidden()
            || !app.isActive()
            || titled(&title)
                .is_some_and(|w| !w.isVisible() || w.isMiniaturized() || !w.isKeyWindow());
        if needs_present {
            restore_dock_if_enabled(&app);
            if app.isHidden() {
                app.unhideWithoutActivation();
            }
            if let Some(w) = titled(&title) {
                configure_instant_window(&w);
                if w.isMiniaturized() {
                    w.deminiaturize(None);
                }
                w.orderFrontRegardless();
                w.makeKeyAndOrderFront(None);
            }
            activate_immediately(&app);
            publish_presentation();
            presentation::request_root_repaint();
        }
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` runs
    // safely on the AppKit main thread and retains the block until completion.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

/// Bring the main window to the front on the active Space with a GPU fade + scale entrance.
pub fn summon_open(title: &str) {
    set_main_window_title(title);
    let was_hidden = is_hidden();
    let epoch = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let app = app();
    let app_was_hidden = app.isHidden();
    MAIN_DISMISSING.store(false, Ordering::Release);
    set_hidden_state(false);
    restore_dock_if_enabled(&app);
    if app_was_hidden {
        app.unhideWithoutActivation();
    }
    if let Some(w) = titled(title) {
        transition::present_animated(&app, &w, was_hidden || app_was_hidden);
    } else {
        activate_immediately(&app);
    }
    publish_presentation();
    presentation::request_root_repaint();
    schedule_reopen_confirm(epoch, title.to_owned());
}

/// Toggle the main window smoothly: fades/scales out if visible and active, otherwise teleports
/// onto the active Space with a GPU fade + scale entrance. Returns `true` when summoned open.
#[must_use]
pub fn summon(title: &str) -> bool {
    set_main_window_title(title);
    let app = app();
    let main_visible = titled(title).is_some_and(|w| w.isVisible() && !w.isMiniaturized());
    if app.isActive() && !app.isHidden() && main_visible && !is_hidden() {
        hide();
        false
    } else {
        summon_open(title);
        true
    }
}

pub fn reveal_if_hidden() {
    let app = app();
    suppress_auto_reopen_for_turn();
    MAIN_DISMISSING.store(false, Ordering::Release);
    set_hidden_state(false);
    restore_dock_if_enabled(&app);
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
    activate_immediately(&app);
    publish_presentation();
}
