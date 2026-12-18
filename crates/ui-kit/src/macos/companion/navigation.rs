use super::geometry::{Page, Surfaces};
use block2::RcBlock;
use egui::{Context, Rect, ViewportId, pos2};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask};
use std::{cell::Cell, ptr::NonNull, rc::Rc};

#[derive(Clone, Copy)]
struct Host {
    number: i32,
    rect: Rect,
    top: f32,
}

impl Host {
    fn navigation(self, x: f32, y: f32) -> Option<Page> {
        let location = pos2(x, self.top - y);
        if !self.rect.shrink(8.).contains(location) {
            return None;
        }
        let local = location - self.rect.min;
        let sidebar = (self.rect.width() * 0.31).clamp(182., 268.);
        if local.y < 56. {
            return (local.x >= sidebar && local.x <= sidebar + 56.).then_some(Page::Parent);
        }
        if local.x < sidebar - 8. {
            return Some(Page::Parent);
        }
        (local.x > sidebar + 12. && local.x < self.rect.width() - 16.).then_some(Page::Detail)
    }
}

// WindowServer often omits the title of another process. In that case
// a navigation click is a guide hint, never proof of a selection or consent.
struct Monitor {
    token: Retained<AnyObject>,
    host: Rc<Cell<Host>>,
    pending: Rc<Cell<Option<Page>>>,
}

impl Monitor {
    fn new(ctx: &Context, host: Host) -> Option<Self> {
        let wake = ctx.clone();
        let host = Rc::new(Cell::new(host));
        let current = host.clone();
        let pending = Rc::new(Cell::new(None));
        let result = pending.clone();
        let handler = RcBlock::new(move |raw: NonNull<NSEvent>| {
            // SAFETY: AppKit lends this event only for the main-thread callback.
            let event = unsafe { raw.as_ref() };
            let host = current.get();
            if event.windowNumber() != host.number as isize {
                return;
            }
            let p = event.locationInWindow();
            if let Some(page) = host.navigation(p.x as f32, p.y as f32) {
                result.set(Some(page));
                wake.request_repaint_of(ViewportId::ROOT);
            }
        });
        let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseUp,
            &handler,
        )?;
        Some(Self {
            token,
            host,
            pending,
        })
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: This is the token returned by addGlobalMonitor above. Its
        // single owner removes it once, on the same AppKit thread.
        unsafe { NSEvent::removeMonitor(&self.token) }
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    monitor: Option<Monitor>,
    page: Option<Page>,
    window: Option<i32>,
    unavailable: bool,
}

impl Navigation {
    pub fn pause(&mut self) {
        self.monitor = None;
    }

    pub fn update(
        &mut self,
        ctx: &Context,
        number: i32,
        rect: Rect,
        top: f32,
        hints: &mut Surfaces,
    ) {
        if self.window.replace(number) != Some(number) {
            self.pause();
            self.page = None;
        }
        if hints.overlay() || hints.page.is_some() {
            self.pause();
            self.page = hints.page.or(Some(Page::Detail));
        } else {
            let host = Host { number, rect, top };
            if let Some(monitor) = &self.monitor {
                monitor.host.set(host);
                if let Some(page) = monitor.pending.take() {
                    self.page = Some(page);
                }
            } else if !self.unavailable {
                self.monitor = Monitor::new(ctx, host);
                self.unavailable = self.monitor.is_none();
            }
        }
        hints.page = self.page;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;
    #[test]
    fn navigation_hints_exclude_edges_title_and_unrelated_desktop_clicks() {
        let host = Host {
            number: 42,
            top: 1169.,
            rect: Rect::from_min_size(pos2(0., 185.), vec2(740., 741.)),
        };
        assert_eq!(host.navigation(668., 660.5), Some(Page::Detail));
        assert_eq!(host.navigation(259., 953.), Some(Page::Parent));
        assert_eq!(host.navigation(146., 618.), Some(Page::Parent));
        for (x, y) in [
            (741., 660.),
            (740., 184.),
            (728., 500.),
            (400., 960.),
            (234., 460.),
            (250., 9660.),
        ] {
            assert_eq!(host.navigation(x, y), None);
        }
        let left = Host {
            rect: host.rect.translate(vec2(-1800., -28.)),
            ..host
        };
        assert_eq!(left.navigation(-1132., 688.5), Some(Page::Detail));
    }
}
