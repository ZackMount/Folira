//! Native windows follow the refresh clock of the display they occupy.
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained, sel,
};
use objc2_app_kit::{NSScreen, NSWindow};
use objc2_core_foundation::{CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_foundation::{
    NSDefaultRunLoopMode, NSObject, NSQualityOfService, NSRunLoop, NSString, NSThread,
};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAFrameRateRange};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

struct Source {
    window: Retained<NSWindow>,
    active: RefCell<Option<Subscription>>,
    tick: Box<dyn Fn(f64) -> bool>,
}

struct Subscription(Arc<Signal>);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Release);
    }
}

// Only timestamps cross threads. A late main loop consumes the latest sample
// once, never a backlog of stale frames.
#[derive(Default)]
struct PendingFrame(AtomicU64);

impl PendingFrame {
    // Display-link timestamps use the monotonic host clock. Zero denotes an
    // empty slot. Publishing and claiming the dispatch are a single operation.
    fn offer(&self, time: f64) -> bool {
        self.0.swap(time.to_bits(), Ordering::AcqRel) == 0
    }

    fn take(&self) -> f64 {
        f64::from_bits(self.0.swap(0, Ordering::AcqRel))
    }
}

struct Signal {
    owner: MainThreadBound<Weak<Source>>,
    cancelled: AtomicBool,
    frame: PendingFrame,
}

impl Signal {
    fn pulse(self: &Arc<Self>, time: f64) {
        if time <= 0. || !self.frame.offer(time) {
            return;
        }
        let next = self.clone();
        DispatchQueue::main().exec_async(move || {
            let time = next.frame.take();
            if next.cancelled.load(Ordering::Acquire) {
                return;
            }
            let mtm = MainThreadMarker::new().expect("main queue");
            if let Some(source) = next.owner.get(mtm).upgrade()
                && !(source.tick)(time)
            {
                source.set_paused(true);
            }
        });
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name="FoliraDisplayTarget"]
    #[ivars=Arc<Signal>]
    struct Target;

    impl Target {
        #[unsafe(method(foliraRefresh:))]
        fn refresh(&self, link:&CADisplayLink) {
            let signal = self.ivars();
            if signal.cancelled.load(Ordering::Acquire) {
                // Only stop the display clock, never AppKit's loop.
                if MainThreadMarker::new().is_none() && let Some(worker) = CFRunLoop::current() {
                    worker.stop();
                }
                return;
            }
            signal.pulse(link.targetTimestamp());
        }

        #[unsafe(method(foliraRun:))]
        fn run(&self, link:&CADisplayLink) {
            objc2::rc::autoreleasepool(|_| self.drive(link));
        }
    }
);

impl Target {
    fn drive(&self, link: &CADisplayLink) {
        // The main run loop can pace every screen at the primary display's
        // rate. A dedicated loop runs only for the life of the animation.
        let run_loop = NSRunLoop::currentRunLoop();
        // SAFETY: Both statics identify the same default mode. This thread
        // alone schedules the link and invalidates it before returning.
        let mode = unsafe {
            link.addToRunLoop_forMode(&run_loop, NSDefaultRunLoopMode);
            kCFRunLoopDefaultMode
        };
        let signal = self.ivars();
        while !signal.cancelled.load(Ordering::Acquire) {
            let before = link.timestamp();
            let exit = objc2::rc::autoreleasepool(|_| CFRunLoop::run_in_mode(mode, 0.25, false));
            if exit != CFRunLoopRunResult::TimedOut {
                break;
            }
            // Off-screen windows receive no refresh callbacks. Wake the
            // animation once per silent interval so it can retire its clock.
            if before.to_bits() == link.timestamp().to_bits() {
                signal.pulse(CACurrentMediaTime());
            }
        }
        link.invalidate();
    }
}

fn frame_rates(hz: isize) -> CAFrameRateRange {
    let peak = hz.max(0) as f32;
    CAFrameRateRange::new(peak.min(60.), peak, peak)
}

impl Source {
    fn set_paused(self: &Rc<Self>, paused: bool) {
        if paused {
            self.active.take();
        } else if self.active.borrow().is_none() {
            self.bind();
        }
    }

    fn bind(self: &Rc<Self>) {
        let mtm = self.window.mtm();
        let signal = Arc::new(Signal {
            owner: MainThreadBound::new(Rc::downgrade(self), mtm),
            cancelled: AtomicBool::new(false),
            frame: PendingFrame::default(),
        });
        let object = Target::alloc().set_ivars(signal.clone());
        // SAFETY: The timestamp relay's ivars are initialized before NSObject.init.
        let target: Retained<Target> = unsafe { msg_send![super(object), init] };
        // SAFETY: The selector implements -(void)foliraRefresh:(CADisplayLink*).
        // NSWindow retains the target via the link and tracks display changes.
        let link = unsafe {
            self.window
                .displayLinkWithTarget_selector(&target, sel!(foliraRefresh:))
        };
        // A single animation can cross displays. Let the window negotiate
        // up to the fastest attached screen without restarting its clock.
        if let Some(peak) = NSScreen::screens(mtm)
            .iter()
            .map(|s| s.maximumFramesPerSecond())
            .max()
        {
            link.setPreferredFrameRateRange(frame_rates(peak));
        }
        // SAFETY: NSThread retains its target and the not-yet-scheduled
        // link until foliraRun: returns. The relay has no UI-thread state
        // outside MainThreadBound and communicates solely via atomics.
        let thread = unsafe {
            NSThread::initWithTarget_selector_object(
                NSThread::alloc(),
                &target,
                sel!(foliraRun:),
                Some(&link),
            )
        };
        thread.setName(Some(&NSString::from_str("Folira display clock")));
        thread.setQualityOfService(NSQualityOfService::UserInteractive);
        self.active.replace(Some(Subscription(signal)));
        thread.start();
    }
}

pub(super) struct Clock(Rc<Source>);

impl Clock {
    pub fn new(window: &NSWindow, tick: impl Fn(f64) -> bool + 'static) -> Self {
        Self(Rc::new(Source {
            window: window.retain(),
            active: RefCell::new(None),
            tick: Box::new(tick),
        }))
    }

    pub fn set_paused(&self, paused: bool) {
        self.0.set_paused(paused);
    }

    pub fn paused(&self) -> bool {
        self.0.active.borrow().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_main_loop_takes_only_the_newest_frame_and_rearms_once() {
        let frame = PendingFrame::default();
        for i in 1..=10_000 {
            assert_eq!(frame.offer(f64::from(i)), i == 1);
        }
        assert_eq!(frame.take().to_bits(), 10_000_f64.to_bits());
        assert!(frame.offer(10_001.5));
        assert_eq!(frame.take().to_bits(), 10_001.5_f64.to_bits());
    }

    #[test]
    fn follows_the_reported_display_rate_including_slow_and_high_refresh_screens() {
        for hz in [0, 24, 60, 120, 144, 160, 240, 300, 360] {
            let range = frame_rates(hz);
            assert_eq!(range.maximum.to_bits(), (hz as f32).to_bits());
            assert_eq!(range.preferred.to_bits(), range.maximum.to_bits());
            assert!(range.minimum <= range.maximum);
        }
    }
}
