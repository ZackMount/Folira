mod blur;
mod popover;
pub(crate) mod snapshot;
pub use snapshot::Snapshot;
mod tooltip;
pub(crate) use blur::pin_shape_textures;
pub use blur::{
    BlurSpec, blur_cached_shapes, blur_layer_range, blur_shapes, install_blur_renderer,
    resolve_captured_shapes, tick_blur_idle,
};
pub use popover::{animate_popup, popover};
pub use tooltip::{TooltipContent, offer_tooltip, show_tooltip, suppress_tooltips};
pub(crate) use tooltip::{note_keyboard_focus_rect, set_keyboard_focus_active};

use crate::{
    motion::{DurationPreset as D, Easing, Presence, RectTrack, ScalarTrack, Spring},
    tokens::{self, look, palette},
};
use egui::{Area, Context, Id, Order, Rect, Sense, Ui, Vec2, emath::TSTransform, vec2};
use std::{collections::VecDeque, hash::Hash};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Z {
    Backdrop,
    WorkspaceStage,
    FloatingChrome,
    DragOverlay,
    ToastStack,
    OverlayHost,
    Tooltip,
}
impl Z {
    #[must_use]
    pub fn order(self) -> Order {
        match self {
            Self::Backdrop | Self::WorkspaceStage => Order::Background,
            Self::FloatingChrome => Order::Middle,
            Self::DragOverlay | Self::ToastStack | Self::OverlayHost => Order::Foreground,
            Self::Tooltip => Order::Tooltip,
        }
    }
}
fn area(id: Id, z: Z) -> Area {
    Area::new(id)
        .order(z.order())
        .movable(false)
        .constrain(false)
        .fade_in(false)
        .sense(Sense::hover())
}
pub fn chrome(ctx: &Context, id: Id, rect: Rect, body: impl FnOnce(&mut Ui)) {
    area(id, Z::FloatingChrome)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .show(ctx, |ui| {
            tokens::shadow(ui.painter(), rect);
            let p = palette(ctx);
            ui.painter().rect(
                rect,
                look(ctx).rounding,
                p.base,
                (1., p.surface0),
                egui::StrokeKind::Inside,
            );
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            body(ui);
        });
}
fn group(z: Z) -> egui::LayerId {
    egui::LayerId::new(z.order(), Id::new(("composition", z)))
}
pub fn backdrop(ui: &Ui) {
    // egui otherwise resolves equal orders using the last clicked floating surface.
    for z in [Z::DragOverlay, Z::ToastStack] {
        ui.ctx().move_to_top(group(z));
    }
    tokens::backdrop(ui);
}
/// Returns true while a tile drag drop-target preview is still playing its exit animation.
#[must_use]
pub fn drag_preview_alive(ctx: &Context, id: Id) -> bool {
    ctx.data(|d| d.get_temp::<Rect>(id.with("preview-last")).is_some())
}

