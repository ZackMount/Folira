use super::{PageAxis, PageGhost, captures, page_clip_rect, replay_page_ghost};
use crate::{
    layers::{self, BlurSpec, PaintSnapshot},
    motion::{Crossfade, PageChange},
    tokens::look,
};
use egui::{Id, Rect, Ui, Vec2, layers::ShapeIdx, vec2};

/// One host for page navigation. A tiled workspace can supply its individual
/// card captures lazily, so it doesn't need a second full-window copy per pass.
#[derive(Default, Clone)]
pub(crate) struct PageTransition {
    outgoing: Option<(usize, PageGhost)>,
}

#[derive(Clone, Copy)]
pub(crate) struct PageFrame {
    pub offset: Vec2,
    pub clip: Rect,
    pub moving: bool,
    opacity: f32,
    blur: f32,
    capture: bool,
}

impl PageTransition {
    pub fn begin(
        &mut self,
        ui: &Ui,
        stage: Rect,
        axis: PageAxis,
        change: Option<PageChange>,
        resize: bool,
        previous: impl FnOnce() -> Option<PaintSnapshot>,
    ) -> PageFrame {
        let ctx = ui.ctx();
        let style = look(ctx);
        let enabled =
            !style.reduce_motion && style.motion.pages.page_transitions && stage.is_positive();
        if !enabled
            || resize
            || self
                .outgoing
                .as_ref()
                .is_some_and(|(_, g)| !g.paint.compatible(ctx))
        {
            self.outgoing = None;
        } else if let Some(change) = change {
            let current = self.outgoing.as_ref().and_then(|(source, ghost)| {
                let frame = ghost.clock.enter(ctx, 1.);
                (frame.progress < 1.).then_some((*source, ghost, frame))
            });
            let next = match current {
                Some((source, ghost, _)) if source == change.to => {
                    Some((ghost.clock.reverse(ctx), ghost.travel))
                }
                // Coalesce a third destination while the original page is
                // dominant. A skipped page should never flash at full opacity.
                Some((_, _, frame)) if frame.opacity < 0.5 => None,
                _ => {
                    let span = match axis {
                        PageAxis::Horizontal => vec2(stage.width(), 0.),
                        PageAxis::Vertical => vec2(0., stage.height()),
                    };
                    Some(Crossfade::page(ctx, change, span))
                }
            };
            if let Some((clock, travel)) = next {
                self.outgoing = previous().filter(|p| p.compatible(ctx)).map(|paint| {
                    (
                        change.from,
                        PageGhost {
                            paint,
                            clock,
                            travel: -travel,
                            list: false,
                        },
                    )
                });
            }
        }
        let mut offset = Vec2::ZERO;
        let mut opacity = 1.;
        let mut blur = 0.;
        if let Some((_, ghost)) = &self.outgoing {
            let frame = ghost.clock.enter(ctx, 1.);
            if frame.progress >= 1. {
                self.outgoing = None;
            } else {
                layers::suppress_tooltips(ctx);
                let clip = page_clip_rect(ui.clip_rect(), stage, Some(axis));
                replay_page_ghost(ui, stage.min, clip, ghost);
                offset = -ghost.travel * frame.slide_y;
                opacity = frame.opacity;
                blur = frame.blur_radius;
            }
        }
        let moving = self.outgoing.is_some();
        PageFrame {
            offset,
            clip: page_clip_rect(ui.clip_rect(), stage, moving.then_some(axis)),
            moving,
            opacity,
            blur,
            capture: enabled,
        }
    }
}

impl PageFrame {
    /// Capture before applying opacity. The outgoing copy has no widgets.
    pub fn finish(
        self,
        ui: &Ui,
        start: ShapeIdx,
        stage: Rect,
        local: Option<(Rect, crate::motion::PresenceFrame)>,
    ) -> Option<PaintSnapshot> {
        let ctx = ui.ctx();
        let layer = ui.layer_id();
        let (end, paint) = if self.capture {
            // Tiles lay out in moving coordinates. Mark the same logical
            // origin as a stationary form when these roles reverse.
            let origin = if local.is_some() {
                stage.min + self.offset
            } else {
                stage.min
            };
            let (end, paint) = PaintSnapshot::capture(ctx, layer, start, origin, self.clip);
            (end, Some(paint))
        } else {
            (ctx.graphics_mut(|g| g.entry(layer).next_idx()), None)
        };
        // The child already clips settled content. Avoid traversing the
        // entire paint list twice when there is no visual transform.
        if !self.moving
            && local.is_none_or(|(_, entry)| entry.opacity >= 0.999 && entry.scale >= 0.999)
        {
            return paint;
        }
        let mut spec = BlurSpec::new(self.clip, self.blur, self.opacity);
        if let Some((bounds, entry)) = local {
            spec.opacity *= entry.opacity;
            if entry.scale < 0.999 {
                spec = spec.with_transform(layers::transform(
                    bounds.center(),
                    entry.scale,
                    Vec2::ZERO,
                ));
            }
        } else {
            // Tiled layouts already follow the moving geometry. Forms keep
            // their measured bounds and keyboard focus in destination space.
            spec = spec.with_transform(egui::emath::TSTransform::from_translation(self.offset));
        }
        if let Some(picture) = &paint {
            picture.apply(ctx, layer, start, end, spec);
        } else {
            layers::blur_layer_range(ctx, layer, start, end, spec);
        }
        paint
    }
}

#[derive(Default, Clone)]
pub(super) struct State {
    page: Option<usize>,
    width: Option<f32>,
    last: Option<PaintSnapshot>,
    transition: PageTransition,
}

pub(super) fn slide<R>(
    ui: &mut Ui,
    id: Id,
    page: usize,
    axis: PageAxis,
    stage: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    let mut history = captures::take::<State>(&ctx, id);
    let change = history
        .page
        .replace(page)
        .and_then(|from| PageChange::between(from, page));
    // Native sheets automatically fit their height during navigation.
    // A live width change, however, must never replay a stale layout.
    let resize = history
        .width
        .replace(stage.width())
        .is_some_and(|w| (w - stage.width()).abs() > 0.5);
    let frame = history
        .transition
        .begin(ui, stage, axis, change, resize, || history.last.take());
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let result = super::page_content(ui, id.with(("page-body", page)), stage, frame.clip, body);
    history.last = frame.finish(ui, start, stage, None);
    if frame.moving || history.last.is_some() {
        captures::save(&ctx, id, history);
    } else {
        captures::clear::<State>(&ctx, id);
    }
    result
}
