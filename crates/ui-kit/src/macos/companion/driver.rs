//! Run the panel off the display clock. The application only submits changes
//! and receives a wake-up when the return to the parent card completes.
use super::{Content, Input, Origin, Placement, Spec, geometry};
use crate::macos::display::Clock;
use crate::{
    motion::{DisplayRect, DurationPreset, Easing, Phase},
    tokens::{self, Look},
};
use egui::{Context, Id, Rect, Vec2, ViewportId};
use objc2::{MainThreadOnly, Message, rc::Retained};
use objc2_app_kit::{NSPanel, NSView, NSVisualEffectView, NSWindowOrderingMode};
use objc2_foundation::NSString;
use objc2_quartz_core::{CACurrentMediaTime, CATransaction};
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) struct Driver {
    scene: Rc<RefCell<Scene>>,
    clock: Clock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handoff {
    Docked,
    Away,
    Returning,
    Landed,
    Restored,
}

impl Handoff {
    fn at_home(self) -> bool {
        matches!(self, Self::Docked | Self::Landed | Self::Restored)
    }

    fn restoring(self) -> bool {
        matches!(self, Self::Returning | Self::Landed | Self::Restored)
    }
}

struct Scene {
    wake: Context,
    panel: Retained<NSPanel>,
    glass: Retained<NSVisualEffectView>,
    plate: Retained<NSView>,
    input: Retained<Input>,
    source: Rect,
    top: f32,
    frame: DisplayRect,
    marker: Option<DisplayRect>,
    fade: Phase,
    selection: Phase,
    last_time: f64,
    last_frame: Option<Rect>,
    canvas: Vec2,
    version: Option<Id>,
    outgoing_id: Option<Id>,
    recent: Vec<(Id, Content)>,
    content: Option<Content>,
    outgoing: Option<Content>,
    paired: bool,
    prepare_next: bool,
    from_height: f32,
    handoff: Handoff,
}

impl Driver {
    pub fn new(
        ctx: &Context,
        panel: &NSPanel,
        glass: Retained<NSVisualEffectView>,
        input: &Input,
        source: Rect,
        top: f32,
    ) -> Self {
        let plate = NSView::initWithFrame(NSView::alloc(panel.mtm()), glass.frame());
        plate.setWantsLayer(true);
        panel
            .contentView()
            .expect("panel canvas")
            .addSubview_positioned_relativeTo(&plate, NSWindowOrderingMode::Below, Some(&glass));
        glass.addSubview(input);
        let scene = Scene {
            wake: ctx.clone(),
            panel: panel.retain(),
            glass,
            plate,
            input: input.retain(),
            source,
            top,
            frame: DisplayRect::fixed(source),
            marker: None,
            fade: Phase::default(),
            selection: Phase::default(),
            last_time: 0.,
            last_frame: None,
            canvas: source.size(),
            version: None,
            outgoing_id: None,
            recent: Vec::with_capacity(3),
            content: None,
            outgoing: None,
            paired: false,
            prepare_next: false,
            from_height: source.height(),
            handoff: Handoff::Docked,
        };
        let scene = Rc::new(RefCell::new(scene));
        let display = scene.clone();
        let clock = Clock::new(panel, move |target| {
            // A nested AppKit event loop may tick during layout. The outer
            // pass already owns the presentation for that instant.
            let Ok(mut scene) = display.try_borrow_mut() else {
                return true;
            };
            if scene.input.dragging() || !scene.panel.isVisible() {
                return false;
            }
            if scene.handoff == Handoff::Docked {
                // Until the panel has a display tick, leave the source row
                // painted. The next parent pass can now hand it over.
                scene.handoff = Handoff::Away;
                scene.wake.request_repaint_of(ViewportId::ROOT);
                return false;
            }
            let time = target.max(scene.last_time);
            let done = scene.draw(time);
            if done && (scene.handoff.restoring() || scene.prepare_next) {
                scene.wake.request_repaint_of(ViewportId::ROOT);
            }
            !done
        });
        Self { scene, clock }
    }

    pub fn at_home(&self) -> bool {
        self.scene.borrow().handoff.at_home()
    }

    pub fn docked(&self) -> bool {
        self.scene.borrow().handoff == Handoff::Docked
    }

    pub fn returning(&self) -> bool {
        self.scene.borrow().handoff.restoring()
    }

    pub fn parent_painted(&self) {
        let mut scene = self.scene.borrow_mut();
        if scene.handoff == Handoff::Landed {
            scene.handoff = Handoff::Restored;
        }
    }

    pub fn present_origin(&self, spec: &Spec<'_>, origin: &Origin, top: f32) {
        let mut scene = self.scene.borrow_mut();
        if scene.content.is_none() {
            scene.opening_card(spec, origin);
        }
        scene.top = top;
        scene.source = origin.screen_rect(top);
        scene.frame = DisplayRect::fixed(scene.source);
        scene.panel.setHasShadow(false);
        scene.glass.setAlphaValue(0.);
        scene.draw(CACurrentMediaTime());
        scene.input.set_ready(false);
        scene.panel.orderFrontRegardless();
        scene.panel.displayIfNeeded();
        self.clock.set_paused(false);
    }

    pub fn idle(&self) -> bool {
        self.clock.paused() && std::mem::take(&mut self.scene.borrow_mut().prepare_next)
    }

    pub fn preload(&self, spec: &Spec<'_>, place: Placement) {
        self.scene.borrow_mut().preload(spec, place);
    }

    pub fn pause(&self) {
        self.clock.set_paused(true);
    }

    pub fn drag(&self, dragging: bool) {
        if dragging {
            self.pause();
        }
        let scene = self.scene.borrow();
        if let Some(tile) = scene.content.as_ref().and_then(|v| v.proxy.as_ref())
            && tile.isHidden() != dragging
        {
            tile.setHidden(dragging);
        }
    }

    pub fn show(
        &self,
        ctx: &Context,
        spec: &Spec<'_>,
        place: Placement,
        top: f32,
        returning: bool,
        origin: &Origin,
    ) -> bool {
        let mut scene = self.scene.borrow_mut();
        let look = tokens::look(ctx);
        if scene.handoff == Handoff::Docked {
            scene.handoff = Handoff::Away;
        }
        if !scene.panel.hasShadow() {
            scene.panel.setHasShadow(true);
        }
        let change = scene.prepare(spec, place, top, returning, look, origin);
        let now = CACurrentMediaTime().max(scene.last_time);
        let deadline = scene.deadline();
        let done = now >= deadline;
        if change
            || (!self.clock.paused() && done)
            || (self.clock.paused() && scene.last_time < deadline)
        {
            let settled = scene.draw(now);
            self.clock.set_paused(settled);
            // A window display link can stop while occluded. A single wake at
            // the endpoint also completes a dismissal on a sleeping display.
            if !settled && returning {
                ctx.request_repaint_after_for(
                    Duration::from_secs_f64(deadline - now),
                    ViewportId::ROOT,
                );
            }
        }
        returning && done && scene.handoff == Handoff::Restored
    }
}

fn card_id(origin: &Origin) -> Id {
    Id::new(("source", origin.revision))
}

fn layout_id(spec: &Spec<'_>, width: f32) -> Id {
    Id::new((
        spec.rows,
        spec.title,
        spec.back,
        spec.font.to_bits(),
        spec.proxy.as_ref().map(|p| (p.index, p.label, p.path)),
        width.to_bits(),
    ))
}

impl Scene {
    fn attach(&self, content: &Content) {
        if content.is_card() {
            self.panel
                .contentView()
                .expect("panel canvas")
                .addSubview(&content.view);
            return;
        }
        self.glass.addSubview_positioned_relativeTo(
            &content.view,
            NSWindowOrderingMode::Below,
            Some(&self.input),
        );
    }

    fn opening_card(&mut self, spec: &Spec<'_>, origin: &Origin) {
        self.panel.setTitle(&NSString::from_str(spec.title));
        origin.style(&self.plate);
        let card = Content::card(
            self.panel.mtm(),
            origin.image.as_deref(),
            origin.local.size(),
        );
        self.attach(&card);
        self.content = Some(card);
        self.version = Some(card_id(origin));
    }

    fn cache(&mut self, key: Id, content: Content) {
        if self.recent.len() == 3 {
            self.recent.remove(0).1.view.removeFromSuperview();
        }
        self.recent.push((key, content));
    }

    fn preload(&mut self, spec: &Spec<'_>, place: Placement) {
        let height = place.visible.height() - 16.;
        let width = place.panel_width(&spec.width);
        let key = layout_id(spec, width);
        if self.version == Some(key)
            || self
                .recent
                .iter()
                .any(|(id, c)| *id == key && c.fits(height))
        {
            return;
        }
        let layout = Content::rows(self.panel.mtm(), spec, width, height);
        if !layout.clipped {
            layout.view.setHidden(true);
            self.attach(&layout);
            self.cache(key, layout);
        }
    }

    fn retire(&mut self) {
        if let Some(old) = self.outgoing.take() {
            old.reset_scale();
            // Keep the input view and a bounded set of layouts attached.
            // Reattaching a text subtree forces AppKit to recreate its layers.
            // Clipped pages have a step-specific offset and aren't reusable.
            if let Some(id) = self.outgoing_id.take()
                && !old.clipped
            {
                old.view.setHidden(true);
                self.cache(id, old);
            } else {
                old.view.removeFromSuperview();
            }
        }
    }

    fn replace(&mut self, mut next: Content, version: Id) {
        if next.view.isHidden() {
            next.view.setHidden(false);
        } else {
            self.attach(&next);
        }
        let regions = self.input.update(std::mem::take(&mut next.regions));
        self.paired = self.content.as_mut().is_some_and(|previous| {
            previous.regions = regions;
            let paired = next.pair(previous);
            if paired {
                previous.reset_scale();
            }
            paired
        });
        self.outgoing = self.content.replace(next);
        self.outgoing_id = self.version.replace(version);
    }

    fn content(
        &mut self,
        spec: &Spec<'_>,
        place: Placement,
        returning: bool,
        origin: &Origin,
    ) -> (bool, bool) {
        let height = place.visible.height() - 16.;
        let width = place.panel_width(&spec.width);
        let version = if returning {
            card_id(origin)
        } else {
            layout_id(spec, width)
        };
        let select = !returning
            && self
                .content
                .as_ref()
                .is_some_and(|v| v.active != spec.active);
        let layout = self.version != Some(version)
            || self
                .content
                .as_ref()
                .is_some_and(|v| !v.fits(height) || (select && v.clipped));
        if layout {
            if returning {
                origin.style(&self.plate);
            }
            self.from_height = self.last_frame.unwrap_or(self.source).height();
            self.retire();
            self.prepare_next = !returning;
            if self.content.is_none() && !returning {
                self.opening_card(spec, origin);
            }
            let mtm = self.panel.mtm();
            let next = if let Some(index) = self
                .recent
                .iter()
                .position(|(id, cached)| *id == version && cached.fits(height))
            {
                let (_, mut cached) = self.recent.remove(index);
                cached.restore(spec.active);
                cached
            } else if returning {
                Content::card(mtm, origin.image.as_deref(), origin.local.size())
            } else {
                Content::rows(mtm, spec, width, height)
            };
            self.replace(next, version);
        }
        (layout, select)
    }

    fn prepare(
        &mut self,
        spec: &Spec<'_>,
        place: Placement,
        top: f32,
        returning: bool,
        look: Look,
        origin: &Origin,
    ) -> bool {
        let was_returning = self.handoff.restoring();
        let reversing =
            returning && !was_returning && self.outgoing.as_ref().is_some_and(Content::is_card);
        self.source = origin.screen_rect(top);
        if self.last_frame.is_none() {
            self.frame = DisplayRect::fixed(self.source);
        }
        // Once the return starts, the live row will own any late status
        // changes. Replacing the flying image would restart its fade.
        let (layout, select) = if was_returning {
            (false, false)
        } else {
            self.content(spec, place, returning, origin)
        };
        let moved = self.top.to_bits() != top.to_bits();
        self.top = top;
        if returning && !was_returning {
            self.handoff = Handoff::Returning;
        }
        let now = CACurrentMediaTime().max(self.last_time);
        let animate = look.motion.overlays.overlays && !look.reduce_motion && origin.can_animate();
        let snap = !animate && now < self.deadline();
        let current = self.content.as_mut().expect("initial scene built");
        let target = if returning {
            self.source
        } else {
            place.beside(current.size)
        };
        let frame_changed = self.frame.target != target;
        if !layout && !select && !frame_changed && !moved && !snap && returning == was_returning {
            return false;
        }
        let normal = if animate {
            Phase::start(now, DurationPreset::Normal, look)
        } else {
            Phase::default()
        };
        if !layout && select {
            current.select(spec.active);
        }
        if reversing && animate {
            self.fade = self.fade.reversed(now);
        } else if layout || !animate {
            self.fade = normal;
        }
        if layout || select || !animate {
            self.selection = normal;
        }
        if let Some(rect) = current.marker() {
            if animate && let Some(marker) = &mut self.marker {
                marker.retarget(now, rect, normal);
            } else {
                self.marker = Some(DisplayRect::fixed(rect));
            }
        } else {
            self.marker = None;
        }
        if returning && was_returning && animate {
            // The host may move while the panel is in flight. Move the
            // destination with it without starting a second animation.
            self.frame.target = target;
        } else if animate {
            self.frame
                .retarget(now, target, Phase::start(now, DurationPreset::Smooth, look));
        } else {
            self.frame = DisplayRect::fixed(target);
        }
        if moved {
            self.last_frame = None;
        }
        true
    }

    fn deadline(&self) -> f64 {
        self.frame
            .end()
            .max(self.fade.end())
            .max(self.selection.end())
            .max(self.marker.as_ref().map_or(0., DisplayRect::end))
    }

    fn draw(&mut self, time: f64) -> bool {
        let settled = time >= self.deadline();
        let frame = self.frame.sample(time);
        let scale = self.panel.backingScaleFactor() as f32;
        let aligned = geometry::aligned_frame(frame, scale);
        let fade = self.fade.value(time, Easing::EaseInOut);
        let selection = self.selection.value(time, Easing::EaseInOut);
        let child = self
            .content
            .as_mut()
            .expect("display link armed after layout");
        let resize = self
            .last_frame
            .is_none_or(|previous| previous.size() != aligned.size());
        // A frame, its mask and its hit regions must be committed together.
        let disabled = CATransaction::disableActions();
        CATransaction::setDisableActions(true);
        let ready = !self.handoff.restoring()
            && (frame.size() - self.frame.target.size()).length() < 1.
            && fade >= 0.90;
        let outer = geometry::backing_rect(
            aligned,
            self.canvas,
            self.frame.target.size(),
            ready || settled,
        );
        if self.canvas != outer.size() {
            self.panel
                .setFrame_display(geometry::native(self.top, outer), false);
            self.canvas = outer.size();
        } else if self
            .last_frame
            .is_none_or(|prev| prev.left_bottom() != aligned.left_bottom())
        {
            self.panel
                .setFrameOrigin(geometry::native(self.top, aligned).origin);
        }
        if resize {
            let rect = Rect::from_min_size(egui::Pos2::ZERO, aligned.size());
            self.glass
                .setFrame(geometry::native(aligned.height(), rect));
            self.plate.setFrame(self.glass.frame());
            self.input.setFrame(self.glass.bounds());
        }
        if let Some(old) = &self.outgoing {
            // Only one rounded surface surrounds the ink during the morph.
            let card = if child.is_card() {
                fade
            } else if old.is_card() {
                1. - fade
            } else {
                0.
            };
            self.plate.setAlphaValue(f64::from((2. * card).min(1.)));
            self.glass
                .setAlphaValue(f64::from((2. * (1. - card)).min(1.)));
        }
        if self.outgoing.is_some() || resize {
            child.transition(
                self.outgoing.as_ref(),
                aligned.size(),
                fade,
                self.paired,
                self.from_height,
            );
        }
        if let Some(marker) = &self.marker {
            child.highlight(marker.sample(time), selection);
        }
        self.input.set_ready(ready);
        if self.handoff == Handoff::Returning
            && (settled || (fade >= 1. && geometry::close_to(aligned, self.source)))
        {
            self.handoff = Handoff::Landed;
            self.wake.request_repaint_of(ViewportId::ROOT);
        }
        if self.handoff == Handoff::Restored {
            self.panel
                .setAlphaValue(f64::from(self.frame.handoff_opacity(time)));
        }
        if settled && self.outgoing.is_some() {
            child.settle();
            self.paired = false;
            self.retire();
            self.panel.invalidateShadow();
        }
        CATransaction::setDisableActions(disabled);
        self.last_time = time;
        self.last_frame = Some(aligned);
        settled
    }
}
