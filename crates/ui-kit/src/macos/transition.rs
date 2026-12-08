//! Zero-CPU GPU-composited macOS window fade + scale transitions via Core Animation.
//!
//! Animating `NSWindow.alphaValue` and `NSThemeFrame.layer.sublayerTransform` delegates the
//! entire 120 Hz `ProMotion` interpolation to `WindowServer` without resizing `NSWindow.frame`,
//! reallocating Metal swapchains, or running a per-frame Rust/egui redraw loop.
use super::{OPEN_EPOCH, activate_immediately, configure_instant_window, titled};
use crate::{
    motion::{WindowTransition, window_transition},
    tokens::Look,
};
use block2::RcBlock;
use objc2::{
    Encode, Encoding, Message, class, msg_send,
    rc::Retained,
    runtime::{AnyObject, MessageReceiver},
    sel,
};
use objc2_app_kit::{NSAnimationContext, NSApplication, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSRect, NSString};
use rustc_hash::FxHashMap;
use std::{
    cell::Cell,
    ptr::NonNull,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAFillModeForwards: &'static NSString;
}

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);
static WINDOW_TRANSITIONS: AtomicBool = AtomicBool::new(true);
static MOTION_SPEED_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static ENTER_SCALE_BITS: AtomicU32 = AtomicU32::new(0.95_f32.to_bits());

fn aux_epochs() -> &'static Mutex<FxHashMap<isize, u64>> {
    static EPOCHS: OnceLock<Mutex<FxHashMap<isize, u64>>> = OnceLock::new();
    EPOCHS.get_or_init(|| Mutex::new(FxHashMap::default()))
}

fn bump_aux_epoch(window_num: isize) -> u64 {
    let mut map = aux_epochs().lock().expect("aux epochs");
    let entry = map.entry(window_num).or_insert(0);
    *entry = entry.wrapping_add(1);
    *entry
}

fn current_aux_epoch(window_num: isize) -> u64 {
    aux_epochs()
        .lock()
        .expect("aux epochs")
        .get(&window_num)
        .copied()
        .unwrap_or(0)
}

const SCALE_ANIM_KEY: &str = "folira.window.scale";

/// Lock-free mirror of motion tokens consumed by native window summon/dismiss transitions.
pub(crate) fn set_window_motion(l: Look) {
    REDUCE_MOTION.store(l.reduce_motion, Ordering::Release);
    WINDOW_TRANSITIONS.store(l.motion.overlays.windows, Ordering::Release);
    MOTION_SPEED_BITS.store(l.motion_speed.to_bits(), Ordering::Release);
    ENTER_SCALE_BITS.store(l.enter_scale.to_bits(), Ordering::Release);
}

