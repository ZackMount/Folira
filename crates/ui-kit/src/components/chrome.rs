use crate::{
    components::{Icon, Variant, icon, icon_transformed, tooltip},
    motion::{ScalarTrack, Spring},
    text,
    tokens::{Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, CursorIcon, Rect, Response, Sense, StrokeKind, Ui, Vec2, vec2};

/// Draw an icon that smoothly rotates between `0` and `target_angle_rad` via a 0%->100% spring.
pub fn rotated_icon_at(
    ui: &Ui,
    rect: Rect,
    id_salt: impl std::hash::Hash,
    active: bool,
    which: Icon,
    color: Color32,
    target_angle_rad: f32,
) {
    rotated_icon_on(
        ui.painter(),
        ui.id().with(id_salt),
        rect,
        active,
        which,
        color,
        target_angle_rad,
    );
}

pub fn rotated_icon_on(
    painter: &egui::Painter,
    id: egui::Id,
    rect: Rect,
    active: bool,
    which: Icon,
    color: Color32,
    target_angle_rad: f32,
) {
    let angle = ScalarTrack::spring(
        painter.ctx(),
        id,
        if active { target_angle_rad } else { 0. },
        Spring::Snappy,
    );
    icon_transformed(painter, rect, which, color, 1., angle);
}

fn chip_height(ui: &Ui) -> f32 {
    (text::line_height(ui.ctx(), TextRole::Caption, true).ceil() + 6.).max(24.)
}

pub fn filter_chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let w =
        super::pill_width(ui.ctx(), label, TextRole::Caption).min(ui.max_rect().width().max(32.));
    let (r, res) = ui.allocate_exact_size(vec2(w, chip_height(ui)), Sense::click());
    paint_chip(ui, label, selected, r, res)
}

/// Large collections use equal columns so offscreen items need no text
/// layout. Every chip still has a navigation rect, even outside the clip.
pub fn filter_chip_flow<'a, K: std::hash::Hash>(
    ui: &mut Ui,
    items: impl ExactSizeIterator<Item = (K, &'a str, bool)>,
    mut visit: impl FnMut(&Ui, usize, Rect, Option<Response>),
) {
    let gap = Space::XS;
    let width = ui.available_width().max(1.);
    let h = chip_height(ui);
    let columns = ((width + gap) / (4. * h + gap)).floor().max(1.);
    let uniform =
        (items.len() > super::MAX_MEASURED_LABELS).then(|| ((width + gap) / columns - gap).floor());
    let id = ui.make_persistent_id("filter-chips");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(gap);
        for (i, (key, label, selected)) in items.enumerate() {
            let w = uniform.unwrap_or_else(|| {
                super::pill_width(ui.ctx(), label, TextRole::Caption).min(width)
            });
            let (_, rect) = ui.allocate_space(vec2(w, h));
            let button = ui.is_rect_visible(rect).then(|| {
                let res = ui.interact(rect, id.with(key), Sense::click());
                paint_chip(ui, label, selected, rect, res)
            });
            visit(ui, i, rect, button);
        }
    });
}

fn paint_chip(ui: &Ui, label: &str, selected: bool, r: Rect, res: Response) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let text_w = text::measure_line(&ctx, label, TextRole::Caption, selected)
        .width_pt
        .ceil();
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(&ctx, res.id.with("hot"), res.hovered());
    let active = ScalarTrack::spring(
        &ctx,
        res.id.with("sel"),
        if selected { 1. } else { 0. },
        Spring::Snappy,
    )
    .clamp(0., 1.);
    let accent_style = p.tone(Tone::Accent);
    let idle_bg = mix(p.mantle, p.surface0, hover * 0.85);
    let bg = mix(idle_bg, accent_style.bg, active);
    let edge = mix(
        mix(p.surface0, p.surface1, hover),
        accent_style.border,
        active,
    );
    let fg = mix(mix(p.subtext, p.text, hover), accent_style.fg, active);
    let paint = ui.painter();
    paint.rect(
        r.shrink(0.5),
        Radius::CONTROL,
        bg,
        (1., edge),
        StrokeKind::Inside,
    );
    let inner = r.shrink2(vec2(6., 0.));
    if text_w > inner.width() {
        let clipped = paint.with_clip_rect(inner.intersect(paint.clip_rect()));
        text::paint_truncated(
            &clipped,
            inner,
            Align::Min,
            label,
            TextRole::Caption,
            selected,
            fg,
        );
        tooltip(res, label)
    } else {
        text::paint_line(
            paint,
            r,
            Align::Center,
            label,
            TextRole::Caption,
            selected,
            fg,
        );
        res
    }
}

