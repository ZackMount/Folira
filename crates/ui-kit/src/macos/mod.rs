//! The close, minimize and zoom buttons macOS draws over the Editor's own bar. Their size, spacing and resting place
//! differ between macOS versions, so nothing here assumes them: the buttons are measured in the running system and
//! moved onto the middle line of the bar they sit on.
pub mod drag;
pub mod symbols;
pub mod text;

use block2::RcBlock;
use objc2::{MainThreadMarker, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSFloatingWindowLevel, NSView, NSViewLayerContentsPlacement, NSWindow,
    NSWindowAnimationBehavior, NSWindowButton, NSWindowCollectionBehavior,
    NSWindowDidEndLiveResizeNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
    NSWindowWillCloseNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSOperationQueue, NSPoint, NSRect, NSSize,
    NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustc_hash::FxHashMap;
use std::{
    ptr::NonNull,
    sync::{
        Mutex, Once, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAGravityTopLeft: &'static NSString;
    static kCAGravityBottomLeft: &'static NSString;
}

static APP_HIDDEN: AtomicBool = AtomicBool::new(false);
static MAIN_DISMISSING: AtomicBool = AtomicBool::new(false);
static SUPPRESS_AUTO_REOPEN_DEPTH: AtomicU32 = AtomicU32::new(0);
static OPEN_EPOCH: AtomicU64 = AtomicU64::new(0);
static MAIN_WINDOW_TITLE: OnceLock<String> = OnceLock::new();
mod dock;
mod presentation;
mod transition;
use dock::desired_dock_visible;
pub use dock::{dock_visible_for, set_dock_policy};
use presentation::publish_presentation;
pub use presentation::{
    Presentation, ensure_reopen_handler, observe_system, presentation, presented_windows,
};
pub(crate) use transition::set_window_motion;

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

fn tracked_windows() -> &'static Mutex<FxHashMap<isize, (f64, f64)>> {
    static TRACKED: OnceLock<Mutex<FxHashMap<isize, (f64, f64)>>> = OnceLock::new();
    TRACKED.get_or_init(|| Mutex::new(FxHashMap::default()))
}

/// Anchor the content view and its `wgpu` `CAMetalLayer` sublayers to visual top-left so
/// Core Animation never stretches or squashes text/icons during live window resizing.
fn anchor_metal_layers(window: &NSWindow) {
    let Some(view) = window.contentView() else {
        return;
    };
    view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    // SAFETY: `view` is a live AppKit `NSView` on the main thread; `layer`, `sublayers`,
    // `contentsAreFlipped`, and `setContentsGravity:` are standard Core Animation selectors.
    unsafe {
        let root: *mut AnyObject = msg_send![&*view, layer];
        if root.is_null() {
            return;
        }
        let apply_gravity = |layer: *mut AnyObject| {
            let flipped: bool = msg_send![layer, contentsAreFlipped];
            let gravity: &NSString = if flipped {
                kCAGravityBottomLeft
            } else {
                kCAGravityTopLeft
            };
            let _: () = msg_send![layer, setContentsGravity: gravity];
        };
        apply_gravity(root);
        let sublayers: *mut NSArray<AnyObject> = msg_send![root, sublayers];
        if let Some(sublayers) = sublayers.as_ref() {
            for layer in sublayers {
                apply_gravity(std::ptr::from_ref(&*layer).cast_mut());
            }
        }
    }
}

/// Install a process-wide `AppKit` resize and close observer once so traffic-light buttons stay
/// locked to the floating titlebar synchronously inside every live-resize transaction and closed
/// windows are evicted from tracking.
fn ensure_resize_observer() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let center = NSNotificationCenter::defaultCenter();
        let resize_block = RcBlock::new(|note: NonNull<NSNotification>| {
            // SAFETY: AppKit delivers NSWindow resize notifications on the main thread with a
            // valid `NSNotification` whose `object` is the resized `NSWindow`.
            let Some(object) = (unsafe { note.as_ref().object() }) else {
                return;
            };
            let Some(window) = object.downcast_ref::<NSWindow>() else {
                return;
            };
            let num = window.windowNumber();
            let metrics = tracked_windows()
                .lock()
                .expect("tracked windows")
                .get(&num)
                .copied();
            if let Some((bar_center, inset)) = metrics {
                place_buttons(window, bar_center, inset);
                anchor_metal_layers(window);
            }
        });
        let close_block = RcBlock::new(|note: NonNull<NSNotification>| {
            // SAFETY: AppKit delivers NSWindowWillCloseNotification on the main thread with a
            // valid `NSNotification` whose `object` is the closing `NSWindow`.
            let Some(object) = (unsafe { note.as_ref().object() }) else {
                return;
            };
            let Some(window) = object.downcast_ref::<NSWindow>() else {
                return;
            };
            tracked_windows()
                .lock()
                .expect("tracked windows")
                .remove(&window.windowNumber());
            if !window.title().to_string().is_empty() {
                let sync = RcBlock::new(sync_after_auxiliary_close);
                // SAFETY: Runs on the main queue right after AppKit finishes closing the window.
                unsafe {
                    NSOperationQueue::mainQueue().addOperationWithBlock(&sync);
                }
            }
        });
        // SAFETY: All notification constants have process lifetime; `queue: None` delivers
        // synchronously on the posting (main) thread, and leaking the observer tokens keeps
        // them active for the lifetime of the application.
        unsafe {
            for name in [
                NSWindowDidResizeNotification,
                NSWindowDidEndLiveResizeNotification,
            ] {
                let token = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    None,
                    &resize_block,
                );
                std::mem::forget(token);
            }
            let close_token = center.addObserverForName_object_queue_usingBlock(
                Some(NSWindowWillCloseNotification),
                None,
                None,
                &close_block,
            );
            std::mem::forget(close_token);
        }
    });
}

