//! The close, minimize and zoom buttons macOS draws over the Editor's own bar. Their size, spacing and resting place
//! differ between macOS versions, so nothing here assumes them: the buttons are measured in the running system and
//! moved onto the middle line of the bar they sit on.
pub mod drag;
pub mod symbols;
pub mod text;

use block2::RcBlock;
use objc2::{MainThreadMarker, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSApplicationDidHideNotification, NSApplicationDidUnhideNotification,
    NSFloatingWindowLevel, NSView, NSViewLayerContentsPlacement, NSWindow, NSWindowButton,
    NSWindowDidEndLiveResizeNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
    NSWindowWillCloseNotification, NSWorkspace, NSWorkspaceDidMountNotification,
    NSWorkspaceDidRenameVolumeNotification, NSWorkspaceDidUnmountNotification,
};
use objc2_foundation::{
    NSArray, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSPoint,
    NSRect, NSSize, NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustc_hash::FxHashMap;
use std::{
    ptr::NonNull,
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAGravityTopLeft: &'static NSString;
    static kCAGravityBottomLeft: &'static NSString;
}

static APP_HIDDEN: AtomicBool = AtomicBool::new(false);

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
#[must_use]
pub fn is_hidden() -> bool {
    APP_HIDDEN.load(Ordering::Relaxed)
}

/// Install process-wide native macOS observers for appearance changes, app hide/unhide
/// transitions, and volume mount/unmount events so the desktop never needs background polling.
pub fn observe_system(
    ctx: &egui::Context,
    on_visibility: impl Fn(bool) + Send + Sync + 'static,
    on_mounts_changed: impl Fn() + Send + Sync + 'static,
) {
    static INSTALL: Once = Once::new();
    let ctx = ctx.clone();
    let on_visibility: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(on_visibility);
    let on_mounts_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(on_mounts_changed);
    INSTALL.call_once(|| {
        let theme_ctx = ctx.clone();
        let theme_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            // AppKit updates `effectiveAppearance` right after the distributed theme notification;
            // request an immediate repaint plus one short follow-up so the resolved palette catches it.
            theme_ctx.request_repaint();
            theme_ctx.request_repaint_after(Duration::from_millis(120));
        });
        let theme_name = NSString::from_str("AppleInterfaceThemeChangedNotification");
        let dist = NSDistributedNotificationCenter::defaultCenter();

        let hide_cb = Arc::clone(&on_visibility);
        let hide_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            APP_HIDDEN.store(true, Ordering::Relaxed);
            hide_cb(false);
        });
        let unhide_ctx = ctx.clone();
        let unhide_cb = Arc::clone(&on_visibility);
        let unhide_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            APP_HIDDEN.store(false, Ordering::Relaxed);
            unhide_cb(true);
            unhide_ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
        let center = NSNotificationCenter::defaultCenter();

        let mount_cb = Arc::clone(&on_mounts_changed);
        let mount_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            mount_cb();
        });
        let ws_center = NSWorkspace::sharedWorkspace().notificationCenter();

        // SAFETY: Notification names are valid static AppKit constants or retained `NSString`s;
        // `queue: None` delivers on the posting thread and forgetting tokens keeps them registered
        // for the lifetime of the application.
        unsafe {
            let t = dist.addObserverForName_object_queue_usingBlock(
                Some(&theme_name),
                None,
                None,
                &theme_block,
            );
            std::mem::forget(t);

            let h = center.addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidHideNotification),
                None,
                None,
                &hide_block,
            );
            std::mem::forget(h);

            let u = center.addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidUnhideNotification),
                None,
                None,
                &unhide_block,
            );
            std::mem::forget(u);

            for name in [
                NSWorkspaceDidMountNotification,
                NSWorkspaceDidUnmountNotification,
                NSWorkspaceDidRenameVolumeNotification,
            ] {
                let m = ws_center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    None,
                    &mount_block,
                );
                std::mem::forget(m);
            }
        }
    });
}

pub fn hide() {
    APP_HIDDEN.store(true, Ordering::Relaxed);
    app().hide(None);
}
pub fn summon(title: &str) {
    let app = app();
    if app.isActive() && !app.isHidden() && app.keyWindow().is_some() {
        APP_HIDDEN.store(true, Ordering::Relaxed);
        app.hide(None);
    } else {
        APP_HIDDEN.store(false, Ordering::Relaxed);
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
        APP_HIDDEN.store(false, Ordering::Relaxed);
        app().unhide(None);
        app().activate();
    }
}
