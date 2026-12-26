mod autocomplete;
mod bar;
mod columns;
mod rows;
#[cfg(test)]
mod tests;
mod tools;
pub(crate) use tools::last_filter_slot;

pub(crate) use autocomplete::{
    dismiss as autocomplete_dismiss, is_open as autocomplete_open,
    user_selected as autocomplete_user_selected,
};

use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, chase_row_scroll,
    list_exit::{self, ListExitSync},
    marquee::{self, ListMarqueeSpec},
    step_row_scroll,
};
use crate::{app::navigation::SEARCH_PAGE_ROWS_KEY, browser::Op, engine::Catalog};
use egui::{ScrollArea, Ui};
use std::hash::{Hash, Hasher};
use ui_kit::{
    components::{self as c, Icon},
    motion::ScalarTrack,
    theme,
};

#[derive(Clone, Copy)]
struct SearchRowsLayout {
    v_id: egui::Id,
    v_metrics_key: egui::Id,
    range_key: egui::Id,
    width: f32,
    v_height: f32,
    pad_rows: usize,
    v_metrics: ScrollMetrics,
    key_dx: f32,
}

fn focused(view: &View<'_>, ui: &Ui, res: &egui::Response, slot: u8) -> bool {
    use crate::{app::navigation::SearchFocus, commands::Panel};
    #[cfg(test)]
    tests::capture(ui, slot, res.rect);
    let focus = view.focus.active_panel == Some(Panel::Search)
        && view.focus.search == SearchFocus::Filter(slot);
    let radius = if slot < 4 {
        res.rect.height() * 0.5
    } else {
        theme::Radius::CONTROL
    };
    c::paint_focus_ring_if(ui, res.rect, radius, focus);
    focus && view.focus.activate
}

fn next_toolbar_row(ui: &mut Ui, height: f32) {
    ui.end_row();
    ui.set_row_height(height);
    // egui moves the cursor before extending the available height. Without
    // this the first (short) control in a new row is top-aligned for a frame.
    ui.expand_to_include_y(ui.cursor().bottom());
}

fn toolbar(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    // One gutter from the panel header to the first row, between rows,
    // and from the final visible row to the table. Hidden rows allocate nothing.
    let gap = theme::Space::SM;
    let compact = ui.available_width() < 660.;
    let outer = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.;
    c::surface(ui, c::SurfaceKind::Canvas, gap, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(theme::Space::XS, gap);
        bar::input(view, ui, out);
        tools::show(view, ui, out);
        if compact && ui.available_height() > 118. - gap {
            let summary = view.model.insights.results();
            c::animated_rows(
                ui,
                "compact-summary",
                summary.iter().map(|_| ()),
                true,
                |ui, _| {
                    tools::footer(ui, view.strings, summary.expect("visible summary"));
                },
            );
        }
    });
    ui.spacing_mut().item_spacing.y = outer;
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    toolbar(view, ui, out);
    let current = view.catalog.filter(|c| !c.rows_pending);
    if current.is_none()
        && ui.ctx().input(|i| i.pointer.primary_down())
        && marquee::is_list_marquee_active(ui.ctx(), ui.id().with("search-v-scroll"))
    {
        ui.ctx().request_repaint();
    }
    let stage = ui.available_rect_before_wrap();
    let v_id = ui.id().with("search-v-scroll");
    let state_key_id = ui.id().with("search-body-last-state");
    c::animated_list(ui, ui.id().with("search-body-stage"), stage, |ui| {
        ui_kit::layers::retained(ui, "search-rows", current.is_some(), |ui| {
            results(view, ui, v_id, out, current);
        });
        let state_key = if view.access.is_paused() {
            1_u64
        } else if let Some(cat) = current {
            if cat.query_error.is_some() {
                3
            } else if cat.rows.is_empty() {
                if view.scanning_count().is_some() && cat.volumes.is_empty() {
                    2
                } else {
                    4
                }
            } else {
                100_u64.wrapping_add(list_exit::current_wholesale_epoch(ui.ctx(), v_id))
            }
        } else {
            ui.ctx()
                .data(|d| d.get_temp::<u64>(state_key_id))
                .unwrap_or(if view.scanning_count().is_some() {
                    2
                } else {
                    5
                })
        };
        ui.ctx()
            .data_mut(|d| d.insert_temp(state_key_id, state_key));
        (state_key, ())
    });
    view.keep_open_menu(ui.ctx(), crate::commands::Panel::Search, out);
}

