use super::TileId;
use super::{Axis, Intent, Node, Side, Tiles};
use crate::tokens::TilePadding;
use crate::{
    components::{Icon, icon, icon_button, icon_button_danger, morph_icon_button, tooltip},
    layers,
    motion::{DurationPreset as D, Easing, Presence, RectTrack, ScalarTrack, Spring},
    text,
    tokens::{self as theme, TextRole, look, palette},
};
use egui::{Align, Context, CursorIcon, Id, Layout, Pos2, Rect, Sense, Ui, UiBuilder, Vec2, vec2};
use std::hash::Hash;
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
struct Placed<P> {
    id: TileId,
    rect: Rect,
    tabs: Vec<P>,
    active: P,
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
                let handle_hot = ScalarTrack::hover(
                    ui.ctx(),
                    id.with("divider-hot"),
                    res.hovered() || res.dragged(),
                );
                if handle_hot > 0.001 {
                    ui.painter().rect_filled(
                        h.shrink(1.),
                        2.,
                        palette(ui.ctx()).accent[0].gamma_multiply(handle_hot),
                    );
                }
                first.place(ui, a, hidden, id.with(false), out);
                second.place(ui, b, hidden, id.with(true), out);
            }
        }
    }
}
fn target(r: Rect, pos: Pos2) -> (Side, Rect) {
    let t = (pos - r.min) / r.size();
    if t.x < 0.26 {
        (Side::Left, r.split_left_right_at_fraction(0.5).0)
    } else if t.x > 0.74 {
        (Side::Right, r.split_left_right_at_fraction(0.5).1)
    } else if t.y < 0.26 {
        (Side::Top, r.split_top_bottom_at_fraction(0.5).0)
    } else if t.y > 0.74 {
        (Side::Bottom, r.split_top_bottom_at_fraction(0.5).1)
    } else {
        (Side::Center, r)
    }
}
fn primary(ctx: &Context, down: bool) -> Option<Pos2> {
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
fn child(ui: &mut Ui, id: Id, r: Rect, layout: Layout) -> Ui {
    let mut sub = ui.new_child(UiBuilder::new().id_salt(id).max_rect(r).layout(layout));
    sub.set_clip_rect(r.intersect(ui.clip_rect()));
    sub
}

/// Mask the tiny exterior corner spandrels outside a flush tile's bottom rounded arcs so
/// full-bleed panels reach the bottom border cleanly without poking past the outer corners.
fn mask_bottom_outer_corners(painter: &egui::Painter, rect: Rect, radius: f32, bg: egui::Color32) {
    const STEPS: usize = 16;
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    if r <= 0.5 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for (corner, center, start) in [
        (
            rect.left_bottom(),
            rect.left_bottom() + vec2(r, -r),
            std::f32::consts::FRAC_PI_2,
        ),
        (rect.right_bottom(), rect.right_bottom() - vec2(r, r), 0.0),
    ] {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(corner, bg);
        for step in 0..=STEPS {
            let a = start + step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
            mesh.colored_vertex(center + vec2(a.cos(), a.sin()) * r, bg);
        }
        for step in 0..STEPS as u32 {
            mesh.add_triangle(base, base + 1 + step, base + 2 + step);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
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
        if placed.is_empty() {
            text::paint_line(
                ui.painter(),
                r,
                Align::Center,
                labels.empty,
                TextRole::Body,
                false,
                p.subtext,
            );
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
    fn card(
        &mut self,
        ui: &mut Ui,
        id: Id,
        tile: &Placed<P>,
        interaction: &mut Interaction<'_, P>,
        padding: TilePadding,
        body: &mut impl FnMut(P, &mut Ui),
    ) {
        let ctx = ui.ctx().clone();
        let l = look(&ctx);
        let p = palette(&ctx);
        let rect = tile.rect;
        let hovered_tile = ui.rect_contains_pointer(rect);
        let tile_hover = ScalarTrack::hover(&ctx, id.with("tile-hover"), hovered_tile);
        let focus = ScalarTrack::sample(
            &ctx,
            id.with("focus"),
            f32::from(self.focused() == Some(tile.active)),
            D::Slow,
            Easing::EaseOutCubic,
        );
        theme::shadow(ui.painter(), rect);
        ui.painter()
            .rect_filled(rect, l.rounding, p.base.gamma_multiply(0.95));
        let angle = if l.loop_border && !l.reduce_motion && focus > 0. {
            ScalarTrack::rotation(&ctx, true)
        } else {
            std::f32::consts::FRAC_PI_4
        };
        let idle_edge = theme::mix(p.surface1, p.surface2, tile_hover * 0.65);
        let inner = rect.shrink(l.border + 1.);
        let (header, content) = inner.split_top_bottom_at_y(inner.top() + theme::HEADER);
        if focus > 0.001 {
            let wash = p.accent[0].gamma_multiply(if p.dark { 0.10 } else { 0.055 } * focus);
            let top_r = (l.rounding - l.border - 1.).max(0.).round() as u8;
            ui.painter().rect_filled(
                header.expand2(vec2(0., 0.5)),
                egui::CornerRadius {
                    nw: top_r,
                    ne: top_r,
                    sw: 0,
                    se: 0,
                },
                wash,
            );
        }
        self.header(ui, id, header, tile, focus, interaction);
        ui.painter().line_segment(
            [header.left_bottom(), header.right_bottom()],
            (theme::LINE, p.surface0),
        );
        let mut sub = child(
            ui,
            id.with("body"),
            content.shrink(match padding {
                TilePadding::Panel => theme::PAD,
                TilePadding::Flush => 0.,
            }),
            Layout::top_down(Align::Min),
        );

        body(tile.active, &mut sub);
        if padding == TilePadding::Flush && l.rounding > l.border + 1. {
            mask_bottom_outer_corners(ui.painter(), rect, l.rounding, p.crust);
        }
        if l.dim > 0. {
            ui.painter().rect_filled(
                inner,
                l.rounding,
                p.crust.gamma_multiply(l.dim * (1. - focus)),
            );
        }
        // Paint the rounded gradient border after body so crisp arcs always frame the tile.
        theme::gradient_border(
            ui.painter(),
            rect,
            l.rounding,
            l.border,
            p.accent.map(|c| theme::mix(idle_edge, c, focus)),
            angle,
        );
    }
    fn controls(
        &self,
        ui: &mut Ui,
        id: Id,
        header: Rect,
        tile: &Placed<P>,
        interaction: &mut Interaction<'_, P>,
    ) -> Rect {
        let control_width = 3. * theme::BUTTON + 2.;
        let controls = self.focused() == Some(tile.active) || ui.rect_contains_pointer(tile.rect);
        let reveal = Presence::hover_reveal(ui.ctx(), id.with("controls"), controls);
        let buttons = Rect::from_min_size(
            header.right_top() - vec2(control_width, 0.),
            vec2(control_width, header.height()),
        );
        if reveal.alive {
            let shifted = buttons.translate(vec2(reveal.slide_y, 0.));
            let mut controls_ui = child(
                ui,
                id.with("controls-ui"),
                shifted,
                Layout::right_to_left(Align::Center),
            );
            controls_ui.set_clip_rect(header.intersect(ui.clip_rect()));
            controls_ui.multiply_opacity(reveal.opacity);
            if !controls {
                let op = controls_ui.opacity();
                controls_ui.disable();
                controls_ui.set_opacity(op);
            }
            controls_ui.spacing_mut().item_spacing.x = 1.;
            if icon_button_danger(&mut controls_ui, Icon::Close, interaction.labels.close).clicked()
            {
                interaction.actions.push(Intent::Close(tile.active));
            }
            if icon_button(
                &mut controls_ui,
                Icon::Detach,
                interaction.labels.detach,
                false,
            )
            .clicked()
            {
                interaction.actions.push(Intent::Detach(tile.active));
            }
            let hint = if self.maximized() {
                interaction.labels.restore
            } else {
                interaction.labels.maximize
            };
            if morph_icon_button(
                &mut controls_ui,
                id.with("max-morph"),
                self.maximized(),
                Icon::Expand,
                Icon::Restore,
                hint,
                false,
            )
            .clicked()
            {
                interaction.actions.push(Intent::Maximize(tile.active));
            }
        }
        if reveal.opacity > 0.001 {
            Rect::from_min_max(header.min, buttons.left_bottom())
        } else {
            header
        }
    }
    fn header(
        &mut self,
        ui: &mut Ui,
        id: Id,
        header: Rect,
        tile: &Placed<P>,
        focus: f32,
        interaction: &mut Interaction<'_, P>,
    ) {
        let p = palette(ui.ctx());
        let tabs_rect = self.controls(ui, id, header, tile, interaction);
        let mut tabs = child(
            ui,
            id.with("tabs"),
            tabs_rect,
            Layout::left_to_right(Align::Center),
        );
        tabs.spacing_mut().item_spacing.x = 0.;
        let origin = tabs_rect.min;
        let mut active_tab_rect = None;
        let tab_count = tile.tabs.len().max(1) as f32;
        let max_tab_w = (tabs_rect.width() / tab_count).max(40.);
        for &panel in &tile.tabs {
            let (caption, glyph) = (interaction.describe)(panel);
            let natural_w =
                text::measure_line(ui.ctx(), caption, TextRole::Body, panel == tile.active)
                    .width_pt
                    .ceil()
                    + 42.;
            let width = natural_w
                .min(max_tab_w)
                .min(tabs.available_width().max(32.));
            let (tab, res) =
                tabs.allocate_exact_size(vec2(width, theme::HEADER), Sense::click_and_drag());
            let active = panel == tile.active;
            if active {
                active_tab_rect = Some(tab);
            }
            let hover = ScalarTrack::hover(ui.ctx(), res.id.with("tab-hover"), res.hovered());
            let icon_color = if active {
                theme::mix(p.subtext, p.accent[0], focus)
            } else {
                theme::mix(p.overlay, p.subtext, hover)
            };
            let paint = tabs
                .painter()
                .with_clip_rect(tab.intersect(tabs.clip_rect()));
            let center = tab.left_center() + vec2(theme::ICON, 0.);
            icon(
                &paint,
                Rect::from_center_size(center, Vec2::splat(theme::ICON)),
                glyph,
                icon_color,
            );
            let mut label = tab;
            label.min.x = center.x + theme::ICON - 2.;
            label.max.x = (tab.right() - 6.).max(label.min.x + 1.);
            let fg = if active {
                p.text
            } else {
                theme::mix(p.overlay, p.text, hover)
            };
            let label_clip = paint.with_clip_rect(label.intersect(paint.clip_rect()));
            text::paint_truncated(
                &label_clip,
                label,
                Align::Min,
                caption,
                TextRole::Body,
                active,
                fg,
            );
            if res.clicked() {
                self.focus(panel);
            }
            if res.middle_clicked() {
                interaction.actions.push(Intent::Close(panel));
            }
            if res.double_clicked() {
                interaction.actions.push(Intent::Maximize(panel));
            }
            if let Some(pos) = interaction.press.filter(|&pos| tab.contains(pos)) {
                interaction.dragging = Some((panel, pos));
            }
            tooltip(res, caption);
        }
        if let Some(active_rect) = active_tab_rect {
            paint_tab_indicator(
                &tabs,
                id,
                header,
                origin,
                active_rect,
                tile.tabs.len() > 1,
                focus,
            );
        }
    }
    fn drop_target(
        &mut self,
        ctx: &Context,
        key: Id,
        r: Rect,
        placed: &[Placed<P>],
        interaction: &mut Interaction<'_, P>,
    ) {
        let drag_id = key.with("drag");
        let l = look(ctx);
        let mut dragging = interaction.dragging;
        let mut drew_drag = false;
        if let Some((panel, start)) = dragging {
            let release = primary(ctx, false);
            let released = release.is_some();
            if let Some(pos) = release.or_else(|| ctx.pointer_interact_pos())
                && pos.distance(start) > ctx.options(|o| o.input_options.max_click_dist)
            {
                let (caption, _glyph) = (interaction.describe)(panel);
                let mut drop_rect = None;
                let over = placed.iter().find(|t| t.rect.contains(pos));
                if let Some(tile) = over
                    && let Some(&other) = tile.tabs.iter().find(|&&x| x != panel)
                {
                    let (side, preview) = target(tile.rect, pos);
                    drop_rect = Some(preview.shrink(l.border));
                    if released {
                        self.relocate(panel, other, side);
                    }
                } else if released && !r.contains(pos) {
                    interaction.actions.push(Intent::Detach(panel));
                }
                drew_drag = true;
                layers::drag(
                    ctx,
                    drag_id,
                    r,
                    if released { None } else { drop_rect },
                    |ui| {
                        if !released {
                            let rect = Rect::from_min_size(pos + vec2(14., 16.), vec2(160., 26.));
                            let mut label = child(
                                ui,
                                drag_id.with("label"),
                                rect,
                                Layout::left_to_right(Align::Center),
                            );
                            crate::components::badge(
                                &mut label,
                                caption,
                                crate::tokens::Tone::Accent,
                            );
                        }
                    },
                );
            }
            if released || !ctx.input(|i| i.pointer.primary_down()) {
                dragging = None;
            }
        }
        if !drew_drag && layers::drag_preview_alive(ctx, drag_id) {
            layers::drag(ctx, drag_id, r, None, |_| {});
        }
        ctx.data_mut(|d| {
            if let Some(panel) = dragging {
                d.insert_temp(drag_id, panel);
            } else {
                d.remove::<(P, Pos2)>(drag_id);
            }
        });
    }
}
fn paint_tab_indicator(
    tabs: &Ui,
    id: Id,
    header: Rect,
    origin: Pos2,
    active_rect: Rect,
    multi_tab: bool,
    focus: f32,
) {
    let p = palette(tabs.ctx());
    let l = look(tabs.ctx());
    if multi_tab {
        let tracked = RectTrack::spring(
            tabs.ctx(),
            id.with("tab-indicator"),
            active_rect.translate(-origin.to_vec2()),
            true,
            Spring::Smooth,
        )
        .translate(origin.to_vec2());
        tabs.painter().line_segment(
            [tracked.left_bottom(), tracked.right_bottom()],
            (l.border.max(2.), p.accent[0]),
        );
    } else if focus > 0.01 {
        let bar_w = (active_rect.width() - 16.).max(20.) * focus;
        let bar = Rect::from_min_size(
            egui::pos2(active_rect.left() + 8., header.bottom() - 2.0),
            vec2(bar_w, 2.0),
        );
        tabs.painter()
            .rect_filled(bar, 1.0, p.accent[0].gamma_multiply(focus));
    }
}
struct Interaction<'a, P> {
    labels: Labels<'a>,
    describe: &'a dyn Fn(P) -> (&'static str, Icon),
    dragging: Option<(P, Pos2)>,
    press: Option<Pos2>,
    actions: Vec<Intent<P>>,
}
