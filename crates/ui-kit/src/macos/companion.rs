//! A non-activating `AppKit` panel anchored to a card in a parent window.
mod content;
mod driver;
mod geometry;
mod input;
mod navigation;
mod origin;

use self::{content::Content, geometry::Placement, input::Input, origin::Origin};
use super::{app, titled};
use block2::RcBlock;
use egui::{Context, Rect, ViewportId};
pub use geometry::{Page, Surfaces};
use objc2::{
    MainThreadMarker, MainThreadOnly,
    rc::Retained,
    runtime::{Bool, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSFloatingWindowLevel, NSImage, NSPanel, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowAnimationBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSEdgeInsets, NSNotification, NSPoint, NSRect, NSSize};
use std::{
    path::Path,
    ptr::NonNull,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Back,
    Step(usize),
    Reveal,
    Drop(bool),
}

#[derive(Debug, PartialEq)]
pub enum Observation {
    Visible(Surfaces),
    Paused,
    Closed,
    Unavailable,
}

// AppKit samples the material behind a window independently of the layer
// clipping its children. Only maskImage shapes that material and its shadow.
fn mask(glass: &NSVisualEffectView) {
    const R: f64 = 16.;
    let draw = RcBlock::new(|rect: NSRect| {
        NSColor::blackColor().setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, R, R).fill();
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(
        NSSize::new(R * 2. + 1., R * 2. + 1.),
        false,
        &draw,
    );
    image.setCapInsets(NSEdgeInsets {
        top: R,
        left: R,
        bottom: R,
        right: R,
    });
    glass.setMaskImage(Some(&image));
    content::round(glass, R as f32, None);
}

pub struct Proxy<'a> {
    pub index: usize,
    pub path: &'a Path,
    pub label: &'a str,
}

pub struct Spec<'a> {
    pub rows: &'a [&'a str],
    pub active: usize,
    pub title: &'a str,
    pub back: &'a str,
    pub proxy: Option<Proxy<'a>>,
    pub width: std::ops::RangeInclusive<f32>,
    pub font: f32,
}

struct Presence {
    started: Instant,
    missing: Option<Instant>,
}

impl Presence {
    fn new(started: Instant) -> Self {
        Self {
            started,
            missing: None,
        }
    }

    // Launch Services may return before there's a window. Sheet handoffs and
    // panel transitions also leave short, legitimate holes in the window list.
    fn absent(&mut self, now: Instant, seen: bool) -> Observation {
        if !seen {
            return if now.duration_since(self.started) < Duration::from_secs(5) {
                Observation::Paused
            } else {
                Observation::Unavailable
            };
        }
        let since = *self.missing.get_or_insert(now);
        if now.duration_since(since) >= Duration::from_millis(360) {
            Observation::Closed
        } else {
            Observation::Paused
        }
    }
}

pub struct Companion {
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    panel: Retained<NSPanel>,
    driver: driver::Driver,
    origin: Origin,
    input: Retained<Input>,
    mtm: MainThreadMarker,
    host: &'static str,
    host_id: Option<i32>,
    watch: Option<geometry::Watch>,
    navigation: navigation::Navigation,
    presence: Presence,
    next_observation: Instant,
    hints: Surfaces,
    place: Placement,
    top: f32,
    showing: bool,
    at_host: bool,
}

