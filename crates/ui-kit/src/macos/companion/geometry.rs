use egui::{Context, Rect, Vec2, ViewportId, pos2, vec2};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSRunningApplication, NSScreen, NSWindow, NSWorkspace};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Parent,
    Detail,
}

/// Shape hints only. A sheet or menu is never evidence that a permission changed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Surfaces {
    pub page: Option<Page>,
    pub menu: bool,
    pub picker: bool,
    pub sheet: Option<Vec2>,
    pub behind_sheet: Option<Vec2>,
    pub system_prompt: bool,
}

impl Surfaces {
    #[must_use]
    pub fn overlay(self) -> bool {
        self.menu || self.picker || self.sheet.is_some() || self.system_prompt
    }
}

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub base: Rect,
    pub visible: Rect,
    pub avoid: Rect,
}

impl Placement {
    pub fn panel_width(self, range: &std::ops::RangeInclusive<f32>) -> f32 {
        let widest = (self.avoid.left() - self.visible.left())
            .max(self.visible.right() - self.avoid.right())
            - 16.;
        widest
            .clamp(*range.start(), *range.end())
            .min((self.visible.width() - 16.).max(120.))
    }

    pub fn beside(self, size: Vec2) -> Rect {
        let gap = 8.;
        let left = self.avoid.left() - size.x - gap;
        let right = self.avoid.right() + gap;
        let inset = self.visible.shrink(gap);
        let x = if left >= inset.left() {
            left
        } else if right + size.x <= inset.right() {
            right
        } else if self.avoid.left() - inset.left() >= inset.right() - self.avoid.right() {
            inset.left()
        } else {
            (inset.right() - size.x).max(inset.left())
        };
        let y = (self.base.center().y - size.y / 2.)
            .clamp(inset.top(), (inset.bottom() - size.y).max(inset.top()));
        Rect::from_min_size(pos2(x.round(), y.round()), size)
    }
}

pub(super) fn aligned_frame(frame: Rect, scale: f32) -> Rect {
    // Rounding the two edges independently can make a shrinking card
    // regain a pixel as its origin crosses the next grid line.
    Rect::from_min_size(
        (frame.min * scale).round() / scale,
        (frame.size() * scale).round() / scale,
    )
}

pub(super) fn close_to(rect: Rect, target: Rect) -> bool {
    (rect.min - target.min).length_sq() <= 1. && (rect.max - target.max).length_sq() <= 1.
}

// Reallocating a window surface on every frame can present the previous
// bounds with the next layer tree. Anchor the glass at the native origin and
// remove the extra transparent space before accepting input.
pub(super) fn backing_rect(visible: Rect, previous: Vec2, target: Vec2, fitted: bool) -> Rect {
    if fitted {
        return visible;
    }
    let size = previous.max(visible.size()).max(target);
    Rect::from_min_size(visible.left_bottom() - egui::vec2(0., size.y), size)
}

pub(super) fn home_rect(win: &NSWindow, top: f32, card: Rect) -> Rect {
    let content = from_native(top, win.contentRectForFrameRect(win.frame()));
    card.translate(content.min.to_vec2())
}

fn from_native(top: f32, r: NSRect) -> Rect {
    Rect::from_min_size(
        pos2(r.origin.x as f32, top - (r.origin.y + r.size.height) as f32),
        vec2(r.size.width as f32, r.size.height as f32),
    )
}

pub(super) fn native(top: f32, r: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(f64::from(r.left()), f64::from(top - r.bottom())),
        NSSize::new(f64::from(r.width()), f64::from(r.height())),
    )
}

pub(super) fn primary_top(mtm: MainThreadMarker) -> Option<f32> {
    NSScreen::screens(mtm)
        .firstObject()
        .map(|s| s.frame().size.height as f32)
}

pub(super) fn fallback(window: &NSWindow, top: f32) -> Placement {
    let base = from_native(top, window.frame());
    let visible = window
        .screen()
        .map_or(base, |s| from_native(top, s.visibleFrame()));
    Placement {
        base,
        visible,
        avoid: base,
    }
}

