//! Reliable, non-blocking macOS window fade + scale transitions.
//!
//! Opacity is stepped on a monotonic-clock 120 Hz `NSTimer` registered in `NSRunLoopCommonModes`
//! (zero egui/Metal redraws, immune to `AppKit` `_NSWindowAnimator` mode stalls and guaranteed to
//! reach `1.0` / `0.0`), while subtle scale uses [`scale`]'s Core Animation helpers without
//! mutating private `NSThemeFrame.wantsLayer`.
mod scale;

use super::{
    OPEN_EPOCH, activate_immediately, configure_instant_window, is_hidden, presentation, titled,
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
use objc2_app_kit::{NSApplication, NSWindow};
use objc2_foundation::{
    NSActivityOptions, NSOperationQueue, NSProcessInfo, NSRunLoop, NSRunLoopCommonModes, NSString,
    NSTimer,
};
use rustc_hash::FxHashMap;
use scale::{clear_scale_animation, start_scale_in, start_scale_out};
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

/// Opening windows start slightly above `0.0` (`< 3/255` alpha, visually invisible) so macOS
/// `WindowServer` never treats a newly-created `CAMetalLayer` window as occluded and never
/// stalls `nextDrawable()` when `allowsNextDrawableTimeout == false`.
const OPEN_MIN_ALPHA: f64 = 0.01;
const TIMER_INTERVAL_SECS: f64 = 1.0 / 120.0;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);
static WINDOW_TRANSITIONS: AtomicBool = AtomicBool::new(true);
static MOTION_SPEED_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static ENTER_SCALE_BITS: AtomicU32 = AtomicU32::new(0.95_f32.to_bits());

/// Scoped macOS App Nap suppression held strictly during active window open/close transitions so
/// backgrounded summons never suffer `NSTimer` throttling, while idle power stays untouched.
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

struct ActiveTimer {
    timer: Retained<NSTimer>,
    _latency: LatencyGuard,
    epoch: u64,
    opening: bool,
}

thread_local! {
    static ACTIVE_TIMERS: RefCell<FxHashMap<isize, ActiveTimer>> =
        RefCell::new(FxHashMap::default());
    static PENDING_PRESENTS: RefCell<FxHashMap<isize, u64>> =
        RefCell::new(FxHashMap::default());
    static GROUP_DISMISS_TIMER: RefCell<Option<(u64, Retained<NSTimer>, LatencyGuard)>> =
        const { RefCell::new(None) };
}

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

/// Cancel and invalidate any in-flight open/close transition timer for `window_num`.
pub(super) fn cancel_window(window_num: isize) {
    PENDING_PRESENTS.with(|m| {
        m.borrow_mut().remove(&window_num);
    });
    // Drop the `RefCell` borrow before `NSTimer::invalidate` so AppKit callbacks cannot re-enter.
    let existing = ACTIVE_TIMERS.with(|m| m.borrow_mut().remove(&window_num));
    if let Some(active) = existing {
        active.timer.invalidate();
    }
}

fn cancel_group_dismiss() {
    let existing = GROUP_DISMISS_TIMER.with(|slot| slot.borrow_mut().take());
    if let Some((_, timer, _)) = existing {
        timer.invalidate();
    }
}

fn is_window_presenting(window_num: isize) -> bool {
    PENDING_PRESENTS.with(|m| m.borrow().contains_key(&window_num))
        || ACTIVE_TIMERS.with(|m| m.borrow().get(&window_num).is_some_and(|a| a.opening))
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
}