fn configure_window(window: &NSWindow, center: f64, inset: f64) -> f64 {
    ensure_resize_observer();
    let num = window.windowNumber();
    let prev = tracked_windows()
        .lock()
        .expect("tracked windows")
        .insert(num, (center, inset));
    // Re-anchor layers only on initial attach or bar geometry changes; live resizes re-anchor
    // synchronously inside the AppKit resize observer.
    if prev != Some((center, inset)) {
        window.setHasShadow(true);
        configure_instant_window(window);
        anchor_metal_layers(window);
    }
    place_buttons(window, center, inset)
}

/// The window eframe draws the application into.
fn main_window(frame: &eframe::Frame) -> std::io::Result<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = frame
        .window_handle()
        .map_err(std::io::Error::other)?
        .as_raw()
    else {
        return Err(std::io::Error::other("expected an AppKit window"));
    };
    // SAFETY: the handle names the content view of the window this frame is being drawn into.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
        .ok_or_else(|| std::io::Error::other("content view has no window"))
}

/// A window of this application by its title; the windows egui opens for detached panels have no other name.
fn titled(title: &str) -> Option<Retained<NSWindow>> {
    let main_thread = MainThreadMarker::new().expect("windows are drawn on the main thread");
    NSApplication::sharedApplication(main_thread)
        .windows()
        .iter()
        .find(|window| window.title().to_string() == title)
}

