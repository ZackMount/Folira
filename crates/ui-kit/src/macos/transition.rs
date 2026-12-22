//! Reliable, non-blocking macOS window fade + scale transitions.
//!
//! Window opacity follows the display containing that window. A single
//! deadline on the common run loop finishes transitions even off screen.
mod scale;

use super::display::Clock;
use super::{
    OPEN_EPOCH, activate_immediately, configure_window_spaces, is_hidden, presentation, titled,
};
use crate::{
    motion::{WindowTransition, window_transition},
    tokens::Look,
};
use block2::RcBlock;
use objc2::{
    Message,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSWindow, NSWindowAnimationBehavior};
use objc2_foundation::{
    NSActivityOptions, NSOperationQueue, NSProcessInfo, NSRunLoop, NSRunLoopCommonModes, NSString,
    NSTimer,
};
use objc2_quartz_core::CACurrentMediaTime;
use rustc_hash::FxHashMap;
use scale::{clear_scale_animation, start_scale_in};
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

/// Opening windows start slightly above `0.0` (`< 3/255` alpha, visually invisible) so macOS
/// `WindowServer` never treats a newly-created `CAMetalLayer` window as occluded and never
/// stalls `nextDrawable()` when `allowsNextDrawableTimeout == false`.
const OPEN_MIN_ALPHA: f64 = 0.01;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);
static WINDOW_TRANSITIONS: AtomicBool = AtomicBool::new(true);
static MOTION_SPEED_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static ENTER_SCALE_BITS: AtomicU32 = AtomicU32::new(0.95_f32.to_bits());

/// Scoped macOS App Nap suppression held strictly during active window open/close transitions so
/// App Nap does not defer the final wake-up of a backgrounded window.
struct LatencyGuard(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl LatencyGuard {
    fn begin() -> Self {
        let reason = NSString::from_str("Folira window transition");
        Self(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                    | NSActivityOptions::LatencyCritical,
                &reason,
            ),
        )
    }
}

impl Drop for LatencyGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the exact activity token returned by `beginActivityWithOptions:reason:`.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

struct ActiveFade {
    _clock: Clock,
    end: Retained<NSTimer>,
    _latency: LatencyGuard,
    epoch: u64,
    opening: bool,
}

impl Drop for ActiveFade {
    fn drop(&mut self) {
        self.end.invalidate();
    }
}

thread_local! {
    static NEXT_TICKET: Cell<u64> = const { Cell::new(0) };
    static ACTIVE_FADES: RefCell<FxHashMap<isize, ActiveFade>> =
        RefCell::new(FxHashMap::default());
    static PENDING_PRESENTS: RefCell<FxHashMap<isize, u64>> =
        RefCell::new(FxHashMap::default());
}

// AppKit can reuse a window number. Each queued launch and fade must
// still own its ticket when called, including after close and rapid reopen.
fn next_ticket() -> u64 {
    NEXT_TICKET.with(|n| {
        let next = n.get().wrapping_add(1);
        n.set(next);
        next
    })
}

fn take_present(number: isize, ticket: u64) -> bool {
    PENDING_PRESENTS.with(|m| {
        let mut map = m.borrow_mut();
        if map.get(&number) != Some(&ticket) {
            return false;
        }
        map.remove(&number);
        true
    })
}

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

/// Cancel an in-flight open or close for `window_num`.
pub(super) fn cancel_window(window_num: isize) {
    PENDING_PRESENTS.with(|m| {
        m.borrow_mut().remove(&window_num);
    });
    // Drop the `RefCell` borrow before `NSTimer::invalidate` so AppKit callbacks cannot re-enter.
    let existing = ACTIVE_FADES.with(|m| m.borrow_mut().remove(&window_num));
    drop(existing);
}

fn is_window_presenting(window_num: isize) -> bool {
    PENDING_PRESENTS.with(|m| m.borrow().contains_key(&window_num))
        || ACTIVE_FADES.with(|m| m.borrow().get(&window_num).is_some_and(|a| a.opening))
}

