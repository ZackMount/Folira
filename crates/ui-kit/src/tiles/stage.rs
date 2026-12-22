use super::TileId;
use super::{Axis, Intent, Node, Tiles};
use crate::tokens::TilePadding;
use crate::{
    components::Icon,
    motion::{ScalarTrack, Spring},
    text,
    tokens::{self as theme, TextRole, look, palette},
};
use egui::{Align, Context, CursorIcon, Id, Layout, Pos2, Rect, Sense, Ui, UiBuilder, Vec2, vec2};
use std::hash::Hash;

mod card;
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

    fn place(&mut self, ui: &mut Ui, r: Rect, hidden: &[P], id: Id, out: &mut Vec<Placed<P>>) {
        let gap = look(ui.ctx()).gap;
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
                    second.place(ui, r, hidden, id.with(true), out);
                    return;
                }
                if second.visible(hidden).is_none() {
                    first.place(ui, r, hidden, id.with(false), out);
                    return;
                }
                let dim = usize::from(*axis == Axis::Down);
                let room = r.size()[dim] - gap;
                let low = first.minimum(hidden, gap)[dim];
                let high = (room - second.minimum(hidden, gap)[dim]).max(low);
                let size = (room * *ratio).clamp(low, high);
                let (_, h, _) = cut(r, *axis, size, gap);
                let res = ui
                    .interact(h.expand(1.), id, Sense::drag())
                    .on_hover_cursor(if dim == 0 {
                        CursorIcon::ResizeHorizontal
                    } else {
                        CursorIcon::ResizeVertical
                    });
                let ctx = ui.ctx();
                let capture = id.with("resize");
                if let Some(pos) = primary(ctx, true)
                    && h.expand(1.).contains(pos)
                    && ctx.layer_id_at(pos) == Some(ui.layer_id())
                {
                    ctx.data_mut(|d| d.insert_temp(capture, pos[dim] - h.center()[dim]));
                }
                if let Some(offset) = ctx.data(|d| d.get_temp::<f32>(capture)) {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(Id::new("divider-active"), true));
                    let release = primary(ctx, false);
                    if let Some(pos) = release.or_else(|| ctx.pointer_interact_pos()) {
                        *ratio =
                            ((pos[dim] - offset - r.min[dim] - gap / 2.).clamp(low, high)) / room;
                        ctx.request_repaint();
                    }
                    if release.is_some() || !ctx.input(|i| i.pointer.primary_down()) {
                        ctx.data_mut(|d| d.remove::<f32>(capture));
                    }
                }
                let (a, h, b) = cut(r, *axis, (room * *ratio).clamp(low, high), gap);
                let dragging = ctx.data(|d| d.get_temp::<f32>(capture)).is_some();
                let active = res.hovered() || res.dragged() || dragging;
                let handle_hot = ScalarTrack::spring_from(
                    ui.ctx(),
                    id.with("divider-hot"),
                    0.,
                    f32::from(active),
                    Spring::Scroll,
                )
                .clamp(0., 1.);
                let drag_hot = ScalarTrack::spring_from(
                    ui.ctx(),
                    id.with("divider-drag"),
                    0.,
                    f32::from(dragging),
                    Spring::Snappy,
                )
                .clamp(0., 1.);
                paint_divider(ui, h, *axis, handle_hot, drag_hot);
                first.place(ui, a, hidden, id.with(false), out);
                second.place(ui, b, hidden, id.with(true), out);
            }
        }
    }
}

fn paint_divider(ui: &Ui, h: Rect, axis: Axis, hot: f32, drag: f32) {
    if hot <= 0.001 {
        return;
    }
    let full = h.shrink(1.);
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
        let l = look(&ctx);
        let p = palette(&ctx);
        let hidden: Vec<_> = self.windows.iter().map(|w| w.panel).collect();
        let actions = vec![];
        let key = ui.id().with(("space", self.current));
        let mut placed = vec![];
        let space = &mut self.spaces[self.current];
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
            } else if (r.size() - root.minimum(&hidden, l.gap)).min_elem() < 0. {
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
                root.place(ui, r, &hidden, key, &mut placed);
            }
        }
        let drag_id = key.with("drag");
        let dragging = ctx.data(|d| d.get_temp::<(P, Pos2)>(drag_id));

        let mut interaction = Interaction {
            labels,
            describe: &describe,
            press: primary(&ctx, true).filter(|&pos| ctx.layer_id_at(pos) == Some(ui.layer_id())),
            dragging,
            actions,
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
        }
        frames.finish(ui);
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
