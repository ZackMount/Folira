use crate::{motion::ScalarTrack, tokens};
use egui::{Context, Id, Rect, ScrollArea, Ui};

#[derive(Clone, Copy)]
pub struct ScrollMetrics {
    pub offset: f64,
    pub viewport: f32,
    pub rect: Rect,
}

impl ScrollMetrics {
    #[must_use]
    pub fn load(ctx: &Context, key: Id, fallback_viewport: f32) -> Self {
        ctx.data(|d| d.get_temp::<Self>(key)).unwrap_or(Self {
            offset: 0.,
            viewport: fallback_viewport,
            rect: Rect::NOTHING,
        })
    }

    pub fn store(self, ctx: &Context, key: Id) {
        ctx.data_mut(|d| d.insert_temp(key, self));
    }
}

pub fn prepare_list_scroll(
    ui: &Ui,
    scroll_id: egui::Id,
    row_h: f32,
    total_rows: usize,
    target: Option<usize>,
    selected_idx: Option<usize>,
) -> (egui::ScrollArea, Option<f64>) {
    let spring_id = scroll_id.with("scroll-spring");
    let metrics = ScrollMetrics::load(
        ui.ctx(),
        scroll_id.with("metrics"),
        ui.available_height().max(row_h),
    );
    cancel_scroll_on_manual_input(ui.ctx(), spring_id, metrics.rect, target.is_some());
    if let Some(target_row) = target {
        chase_row_scroll(ui.ctx(), scroll_id, spring_id, metrics, target_row, row_h);
    }
    let scroll = egui::ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false]);
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
    let explicit = step_row_scroll(
        ui.ctx(),
        scroll_id,
        spring_id,
        target.or(selected_idx),
        row_h,
        metrics.viewport,
        max_scroll,
    );
    (scroll, explicit)
}

/// Cancel an active vertical scroll spring immediately when the user takes over manually
/// with a mouse wheel, trackpad swipe, or scrollbar drag.
pub fn cancel_scroll_on_manual_input(
    ctx: &Context,
    spring_id: Id,
    scroll_rect: Rect,
    has_new_target: bool,
) {
    let wheel =
        ctx.input(|i| i.smooth_scroll_delta.y.abs() > 0.5 || i.raw_scroll_delta.y.abs() > 0.5);
    let pointer_drag = !has_new_target
        && scroll_rect.is_positive()
        && ctx.input(|i| {
            i.pointer.primary_down()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| scroll_rect.contains(pos))
        });
    if wheel || pointer_drag {
        ScalarTrack::cancel_scroll_spring(ctx, spring_id);
    }
}

/// Chase `target_row` smoothly into view using `Spring::ListSelection`, inheriting live momentum
/// from the gliding selection pill so viewport scrolling and the selection box stay seamlessly in sync.
pub fn chase_row_scroll(
    ctx: &Context,
    list_id: Id,
    spring_id: Id,
    metrics: ScrollMetrics,
    target_row: usize,
    row_h: f32,
) {
    let anchor = ScalarTrack::scroll_spring_target(ctx, spring_id).unwrap_or(metrics.offset);
    let next = keep_row_visible(anchor, metrics.viewport, target_row, row_h);
    if (next - anchor).abs() > 0.5 {
        let max_travel = f64::from((metrics.viewport * 0.85).clamp(row_h * 4., row_h * 14.));
        ScalarTrack::chase_scroll_matched(
            ctx,
            spring_id,
            super::list_selection_glide_id(list_id),
            metrics.offset,
            next,
            max_travel,
        );
    }
}

/// Step the list's scroll spring while keeping the smoothly gliding selection highlight locked
/// inside `[offset, offset + viewport]` even at maximum arrow-hold acceleration.
#[must_use]
pub fn step_row_scroll(
    ctx: &Context,
    list_id: Id,
    spring_id: Id,
    primary_row: Option<usize>,
    row_h: f32,
    viewport: f32,
    max_scroll: f64,
) -> Option<f64> {
    ScalarTrack::step_scroll_spring_synced(
        ctx,
        spring_id,
        super::list_selection_glide_id(list_id),
        primary_row,
        row_h,
        viewport,
        max_scroll,
    )
}

/// Minimal vertical scroll adjustment so `row_idx` stays cleanly inside the visible viewport
/// during keyboard arrow navigation without jarring center jumps.
#[must_use]
pub fn keep_row_visible(offset: f64, viewport: f32, row_idx: usize, row_h: f32) -> f64 {
    let row_h64 = f64::from(row_h);
    let top = row_idx as f64 * row_h64;
    let bottom = top + row_h64;
    let vp = f64::from(viewport);
    if top < offset {
        top
    } else if bottom > offset + vp {
        (bottom - vp).max(0.)
    } else {
        offset
    }
}