fn current_transition(opening: bool) -> Option<WindowTransition> {
    let mut look = Look {
        reduce_motion: REDUCE_MOTION.load(Ordering::Acquire),
        motion_speed: f32::from_bits(MOTION_SPEED_BITS.load(Ordering::Acquire)),
        enter_scale: f32::from_bits(ENTER_SCALE_BITS.load(Ordering::Acquire)),
        ..Look::default()
    };
    look.motion.overlays.windows = WINDOW_TRANSITIONS.load(Ordering::Acquire);
    window_transition(look, opening)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CATransform3D([f64; 16]);

// SAFETY: QuartzCore defines `CATransform3D` as 16 contiguous `CGFloat` (`f64` on 64-bit macOS)
// fields with Objective-C encoding `{CATransform3D=dddddddddddddddd}`.
unsafe impl Encode for CATransform3D {
    const ENCODING: Encoding = Encoding::Struct("CATransform3D", &[f64::ENCODING; 16]);
}

impl CATransform3D {
    const IDENTITY: Self = Self([
        1., 0., 0., 0., //
        0., 1., 0., 0., //
        0., 0., 1., 0., //
        0., 0., 0., 1.,
    ]);

    /// Centered 2D scale about `bounds`'s visual midpoint, compensating for any `anchorPoint`
    /// (macOS `NSView`-backed layers default to `(0, 0)` rather than `(0.5, 0.5)`).
    fn centered_scale(bounds: NSRect, anchor: NSPoint, scale: f64) -> Self {
        let cx = bounds.origin.x + bounds.size.width * 0.5;
        let cy = bounds.origin.y + bounds.size.height * 0.5;
        let px = bounds.origin.x + anchor.x * bounds.size.width;
        let py = bounds.origin.y + anchor.y * bounds.size.height;
        let tx = (cx - px) * (1.0 - scale);
        let ty = (cy - py) * (1.0 - scale);
        Self([
            scale, 0., 0., 0., //
            0., scale, 0., 0., //
            0., 0., 1., 0., //
            tx, ty, 0., 1.,
        ])
    }
}

fn root_frame_layer(window: &NSWindow) -> Option<*mut AnyObject> {
    let content = window.contentView()?;
    // SAFETY: `contentView.superview` is AppKit's `NSThemeFrame`, which hosts both `contentView`
    // and the titlebar traffic-light container so scaling `sublayerTransform` moves them as one.
    let host: Retained<NSView> = unsafe { content.superview() }.unwrap_or(content);
    host.setWantsLayer(true);
    // SAFETY: `layer` is a standard `NSView` getter called on the AppKit main thread.
    let layer: *mut AnyObject = unsafe { msg_send![&*host, layer] };
    (!layer.is_null()).then_some(layer)
}

/// # Safety
/// `layer` must be a valid `CALayer` pointer on the main thread.
unsafe fn layer_centered_scale(layer: *mut AnyObject, scale: f64) -> CATransform3D {
    // SAFETY: `bounds` and `anchorPoint` are standard `CALayer` getters returning `NSRect`/`NSPoint`.
    let (bounds, anchor): (NSRect, NSPoint) =
        unsafe { (msg_send![layer, bounds], msg_send![layer, anchorPoint]) };
    CATransform3D::centered_scale(bounds, anchor, scale)
}

/// # Safety
/// `layer` must be a valid `CALayer` pointer on the main thread.
unsafe fn live_sublayer_transform(layer: *mut AnyObject) -> CATransform3D {
    // SAFETY: `presentationLayer` returns either null or a live `CALayer` whose `sublayerTransform`
    // reflects the in-flight compositor matrix.
    unsafe {
        let pres: *mut AnyObject = msg_send![layer, presentationLayer];
        let src = if pres.is_null() { layer } else { pres };
        msg_send![src, sublayerTransform]
    }
}

/// # Safety
/// `layer` must be a valid `CALayer` pointer on the main thread.
unsafe fn set_layer_sublayer_transform_instant(layer: *mut AnyObject, value: CATransform3D) {
    // SAFETY: `CATransaction` begin/setDisableActions/commit wraps the model-layer write cleanly.
    unsafe {
        let tx = class!(CATransaction);
        let _: () = msg_send![tx, begin];
        let _: () = msg_send![tx, setDisableActions: true];
        let _: () = msg_send![layer, setSublayerTransform: value];
        let _: () = msg_send![tx, commit];
    }
}

/// # Safety
/// Must be called on the main thread with valid cubic-bezier control points.
unsafe fn timing_function(bezier: [f32; 4]) -> *mut AnyObject {
    // SAFETY: `+[CAMediaTimingFunction functionWithControlPoints::::]` takes four `f32`
    // control points and returns an autoreleased `CAMediaTimingFunction` instance.
    unsafe {
        MessageReceiver::send_message(
            class!(CAMediaTimingFunction),
            sel!(functionWithControlPoints::::),
            (bezier[0], bezier[1], bezier[2], bezier[3]),
        )
    }
}

/// # Safety
/// `layer` must be a valid `CALayer` pointer on the main thread.
unsafe fn add_scale_animation(
    layer: *mut AnyObject,
    from: CATransform3D,
    to: CATransform3D,
    t: WindowTransition,
    hold_forwards: bool,
) {
    let key_path = NSString::from_str("sublayerTransform");
    let anim_key = NSString::from_str(SCALE_ANIM_KEY);
    // SAFETY: Standard QuartzCore `CABasicAnimation` + `NSValue` valueWithCATransform3D: selectors
    // invoked on the main thread while `layer` is alive.
    unsafe {
        let from_val: *mut AnyObject = msg_send![class!(NSValue), valueWithCATransform3D: from];
        let to_val: *mut AnyObject = msg_send![class!(NSValue), valueWithCATransform3D: to];
        let anim: *mut AnyObject =
            msg_send![class!(CABasicAnimation), animationWithKeyPath: &*key_path];
        let timing = timing_function(t.bezier);
        let _: () = msg_send![anim, setFromValue: from_val];
        let _: () = msg_send![anim, setToValue: to_val];
        let _: () = msg_send![anim, setDuration: t.duration_secs];
        let _: () = msg_send![anim, setTimingFunction: timing];
        if hold_forwards {
            let _: () = msg_send![anim, setFillMode: kCAFillModeForwards];
            let _: () = msg_send![anim, setRemovedOnCompletion: false];
        } else {
            let _: () = msg_send![anim, setRemovedOnCompletion: true];
        }
        let _: () = msg_send![layer, addAnimation: anim, forKey: &*anim_key];
    }
}

pub(super) fn reset_window_visuals(window: &NSWindow) {
    if let Some(layer) = root_frame_layer(window) {
        let anim_key = NSString::from_str(SCALE_ANIM_KEY);
        // SAFETY: `layer` is live on the main thread; clearing our animation key and resetting
        // `sublayerTransform` to identity leaves zero residual compositor state.
        unsafe {
            let _: () = msg_send![layer, removeAnimationForKey: &*anim_key];
            set_layer_sublayer_transform_instant(layer, CATransform3D::IDENTITY);
        }
    }
    window.setAlphaValue(1.0);
}

/// Present `window` immediately with keyboard focus and run a zero-CPU GPU fade + scale entrance
/// when opening from hidden/closed or reversing an in-flight dismiss.
pub(super) fn present_animated(app: &NSApplication, window: &NSWindow, was_hidden: bool) {
    configure_instant_window(window);
    if window.isMiniaturized() {
        window.deminiaturize(None);
    }
    let already_settled_visible = !was_hidden && window.isVisible() && window.alphaValue() >= 0.99;
    let Some(t) = (!already_settled_visible)
        .then(|| current_transition(true))
        .flatten()
    else {
        reset_window_visuals(window);
        window.orderFrontRegardless();
        window.makeKeyAndOrderFront(None);
        activate_immediately(app);
        return;
    };

    let reversing = window.isVisible() && window.alphaValue() < 0.999;
    if let Some(layer) = root_frame_layer(window) {
        let anim_key = NSString::from_str(SCALE_ANIM_KEY);
        // SAFETY: `layer` is live on the main thread; model `sublayerTransform` is written as
        // identity so resting geometry is always exact even if the animation is cancelled.
        unsafe {
            let from = if reversing {
                live_sublayer_transform(layer)
            } else {
                layer_centered_scale(layer, f64::from(t.scale_from))
            };
            let _: () = msg_send![layer, removeAnimationForKey: &*anim_key];
            set_layer_sublayer_transform_instant(layer, CATransform3D::IDENTITY);
            if reversing || (1.0 - t.scale_from).abs() > 0.001 {
                add_scale_animation(layer, from, CATransform3D::IDENTITY, t, false);
            }
        }
    }

    if !reversing {
        window.setAlphaValue(0.0);
    }
    window.orderFrontRegardless();
    window.makeKeyAndOrderFront(None);
    activate_immediately(app);

    let win = window.retain();
    let changes = RcBlock::new(move |ctx: NonNull<NSAnimationContext>| {
        // SAFETY: `ctx` is a valid AppKit `NSAnimationContext` on the main thread; `animator` and
        // `setAlphaValue:` / `setTimingFunction:` are standard AppKit/QuartzCore selectors.
        unsafe {
            let ctx_ref = ctx.as_ref();
            ctx_ref.setDuration(t.duration_secs);
            let timing = timing_function(t.bezier);
            let _: () = msg_send![ctx_ref, setTimingFunction: timing];
            let anim: *mut AnyObject = msg_send![&*win, animator];
            let _: () = msg_send![anim, setAlphaValue: 1.0_f64];
        }
    });
    NSAnimationContext::runAnimationGroup(&changes);
}

/// Run a zero-CPU GPU fade + scale dismiss across `windows`, then order them out and invoke
/// `on_complete` unless a newer `OPEN_EPOCH` interrupted the close.
pub(super) fn dismiss_animated(
    windows: Vec<Retained<NSWindow>>,
    epoch: u64,
    on_complete: impl FnOnce() + 'static,
) {
    let Some(t) = (!windows.is_empty())
        .then(|| current_transition(false))
        .flatten()
    else {
        for w in &windows {
            w.orderOut(None);
            reset_window_visuals(w);
        }
        on_complete();
        return;
    };

    if (1.0 - t.scale_from).abs() > 0.001 {
        for w in &windows {
            if let Some(layer) = root_frame_layer(w) {
                // SAFETY: `layer` is live on the main thread; holding the scale forwards until
                // completion prevents a 1-frame snap back to 100% right before `orderOut`.
                unsafe {
                    let from = live_sublayer_transform(layer);
                    let to = layer_centered_scale(layer, f64::from(t.scale_from));
                    add_scale_animation(layer, from, to, t, true);
                }
            }
        }
    }

    let change_windows = windows.clone();
    let changes = RcBlock::new(move |ctx: NonNull<NSAnimationContext>| {
        // SAFETY: Standard AppKit `NSAnimationContext` animation group on the main thread.
        unsafe {
            let ctx_ref = ctx.as_ref();
            ctx_ref.setDuration(t.duration_secs);
            let timing = timing_function(t.bezier);
            let _: () = msg_send![ctx_ref, setTimingFunction: timing];
            for w in &change_windows {
                let anim: *mut AnyObject = msg_send![&**w, animator];
                let _: () = msg_send![anim, setAlphaValue: 0.0_f64];
            }
        }
    });
    let callback = Cell::new(Some(on_complete));
    let completion = RcBlock::new(move || {
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch {
            return;
        }
        for w in &windows {
            w.orderOut(None);
            reset_window_visuals(w);
        }
        if let Some(done) = callback.take() {
            done();
        }
    });
    NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&completion));
}

