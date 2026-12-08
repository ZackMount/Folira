use super::{Interaction, Placed, child};
use crate::tiles::{Intent, Tiles};
use crate::tokens::{self as theme, TextRole, TilePadding, look, palette};
use crate::{
    components::{Icon, icon, icon_button, icon_button_danger, morph_icon_button, tooltip},
    motion::{DurationPreset as D, Easing, Presence, RectTrack, ScalarTrack, Spring},
    text,
};
use egui::{Align, Id, Layout, Pos2, Rect, Sense, Ui, Vec2, vec2};
use std::hash::Hash;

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

impl<P: Copy + Eq + Hash + Send + Sync + 'static> Tiles<P> {
    pub(super) fn card(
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
        ui.painter().rect_filled(rect, l.rounding, p.base);
        let angle = if l.loop_border && !l.reduce_motion && focus > 0. {
            ScalarTrack::rotation(&ctx, true)
        } else {
            std::f32::consts::FRAC_PI_4
        };
        let idle_edge = theme::mix(p.surface1, p.surface2, tile_hover * 0.65);
        let inner = rect.shrink(l.border + 1.);
        let header_h = l.header_height();
        let (header, content) = inner.split_top_bottom_at_y(inner.top() + header_h);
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
        let body_rect = content.shrink(match padding {
            TilePadding::Panel => theme::PAD,
            TilePadding::Flush => 0.,
        });
        let mut sub = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(id.with("body"))
                .max_rect(body_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        // Clip to the full tile interior below the header divider rather than `body_rect` so
        // `TilePadding::Panel` preserves `FOCUS_RING_BLEED` around edge controls.
        sub.set_clip_rect(content.intersect(ui.clip_rect()));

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
            let ctx = ui.ctx().clone();
            let layer = ui.layer_id();
            let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
            let shifted = buttons.translate(vec2(reveal.slide_y, 0.));
            let clip = header.intersect(ui.clip_rect());
            let mut controls_ui = child(
                ui,
                id.with("controls-ui"),
                shifted,
                Layout::right_to_left(Align::Center),
            );
            controls_ui.set_clip_rect(clip);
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
            if reveal.opacity < 0.999 {
                let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                crate::layers::blur_layer_range(
                    &ctx,
                    layer,
                    start,
                    end,
                    crate::layers::BlurSpec::new(clip, reveal.blur_radius, reveal.opacity),
                );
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
                tabs.allocate_exact_size(vec2(width, header.height()), Sense::click_and_drag());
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
}