impl Companion {
    #[must_use]
    pub fn new(ctx: &Context, owner: &str, card: Rect, host: &'static str) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let home = titled(owner)?;
        let top = geometry::primary_top(mtm)?;
        let origin = Origin::new(&home, card * ctx.zoom_factor());
        let source = origin.screen_rect(top);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            geometry::native(top, source),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: The panel is retained here until dismissal. AppKit must not
        // additionally consume the final retain when the close event arrives.
        unsafe {
            panel.setReleasedWhenClosed(false);
        }
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setFloatingPanel(true);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setLevel(NSFloatingWindowLevel);
        panel.setHidesOnDeactivate(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setWorksWhenModal(true);
        panel.setHasShadow(true);
        let glass = NSVisualEffectView::initWithFrame(
            NSVisualEffectView::alloc(mtm),
            NSRect::new(NSPoint::default(), panel.frame().size),
        );
        glass.setMaterial(NSVisualEffectMaterial::Popover);
        glass.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        glass.setState(NSVisualEffectState::Active);
        let canvas = NSView::initWithFrame(NSView::alloc(mtm), glass.frame());
        canvas.setWantsLayer(true);
        canvas.setAutoresizesSubviews(false);
        canvas.addSubview(&glass);
        panel.setContentView(Some(&canvas));
        mask(&glass);
        let input = Input::new(mtm, ctx);
        let wake = ctx.clone();
        let change = RcBlock::new(move |_: NonNull<NSNotification>| {
            wake.request_repaint_of(ViewportId::ROOT);
        });
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: Static notification, retained block with a thread-safe context,
        // and a matching removal from the same notification center on drop.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidActivateApplicationNotification),
                None,
                None,
                &change,
            )
        };
        let driver = driver::Driver::new(ctx, &panel, glass, &input, source, top);
        Some(Self {
            observer,
            panel,
            driver,
            origin,
            input,
            mtm,
            host,
            host_id: None,
            watch: None,
            navigation: navigation::Navigation::default(),
            presence: Presence::new(Instant::now()),
            next_observation: Instant::now(),
            hints: Surfaces::default(),
            place: geometry::fallback(&home, top),
            top,
            showing: false,
            at_host: false,
        })
    }

    #[must_use]
    pub fn event(&self) -> Option<Event> {
        self.input.take()
    }

    /// Only attach to a confirmed window, never to the process alone. System
    /// Settings often remains frontmost after its last window has closed.
    pub fn observe(&mut self, ctx: &Context, target: &str) -> Observation {
        let now = Instant::now();
        let front = geometry::foreground();
        let id = front.as_ref().map(|(_, name)| name.as_str());
        let host = id == Some(self.host);
        let system = matches!(
            id,
            Some(
                "com.apple.SecurityAgent"
                    | geometry::AUTH_SERVICE
                    | "com.apple.LocalAuthentication.UIAgent"
                    | "com.apple.CoreServices.UIAgent"
            )
        );
        let picker = id.is_some_and(|id| id.eq_ignore_ascii_case(geometry::PICKER_SERVICE));
        if !host {
            self.watch = None;
            self.navigation.pause();
        }
        if !host && self.at_host && (system || picker) {
            self.hints.system_prompt = system;
            self.hints.picker = picker;
            self.presence.missing = None;
            ctx.request_repaint_after_for(Duration::from_millis(135), ViewportId::ROOT);
            return Observation::Visible(self.hints);
        }
        if !host {
            self.at_host = false;
            if let Some(window) = self.host_id
                && (app().isActive()
                    || self.showing && (id.is_none() || !geometry::on_screen(window)))
            {
                // Window removal and activation are separate notifications.
                // Keep the panel available for the return animation through
                // the gap, but hide it on an ordinary switch to another app.
                ctx.request_repaint_after_for(Duration::from_millis(130), ViewportId::ROOT);
                return self.presence.absent(now, true);
            }
            if self.showing {
                self.driver.pause();
                self.panel.orderOut(None);
                self.showing = false;
            }
        }
        if let Some((front, _)) = front.filter(|_| host) {
            let pid = front.processIdentifier();
            let watch = match self.watch {
                Some(ref mut watch) if watch.pid == pid => watch,
                _ => match geometry::Watch::start(ctx, pid, self.host_id, target) {
                    Ok(watch) => self.watch.insert(watch),
                    Err(e) => {
                        eprintln!("Could not observe host window: {e}");
                        return Observation::Unavailable;
                    }
                },
            };
            let Ok(snapshot) = watch.sample() else {
                return Observation::Unavailable;
            };
            if let Some(snapshot) = snapshot {
                self.top = geometry::primary_top(self.mtm).unwrap_or(self.top);
                if let Some((number, place, mut hints)) =
                    geometry::placement(self.mtm, self.top, snapshot)
                {
                    self.host_id = Some(number);
                    self.navigation
                        .update(ctx, number, place.base, self.top, &mut hints);
                    self.at_host = true;
                    self.place = place;
                    self.hints = hints;
                    self.presence.missing = None;
                    return Observation::Visible(hints);
                }
            }
            self.navigation.pause();
        } else if now < self.next_observation {
            ctx.request_repaint_after_for(
                self.next_observation.duration_since(now),
                ViewportId::ROOT,
            );
            return Observation::Paused;
        } else if self.host_id.is_some_and(geometry::on_screen) {
            self.next_observation = now + Duration::from_secs(1);
            self.presence.missing = None;
            ctx.request_repaint_after_for(Duration::from_secs(1), ViewportId::ROOT);
            return Observation::Paused;
        }
        ctx.request_repaint_after_for(Duration::from_millis(130), ViewportId::ROOT);
        self.presence.absent(now, self.host_id.is_some())
    }

    #[must_use]
    pub fn has_host(&self) -> bool {
        self.at_host
    }

    #[must_use]
    pub fn vacant(&self) -> bool {
        !self.driver.at_home()
    }

    pub fn snapshot(&mut self) -> &mut crate::layers::Snapshot {
        &mut self.origin.snapshot
    }

    /// Called after the parent has submitted this frame's text and icon atlas.
    pub fn update_origin(
        &mut self,
        ctx: &Context,
        gpu: &egui_wgpu::RenderState,
        rect: Rect,
    ) -> bool {
        if self.origin.snapshot.in_parent {
            self.driver.parent_painted();
        }
        self.origin.update(ctx, gpu, rect, &self.panel)
    }

    /// Offer one idle preparation slot after each structural transition.
    #[must_use]
    pub fn take_idle_slot(&self) -> bool {
        self.showing && self.at_host && !self.input.dragging() && self.driver.idle()
    }

    pub fn preload(&self, spec: &Spec<'_>) {
        self.driver.preload(spec, self.place);
    }

    /// Returns true after a return transition has reached its source.
    pub fn show(&mut self, ctx: &Context, spec: &Spec<'_>, returning: bool) -> bool {
        if returning {
            self.watch = None;
            self.navigation.pause();
        }
        if !self.showing && !self.at_host && !returning {
            self.driver.preload(spec, self.place);
            return false;
        }
        if returning && !self.showing {
            return true;
        }
        if returning && (self.driver.docked() || !self.origin.can_animate()) {
            if self.at_host {
                self.origin.focus();
            }
            return true;
        }
        if self.driver.docked() && self.origin.can_animate() {
            if !self.showing {
                self.driver.present_origin(spec, &self.origin, self.top);
                self.showing = true;
            }
            return false;
        }
        let dragging = self.input.dragging();
        self.driver.drag(dragging);
        if dragging {
            return false;
        }
        if returning && !self.driver.returning() && self.at_host {
            // Bring the destination forward while the panel still covers it.
            // Activating after closing the panel exposes the Settings window.
            self.origin.focus();
        }
        let done = self
            .driver
            .show(ctx, spec, self.place, self.top, returning, &self.origin);
        if !self.showing {
            self.panel.orderFrontRegardless();
            self.showing = true;
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        done
    }
}

impl Drop for Companion {
    fn drop(&mut self) {
        self.driver.pause();
        // SAFETY: This token belongs to the workspace center used at creation.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver((*self.observer).as_ref());
        }
        self.panel.orderOut(None);
        self.panel.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_startup_a_transient_handoff_and_a_closed_window() {
        let t = Instant::now();
        let mut state = Presence::new(t);
        assert_eq!(state.absent(t, false), Observation::Paused);
        assert_eq!(
            state.absent(t + Duration::from_secs(6), false),
            Observation::Unavailable
        );
        let t = t + Duration::from_secs(10);
        assert_eq!(state.absent(t, true), Observation::Paused);
        assert_eq!(
            state.absent(t + Duration::from_millis(220), true),
            Observation::Paused
        );
        state.missing = None;
        let t = t + Duration::from_secs(1);
        assert_eq!(state.absent(t, true), Observation::Paused);
        assert_eq!(
            state.absent(t + Duration::from_millis(400), true),
            Observation::Closed
        );
    }
}
