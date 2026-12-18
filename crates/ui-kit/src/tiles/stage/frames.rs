use super::{Placed, TileId};
use crate::{
    layers::{BlurSpec, blur_cached_shapes, blur_layer_range, resolve_captured_shapes, transform},
    motion::{Crossfade, DurationPreset as D, Presence, RectTrack, Spring},
    tiles::WorkspaceTransition,
    tokens::look,
};
use egui::{Id, Rect, Ui, Vec2, epaint::ClippedShape, layers::ShapeIdx, vec2};
use std::sync::Arc;

// Retain paint commands only. Re-running a departing panel would also run its input handlers.
#[derive(Clone)]
struct Picture {
    tile: TileId,
    rect: Rect,
    shapes: Arc<[ClippedShape]>,
    // Pin CoreText atlas textures referenced by `shapes` so rapid tile maximize/restore cycles
    // cannot free GPU glyph textures while a background ghost is still fading out.
    textures: Arc<[egui::TextureHandle]>,
}
#[derive(Clone)]
struct Ghost {
    picture: Picture,
    clock: Crossfade,
    travel: f32,
    behind: bool,
}
impl Ghost {
    fn replay(&self, ui: &Ui, stage: Rect) -> bool {
        let frame = self.clock.depart(
            ui.ctx(),
            if self.travel == 0. { 0.94 } else { 1. },
            self.travel,
        );
        if !frame.alive {
            return false;
        }
        let xform = transform(
            self.picture.rect.center(),
            frame.scale,
            vec2(frame.slide_y, 0.),
        );
        blur_cached_shapes(
            ui,
            &self.picture.shapes,
            BlurSpec::new(stage, frame.blur_radius, frame.opacity).with_transform(xform),
        );
        true
    }
}
#[derive(Clone, Default)]
pub(super) struct Frames {
    stage: Option<Rect>,
    continuous: bool,
    moving: bool,
    unfinished: bool,
    pictures: Vec<Picture>,
    ghosts: Vec<Ghost>,
    arrival: Option<(Crossfade, f32)>,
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
        let l = look(ctx);
        let bounds = ui.clip_rect();
        let key = Self::key(ui);
        let mut state = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Self>(key)));
        let dragging = ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::new("divider-active")))
            .is_some();
        let continuous =
            dragging || state.stage != Some(bounds) || !l.motion.pages.page_transitions;
        state.continuous = continuous;
        state.moving = !continuous && (topology || state.unfinished);
        state.unfinished = false;
        state.stage = Some(bounds);
        if continuous {
            state.arrival = None;
            state.ghosts.clear();
        }

        let travel = transition.map_or(0., |t| {
            bounds.width() * 0.18 * t.direction * l.motion.pages.page_travel
        });
        // While the old workspace still dominates, a quick follow-up should
        // change the incoming page without restarting the fade from full ink.
        let redirect =
            state.arrival.is_some() && state.opacity < 0.5 && state.ghosts.iter().any(|g| g.behind);
        if !continuous && transition.is_some() && !redirect {
            state.arrival = Some((Crossfade::new(ctx, D::Smooth), travel));
            // Replace any superseded background workspace ghosts so rapid Cmd+1/2/3/4 switching
            // transitions cleanly between the two latest workspaces without piling up 10+ full-
            // screen offscreen blur passes on one frame.
            state.ghosts.retain(|g| !g.behind);
        }
        state
            .ghosts
            .retain(|g| !placed.iter().any(|p| p.id == g.picture.tile));
        if !continuous && transition.is_some() {
            // Merge all departing workspace tiles into one unified Ghost so switching workspaces
            // executes a single Metal blur pass instead of 3–6 separate per-tile offscreen passes.
            let mut merged_shapes = Vec::new();
            let mut merged_textures: Vec<egui::TextureHandle> = Vec::new();
            for picture in state.pictures.drain(..) {
                if !placed.iter().any(|p| p.id == picture.tile) {
                    ctx.data_mut(|d| {
                        d.remove::<crate::motion::ScalarTrack>(
                            Id::new(("tile", picture.tile)).with("presence"),
                        );
                    });
                    merged_shapes.extend(picture.shapes.iter().cloned());
                    for tex in picture.textures.iter() {
                        if !merged_textures.iter().any(|t| t.id() == tex.id()) {
                            merged_textures.push(tex.clone());
                        }
                    }
                }
            }
            if !merged_shapes.is_empty() {
                state.ghosts.push(Ghost {
                    clock: state.arrival.expect("workspace arrival").0,
                    picture: Picture {
                        tile: TileId(u64::MAX),
                        rect: bounds,
                        shapes: merged_shapes.into(),
                        textures: merged_textures.into(),
                    },
                    travel: -travel,
                    behind: true,
                });
            }
        } else {
            for picture in state.pictures.drain(..) {
                if !continuous && !placed.iter().any(|p| p.id == picture.tile) {
                    ctx.data_mut(|d| {
                        d.remove::<crate::motion::ScalarTrack>(
                            Id::new(("tile", picture.tile)).with("presence"),
                        );
                    });
                    state.ghosts.push(Ghost {
                        clock: Crossfade::new(ctx, if maximized { D::Smooth } else { D::Normal }),
                        picture,
                        travel: -travel,
                        behind: maximized,
                    });
                }
            }
        }
        state.ghosts.retain(|g| !g.behind || g.replay(ui, bounds));
        state.offset = 0.;
        state.opacity = 1.;
        if let Some((clock, distance)) = state.arrival {
            let frame = clock.enter(ctx, distance);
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
        let width_animating = (layout.width() - target.width()).abs() > 0.5;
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
        let prev_anim = crate::text::set_layout_animating(&ctx, width_animating);
        draw(&mut card, rect);
        let _ = crate::text::set_layout_animating(&ctx, prev_anim);
        let capture = !self.continuous && self.opacity >= 0.5;
        let (end, raw_shapes): (ShapeIdx, Option<Vec<ClippedShape>>) = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end = list.next_idx();
            let captured: Option<Vec<ClippedShape>> = capture.then(|| {
                list.all_entries()
                    .skip(start.0)
                    .cloned()
                    .map(|mut s| {
                        s.clip_rect = s.clip_rect.intersect(bounds);
                        s
                    })
                    .collect()
            });
            (end, captured)
        });
        let shapes = raw_shapes.map(|raw| resolve_captured_shapes(&ctx, raw));
        if card_opacity < 0.999 || entry.scale < 0.999 {
            // Keep arriving workspace tiles razor-sharp; only departing ghosts carry optical blur.
            let xform = if entry.scale < 0.999 {
                transform(rect.center(), entry.scale, Vec2::ZERO)
            } else {
                egui::emath::TSTransform::IDENTITY
            };
            blur_layer_range(
                &ctx,
                layer,
                start,
                end,
                BlurSpec::new(bounds, 0.0, card_opacity).with_transform(xform),
            );
        } else {
            ctx.graphics_mut(|g| {
                let list = g.entry(layer);
                for i in start.0..end.0 {
                    list.mutate_shape(ShapeIdx(i), |s| s.clip_rect = s.clip_rect.intersect(bounds));
                }
            });
        }
        if let Some(shapes) = shapes {
            let textures = crate::layers::pin_shape_textures(&ctx, &shapes);
            self.pictures.push(Picture {
                tile,
                rect,
                shapes,
                textures,
            });
        }
    }
    pub fn finish(mut self, ui: &Ui) {
        self.ghosts
            .retain(|g| g.behind || g.replay(ui, ui.clip_rect()));
        ui.ctx().data_mut(|d| d.insert_temp(Self::key(ui), self));
    }
}
