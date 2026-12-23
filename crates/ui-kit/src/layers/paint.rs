//! Immutable paint for a departing surface. The texture pins and the
//! flattened drawing commands must have exactly the same lifetime.
use super::{BlurSpec, blur, pin_shape_textures, resolve_captured_shapes};
use crate::{text, tokens::palette};
use egui::{
    Context, Id, LayerId, Pos2, Rect, Ui, emath::TSTransform, epaint::ClippedShape,
    layers::ShapeIdx,
};
use std::{hash::Hash, sync::Arc};

#[derive(Clone)]
pub(crate) struct PaintSnapshot {
    pub origin: Pos2,
    pub shapes: Arc<[ClippedShape]>,
    textures: Arc<[egui::TextureHandle]>,
    dark: bool,
    scale: u32,
    epoch: u64,
}

impl PaintSnapshot {
    pub fn capture(
        ctx: &Context,
        layer: LayerId,
        start: ShapeIdx,
        origin: Pos2,
        clip: Rect,
    ) -> (ShapeIdx, Self) {
        let (end, raw) = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let shapes = list
                .all_entries()
                .skip(start.0)
                .cloned()
                .map(|mut s| {
                    s.clip_rect = s.clip_rect.intersect(clip);
                    s
                })
                .collect();
            (list.next_idx(), shapes)
        });
        (
            end,
            Self::new(ctx, origin, resolve_captured_shapes(ctx, raw)),
        )
    }

    pub fn new(ctx: &Context, origin: Pos2, shapes: Arc<[ClippedShape]>) -> Self {
        Self {
            origin,
            textures: pin_shape_textures(ctx, &shapes),
            shapes,
            dark: palette(ctx).dark,
            scale: ctx.pixels_per_point().to_bits(),
            epoch: text::atlas_epoch(ctx),
        }
    }

    pub fn compatible(&self, ctx: &Context) -> bool {
        self.scale == ctx.pixels_per_point().to_bits() && self.dark == palette(ctx).dark
    }

    // A frozen animation pins its own glyphs across atlas rotations. Only
    // persistent fallbacks should expire with the shared atlas grace period.
    pub fn fresh(&self, ctx: &Context) -> bool {
        self.compatible(ctx) && text::atlas_epoch_live(ctx, self.epoch)
    }

    /// The whole departing workspace is composited in a single Metal pass.
    pub fn merge(ctx: &Context, pictures: impl Iterator<Item = Self>) -> Option<Self> {
        let mut pieces = pictures.filter(|p| p.compatible(ctx));
        let mut paint = pieces.next()?;
        let Some(second) = pieces.next() else {
            return Some(paint);
        };
        let mut all = paint.shapes.to_vec();
        let mut pins = paint.textures.to_vec();
        for part in std::iter::once(second).chain(pieces) {
            all.extend(part.shapes.iter().cloned());
            for pin in part.textures.iter() {
                if !pins.iter().any(|t| t.id() == pin.id()) {
                    pins.push(pin.clone());
                }
            }
        }
        paint.shapes = all.into();
        paint.textures = pins.into();
        Some(paint)
    }

    pub fn apply(
        &self,
        ctx: &Context,
        layer: LayerId,
        start: ShapeIdx,
        end: ShapeIdx,
        spec: BlurSpec,
    ) {
        // The current snapshot already contains the flattened commands for
        // this range. Reversing mid-blur must not copy the whole layer again.
        blur::composite_range(ctx, layer, start, end, spec, || self.shapes.clone());
    }

    pub fn replay(&self, ui: &Ui, spec: BlurSpec) {
        blur::replay_cached(ui.painter(), &self.shapes, spec);
    }
}

pub(crate) fn forget_retained(ctx: &Context, viewport: egui::ViewportId, key: impl Hash) {
    let id = Id::new(("last-visible", viewport, key));
    ctx.data_mut(|data| data.remove::<PaintSnapshot>(id));
}

