mod layout;
mod rows;
mod toolbar;
mod values;

#[cfg(test)]
mod tests;

use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, chase_row_scroll, entry_presence_key,
    list_exit,
    marquee::{self, ListMarqueeSpec},
    step_row_scroll,
};
use crate::{
    app::navigation::{TREE_PAGE_ROWS_KEY, TreeFocus},
    browser::Op,
    commands::Panel,
    disk::{Object, Request, TreeSort},
    engine::Catalog,
};
use egui::{Rect, ScrollArea, Ui, pos2};
use fs_index::sort::SortOrder;
use layout::{TableSpec, draw_header};
use rows::{VisibleTreePass, render_visible_tree_rows};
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
    let stage = ui.available_rect_before_wrap();
    let tree_state_key =
        egui::Id::new((disk.volume, disk.root, disk.tree_sort, disk.tree_order)).value();
    c::animated_list(ui, ui.id().with("disk-tree-stage"), stage, |ui| {
        let avail_w = ui.available_width().floor().max(1.);
        let spec = layout::table_spec(
            ui.ctx(),
            avail_w,
            view.tree_name_width,
            disk.tree_sort == TreeSort::Created,
        );
        let table = c::TableViewport::new(ui, "disk-tree-h-scroll", spec.table_w);
        let pan_id = ui.id().with("disk-tree-name-pan");
        let name_consumed_wheel = layout::consume_name_wheel(
            ui.ctx(),
            pan_id,
            spec.widths[0],
            table.previous,
            table.scrollable,
        );
        table.show(ui, 0., !name_consumed_wheel, |ui| {
            draw_header(ui, &spec, pan_id, view.tree_name_width, disk, strings, out);
            tree_rows(view, catalog, ui, &spec, pan_id, table.body_height, out);
        });
        reconcile_settled_name_width(ui, view, &spec, out);
        (tree_state_key, ())
    });
}

/// Once a settled pane/window resize has converged a custom `Name` width back to `auto_name_w`,
/// clear the stale anchor so subsequent resizes remain fully adaptive.
fn reconcile_settled_name_width(ui: &Ui, view: &View<'_>, spec: &TableSpec, out: &mut Vec<Op>) {
    let width_key = ui.id().with("disk-tree-prev-avail-w");
    let prev_avail_w = ui.ctx().data(|d| d.get_temp::<f32>(width_key));
    ui.ctx()
        .data_mut(|d| d.insert_temp(width_key, spec.avail_w));
    if let Some(pref) = view.tree_name_width
        && spec.auto_active
        && (spec.avail_w - pref.anchor_w).abs() > 1.
        && prev_avail_w.is_some_and(|prev| (prev - spec.avail_w).abs() <= 0.5)
        && !ui.ctx().input(|i| i.pointer.any_down())
        && !out.iter().any(|op| matches!(op, Op::TreeNameWidth(_)))
    {
        out.push(Op::TreeNameWidth(None));
    }
}

fn tree_request_matches(catalog: &Catalog, disk: &Request) -> bool {
    catalog.disk.request.as_ref().is_some_and(|r| {
        r.volume == disk.volume
            && r.instance == disk.instance
            && r.root == disk.root
            && r.reveal == disk.reveal
            && r.expanded == disk.expanded
            && r.tree_sort == disk.tree_sort
            && r.tree_order == disk.tree_order
    })
}

#[derive(Clone)]
struct RowLookup {
    tree: std::sync::Weak<Vec<(Object, u32)>>,
    object: Object,
    row: Option<usize>,
}

