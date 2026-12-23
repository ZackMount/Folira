//! `AppKit` owns window presentation. Only an explicitly fading auxiliary
//! window holds its last contents while it closes.
use super::{configure_window_spaces, display::Clock, is_hidden, presentation, titled};
use crate::{
    motion::{WindowDismissal, window_dismissal},
    tokens::Look,
};
use block2::RcBlock;
use objc2::{
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSWindow, NSWindowAnimationBehavior};
use objc2_foundation::{
    NSActivityOptions, NSProcessInfo, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer,
};
use objc2_quartz_core::CACurrentMediaTime;
use rustc_hash::FxHashMap;
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);
static WINDOW_TRANSITIONS: AtomicBool = AtomicBool::new(true);
static MOTION_SPEED_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

/// Keep the close deadline responsive even after focus switches to another app.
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
}

// A stale display callback must not dismiss a window that reused the number.
fn next_ticket() -> u64 {
    NEXT_TICKET.with(|n| {
        let next = n.get().wrapping_add(1);
        n.set(next);
        next
    })
}

pub(crate) fn set_window_motion(l: Look) {
    REDUCE_MOTION.store(l.reduce_motion, Ordering::Release);
    WINDOW_TRANSITIONS.store(l.motion.overlays.windows, Ordering::Release);
    MOTION_SPEED_BITS.store(l.motion_speed.to_bits(), Ordering::Release);
}

fn closing_motion() -> Option<WindowDismissal> {
    let mut look = Look {
        reduce_motion: REDUCE_MOTION.load(Ordering::Acquire),
        motion_speed: f32::from_bits(MOTION_SPEED_BITS.load(Ordering::Acquire)),
        ..Look::default()
    };
    look.motion.overlays.windows = WINDOW_TRANSITIONS.load(Ordering::Acquire);
    window_dismissal(look)
}

pub(super) fn cancel_window(number: isize) {
    // Release the map borrow before timer invalidation can re-enter AppKit.
    let fade = ACTIVE_FADES.with(|m| m.borrow_mut().remove(&number));
    drop(fade);
}

fn restore(window: &NSWindow) {
    window.setAlphaValue(1.);
    window.setAnimationBehavior(NSWindowAnimationBehavior::Default);
}

pub(super) fn dismiss_native(windows: &[Retained<NSWindow>]) {
    for window in windows {
        cancel_window(window.windowNumber());
        restore(window);
        window.orderOut(None);
    }
}

pub(crate) fn present_named(title: &str, last: Option<isize>) -> Option<isize> {
    let window = titled(title)?;
    let number = window.windowNumber();
    if last != Some(number) {
        configure_window_spaces(&window);
        // A fast reopen can reuse the window in the middle of its close.
        if is_dismissing(number) {
            cancel_window(number);
            restore(&window);
        }
    }
    Some(number)
}

pub(crate) fn is_dismissing(number: isize) -> bool {
    ACTIVE_FADES.with(|m| m.borrow().contains_key(&number))
}

pub(crate) fn prepare_named_close(title: &str) {
    if let Some(window) = titled(title) {
        cancel_window(window.windowNumber());
        restore(&window);
    }
}

pub(crate) fn dismiss_named_animated(title: &str, presented: Option<isize>) -> Option<isize> {
    let window = titled(title)?;
    let number = window.windowNumber();
    if presented != Some(number) {
        return None;
    }
    cancel_window(number);
    let Some(transition) =
        closing_motion().filter(|_| window.isVisible() && !window.isMiniaturized() && !is_hidden())
    else {
        window.orderOut(None);
        return None;
    };
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    start_dismissal(&window, transition);
    Some(number)
}

fn start_dismissal(window: &Retained<NSWindow>, transition: WindowDismissal) {
    let win_num = window.windowNumber();
    let epoch = next_ticket();
    let latency = LatencyGuard::begin();
    let start = CACurrentMediaTime();
    let from_alpha = window.alphaValue();
    let target = window.clone();
    let draw = Rc::new(move |elapsed: f64| {
        let (alpha, done) = transition.sample_alpha(from_alpha, elapsed);
        let owned =
            || ACTIVE_FADES.with(|m| m.borrow().get(&win_num).is_some_and(|f| f.epoch == epoch));
        if !owned() {
            return;
        }
        target.setAlphaValue(alpha);
        if done && owned() {
            let _keep = ACTIVE_FADES.with(|m| m.borrow_mut().remove(&win_num));
            target.orderOut(None);
            restore(&target);
            presentation::request_root_repaint();
        }
    });
    let refresh = draw.clone();
    let clock = Clock::new(window, move |next| {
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
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dismissal_lands_on_zero_and_the_next_window_never_inherits_its_ticket() {
        let t = window_dismissal(Look::default()).unwrap();
        assert_eq!(t.sample_alpha(0.6, 0.), (0.6, false));
        let (mid, done) = t.sample_alpha(0.6, t.duration_secs * 0.5);
        assert!(!done && (0. ..0.6).contains(&mid));
        assert_eq!(t.sample_alpha(0.6, t.duration_secs), (0., true));
        assert_ne!(next_ticket(), next_ticket());
    }
}
