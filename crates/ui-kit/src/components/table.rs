use super::{Id, Rect, ScalarTrack, Ui, mix, palette, tokens, vec2};
use crate::motion::{SelectionPresence, SelectionPresenceSample, SingleHandoff, Spring};
use egui::pos2;

mod cells;

pub use cells::{
    cell_role, column_edge, column_h_scrollbar, column_pan_edges, compact_cell, heading_cell,
    highlighted_cell, highlighted_cell_styled, icon_at, marquee_rect, marquee_rect_alpha,
    paint_highlighted_text, paint_spotlight, progress_bar, share_at, share_at_animated, share_bar,
    swatch, table_cell, table_cell_strikethrough, table_cell_untruncated, table_header,
};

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
    appear: f32,
) {
    let t = appear.clamp(0., 1.);
    if t <= 0.002 {
        return;
    }
    let base_pill = row_pill_rect(r);
    let v = velocity_norm.clamp(-1., 1.);
    let stretch = v.abs();
    let inset_x = (1. - t) * 8.0;
    let inset_y = (1. - t) * 2.5;
    let stretched = if v >= 0. {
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
    let pill = stretched.shrink2(vec2(inset_x, inset_y));
    if !pill.is_positive() {
        return;
    }
    let radius = 5.5_f32;
    // Keep synced selections in inactive panes (e.g. Disk Tree synced from Treemap) clearly
    // highlighted over both `p.base` and `p.mantle` zebra rows, while active focus stays bolder.
    let (bg, border_w, border_col) = if active_focus {
        (
            mix(p.base, p.accent[0], if p.dark { 0.26 } else { 0.16 }),
            1.5_f32,
            p.accent[0].gamma_multiply(if p.dark { 0.76 } else { 0.72 }),
        )
    } else {
        (
            mix(p.base, p.accent[0], if p.dark { 0.19 } else { 0.13 }),
            1.25_f32,
            p.accent[0].gamma_multiply(if p.dark { 0.52 } else { 0.48 }),
        )
    };
    painter.rect(
        pill,
        radius,
        bg.gamma_multiply(t),
        egui::Stroke::new(border_w, border_col.gamma_multiply(t)),
        egui::StrokeKind::Inside,
    );
}

pub struct ListBackdrop {
    pub left: f32,
    /// Exact screen-space Y coordinate (`ui.cursor().top()`) of row `first_row_index`.
    pub first_row_top: f32,
    /// Row index rendered at `first_row_top` (`range.start` from `ScrollArea::show_rows`).
    pub first_row_index: usize,
    pub width: f32,
    pub row_h: f32,
    pub visible: std::ops::Range<usize>,
    pub primary: Option<usize>,
    pub active_focus: bool,
}

/// Persistent `Id` of the gliding list selection spring owned by [`list_backdrop`].
#[must_use]
pub fn list_selection_glide_id(id: Id) -> Id {
    id.with("sel-glide")
}

/// Paint zebra stripes for visible rows and a critically-damped gliding macOS selection pill
/// behind the row text. Anchors all geometry directly to `first_row_top` with `f64` content
/// arithmetic so multi-million-row tables never suffer `f32` cancellation drift.
pub fn list_backdrop(ui: &Ui, id: Id, spec: &ListBackdrop) {
    list_backdrop_with_offset(ui, id, spec, 0.);
}

/// Variant of [`list_backdrop`] shifting the primary selection pill target vertically by
/// `primary_y_offset` so it stays locked to its row while deleted rows above collapse smoothly.
pub fn list_backdrop_with_offset(ui: &Ui, id: Id, spec: &ListBackdrop, primary_y_offset: f32) {
    let p = palette(ui.ctx());
    let painter = ui.painter();
    for i in spec.visible.clone() {
        // Odd rows share the tile's opaque `p.base` fill; only paint even zebra stripes.
        if !i.is_multiple_of(2) {
            continue;
        }
        let rel_rows = i.cast_signed() - spec.first_row_index.cast_signed();
        let r = Rect::from_min_size(
            pos2(spec.left, spec.first_row_top + rel_rows as f32 * spec.row_h),
            vec2(spec.width, spec.row_h),
        );
        painter.rect_filled(r, 0., p.mantle);
    }
    let glide_id = id.with("sel-glide");
    let appear_id = id.with("sel-appear");
    let Some(primary) = spec.primary else {
        ScalarTrack::forget(ui.ctx(), glide_id);
        ScalarTrack::forget(ui.ctx(), appear_id);
        return;
    };
    let handoff = SelectionPresence::take_single_handoff(ui.ctx(), id);
    let appear = match handoff {
        SingleHandoff::FreshEnter => {
            ScalarTrack::forget(ui.ctx(), appear_id);
            ScalarTrack::spring_from(ui.ctx(), appear_id, 0.12, 1.0, Spring::Layout).clamp(0., 1.)
        }
        SingleHandoff::FocusLock => {
            // Subtle tactile lock-in settle when collapsing a multi-selection onto one of its rows.
            ScalarTrack::forget(ui.ctx(), appear_id);
            ScalarTrack::spring_from(ui.ctx(), appear_id, 0.58, 1.0, Spring::Snappy).clamp(0., 1.)
        }
        SingleHandoff::Continuing => {
            ScalarTrack::spring_from(ui.ctx(), appear_id, 1.0, 1.0, Spring::Layout).clamp(0., 1.)
        }
    };
    let row_h64 = f64::from(spec.row_h);
    let anchor_y = spec.first_row_index as f64 * row_h64;
    let target_y = primary as f64 * row_h64 + f64::from(primary_y_offset);
    let viewport_h = if ui.clip_rect().height().is_finite() {
        f64::from(ui.clip_rect().height())
    } else {
        spec.visible.len() as f64 * row_h64
    };
    let max_jump = (viewport_h * 0.85).clamp(row_h64 * 4., row_h64 * 14.);
    let frame = ScalarTrack::glide_list_selection(ui.ctx(), glide_id, target_y, max_jump);
    let rel_y = (frame.y - anchor_y) as f32;
    let sel_rect = Rect::from_min_size(
        pos2(spec.left, spec.first_row_top + rel_y),
        vec2(spec.width, spec.row_h),
    );
    if sel_rect.intersects(ui.clip_rect()) {
        paint_selection_chrome(
            painter,
            sel_rect,
            p,
            spec.active_focus,
            frame.velocity_norm,
            appear,
        );
    }
}

pub fn forget_list_selection(ctx: &egui::Context, id: Id) {
    ScalarTrack::forget(ctx, id.with("sel-glide"));
    ScalarTrack::forget(ctx, id.with("sel-appear"));
    SelectionPresence::forget(ctx, id);
}

fn paint_selection_chrome_presence(
    painter: &egui::Painter,
    r: Rect,
    p: tokens::Palette,
    active_focus: bool,
    sample: SelectionPresenceSample,
) {
    let t = sample.progress.clamp(0., 1.);
    if t <= 0.002 {
        return;
    }
    let base_pill = row_pill_rect(r);
    // Keep enter/exit expansion strictly inside the row's own bounds so adjacent rows never overlap.
    let inset_x = (1. - t) * if sample.entering { 8.0 } else { 6.0 };
    let inset_y = (1. - t) * 2.5;
    let pill = base_pill.shrink2(vec2(inset_x, inset_y));
    if !pill.is_positive() {
        return;
    }
    let (bg, border_w, border_col) = if active_focus {
        (
            mix(p.base, p.accent[0], if p.dark { 0.26 } else { 0.16 }),
            1.5_f32,
            p.accent[0].gamma_multiply(if p.dark { 0.76 } else { 0.72 }),
        )
    } else {
        (
            mix(p.base, p.accent[0], if p.dark { 0.19 } else { 0.13 }),
            1.25_f32,
            p.accent[0].gamma_multiply(if p.dark { 0.52 } else { 0.48 }),
        )
    };
    let fill = bg.gamma_multiply(t);
    let stroke = egui::Stroke::new(border_w, border_col.gamma_multiply(t));
    painter.rect(pill, 5.5_f32, fill, stroke, egui::StrokeKind::Inside);
}

/// Paint animated per-row selection enter/exit pills and non-competing hover wash on top of
/// [`list_backdrop`].
pub fn table_row_selection_overlay(
    ui: &Ui,
    r: Rect,
    hover: bool,
    selection: SelectionPresenceSample,
    active_focus: bool,
) {
    let p = palette(ui.ctx());
    if hover && !selection.entering {
        let base_alpha = if p.dark { 0.55 } else { 0.65 };
        let alpha = base_alpha * (1. - selection.progress * 0.6);
        if alpha > 0.01 {
            ui.painter()
                .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
        }
    }
    if selection.visible() {
        paint_selection_chrome_presence(ui.painter(), r, p, active_focus, selection);
        if hover && selection.entering {
            let sheen = if p.dark { 0.07 } else { 0.055 } * selection.progress;
            ui.painter()
                .rect_filled(row_pill_rect(r), 5.5, p.accent[0].gamma_multiply(sheen));
        }
    }
}

/// Paint per-row hover tint or additional multi-selection highlight on top of [`list_backdrop`].
pub fn table_row_overlay(ui: &Ui, r: Rect, hover: bool, extra_selected: bool, active_focus: bool) {
    let selection = if extra_selected {
        SelectionPresenceSample {
            progress: 1.,
            entering: true,
        }
    } else {
        SelectionPresenceSample::INACTIVE
    };
    table_row_selection_overlay(ui, r, hover, selection, active_focus);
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
        paint_selection_chrome(ui.painter(), r, p, active_focus, 0., 1.);
    } else if hover {
        let alpha = if p.dark { 0.55 } else { 0.65 };
        ui.painter()
            .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
    }
}
