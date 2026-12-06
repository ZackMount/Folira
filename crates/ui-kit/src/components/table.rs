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
    let bg = if selected {
        if active_focus {
            mix(p.base, p.accent[0], if p.dark { 0.26 } else { 0.16 })
        } else {
            mix(base, p.surface1, 0.55)
        }
    } else if hover {
        mix(base, p.surface0, 0.85)
    } else {
        base
    };
    ui.painter().rect_filled(r, 0., bg);
    if selected {
        let bar_w = if active_focus { 3.0 } else { 2.0 };
        let bar_color = if active_focus { p.accent[0] } else { p.overlay };
        ui.painter().rect_filled(
            Rect::from_min_size(r.min, vec2(bar_w, r.height())),
            0.,
            bar_color,
        );
        if active_focus {
            let line = p.accent[0].gamma_multiply(if p.dark { 0.36 } else { 0.24 });
            ui.painter()
                .line_segment([r.left_top(), r.right_top()], (1., line));
            ui.painter()
                .line_segment([r.left_bottom(), r.right_bottom()], (1., line));
        }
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