#[derive(Clone, Copy, Debug)]
struct Surface {
    page: Option<Page>,
    id: i32,
    layer: i32,
    rect: Rect,
    owner: Owner,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    Host,
    Picker,
    Authentication,
    Extension,
}

pub(super) const AUTH_SERVICE: &str = "com.apple.LocalAuthenticationRemoteService";
pub(super) const PICKER_SERVICE: &str = "com.apple.appkit.xpc.openAndSavePanelService";

pub(super) fn on_screen(id: i32) -> bool {
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionIncludingWindow,
        id.cast_unsigned(),
    ) else {
        return false;
    };
    // SAFETY: WindowServer returns an array of CF dictionaries. The onscreen
    // value is present and true only while this window is on a display.
    let (list, key) = unsafe {
        (
            CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(list),
            kCGWindowIsOnscreen,
        )
    };
    list.iter().any(|entry| {
        entry.get(key).is_some_and(|v| {
            v.downcast_ref::<CFBoolean>()
                .is_some_and(CFBoolean::as_bool)
        })
    })
}

fn page_title(title: &CFString, target: &str) -> Option<Page> {
    if title.length() == 0 {
        return None;
    }
    Some(if title == &*CFString::from_str(target) {
        Page::Detail
    } else {
        Page::Parent
    })
}

fn windows(pid: i32, target: &str) -> Vec<Surface> {
    type Info = CFDictionary<CFString, CFType>;
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return vec![];
    };
    let mut services = Vec::new();
    for (id, kind) in [
        (PICKER_SERVICE, Owner::Picker),
        (AUTH_SERVICE, Owner::Authentication),
    ] {
        let apps =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
        services.extend(apps.iter().map(|p| (p.processIdentifier(), kind)));
    }
    let auth_name = CFString::from_static_str("LocalAuthenticationRemoteService");
    let picker_name = CFString::from_static_str("OpenAndSavePanelService");
    let extension = CFString::from_static_str("SecurityPrivacyExtension");
    // SAFETY: WindowServer returns dictionaries with CFString keys and CF
    // values. Match system service names when XPC processes do not have
    // NSRunningApplication entries. Only compare the host window title, when available.
    let (list, pid_key, layer, bounds, number, process_name, title) = unsafe {
        (
            CFRetained::cast_unchecked::<CFArray<Info>>(list),
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowBounds,
            kCGWindowNumber,
            kCGWindowOwnerName,
            kCGWindowName,
        )
    };
    let mut out = Vec::new();
    for entry in list.iter() {
        let integer = |key| entry.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
        let Some(process) = integer(pid_key) else {
            continue;
        };
        let owner = if process == pid {
            Owner::Host
        } else if let Some((_, kind)) = services.iter().find(|(key, _)| *key == process) {
            *kind
        } else {
            let Some(raw) = entry.get(process_name) else {
                continue;
            };
            let Some(name) = raw.downcast_ref::<CFString>() else {
                continue;
            };
            if name == &*auth_name {
                Owner::Authentication
            } else if name == &*picker_name {
                Owner::Picker
            } else if name == &*extension {
                Owner::Extension
            } else {
                continue;
            }
        };
        let (Some(id), Some(level), Some(b)) = (integer(number), integer(layer), entry.get(bounds))
        else {
            continue;
        };
        let Some(dict) = b.downcast_ref::<CFDictionary>() else {
            continue;
        };
        let mut rect = NSRect::default();
        // SAFETY: kCGWindowBounds is a CGRect dictionary. The stack destination
        // has CGRect layout and remains live for this synchronous call.
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(dict), &raw mut rect) } {
            continue;
        }
        let rect = Rect::from_min_size(
            pos2(rect.origin.x as f32, rect.origin.y as f32),
            vec2(rect.size.width as f32, rect.size.height as f32),
        );
        if rect.width() >= 100. && rect.height() >= 24. {
            let page = if owner == Owner::Host
                && level == 0
                && rect.width() >= 500.
                && rect.height() >= 300.
            {
                entry
                    .get(title)
                    .and_then(|value| page_title(value.downcast_ref::<CFString>()?, target))
            } else {
                None
            };
            out.push(Surface {
                page,
                id,
                layer: level,
                rect,
                owner,
            });
        }
    }
    out
}

