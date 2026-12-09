//! macOS system clock, timezone, and wake notifications for relative-time query invalidation.

use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};
use std::{
    ptr::NonNull,
    sync::{Arc, Once},
};

/// Install process-wide macOS observers for wall-clock jumps, timezone/DST transitions,
/// and system wake events, invoking `on_change` whenever relative date windows must be
/// re-evaluated.
pub fn observe_time_changes(on_change: impl Fn() + Send + Sync + 'static) {
    static INSTALL: Once = Once::new();
    let callback: Arc<dyn Fn() + Send + Sync> = Arc::new(on_change);
    INSTALL.call_once(move || {
        let default_center = NSNotificationCenter::defaultCenter();
        for name in [
            "NSSystemClockDidChangeNotification",
            "NSSystemTimeZoneDidChangeNotification",
        ] {
            let cb = Arc::clone(&callback);
            let block = RcBlock::new(move |_note: NonNull<NSNotification>| cb());
            let ns_name = NSString::from_str(name);
            // SAFETY: `NSNotificationCenter` retains the observer token for the process lifetime
            // when leaked via `mem::forget`; `block` captures only a thread-safe `Arc`.
            let observer = unsafe {
                default_center.addObserverForName_object_queue_usingBlock(
                    Some(&ns_name),
                    None,
                    None,
                    &block,
                )
            };
            std::mem::forget(observer);
        }

        let ws_center = NSWorkspace::sharedWorkspace().notificationCenter();
        let cb = Arc::clone(&callback);
        let wake_block = RcBlock::new(move |_note: NonNull<NSNotification>| cb());
        let wake_name = NSString::from_str("NSWorkspaceDidWakeNotification");
        // SAFETY: `NSWorkspace` notification center observer stays registered for the process
        // lifetime and invokes a thread-safe callback on wake.
        let wake_observer = unsafe {
            ws_center.addObserverForName_object_queue_usingBlock(
                Some(&wake_name),
                None,
                None,
                &wake_block,
            )
        };
        std::mem::forget(wake_observer);
    });
}