/// Animate a newly materialized or reopening auxiliary window (`Preferences`, `PermissionGuide`)
/// into view using the same zero-CPU GPU fade + scale transition as the main window.
/// Skips re-animating when `last_window` already matches the materialized window number.
pub(crate) fn present_named_animated(title: &str, last_window: Option<isize>) -> Option<isize> {
    let window = titled(title)?;
    let win_num = window.windowNumber();
    if last_window == Some(win_num) {
        return Some(win_num);
    }
    configure_instant_window(&window);
    let _ = bump_aux_epoch(win_num);
    let Some(t) = current_transition(true) else {
        reset_window_visuals(&window);
        return Some(win_num);
    };
    let reversing = window.isVisible() && window.alphaValue() < 0.999;
    if let Some(layer) = root_frame_layer(&window) {
        let anim_key = NSString::from_str(SCALE_ANIM_KEY);
        // SAFETY: `layer` is live on the main thread; resting model transform stays identity.
        unsafe {
            let from = if reversing {
                live_sublayer_transform(layer)
            } else {
                layer_centered_scale(layer, f64::from(t.scale_from))
            };
            let _: () = msg_send![layer, removeAnimationForKey: &*anim_key];
            set_layer_sublayer_transform_instant(layer, CATransform3D::IDENTITY);
            if reversing || (1.0 - t.scale_from).abs() > 0.001 {
                add_scale_animation(layer, from, CATransform3D::IDENTITY, t, false);
            }
        }
    }
    if !reversing {
        window.setAlphaValue(0.0);
    }
    let win = window.retain();
    let changes = RcBlock::new(move |ctx: NonNull<NSAnimationContext>| {
        // SAFETY: Standard AppKit `NSAnimationContext` animation group on the main thread.
        unsafe {
            let ctx_ref = ctx.as_ref();
            ctx_ref.setDuration(t.duration_secs);
            let timing = timing_function(t.bezier);
            let _: () = msg_send![ctx_ref, setTimingFunction: timing];
            let anim: *mut AnyObject = msg_send![&*win, animator];
            let _: () = msg_send![anim, setAlphaValue: 1.0_f64];
        }
    });
    NSAnimationContext::runAnimationGroup(&changes);
    Some(win_num)
}