fn search_context_hash(filter: &crate::engine::Filter) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    filter.state.hash(&mut h);
    let mut enabled: Vec<u16> = filter.enabled.iter().map(|v| v.0).collect();
    enabled.sort_unstable();
    enabled.hash(&mut h);
    h.finish()
}

fn search_data_rev(catalog: &Catalog) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    catalog.publication.hash(&mut h);
    catalog.epoch.hash(&mut h);
    catalog.rows.len().hash(&mut h);
    let mut vol_xor = 0_u64;
    for (&vid, loaded) in &catalog.volumes {
        let rev = loaded.index().revision();
        vol_xor ^= u64::from(vid.0).rotate_left(17) ^ rev.0.rotate_left(7) ^ rev.1;
    }
    vol_xor.hash(&mut h);
    h.finish()
}

fn render_empty_results(
    view: &View,
    catalog: &Catalog,
    ui: &mut Ui,
    v_id: egui::Id,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    if view.scanning_count().is_some() && catalog.volumes.is_empty() {
        list_exit::forget(ui.ctx(), v_id);
        c::empty_state(
            ui,
            Icon::HardDrive,
            strings.indexing_title,
            strings.indexing_hint,
            None,
        );
        return;
    }
    let exit = list_exit::sync(
        ui.ctx(),
        ListExitSync {
            id: v_id,
            context_hash: search_context_hash(&view.model.filter),
            data_rev: search_data_rev(catalog),
            scroll_row: 0,
            visible_len: 0,
            total_rows: 0,
        },
        Vec::new,
        Some(&|k| k.gone(catalog)),
    );
    if exit.is_active() {
        let avail_w = ui.available_width().floor().max(1.);
        let width = columns::total_width(view).max(avail_w);
        let row_h = theme::row_height(ui.ctx());
        ui.spacing_mut().item_spacing.y = 0.;
        columns::header(view, catalog, 0..0, ui, width, out);
        exit.paint_trailing(ui, 0, width, row_h, view.widths[0]);
        exit.finish(ui.ctx());
        return;
    }
    exit.finish(ui.ctx());
    c::empty_state(ui, Icon::Search, strings.no_files, "", None);
}

fn results(view: &View, ui: &mut Ui, v_id: egui::Id, out: &mut Vec<Op>, current: Option<&Catalog>) {
    let strings = view.strings;
    if view.access.is_paused() {
        view.show_paused_permission(ui, out);
        return;
    }
    let Some(catalog) = current else {
        if view.scanning_count().is_some() {
            c::empty_state(
                ui,
                Icon::HardDrive,
                strings.indexing_title,
                strings.indexing_hint,
                None,
            );
        } else {
            c::badge(ui, strings.updating, theme::Tone::Neutral);
        }
        return;
    };
    if let Some(reason) = catalog.resolution.unavailable {
        if c::empty_state(
            ui,
            Icon::Folder,
            strings.scope_lost,
            crate::app::search::unavailable(reason, strings),
            Some(strings.everywhere),
        ) {
            out.push(crate::app::search::Action::Scope(crate::unified::Scope::Global).op());
        }
        return;
    }
    if catalog.query_error.is_some() {
        c::empty_state(
            ui,
            Icon::Search,
            strings.query_syntax_error_title,
            strings.query_syntax_error_hint,
            None,
        );
        return;
    }

    if catalog.rows.is_empty() {
        render_empty_results(view, catalog, ui, v_id, out);
        return;
    }
    let table = c::TableViewport::new(ui, "search-h-scroll", columns::total_width(view));
    let width = table.width;
    let v_height = table.body_height;
    let row_h = theme::row_height(ui.ctx());
    let total = catalog.rows.len();
    // Reserve bottom clearance rows so the final entry always scrolls cleanly above the
    // horizontal scrollbar and f32 offset quantization at multi-million row counts.
    let pad_rows = if (total as f32 * row_h) > v_height - row_h {
        2
    } else {
        0
    };
    let v_metrics_key = v_id.with("metrics");
    let range_key = v_id.with("visible-range");
    let prev_range = ui
        .ctx()
        .data(|d| d.get_temp::<std::ops::Range<usize>>(range_key))
        .unwrap_or(0..total.min(40));
    let v_metrics = ScrollMetrics::load(ui.ctx(), v_metrics_key, v_height);
    let key_dx = view.model.selected.search_horiz_delta;
    table.show(ui, key_dx, true, |ui| {
        columns::header(view, catalog, prev_range, ui, width, out);
        search_rows(
            view,
            catalog,
            ui,
            SearchRowsLayout {
                v_id,
                v_metrics_key,
                range_key,
                width,
                v_height,
                pad_rows,
                v_metrics,
                key_dx,
            },
            out,
        );
    });
}