pub fn drag(ctx: &Context, id: Id, stage: Rect, preview: Option<Rect>, body: impl FnOnce(&mut Ui)) {
    let last_key = id.with("preview-last");
    let last_rect = ctx.data(|d| d.get_temp::<Rect>(last_key));
    let target = preview.or(last_rect);
    let presence = Presence::appear(
        ctx,
        id.with("preview-presence"),
        preview.is_some(),
        Spring::Snappy,
        0.,
    );
    ctx.data_mut(|d| {
        if let Some(rect) = preview {
            d.insert_temp(last_key, rect);
        } else if !presence.alive {
            d.remove::<Rect>(last_key);
        }
    });
    let layer = area(id, Z::DragOverlay)
        .interactable(false)
        .fixed_pos(stage.min)
        .default_size(stage.size())
        .show(ctx, |ui| {
            ui.set_clip_rect(stage);
            if presence.alive
                && let Some(target_rect) = target
            {
                // Snap on initial entry (None -> Some) so the box scales in at the target;
                // glide 0% -> 100% smoothly across zone/tile changes and during exit.
                let tracked = RectTrack::spring(
                    ctx,
                    id.with("preview-track"),
                    target_rect,
                    last_rect.is_some(),
                    Spring::Snappy,
                );
                let animated =
                    Rect::from_center_size(tracked.center(), tracked.size() * presence.scale);
                let l = look(ctx);
                let p = palette(ctx);
                let alpha = presence.opacity;
                let fill_alpha = if p.dark { 0.18 } else { 0.16 } * alpha;
                let angle = if l.loop_border && !l.reduce_motion {
                    ScalarTrack::rotation(ctx, true)
                } else {
                    std::f32::consts::FRAC_PI_4
                };
                ui.painter().rect_filled(
                    animated,
                    l.rounding,
                    p.accent[0].gamma_multiply(fill_alpha),
                );
                tokens::gradient_border(
                    ui.painter(),
                    animated,
                    l.rounding,
                    l.border.max(2.),
                    p.accent.map(|c| c.gamma_multiply(alpha)),
                    angle,
                );
            }
            body(ui);
        })
        .response
        .layer_id;
    ctx.set_sublayer(group(Z::DragOverlay), layer);
}
#[must_use]
pub fn transform(center: egui::Pos2, scale: f32, offset: Vec2) -> TSTransform {
    TSTransform::new(center.to_vec2() * (1. - scale) + offset, scale)
}
pub struct OverlayHost<K> {
    active: Option<K>,
    closing: bool,
    serial: u64,
}
impl<K> Default for OverlayHost<K> {
    fn default() -> Self {
        Self {
            active: None,
            closing: false,
            serial: 0,
        }
    }
}
impl<K: Copy + Hash> OverlayHost<K> {
    #[must_use]
    pub fn active(&self) -> Option<K> {
        self.active
    }
    pub fn open(&mut self, key: K) -> bool {
        if self.active.is_some() {
            return false;
        }
        self.serial += 1;
        self.active = Some(key);
        self.closing = false;
        true
    }
    pub fn close(&mut self, ctx: &Context) {
        self.closing = true;
        ctx.request_repaint();
    }
    /// Returns the released key only after the last exit frame.
    pub fn show(&mut self, ctx: &Context, drawer: bool, body: impl FnOnce(&mut Ui)) -> Option<K> {
        let key = self.active?;
        let id = Id::new(("overlay", key, self.serial));
        let p = palette(ctx);
        let l = look(ctx);
        let screen = ctx.content_rect();
        let frame = if drawer {
            if l.motion.overlays.overlays {
                Presence::sample(ctx, id, !self.closing, D::Normal, D::Normal, 1., 0.)
            } else {
                Presence::overlay(ctx, id, !self.closing, Spring::Smooth, 0.)
            }
        } else {
            Presence::overlay(ctx, id, !self.closing, Spring::Smooth, -10.)
        };
        if !frame.alive {
            self.active = None;
            ctx.request_repaint();
            return Some(key);
        }
        let scrim = area(id.with("scrim"), Z::OverlayHost)
            .fixed_pos(screen.min)
            .default_size(screen.size())
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.painter().rect_filled(
                    screen,
                    tokens::Radius::WINDOW,
                    p.scrim.gamma_multiply(frame.opacity),
                );
                ui.interact(screen, id.with("outside"), Sense::click_and_drag())
            });
        ctx.move_to_top(scrim.response.layer_id);
        ctx.memory_mut(|m| m.set_modal_layer(scrim.response.layer_id));
        let card_layer = self.paint_card(ctx, id, screen, drawer, frame, body);
        ctx.set_sublayer(scrim.response.layer_id, card_layer);
        if scrim.inner.clicked()
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.close(ctx);
        }
        None
    }

    fn paint_card(
        &self,
        ctx: &Context,
        id: Id,
        screen: Rect,
        drawer: bool,
        frame: crate::motion::PresenceFrame,
        body: impl FnOnce(&mut Ui),
    ) -> egui::LayerId {
        let p = palette(ctx);
        let l = look(ctx);
        let (pivot, point, delta) = if drawer {
            (
                egui::Align2::RIGHT_CENTER,
                screen.right_center() - vec2(l.margin, 0.),
                vec2(frame.offset(70. * l.motion.overlays.slide_distance), 0.),
            )
        } else {
            (
                egui::Align2::CENTER_CENTER,
                screen.center(),
                vec2(0., frame.slide_y),
            )
        };
        let radius = (l.rounding + 2.).min(16.);
        let card_id = id.with("card");
        let card_layer = egui::LayerId::new(Z::OverlayHost.order(), card_id);
        let start = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
        let card = area(card_id, Z::OverlayHost)
            .pivot(pivot)
            .fixed_pos(point + delta)
            .sense(Sense::click())
            .show(ctx, |ui| {
                if self.closing {
                    let opacity = ui.opacity();
                    ui.disable();
                    ui.set_opacity(opacity);
                }
                let inner = egui::Frame::new()
                    .fill(p.base)
                    .corner_radius(radius)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(tokens::Space::LG)
                    .show(ui, |ui| {
                        ui.set_max_width((screen.width() - 52.).max(1.));
                        body(ui);
                    });
                let rect = inner.response.rect;
                if drawer {
                    ui.painter().rect_stroke(
                        rect,
                        radius,
                        (1., p.surface1),
                        egui::StrokeKind::Inside,
                    );
                } else {
                    tokens::gradient_border(
                        ui.painter(),
                        rect,
                        radius,
                        l.border.min(2.),
                        p.accent,
                        ScalarTrack::rotation(ctx, l.loop_border),
                    );
                }
            });
        let end = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
        let xform = transform(card.response.rect.center(), frame.scale, Vec2::ZERO);
        blur_layer_range(
            ctx,
            card.response.layer_id,
            start,
            end,
            BlurSpec::new(screen, frame.blur_radius, frame.opacity).with_transform(xform),
        );
        ctx.set_transform_layer(card.response.layer_id, TSTransform::IDENTITY);
        card.response.layer_id
    }
}
struct Entry {
    key: u64,
    until: f64,
    closing: bool,
}
#[derive(Default)]
pub struct ToastStack {
    entries: VecDeque<Entry>,
}
impl ToastStack {
    pub fn push(&mut self, ctx: &Context, key: u64, error: bool) {
        self.entries.push_front(Entry {
            key,
            until: Presence::deadline(ctx, if error { 8. } else { 3. }),
            closing: false,
        });
        self.entries.truncate(3);
        ctx.request_repaint();
    }
    pub fn dismiss(&mut self, ctx: &Context) {
        for e in &mut self.entries {
            if !e.closing {
                e.closing = true;
                ctx.request_repaint();
            }
        }
    }
    pub fn show(&mut self, ctx: &Context, body: impl FnMut(&mut Ui, u64) -> bool) {
        self.show_live(ctx, false, |_| false, body);
    }
    pub fn show_live(
        &mut self,
        ctx: &Context,
        live_visible: bool,
        mut live_body: impl FnMut(&mut Ui) -> bool,
        mut body: impl FnMut(&mut Ui, u64) -> bool,
    ) -> bool {
        let l = look(ctx);
        let mut top = l.bar_height() + 2. * l.margin;
        let mut live_dismissed = false;

        let screen = ctx.content_rect();
        let live_id = Id::new("toast-live-slot");
        let live_frame = Presence::overlay(ctx, live_id, live_visible, Spring::Smooth, -8.);
        if live_frame.alive {
            let point = screen.right_top()
                + vec2(
                    -l.margin + live_frame.offset(44. * l.motion.overlays.slide_distance),
                    top + live_frame.slide_y,
                );
            let card_id = live_id.with("card");
            let card_layer = egui::LayerId::new(Z::ToastStack.order(), card_id);
            let start = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
            let card = area(card_id, Z::ToastStack)
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(point)
                .show(ctx, |ui| {
                    if !live_visible {
                        let opacity = ui.opacity();
                        ui.disable();
                        ui.set_opacity(opacity);
                    }
                    live_body(ui)
                });
            let end = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
            let xform = transform(card.response.rect.center(), live_frame.scale, Vec2::ZERO);
            blur_layer_range(
                ctx,
                card.response.layer_id,
                start,
                end,
                BlurSpec::new(screen, live_frame.blur_radius, live_frame.opacity)
                    .with_transform(xform),
            );
            ctx.set_sublayer(group(Z::ToastStack), card.response.layer_id);
            ctx.set_transform_layer(card.response.layer_id, TSTransform::IDENTITY);
            live_dismissed = card.inner;
            if live_visible {
                top += card.response.rect.height() + l.gap;
            }
        }

        self.entries.retain_mut(|e| {
            e.closing = e.closing || Presence::expired(ctx, e.until);
            let id = Id::new(("toast", e.key));
            let frame = Presence::overlay(ctx, id, !e.closing, Spring::Smooth, -8.);
            if !frame.alive {
                ScalarTrack::forget(ctx, id.with("slot"));
                return false;
            }
            let y = ScalarTrack::sample(ctx, id.with("slot"), top, D::Smooth, Easing::EaseOutCubic);
            let point = screen.right_top()
                + vec2(
                    -l.margin + frame.offset(48. * l.motion.overlays.slide_distance),
                    y + frame.slide_y,
                );
            let card_id = id.with("card");
            let card_layer = egui::LayerId::new(Z::ToastStack.order(), card_id);
            let start = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
            let card = area(card_id, Z::ToastStack)
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(point)
                .show(ctx, |ui| {
                    if e.closing {
                        let opacity = ui.opacity();
                        ui.disable();
                        ui.set_opacity(opacity);
                    }
                    body(ui, e.key)
                });
            let end = ctx.graphics_mut(|g| g.entry(card_layer).next_idx());
            let xform = transform(card.response.rect.center(), frame.scale, Vec2::ZERO);
            blur_layer_range(
                ctx,
                card.response.layer_id,
                start,
                end,
                BlurSpec::new(screen, frame.blur_radius, frame.opacity).with_transform(xform),
            );
            ctx.set_sublayer(group(Z::ToastStack), card.response.layer_id);
            ctx.set_transform_layer(card.response.layer_id, TSTransform::IDENTITY);
            if card.inner {
                e.closing = true;
                ctx.request_repaint();
            }
            if !e.closing {
                top += card.response.rect.height() + l.gap;
            }
            true
        });
        live_dismissed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_order_and_exclusion() {
        assert!(Z::FloatingChrome.order() > Z::WorkspaceStage.order());
        assert!(Z::OverlayHost > Z::ToastStack);
        assert!(Z::Tooltip.order() > Z::OverlayHost.order());
        let mut host = OverlayHost::default();
        assert!(host.open(1));
        assert!(!host.open(2));
        assert_eq!(host.active(), Some(1));
    }
}

#[cfg(test)]
mod interaction {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput, pos2};
    fn input(time: f64, events: Vec<Event>) -> RawInput {
        RawInput {
            time: Some(time),
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800., 600.))),
            ..RawInput::default()
        }
    }
    fn context() -> Context {
        let ctx = Context::default();
        tokens::apply(
            &ctx,
            tokens::Look::default(),
            tokens::Palette::new(true, tokens::Accent::Aurora),
        );
        ctx
    }
    fn press(pressed: bool) -> Event {
        Event::PointerButton {
            pos: pos2(14., 14.),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    #[test]
    fn scrim_blocks_pointer_and_releases_only_after_exit() {
        let ctx = context();
        let mut host = OverlayHost::default();
        assert!(host.open(7));
        let mut frame = |time, events| {
            let mut released = None;
            let output = ctx.run(input(time, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let res = ui.interact(ctx.content_rect(), Id::new("under"), Sense::click());
                    assert!(!res.clicked());
                });
                released = host.show(ctx, false, |ui| {
                    ui.set_width(260.);
                    ui.label("content");
                });
            });
            drop(output);
            (host.active(), released)
        };
        frame(0., vec![]);
        frame(0.4, vec![]);
        frame(0.5, vec![Event::PointerMoved(pos2(14., 14.)), press(true)]);
        assert_eq!(frame(0.6, vec![press(false)]), (Some(7), None));
        assert_eq!(frame(0.61, vec![]), (Some(7), None));
        assert_eq!(frame(1., vec![]), (None, Some(7)));
    }
    #[test]
    fn escape_dismisses_drawer_and_toasts_advance_continuously() {
        let ctx = context();
        let mut host = OverlayHost::default();
        let mut stack = ToastStack::default();
        let mut draw = |time: f64, escape: bool| {
            let mut y = 0.;
            let events = if escape {
                vec![Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]
            } else {
                vec![]
            };
            let output = ctx.run(input(time, events), |ctx| {
                if time.abs() < f64::EPSILON {
                    stack.push(ctx, 1, true);
                    stack.push(ctx, 2, false);
                    host.open(3);
                }
                stack.show(ctx, |ui, key| {
                    if key == 1 {
                        y = ui.max_rect().top();
                    }
                    ui.set_width(200.);
                    ui.label("notice");
                    false
                });
                host.show(ctx, true, |ui| {
                    ui.label("drawer");
                });
            });
            drop(output);
            (y, host.active())
        };
        draw(0., false);
        draw(0.5, false);
        draw(1., true);
        draw(1.01, false);
        let (old, active) = draw(2., false);
        assert_eq!(active, None);
        draw(3.01, false);
        let middle = draw(3.08, false).0;
        let end = draw(3.5, false).0;
        assert!(old > middle && middle > end, "{old} {middle} {end}");
    }
    #[test]
    fn drag_preview_glides_between_zones_and_exits_cleanly() {
        let ctx = context();
        let id = Id::new("drag-anim-test");
        let stage = Rect::from_min_size(pos2(0., 0.), vec2(800., 600.));
        let left = Rect::from_min_size(pos2(10., 10.), vec2(200., 400.));
        let center = Rect::from_min_size(pos2(10., 10.), vec2(400., 400.));

        let step = |t: f64, preview: Option<Rect>| -> Vec<Rect> {
            let output = ctx.run(input(t, vec![]), |ctx| {
                drag(ctx, id, stage, preview, |_| {});
            });
            output
                .shapes
                .into_iter()
                .filter_map(|item| match item.shape {
                    egui::Shape::Rect(r) => Some(r.rect),
                    _ => None,
                })
                .collect()
        };

        // Frame 0 initializes the spring at 95% / opacity 0; frame 1 paints scaled up from 95%.
        let _ = step(0.0, Some(left));
        assert!(drag_preview_alive(&ctx, id));
        let enter1 = step(0.012, Some(left));
        let first = *enter1.first().expect("enter preview rect");
        assert!(
            first.width() >= left.width() * 0.94 && first.width() < left.width() * 0.985,
            "expected enter scale between 94% and 98.5%, got width={}",
            first.width()
        );

        // Settle at full left zone.
        let mut settled = left;
        for i in 1..=25 {
            let rects = step(f64::from(i) * 0.02, Some(left));
            if let Some(&r) = rects.first() {
                settled = r;
            }
        }
        assert!((settled.width() - left.width()).abs() < 2.0);

        // Moving to center glides continuously (not instant jump).
        let mid = step(0.54, Some(center));
        assert!(
            mid[0].width() > left.width() + 5. && mid[0].width() < center.width() - 5.,
            "expected smooth glide, got width={}",
            mid[0].width()
        );

        // Releasing plays exit animation and eventually clears drag_preview_alive.
        for i in 1..=35 {
            let _ = step(0.54 + f64::from(i) * 0.02, None);
        }
        assert!(!drag_preview_alive(&ctx, id));
    }
}

