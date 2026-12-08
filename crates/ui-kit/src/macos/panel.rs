//! Non-blocking native macOS `NSOpenPanel` and `NSSavePanel` bridges.
//!
//! Every panel is presented via `NSOperationQueue::mainQueue()` + `beginWithCompletionHandler:`
//! rather than synchronous `runModal`, so `AppKit` never spins a nested event loop while
//! `winit::EventHandler::handle_event` is borrowed.

use block2::RcBlock;
use objc2::{
    MainThreadMarker, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{NSArray, NSOperationQueue, NSString};
use std::{cell::Cell, path::PathBuf};

#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {}

fn enqueue_main(task: impl FnOnce(MainThreadMarker) + 'static) -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    let slot = Cell::new(Some(task));
    let block = RcBlock::new(move || {
        if let Some(mtm) = MainThreadMarker::new()
            && let Some(run) = slot.take()
        {
            run(mtm);
        }
    });
    // SAFETY: Enqueueing a main-thread `RcBlock` on `NSOperationQueue::mainQueue()` retains the
    // block until it executes at top level on the AppKit main run loop.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
    true
}

fn apply_allowed_extensions(panel: &NSSavePanel, extensions: &[String]) {
    if extensions.is_empty() {
        return;
    }
    let Some(ut_cls) = AnyClass::get(c"UTType") else {
        return;
    };
    let mut types: Vec<Retained<AnyObject>> = Vec::with_capacity(extensions.len());
    for ext in extensions {
        let trimmed = ext.trim().trim_start_matches('.');
        if trimmed.is_empty() {
            continue;
        }
        let ns_ext = NSString::from_str(trimmed);
        // SAFETY: `+[UTType typeWithFilenameExtension:]` is a standard macOS 11+ class method
        // returning an autoreleased nullable `UTType*`; `Retained::retain` takes ownership cleanly.
        let ut: Option<Retained<AnyObject>> =
            unsafe { msg_send![ut_cls, typeWithFilenameExtension: &*ns_ext] };
        if let Some(ut) = ut {
            types.push(ut);
        }
    }
    if types.is_empty() {
        return;
    }
    let arr = NSArray::from_retained_slice(&types);
    // SAFETY: `setAllowedContentTypes:` accepts `NSArray<UTType*>*` on macOS 11+ `NSSavePanel`
    // and its subclass `NSOpenPanel`.
    unsafe {
        let _: () = msg_send![panel, setAllowedContentTypes: &*arr];
    }
}

/// Open a native macOS directory picker without blocking the render frame.
/// Invokes `on_done` on the main thread with the chosen directory paths (empty if cancelled).
pub fn pick_directories(title: &str, on_done: impl FnOnce(Vec<PathBuf>) + 'static) -> bool {
    let title = title.to_owned();
    enqueue_main(move |mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(true);
        panel.setCanCreateDirectories(false);
        if !title.is_empty() {
            panel.setTitle(Some(&NSString::from_str(&title)));
        }
        let panel_ref = panel.clone();
        let callback = Cell::new(Some(on_done));
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let mut paths = Vec::new();
            if response == NSModalResponseOK {
                for url in panel_ref.URLs() {
                    if let Some(p) = url.path() {
                        paths.push(PathBuf::from(p.to_string()));
                    }
                }
            }
            if let Some(done) = callback.take() {
                done(paths);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    })
}

/// Open a native macOS single-directory picker without blocking the render frame.
pub fn pick_directory(title: &str, on_done: impl FnOnce(Option<PathBuf>) + 'static) -> bool {
    let title = title.to_owned();
    enqueue_main(move |mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(false);
        panel.setCanCreateDirectories(false);
        if !title.is_empty() {
            panel.setTitle(Some(&NSString::from_str(&title)));
        }
        let panel_ref = panel.clone();
        let callback = Cell::new(Some(on_done));
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let chosen = (response == NSModalResponseOK)
                .then(|| panel_ref.URL().and_then(|u| u.path()))
                .flatten()
                .map(|p| PathBuf::from(p.to_string()));
            if let Some(done) = callback.take() {
                done(chosen);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    })
}

/// Open a native macOS single-file picker without blocking the render frame.
pub fn pick_file(
    title: &str,
    allowed_extensions: &[&str],
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) -> bool {
    let title = title.to_owned();
    let exts: Vec<String> = allowed_extensions.iter().map(|s| (*s).to_owned()).collect();
    enqueue_main(move |mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if !title.is_empty() {
            panel.setTitle(Some(&NSString::from_str(&title)));
        }
        apply_allowed_extensions(&panel, &exts);
        let panel_ref = panel.clone();
        let callback = Cell::new(Some(on_done));
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let chosen = (response == NSModalResponseOK)
                .then(|| panel_ref.URL().and_then(|u| u.path()))
                .flatten()
                .map(|p| PathBuf::from(p.to_string()));
            if let Some(done) = callback.take() {
                done(chosen);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    })
}

/// Open a native macOS save dialog without blocking the render frame.
pub fn save_file(
    title: &str,
    default_name: &str,
    allowed_extensions: &[&str],
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) -> bool {
    let title = title.to_owned();
    let default_name = default_name.to_owned();
    let exts: Vec<String> = allowed_extensions.iter().map(|s| (*s).to_owned()).collect();
    enqueue_main(move |mtm| {
        let panel = NSSavePanel::savePanel(mtm);
        panel.setCanCreateDirectories(true);
        if !title.is_empty() {
            panel.setTitle(Some(&NSString::from_str(&title)));
        }
        if !default_name.is_empty() {
            panel.setNameFieldStringValue(&NSString::from_str(&default_name));
        }
        apply_allowed_extensions(&panel, &exts);
        let panel_ref = panel.clone();
        let callback = Cell::new(Some(on_done));
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let chosen = (response == NSModalResponseOK)
                .then(|| panel_ref.URL().and_then(|u| u.path()))
                .flatten()
                .map(|p| PathBuf::from(p.to_string()));
            if let Some(done) = callback.take() {
                done(chosen);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    })
}
