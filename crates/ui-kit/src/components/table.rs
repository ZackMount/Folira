use super::{Id, Rect, ScalarTrack, Ui, mix, palette, tokens, vec2};
use crate::motion::{SelectionPresence, SelectionPresenceSample, SingleHandoff, Spring};
use egui::pos2;

mod cells;
mod reorder;
pub use reorder::{ReorderFrame, ReorderRows, table_label};
mod scroll;
mod stream;
pub use scroll::{
    ScrollMetrics, TableViewport, cancel_scroll_on_manual_input, chase_row_scroll,
    keep_row_visible, prepare_list_scroll, shift_horiz_delta, step_row_scroll,
};
pub use stream::{FollowEdge, FollowResult, RowArrivals};

pub use cells::{
    cell_role, column_edge, column_h_scrollbar, column_pan_edges, compact_cell, heading_cell,
    highlighted_cell, highlighted_cell_styled, icon_at, marquee_rect, marquee_rect_alpha,
    paint_highlighted_text, paint_spotlight, progress_bar, share_at, share_at_animated, share_bar,
    swatch, table_cell, table_cell_strikethrough, table_cell_untruncated, table_header,
};

/// Draw one texture batch while preserving the moving parent's opacity.
/// A stationary list makes no opacity changes, even for very large tables.
pub fn paint_row_batch<T>(
    ui: &mut Ui,
    rows: &[T],
    alpha: impl Fn(&T) -> f32,
    mut paint: impl FnMut(&mut Ui, &T),
) {
    let base = ui.opacity();
    for row in rows {
        let opacity = base * alpha(row);
        if ui.opacity().to_bits() != opacity.to_bits() {
            ui.set_opacity(opacity);
        }
        paint(ui, row);
    }
    if ui.opacity().to_bits() != base.to_bits() {
        ui.set_opacity(base);
    }
}

/// Paint a shrinking slot with the row's original layout, without any
/// interactive descendants or an offscreen blur pass for every file.
pub fn departing_row(
    ui: &mut Ui,
    slot: Rect,
    height: f32,
    frame: crate::motion::RowDeparture,
    draw: impl FnOnce(&Ui, Rect),
) {
    let clip = slot.intersect(ui.clip_rect());
    if frame.opacity <= 0.01 || !clip.is_positive() {
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(slot));
    child.set_clip_rect(clip);
    child.multiply_opacity(frame.opacity);
    let full = Rect::from_center_size(
        slot.center() + vec2(frame.shift, 0.),
        vec2(slot.width(), height),
    );
    draw(&child, full);
}