/// Convert `Shift + vertical mouse wheel` into horizontal scroll delta for wide tables.
#[must_use]
pub fn shift_horiz_delta(ctx: &Context, rect: Option<Rect>) -> f32 {
    let Some(rect) = rect else {
        return 0.;
    };
    ctx.input(|i| {
        if i.modifiers.shift
            && !i.modifiers.command
            && i.pointer.hover_pos().is_some_and(|pos| rect.contains(pos))
            && i.smooth_scroll_delta.y.abs() > 0.1
            && i.smooth_scroll_delta.x.abs() <= 0.1
        {
            -i.smooth_scroll_delta.y
        } else {
            0.
        }
    })
}

/// A horizontal table viewport shares column scrolling, keyboard pursuit
/// and the space reserved for the scrollbar across every table.
#[derive(Clone, Copy)]
pub struct TableViewport {
    pub width: f32,
    pub body_height: f32,
    pub previous: Option<Rect>,
    pub scrollable: bool,
    available: f32,
    id: Id,
}

impl TableViewport {
    pub fn new(ui: &Ui, salt: impl std::hash::Hash, min_width: f32) -> Self {
        let id = ui.id().with(salt);
        let available = ui.available_width().floor().max(1.);
        let width = min_width.max(available);
        let scrollable = width > available + 1.;
        let reserve = if scrollable { 12. } else { 0. };
        let body_height = (ui.available_height() - tokens::header_height(ui.ctx()) - reserve)
            .max(tokens::row_height(ui.ctx()));
        let previous = ui.ctx().data(|d| d.get_temp::<Rect>(id.with("rect")));
        Self {
            width,
            body_height,
            previous,
            scrollable,
            available,
            id,
        }
    }

    pub fn show<R>(
        self,
        ui: &mut Ui,
        key_delta: f32,
        wheel: bool,
        body: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let area = self.horizontal(ui, key_delta, wheel);
        let response = area.show(ui, |ui| {
            ui.set_min_width(self.width);
            ui.spacing_mut().item_spacing.y = 0.;
            body(ui)
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(self.id.with("rect"), response.inner_rect));
        response.inner
    }

    fn horizontal(self, ui: &Ui, key_dx: f32, wheel: bool) -> ScrollArea {
        let h_spring_id = self.id.with("h-spring");
        let shift_dx = if wheel {
            shift_horiz_delta(ui.ctx(), self.previous)
        } else {
            0.
        };
        if shift_dx.abs() > 0.1
            || ui
                .ctx()
                .input(|i| i.smooth_scroll_delta.x.abs() > 0.5 || i.raw_scroll_delta.x.abs() > 0.5)
        {
            ScalarTrack::cancel_scroll_spring(ui.ctx(), h_spring_id);
        }

        let mut h_area = ScrollArea::horizontal()
            .id_salt(self.id)
            .auto_shrink([false, false])
            .scroll_bar_visibility(if self.scrollable {
                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
            } else {
                egui::scroll_area::ScrollBarVisibility::AlwaysHidden
            });
        if !wheel {
            h_area = h_area.scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: false,
                ..egui::scroll_area::ScrollSource::ALL
            });
        }
        if !self.scrollable {
            ScalarTrack::cancel_scroll_spring(ui.ctx(), h_spring_id);
            return h_area.horizontal_scroll_offset(0.);
        }
        let max_h_scroll = (self.width - self.available).max(0.);
        if let Some(st) =
            egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(Id::new(self.id)))
        {
            if shift_dx.abs() > 0.1 {
                h_area = h_area
                    .horizontal_scroll_offset((st.offset.x + shift_dx).clamp(0., max_h_scroll));
            } else if key_dx.abs() > 0.1 {
                let anchor = ScalarTrack::scroll_spring_target(ui.ctx(), h_spring_id)
                    .unwrap_or(f64::from(st.offset.x));
                let next = (anchor + f64::from(key_dx)).clamp(0., f64::from(max_h_scroll));
                ScalarTrack::chase_scroll(
                    ui.ctx(),
                    h_spring_id,
                    f64::from(st.offset.x),
                    next,
                    f64::from((self.available * 2.).max(320.)),
                );
            }
        }
        if shift_dx.abs() <= 0.1
            && let Some(off) = ScalarTrack::step_scroll_spring(ui.ctx(), h_spring_id)
        {
            h_area = h_area.horizontal_scroll_offset((off as f32).clamp(0., max_h_scroll));
        }
        h_area
    }
}