fn selected_row(ui: &Ui, view: &View<'_>, catalog: &Catalog, disk: &Request) -> Option<usize> {
    let selected = &view.model.selected;
    let key = selected
        .primary_current(catalog)
        .filter(|key| key.volume == disk.volume)?;
    let projection = &catalog.disk;
    let object = Object::new(catalog.volumes[&key.volume].index(), key.entry);
    if disk.reveal == Some(object) {
        return projection
            .request
            .as_ref()
            .filter(|p| p.reveal == Some(object))
            .and(projection.reveal_row);
    }
    if let Some((row, _)) = selected.tree_anchor
        && projection.tree.get(row).is_some_and(|r| r.0 == object)
    {
        return Some(row);
    }
    let id = ui.id().with("selected-tree-row");
    let tree = std::sync::Arc::downgrade(&projection.tree);
    if let Some(cached) = ui.ctx().data(|data| data.get_temp::<RowLookup>(id))
        && cached.object == object
        && cached.tree.ptr_eq(&tree)
    {
        return cached.row;
    }
    let row = projection.tree.iter().position(|r| r.0 == object);
    ui.ctx()
        .data_mut(|data| data.insert_temp(id, RowLookup { tree, object, row }));
    row
}

#[derive(Clone, Copy)]
struct TreeRows {
    count: usize,
    selected: Option<usize>,
}

fn update_tree_scroll(
    ui: &Ui,
    view: &View<'_>,
    catalog: &Catalog,
    scroll_id: egui::Id,
    metrics: ScrollMetrics,
    rows: TreeRows,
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
        if tree_ready && let Some(row_idx) = rows.selected {
            let content_h = rows.count as f64 * f64::from(row_h);
            let max_scroll = (content_h - f64::from(metrics.viewport)).max(0.);
            let target_y = (row_idx as f64 * f64::from(row_h) - f64::from(metrics.viewport) / 3.)
                .clamp(0., max_scroll);
            ScalarTrack::chase_scroll(
                ui.ctx(),
                spring_id,
                metrics.offset,
                target_y,
                f64::from((metrics.viewport * 2.5).max(row_h * 20.)),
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
    pan_id: egui::Id,
    v_height: f32,
    out: &mut Vec<Op>,
) -> (ScrollArea, Option<f64>, Option<usize>) {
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
        layout::reset_pan_and_depth(ui.ctx(), pan_id, scroll_id);
    }
    let row_h = theme::row_height(ui.ctx());
    let metrics = ScrollMetrics::load(ui.ctx(), metrics_id, v_height.max(row_h * 6.));
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * row_h) > v_height - row_h);
    let selected = selected_row(ui, view, catalog, disk);
    update_tree_scroll(
        ui,
        view,
        catalog,
        scroll_id,
        metrics,
        TreeRows {
            count: total_rows + pad_rows,
            selected,
        },
        out,
    );
    let scroll = ScrollArea::vertical()
        .id_salt("disk-tree-rows")
        .max_height(v_height)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: false,
            ..egui::scroll_area::ScrollSource::ALL
        })
        .auto_shrink([false, false]);
    let max_scroll =
        ((total_rows + pad_rows) as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
    let primary_row = view.model.selected.scroll_tree_row.or(selected);
    let explicit_offset = marquee::list_auto_scroll_offset(
        ui.ctx(),
        scroll_id,
        spring_id,
        metrics.offset,
        max_scroll,
        metrics.rect,
    )
    .or_else(|| {
        step_row_scroll(
            ui.ctx(),
            scroll_id,
            spring_id,
            primary_row,
            row_h,
            metrics.viewport,
            max_scroll,
        )
    })
    .or_else(|| {
        list_exit::anchored_offset(
            ui.ctx(),
            scroll_id,
            rows::tree_context_hash(disk),
            total_rows,
            metrics.offset,
            row_h,
            |key, range| {
                let first = range.start;
                catalog.disk.tree[range]
                    .iter()
                    .position(|(o, _)| o.id == key.entry)
                    .map(|n| first + n)
            },
        )
    });
    (scroll, explicit_offset, selected)
}