/// Sortable tables share a single indicator size, label inset, and rotation.
/// The response and resize handles still use the whole original cell.
pub fn sort_heading(
    ui: &Ui,
    id_salt: impl std::hash::Hash,
    mut cell: Rect,
    label: &str,
    right: bool,
    ascending: Option<bool>,
) {
    let ctx = ui.ctx();
    let id = ui.make_persistent_id(("sort-indicator", id_salt));
    let target = f32::from(ascending.is_some());
    let (phase, _) = ScalarTrack::spring_tracked_if(
        ctx,
        id,
        target,
        target,
        Spring::ListSelection,
        tokens::look(ctx).motion.pages.reveals,
    );
    let phase = phase.clamp(0., 1.);
    if phase > 0.001 {
        let up = if let Some(up) = ascending {
            ctx.data_mut(|d| d.insert_temp(id, up));
            up
        } else {
            ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
        };
        let arrow =
            Rect::from_center_size(cell.right_center() - vec2(10., 0.), egui::Vec2::splat(13.));
        super::rotated_icon_on(
            &ui.painter_at(cell),
            id.with("angle"),
            arrow,
            up,
            super::Icon::ChevronDown,
            palette(ctx).accent[0].gamma_multiply(phase),
            std::f32::consts::PI,
        );
        cell.max.x -= 16. * phase;
    }
    if cell.is_positive() {
        heading_cell(ui, cell, label, right);
    }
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

/// Deferred rounded border stroke for a selection pill, painted *after* row icons and text so the
/// selection outline is never sliced by opaque native icons while its fill stays underneath.
#[derive(Clone, Copy, Debug)]
#[must_use]
pub struct SelectionStroke {
    rect: Rect,
    radius: f32,
    stroke: egui::Stroke,
}

impl SelectionStroke {
    pub fn paint(self, painter: &egui::Painter) {
        painter.rect_stroke(
            self.rect,
            self.radius,
            self.stroke,
            egui::StrokeKind::Inside,
        );
    }
}

/// Paint deferred backdrop and per-row selection pill strokes on Layer 2 above row icons and text.
pub fn paint_selection_strokes(
    painter: &egui::Painter,
    backdrop: Option<SelectionStroke>,
    rows: impl IntoIterator<Item = SelectionStroke>,
) {
    if let Some(stroke) = backdrop {
        stroke.paint(painter);
    }
    for stroke in rows {
        stroke.paint(painter);
    }
}

fn paint_selection_fill(
    painter: &egui::Painter,
    pill: Rect,
    p: tokens::Palette,
    active_focus: bool,
    t: f32,
) -> Option<SelectionStroke> {
    if !pill.is_positive() {
        return None;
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
    painter.rect_filled(pill, radius, bg.gamma_multiply(t));
    Some(SelectionStroke {
        rect: pill,
        radius,
        stroke: egui::Stroke::new(border_w, border_col.gamma_multiply(t)),
    })
}

fn paint_selection_chrome(
    painter: &egui::Painter,
    r: Rect,
    p: tokens::Palette,
    active_focus: bool,
    velocity_norm: f32,
    appear: f32,
) -> Option<SelectionStroke> {
    let t = appear.clamp(0., 1.);
    if t <= 0.002 {
        return None;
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
    paint_selection_fill(painter, pill, p, active_focus, t)
}

pub struct ListBackdrop {
    pub left: f32,
    /// Exact screen-space Y coordinate (`ui.cursor().top()`) of row `first_row_index`.
    pub first_row_top: f32,
    /// Row index rendered at `first_row_top` (`range.start` from [`show_virtual_rows`]).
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

/// Paint zebra stripes for visible rows and the fill of a critically-damped gliding macOS
/// selection pill behind row icons/text. Returns the pill's [`SelectionStroke`] so callers can
/// paint the border on top after row content. Anchors all geometry directly to `first_row_top`
/// with `f64` content arithmetic so multi-million-row tables never suffer `f32` cancellation drift.
#[must_use]
pub fn list_backdrop(ui: &Ui, id: Id, spec: &ListBackdrop) -> Option<SelectionStroke> {
    list_backdrop_with_offset(ui, id, spec, 0.)
}

/// Variant of [`list_backdrop`] shifting the primary selection pill target vertically by
/// `primary_y_offset` so it stays locked to its row while deleted rows above collapse smoothly.
#[must_use]
pub fn list_backdrop_with_offset(
    ui: &Ui,
    id: Id,
    spec: &ListBackdrop,
    primary_y_offset: f32,
) -> Option<SelectionStroke> {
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
        return None;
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
        )
    } else {
        None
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
) -> Option<SelectionStroke> {
    let t = sample.progress.clamp(0., 1.);
    if t <= 0.002 {
        return None;
    }
    let base_pill = row_pill_rect(r);
    // Keep enter/exit expansion strictly inside the row's own bounds so adjacent rows never overlap.
    let inset_x = (1. - t) * if sample.entering { 8.0 } else { 6.0 };
    let inset_y = (1. - t) * 2.5;
    let pill = base_pill.shrink2(vec2(inset_x, inset_y));
    paint_selection_fill(painter, pill, p, active_focus, t)
}

/// Paint animated per-row selection enter/exit fills and non-competing hover wash on top of
/// [`list_backdrop`], returning the deferred [`SelectionStroke`] to paint above row icons/text.
#[must_use]
pub fn table_row_selection_overlay(
    ui: &Ui,
    r: Rect,
    hover: bool,
    selection: SelectionPresenceSample,
    active_focus: bool,
) -> Option<SelectionStroke> {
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
        let stroke = paint_selection_chrome_presence(ui.painter(), r, p, active_focus, selection);
        if hover && selection.entering {
            let sheen = if p.dark { 0.07 } else { 0.055 } * selection.progress;
            ui.painter()
                .rect_filled(row_pill_rect(r), 5.5, p.accent[0].gamma_multiply(sheen));
        }
        return stroke;
    }
    None
}

/// Paint a subtle rounded hover tint on an unselected table row on top of [`list_backdrop`].
pub fn table_row_hover(ui: &Ui, r: Rect, hover: bool) {
    if !hover {
        return;
    }
    let p = palette(ui.ctx());
    let alpha = if p.dark { 0.55 } else { 0.65 };
    ui.painter()
        .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
}

/// Paint per-row hover tint or additional multi-selection fill on top of [`list_backdrop`],
/// returning any deferred [`SelectionStroke`] to paint above row icons/text.
#[must_use]
pub fn table_row_overlay(
    ui: &Ui,
    r: Rect,
    hover: bool,
    extra_selected: bool,
    active_focus: bool,
) -> Option<SelectionStroke> {
    let selection = if extra_selected {
        SelectionPresenceSample {
            progress: 1.,
            entering: true,
        }
    } else {
        SelectionPresenceSample::INACTIVE
    };
    table_row_selection_overlay(ui, r, hover, selection, active_focus)
}

#[must_use]
pub fn table_row(
    ui: &Ui,
    r: Rect,
    index: usize,
    hover: bool,
    selected: bool,
) -> Option<SelectionStroke> {
    table_row_focused(ui, r, index, hover, selected, true)
}

#[derive(Clone, Copy)]
struct VirtualScrollState {
    last_f32: f32,
    exact_f64: f64,
}

/// Output from [`show_virtual_rows`], exposing the exact `f64` vertical offset alongside
/// `egui::ScrollArea` geometry.
pub struct VirtualRowsOutput<R> {
    pub inner: R,
    pub inner_rect: Rect,
    pub content_size: egui::Vec2,
    pub offset: f64,
    pub state: egui::scroll_area::State,
}

impl<R> VirtualRowsOutput<R> {
    pub fn store_metrics(&self, ctx: &egui::Context, key: Id) {
        ScrollMetrics {
            offset: self.offset,
            viewport: self.inner_rect.height(),
            rect: self.inner_rect,
        }
        .store(ctx, key);
    }
}

/// Virtualized vertical row renderer backed by `egui::ScrollArea::show_viewport` with `f64`
/// offset precision.
///
/// Unlike `ScrollArea::show_rows` (which calls `ui.set_height(total_h)` -> `set_max_height` ->
/// `align_size_within_rect`'s `f32` `fast_midpoint`, quantizing `max_rect.min.y` to `4-8 pt`
/// multiples on multi-million-row tables), this reserves content height via
/// `ui.expand_to_include_y` and places visible rows directly in screen space using `f64` math.
pub fn show_virtual_rows<R>(
    scroll: egui::ScrollArea,
    ui: &mut Ui,
    id: Id,
    row_height_sans_spacing: f32,
    total_rows: usize,
    explicit_offset: Option<f64>,
    add_contents: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
) -> VirtualRowsOutput<R> {
    let state_key = id.with("virtual-scroll-f64");
    let spacing_y = ui.spacing().item_spacing.y;
    let row_h = f64::from(row_height_sans_spacing) + f64::from(spacing_y);
    let total_h64 = (row_h * total_rows as f64 - f64::from(spacing_y)).max(0.0);
    let viewport_screen_top = ui.available_rect_before_wrap().top();

    let scroll = if let Some(off) = explicit_offset {
        scroll.vertical_scroll_offset(off.clamp(0.0, total_h64) as f32)
    } else {
        scroll
    };

    let mut resolved_offset = 0.0_f64;
    let mut viewport_min_y_start = 0.0_f32;
    let mut max_scroll64 = 0.0_f64;

    let out = scroll.show_viewport(ui, |ui, viewport| {
        viewport_min_y_start = viewport.min.y;
        max_scroll64 = (total_h64 - f64::from(viewport.height())).max(0.0);

        resolved_offset = if let Some(off) = explicit_offset {
            off.clamp(0.0, max_scroll64)
        } else {
            let saved = ui
                .ctx()
                .data(|d| d.get_temp::<VirtualScrollState>(state_key));
            match saved {
                Some(s) if s.last_f32.to_bits() == viewport.min.y.to_bits() => {
                    s.exact_f64.clamp(0.0, max_scroll64)
                }
                _ => f64::from(viewport.min.y).clamp(0.0, max_scroll64),
            }
        };

        // Expand scrollable bounds without calling `ui.set_height` / `set_max_height`, which
        // corrupts `max_rect.min.y` via f32 midpoint rounding at multi-million-row heights.
        ui.expand_to_include_y(ui.min_rect().top() + total_h64 as f32);

        let (min_row, max_row) = if total_rows == 0 || row_h <= 0.0 {
            (0, 0)
        } else {
            let mut min_r = (resolved_offset / row_h).floor().max(0.0) as usize;
            let mut max_r = ((resolved_offset + f64::from(viewport.height())) / row_h)
                .ceil()
                .max(0.0) as usize
                + 1;
            if max_r > total_rows {
                let diff = max_r.saturating_sub(min_r);
                max_r = total_rows;
                min_r = total_rows.saturating_sub(diff);
            }
            (min_r, max_r)
        };

        let y_min = viewport_screen_top + (min_row as f64 * row_h - resolved_offset) as f32;
        let y_max = y_min + (max_row - min_row) as f32 * (row_h as f32);
        let rect = Rect::from_x_y_ranges(ui.max_rect().x_range(), y_min..=y_max);

        // Use `new_child` rather than `scope_builder` so `content_ui`'s vertical bounds stay
        // strictly governed by `total_h64` even when `total_rows` shrinks sharply from a deep
        // scroll position.
        let mut viewport_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        viewport_ui.skip_ahead_auto_ids(min_row);
        let result = add_contents(&mut viewport_ui, min_row..max_row);
        let used = viewport_ui.min_rect();
        ui.expand_to_include_x(used.left());
        ui.expand_to_include_x(used.right());
        result
    });

    let final_offset = if out.state.offset.y.to_bits() == viewport_min_y_start.to_bits() {
        resolved_offset
    } else {
        f64::from(out.state.offset.y).clamp(0.0, max_scroll64)
    };
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            state_key,
            VirtualScrollState {
                last_f32: out.state.offset.y,
                exact_f64: final_offset,
            },
        );
    });
    VirtualRowsOutput {
        inner: out.inner,
        inner_rect: out.inner_rect,
        content_size: out.content_size,
        offset: final_offset,
        state: out.state,
    }
}

#[must_use]
pub fn table_row_focused(
    ui: &Ui,
    r: Rect,
    index: usize,
    hover: bool,
    selected: bool,
    active_focus: bool,
) -> Option<SelectionStroke> {
    let p = palette(ui.ctx());
    let base = if index.is_multiple_of(2) {
        p.mantle
    } else {
        p.base
    };
    ui.painter().rect_filled(r, 0., base);
    if selected {
        paint_selection_chrome(ui.painter(), r, p, active_focus, 0., 1.)
    } else {
        if hover {
            let alpha = if p.dark { 0.55 } else { 0.65 };
            ui.painter()
                .rect_filled(row_pill_rect(r), 5.5, p.surface0.gamma_multiply(alpha));
        }
        None
    }
}
