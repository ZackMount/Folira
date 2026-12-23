use super::TileId;
use super::{Axis, Intent, Node, Tiles};
use crate::tokens::TilePadding;
use crate::{
    components::Icon,
    motion::{ScalarTrack, Spring},
    text,
    tokens::{self as theme, TextRole, look, palette},
};
use egui::{Align, Context, Id, Layout, Pos2, Rect, Sense, Ui, UiBuilder, Vec2, vec2};
use std::hash::Hash;

mod card;
mod dividers;
use dividers::Dividers;
mod drop;
mod frames;

use frames::Frames;

#[derive(Clone, Copy)]
pub struct Labels<'a> {
    pub application: &'a str,
    pub maximize: &'a str,
    pub restore: &'a str,
    pub detach: &'a str,
    pub dock: &'a str,
    pub close: &'a str,
    pub empty: &'a str,
}

pub(super) struct Placed<P> {
    pub(super) id: TileId,
    pub(super) rect: Rect,
    pub(super) tabs: Vec<P>,
    pub(super) active: P,
}

pub(super) struct Interaction<'a, P> {
    pub(super) labels: Labels<'a>,
    pub(super) describe: &'a dyn Fn(P) -> (&'static str, Icon),
    pub(super) dragging: Option<(P, Pos2)>,
    pub(super) press: Option<Pos2>,
    pub(super) actions: Vec<Intent<P>>,
}

fn cut(r: Rect, axis: Axis, size: f32, gap: f32) -> (Rect, Rect, Rect) {
    match axis {
        Axis::Across => {
            let (a, rest) = r.split_left_right_at_x(r.left() + size);
            let (handle, b) = rest.split_left_right_at_x(rest.left() + gap);
            (a, handle, b)
        }
        Axis::Down => {
            let (a, rest) = r.split_top_bottom_at_y(r.top() + size);
            let (handle, b) = rest.split_top_bottom_at_y(rest.top() + gap);
            (a, handle, b)
        }
    }
}

impl<P: Copy + Eq + Hash> Node<P> {
    fn minimum(&self, hidden: &[P], gap: f32) -> Vec2 {
        match self {
            Self::Tabs { .. } => vec2(theme::MIN_TILE_W, theme::MIN_TILE_H),
            Self::Split {
                first,
                second,
                axis,
                ..
            } => {
                if first.visible(hidden).is_none() {
                    return second.minimum(hidden, gap);
                }
                if second.visible(hidden).is_none() {
                    return first.minimum(hidden, gap);
                }
                let a = first.minimum(hidden, gap);
                let b = second.minimum(hidden, gap);
                match axis {
                    Axis::Across => vec2(a.x + b.x + gap, a.y.max(b.y)),
                    Axis::Down => vec2(a.x.max(b.x), a.y + b.y + gap),
                }
            }
        }
    }

    fn place(
        &mut self,
        gap: f32,
        r: Rect,
        hidden: &[P],
        id: Id,
        out: &mut Vec<Placed<P>>,
        dividers: &Dividers,
    ) {
        match self {
            Self::Tabs {
                id: tile_id,
                items,
                active,
            } => {
                if let Some(active) = std::iter::once(&*active)
                    .chain(items.iter())
                    .copied()
                    .find(|x| !hidden.contains(x))
                {
                    out.push(Placed {
                        id: *tile_id,
                        rect: r,
                        tabs: items
                            .iter()
                            .copied()
                            .filter(|p| !hidden.contains(p))
                            .collect(),
                        active,
                    });
                }
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                if first.visible(hidden).is_none() {
                    second.place(gap, r, hidden, id.with(true), out, dividers);
                    return;
                }
                if second.visible(hidden).is_none() {
                    first.place(gap, r, hidden, id.with(false), out, dividers);
                    return;
                }
                let dim = usize::from(*axis == Axis::Down);
                let room = r.size()[dim] - gap;
                let low = first.minimum(hidden, gap)[dim];
                let high = (room - second.minimum(hidden, gap)[dim]).max(low);
                if let Some(center) = dividers.center(id, dim) {
                    *ratio = (center - r.min[dim] - gap * 0.5).clamp(low, high) / room;
                }
                let (a, _, b) = cut(r, *axis, (room * *ratio).clamp(low, high), gap);
                first.place(gap, a, hidden, id.with(false), out, dividers);
                second.place(gap, b, hidden, id.with(true), out, dividers);
            }
        }
    }
}

fn paint_divider(ui: &Ui, h: Rect, axis: Axis, hot: f32, drag: f32) {
    if hot <= 0.001 {
        return;
    }
    let full = h.shrink((h.size().min_elem() * 0.25).min(1.));
    if !full.is_positive() {
        return;
    }
    let span_scale = egui::lerp(0.40..=1.0, hot);
    let size = match axis {
        Axis::Across => {
            let thick = egui::lerp(full.width().min(1.0)..=full.width(), hot);
            vec2(thick, (full.height() * span_scale).max(thick))
        }
        Axis::Down => {
            let thick = egui::lerp(full.height().min(1.0)..=full.height(), hot);
            vec2((full.width() * span_scale).max(thick), thick)
        }
    };
    let bar = Rect::from_center_size(full.center(), size);
    let radius = (size.min_elem() * 0.5).min(2.5);
    let alpha = egui::lerp(0.82..=1.0, drag) * hot;
    ui.painter().rect_filled(
        bar,
        radius,
        palette(ui.ctx()).accent[0].gamma_multiply(alpha),
    );
}

