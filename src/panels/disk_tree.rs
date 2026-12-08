mod rows;
mod toolbar;

#[cfg(test)]
mod tests;

use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, chase_row_scroll, entry_presence_key,
    list_exit,
    marquee::{self, ListMarqueeSpec},
    shift_horiz_delta, step_row_scroll,
};
use crate::{
    app::navigation::{TREE_PAGE_ROWS_KEY, TreeFocus},
    browser::Op,
    commands::Panel,
    disk::{Object, Request, TreeSort},
    engine::Catalog,
};
use egui::{Rect, ScrollArea, Ui};
use fs_index::sort::SortOrder;
use rows::{VisibleTreePass, draw_header, min_table_width, render_visible_tree_rows};
use ui_kit::{components as c, motion::ScalarTrack, theme};

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let catalog = view.catalog.expect("published disk view");
    let disk = model.disk.as_ref().expect("published request");
    let index = catalog.volumes[&disk.volume].index();
    c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
        toolbar::toolbar(ui, view, catalog, disk, index, out);
    });
    let avail_w = ui.available_width().floor().max(1.);
    let avail_h = ui.available_height();
    let width = avail_w.max(min_table_width(ui.ctx()));
    let h_scroll = width > avail_w + 1.;
    let row_h = theme::row_height(ui.ctx());
    let header_h = theme::header_height(ui.ctx());
    let v_height = (avail_h - header_h - if h_scroll { 12. } else { 0. }).max(row_h);
    let h_id = ui.id().with("disk-tree-h-scroll");
    let h_rect_key = h_id.with("rect");
    let prev_h_rect = ui.ctx().data(|d| d.get_temp::<Rect>(h_rect_key));
    let shift_dx = shift_horiz_delta(ui.ctx(), prev_h_rect);
    let mut h_area = ScrollArea::horizontal()
        .id_salt(h_id)
        .auto_shrink([false, false])
        .scroll_bar_visibility(if h_scroll {
            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
        } else {
            egui::scroll_area::ScrollBarVisibility::AlwaysHidden
        });
    if !h_scroll {
        h_area = h_area.horizontal_scroll_offset(0.);
    } else if shift_dx.abs() > 0.1
        && let Some(st) = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(h_id))
    {
        h_area =
            h_area.horizontal_scroll_offset((st.offset.x + shift_dx).clamp(0., width - avail_w));
    }
    let h_out = h_area.show(ui, |ui| {
        ui.set_min_width(width);
        ui.spacing_mut().item_spacing.y = 0.;
        draw_header(ui, width, disk, strings, out);
        tree_rows(view, catalog, ui, width, v_height, out);
    });
    ui.ctx()
        .data_mut(|d| d.insert_temp(h_rect_key, h_out.inner_rect));
}

fn tree_request_matches(catalog: &Catalog, disk: &Request) -> bool {
    catalog.disk.request.as_ref().is_some_and(|r| {
        r.volume == disk.volume
            && r.instance == disk.instance
            && r.root == disk.root
            && r.expanded == disk.expanded
            && r.tree_sort == disk.tree_sort
            && r.tree_order == disk.tree_order
    })
}

fn update_tree_scroll(
    ui: &Ui,
    view: &View<'_>,
    catalog: &Catalog,
    scroll_id: egui::Id,
    metrics: ScrollMetrics,
    total_with_pad: usize,
    out: &mut Vec<Op>,
) {
    let spring_id = scroll_id.with("scroll-spring");
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    cancel_scroll_on_manual_input(
        ui.ctx(),
        spring_id,
        metrics.rect,
        model.selected.scroll_tree || model.selected.scroll_tree_row.is_some(),
    );
    let row_h = theme::row_height(ui.ctx());
    if model.selected.scroll_tree {
        let tree_ready = tree_request_matches(catalog, disk);
        if let Some(k) = model.selected.primary.filter(|k| k.volume == disk.volume)
            && let Some(row_idx) = catalog.disk.tree.iter().position(|x| x.0.id == k.entry)
        {
            let content_h = total_with_pad as f32 * row_h;
            let max_scroll = (content_h - metrics.viewport).max(0.);
            let target_y = (row_idx as f32 * row_h - metrics.viewport / 3.).clamp(0., max_scroll);
            ScalarTrack::chase_scroll(
                ui.ctx(),
                spring_id,
                metrics.offset,
                target_y,
                (metrics.viewport * 2.5).max(row_h * 20.),
            );
            out.push(Op::TreeScrolled);
        } else if tree_ready {
            // Wait until the worker publishes the expanded tree before clearing `scroll_tree`.
            out.push(Op::TreeScrolled);
        }
    } else if let Some(row_idx) = model.selected.scroll_tree_row {
        chase_row_scroll(ui.ctx(), scroll_id, spring_id, metrics, row_idx, row_h);
        out.push(Op::TreeScrolled);
    }
}