/// Put the window's buttons on the line `center` points below its top edge, the first one `inset` points from its
/// left edge. Returns how far from the left edge they reach, which is 0 where the window shows none (full screen).
fn place_buttons(window: &NSWindow, center: f64, inset: f64) -> f64 {
    let [Some(close), Some(minimize), Some(zoom)] = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .map(|button| window.standardWindowButton(button)) else {
        return 0.0;
    };
    // A full-screen window's title bar belongs to another window that slides in from the top of the screen.
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return 0.0;
    }
    // SAFETY: the buttons are in the window's view hierarchy, which keeps their ancestors alive.
    let Some((bar, container)) = (unsafe {
        close
            .superview()
            .and_then(|bar| bar.superview().map(|container| (bar, container)))
    }) else {
        return 0.0;
    };
    let size = close.frame().size;
    // Right-to-left systems order the buttons from the other side; the Editor's bar keeps them on the left.
    let pitch = (minimize.frame().origin.x - close.frame().origin.x).abs();
    // AppKit sizes the title bar's container for its own title bar. Made twice `center` tall and kept at the top of
    // the window, it still holds the buttons where they are going, so clicks reach them.
    let window_height = window.frame().size.height;
    let frame = NSRect::new(
        NSPoint::new(container.frame().origin.x, window_height - center * 2.0),
        NSSize::new(container.frame().size.width, center * 2.0),
    );
    // AppKit lays the title bar out again whenever the window is resized; only then is there anything to write.
    if container.frame() != frame {
        container.setFrame(frame);
    }
    // A frame's origin is its top left corner in a flipped view and its bottom left one otherwise; window
    // coordinates run upwards. Converting from them leaves no assumption about how the title bar sits in its
    // container.
    let top = window_height - center + size.height * 0.5;
    let y = if bar.isFlipped() {
        top
    } else {
        top - size.height
    };
    for (index, button) in [close, minimize, zoom].iter().enumerate() {
        let origin = bar.convertPoint_fromView(NSPoint::new(inset + pitch * index as f64, y), None);
        if button.frame().origin != origin {
            button.setFrameOrigin(origin);
        }
    }
    inset + pitch * 2.0 + size.width
}
fn app() -> Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread"))
}
#[must_use]
pub fn window() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_transparent(true)
        .with_decorations(true)
        .with_fullsize_content_view(true)
        .with_title_shown(false)
        .with_titlebar_shown(false)
        .with_titlebar_buttons_shown(true)
}
/// # Errors
/// Reports an unavailable `AppKit` content view.
pub fn align(frame: &eframe::Frame, center: f32, inset: f32) -> std::io::Result<f32> {
    let w = main_window(frame)?;
    Ok(configure_window(&w, center.into(), inset.into()) as f32)
}
#[must_use]
pub fn align_named(title: &str, center: f32, inset: f32) -> Option<f32> {
    titled(title).map(|w| configure_window(&w, center.into(), inset.into()) as f32)
}
pub fn set_floating_named(title: &str) {
    if let Some(w) = titled(title) {
        w.setHasShadow(true);
        w.setLevel(NSFloatingWindowLevel);
    }
}
pub fn focus_named(title: &str) {
    if let Some(w) = titled(title) {
        if w.isMiniaturized() {
            w.deminiaturize(None);
        }
        w.makeKeyAndOrderFront(None);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowHeightUpdate {
    /// Applied (or already at) this inner content height in logical points.
    Applied(f32),
    /// User is live-resizing, zoomed, or externally resized the window to this height.
    UserControlled(f32),
    /// Window with this title is not currently materialized.
    NotFound,
}

/// Resize a named auxiliary window's inner height while keeping its visual top edge anchored
/// and clamped within the current screen's visible frame (above the Dock).
#[must_use]
pub fn set_window_height_named(
    title: &str,
    inner_height: f32,
    expected_prev_height: Option<f32>,
) -> WindowHeightUpdate {
    let Some(w) = titled(title) else {
        return WindowHeightUpdate::NotFound;
    };
    let frame = w.frame();
    let content = w.contentRectForFrameRect(frame);
    let live_h = content.size.height as f32;
    if w.inLiveResize()
        || w.isZoomed()
        || expected_prev_height.is_some_and(|prev| (live_h - prev).abs() > 2.5)
    {
        return WindowHeightUpdate::UserControlled(live_h);
    }
    let chrome_h = (frame.size.height - content.size.height).max(0.0);
    let mut target_frame_h = (f64::from(inner_height) + chrome_h).round();
    let top = frame.origin.y + frame.size.height;
    let mut new_y = top - target_frame_h;
    if let Some(screen) = w.screen() {
        let visible = screen.visibleFrame();
        let max_h = (visible.size.height - 24.0).max(200.0);
        if target_frame_h > max_h {
            target_frame_h = max_h.floor();
            new_y = top - target_frame_h;
        }
        if new_y < visible.origin.y {
            new_y = visible.origin.y;
            let max_top = visible.origin.y + visible.size.height;
            if new_y + target_frame_h > max_top {
                target_frame_h = (max_top - new_y).floor().max(200.0);
            }
        }
    }
    let new_frame = NSRect::new(
        NSPoint::new(frame.origin.x, new_y),
        NSSize::new(frame.size.width, target_frame_h),
    );
    if (frame.size.height - new_frame.size.height).abs() >= 0.5
        || (frame.origin.y - new_frame.origin.y).abs() >= 0.5
    {
        w.setFrame_display(new_frame, true);
    }
    WindowHeightUpdate::Applied((target_frame_h - chrome_h) as f32)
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