fn tree_rows(
    view: &View<'_>,
    catalog: &Catalog,
    ui: &mut Ui,
    spec: &TableSpec,
    pan_id: egui::Id,
    v_height: f32,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    let scroll_id = ui.id().with("disk-tree-scroll");
    let row_h = theme::row_height(ui.ctx());
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * row_h) > v_height - row_h);
    let (scroll, explicit_offset, selected_idx) =
        prepare_tree_scroll(ui, view, catalog, scroll_id, pan_id, v_height, out);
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
        pan_id,
        widths: spec.widths,
        width: spec.table_w,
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
    let mut base_depth = 0.0_f32;
    let output = c::show_virtual_rows(
        scroll,
        ui,
        scroll_id,
        row_h,
        total_rows + pad_rows,
        explicit_offset,
        |ui, range| {
            base_depth = render_visible_tree_rows(view, catalog, ui, range, &pass, out);
        },
    );
    finish_tree_rows(
        ui,
        view,
        FinishTree {
            scroll_id,
            pan_id,
            name_col_w: spec.widths[0],
            base_depth,
            row_h,
            total_rows,
        },
        &output,
        out,
    );
}

#[derive(Clone, Copy)]
struct FinishTree {
    scroll_id: egui::Id,
    pan_id: egui::Id,
    name_col_w: f32,
    base_depth: f32,
    row_h: f32,
    total_rows: usize,
}

fn finish_tree_rows(
    ui: &mut Ui,
    view: &View<'_>,
    info: FinishTree,
    output: &c::VirtualRowsOutput<()>,
    out: &mut Vec<Op>,
) {
    let viewport = output.inner_rect;
    let name_rect = Rect::from_min_max(
        viewport.min,
        pos2(
            (viewport.left() + info.name_col_w).min(viewport.right()),
            viewport.bottom(),
        ),
    );
    let visible_name = name_rect.intersect(ui.clip_rect());
    let mut pan = layout::load_pan(ui.ctx(), info.pan_id);
    pan.body_rect = visible_name;
    let max_pan = (pan.content_w - info.name_col_w).max(0.);
    pan.offset = pan.offset.clamp(0., max_pan);
    let step = layout::indent_step(info.name_col_w);
    let left_alpha = ((pan.offset + info.base_depth * step) / 12.).clamp(0., 1.);
    let right_alpha = ((max_pan - pan.offset) / 12.).clamp(0., 1.);
    if visible_name.is_positive() {
        c::column_pan_edges(ui.painter(), name_rect, left_alpha, right_alpha);
    }
    let track = Rect::from_min_max(
        pos2(
            name_rect.left(),
            (name_rect.bottom() - 12.).max(name_rect.top()),
        ),
        name_rect.max,
    )
    .intersect(ui.clip_rect());
    let on_name_bar = max_pan > 1.
        && track.is_positive()
        && ui
            .ctx()
            .input(|i| i.pointer.press_origin().is_some_and(|p| track.contains(p)));
    if max_pan > 1.
        && track.is_positive()
        && c::column_h_scrollbar(
            ui,
            info.scroll_id.with("name-h-bar"),
            track,
            &mut pan.offset,
            info.name_col_w,
            pan.content_w,
            pan.active,
        )
    {
        ui.ctx().request_repaint();
    }
    layout::store_pan(ui.ctx(), info.pan_id, pan);
    if !on_name_bar {
        marquee::handle_list_marquee(
            ui,
            ListMarqueeSpec {
                id: info.scroll_id,
                reordered: view
                    .model
                    .selected
                    .marquee_needs_update(view.catalog.expect("published tree"), true),
                viewport,
                scroll_offset: output.offset,
                row_h: info.row_h,
                total_rows: info.total_rows,
                drag: view.drag,
            },
            true,
            out,
        );
    }
    let page_rows = ((viewport.height() / info.row_h).floor() as usize).max(1);
    output.store_metrics(ui.ctx(), info.scroll_id.with("metrics"));
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREE_PAGE_ROWS_KEY), page_rows));
}