fn prepare_tree_scroll(
    ui: &Ui,
    view: &View<'_>,
    catalog: &Catalog,
    scroll_id: egui::Id,
    v_height: f32,
    out: &mut Vec<Op>,
) -> ScrollArea {
    let disk = view.model.disk.as_ref().expect("published request");
    let spring_id = scroll_id.with("scroll-spring");
    let metrics_id = scroll_id.with("metrics");
    let tree_ctx = (disk.volume, disk.root, disk.tree_sort, disk.tree_order);
    let ctx_id = scroll_id.with("tree-context");
    let prev_ctx = ui
        .ctx()
        .data(|d| d.get_temp::<(fs_index::VolumeId, Object, TreeSort, SortOrder)>(ctx_id));
    if prev_ctx != Some(tree_ctx) {
        ui.ctx().data_mut(|d| d.insert_temp(ctx_id, tree_ctx));
        c::forget_list_selection(ui.ctx(), scroll_id);
        list_exit::forget(ui.ctx(), scroll_id);
    }
    let row_h = theme::row_height(ui.ctx());
    let metrics = ScrollMetrics::load(ui.ctx(), metrics_id, v_height.max(row_h * 6.));
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * row_h) > v_height - row_h);
    update_tree_scroll(
        ui,
        view,
        catalog,
        scroll_id,
        metrics,
        total_rows + pad_rows,
        out,
    );
    let mut scroll = ScrollArea::vertical()
        .id_salt("disk-tree-rows")
        .max_height(v_height)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: false,
            ..egui::scroll_area::ScrollSource::ALL
        })
        .auto_shrink([false, false]);
    let max_scroll = ((total_rows + pad_rows) as f32 * row_h - metrics.viewport).max(0.);
    let primary_row = view.model.selected.scroll_tree_row.or_else(|| {
        view.model
            .selected
            .primary
            .filter(|k| k.volume == disk.volume)
            .and_then(|k| catalog.disk.tree.iter().position(|x| x.0.id == k.entry))
    });
    if let Some(offset) = marquee::list_auto_scroll_offset(
        ui.ctx(),
        scroll_id,
        spring_id,
        metrics.offset,
        max_scroll,
        metrics.rect,
    ) {
        scroll = scroll.vertical_scroll_offset(offset);
    } else if let Some(offset) = step_row_scroll(
        ui.ctx(),
        scroll_id,
        spring_id,
        primary_row,
        row_h,
        metrics.viewport,
        max_scroll,
    ) {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    scroll
}

fn tree_rows(
    view: &View<'_>,
    catalog: &Catalog,
    ui: &mut Ui,
    width: f32,
    v_height: f32,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    let scroll_id = ui.id().with("disk-tree-scroll");
    let row_h = theme::row_height(ui.ctx());
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * row_h) > v_height - row_h);
    let scroll = prepare_tree_scroll(ui, view, catalog, scroll_id, v_height, out);
    let selected_idx = model
        .selected
        .primary
        .filter(|k| k.volume == disk.volume)
        .and_then(|k| catalog.disk.tree.iter().position(|x| x.0.id == k.entry));
    let list_active =
        view.focus.active_panel == Some(Panel::Tree) && view.focus.tree == TreeFocus::List;
    let marquee_active = marquee::is_list_marquee_active(ui.ctx(), scroll_id);
    // Hand every row over to per-row animated pills during marquee / multi-select so the
    // single-row gliding pill never chases or collides across adjacent selected rows.
    let per_row_mode = marquee_active || model.selected.len() > 1;
    let backdrop_primary = (!per_row_mode).then_some(selected_idx).flatten();
    let single_primary_key = (!per_row_mode)
        .then_some(model.selected.primary.filter(|k| k.volume == disk.volume))
        .flatten()
        .map(entry_presence_key);
    let pass = VisibleTreePass {
        scroll_id,
        width,
        v_height,
        row_h,
        total_rows,
        pad_rows,
        list_active,
        marquee_active,
        per_row_mode,
        backdrop_primary,
        single_primary_key,
    };
    let output = scroll.show_rows(ui, row_h, total_rows + pad_rows, |ui, range| {
        render_visible_tree_rows(view, catalog, ui, range, &pass, out);
    });
    finish_tree_rows(ui, view, scroll_id, &output, row_h, total_rows, out);
}

fn finish_tree_rows(
    ui: &mut Ui,
    view: &View<'_>,
    scroll_id: egui::Id,
    output: &egui::scroll_area::ScrollAreaOutput<()>,
    row_h: f32,
    total_rows: usize,
    out: &mut Vec<Op>,
) {
    marquee::handle_list_marquee(
        ui,
        ListMarqueeSpec {
            id: scroll_id,
            viewport: output.inner_rect,
            scroll_offset: output.state.offset.y,
            row_h,
            total_rows,
            drag: view.drag,
        },
        true,
        out,
    );
    let page_rows = ((output.inner_rect.height() / row_h).floor() as usize).max(1);
    ScrollMetrics {
        offset: output.state.offset.y,
        viewport: output.inner_rect.height(),
        rect: output.inner_rect,
    }
    .store(ui.ctx(), scroll_id.with("metrics"));
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREE_PAGE_ROWS_KEY), page_rows));
}