/// Fade + scale out an auxiliary window on GPU, order it out while invisible so `eframe` destroys
/// it with zero black flash, and run `on_complete` unless reopened mid-flight.
pub(crate) fn dismiss_named_animated(title: &str, on_complete: impl FnOnce() + 'static) {
    let Some(window) = titled(title).filter(|w| w.isVisible()) else {
        on_complete();
        return;
    };
    let win_num = window.windowNumber();
    let epoch = bump_aux_epoch(win_num);
    let Some(t) = current_transition(false) else {
        window.orderOut(None);
        reset_window_visuals(&window);
        on_complete();
        return;
    };
    if (1.0 - t.scale_from).abs() > 0.001
        && let Some(layer) = root_frame_layer(&window)
    {
        // SAFETY: `layer` is live on the main thread; holding forwards prevents a 1-frame snap.
        unsafe {
            let from = live_sublayer_transform(layer);
            let to = layer_centered_scale(layer, f64::from(t.scale_from));
            add_scale_animation(layer, from, to, t, true);
        }
    }
    let anim_win = window.retain();
    let changes = RcBlock::new(move |ctx: NonNull<NSAnimationContext>| {
        // SAFETY: Standard AppKit `NSAnimationContext` animation group on the main thread.
        unsafe {
            let ctx_ref = ctx.as_ref();
            ctx_ref.setDuration(t.duration_secs);
            let timing = timing_function(t.bezier);
            let _: () = msg_send![ctx_ref, setTimingFunction: timing];
            let anim: *mut AnyObject = msg_send![&*anim_win, animator];
            let _: () = msg_send![anim, setAlphaValue: 0.0_f64];
        }
    });
    let callback = Cell::new(Some(on_complete));
    let completion = RcBlock::new(move || {
        if current_aux_epoch(win_num) != epoch {
            return;
        }
        window.orderOut(None);
        reset_window_visuals(&window);
        if let Some(done) = callback.take() {
            done();
        }
    });
    NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&completion));
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSSize;

    fn apply_2d(m: CATransform3D, x: f64, y: f64) -> (f64, f64) {
        (m.0[0] * x + m.0[12], m.0[5] * y + m.0[13])
    }

    #[test]
    fn centered_scale_keeps_window_center_invariant_for_any_anchor_point() {
        let bounds = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1000., 600.));
        for anchor in [NSPoint::new(0., 0.), NSPoint::new(0.5, 0.5)] {
            let m = CATransform3D::centered_scale(bounds, anchor, 0.90);
            let (cx, cy) = apply_2d(m, 500., 300.);
            // With anchor at (0,0), center (500,300) maps to (500,300); with anchor at (0.5,0.5),
            // Core Animation applies the transform relative to (500,300) so tx=ty=0.
            if anchor.x == 0. {
                assert!((cx - 500.).abs() < 1e-6 && (cy - 300.).abs() < 1e-6);
                let (x0, y0) = apply_2d(m, 0., 0.);
                let (x1, y1) = apply_2d(m, 1000., 600.);
                assert!((x0 - 50.).abs() < 1e-6 && (y0 - 30.).abs() < 1e-6);
                assert!((x1 - 950.).abs() < 1e-6 && (y1 - 570.).abs() < 1e-6);
            } else {
                assert!(m.0[12].abs() < 1e-6 && m.0[13].abs() < 1e-6);
            }
            let id = CATransform3D::centered_scale(bounds, anchor, 1.0);
            assert_eq!(id, CATransform3D::IDENTITY);
        }
    }
}
