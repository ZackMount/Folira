//! Core Animation `sublayerTransform` scale helpers for native macOS window transitions.
//!
//! Reads the existing backing layer of `NSThemeFrame` (falling back to `contentView.layer`)
//! without mutating private `NSThemeFrame.wantsLayer` mid-frame around `wgpu`'s `CAMetalLayer`.
use crate::motion::WindowTransition;
use objc2::{
    Encode, Encoding, class, msg_send,
    runtime::{AnyObject, MessageReceiver},
    sel,
};
use objc2_app_kit::NSWindow;
use objc2_foundation::{NSPoint, NSRect, NSString};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    static kCAFillModeForwards: &'static NSString;
}

const SCALE_ANIM_KEY: &str = "folira.window.scale";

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
    // SAFETY: `contentView.superview` is AppKit's private `NSThemeFrame`. Read its existing
    // backing layer without calling `setWantsLayer(true)` on it (mutating `NSThemeFrame`'s
    // layer-backed flag mid-frame can rebuild the layer tree around `wgpu`'s `CAMetalLayer`).
    if let Some(frame_view) = unsafe { content.superview() } {
        let layer: *mut AnyObject = unsafe { msg_send![&*frame_view, layer] };
        if !layer.is_null() {
            return Some(layer);
        }
    }
    // SAFETY: `contentView` is already layer-backed by `winit`/`wgpu`; `layer` is a main-thread getter.
    let layer: *mut AnyObject = unsafe { msg_send![&*content, layer] };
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

pub(super) fn clear_scale_animation(window: &NSWindow) {
    if let Some(layer) = root_frame_layer(window) {
        let anim_key = NSString::from_str(SCALE_ANIM_KEY);
        // SAFETY: `layer` is live on the main thread; clearing our animation key and resetting
        // `sublayerTransform` to identity leaves zero residual compositor state.
        unsafe {
            let _: () = msg_send![layer, removeAnimationForKey: &*anim_key];
            set_layer_sublayer_transform_instant(layer, CATransform3D::IDENTITY);
        }
    }
}

pub(super) fn start_scale_in(window: &NSWindow, t: WindowTransition, reversing: bool) {
    if let Some(layer) = root_frame_layer(window) {
        let anim_key = NSString::from_str(SCALE_ANIM_KEY);
        // SAFETY: `layer` is live on the main thread; resting model transform stays identity so
        // cancelling mid-flight leaves exact window geometry.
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
}

pub(super) fn start_scale_out(window: &NSWindow, t: WindowTransition) {
    if (1.0 - t.scale_from).abs() > 0.001
        && let Some(layer) = root_frame_layer(window)
    {
        // SAFETY: `layer` is live on the main thread; holding forwards prevents a 1-frame snap
        // back to 100% right before `orderOut`.
        unsafe {
            let from = live_sublayer_transform(layer);
            let to = layer_centered_scale(layer, f64::from(t.scale_from));
            add_scale_animation(layer, from, to, t, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CATransform3D;
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    fn apply_2d(m: CATransform3D, x: f64, y: f64) -> (f64, f64) {
        (m.0[0] * x + m.0[12], m.0[5] * y + m.0[13])
    }

    #[test]
    fn centered_scale_keeps_window_center_invariant_for_any_anchor_point() {
        let bounds = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1000., 600.));
        for anchor in [NSPoint::new(0., 0.), NSPoint::new(0.5, 0.5)] {
            let m = CATransform3D::centered_scale(bounds, anchor, 0.90);
            let (cx, cy) = apply_2d(m, 500., 300.);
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
