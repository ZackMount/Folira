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
    NSWindowButton, NSWindowDidEndLiveResizeNotification, NSWindowDidResizeNotification,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustc_hash::FxHashMap;
use std::{
    ptr::NonNull,
    sync::{Mutex, Once, OnceLock},
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAGravityTopLeft: &'static NSString;
    static kCAGravityBottomLeft: &'static NSString;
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

/// Install a process-wide `AppKit` resize observer once so traffic-light buttons stay locked
/// to the floating titlebar synchronously inside every live-resize transaction.
fn ensure_resize_observer() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let center = NSNotificationCenter::defaultCenter();
        let block = RcBlock::new(|note: NonNull<NSNotification>| {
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
        // SAFETY: Both notification constants have process lifetime; `queue: None` delivers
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
                    &block,
                );
                std::mem::forget(token);
            }
        }
    });
}

fn configure_window(window: &NSWindow, center: f64, inset: f64) -> f64 {
    ensure_resize_observer();
    window.setHasShadow(true);
    tracked_windows()
        .lock()
        .expect("tracked windows")
        .insert(window.windowNumber(), (center, inset));
    anchor_metal_layers(window);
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
pub fn hide() {
    app().hide(None);
}
pub fn summon(title: &str) {
    let app = app();
    if app.isActive() && !app.isHidden() && app.keyWindow().is_some() {
        app.hide(None);
    } else {
        app.unhide(None);
        app.activate();
        if let Some(w) = titled(title) {
            if w.isMiniaturized() {
                w.deminiaturize(None);
            }
            w.makeKeyAndOrderFront(None);
        }
    }
}
pub fn reveal_if_hidden() {
    if app().isHidden() {
        app().unhide(None);
        app().activate();
    }
}