/// Balanced fixed-width action button with centered SF Symbol + label for Inspector grids.
pub fn action_button_fill(
    ui: &mut Ui,
    which: Icon,
    label: &str,
    variant: Variant,
    width: f32,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let strong = variant == Variant::Primary;
    let btn_h = (text::line_height(&ctx, TextRole::Caption, strong).ceil() + 10.).max(28.);
    let (r, res) = ui.allocate_exact_size(vec2(width.max(48.), btn_h), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(&ctx, res.id.with("hot"), res.hovered());
    let press = ScalarTrack::hover(&ctx, res.id.with("press"), res.is_pointer_button_down_on());
    let danger = p.tone(Tone::Danger);
    let (bg, hot, edge, fg) = match variant {
        Variant::Primary => (
            p.accent[0],
            mix(p.accent[0], p.text, 0.12),
            p.accent[0],
            p.on_accent,
        ),
        Variant::Secondary => (
            mix(p.mantle, p.surface0, 0.65),
            p.surface0,
            mix(p.surface0, p.surface1, 0.65 + hover * 0.35),
            p.text,
        ),
        Variant::Ghost => (
            Color32::TRANSPARENT,
            p.surface0,
            Color32::TRANSPARENT,
            p.subtext,
        ),
        Variant::Danger => (
            danger.bg,
            mix(danger.bg, p.red, 0.14),
            danger.border,
            danger.fg,
        ),
    };
    let fill = mix(mix(bg, hot, hover), p.surface1, press * 0.18);
    let paint = ui.painter();
    paint.rect(
        r.shrink(0.5),
        Radius::CONTROL,
        fill,
        (1., edge),
        StrokeKind::Inside,
    );
    let label_w = text::measure_line(&ctx, label, TextRole::Caption, strong)
        .width_pt
        .ceil();
    let icon_w = 13.;
    let gap = 5.;
    let pad_x = 8.;
    let avail_label = (r.width() - pad_x * 2. - icon_w - gap).max(8.);
    let truncated = label_w > avail_label;
    let start_x = if truncated {
        r.left() + pad_x
    } else {
        r.center().x - (icon_w + gap + label_w) * 0.5
    };
    let icon_rect = Rect::from_center_size(
        egui::pos2(start_x + icon_w * 0.5, r.center().y),
        Vec2::splat(icon_w),
    );
    icon(paint, icon_rect, which, fg);
    let text_rect = Rect::from_min_max(
        egui::pos2(start_x + icon_w + gap, r.top()),
        egui::pos2(
            (r.right() - pad_x).max(start_x + icon_w + gap + 1.),
            r.bottom(),
        ),
    );
    let clipped = paint.with_clip_rect(text_rect.intersect(paint.clip_rect()));
    if truncated {
        text::paint_truncated(
            &clipped,
            text_rect,
            Align::Min,
            label,
            TextRole::Caption,
            strong,
            fg,
        );
        tooltip(res, label)
    } else {
        text::paint_line(
            &clipped,
            text_rect,
            Align::Min,
            label,
            TextRole::Caption,
            strong,
            fg,
        );
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Look, Palette, apply};
    #[test]
    fn large_chip_flow_keeps_navigation_geometry_and_paints_only_visible_buttons() {
        let ctx = egui::Context::default();
        let look = Look::default();
        apply(&ctx, look, Palette::new(false, look.accent));
        for width in [168., 296., 643.] {
            let mut rects: Vec<Rect> = Vec::new();
            let mut visible = Vec::new();
            let last = 4999;
            for end in [false, true] {
                let offset = if end { rects[last].bottom() - 240. } else { 0. };
                let response = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 300.))),
                        ..Default::default()
                    },
                    |ctx| {
                        rects.clear();
                        visible.clear();
                        egui::CentralPanel::default().show(ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .vertical_scroll_offset(offset)
                                .show(ui, |ui| {
                                    egui::Frame::NONE
                                        .inner_margin(egui::Margin::same(
                                            crate::tokens::FOCUS_RING_BLEED as i8,
                                        ))
                                        .show(ui, |ui| {
                                            filter_chip_flow(
                                                ui,
                                                (0..5000).map(|i| {
                                                    (
                                                        i,
                                                        "Long label · 特别长的自定义名称 12345",
                                                        i == last,
                                                    )
                                                }),
                                                |_, i, rect, button| {
                                                    rects.push(rect);
                                                    if let Some(res) = button {
                                                        assert_eq!(rect, res.rect);
                                                        visible.push(i);
                                                    }
                                                },
                                            );
                                        });
                                });
                        });
                    },
                );
                assert_ne!(response.shapes.len(), 0);
                assert_eq!(rects.len(), last + 1);
                assert!(visible.len() < 100);
                assert_eq!(visible.contains(&last), end);
                assert_eq!(visible.contains(&0), !end);
                for pair in rects.windows(2) {
                    assert!(!pair[0].intersects(pair[1]));
                }
            }
        }
    }
}
