mod surface;
pub(crate) use surface::backing_pixels;

use super::{configure_window_spaces, sync_after_auxiliary_close, titled, transition};
use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{
    MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
    NSApplication, NSColor, NSFloatingWindowLevel, NSScreen, NSView, NSViewLayerContentsPlacement,
    NSWindow, NSWindowButton, NSWindowDidChangeBackingPropertiesNotification,
    NSWindowDidEndLiveResizeNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
    NSWindowWillCloseNotification, NSWindowWillStartLiveResizeNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSOperationQueue, NSPoint, NSRect, NSSize,
    NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustc_hash::FxHashMap;
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::{
        Mutex, Once, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAGravityTopLeft: &'static NSString;
    static kCAGravityBottomLeft: &'static NSString;
}

static WINDOW_BG_RGBA: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq)]
struct TrackedWindow {
    bar_center: f64,
    inset: f64,
    bg_rgba: u32,
}

struct PendingResize {
    frame: Cell<NSRect>,
    backing_height: Cell<Option<f64>>,
    base_height: f32,
}

thread_local! {
    static PENDING_RESIZES: RefCell<FxHashMap<isize, Rc<PendingResize>>> =
        RefCell::new(FxHashMap::default());
}

fn tracked_windows() -> &'static Mutex<FxHashMap<isize, TrackedWindow>> {
    static TRACKED: OnceLock<Mutex<FxHashMap<isize, TrackedWindow>>> = OnceLock::new();
    TRACKED.get_or_init(|| Mutex::new(FxHashMap::default()))
}

fn apply_window_background(window: &NSWindow, rgba: u32) {
    if rgba == 0 {
        return;
    }
    let [r, g, b, _] = rgba.to_be_bytes();
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        1.0,
    );
    window.setBackgroundColor(Some(&color));
    if let Some(entry) = tracked_windows()
        .lock()
        .expect("tracked windows")
        .get_mut(&window.windowNumber())
    {
        entry.bg_rgba = rgba;
    }
}

/// Sync the opaque `AppKit` backing fill on all windows so live resizing never flashes white/black.
pub fn set_window_background(color: egui::Color32) {
    let packed = u32::from_be_bytes([color.r(), color.g(), color.b(), 255]);
    if WINDOW_BG_RGBA.swap(packed, Ordering::AcqRel) == packed {
        return;
    }
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    for window in app.windows() {
        // Transparent panels use their alpha channel for rounded material.
        if window.isOpaque() {
            apply_window_background(&window, packed);
        }
    }
}