fn group(frames: &[Surface], previous: Option<i32>) -> Option<(i32, Rect, Rect, Surfaces)> {
    let candidates = frames.iter().enumerate().filter(|(_, f)| {
        f.owner == Owner::Host && f.layer == 0 && f.rect.width() >= 500. && f.rect.height() >= 300.
    });
    let (base_at, base) = candidates.max_by(|(_, a), (_, b)| {
        (Some(a.id) == previous)
            .cmp(&(Some(b.id) == previous))
            .then_with(|| a.rect.area().total_cmp(&b.rect.area()))
    })?;
    let mut hints = Surfaces {
        page: base.page,
        ..Surfaces::default()
    };
    let mut avoid = base.rect;
    for surface in &frames[..base_at] {
        let r = surface.rect;
        // A file chooser can open on the main display while the host stays
        // on an external one. Only host-owned panels can cross that gap.
        let near = r.intersects(base.rect.expand(32.));
        if !near && (surface.owner != Owner::Host || surface.layer != 8) {
            continue;
        }
        if surface.owner == Owner::Authentication {
            hints.system_prompt = true;
            avoid = avoid.union(r);
            continue;
        }
        let is_picker = surface.owner == Owner::Picker
            || (r.height() > 250.
                && (r.width() > base.rect.width() + 30.
                    || r.width() >= 620. && r.width() > r.height()));
        if is_picker {
            hints.picker = true;
            avoid = if near { avoid.union(r) } else { r };
        } else if surface.layer > 0
            && r.width() < 420.
            && r.height() < 340.
            && r.top() > base.rect.top() + base.rect.height() * 0.65
        {
            hints.menu = true;
        } else if r.width() >= 210.
            && r.height() >= 110.
            && (r.width() < base.rect.width() - 20. || surface.layer == 8)
        {
            if hints.sheet.is_none() {
                hints.sheet = Some(r.size());
            } else if hints.behind_sheet.is_none() {
                hints.behind_sheet = Some(r.size());
            }
            avoid = avoid.union(r);
        }
    }
    Some((base.id, base.rect, avoid, hints))
}

pub(super) fn foreground() -> Option<(Retained<NSRunningApplication>, String)> {
    let partner = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let id = partner.bundleIdentifier()?.to_string();
    Some((partner, id))
}

type Snapshot = (i32, Rect, Rect, Surfaces);

pub(super) struct Watch {
    pub pid: i32,
    _stop: Sender<()>,
    changes: Receiver<Option<Snapshot>>,
    last: Option<Snapshot>,
}