/// Returns `true` while a named auxiliary window is still playing its open transition so adaptive
/// height resizes wait until the entrance settles instead of contending with Metal surface setup.
#[must_use]
pub(crate) fn is_named_presenting(title: &str) -> bool {
    titled(title).is_some_and(|w| is_window_presenting(w.windowNumber()))
}

pub(super) fn reset_window_visuals(window: &NSWindow) {
    clear_scale_animation(window);
    window.setAlphaValue(1.0);
    window.setAnimationBehavior(NSWindowAnimationBehavior::Default);
}

struct AlphaSpec<C> {
    window: Retained<NSWindow>,
    root_epoch: Option<u64>,
    from_alpha: f64,
    to_alpha: f64,
    transition: WindowTransition,
    opening: bool,
    on_complete: C,
}

fn start_window_alpha<C>(spec: AlphaSpec<C>)
where
    C: FnOnce(Retained<NSWindow>) + 'static,
{
    let win_num = spec.window.windowNumber();
    cancel_window(win_num);
    let epoch = next_ticket();
    let latency = LatencyGuard::begin();
    let start = CACurrentMediaTime();
    let AlphaSpec {
        window,
        root_epoch,
        from_alpha,
        to_alpha,
        transition,
        opening,
        on_complete,
    } = spec;
    let finished = Cell::new(Some(on_complete));
    let target = window.clone();
    let draw = Rc::new(move |elapsed: f64| {
        if !ACTIVE_FADES.with(|m| m.borrow().get(&win_num).is_some_and(|a| a.epoch == epoch)) {
            return;
        }
        let finish = || {
            ACTIVE_FADES.with(|m| {
                let mut map = m.borrow_mut();
                if map.get(&win_num).is_some_and(|a| a.epoch == epoch) {
                    map.remove(&win_num)
                } else {
                    None
                }
            })
        };
        if root_epoch.is_some_and(|id| OPEN_EPOCH.load(Ordering::Acquire) != id || is_hidden()) {
            drop(finish());
            return;
        }
        if opening && !target.isVisible() {
            if root_epoch.is_none() {
                drop(finish());
                reset_window_visuals(&target);
                return;
            }
            target.orderFrontRegardless();
        }
        let (alpha, done) = transition.sample_alpha(from_alpha, to_alpha, elapsed);
        target.setAlphaValue(alpha);
        if done && let Some(_keep) = finish() {
            if opening {
                reset_window_visuals(&target);
            }
            if let Some(cb) = finished.take() {
                cb(target.clone());
            }
        }
    });
    let refresh = draw.clone();
    let clock = Clock::new(&window, move |next| {
        refresh(next - start);
        true
    });
    let timeout = RcBlock::new(move |_: NonNull<NSTimer>| draw(transition.duration_secs));
    // SAFETY: The one-shot timer and both of its callbacks are confined
    // to the main run loop. ActiveFade owns cancellation for both sources.
    let end = unsafe {
        let timer =
            NSTimer::timerWithTimeInterval_repeats_block(transition.duration_secs, false, &timeout);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    };
    clock.set_paused(false);
    ACTIVE_FADES.with(|m| {
        m.borrow_mut().insert(
            win_num,
            ActiveFade {
                _clock: clock,
                end,
                _latency: latency,
                epoch,
                opening,
            },
        );
    });
}