/// Busy producers and closing windows replay only paint, never stale controls.
pub fn retained(ui: &mut Ui, key: impl Hash, ready: bool, draw: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx().clone();
    let key = Id::new(("last-visible", ctx.viewport_id(), key));
    let origin = ui.available_rect_before_wrap().min;
    let opacity = ui.opacity();
    if !ready || opacity < 1. {
        let saved = ctx
            .data(|d| d.get_temp::<PaintSnapshot>(key))
            .filter(|s| s.fresh(&ctx));
        if !ready {
            if let Some(last) = saved {
                // The destination painter already supplies the parent's opacity.
                last.replay(
                    ui,
                    BlurSpec::new(ui.clip_rect(), 0., 1.)
                        .with_transform(TSTransform::from_translation(origin - last.origin)),
                );
                ui.allocate_space(ui.available_size());
            } else {
                draw(ui);
            }
            return;
        }
        if saved.is_some() {
            // Don't overwrite the full picture with the edge of a sliding card.
            draw(ui);
            return;
        }
    }
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    ui.set_opacity(1.);
    draw(ui);
    ui.set_opacity(opacity);
    let (end, paint) = PaintSnapshot::capture(&ctx, layer, start, origin, Rect::EVERYTHING);
    if opacity < 1. {
        blur::blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            BlurSpec::new(Rect::EVERYTHING, 0., opacity),
        );
    }
    ctx.data_mut(|d| d.insert_temp(key, paint));
}

/// Limit a composite to the shapes produced by one control. The layer is
/// fixed at entry so nested overlays cannot donate their drawing commands.
pub(crate) struct PaintRange {
    layer: LayerId,
    start: ShapeIdx,
}

impl PaintRange {
    pub fn begin(ui: &Ui) -> Self {
        Self::on_layer(ui.ctx(), ui.layer_id())
    }

    pub fn on_layer(ctx: &Context, layer: LayerId) -> Self {
        Self {
            layer,
            start: ctx.graphics_mut(|g| g.entry(layer).next_idx()),
        }
    }

    pub fn apply(self, ctx: &Context, spec: BlurSpec) {
        let end = ctx.graphics_mut(|g| g.entry(self.layer).next_idx());
        blur::blur_layer_range(ctx, self.layer, self.start, end, spec);
    }

    /// A floating scrollbar resolves its drag after reserving the content
    /// area. Keep just that small foreground range above the late row paint.
    pub fn paint_behind<R>(self, ctx: &Context, draw: impl FnOnce() -> R) -> R {
        let end = ctx.graphics_mut(|g| g.entry(self.layer).next_idx());
        let result = draw();
        ctx.graphics_mut(|g| {
            let list = g.entry(self.layer);
            for idx in self.start.0..end.0 {
                let mut front = ClippedShape {
                    clip_rect: Rect::NOTHING,
                    shape: egui::Shape::Noop,
                };
                list.mutate_shape(ShapeIdx(idx), |s| std::mem::swap(s, &mut front));
                list.add(front.clip_rect, front.shape);
            }
        });
        result
    }

    pub fn present(
        self,
        ctx: &Context,
        clip: Rect,
        frame: crate::motion::PresenceFrame,
        center: Pos2,
        offset: egui::Vec2,
    ) {
        self.apply(
            ctx,
            BlurSpec::new(clip, frame.blur_radius, frame.opacity).with_transform(super::transform(
                center,
                frame.scale,
                offset,
            )),
        );
    }

    // Native egui areas already include the frame's translation in their
    // geometry. Apply only its scale, and never transform hit-testing twice.
    pub fn area(self, ctx: &Context, clip: Rect, frame: crate::motion::PresenceFrame, rect: Rect) {
        let layer = self.layer;
        self.present(ctx, clip, frame, rect.center(), egui::Vec2::ZERO);
        ctx.set_transform_layer(layer, TSTransform::IDENTITY);
    }
}

/// Canvas overlays draw in stationary coordinates.
pub fn canvas_overlay(
    ui: &Ui,
    clip: Rect,
    rect: Rect,
    frame: crate::motion::PresenceFrame,
    draw: impl FnOnce(),
) {
    if !frame.alive {
        return;
    }
    let moving = frame.opacity < 0.999
        || (frame.scale - 1.).abs() > 0.001
        || frame.blur_radius > 0.
        || frame.slide_y.abs() > 0.01;
    let range = moving.then(|| PaintRange::begin(ui));
    draw();
    if let Some(range) = range {
        range.present(
            ui.ctx(),
            clip,
            frame,
            rect.center(),
            egui::vec2(0., frame.slide_y),
        );
    }
}
