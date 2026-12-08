use super::{configure_instant_window, sync_after_auxiliary_close, titled};
use block2::RcBlock;
use objc2::{MainThreadMarker, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSColor, NSFloatingWindowLevel, NSView, NSViewLayerContentsPlacement, NSWindow,
    NSWindowButton, NSWindowDidEndLiveResizeNotification, NSWindowDidResizeNotification,
    NSWindowStyleMask, NSWindowWillCloseNotification,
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
        atomic::{AtomicU32, Ordering},
    },
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAGravityTopLeft: &'static NSString;
    static kCAGravityBottomLeft: &'static NSString;
}

static WINDOW_BG_RGBA: AtomicU32 = AtomicU32::new(0);

fn tracked_windows() -> &'static Mutex<FxHashMap<isize, (f64, f64)>> {
    static TRACKED: OnceLock<Mutex<FxHashMap<isize, (f64, f64)>>> = OnceLock::new();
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
        apply_window_background(&window, packed);
    }
}

/// Anchor the content view and its `wgpu` `CAMetalLayer` sublayers to visual top-left and mark
/// them opaque so macOS `WindowServer` uses direct Metal scanout and hardware-cached shadows
/// instead of per-frame alpha readback + dynamic shadow recomputation.
fn anchor_metal_layers(window: &NSWindow) {
    window.setOpaque(true);
    apply_window_background(window, WINDOW_BG_RGBA.load(Ordering::Acquire));
    let Some(view) = window.contentView() else {
        return;
    };
    view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    // SAFETY: `view` is a live AppKit `NSView` on the main thread; `layer`, `sublayers`,
    // `contentsAreFlipped`, `setContentsGravity:`, and `setOpaque:` are standard Core Animation
    // selectors.
    unsafe {
        let root: *mut AnyObject = msg_send![&*view, layer];
        if root.is_null() {
            return;
        }
        let configure_layer = |layer: *mut AnyObject| {
            let _: () = msg_send![layer, setOpaque: true];
            let flipped: bool = msg_send![layer, contentsAreFlipped];
            let gravity: &NSString = if flipped {
                kCAGravityBottomLeft
            } else {
                kCAGravityTopLeft
            };
            let _: () = msg_send![layer, setContentsGravity: gravity];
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
    // On macOS, AppKit's `-[NSWindow isZoomed]` returns `true` for every non-resizable window;
    // only treat zoomed state as user-controlled on resizable windows.
    let user_resizable = w.styleMask().contains(NSWindowStyleMask::Resizable);
    if w.inLiveResize()
        || (user_resizable && w.isZoomed())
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
