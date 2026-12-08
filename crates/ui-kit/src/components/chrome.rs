use crate::{
    components::{Icon, Variant, icon, icon_transformed, tooltip},
    motion::{ScalarTrack, Spring},
    text,
    tokens::{self, Radius, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, CursorIcon, Rect, Response, Sense, StrokeKind, Ui, Vec2, vec2};

/// State-to-state icon button that morphs between `icon_off` and `icon_on` via a 0%->100% spring.
pub fn morph_icon_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    active: bool,
    icon_off: Icon,
    icon_on: Icon,
    label: &str,
    dot: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let (r, res) = ui.allocate_exact_size(Vec2::splat(tokens::BUTTON), Sense::click());
    let track_id = ui.id().with(id_salt);
    let hover = ScalarTrack::hover(
        &ctx,
        track_id.with("hover"),
        res.hovered() || res.has_focus(),
    );
    let press = ScalarTrack::hover(
        &ctx,
        track_id.with("press"),
        res.is_pointer_button_down_on(),
    );
    let morph = ScalarTrack::spring(
        &ctx,
        track_id.with("morph"),
        if active { 1. } else { 0. },
        Spring::Snappy,
    )
    .clamp(0., 1.);
    ui.painter().rect_filled(
        r,
        Radius::CONTROL,
        mix(p.surface0, p.surface1, press * 0.35).gamma_multiply(hover),
    );
    let fg = mix(p.subtext, p.text, hover);
    let box_rect = Rect::from_center_size(r.center(), Vec2::splat(tokens::ICON));
    if morph < 0.99 {
        let a = (1. - morph).clamp(0., 1.);
        icon_transformed(
            ui.painter(),
            box_rect,
            icon_off,
            fg.gamma_multiply(a),
            1. - 0.38 * morph,
            -0.55 * morph,
        );
    }
    if morph > 0.01 {
        let a = morph.clamp(0., 1.);
        icon_transformed(
            ui.painter(),
            box_rect,
            icon_on,
            fg.gamma_multiply(a),
            0.62 + 0.38 * morph,
            0.55 * (1. - morph),
        );
    }
    if dot {
        ui.painter()
            .circle_filled(r.right_top() + vec2(-4., 4.), 3., p.red);
    }
    tooltip(res, label)
}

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

/// Refined compact macOS tag chip used for Smart Filters (6px radius, crisp 1px border).
pub fn filter_chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let text_w = text::measure_line(&ctx, label, TextRole::Caption, selected)
        .width_pt
        .ceil();
    let w = (text_w + 18.).min(ui.max_rect().width().max(32.));
    let h = (text::line_height(&ctx, TextRole::Caption, selected).ceil() + 6.).max(24.);
    let (r, res) = ui.allocate_exact_size(vec2(w, h), Sense::click());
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