// A busy producer must not force a blocking read or dispatch input against stale IDs.
// Only visible paint commands survive contention. Mesh and text payloads stay shared.
#[derive(Clone)]
struct LastPaint {
    origin: egui::Pos2,
    dark: bool,
    scale_bits: u32,
    atlas_epoch: u64,
    shapes: std::sync::Arc<[egui::epaint::ClippedShape]>,
    _textures: std::sync::Arc<[egui::TextureHandle]>,
}
pub fn retained(ui: &mut Ui, key: impl Hash, ready: bool, draw: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx().clone();
    let key = Id::new(("last-visible", ctx.viewport_id(), key));
    let origin = ui.available_rect_before_wrap().min;
    let dark = palette(&ctx).dark;
    let scale_bits = ctx.pixels_per_point().max(1.0).to_bits();
    if !ready {
        if let Some(last) = ctx.data(|d| d.get_temp::<LastPaint>(key)).filter(|saved| {
            saved.dark == dark
                && saved.scale_bits == scale_bits
                && crate::text::atlas_epoch_live(&ctx, saved.atlas_epoch)
        }) {
            let shift = TSTransform::from_translation(origin - last.origin);
            let clip = ui.clip_rect();
            let opacity = ui.opacity();
            for saved in last.shapes.iter() {
                let mut item = saved.clone();
                item.transform(shift);
                if opacity < 1. {
                    egui::epaint::shape_transform::adjust_colors(&mut item.shape, move |color| {
                        if *color != egui::Color32::PLACEHOLDER {
                            *color = color.gamma_multiply(opacity);
                        }
                    });
                }
                let rect = item.clip_rect.intersect(clip);
                if rect.is_positive() {
                    ui.painter_at(rect).add(item.shape);
                }
            }
            ui.allocate_space(ui.available_size());
            return;
        }
        draw(ui);
        return;
    }
    let opacity = ui.opacity();
    if opacity < 1.
        && ctx
            .data(|d| d.get_temp::<LastPaint>(key))
            .is_some_and(|saved| {
                saved.dark == dark
                    && saved.scale_bits == scale_bits
                    && crate::text::atlas_epoch_live(&ctx, saved.atlas_epoch)
            })
    {
        // Do not replace a complete picture with the clipped edge of a sliding card.
        draw(ui);
        return;
    }
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx().0);
    // On the first animated frame capture at full ink strength, then composite once.
    ui.set_opacity(1.);
    draw(ui);
    ui.set_opacity(opacity);
    let raw_shapes: Vec<egui::epaint::ClippedShape> = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let shapes = list.all_entries().skip(start).cloned().collect();
        if opacity < 1. {
            for i in start..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |item| {
                    egui::epaint::shape_transform::adjust_colors(&mut item.shape, move |color| {
                        if *color != egui::Color32::PLACEHOLDER {
                            *color = color.gamma_multiply(opacity);
                        }
                    });
                });
            }
        }
        shapes
    });
    let shapes = resolve_captured_shapes(&ctx, raw_shapes);
    let textures = pin_shape_textures(&ctx, &shapes);
    let atlas_epoch = crate::text::atlas_epoch(&ctx);
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            LastPaint {
                origin,
                dark,
                scale_bits,
                atlas_epoch,
                shapes,
                _textures: textures,
            },
        );
    });
}
