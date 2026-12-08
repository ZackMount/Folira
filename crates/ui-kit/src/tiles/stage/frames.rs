use super::{Placed, TileId};
use crate::{
    layers::transform,
    motion::{DurationPreset as D, Presence, RectTrack, Spring},
    tiles::WorkspaceTransition,
};
use egui::{
    Color32, Id, Rect, Ui, Vec2,
    epaint::{ClippedShape, shape_transform},
    layers::ShapeIdx,
    vec2,
};
use std::sync::Arc;

// Retain paint commands only. Re-running a departing panel would also run its input handlers.
#[derive(Clone)]
struct Picture {
    tile: TileId,
    rect: Rect,
    shapes: Arc<[ClippedShape]>,
    // Pin CoreText atlas textures referenced by `shapes` so rapid tile maximize/restore cycles
    // cannot free GPU glyph textures while a background ghost is still fading out.
    _textures: Arc<[egui::TextureHandle]>,
}
#[derive(Clone)]
struct Ghost {
    picture: Picture,
    id: Id,
    travel: f32,
    behind: bool,
}
impl Ghost {
    fn replay(&self, ui: &Ui, stage: Rect) -> bool {
        let frame = Presence::depart(
            ui.ctx(),
            self.id,
            if self.behind { D::Smooth } else { D::Normal },
            if self.travel == 0. { 0.94 } else { 1. },
            self.travel,
        );
        if !frame.alive {
            return false;
        }
        let transform = transform(
            self.picture.rect.center(),
            frame.scale,
            vec2(frame.slide_y, 0.),
        );
        for original in self.picture.shapes.iter() {
            let mut shape = original.clone();
            shape.transform(transform);
            shape_transform::adjust_colors(&mut shape.shape, move |c| {
                if *c != Color32::PLACEHOLDER {
                    *c = c.gamma_multiply(frame.opacity);
                }
            });
            ui.painter()
                .with_clip_rect(stage.intersect(shape.clip_rect))
                .add(shape.shape);
        }
        true
    }
}
#[derive(Clone, Default)]
pub(super) struct Frames {
    stage: Option<Rect>,
    continuous: bool,
    moving: bool,
    unfinished: bool,
    epoch: u64,
    pictures: Vec<Picture>,
    ghosts: Vec<Ghost>,
    arrival: Option<(Id, f32)>,
    offset: f32,
    opacity: f32,
}
impl Frames {
    fn key(ui: &Ui) -> Id {
        ui.id().with("stage-paint")
    }
    pub fn begin<P>(
        ui: &Ui,
        transition: Option<WorkspaceTransition>,
        topology: bool,
        placed: &[Placed<P>],
        maximized: bool,
    ) -> Self {
        let ctx = ui.ctx();
        let bounds = ui.clip_rect();
        let key = Self::key(ui);
        let mut state = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Self>(key)));
        let dragging = ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::new("divider-active")))
            .is_some();
        let continuous = dragging || state.stage != Some(bounds);
        state.continuous = continuous;
        state.moving = !continuous && (topology || state.unfinished);
        state.unfinished = false;
        state.stage = Some(bounds);
        if continuous {
            state.arrival = None;
            state.ghosts.clear();
        }
        state.epoch += 1;
        let epoch = key.with(state.epoch);
        let travel = transition.map_or(0., |t| bounds.width() * 0.18 * t.direction);
        if transition.is_some() {
            state.arrival = Some((epoch.with("enter"), travel));
        }
        state
            .ghosts
            .retain(|g| !placed.iter().any(|p| p.id == g.picture.tile));
        for picture in state.pictures.drain(..) {
            if !continuous && !placed.iter().any(|p| p.id == picture.tile) {
                ctx.data_mut(|d| {
                    d.remove::<crate::motion::ScalarTrack>(
                        Id::new(("tile", picture.tile)).with("presence"),
                    );
                });
                state.ghosts.push(Ghost {
                    id: epoch.with(picture.tile),
                    picture,
                    travel: -travel,
                    behind: transition.is_some() || maximized,
                });
            }
        }
        state.ghosts.retain(|g| !g.behind || g.replay(ui, bounds));
        state.offset = 0.;
        state.opacity = 1.;
        if let Some((id, distance)) = state.arrival {
            let frame = Presence::sample(ctx, id, true, D::Smooth, D::Smooth, 1., distance);
            state.offset = frame.slide_y;
            state.opacity = frame.opacity;
            if frame.progress >= 1. {
                state.arrival = None;
            }
        }
        if state.arrival.is_some() || state.moving || !state.ghosts.is_empty() || dragging {
            crate::layers::suppress_tooltips(ctx);
        }
        state
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui,
        tile: TileId,
        target: Rect,
        draw: impl FnOnce(&mut Ui, Rect),
    ) {
        let id = Id::new(("tile", tile));
        let ctx = ui.ctx().clone();
        let bounds = ui.clip_rect();
        let layout =
            RectTrack::spring(&ctx, id.with("layout"), target, self.moving, Spring::Layout);
        self.unfinished |= layout != target;
        let rect = layout.translate(vec2(self.offset, 0.));
        let entry = Presence::arrive(
            &ctx,
            id.with("presence"),
            self.moving && self.arrival.is_none(),
        );
        let layer = ui.layer_id();
        let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        let mut card = ui.new_child(egui::UiBuilder::new().id(id).max_rect(rect));
        card.set_clip_rect(bounds);
        let card_opacity = self.opacity * entry.opacity;
        if self.arrival.is_some() {
            let opacity = card.opacity();
            card.disable();
            card.set_opacity(opacity);
        }
        // Render at full opacity so captured `Picture` snapshots always retain crisp full-ink
        // colors even if the user immediately re-triggers maximize/restore mid-fade.
        draw(&mut card, rect);
        let capture = !self.continuous;
        let shapes = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end = list.next_idx();
            let captured: Option<Arc<[ClippedShape]>> = capture.then(|| {
                list.all_entries()
                    .skip(start.0)
                    .cloned()
                    .map(|mut s| {
                        s.clip_rect = s.clip_rect.intersect(bounds);
                        s
                    })
                    .collect()
            });
            if entry.scale < 1. {
                list.transform_range(
                    start,
                    end,
                    transform(rect.center(), entry.scale, Vec2::ZERO),
                );
            }
            for i in start.0..end.0 {
                list.mutate_shape(ShapeIdx(i), |s| s.clip_rect = s.clip_rect.intersect(bounds));
            }
            if card_opacity < 1. {
                for i in start.0..end.0 {
                    list.mutate_shape(ShapeIdx(i), |s| {
                        shape_transform::adjust_colors(&mut s.shape, move |c| {
                            if *c != Color32::PLACEHOLDER {
                                *c = c.gamma_multiply(card_opacity);
                            }
                        });
                    });
                }
            }
            captured
        });
        if let Some(shapes) = shapes {
            let textures = crate::text::snapshot_textures(&ctx, &shapes);
            self.pictures.push(Picture {
                tile,
                rect,
                shapes,
                _textures: textures,
            });
        }
    }
    pub fn finish(mut self, ui: &Ui) {
        self.ghosts
            .retain(|g| g.behind || g.replay(ui, ui.clip_rect()));
        ui.ctx().data_mut(|d| d.insert_temp(Self::key(ui), self));
    }
}