/// Anchor the content view and its `wgpu` `CAMetalLayer` sublayers to visual top-left and mark
/// them opaque so macOS `WindowServer` uses direct Metal scanout and hardware-cached shadows
/// instead of per-frame alpha readback + dynamic shadow recomputation.
///
/// Strictly idempotent: checks existing values before mutating so resize notifications never
/// churn `AppKit` shadow caches or Core Animation properties.
fn anchor_metal_layers(window: &NSWindow) {
    if !window.isOpaque() {
        window.setOpaque(true);
    }
    let desired_bg = WINDOW_BG_RGBA.load(Ordering::Acquire);
    let needs_bg = desired_bg != 0
        && tracked_windows()
            .lock()
            .expect("tracked windows")
            .get(&window.windowNumber())
            .is_none_or(|t| t.bg_rgba != desired_bg);
    if needs_bg {
        apply_window_background(window, desired_bg);
    }
    let Some(view) = window.contentView() else {
        return;
    };
    if view.layerContentsPlacement() != NSViewLayerContentsPlacement::TopLeft {
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    }
    // SAFETY: `view` is a live AppKit `NSView` on the main thread; `layer`, `sublayers`,
    // `isOpaque`, `setOpaque:`, `contentsAreFlipped`, `contentsGravity`, `isEqualToString:`,
    // and `setContentsGravity:` are standard Core Animation / Foundation selectors.
    unsafe {
        let root: *mut AnyObject = msg_send![&*view, layer];
        if root.is_null() {
            return;
        }
        let configure_layer = |layer: *mut AnyObject| {
            let opaque: bool = msg_send![layer, isOpaque];
            if !opaque {
                let _: () = msg_send![layer, setOpaque: true];
            }
            let flipped: bool = msg_send![layer, contentsAreFlipped];
            let gravity: &NSString = if flipped {
                kCAGravityBottomLeft
            } else {
                kCAGravityTopLeft
            };
            let current: *mut AnyObject = msg_send![layer, contentsGravity];
            let matches = !current.is_null() && {
                let eq: bool = msg_send![current, isEqualToString: gravity];
                eq
            };
            if !matches {
                let _: () = msg_send![layer, setContentsGravity: gravity];
            }
        };
        configure_layer(root);
        let sublayers: *mut NSArray<AnyObject> = msg_send![root, sublayers];
        if let Some(sublayers) = sublayers.as_ref() {
            for layer in sublayers {
                configure_layer(std::ptr::from_ref(&*layer).cast_mut());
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
            if let Some(t) = metrics {
                surface::check_geometry(window);
                place_buttons(window, t.bar_center, t.inset);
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
            let win_num = window.windowNumber();
            surface::forget(win_num);
            transition::cancel_window(win_num);
            PENDING_RESIZES.with(|m| {
                m.borrow_mut().remove(&win_num);
            });
            tracked_windows()
                .lock()
                .expect("tracked windows")
                .remove(&win_num);
            if !window.title().to_string().is_empty() {
                let sync = RcBlock::new(sync_after_auxiliary_close);
                // SAFETY: Runs on the main queue right after AppKit finishes closing the window.
                unsafe {
                    NSOperationQueue::mainQueue().addOperationWithBlock(&sync);
                }
            }
        });
        let reset_block = RcBlock::new(|note: NonNull<NSNotification>| {
            // SAFETY: Both window notifications synchronously supply a live
            // NSNotification on the AppKit main thread.
            if let Some(object) = unsafe { note.as_ref().object() }
                && let Some(window) = object.downcast_ref::<NSWindow>()
            {
                surface::release(window);
            }
        });
        // SAFETY: All notification constants have process lifetime; `queue: None` delivers
        // synchronously on the posting (main) thread, and leaking the observer tokens keeps
        // them active for the lifetime of the application.
        unsafe {
            for (name, block) in [
                (NSWindowDidResizeNotification, &resize_block),
                (NSWindowDidEndLiveResizeNotification, &resize_block),
                (NSWindowDidChangeBackingPropertiesNotification, &reset_block),
                (NSWindowWillStartLiveResizeNotification, &reset_block),
            ] {
                let token = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    None,
                    block,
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
    let geometry_changed = {
        let mut map = tracked_windows().lock().expect("tracked windows");
        match map.get_mut(&num) {
            Some(entry)
                if entry.bar_center.to_bits() == center.to_bits()
                    && entry.inset.to_bits() == inset.to_bits() =>
            {
                false
            }
            Some(entry) => {
                entry.bar_center = center;
                entry.inset = inset;
                true
            }
            None => {
                map.insert(
                    num,
                    TrackedWindow {
                        bar_center: center,
                        inset,
                        bg_rgba: 0,
                    },
                );
                true
            }
        }
    };
    // Re-anchor layers only on initial attach or bar geometry changes; live resizes re-anchor
    // synchronously inside the AppKit resize observer.
    if geometry_changed {
        if !window.hasShadow() {
            window.setHasShadow(true);
        }
        configure_window_spaces(window);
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

#[must_use]
pub fn window() -> egui::ViewportBuilder {
    // Keep the NSWindow & CAMetalLayer opaque so macOS WindowServer uses direct Metal scanout
    // and cached rectangular drop shadows while `NSThemeFrame` still clips native rounded corners.
    egui::ViewportBuilder::default()
        .with_transparent(false)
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

pub(crate) fn setup_titlebar(title: &str) {
    if let Some(window) = titled(title) {
        configure_window(&window, 16., 15.);
        for kind in [
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = window.standardWindowButton(kind)
                && !button.isHidden()
            {
                button.setHidden(true);
            }
        }
    }
}

pub fn set_floating_named(title: &str) {
    if let Some(w) = titled(title) {
        if !w.hasShadow() {
            w.setHasShadow(true);
        }
        if w.level() != NSFloatingWindowLevel {
            w.setLevel(NSFloatingWindowLevel);
        }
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

// Multiple layout passes may request different heights before the main
// queue runs. Keep only the latest frame. A weak ticket cannot consume a
// later request after a reversal, live resize, or window number reuse.
fn stage_frame(
    number: isize,
    live: NSRect,
    next: NSRect,
    base_height: f32,
    backing_height: Option<f64>,
) -> Option<Weak<PendingResize>> {
    PENDING_RESIZES.with_borrow_mut(|pending| {
        if (live.size.height - next.size.height).abs() < 0.5
            && (live.origin.y - next.origin.y).abs() < 0.5
        {
            pending.remove(&number);
            return None;
        }
        if let Some(request) = pending.get(&number) {
            request.frame.set(next);
            request.backing_height.set(backing_height);
            return None;
        }
        let request = Rc::new(PendingResize {
            frame: Cell::new(next),
            backing_height: Cell::new(backing_height),
            base_height,
        });
        let ticket = Rc::downgrade(&request);
        pending.insert(number, request);
        Some(ticket)
    })
}

fn queue_deferred_frame(
    window: &NSWindow,
    live: NSRect,
    new_frame: NSRect,
    base_height: f32,
    backing_height: Option<f64>,
) {
    let win_num = window.windowNumber();
    let Some(ticket) = stage_frame(win_num, live, new_frame, base_height, backing_height) else {
        return;
    };
    let request = MainThreadBound::new((window.retain(), ticket), window.mtm());
    DispatchQueue::main().exec_async(move || {
        let (win, ticket) = request.into_inner(MainThreadMarker::new().expect("main queue"));
        let Some(resize) = ticket.upgrade() else {
            return;
        };
        PENDING_RESIZES.with_borrow_mut(|pending| {
            pending.remove(&win_num);
        });
        if win.isVisible() && !win.inLiveResize() {
            if let Some(height) = resize.backing_height.get() {
                surface::prepare(&win, height);
            }
            // Apply between frames so AppKit cannot draw with a stale swapchain size.
            win.setFrame_display(resize.frame.get(), false);
        }
    });
}

fn frame_height_limit(visible: NSRect) -> f64 {
    (visible.size.height - 24.).max(200.).floor()
}

/// Use the same work area at creation and on later height changes.
pub(crate) fn setup_height_limit(title: &str) -> Option<f32> {
    let mtm = MainThreadMarker::new()?;
    let screen = titled(title)
        .and_then(|w| w.screen())
        .or_else(|| NSScreen::mainScreen(mtm))?;
    Some(frame_height_limit(screen.visibleFrame()) as f32)
}

/// Resize a named auxiliary window's inner height while keeping its visual top edge anchored
/// and clamped within the current screen's visible frame (above the Dock).
#[must_use]
pub fn set_window_height_named(
    title: &str,
    inner_height: f32,
    expected_prev_height: Option<f32>,
) -> WindowHeightUpdate {
    apply_height(title, inner_height, expected_prev_height, None)
}

pub(crate) fn set_fixed_height_named(title: &str, height: f32, target: f32) -> WindowHeightUpdate {
    apply_height(title, height, None, Some(target))
}

fn apply_height(
    title: &str,
    inner_height: f32,
    expected_prev_height: Option<f32>,
    fixed_target: Option<f32>,
) -> WindowHeightUpdate {
    let Some(w) = titled(title) else {
        return WindowHeightUpdate::NotFound;
    };
    let win_num = w.windowNumber();
    let frame = w.frame();
    let content = w.contentRectForFrameRect(frame);
    let live_h = content.size.height as f32;
    let pending_base = PENDING_RESIZES.with(|m| m.borrow().get(&win_num).map(|p| p.base_height));
    let externally_resized = expected_prev_height.is_some_and(|prev| {
        let matches_live = (live_h - prev).abs() <= 2.5;
        let matches_pending_base = pending_base.is_some_and(|base| (live_h - base).abs() <= 2.5);
        !matches_live && !matches_pending_base
    });
    // On macOS, AppKit's `-[NSWindow isZoomed]` returns `true` for every non-resizable window;
    // only treat zoomed state as user-controlled on resizable windows.
    let user_resizable = w.styleMask().contains(NSWindowStyleMask::Resizable);
    if w.inLiveResize() || (user_resizable && w.isZoomed()) || externally_resized {
        PENDING_RESIZES.with(|m| {
            m.borrow_mut().remove(&win_num);
        });
        return WindowHeightUpdate::UserControlled(live_h);
    }
    let chrome_h = (frame.size.height - content.size.height).max(0.0);
    let mut target_frame_h = (f64::from(inner_height) + chrome_h).round();
    let mut backing_height = fixed_target.map(|h| (f64::from(h) + chrome_h).round());
    let top = frame.origin.y + frame.size.height;
    let mut new_y = top - target_frame_h;
    if let Some(screen) = w.screen() {
        let visible = screen.visibleFrame();
        let max_h = frame_height_limit(visible);
        backing_height = backing_height.map(|h| h.min(max_h));
        if target_frame_h > max_h {
            target_frame_h = max_h;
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
    queue_deferred_frame(
        &w,
        frame,
        new_frame,
        live_h,
        backing_height.map(|h| h.max(target_frame_h) - chrome_h),
    );
    WindowHeightUpdate::Applied((target_frame_h - chrome_h) as f32)
}

#[test]
fn queued_heights_coalesce_and_cannot_replay_after_reversal_or_close() {
    let rect = |h| NSRect::new(NSPoint::new(18., 800. - h), NSSize::new(600., h));
    let live = rect(600.);
    let old = stage_frame(9, live, rect(510.), 600., Some(460.)).unwrap();
    assert!(stage_frame(9, live, rect(470.), 600., Some(420.)).is_none());
    assert_eq!(old.upgrade().unwrap().backing_height.get(), Some(420.));
    assert_eq!(old.upgrade().unwrap().frame.get(), rect(470.));
    assert!(stage_frame(9, live, live, 600., None).is_none());
    let new = stage_frame(9, live, rect(640.), 600., None).unwrap();
    assert!(old.upgrade().is_none());
    assert_eq!(new.upgrade().unwrap().frame.get(), rect(640.));
    PENDING_RESIZES.with_borrow_mut(|frames| {
        frames.remove(&9);
    });
    assert!(new.upgrade().is_none());
}