/// Present `window` immediately with keyboard focus and run a non-blocking fade + scale entrance
/// when opening from hidden/closed or reversing an in-flight dismiss.
pub(super) fn present_animated(app: &NSApplication, window: &NSWindow, was_hidden: bool) {
    configure_window_spaces(window);
    let win_num = window.windowNumber();
    cancel_window(win_num);
    if window.isMiniaturized() {
        window.deminiaturize(None);
    }
    let off_space = window.isVisible() && !window.isOnActiveSpace();
    if off_space {
        window.orderOut(None);
    }
    let already_settled_visible =
        !was_hidden && !off_space && window.isVisible() && window.alphaValue() >= 0.99;
    let Some(t) = (!already_settled_visible)
        .then(|| current_transition(true))
        .flatten()
    else {
        reset_window_visuals(window);
        activate_immediately(app);
        window.orderFrontRegardless();
        window.makeKeyAndOrderFront(None);
        activate_immediately(app);
        return;
    };

    window.setAnimationBehavior(NSWindowAnimationBehavior::None);

    let epoch = OPEN_EPOCH.load(Ordering::Acquire);
    let reversing = !off_space && window.isVisible() && window.alphaValue() < 0.999;
    let from_alpha = if reversing {
        window.alphaValue().clamp(OPEN_MIN_ALPHA, 1.0)
    } else {
        OPEN_MIN_ALPHA
    };
    start_scale_in(window, t, reversing);
    if !reversing {
        window.setAlphaValue(OPEN_MIN_ALPHA);
    }
    activate_immediately(app);
    window.orderFrontRegardless();
    window.makeKeyAndOrderFront(None);
    activate_immediately(app);

    start_window_alpha(AlphaSpec {
        window: window.retain(),
        root_epoch: Some(epoch),
        from_alpha,
        to_alpha: 1.0,
        transition: t,
        opening: true,
        on_complete: |_: Retained<NSWindow>| {},
    });
}

/// Restore native macOS window animation behavior and order `windows` out directly without
/// running a competing custom fade/scale exit animation.
pub(super) fn dismiss_native(windows: &[Retained<NSWindow>]) {
    for w in windows {
        cancel_window(w.windowNumber());
        reset_window_visuals(w);
        w.orderOut(None);
    }
}

/// Animate a newly materialized or reopening auxiliary window (`Preferences`, `PermissionGuide`,
/// detached panels) into view without stalling Metal's Frame 1 drawable acquisition.
/// Skips re-animating when `last_window` already matches the materialized window number.
pub(crate) fn present_named_animated(title: &str, last_window: Option<isize>) -> Option<isize> {
    let window = titled(title)?;
    let win_num = window.windowNumber();
    if last_window == Some(win_num) {
        return Some(win_num);
    }
    configure_window_spaces(&window);
    let interrupted_exit = is_dismissing(win_num);
    cancel_window(win_num);
    let Some(t) = current_transition(true) else {
        reset_window_visuals(&window);
        return Some(win_num);
    };
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    let reversing = window.isVisible() && (interrupted_exit || window.alphaValue() < 0.999);
    if reversing {
        let from_alpha = window.alphaValue().clamp(OPEN_MIN_ALPHA, 1.0);
        start_scale_in(&window, t, true);
        start_window_alpha(AlphaSpec {
            window: window.retain(),
            root_epoch: None,
            from_alpha,
            to_alpha: 1.0,
            transition: t,
            opening: true,
            on_complete: |_: Retained<NSWindow>| presentation::request_root_repaint(),
        });
        return Some(win_num);
    }

    // Keep newly created auxiliary windows at `OPEN_MIN_ALPHA` (`0.01`, visually invisible yet
    // non-zero so `WindowServer` still vends drawables) until `render_immediate_viewport` finishes
    // painting Frame 1, then start the entrance transition on the next main-queue turn.
    window.setAlphaValue(OPEN_MIN_ALPHA);
    let ticket = next_ticket();
    PENDING_PRESENTS.with(|m| {
        m.borrow_mut().insert(win_num, ticket);
    });
    let win = window.retain();
    let launch = RcBlock::new(move || {
        if !take_present(win_num, ticket) {
            return;
        }
        if !win.isVisible() {
            reset_window_visuals(&win);
            return;
        }
        start_scale_in(&win, t, false);
        start_window_alpha(AlphaSpec {
            window: win.clone(),
            root_epoch: None,
            from_alpha: OPEN_MIN_ALPHA,
            to_alpha: 1.0,
            transition: t,
            opening: true,
            on_complete: |_: Retained<NSWindow>| presentation::request_root_repaint(),
        });
    });
    // SAFETY: Enqueues the transition start on the AppKit main queue right after Frame 1 paints.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&launch);
    }
    Some(win_num)
}