impl Watch {
    pub fn start(
        ctx: &Context,
        pid: i32,
        mut previous: Option<i32>,
        title: &str,
    ) -> std::io::Result<Self> {
        let (stop, closed) = mpsc::channel();
        let (publish, changes) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        let title = title.to_owned();
        // WindowServer enumeration is a synchronous IPC. Only value snapshots
        // cross threads. Ownership of the stop sender is the lifetime of the watch.
        thread::Builder::new()
            .name("Companion geometry".into())
            .spawn(move || {
                let mut last = None;
                loop {
                    let next =
                        objc2::rc::autoreleasepool(|_| group(&windows(pid, &title), previous));
                    if next != last {
                        if let Some((number, ..)) = next {
                            previous = Some(number);
                        }
                        if publish.send(next).is_err() {
                            break;
                        }
                        last = next;
                        wake.request_repaint_of(ViewportId::ROOT);
                    }
                    if !matches!(
                        closed.recv_timeout(Duration::from_millis(130)),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            pid,
            _stop: stop,
            changes,
            last: None,
        })
    }
    pub fn sample(&mut self) -> Result<Option<Snapshot>, TryRecvError> {
        loop {
            match self.changes.try_recv() {
                Ok(update) => self.last = update,
                Err(TryRecvError::Empty) => return Ok(self.last),
                Err(err) => return Err(err),
            }
        }
    }
}

pub(super) fn placement(
    mtm: MainThreadMarker,
    top: f32,
    snapshot: Snapshot,
) -> Option<(i32, Placement, Surfaces)> {
    let (id, base, avoid, hints) = snapshot;
    let base = if hints.picker && !avoid.intersects(base) {
        avoid
    } else {
        base
    };
    let visible = NSScreen::screens(mtm)
        .iter()
        .map(|s| from_native(top, s.visibleFrame()))
        .max_by(|a, b| {
            a.intersect(base)
                .area()
                .total_cmp(&b.intersect(base).area())
        })?;
    Some((
        id,
        Placement {
            base,
            visible,
            avoid,
        },
        hints,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: i32, x: f32, y: f32, w: f32, h: f32) -> Surface {
        Surface {
            page: None,
            id,
            layer: 0,
            rect: Rect::from_min_size(pos2(x, y), vec2(w, h)),
            owner: Owner::Host,
        }
    }

    #[test]
    fn panel_uses_the_wider_column_while_leaving_the_host_uncovered() {
        for (screen, x, wanted) in [
            (1800., 530., 360.),
            (1440., 350., 334.),
            (1392., 326., 310.),
            (1280., 26., 360.),
        ] {
            let base = window(2, x, 120., 740., 600.).rect;
            let placement = Placement {
                base,
                visible: Rect::from_min_size(pos2(0., 0.), vec2(screen, 800.)),
                avoid: base,
            };
            let space = placement.panel_width(&(296.0..=360.0));
            assert!((space - wanted).abs() < 0.1);
            let frame = placement.beside(vec2(space, 522.));
            assert!(placement.visible.contains_rect(frame) && !base.intersects(frame));
        }
    }

    #[test]
    fn floating_panel_tracks_list_picker_and_sheet_without_covering_them() {
        let base = window(1, 886., 197., 740., 742.);
        let display = Rect::from_min_size(pos2(0., 40.), vec2(1800., 1040.));
        let picker = window(2, 460., 187., 880., 448.);
        let alert = window(3, 986., 224., 540., 772.);
        for (other, x) in [(None, 582.), (Some(picker), 156.), (Some(alert), 582.)] {
            let stack: Vec<_> = other.into_iter().chain([base]).collect();
            let (_, base, avoid, state) = group(&stack, Some(1)).unwrap();
            let pos = Placement {
                base,
                visible: display,
                avoid,
            }
            .beside(vec2(296., 428.));
            assert!((pos.left() - x).abs() < 0.5);
            assert!((pos.center().y - base.center().y).abs() < 0.5);
            assert!(!pos.intersects(avoid));
            assert_eq!(state.picker, other.is_some_and(|i| i.id == 2));
            assert_eq!(state.sheet.is_some(), other.is_some_and(|i| i.id == 3));
        }
    }

    #[test]
    fn ignore_unrelated_or_occluded_windows_and_handle_negative_monitor_coordinates() {
        let home = window(1, -1770., -85., 720., 746.);
        let unrelated = window(4, 0., 0., 880., 448.);
        let hidden = window(3, -1670., 82., 540., 720.);
        let (_, base, avoid, hints) = group(&[unrelated, home, hidden], Some(1)).unwrap();
        assert_eq!(hints, Surfaces::default());
        let visible = Rect::from_min_size(pos2(-1800., -80.), vec2(1800., 900.));
        let pos = Placement {
            base,
            visible,
            avoid,
        }
        .beside(vec2(296., 398.));
        assert!(visible.contains_rect(pos));
        assert!(pos.left() > home.rect.right());
        let menu = Surface {
            layer: 101,
            ..window(5, -1550., 619., 152., 122.)
        };
        assert!(group(&[menu, home], None).unwrap().3.menu);
        let small = Rect::from_min_size(pos2(-1660., 0.), vec2(850., 625.));
        assert!(
            small.contains_rect(
                Placement {
                    base,
                    visible: small,
                    avoid
                }
                .beside(vec2(296., 580.))
            )
        );
    }
}

#[cfg(test)]
mod layered {
    use super::*;
    fn frame(id: i32, owner: Owner, level: i32, rect: [f32; 4]) -> Surface {
        let [x, y, w, h] = rect;
        Surface {
            page: None,
            id,
            layer: level,
            rect: Rect::from_min_size(pos2(x, y), vec2(w, h)),
            owner,
        }
    }

    #[test]
    fn actual_settings_picker_uses_modal_level_eight_and_can_move_to_another_screen() {
        let list = frame(1071, Owner::Host, 0, [33., 145., 740., 741.]);
        let picker = frame(1080, Owner::Host, 8, [460., 186., 880., 448.]);
        let (id, _, avoid, hints) = group(&[picker, list], Some(1071)).unwrap();
        assert_eq!(id, 1071);
        assert!(hints.picker && !hints.menu && hints.sheet.is_none());
        assert!(avoid.contains_rect(picker.rect));
        let detached = frame(1080, Owner::Host, 8, [-1180., 200., 880., 448.]);
        let (_, _, avoid, hints) = group(&[detached, list], Some(1071)).unwrap();
        assert!(hints.picker);
        assert_eq!(avoid, detached.rect);
    }

    #[test]
    fn nested_sheets_and_a_separate_authentication_service_are_visible() {
        let base = frame(10, Owner::Host, 0, [200., 100., 740., 740.]);
        let review = frame(11, Owner::Host, 8, [300., 60., 540., 770.]);
        let overlay = frame(12, Owner::Extension, 8, [445., 325., 250., 210.]);
        let service = frame(13, Owner::Authentication, 101, [440., 320., 260., 230.]);
        let (_, _, _, combined) = group(&[overlay, review, base], Some(10)).unwrap();
        assert_eq!(combined.sheet, Some(overlay.rect.size()));
        assert_eq!(combined.behind_sheet, Some(review.rect.size()));
        assert!(!combined.menu);
        let (_, _, _, with_service) = group(&[service, review, base], Some(10)).unwrap();
        assert!(with_service.system_prompt);
        assert!(!with_service.menu);
        let (_, _, _, background) = group(&[base, service, overlay, review], Some(10)).unwrap();
        assert_eq!(background, Surfaces::default());
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn snapping_both_the_return_and_the_lift_never_reverses_the_size() {
        for scale in [1., 2.] {
            let home = Rect::from_min_size(pos2(650., 350.09), vec2(500., 82.));
            let panel = Rect::from_min_size(pos2(372., 366.), vec2(360., 357.));
            let mut previous = aligned_frame(home, scale);
            for i in 1..=2000 {
                let t = i as f32 / 2000.;
                let frame = Rect::from_min_size(
                    home.min.lerp(panel.min, t),
                    egui::lerp(home.size()..=panel.size(), t),
                );
                let aligned = aligned_frame(frame, scale);
                assert!(aligned.width() <= previous.width());
                assert!(aligned.height() >= previous.height());
                previous = aligned;
            }
            assert_eq!(previous, panel);
            assert!(close_to(aligned_frame(home, scale), home));
        }
    }

    #[test]
    fn backing_keeps_the_native_origin_and_releases_space_before_input() {
        let mut backing = vec2(500., 82.);
        for (height, target) in [
            (82., 357.),
            (235., 357.),
            (310., 491.),
            (406., 357.),
            (378., 357.),
        ] {
            let card = Rect::from_min_size(pos2(-742.5, -20.), vec2(360., height));
            let outer = backing_rect(card, backing, vec2(360., target), false);
            assert!(outer.contains_rect(card));
            assert_eq!(outer.left_bottom(), card.left_bottom());
            assert!(outer.height() >= backing.y && outer.height() >= target);
            assert_eq!(outer.width().to_bits(), 500_f32.to_bits());
            assert_eq!(
                backing_rect(card, outer.size(), vec2(360., target), true),
                card
            );
            backing = outer.size();
        }
    }
}
