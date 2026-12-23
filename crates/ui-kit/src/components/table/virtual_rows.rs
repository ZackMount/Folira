use super::ScrollMetrics;
use crate::layers::PaintRange;
use egui::{Id, Rect, Ui};

#[derive(Clone, Copy)]
struct VirtualScrollState {
    last_f32: f32,
    exact_f64: f64,
    rect: Rect,
    bar: Id,
    content_width: f32,
}

// Apply the wheel before laying out visible rows. At the bottom of a
// five-million-row table a single f32 step can otherwise be eight points.
fn wheel_offset(ui: &Ui, previous: VirtualScrollState, total: f64) -> Option<f64> {
    let dy = ui.input(|i| i.smooth_scroll_delta.y);
    if dy == 0. || !ui.is_enabled() || ui.ctx().dragged_id().is_some() {
        return None;
    }
    if !ui.rect_contains_pointer(previous.rect) {
        return None;
    }
    let bottom = (total - f64::from(previous.rect.height())).max(0.);
    let start = previous.exact_f64.min(bottom);
    let target = (start - f64::from(dy)).clamp(0., bottom);
    if (target - start).abs() <= f64::EPSILON {
        return None;
    }
    ui.input_mut(|i| i.smooth_scroll_delta.y = 0.);
    Some(target)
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

fn visible_rows(
    total_rows: usize,
    row_h: f64,
    resolved_offset: f64,
    height: f32,
) -> (usize, usize) {
    if total_rows == 0 || row_h <= 0.0 {
        (0, 0)
    } else {
        let mut min_r = (resolved_offset / row_h).floor().max(0.0) as usize;
        let mut max_r = ((resolved_offset + f64::from(height)) / row_h)
            .ceil()
            .max(0.0) as usize
            + 1;
        if max_r > total_rows {
            let diff = max_r.saturating_sub(min_r);
            max_r = total_rows;
            min_r = total_rows.saturating_sub(diff);
        }
        (min_r, max_r)
    }
}

enum Rows<'a, R> {
    Painted(R),
    Deferred(Box<dyn FnOnce(f64, f32, Id) -> R + 'a>),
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
    let saved = ui.data(|d| d.get_temp::<VirtualScrollState>(state_key));
    let explicit_offset = explicit_offset.or_else(|| wheel_offset(ui, saved?, total_h64));
    let active_bar = saved.filter(|s| {
        ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
            && ui
                .ctx()
                .read_response(s.bar)
                .is_some_and(|bar| bar.interact_pointer_pos().is_some())
    });
    let viewport_screen_top = ui.available_rect_before_wrap().top();

    let scroll = if let Some(off) = explicit_offset {
        scroll.vertical_scroll_offset(off.clamp(0.0, total_h64) as f32)
    } else {
        scroll
    };

    let mut requested = 0.;
    let mut start = 0.;
    let out = scroll.show_viewport(ui, |ui, viewport| {
        start = viewport.min.y;
        requested = explicit_offset.unwrap_or_else(|| match saved {
            Some(s) if s.last_f32.to_bits() == start.to_bits() => s.exact_f64,
            _ => f64::from(start),
        });
        let limit = (total_h64 - f64::from(viewport.height())).max(0.);
        // Expand scrollable bounds without calling `ui.set_height` / `set_max_height`, which
        // corrupts `max_rect.min.y` via f32 midpoint rounding at multi-million-row heights.
        ui.expand_to_include_y(ui.min_rect().top() + total_h64 as f32);

        let mut host = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(ui.max_rect()));
        let render = move |ui: &mut Ui, resolved_offset: f64, height: f32| {
            let (min_row, max_row) = visible_rows(total_rows, row_h, resolved_offset, height);
            let y_min = viewport_screen_top + (min_row as f64 * row_h - resolved_offset) as f32;
            let y_max = y_min + (max_row - min_row) as f32 * (row_h as f32);
            let rect = Rect::from_x_y_ranges(ui.max_rect().x_range(), y_min..=y_max);

            // Use `new_child` rather than `scope_builder` so `content_ui`'s vertical bounds stay
            // strictly governed by `total_h64` even when `total_rows` shrinks sharply from a deep
            // scroll position.
            let mut viewport_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            viewport_ui.skip_ahead_auto_ids(min_row);
            let result = add_contents(&mut viewport_ui, min_row..max_row);
            (result, viewport_ui.min_rect())
        };
        // The thumb resolves after the content callback. At large offsets
        // viewport.height() also loses several points to f32 subtraction.
        // Only those frames need to wait for the exact screen-space rect.
        let uncertainty = total_h64 * f64::from(f32::EPSILON);
        let at_edge = uncertainty >= 0.5 && requested + uncertainty >= limit;
        if active_bar.is_some() || at_edge {
            let width = saved.map_or(viewport.width(), |s| s.content_width);
            ui.expand_to_include_x(ui.min_rect().left() + width);
            let bar = PaintRange::begin(ui);
            let ctx = ui.ctx().clone();
            return Rows::Deferred(Box::new(move |offset, height, bar_id| {
                // Rows registered after the scrollbar must never steal a
                // grab, even if a cell itself accepts drags.
                if let Some(thumb) = ctx.read_response(bar_id) {
                    host.shrink_clip_rect(host.clip_rect().with_max_x(thumb.interact_rect.left()));
                }
                bar.paint_behind(&ctx, || render(&mut host, offset, height).0)
            }));
        }
        let (result, used) = render(&mut host, requested.clamp(0., limit), viewport.height());
        ui.expand_to_include_x(used.left());
        ui.expand_to_include_x(used.right());
        Rows::Painted(result)
    });

    let height = out.inner_rect.height();
    let max_scroll64 = (total_h64 - f64::from(height)).max(0.);
    let on_bottom = out.state.offset.y > 0. && out.state.offset.y >= out.content_size.y - height;
    let final_offset = if active_bar.is_none()
        && (out.state.offset.y.to_bits() == start.to_bits()
            || (on_bottom && requested >= max_scroll64))
    {
        requested.clamp(0., max_scroll64)
    } else if on_bottom {
        max_scroll64
    } else {
        f64::from(out.state.offset.y).clamp(0., max_scroll64)
    };
    // egui keys each scrollbar by the area id and its axis.
    let bar = out.id.with(1_usize);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            state_key,
            VirtualScrollState {
                last_f32: out.state.offset.y,
                exact_f64: final_offset,
                rect: out.inner_rect,
                bar,
                content_width: out.content_size.x,
            },
        );
    });
    let inner = match out.inner {
        Rows::Painted(inner) => inner,
        Rows::Deferred(render) => render(final_offset, height, bar),
    };
    VirtualRowsOutput {
        inner,
        inner_rect: out.inner_rect,
        content_size: out.content_size,
        offset: final_offset,
        state: out.state,
    }
}
