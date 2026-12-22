//! The close, minimize and zoom buttons macOS draws over the Editor's own bar. Their size, spacing and resting place
//! differ between macOS versions, so nothing here assumes them: the buttons are measured in the running system and
//! moved onto the middle line of the bar they sit on.
pub mod authentication;
pub mod drag;
pub mod menu;
pub mod panel;
pub mod pasteboard;
pub mod quicklook;
pub mod symbols;
pub mod text;
pub mod workspace;

use block2::RcBlock;
use objc2::{MainThreadMarker, msg_send, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWindow,
    NSWindowCollectionBehavior,
};
use objc2_foundation::{NSOperationQueue, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

const REOPEN_CONFIRM_DELAYS_MS: &[u64] = &[25, 70, 150];

thread_local! {
    static REOPEN_CONFIRM_TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

static APP_HIDDEN: AtomicBool = AtomicBool::new(false);
static MAIN_DISMISSING: AtomicBool = AtomicBool::new(false);
static SUMMON_CONFIRMED_ACTIVE: AtomicBool = AtomicBool::new(true);
static SUPPRESS_AUTO_REOPEN_DEPTH: AtomicU32 = AtomicU32::new(0);
static OPEN_EPOCH: AtomicU64 = AtomicU64::new(0);
static MAIN_WINDOW_TITLE: OnceLock<String> = OnceLock::new();

mod chrome;
mod display;
pub(crate) use chrome::{
    backing_pixels, set_fixed_height_named, setup_height_limit, setup_titlebar,
};
pub mod companion;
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
pub(crate) use transition::{
    dismiss_named_animated, is_dismissing, is_named_presenting, prepare_named_close,
    present_named_animated, set_window_motion,
};

fn set_hidden_state(hidden: bool) {
    APP_HIDDEN.store(hidden, Ordering::Release);
    publish_presentation();
}

/// Immediately grant keyboard focus even when invoked from a global Carbon hotkey on macOS 14+
/// (combining modern cooperative activation with `NSRunningApplication` and legacy override so
/// background / `Accessory` summons take focus reliably on the first keystroke).
fn activate_immediately(app: &NSApplication) {
    let current = NSRunningApplication::currentApplication();
    let _ = current.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    app.activate();
    // SAFETY: `activateIgnoringOtherApps:` is a standard `NSApplication` selector on macOS
    // executed on the AppKit main thread.
    unsafe {
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
    }
}

fn cancel_reopen_confirm() {
    let existing = REOPEN_CONFIRM_TIMER.with(|slot| slot.borrow_mut().take());
    if let Some(timer) = existing {
        timer.invalidate();
    }
}

fn window_needs_present(app: &NSApplication, title: &str) -> bool {
    app.isHidden()
        || !app.isActive()
        || titled(title).is_some_and(|w| {
            !w.isVisible() || w.isMiniaturized() || !w.isKeyWindow() || !w.isOnActiveSpace()
        })
}

fn bring_window_front_now(app: &NSApplication, title: &str) {
    suppress_auto_reopen_for_turn();
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
    activate_immediately(app);
    if let Some(w) = titled(title) {
        configure_window_spaces(&w);
        if w.isMiniaturized() {
            w.deminiaturize(None);
        }
        if w.isVisible() && !w.isOnActiveSpace() {
            w.orderOut(None);
        }
        w.orderFrontRegardless();
        w.makeKeyAndOrderFront(None);
    }
    activate_immediately(app);
    publish_presentation();
    presentation::request_root_repaint();
}

fn configure_window_spaces(window: &NSWindow) {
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

#[must_use]
pub fn system_version() -> (isize, isize) {
    let v = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    (v.majorVersion, v.minorVersion)
}

pub(super) fn set_main_window_title(title: &str) {
    if !title.is_empty() {
        let _ = MAIN_WINDOW_TITLE.set(title.to_owned());
    }
}

pub fn activate_named(title: &str) {
    activate_immediately(&app());
    focus_named(title);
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

/// Let an existing foreground application keep focus on a background launch.
pub fn background_launch(options: &mut eframe::NativeOptions) {
    use winit::platform::macos::EventLoopBuilderExtMacOS;
    options.event_loop_builder = Some(Box::new(|builder| {
        builder.with_activate_ignoring_other_apps(false);
    }));
}

pub fn keep_background_hidden(ctx: &egui::Context) {
    // eframe 0.33 unconditionally orders the root front after painting its
    // first frame, then applies viewport commands in that same run-loop turn.
    suppress_auto_reopen_for_turn();
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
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

fn restore_dock_if_enabled(app: &NSApplication, timing: dock::PolicyTiming) {
    dock::request_policy(app, desired_dock_visible(false), timing);
}

pub(super) fn confirm_focus_after_policy_promotion(was_active: bool) {
    if is_hidden() {
        return;
    }
    let still_awaiting_summon = !SUMMON_CONFIRMED_ACTIVE.load(Ordering::Acquire);
    if !was_active && !still_awaiting_summon {
        return;
    }
    let app = app();
    if still_awaiting_summon {
        let title = main_window_title();
        if title.is_empty() {
            return;
        }
        bring_window_front_now(&app, title);
        let epoch = OPEN_EPOCH.load(Ordering::Acquire);
        schedule_reopen_confirm(epoch, title.to_owned());
        return;
    }
    // App was already active (e.g. main window or Preferences); preserve whichever window is key
    // while ensuring `LaunchServices`'s async `Accessory -> Regular` handoff does not drop focus.
    activate_immediately(&app);
    let epoch = OPEN_EPOCH.load(Ordering::Acquire);
    let block = RcBlock::new(move || {
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch || is_hidden() {
            return;
        }
        let app = self::app();
        if !app.isActive() && has_visible_window(&app) {
            activate_immediately(&app);
        }
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` runs cleanly
    // after `setActivationPolicy:` finishes its runloop turn.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

/// Close/dismiss the main window letting macOS own native window closing; if no other titled
/// windows remain open, yield focus to the previous app and update Dock presence per `hide_on_close`.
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
    cancel_reopen_confirm();
    let _ = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel);
    let windows: Vec<_> = titled(title)
        .filter(|w| w.isVisible())
        .into_iter()
        .collect();
    if !has_other_visible {
        set_hidden_state(true);
    }
    transition::dismiss_native(&windows);
    MAIN_DISMISSING.store(false, Ordering::Release);
    if has_visible_window(&app) {
        publish_presentation();
    } else {
        app.hide(None);
        dock::request_policy(
            &app,
            desired_dock_visible(true),
            dock::PolicyTiming::Debounced,
        );
        publish_presentation();
    }
}

pub fn hide() {
    if APP_HIDDEN.swap(true, Ordering::AcqRel) {
        return;
    }
    cancel_reopen_confirm();
    MAIN_DISMISSING.store(false, Ordering::Release);
    let _ = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel);
    let app = app();
    let windows: Vec<_> = app
        .windows()
        .iter()
        .filter(|w| w.isVisible() && !w.title().to_string().is_empty())
        .collect();
    transition::dismiss_native(&windows);
    app.hide(None);
    dock::request_policy(
        &app,
        desired_dock_visible(true),
        dock::PolicyTiming::Debounced,
    );
    publish_presentation();
}

/// After an auxiliary window (Preferences / FDA Guide) closes, sync hidden and Dock state when
/// no titled windows remain visible on screen.
pub fn sync_after_auxiliary_close() {
    let app = app();
    if !has_visible_window(&app) {
        set_hidden_state(true);
        dock::request_policy(
            &app,
            desired_dock_visible(true),
            dock::PolicyTiming::Debounced,
        );
    }
}

fn arm_reopen_confirm_step(epoch: u64, title: String, step: usize) {
    let Some(&delay_ms) = REOPEN_CONFIRM_DELAYS_MS.get(step) else {
        return;
    };
    cancel_reopen_confirm();
    let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        drop(REOPEN_CONFIRM_TIMER.with(|slot| slot.borrow_mut().take()));
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch || is_hidden() {
            return;
        }
        let app = app();
        if !window_needs_present(&app, &title) {
            SUMMON_CONFIRMED_ACTIVE.store(true, Ordering::Release);
            return;
        }
        restore_dock_if_enabled(&app, dock::PolicyTiming::Immediate);
        bring_window_front_now(&app, &title);
        arm_reopen_confirm_step(epoch, title.clone(), step + 1);
    });
    // SAFETY: Single-shot zero-tolerance `NSTimer` in `NSRunLoopCommonModes` on the main run loop;
    // retained in `REOPEN_CONFIRM_TIMER` so cancellation invalidates it immediately.
    let timer = unsafe {
        let t =
            NSTimer::timerWithTimeInterval_repeats_block(delay_ms as f64 / 1000.0, false, &block);
        t.setTolerance(0.0);
        NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes);
        t
    };
    REOPEN_CONFIRM_TIMER.with(|slot| {
        *slot.borrow_mut() = Some(timer);
    });
}

fn schedule_reopen_confirm(epoch: u64, title: String) {
    // On macOS 14+, unhiding from a Carbon hotkey or promoting `Accessory -> Regular` completes
    // asynchronously in `WindowServer` / `LaunchServices` and can drop the synchronous activation.
    // Re-confirm on the next main-queue turn (cleanly after Carbon returns `noErr`), then arm a
    // bounded, self-cancelling retry chain only if the window has not yet taken key focus.
    cancel_reopen_confirm();
    let block = RcBlock::new(move || {
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch || is_hidden() {
            return;
        }
        let app = app();
        if !window_needs_present(&app, &title) {
            SUMMON_CONFIRMED_ACTIVE.store(true, Ordering::Release);
            return;
        }
        // If `Accessory` activation did not take on the first turn, pull `Regular` promotion
        // forward immediately (still respecting cooldown) alongside the retry.
        restore_dock_if_enabled(&app, dock::PolicyTiming::Immediate);
        bring_window_front_now(&app, &title);
        arm_reopen_confirm_step(epoch, title.clone(), 0);
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` runs
    // safely on the AppKit main thread and retains the block until completion.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

/// Bring the main window to the front on the active Space with a GPU fade + scale entrance.
pub fn summon_open(title: &str) {
    summon_with_focus(title, title);
}

/// eframe orders the root front after its first paint, even if an auxiliary
/// window was opened during that paint. Confirm focus on the intended window.
pub fn summon_with_focus(title: &str, focus: &str) {
    set_main_window_title(title);
    let was_hidden = is_hidden();
    let epoch = OPEN_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let app = app();
    let app_was_hidden = app.isHidden();
    // Suppress `DidUnhide` / `DidBecomeActive` auto-reopen before unhiding so AppKit never
    // re-enters `summon_open` mid-presentation and corrupts `OPEN_EPOCH` or double-starts fade-in.
    suppress_auto_reopen_for_turn();
    MAIN_DISMISSING.store(false, Ordering::Release);
    SUMMON_CONFIRMED_ACTIVE.store(false, Ordering::Release);
    set_hidden_state(false);
    if app_was_hidden {
        app.unhideWithoutActivation();
    }
    if let Some(w) = titled(title) {
        transition::present_animated(&app, &w, was_hidden || app_was_hidden);
    } else {
        activate_immediately(&app);
    }
    // Defer `Accessory -> Regular` Dock promotion until after the window entrance settles so
    // `LaunchServices` never contends with first-press global hotkey activation.
    restore_dock_if_enabled(&app, dock::PolicyTiming::Debounced);
    publish_presentation();
    presentation::request_root_repaint();
    schedule_reopen_confirm(epoch, focus.to_owned());
}

/// Toggle the main window smoothly: fades/scales out if visible and active, otherwise teleports
/// onto the active Space with a GPU fade + scale entrance. Returns `true` when summoned open.
#[must_use]
pub fn summon(title: &str) -> bool {
    set_main_window_title(title);
    let app = app();
    let main_visible =
        titled(title).is_some_and(|w| w.isVisible() && !w.isMiniaturized() && w.isOnActiveSpace());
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
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
    activate_immediately(&app);
    restore_dock_if_enabled(&app, dock::PolicyTiming::Debounced);
    publish_presentation();
}