pub(super) fn primary(ctx: &Context, down: bool) -> Option<Pos2> {
    ctx.input(|i| {
        i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                ..
            } if *pressed == down => Some(*pos),
            _ => None,
        })
    })
}

pub(super) fn child(ui: &mut Ui, id: Id, r: Rect, layout: Layout) -> Ui {
    let mut sub = ui.new_child(UiBuilder::new().id_salt(id).max_rect(r).layout(layout));
    sub.set_clip_rect(r.intersect(ui.clip_rect()));
    sub
}

impl<P: Copy + Eq + Hash + Send + Sync + 'static> Tiles<P> {
    fn place_visible(
        &mut self,
        index: usize,
        gap: f32,
        r: Rect,
        key: Id,
        dividers: &Dividers,
    ) -> Vec<Placed<P>> {
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let mut placed = vec![];
        let space = &mut self.spaces[index];
        if let Some(root) = &mut space.root
            && let Some(active) = space.focus
        {
            let tile_id = root.identity(active);
            if space.max.is_some() {
                placed.push(Placed {
                    id: tile_id,
                    rect: r,
                    tabs: vec![active],
                    active,
                });
            } else if (r.size() - root.minimum(&hidden, gap)).min_elem() < 0. {
                let mut tabs = vec![];
                root.collect(&mut tabs);
                tabs.retain(|x| !hidden.contains(x));
                placed.push(Placed {
                    id: tile_id,
                    rect: r,
                    tabs,
                    active,
                });
            } else {
                root.place(gap, r, &hidden, key, &mut placed, dividers);
            }
        }
        placed
    }

    /// Lay out an offscreen workspace using the same split constraints as the next paint.
    pub fn content_size_in(
        &mut self,
        ctx: &Context,
        bounds: Rect,
        workspace: usize,
        panel: P,
        padding: TilePadding,
    ) -> Option<Vec2> {
        let style = look(ctx);
        let tile = self
            .place_visible(workspace, style.gap, bounds, Id::NULL, &Dividers::default())
            .into_iter()
            .find(|t| t.active == panel)?;
        let (_, _, content) = card::regions(tile.rect, style);
        let body = card::body_rect(content, padding);
        body.is_positive().then(|| body.size())
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        labels: Labels<'_>,
        describe: impl Fn(P) -> (&'static str, Icon),
        padding: impl Fn(P) -> TilePadding,
        mut body: impl FnMut(P, &mut Ui),
    ) -> Vec<Intent<P>> {
        let ctx = ui.ctx().clone();
        let r = ui.available_rect_before_wrap();
        ui.set_clip_rect(r);
        let p = palette(&ctx);
        let key = ui.id().with(("space", self.current_key()));
        let dividers = Dividers::begin(ui, key);
        let mut placed = self.place_visible(self.current, look(&ctx).gap, r, key, &dividers);
        let drag_id = key.with("drag");
        let dragging = ctx.data(|d| d.get_temp::<(P, Pos2)>(drag_id));

        let mut interaction = Interaction {
            labels,
            describe: &describe,
            press: primary(&ctx, true)
                .filter(|&pos| !dividers.dragging() && ctx.layer_id_at(pos) == Some(ui.layer_id())),
            dragging,
            actions: vec![],
        };
        if let Some(pos) = interaction.press
            && let Some(tile) = placed.iter().rev().find(|t| t.rect.contains(pos))
        {
            self.focus(tile.active);
        }
        placed.sort_by_key(|tile| {
            (
                self.maximized() && self.focused() == Some(tile.active),
                self.focused() == Some(tile.active),
            )
        });
        let mut frames = Frames::begin(
            ui,
            self.transition.take(),
            std::mem::take(&mut self.layout_animate),
            &placed,
            self.maximized(),
            dividers.dragging(),
        );
        if placed.is_empty() {
            frames.empty(ui, |area| {
                text::paint_line(
                    ui.painter(),
                    area,
                    Align::Center,
                    labels.empty,
                    TextRole::Body,
                    false,
                    p.subtext,
                );
            });
        }
        for tile in &mut placed {
            let id = Id::new(("tile", tile.id));
            frames.draw(ui, tile.id, tile.rect, |ui, rect| {
                tile.rect = rect;
                self.card(
                    ui,
                    id,
                    tile,
                    &mut interaction,
                    padding(tile.active),
                    &mut body,
                );
            });
            tile.rect = tile.rect.translate(frames.offset());
        }
        frames.finish(ui);
        dividers.finish(ui, key, self.spaces[self.current].root.as_ref(), &placed);
        self.drop_target(&ctx, key, r, &placed, &mut interaction);
        self.windows_ui(
            &ctx,
            labels,
            &describe,
            &padding,
            &mut body,
            &mut interaction.actions,
        );
        interaction.actions
    }
}