fn prepare_v_scroll(
    view: &View,
    catalog: &Catalog,
    ui: &Ui,
    l: SearchRowsLayout,
    out: &mut Vec<Op>,
) -> (ScrollArea, Option<f64>) {
    let v_spring_id = l.v_id.with("v-spring");
    let reset = view.model.reset_scroll && catalog.ticket == view.model.ticket;
    cancel_scroll_on_manual_input(
        ui.ctx(),
        v_spring_id,
        l.v_metrics.rect,
        reset || view.model.selected.scroll_search.is_some(),
    );
    let scroll = ScrollArea::vertical()
        .id_salt(l.v_id)
        .max_height(l.v_height)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: false,
            ..egui::scroll_area::ScrollSource::ALL
        })
        .auto_shrink([false, false]);
    let row_h = theme::row_height(ui.ctx());
    let max_scroll = ((catalog.rows.len() + l.pad_rows) as f64 * f64::from(row_h)
        - f64::from(l.v_metrics.viewport))
    .max(0.);
    let explicit_offset = if reset {
        ScalarTrack::cancel_scroll_spring(ui.ctx(), v_spring_id);
        c::forget_list_selection(ui.ctx(), l.v_id);
        out.push(Op::Scrolled);
        Some(0.)
    } else if let Some(off) = marquee::list_auto_scroll_offset(
        ui.ctx(),
        l.v_id,
        v_spring_id,
        l.v_metrics.offset,
        max_scroll,
        l.v_metrics.rect,
    ) {
        Some(off)
    } else {
        let primary_row = view.model.selected.scroll_search.or_else(|| {
            view.model.selected.search_cursor.filter(|&row| {
                row < catalog.rows.len() && view.model.selected.primary == Some(catalog.at(row))
            })
        });
        if let Some(target_row) = view.model.selected.scroll_search {
            chase_row_scroll(
                ui.ctx(),
                l.v_id,
                v_spring_id,
                l.v_metrics,
                target_row,
                row_h,
            );
            out.push(Op::SearchScrolled);
        } else if l.key_dx.abs() > 0.1 {
            out.push(Op::SearchScrolled);
        }
        step_row_scroll(
            ui.ctx(),
            l.v_id,
            v_spring_id,
            primary_row,
            row_h,
            l.v_metrics.viewport,
            max_scroll,
        )
        .or_else(|| {
            list_exit::anchored_offset(
                ui.ctx(),
                l.v_id,
                search_context_hash(&view.model.filter),
                catalog.rows.len(),
                l.v_metrics.offset,
                row_h,
                |key, range| {
                    let first = range.start;
                    catalog
                        .page(range)
                        .position(|k| k == key)
                        .map(|n| first + n)
                },
            )
        })
    };
    (scroll, explicit_offset)
}

fn search_rows(
    view: &View,
    catalog: &Catalog,
    ui: &mut Ui,
    l: SearchRowsLayout,
    out: &mut Vec<Op>,
) {
    let total = catalog.rows.len();
    let (scroll, explicit_offset) = prepare_v_scroll(view, catalog, ui, l, out);
    let row_h = theme::row_height(ui.ctx());
    let mut shown_range = 0..0;
    let v_out = c::show_virtual_rows(
        scroll,
        ui,
        l.v_id,
        row_h,
        total + l.pad_rows,
        explicit_offset,
        |ui, range| {
            shown_range = rows::render_visible_search_rows(view, catalog, ui, l, range, out);
        },
    );
    marquee::handle_list_marquee(
        ui,
        ListMarqueeSpec {
            id: l.v_id,
            reordered: view.model.selected.marquee_needs_update(catalog, false),
            viewport: v_out.inner_rect,
            scroll_offset: v_out.offset,
            row_h,
            total_rows: total,
            drag: view.drag,
        },
        false,
        out,
    );
    let page_rows = ((v_out.inner_rect.height() / row_h).floor() as usize).max(1);
    v_out.store_metrics(ui.ctx(), l.v_metrics_key);
    ui.ctx().data_mut(|d| {
        d.insert_temp(l.range_key, shown_range);
        d.insert_temp(egui::Id::new(SEARCH_PAGE_ROWS_KEY), page_rows);
    });
}