#[must_use]
pub(crate) fn is_dismissing(number: isize) -> bool {
    ACTIVE_FADES.with(|fades| {
        fades
            .borrow()
            .get(&number)
            .is_some_and(|fade| !fade.opening)
    })
}

/// Retain the drawable until the last tick. Letting winit drop the viewport
/// earlier would close its `NSWindow` before the display link can finish.
pub(crate) fn dismiss_named_animated(title: &str, presented: Option<isize>) -> Option<isize> {
    let window = titled(title)?;
    let number = window.windowNumber();
    if presented != Some(number) {
        return None;
    }
    cancel_window(number);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    let from_alpha = window.alphaValue();
    let transition = current_transition(false).filter(|_| {
        window.isVisible()
            && !window.isMiniaturized()
            && !is_hidden()
            && from_alpha > OPEN_MIN_ALPHA
    });
    let Some(transition) = transition else {
        window.orderOut(None);
        return None;
    };
    start_window_alpha(AlphaSpec {
        window,
        root_epoch: None,
        from_alpha,
        to_alpha: 0.,
        transition,
        opening: false,
        on_complete: |window: Retained<NSWindow>| {
            window.orderOut(None);
            presentation::request_root_repaint();
        },
    });
    Some(number)
}

/// Cancel any in-flight open transition on a named auxiliary window and restore macOS's native
/// `NSWindowAnimationBehavior::Default` so `AppKit` owns the close transition without conflict.
pub(crate) fn prepare_named_close(title: &str) {
    let Some(window) = titled(title) else {
        return;
    };
    let win_num = window.windowNumber();
    cancel_window(win_num);
    reset_window_visuals(&window);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_and_close_alpha_curves_guarantee_monotonic_completion() {
        let look = Look::default();
        let open = window_transition(look, true).expect("open transition");
        let (a0, done0) = open.sample_alpha(OPEN_MIN_ALPHA, 1.0, 0.0);
        assert!(!done0 && (a0 - OPEN_MIN_ALPHA).abs() < 1e-6 && a0 > 0.0);
        let (amid, done_mid) = open.sample_alpha(OPEN_MIN_ALPHA, 1.0, open.duration_secs * 0.5);
        assert!(!done_mid && amid > OPEN_MIN_ALPHA && amid < 1.0);
        let (a1, done1) = open.sample_alpha(OPEN_MIN_ALPHA, 1.0, open.duration_secs);
        assert!(done1 && (a1 - 1.0).abs() < 1e-9);
        let (a_over, done_over) = open.sample_alpha(OPEN_MIN_ALPHA, 1.0, open.duration_secs * 5.0);
        assert!(done_over && (a_over - 1.0).abs() < 1e-9);

        let close = window_transition(look, false).expect("close transition");
        let (c0, c_done0) = close.sample_alpha(0.6, 0.0, 0.0);
        assert!(!c_done0 && (c0 - 0.6).abs() < 1e-6);
        let (c1, c_done1) = close.sample_alpha(0.6, 0.0, close.duration_secs);
        assert!(c_done1 && c1.abs() < 1e-9);
    }

    #[test]
    fn cancelled_launch_cannot_reopen_or_consume_a_reused_window() {
        let number = -999_001;
        let enqueue = || {
            let ticket = next_ticket();
            PENDING_PRESENTS.with(|m| m.borrow_mut().insert(number, ticket));
            ticket
        };
        let first = enqueue();
        assert!(is_window_presenting(number));
        cancel_window(number);
        assert!(!is_window_presenting(number));
        assert!(!take_present(number, first));
        let second = enqueue();
        assert!(!take_present(number, first));
        assert!(take_present(number, second));
        assert!(!take_present(number, second));
        assert!(!is_window_presenting(number));
    }
}
