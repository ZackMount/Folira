//! Serialized, cooldown-protected macOS Dock activation-policy scheduler.
//!
//! On macOS 14+, `Dock.app` removes and inserts process tiles asynchronously over ~350–500 ms.
//! Toggling `NSApplication::setActivationPolicy` (`Regular` <-> `Accessory`) faster than `Dock.app`
//! finishes animating out the previous tile leaves orphaned ghost icons with running dots lined up
//! in the Dock. Every policy change in Folira therefore flows through [`request_policy`], which:
//! 1. Debounces `Regular -> Accessory` on window close ([`CLOSE_DOCK_HIDE_DELAY`]) so rapid
//!    close/reopen bursts cancel before ever touching `LaunchServices` / `Dock.app`.
//! 2. Enforces a strict minimum cooldown ([`MIN_POLICY_COOLDOWN`]) between any two real OS
//!    `setActivationPolicy` transitions in either direction (while window presentation/focus
//!    still happens immediately at 0 ms).
//! 3. Avoids redundant `setApplicationIconImage` calls inside packaged `.app` bundles where macOS
//!    renders `CFBundleIconFile` natively.
use super::{
    activate_immediately, app, confirm_focus_after_policy_promotion, is_hidden,
    suppress_auto_reopen_for_turn, symbols,
};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSTimer;
use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Delay before collapsing `Regular -> Accessory` after closing the last window.
pub(super) const CLOSE_DOCK_HIDE_DELAY: Duration = Duration::from_millis(450);

/// Delay before promoting `Accessory -> Regular` after summoning the window so `LaunchServices`
/// never contends with first-press hotkey activation or the 120 Hz entrance animation.
pub(super) const REOPEN_DOCK_SHOW_DELAY: Duration = Duration::from_millis(220);

/// Hard minimum interval between any two OS `NSApplication::setActivationPolicy` calls.
pub(super) const MIN_POLICY_COOLDOWN: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PolicyTiming {
    /// Apply as soon as [`MIN_POLICY_COOLDOWN`] permits (explicit Preferences toggles).
    Immediate,
    /// Defer `Regular -> Accessory` on close and `Accessory -> Regular` on reopen so window
    /// transitions never race `LaunchServices` and rapid open/close bursts cancel cleanly.
    Debounced,
}

static SHOW_IN_DOCK: AtomicBool = AtomicBool::new(true);
static HIDE_DOCK_ON_CLOSE: AtomicBool = AtomicBool::new(false);
static DOCK_ICON: OnceLock<Vec<u8>> = OnceLock::new();
static DEV_ICON_APPLIED: AtomicBool = AtomicBool::new(false);

#[must_use]
pub const fn dock_visible_for(show_in_dock: bool, hide_on_close: bool, hidden: bool) -> bool {
    show_in_dock && !(hidden && hide_on_close)
}

pub(super) fn desired_dock_visible(hidden: bool) -> bool {
    dock_visible_for(
        SHOW_IN_DOCK.load(Ordering::Acquire),
        HIDE_DOCK_ON_CLOSE.load(Ordering::Acquire),
        hidden,
    )
}