fn schedule_common_timer(block: &RcBlock<dyn Fn(NonNull<NSTimer>)>) -> Retained<NSTimer> {
    // SAFETY: Runs on the AppKit main run loop in `NSRunLoopCommonModes` with zero coalescing
    // tolerance so window transitions never pause, stutter, or stall behind App Nap.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(TIMER_INTERVAL_SECS, true, block);
        timer.setTolerance(0.0);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

struct AlphaTimerSpec<E, C> {
    window: Retained<NSWindow>,
    epoch: u64,
    from_alpha: f64,
    to_alpha: f64,
    transition: WindowTransition,
    opening: bool,
    abort_if_hidden: bool,
    is_current: E,
    on_complete: C,
}

fn start_window_alpha_timer<E, C>(spec: AlphaTimerSpec<E, C>)
where
    E: Fn() -> bool + 'static,
    C: FnOnce(Retained<NSWindow>) + 'static,
{
    let win_num = spec.window.windowNumber();
    cancel_window(win_num);
    let latency = LatencyGuard::begin();
    let start = Instant::now();
    let window = spec.window;
    let epoch = spec.epoch;
    let from_alpha = spec.from_alpha;
    let to_alpha = spec.to_alpha;
    let transition = spec.transition;
    let opening = spec.opening;
    let abort_if_hidden = spec.abort_if_hidden;
    let is_current = spec.is_current;
    let on_complete = Cell::new(Some(spec.on_complete));

    let block = RcBlock::new(move |timer_ptr: NonNull<NSTimer>| {
        let remove_if_current = || {
            ACTIVE_TIMERS.with(|m| {
                let mut map = m.borrow_mut();
                if map.get(&win_num).is_some_and(|a| a.epoch == epoch) {
                    map.remove(&win_num)
                } else {
                    None
                }
            })
        };
        if !is_current() {
            let _keep = remove_if_current();
            // SAFETY: `timer_ptr` is the live `NSTimer` invoking this block on the main thread.
            unsafe { timer_ptr.as_ref().invalidate() };
            return;
        }
        if opening && !window.isVisible() {
            if abort_if_hidden {
                let _keep = remove_if_current();
                // SAFETY: `timer_ptr` is the live `NSTimer` invoking this block on the main thread.
                unsafe { timer_ptr.as_ref().invalidate() };
                reset_window_visuals(&window);
                return;
            }
            window.orderFrontRegardless();
        }
        let (alpha, done) =
            transition.sample_alpha(from_alpha, to_alpha, start.elapsed().as_secs_f64());
        window.setAlphaValue(alpha);
        if done {
            let _keep = remove_if_current();
            // SAFETY: `timer_ptr` is the live `NSTimer` invoking this block on the main thread.
            unsafe { timer_ptr.as_ref().invalidate() };
            if opening {
                reset_window_visuals(&window);
            }
            if let Some(done_cb) = on_complete.take() {
                done_cb(window.clone());
            }
        }
    });
    let timer = schedule_common_timer(&block);
    ACTIVE_TIMERS.with(|m| {
        m.borrow_mut().insert(
            win_num,
            ActiveTimer {
                timer,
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
    configure_instant_window(window);
    cancel_group_dismiss();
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

    start_window_alpha_timer(AlphaTimerSpec {
        window: window.retain(),
        epoch,
        from_alpha,
        to_alpha: 1.0,
        transition: t,
        opening: true,
        abort_if_hidden: false,
        is_current: move || OPEN_EPOCH.load(Ordering::Acquire) == epoch && !is_hidden(),
        on_complete: |_: Retained<NSWindow>| {},
    });
}

/// Run a non-blocking fade + scale dismiss across `windows`, then order them out and invoke
/// `on_complete` unless a newer `OPEN_EPOCH` interrupted the close.
pub(super) fn dismiss_animated(
    windows: Vec<Retained<NSWindow>>,
    epoch: u64,
    on_complete: impl FnOnce() + 'static,
) {
    cancel_group_dismiss();
    for w in &windows {
        cancel_window(w.windowNumber());
    }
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

    let entries: Vec<(Retained<NSWindow>, f64)> = windows
        .into_iter()
        .map(|w| {
            let alpha = w.alphaValue().clamp(0.0, 1.0);
            start_scale_out(&w, t);
            (w, alpha)
        })
        .collect();
    let latency = LatencyGuard::begin();
    let start = Instant::now();
    let callback = Cell::new(Some(on_complete));
    let block = RcBlock::new(move |timer_ptr: NonNull<NSTimer>| {
        let remove_if_current = || {
            GROUP_DISMISS_TIMER.with(|slot| {
                let mut guard = slot.borrow_mut();
                if guard.as_ref().is_some_and(|(e, _, _)| *e == epoch) {
                    guard.take()
                } else {
                    None
                }
            })
        };
        if OPEN_EPOCH.load(Ordering::Acquire) != epoch {
            let _keep = remove_if_current();
            // SAFETY: `timer_ptr` is the live `NSTimer` invoking this block on the main thread.
            unsafe { timer_ptr.as_ref().invalidate() };
            return;
        }
        let elapsed = start.elapsed().as_secs_f64();
        let mut done = true;
        for (w, from_alpha) in &entries {
            let (alpha, step_done) = t.sample_alpha(*from_alpha, 0.0, elapsed);
            w.setAlphaValue(alpha);
            done &= step_done;
        }
        if done {
            let _keep = remove_if_current();
            // SAFETY: `timer_ptr` is the live `NSTimer` invoking this block on the main thread.
            unsafe { timer_ptr.as_ref().invalidate() };
            for (w, _) in &entries {
                w.orderOut(None);
                reset_window_visuals(w);
            }
            if let Some(cb) = callback.take() {
                cb();
            }
        }
    });
    let timer = schedule_common_timer(&block);
    GROUP_DISMISS_TIMER.with(|slot| {
        *slot.borrow_mut() = Some((epoch, timer, latency));
    });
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
    configure_instant_window(&window);
    let epoch = bump_aux_epoch(win_num);
    cancel_window(win_num);
    let Some(t) = current_transition(true) else {
        reset_window_visuals(&window);
        return Some(win_num);
    };
    let reversing = window.isVisible() && window.alphaValue() < 0.999;
    if reversing {
        let from_alpha = window.alphaValue().clamp(OPEN_MIN_ALPHA, 1.0);
        start_scale_in(&window, t, true);
        start_window_alpha_timer(AlphaTimerSpec {
            window: window.retain(),
            epoch,
            from_alpha,
            to_alpha: 1.0,
            transition: t,
            opening: true,
            abort_if_hidden: true,
            is_current: move || current_aux_epoch(win_num) == epoch,
            on_complete: |_: Retained<NSWindow>| presentation::request_root_repaint(),
        });
        return Some(win_num);
    }

    // Keep newly created auxiliary windows at `OPEN_MIN_ALPHA` (`0.01`, visually invisible yet
    // non-zero so `WindowServer` still vends drawables) until `render_immediate_viewport` finishes
    // painting Frame 1, then start the entrance transition on the next main-queue turn.
    window.setAlphaValue(OPEN_MIN_ALPHA);
    PENDING_PRESENTS.with(|m| {
        m.borrow_mut().insert(win_num, epoch);
    });
    let win = window.retain();
    let launch = RcBlock::new(move || {
        PENDING_PRESENTS.with(|m| {
            let mut map = m.borrow_mut();
            if map.get(&win_num).copied() == Some(epoch) {
                map.remove(&win_num);
            }
        });
        if current_aux_epoch(win_num) != epoch {
            return;
        }
        if !win.isVisible() {
            reset_window_visuals(&win);
            return;
        }
        start_scale_in(&win, t, false);
        start_window_alpha_timer(AlphaTimerSpec {
            window: win.clone(),
            epoch,
            from_alpha: OPEN_MIN_ALPHA,
            to_alpha: 1.0,
            transition: t,
            opening: true,
            abort_if_hidden: true,
            is_current: move || current_aux_epoch(win_num) == epoch,
            on_complete: |_: Retained<NSWindow>| presentation::request_root_repaint(),
        });
    });
    // SAFETY: Enqueues the transition start on the AppKit main queue right after Frame 1 paints.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&launch);
    }
    Some(win_num)
}

/// Fade + scale out an auxiliary window, order it out while invisible so `eframe` destroys it with
/// zero black flash, and run `on_complete` unless reopened mid-flight.
pub(crate) fn dismiss_named_animated(title: &str, on_complete: impl FnOnce() + 'static) {
    let Some(window) = titled(title).filter(|w| w.isVisible()) else {
        on_complete();
        return;
    };
    let win_num = window.windowNumber();
    let epoch = bump_aux_epoch(win_num);
    cancel_window(win_num);
    let from_alpha = window.alphaValue().clamp(0.0, 1.0);
    let Some(t) = (from_alpha > 0.001)
        .then(|| current_transition(false))
        .flatten()
    else {
        window.orderOut(None);
        reset_window_visuals(&window);
        on_complete();
        return;
    };
    start_scale_out(&window, t);
    start_window_alpha_timer(AlphaTimerSpec {
        window,
        epoch,
        from_alpha,
        to_alpha: 0.0,
        transition: t,
        opening: false,
        abort_if_hidden: false,
        is_current: move || current_aux_epoch(win_num) == epoch,
        on_complete: move |w: Retained<NSWindow>| {
            w.orderOut(None);
            reset_window_visuals(&w);
            on_complete();
        },
    });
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
    fn aux_epoch_and_pending_present_tracking_cancel_cleanly() {
        let win = -999_001_isize;
        let e1 = bump_aux_epoch(win);
        let e2 = bump_aux_epoch(win);
        assert_ne!(e1, e2);
        assert_eq!(current_aux_epoch(win), e2);
        PENDING_PRESENTS.with(|m| {
            m.borrow_mut().insert(win, e2);
        });
        assert!(is_window_presenting(win));
        cancel_window(win);
        assert!(!is_window_presenting(win));
    }
}
