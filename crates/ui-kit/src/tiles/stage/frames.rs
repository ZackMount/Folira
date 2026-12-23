use super::{Placed, TileId};
use crate::{
    components::{PageAxis, PageFrame, PageTransition},
    layers::{self, BlurSpec, PaintSnapshot},
    motion::{Crossfade, DurationPreset as D, Presence, RectTrack, Spring},
    tiles::WorkspaceTransition,
    tokens::look,
};
use egui::{Id, Rect, Ui, Vec2};

#[derive(Clone)]
struct Picture {
    tile: TileId,
    rect: Rect,
    paint: PaintSnapshot,
}

/// Local layout edits remove individual tiles, independently of page navigation.
#[derive(Clone)]
struct Removed {
    picture: Picture,
    clock: Crossfade,
    behind: bool,
}

impl Removed {
    fn replay(&self, ui: &Ui) -> bool {
        let frame = self.clock.depart(ui.ctx(), 0.94, 0.);
        if !frame.alive || !self.picture.paint.compatible(ui.ctx()) {
            return false;
        }
        let transform = layers::transform(self.picture.rect.center(), frame.scale, Vec2::ZERO);
        self.picture.paint.replay(
            ui,
            BlurSpec::new(ui.clip_rect(), frame.blur_radius, frame.opacity)
                .with_transform(transform),
        );
        true
    }
}

#[derive(Clone, Default)]
struct State {
    stage: Option<Rect>,
    unfinished: bool,
    pictures: Vec<Picture>,
    empty: Option<PaintSnapshot>,
    removed: Vec<Removed>,
    navigation: PageTransition,
}

pub(super) struct Frames {
    state: State,
    page: PageFrame,
    moving: bool,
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
        dragging: bool,
    ) -> Self {
        let ctx = ui.ctx();
        let style = look(ctx);
        let bounds = ui.clip_rect();
        let key = Self::key(ui);
        let mut state = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<State>(key)));
        let resize = dragging || state.stage.replace(bounds).is_some_and(|old| old != bounds);
        let animate = !resize && !style.reduce_motion && style.motion.pages.page_transitions;
        let moving = animate && (topology || state.unfinished);
        state.unfinished = false;
        let gone = |tile: TileId| !placed.iter().any(|p| p.id == tile);
        if !animate || transition.is_some() {
            state.removed.clear();
        } else {
            state.removed.retain(|g| gone(g.picture.tile));
        }
        state.pictures.retain(|picture| {
            if !gone(picture.tile) {
                return false;
            }
            Presence::forget(ctx, Id::new(("tile", picture.tile)).with("presence"));
            true
        });
        let page =
            state
                .navigation
                .begin(ui, bounds, PageAxis::Horizontal, transition, resize, || {
                    state.empty.take().or_else(|| {
                        PaintSnapshot::merge(ctx, state.pictures.drain(..).map(|p| p.paint))
                    })
                });
        state.empty = None;
        if animate && transition.is_none() {
            for picture in state.pictures.drain(..) {
                state.removed.push(Removed {
                    picture,
                    clock: Crossfade::new(ctx, if maximized { D::Smooth } else { D::Normal }),
                    behind: maximized,
                });
            }
        }
        state.pictures.clear();
        state.removed.retain(|g| !g.behind || g.replay(ui));
        if moving || !state.removed.is_empty() || dragging {
            layers::suppress_tooltips(ctx);
        }
        Self {
            state,
            page,
            moving,
        }
    }

    pub fn empty(&mut self, ui: &Ui, draw: impl FnOnce(Rect)) {
        let start = ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
        draw(ui.clip_rect());
        self.state.empty = self.page.finish(ui, start, ui.clip_rect(), None);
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
        let layout =
            RectTrack::spring(&ctx, id.with("layout"), target, self.moving, Spring::Layout);
        self.state.unfinished |= layout != target;
        let width_animating = (layout.width() - target.width()).abs() > 0.5;
        // Keep mesh caches, hit identities and column widths in the layout's
        // own coordinates. PageFrame moves the complete paint exactly once.
        let rect = layout;
        let entry = Presence::arrive(&ctx, id.with("presence"), self.moving && !self.page.moving);
        let layer = ui.layer_id();
        let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        let mut card = ui.new_child(egui::UiBuilder::new().id(id).max_rect(rect));
        card.set_clip_rect(self.page.clip);
        if self.page.moving {
            crate::layers::freeze(&mut card);
        }
        let previous = crate::text::set_layout_animating(&ctx, width_animating);
        draw(&mut card, rect);
        crate::text::set_layout_animating(&ctx, previous);
        if let Some(paint) = self
            .page
            .finish(ui, start, ui.clip_rect(), Some((rect, entry)))
        {
            self.state.pictures.push(Picture { tile, rect, paint });
        }
    }

    pub fn offset(&self) -> egui::Vec2 {
        self.page.offset
    }

    pub fn finish(mut self, ui: &Ui) {
        self.state.removed.retain(|g| g.behind || g.replay(ui));
        ui.ctx()
            .data_mut(|d| d.insert_temp(Self::key(ui), self.state));
    }
}
