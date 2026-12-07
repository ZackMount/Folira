use super::{
    Color32, Id, Rect, Response, ScalarTrack, Sense, TextRole, Ui, mix, palette, text, tokens, vec2,
};
use egui::{Align, pos2};

pub fn share_bar(ui: &mut Ui, ratio: f32, height: f32, label: Option<&str>) -> Response {
    let id = ui.next_auto_id();
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    share_at_animated(ui, id, r, ratio, label);
    res
}
pub fn share_at_animated(ui: &Ui, id: Id, r: Rect, ratio: f32, label: Option<&str>) {
    let animated = ScalarTrack::smooth(ui.ctx(), id.with("ratio"), ratio.clamp(0., 1.));
    share_at(ui, r, animated, label);
}
pub fn share_at(ui: &Ui, r: Rect, ratio: f32, label: Option<&str>) {
    let p = palette(ui.ctx());
    let paint = ui.painter_at(r);
    paint.rect_filled(r, r.height() / 2., p.surface0);
    let fill = Rect::from_min_size(r.min, vec2(r.width() * ratio.clamp(0., 1.), r.height()));
    if fill.is_positive() {
        tokens::rounded_gradient(
            &paint,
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
    let paint = ui.painter_at(r);
    let radius = r.height() / 2.;
    paint.rect_filled(r, radius, p.surface0);
    if let Some(target) = ratio {
        let val = ScalarTrack::smooth(ui.ctx(), id.with("progress"), target.clamp(0., 1.));
        let fill = Rect::from_min_size(r.min, vec2(r.width() * val, r.height()));
        if fill.is_positive() {
            tokens::rounded_gradient(&paint, fill, radius, p.accent);
        }
    } else {
        let phase = ScalarTrack::phase(ui.ctx(), true, 1.35);
        let seg_w = (r.width() * 0.34).clamp(28., 110.);
        let travel = r.width() + seg_w;
        let left = r.left() - seg_w + travel * phase;
        let fill = Rect::from_min_size(pos2(left, r.top()), vec2(seg_w, r.height())).intersect(r);
        if fill.is_positive() {
            tokens::rounded_gradient(&paint, fill, radius, p.accent);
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
fn row_pill_rect(r: Rect) -> Rect {
    Rect::from_min_max(
        pos2(r.left() + 3., r.top() + 1.),
        pos2(
            (r.right() - 3.).max(r.left() + 6.),
            (r.bottom() - 1.).max(r.top() + 2.),
        ),
    )
}

fn paint_selection_chrome(
    painter: &egui::Painter,
    r: Rect,
    p: tokens::Palette,
    active_focus: bool,
    velocity_norm: f32,
) {
    let base_pill = row_pill_rect(r);
    let v = velocity_norm.clamp(-1., 1.);
    let stretch = v.abs();
    let pill = if v >= 0. {
        Rect::from_min_max(
            pos2(base_pill.left(), base_pill.top()),
            pos2(
                base_pill.right(),
                (base_pill.bottom() + stretch).min(r.bottom()),
            ),
        )
    } else {
        Rect::from_min_max(
            pos2(base_pill.left(), (base_pill.top() - stretch).max(r.top())),
            pos2(base_pill.right(), base_pill.bottom()),
        )
    };
    let radius = 5.5_f32;
    // Keep synced selections in inactive panes (e.g. Disk Tree synced from Treemap) clearly
    // highlighted over both `p.base` and `p.mantle` zebra rows, while active focus stays bolder.
    let (bg, stroke) = if active_focus {
        (
            mix(p.base, p.accent[0], if p.dark { 0.26 } else { 0.16 }),
            egui::Stroke::new(
                1.5_f32,
                p.accent[0].gamma_multiply(if p.dark { 0.76 } else { 0.72 }),
            ),
        )
    } else {
        (
            mix(p.base, p.accent[0], if p.dark { 0.19 } else { 0.13 }),
            egui::Stroke::new(
                1.25_f32,
                p.accent[0].gamma_multiply(if p.dark { 0.52 } else { 0.48 }),
            ),
        )
    };
    painter.rect(pill, radius, bg, stroke, egui::StrokeKind::Inside);
}

pub struct ListBackdrop {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub row_h: f32,
    pub visible: std::ops::Range<usize>,
    pub primary: Option<usize>,
    pub active_focus: bool,
}

/// Paint zebra stripes for visible rows and a critically-damped gliding macOS selection pill
/// behind the row text.
pub fn list_backdrop(ui: &Ui, id: Id, spec: &ListBackdrop) {
    let p = palette(ui.ctx());
    let painter = ui.painter();
    for i in spec.visible.clone() {
        let r = Rect::from_min_size(
            pos2(spec.left, spec.top + i as f32 * spec.row_h),
            vec2(spec.width, spec.row_h),
        );
        let base = if i.is_multiple_of(2) {
            p.mantle
        } else {
            p.base
        };
        painter.rect_filled(r, 0., base);
    }
    let glide_id = id.with("sel-glide");
    let Some(primary) = spec.primary else {
        ScalarTrack::forget(ui.ctx(), glide_id);
        return;
    };
    let target_y = primary as f32 * spec.row_h;
    let viewport_h = if ui.clip_rect().height().is_finite() {
        ui.clip_rect().height()
    } else {
        spec.visible.len() as f32 * spec.row_h
    };
    let max_jump = (viewport_h * 0.85).clamp(spec.row_h * 4., spec.row_h * 14.);
    let frame = ScalarTrack::glide_list_selection(ui.ctx(), glide_id, target_y, max_jump);
    let sel_rect = Rect::from_min_size(
        pos2(spec.left, spec.top + frame.y),
        vec2(spec.width, spec.row_h),
    );
    if sel_rect.intersects(ui.clip_rect()) {
        paint_selection_chrome(painter, sel_rect, p, spec.active_focus, frame.velocity_norm);
    }
}

pub fn forget_list_selection(ctx: &egui::Context, id: Id) {
    ScalarTrack::forget(ctx, id.with("sel-glide"));
}

/// Paint per-row hover tint or additional multi-selection highlight on top of [`list_backdrop`].
pub fn table_row_overlay(ui: &Ui, r: Rect, hover: bool, extra_selected: bool, active_focus: bool) {
    let p = palette(ui.ctx());
    if extra_selected {
        paint_selection_chrome(ui.painter(), r, p, active_focus, 0.);
    } else if hover {
        let alpha = if p.dark { 0.55 } else { 0.65 };
        ui.painter()
            .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
    }
}

pub fn table_row(ui: &Ui, r: Rect, index: usize, hover: bool, selected: bool) {
    table_row_focused(ui, r, index, hover, selected, true);
}
pub fn table_row_focused(
    ui: &Ui,
    r: Rect,
    index: usize,
    hover: bool,
    selected: bool,
    active_focus: bool,
) {
    let p = palette(ui.ctx());
    let base = if index.is_multiple_of(2) {
        p.mantle
    } else {
        p.base
    };
    ui.painter().rect_filled(r, 0., base);
    if selected {
        paint_selection_chrome(ui.painter(), r, p, active_focus, 0.);
    } else if hover {
        let alpha = if p.dark { 0.55 } else { 0.65 };
        ui.painter()
            .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
    }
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
pub fn cell_role(
    ui: &Ui,
    r: Rect,
    text_str: impl std::fmt::Display,
    color: Color32,
    right: bool,
    role: TextRole,
) {
    fitted(ui, r, 6., &text_str.to_string(), color, right, role);
}
pub fn compact_cell(ui: &Ui, r: Rect, text_str: &str, color: Color32, right: bool) {
    fitted(ui, r, 3., text_str, color, right, TextRole::MonoSmall);
}
fn fitted(
    ui: &Ui,
    cell: Rect,
    padding: f32,
    text_str: &str,
    color: Color32,
    right: bool,
    role: TextRole,
) {
    let r = cell.shrink2(vec2(padding, 0.));
    if !r.is_positive() {
        return;
    }
    let paint = ui.painter_at(cell);
    text::paint_truncated(
        &paint,
        r,
        if right { Align::Max } else { Align::Min },
        text_str,
        role,
        false,
        color,
    );
}
pub fn highlighted_cell(ui: &Ui, r: Rect, text_str: &str, ranges: &[std::ops::Range<usize>]) {
    let p = palette(ui.ctx());
    let paint = ui.painter_at(r);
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
    let ink = if p.dark {
        mix(p.text, Color32::WHITE, 0.35)
    } else {
        p.text
    };
    text::paint_truncated(
        &paint,
        inner,
        Align::Min,
        text_str,
        TextRole::Body,
        false,
        ink,
    );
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
pub fn icon_at(ui: &Ui, r: Rect, g: super::Icon, color: Color32) {
    super::icon(
        &ui.painter_at(r),
        Rect::from_center_size(r.center(), egui::Vec2::splat(tokens::ICON)),
        g,
        color,
    );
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
pub fn swatch(ui: &Ui, r: Rect, color: Color32) {
    ui.painter().rect_filled(r, 3., color);
}

/// Paint a macOS-style translucent rubber-band marquee box for area/range selection.
pub fn marquee_rect(ui: &Ui, rect: Rect) {
    if rect.width() < 1. && rect.height() < 1. {
        return;
    }
    let p = palette(ui.ctx());
    let fill = p.accent[0].gamma_multiply(if p.dark { 0.18 } else { 0.10 });
    let stroke = egui::Stroke::new(
        1_f32,
        p.accent[0].gamma_multiply(if p.dark { 0.72 } else { 0.56 }),
    );
    ui.painter()
        .rect(rect, 2., fill, stroke, egui::StrokeKind::Inside);
}
