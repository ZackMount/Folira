use crate::{
    components::{Icon, icon},
    motion::ScalarTrack,
    text,
    tokens::{self, TextRole, mix, palette},
};
use egui::{Align, Color32, Id, Rect, Response, Sense, Ui, pos2, vec2};

pub fn share_bar(ui: &mut Ui, ratio: f32, height: f32, label: Option<&str>) -> Response {
    let id = ui.next_auto_id();
    let h = if label.is_some() {
        (text::line_height(ui.ctx(), TextRole::Mono, false).ceil() + 6.).max(height)
    } else {
        height
    };
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    share_at_animated(ui, id, r, ratio, label);
    res
}

pub fn share_at_animated(ui: &Ui, id: Id, r: Rect, ratio: f32, label: Option<&str>) {
    let animated = ScalarTrack::smooth(ui.ctx(), id.with("ratio"), ratio.clamp(0., 1.));
    share_at(ui, r, animated, label);
}

pub fn share_at(ui: &Ui, r: Rect, ratio: f32, label: Option<&str>) {
    let p = palette(ui.ctx());
    let paint = ui.painter();
    paint.rect_filled(r, r.height() / 2., p.surface0);
    let fill = Rect::from_min_size(r.min, vec2(r.width() * ratio.clamp(0., 1.), r.height()));
    if fill.is_positive() {
        tokens::rounded_gradient(
            paint,
            fill,
            fill.height() / 2.,
            p.accent.map(|c| mix(p.surface0, c, 0.44)),
        );
    }
    if let Some(text_str) = label {
        table_cell(ui, r, text_str, p.text, true);
    }
}

pub fn progress_bar(ui: &mut Ui, id: Id, ratio: Option<f32>, height: f32) -> Response {
    let p = palette(ui.ctx());
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let paint = ui.painter();
    let radius = r.height() / 2.;
    paint.rect_filled(r, radius, p.surface0);
    if let Some(target) = ratio {
        let val = ScalarTrack::smooth(ui.ctx(), id.with("progress"), target.clamp(0., 1.));
        let fill = Rect::from_min_size(r.min, vec2(r.width() * val, r.height()));
        if fill.is_positive() {
            tokens::rounded_gradient(paint, fill, radius, p.accent);
        }
    } else {
        let phase = ScalarTrack::phase(ui.ctx(), true, 1.35);
        let seg_w = (r.width() * 0.34).clamp(28., 110.);
        let travel = r.width() + seg_w;
        let left = r.left() - seg_w + travel * phase;
        let fill = Rect::from_min_size(pos2(left, r.top()), vec2(seg_w, r.height())).intersect(r);
        if fill.is_positive() {
            tokens::rounded_gradient(paint, fill, radius, p.accent);
        }
    }
    res
}

pub fn table_header(ui: &Ui, r: Rect) {
    let p = palette(ui.ctx());
    ui.painter().rect_filled(r, 0., p.mantle);
    ui.painter()
        .line_segment([r.left_bottom(), r.right_bottom()], (1., p.surface0));
}

pub fn table_cell(ui: &Ui, r: Rect, text_str: impl std::fmt::Display, color: Color32, right: bool) {
    cell_role(
        ui,
        r,
        text_str,
        color,
        right,
        if right {
            TextRole::Mono
        } else {
            TextRole::Body
        },
    );
}

pub fn table_cell_strikethrough(
    ui: &Ui,
    r: Rect,
    text_str: impl std::fmt::Display,
    color: Color32,
    right: bool,
) {
    fitted(
        ui,
        r,
        &text_str.to_string(),
        CellStyle {
            padding: 6.,
            color,
            right,
            role: if right {
                TextRole::Mono
            } else {
                TextRole::Body
            },
            strikethrough: true,
        },
    );
}

pub fn cell_role(
    ui: &Ui,
    r: Rect,
    text_str: impl std::fmt::Display,
    color: Color32,
    right: bool,
    role: TextRole,
) {
    fitted(
        ui,
        r,
        &text_str.to_string(),
        CellStyle {
            padding: 6.,
            color,
            right,
            role,
            strikethrough: false,
        },
    );
}

pub fn compact_cell(ui: &Ui, r: Rect, text_str: &str, color: Color32, right: bool) {
    fitted(
        ui,
        r,
        text_str,
        CellStyle {
            padding: 3.,
            color,
            right,
            role: TextRole::MonoSmall,
            strikethrough: false,
        },
    );
}

