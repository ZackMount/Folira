//! A fixed-width sheet can crop its top-aligned drawable while the native
//! frame follows the spring. winit reads the actual window size for input
//! and layout, but reconfigures Metal on every content view frame notification.
use objc2::rc::{Retained, Weak};
use objc2_app_kit::{NSView, NSWindow, NSWindowStyleMask};
use objc2_foundation::NSSize;
use objc2_quartz_core::CAMetalLayer;
use rustc_hash::FxHashMap;
use std::cell::RefCell;

#[derive(Clone, Copy)]
struct Extent {
    pixels: NSSize,
    scale: f64,
}

impl Extent {
    fn fits(self, size: NSSize, scale: f64) -> bool {
        size.width > 0.
            && size.height > 0.
            && self.scale.to_bits() == scale.to_bits()
            && (size.width * scale - self.pixels.width).abs() < 0.5
            && (size.height * scale).round() <= self.pixels.height
    }
}

struct Held {
    view: Weak<NSView>,
    extent: Extent,
}

thread_local! {
    static HELD: RefCell<FxHashMap<isize, Held>> = RefCell::new(FxHashMap::default());
}

fn metal(view: &NSView) -> Option<Retained<CAMetalLayer>> {
    let root = view.layer()?;
    // SAFETY: The retained AppKit backing layer is accessed on the main
    // thread. Its sublayers are CALayers, checked before use as Metal layers.
    let children = unsafe { root.sublayers() }?;
    for layer in &children {
        if let Ok(metal) = layer.downcast::<CAMetalLayer>() {
            return Some(metal);
        }
    }
    None
}

pub(super) fn prepare(window: &NSWindow, target: f64) {
    let Some(view) = window.contentView() else {
        return;
    };
    let Some(layer) = metal(&view) else {
        release(window);
        return;
    };
    let number = window.windowNumber();
    let live = view.frame().size;
    let scale = window.backingScaleFactor();
    let mut extent = Extent {
        pixels: layer.drawableSize(),
        scale,
    };
    if window.styleMask().contains(NSWindowStyleMask::Resizable) || !extent.fits(live, scale) {
        release(window);
        return;
    }

    let acquiring = view.postsFrameChangedNotifications();
    if !acquiring && !HELD.with_borrow(|map| map.contains_key(&number)) {
        return;
    }
    if acquiring {
        view.setPostsFrameChangedNotifications(false);
    }
    let goal = NSSize::new(live.width, target);
    if !extent.fits(goal, scale) {
        // Re-enabling posts the pending size synchronously. Give winit the
        // larger extent once, then restore the view before AppKit displays it.
        // The window itself never visits this size ahead of the animation.
        view.setFrameSize(goal);
        view.setPostsFrameChangedNotifications(true);
        view.setPostsFrameChangedNotifications(false);
        view.setFrameSize(live);
        extent.pixels = layer.drawableSize();
        if !extent.fits(goal, scale) {
            // A different surface backend may not resize synchronously.
            // Resume normal notifications before applying the real frame.
            forget(number);
            view.setPostsFrameChangedNotifications(true);
            return;
        }
    }
    // A resize event leaves the renderer in transaction mode until another
    // window event. A fixed drawable can present independently between ticks.
    if layer.presentsWithTransaction() {
        layer.setPresentsWithTransaction(false);
    }
    HELD.with_borrow_mut(|map| {
        if acquiring {
            map.insert(
                number,
                Held {
                    view: Weak::from_retained(&view),
                    extent,
                },
            );
        } else if let Some(held) = map.get_mut(&number) {
            held.extent = extent;
        }
    });
}

pub(super) fn check_geometry(window: &NSWindow) {
    let number = window.windowNumber();
    let extent = HELD.with_borrow(|map| map.get(&number).map(|held| held.extent));
    if let Some(extent) = extent
        && let Some(view) = window.contentView()
        && !extent.fits(view.frame().size, window.backingScaleFactor())
    {
        release(window);
    }
}

pub(crate) fn backing_pixels(number: isize) -> Option<f32> {
    HELD.with_borrow(|map| map.get(&number).map(|h| h.extent.pixels.height as f32))
}

pub(super) fn release(window: &NSWindow) {
    let held = HELD.with_borrow_mut(|map| map.remove(&window.windowNumber()));
    if let Some(view) = held.and_then(|h| h.view.load()) {
        view.setPostsFrameChangedNotifications(true);
    }
}

pub(super) fn forget(number: isize) {
    // The closing view is being destroyed. Re-enabling would enqueue another
    // resize against an already retired viewport.
    HELD.with_borrow_mut(|map| {
        map.remove(&number);
    });
}

#[test]
fn drawable_reuse_requires_the_same_width_scale_and_enough_rows() {
    for scale in [1., 2.] {
        let surface = Extent {
            pixels: NSSize::new(600. * scale, 757. * scale),
            scale,
        };
        for height in [757., 600., 405., 690., 369., 757.] {
            assert!(surface.fits(NSSize::new(600., height), scale));
        }
        assert!(!surface.fits(NSSize::new(600., 757. + 1. / scale), scale));
        assert!(!surface.fits(NSSize::new(599., 400.), scale));
        assert!(!surface.fits(NSSize::new(600., 0.), scale));
        assert!(!surface.fits(NSSize::new(600. * scale, 300.), 3. - scale));
    }
}