/// Configure Dock icon presence (`show_in_dock`) and whether closing the window collapses the
/// app into menu-bar-only `Accessory` mode (`hide_on_close`, Clash-style).
pub fn set_dock_policy(show_in_dock: bool, hide_on_close: bool, icon_png: &[u8]) {
    SHOW_IN_DOCK.store(show_in_dock, Ordering::Release);
    HIDE_DOCK_ON_CLOSE.store(hide_on_close, Ordering::Release);
    let _ = DOCK_ICON.set(icon_png.to_vec());
    let app = app();
    request_policy(
        &app,
        desired_dock_visible(is_hidden()),
        PolicyTiming::Immediate,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanAction {
    /// OS already matches desired policy; cancel any pending transition timer.
    Cancel,
    /// Existing pending timer already targets the exact same deadline.
    KeepTimer,
    /// Perform the OS policy transition immediately and cancel any pending timer.
    ApplyNow(bool),
    /// Arm (or reschedule) a one-shot timer to re-evaluate after `Duration`.
    Schedule(Duration),
}

#[derive(Default)]
struct DockScheduler {
    desired: Option<bool>,
    pending_at: Option<Instant>,
    last_switch: Option<Instant>,
}

impl DockScheduler {
    fn plan(
        &mut self,
        now: Instant,
        os_is_regular: bool,
        desired_show: bool,
        timing: PolicyTiming,
    ) -> PlanAction {
        self.desired = Some(desired_show);
        if desired_show == os_is_regular {
            self.pending_at = None;
            return PlanAction::Cancel;
        }
        let cooldown_at = self
            .last_switch
            .map_or(now, |last| last + MIN_POLICY_COOLDOWN);
        let debounce_at = match timing {
            PolicyTiming::Immediate => now,
            PolicyTiming::Debounced if desired_show => now + REOPEN_DOCK_SHOW_DELAY,
            PolicyTiming::Debounced => now + CLOSE_DOCK_HIDE_DELAY,
        };
        let mut target_at = cooldown_at.max(debounce_at);
        if let Some(existing) = self.pending_at {
            // Preserve an earlier already-scheduled deadline when duplicate close notifications
            // arrive (e.g. `dismiss_animated` + `NSApplicationDidHideNotification`), while still
            // letting an immediate non-debounced request pull it forward up to `cooldown_at`.
            target_at = target_at.min(existing).max(cooldown_at);
        }
        if target_at <= now {
            self.pending_at = None;
            self.last_switch = Some(now);
            return PlanAction::ApplyNow(desired_show);
        }
        if self.pending_at == Some(target_at) {
            return PlanAction::KeepTimer;
        }
        self.pending_at = Some(target_at);
        PlanAction::Schedule(target_at.saturating_duration_since(now))
    }

    fn fire(&mut self, now: Instant, os_is_regular: bool) -> PlanAction {
        let Some(desired_show) = self.desired else {
            self.pending_at = None;
            return PlanAction::Cancel;
        };
        if desired_show == os_is_regular {
            self.pending_at = None;
            return PlanAction::Cancel;
        }
        let cooldown_at = self
            .last_switch
            .map_or(now, |last| last + MIN_POLICY_COOLDOWN);
        if now < cooldown_at {
            self.pending_at = Some(cooldown_at);
            return PlanAction::Schedule(cooldown_at.saturating_duration_since(now));
        }
        self.pending_at = None;
        self.last_switch = Some(now);
        PlanAction::ApplyNow(desired_show)
    }
}

thread_local! {
    static SCHEDULER: RefCell<DockScheduler> = RefCell::new(DockScheduler::default());
    static PENDING_TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

fn ensure_dev_dock_icon() {
    if !symbols::is_app_bundle()
        && let Some(bytes) = DOCK_ICON.get()
        && !DEV_ICON_APPLIED.swap(true, Ordering::AcqRel)
    {
        symbols::set_dock_icon_bytes(bytes);
    }
}

fn cancel_timer() {
    // Drop the `RefCell` borrow before invoking `NSTimer::invalidate` so re-entrant AppKit
    // callbacks can never borrow `PENDING_TIMER` mutably twice.
    let existing = PENDING_TIMER.with(|slot| slot.borrow_mut().take());
    if let Some(timer) = existing {
        timer.invalidate();
    }
}

fn schedule_timer(delay: Duration) {
    cancel_timer();
    let secs = delay.as_secs_f64().max(0.01);
    let block = RcBlock::new(|_timer: NonNull<NSTimer>| {
        on_timer_fired();
    });
    // SAFETY: `block` captures no non-`Send` state and runs on the AppKit main run loop in
    // `NSDefaultRunLoopMode`; we retain the timer in `PENDING_TIMER` so we can invalidate it
    // cleanly if superseded.
    let timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(secs, false, &block) };
    PENDING_TIMER.with(|slot| {
        *slot.borrow_mut() = Some(timer);
    });
}

fn apply_os_policy(app: &NSApplication, show: bool) {
    let policy = if show {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    let was_active = app.isActive();
    let hidden = is_hidden();
    if app.activationPolicy() == policy {
        if show {
            ensure_dev_dock_icon();
        }
        return;
    }
    if show {
        suppress_auto_reopen_for_turn();
        app.setActivationPolicy(policy);
        if !symbols::is_app_bundle()
            && let Some(bytes) = DOCK_ICON.get()
        {
            DEV_ICON_APPLIED.store(true, Ordering::Release);
            symbols::set_dock_icon_bytes(bytes);
        }
        confirm_focus_after_policy_promotion(was_active);
    } else {
        if hidden {
            // Suppress any spurious `DidUnhide` / `DidBecomeActive` AppKit notification while
            // collapsing a hidden app to `Accessory` so `presentation.rs` never bounces it back.
            suppress_auto_reopen_for_turn();
        }
        app.setActivationPolicy(policy);
        if !hidden && was_active {
            // When the user unchecks "Show in Dock" inside Preferences, keep open windows focused.
            activate_immediately(app);
        }
    }
}

fn on_timer_fired() {
    drop(PENDING_TIMER.with(|slot| slot.borrow_mut().take()));
    let app = app();
    let os_is_regular = app.activationPolicy() == NSApplicationActivationPolicy::Regular;
    let action = SCHEDULER.with(|s| s.borrow_mut().fire(Instant::now(), os_is_regular));
    match action {
        PlanAction::Cancel | PlanAction::KeepTimer => {}
        PlanAction::ApplyNow(target) => apply_os_policy(&app, target),
        PlanAction::Schedule(delay) => schedule_timer(delay),
    }
}

/// Request a Dock activation-policy state (`show == true` -> `Regular`, `false` -> `Accessory`).
pub(super) fn request_policy(app: &NSApplication, show: bool, timing: PolicyTiming) {
    let os_is_regular = app.activationPolicy() == NSApplicationActivationPolicy::Regular;
    let action = SCHEDULER.with(|s| {
        s.borrow_mut()
            .plan(Instant::now(), os_is_regular, show, timing)
    });
    match action {
        PlanAction::Cancel => {
            cancel_timer();
            if show {
                ensure_dev_dock_icon();
            }
        }
        PlanAction::KeepTimer => {}
        PlanAction::ApplyNow(target) => {
            cancel_timer();
            apply_os_policy(app, target);
        }
        PlanAction::Schedule(delay) => schedule_timer(delay),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_close_reopen_burst_never_switches_os_policy() {
        let mut sched = DockScheduler::default();
        let t0 = Instant::now();
        // Simulate 15 fast Cmd+W / Option+Space cycles within 1.5 seconds.
        for cycle in 0..15_u64 {
            let close_at = t0 + Duration::from_millis(cycle * 100);
            assert_eq!(
                sched.plan(close_at, true, false, PolicyTiming::Debounced),
                PlanAction::Schedule(CLOSE_DOCK_HIDE_DELAY)
            );
            // Duplicate close notification 5 ms later keeps existing timer without extending it.
            assert_eq!(
                sched.plan(
                    close_at + Duration::from_millis(5),
                    true,
                    false,
                    PolicyTiming::Debounced,
                ),
                PlanAction::KeepTimer
            );
            let reopen_at = close_at + Duration::from_millis(50);
            assert_eq!(
                sched.plan(reopen_at, true, true, PolicyTiming::Debounced),
                PlanAction::Cancel
            );
        }
        assert_eq!(sched.last_switch, None);
    }

    #[test]
    fn reopen_after_accessory_defers_regular_past_entrance_and_respects_cooldown() {
        let mut sched = DockScheduler::default();
        let t0 = Instant::now();
        // Close window -> debounced hide scheduled at +450 ms.
        assert_eq!(
            sched.plan(t0, true, false, PolicyTiming::Debounced),
            PlanAction::Schedule(CLOSE_DOCK_HIDE_DELAY)
        );
        // Timer fires at +450 ms -> switches OS to Accessory.
        let t_hide = t0 + CLOSE_DOCK_HIDE_DELAY;
        assert_eq!(sched.fire(t_hide, true), PlanAction::ApplyNow(false));
        assert_eq!(sched.last_switch, Some(t_hide));

        // User reopens 120 ms later -> OS is Accessory; Regular waits remaining 680 ms cooldown.
        let t_reopen = t_hide + Duration::from_millis(120);
        let expected_wait = MIN_POLICY_COOLDOWN.saturating_sub(Duration::from_millis(120));
        assert_eq!(
            sched.plan(t_reopen, false, true, PolicyTiming::Debounced),
            PlanAction::Schedule(expected_wait)
        );
        // Reopening long after cooldown still defers by `REOPEN_DOCK_SHOW_DELAY` so the window
        // activates and finishes its entrance animation before `LaunchServices` switches policy.
        let mut idle_sched = DockScheduler::default();
        assert_eq!(
            idle_sched.plan(t0, false, true, PolicyTiming::Debounced),
            PlanAction::Schedule(REOPEN_DOCK_SHOW_DELAY)
        );
        // Quick summon-then-dismiss inside `REOPEN_DOCK_SHOW_DELAY` cancels without touching Dock.
        assert_eq!(
            idle_sched.plan(
                t0 + Duration::from_millis(80),
                false,
                false,
                PolicyTiming::Debounced,
            ),
            PlanAction::Cancel
        );
        // Early timer firing (10 ms early due to OS coalescing) reschedules the remaining 10 ms.
        let t_early = t_hide + MIN_POLICY_COOLDOWN.saturating_sub(Duration::from_millis(10));
        assert_eq!(
            sched.fire(t_early, false),
            PlanAction::Schedule(Duration::from_millis(10))
        );
        // Once full cooldown elapses, Regular applies cleanly.
        let t_ready = t_hide + MIN_POLICY_COOLDOWN;
        assert_eq!(sched.fire(t_ready, false), PlanAction::ApplyNow(true));
        assert_eq!(sched.last_switch, Some(t_ready));
    }

    #[test]
    fn closing_again_during_reopen_cooldown_cancels_regular_promotion() {
        let mut sched = DockScheduler::default();
        let t0 = Instant::now();
        assert_eq!(
            sched.plan(t0, true, false, PolicyTiming::Immediate),
            PlanAction::ApplyNow(false)
        );
        let t1 = t0 + Duration::from_millis(200);
        assert_eq!(
            sched.plan(t1, false, true, PolicyTiming::Debounced),
            PlanAction::Schedule(Duration::from_millis(600))
        );
        // User closes again before the 800 ms cooldown finishes -> matches OS Accessory, cancels!
        let t2 = t0 + Duration::from_millis(350);
        assert_eq!(
            sched.plan(t2, false, false, PolicyTiming::Debounced),
            PlanAction::Cancel
        );
        assert_eq!(
            sched.fire(t0 + MIN_POLICY_COOLDOWN, false),
            PlanAction::Cancel
        );
    }

    #[test]
    fn preferences_toggle_pulls_pending_close_hide_forward_respecting_cooldown() {
        let mut sched = DockScheduler::default();
        let t0 = Instant::now();
        // Debounced close hide pending for +450 ms.
        assert_eq!(
            sched.plan(t0, true, false, PolicyTiming::Debounced),
            PlanAction::Schedule(CLOSE_DOCK_HIDE_DELAY)
        );
        // Explicit Preferences toggle (`Immediate`) applies immediately when no cooldown active.
        let t1 = t0 + Duration::from_millis(50);
        assert_eq!(
            sched.plan(t1, true, false, PolicyTiming::Immediate),
            PlanAction::ApplyNow(false)
        );
        // Rapid second Preferences click back to Regular is still protected by the 800 ms cooldown.
        let t2 = t1 + Duration::from_millis(50);
        assert_eq!(
            sched.plan(t2, false, true, PolicyTiming::Immediate),
            PlanAction::Schedule(Duration::from_millis(750))
        );
    }
}