#[derive(Clone, Copy)]
struct CellStyle {
    padding: f32,
    color: Color32,
    right: bool,
    role: TextRole,
    strikethrough: bool,
}

fn fitted(ui: &Ui, cell: Rect, text_str: &str, style: CellStyle) {
    let r = cell.shrink2(vec2(style.padding, 0.));
    if !r.is_positive() {
        return;
    }
    let paint = ui.painter();
    let align = if style.right { Align::Max } else { Align::Min };
    if style.strikethrough {
        text::paint_truncated_strikethrough(
            paint,
            r,
            align,
            text_str,
            style.role,
            false,
            style.color,
        );
    } else {
        text::paint_truncated(paint, r, align, text_str, style.role, false, style.color);
    }
}

pub fn highlighted_cell(ui: &Ui, r: Rect, text_str: &str, ranges: &[std::ops::Range<usize>]) {
    highlighted_cell_styled(ui, r, text_str, ranges, None, false);
}

pub fn highlighted_cell_styled(
    ui: &Ui,
    r: Rect,
    text_str: &str,
    ranges: &[std::ops::Range<usize>],
    color_override: Option<Color32>,
    strikethrough: bool,
) {
    let p = palette(ui.ctx());
    let paint = ui.painter();
    let inner = r.shrink2(vec2(6., 0.));
    let metrics = text::measure_line(ui.ctx(), text_str, TextRole::Body, false);
    let pill_h = (metrics.cap_height_pt + 6.).min(r.height() - 4.);
    // High-contrast translucent match pill + crisp rim so dark-mode hits stand out immediately.
    let pill_bg = mix(p.base, p.highlight, if p.dark { 0.34 } else { 0.28 });
    let pill_border = p.highlight.gamma_multiply(if p.dark { 0.78 } else { 0.58 });
    for (x0, x1) in text::highlight_spans(ui.ctx(), text_str, TextRole::Body, ranges) {
        let left = (inner.left() + x0 - 0.5).max(inner.left());
        let right = (inner.left() + x1 + 0.5).min(inner.right());
        if right > left {
            paint.rect(
                Rect::from_min_max(
                    pos2(left, r.center().y - pill_h / 2.),
                    pos2(right, r.center().y + pill_h / 2.),
                ),
                3.5,
                pill_bg,
                (1., pill_border),
                egui::StrokeKind::Inside,
            );
        }
    }
    let ink = color_override.unwrap_or_else(|| {
        if p.dark {
            mix(p.text, Color32::WHITE, 0.35)
        } else {
            p.text
        }
    });
    if strikethrough {
        text::paint_truncated_strikethrough(
            paint,
            inner,
            Align::Min,
            text_str,
            TextRole::Body,
            false,
            ink,
        );
    } else {
        text::paint_truncated(
            paint,
            inner,
            Align::Min,
            text_str,
            TextRole::Body,
            false,
            ink,
        );
    }
}

pub fn heading_cell(ui: &Ui, r: Rect, label: &str, right: bool) {
    cell_role(
        ui,
        r,
        label,
        palette(ui.ctx()).subtext,
        right,
        TextRole::Caption,
    );
}

pub fn icon_at(ui: &Ui, r: Rect, g: Icon, color: Color32) {
    icon(
        ui.painter(),
        Rect::from_center_size(r.center(), egui::Vec2::splat(tokens::ICON)),
        g,
        color,
    );
}

pub fn table_cell_untruncated(
    painter: &egui::Painter,
    r: Rect,
    text_str: &str,
    color: Color32,
    strikethrough: bool,
) {
    let inner = Rect::from_min_max(pos2(r.left() + 6., r.top()), r.max);
    if strikethrough {
        text::paint_line_strikethrough(
            painter,
            inner,
            Align::Min,
            text_str,
            TextRole::Body,
            false,
            color,
        );
    } else {
        text::paint_line(
            painter,
            inner,
            Align::Min,
            text_str,
            TextRole::Body,
            false,
            color,
        );
    }
}

pub fn column_edge(ui: &Ui, r: Rect, active: bool) {
    let p = palette(ui.ctx());
    ui.painter().line_segment(
        [r.right_top(), r.right_bottom()],
        if active {
            (2., p.accent[0])
        } else {
            (1., p.surface1)
        },
    );
}

/// Subtle edge indicators for a horizontally scrollable column viewport.
pub fn column_pan_edges(painter: &egui::Painter, rect: Rect, left_alpha: f32, right_alpha: f32) {
    let p = palette(painter.ctx());
    let la = left_alpha.clamp(0., 1.);
    if la > 0.01 {
        painter.line_segment(
            [
                pos2(rect.left() + 1., rect.top()),
                pos2(rect.left() + 1., rect.bottom()),
            ],
            (2., p.accent[0].gamma_multiply(0.38 * la)),
        );
    }
    let ra = right_alpha.clamp(0., 1.);
    if ra > 0.01 {
        painter.line_segment(
            [
                pos2(rect.right() - 0.5, rect.top()),
                pos2(rect.right() - 0.5, rect.bottom()),
            ],
            (1., p.surface1.gamma_multiply(0.85 * ra)),
        );
    }
}

/// Interactive macOS-style slim overlay horizontal scrollbar confined to a single column.
/// Returns `true` when the user dragged or clicked to change `offset`.
pub fn column_h_scrollbar(
    ui: &mut Ui,
    id: Id,
    track: Rect,
    offset: &mut f32,
    viewport: f32,
    content: f32,
    active: bool,
) -> bool {
    let max_offset = (content - viewport).max(0.);
    if max_offset <= 1. || track.width() < 24. || !track.is_positive() {
        return false;
    }
    let res = ui
        .interact(track, id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let inner_w = (track.width() - 8.).max(16.);
    let ratio = (viewport / content).clamp(0.12, 1.);
    let thumb_w = (inner_w * ratio).clamp(24., inner_w);
    let travel = (inner_w - thumb_w).max(1.);
    let mut changed = false;
    if res.dragged() {
        let dx = res.drag_delta().x;
        if dx.abs() > 0.01 {
            *offset = (*offset + dx * (max_offset / travel)).clamp(0., max_offset);
            changed = true;
        }
    } else if res.clicked()
        && let Some(pos) = res.interact_pointer_pos()
    {
        let left_min = track.left() + 4.;
        let target_x = (pos.x - left_min - thumb_w * 0.5).clamp(0., travel);
        *offset = (target_x / travel * max_offset).clamp(0., max_offset);
        changed = true;
    }
    let emphasis = ScalarTrack::hover(
        ui.ctx(),
        id.with("emphasis"),
        active || res.hovered() || res.dragged(),
    );
    let bar_h = 3.5 + 1.5 * emphasis;
    let frac = (*offset / max_offset).clamp(0., 1.);
    let thumb_x = track.left() + 4. + frac * travel;
    let thumb = Rect::from_min_size(
        pos2(thumb_x, track.bottom() - bar_h - 2.),
        vec2(thumb_w, bar_h),
    );
    let p = palette(ui.ctx());
    let alpha = if res.dragged() {
        0.90
    } else {
        0.34 + 0.44 * emphasis
    };
    let fill = mix(p.overlay, p.subtext, emphasis).gamma_multiply(alpha);
    ui.painter().rect_filled(thumb, bar_h * 0.5, fill);
    changed
}

pub fn swatch(ui: &Ui, r: Rect, color: Color32) {
    ui.painter().rect_filled(r, 3., color);
}

/// Paint a macOS-style translucent rubber-band marquee box for area/range selection.
pub fn marquee_rect(ui: &Ui, rect: Rect) {
    marquee_rect_alpha(ui, rect, 1.0);
}

/// Paint a translucent rubber-band marquee box modulated by `alpha` (`0.0..=1.0`) for release fades.
pub fn marquee_rect_alpha(ui: &Ui, rect: Rect, alpha: f32) {
    let a = alpha.clamp(0., 1.);
    if a <= 0.002 || (rect.width() < 1. && rect.height() < 1.) {
        return;
    }
    let p = palette(ui.ctx());
    let fill = p.accent[0].gamma_multiply(if p.dark { 0.18 } else { 0.10 } * a);
    let stroke = egui::Stroke::new(
        1_f32,
        p.accent[0].gamma_multiply(if p.dark { 0.72 } else { 0.56 } * a),
    );
    ui.painter()
        .rect(rect, 2., fill, stroke, egui::StrokeKind::Inside);
}
