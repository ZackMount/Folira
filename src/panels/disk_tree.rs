use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, cell, chase_row_scroll,
    marquee::{self, ListMarqueeSpec},
    percentage, row_overlay, shift_horiz_delta,
};
use crate::{
    app::navigation::{TREE_PAGE_ROWS_KEY, TreeFocus},
    browser::{Op, bytes, compact_count, date, fraction, grouped, name},
    commands::{Command, Panel},
    disk::{Metric, Object, Request, TreeSort},
};
use egui::{Rect, ScrollArea, Sense, Ui, vec2};
use fs_index::{EntryId as Id, GlobalEntryId as Key, sort::SortOrder};
use ui_kit::{
    components as c,
    motion::ScalarTrack,
    theme::{self, palette},
};

fn columns(rect: Rect) -> [Rect; 8] {
    let mut left = rect.left();
    let width = rect.width();
    // Admit optional columns only when their entire header and value fit.
    let items = if width >= 570. { 78. } else { 0. };
    let counts = if width >= 730. { 78. } else { 0. };
    let modified = if width >= 910. { 154. } else { 0. };
    let share = (width * 0.18).clamp(100., 152.);
    let name = width - share - 184. - items - 2. * counts - modified;
    [name, share, 92., 92., items, counts, counts, modified].map(|w| {
        let cell = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
        cell
    })
}
fn draw_header(
    ui: &mut Ui,
    width: f32,
    disk: &Request,
    strings: &crate::i18n::Strings,
    out: &mut Vec<Op>,
) {
    let p = palette(ui.ctx());
    let (header, _response) = ui.allocate_exact_size(vec2(width, theme::HEADER), Sense::hover());
    c::table_header(ui, header);
    let share_col = if disk.metric == Metric::Allocated {
        TreeSort::Allocated
    } else {
        TreeSort::Logical
    };
    let cols = [
        (strings.name, TreeSort::Name),
        (strings.parent_share, share_col),
        (strings.logical, TreeSort::Logical),
        (strings.allocated, TreeSort::Allocated),
        (strings.items, TreeSort::Items),
        (strings.files, TreeSort::Files),
        (strings.folders, TreeSort::Folders),
        (strings.modified, TreeSort::Modified),
    ];
    for (i, (rect, (label, sort_col))) in columns(header).into_iter().zip(cols).enumerate() {
        if !rect.is_positive() {
            continue;
        }
        let active = disk.tree_sort == sort_col && i != 1;
        let mut label_rect = rect;
        if active {
            label_rect.max.x -= 16.;
            let arrow =
                Rect::from_center_size(rect.right_center() - vec2(10., 0.), egui::Vec2::splat(13.));
            c::rotated_icon_at(
                ui,
                arrow,
                ("tree-sort-arrow", i),
                disk.tree_order == SortOrder::Asc,
                c::Icon::ChevronDown,
                p.accent[0],
                std::f32::consts::PI,
            );
        }
        c::heading_cell(ui, label_rect, label, i != 0);
        if ui
            .interact(rect, ui.id().with(("tree-sort", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            out.push(Op::TreeSort(sort_col));
        }
    }
}
pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let catalog = view.catalog.expect("published disk view");
    let disk = model.disk.as_ref().expect("published request");
    let index = catalog.volumes[&disk.volume].index();
    c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
        toolbar(ui, view, catalog, disk, index, out);
    });
    let avail_w = ui.available_width();
    let avail_h = ui.available_height();
    let width = avail_w.max(424.);
    let h_scroll = width > avail_w + 1.;
    let v_height = (avail_h - theme::HEADER - if h_scroll { 12. } else { 0. }).max(theme::ROW);
    let h_id = ui.id().with("disk-tree-h-scroll");
    let h_rect_key = h_id.with("rect");
    let prev_h_rect = ui.ctx().data(|d| d.get_temp::<Rect>(h_rect_key));
    let shift_dx = shift_horiz_delta(ui.ctx(), prev_h_rect);
    let mut h_area = ScrollArea::horizontal()
        .id_salt(h_id)
        .auto_shrink([false, false]);
    if shift_dx.abs() > 0.1
        && let Some(st) = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(h_id))
    {
        h_area = h_area.horizontal_scroll_offset((st.offset.x + shift_dx).max(0.));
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
fn tree_request_matches(catalog: &crate::engine::Catalog, disk: &Request) -> bool {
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
    catalog: &crate::engine::Catalog,
    spring_id: egui::Id,
    metrics: ScrollMetrics,
    total_with_pad: usize,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    cancel_scroll_on_manual_input(
        ui.ctx(),
        spring_id,
        metrics.rect,
        model.selected.scroll_tree || model.selected.scroll_tree_row.is_some(),
    );
    if model.selected.scroll_tree {
        let tree_ready = tree_request_matches(catalog, disk);
        if let Some(k) = model.selected.primary.filter(|k| k.volume == disk.volume)
            && let Some(row_idx) = catalog.disk.tree.iter().position(|x| x.0.id == k.entry)
        {
            let content_h = total_with_pad as f32 * theme::ROW;
            let max_scroll = (content_h - metrics.viewport).max(0.);
            let target_y =
                (row_idx as f32 * theme::ROW - metrics.viewport / 3.).clamp(0., max_scroll);
            ScalarTrack::chase_scroll(
                ui.ctx(),
                spring_id,
                metrics.offset,
                target_y,
                (metrics.viewport * 2.5).max(theme::ROW * 20.),
            );
            out.push(Op::TreeScrolled);
        } else if tree_ready {
            // Wait until the worker publishes the expanded tree before clearing `scroll_tree`.
            out.push(Op::TreeScrolled);
        }
    } else if let Some(row_idx) = model.selected.scroll_tree_row {
        chase_row_scroll(ui.ctx(), spring_id, metrics, row_idx, theme::ROW);
        out.push(Op::TreeScrolled);
    }
}

fn prepare_tree_scroll(
    ui: &Ui,
    view: &View<'_>,
    catalog: &crate::engine::Catalog,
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
    }
    let metrics = ScrollMetrics::load(ui.ctx(), metrics_id, v_height.max(theme::ROW * 6.));
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * theme::ROW) > v_height - theme::ROW);
    update_tree_scroll(
        ui,
        view,
        catalog,
        spring_id,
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
    let max_scroll = ((total_rows + pad_rows) as f32 * theme::ROW - metrics.viewport).max(0.);
    if let Some(offset) = marquee::list_auto_scroll_offset(
        ui.ctx(),
        scroll_id,
        spring_id,
        metrics.offset,
        max_scroll,
        metrics.rect,
    ) {
        scroll = scroll.vertical_scroll_offset(offset);
    } else if let Some(offset) = ScalarTrack::step_scroll_spring(ui.ctx(), spring_id) {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    scroll
}

fn tree_rows(
    view: &View<'_>,
    catalog: &crate::engine::Catalog,
    ui: &mut Ui,
    width: f32,
    v_height: f32,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    let scroll_id = ui.id().with("disk-tree-scroll");
    let metrics_id = scroll_id.with("metrics");
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * theme::ROW) > v_height - theme::ROW);
    let scroll = prepare_tree_scroll(ui, view, catalog, scroll_id, v_height, out);
    let selected_idx = model
        .selected
        .primary
        .filter(|k| k.volume == disk.volume)
        .and_then(|k| catalog.disk.tree.iter().position(|x| x.0.id == k.entry));
    let list_active =
        view.focus.active_panel == Some(Panel::Tree) && view.focus.tree == TreeFocus::List;
    let marquee_active = marquee::is_list_marquee_active(ui.ctx(), scroll_id);
    let output = scroll.show_rows(ui, theme::ROW, total_rows + pad_rows, |ui, range| {
        let real_end = range.end.min(total_rows);
        let list_top = ui.cursor().top() - range.start as f32 * theme::ROW;
        c::list_backdrop(
            ui,
            scroll_id,
            &c::ListBackdrop {
                left: ui.cursor().left(),
                top: list_top,
                width,
                row_h: theme::ROW,
                visible: range.start..real_end,
                primary: selected_idx,
                active_focus: list_active,
            },
        );
        for i in range {
            if i < total_rows {
                row(
                    view,
                    ui,
                    out,
                    i,
                    width,
                    selected_idx == Some(i),
                    marquee_active,
                );
            } else if ui
                .allocate_exact_size(vec2(width, theme::ROW), Sense::click())
                .1
                .clicked()
                && !marquee_active
            {
                out.push(Op::ClearSelection);
            }
        }
        let spare = (v_height - (total_rows + pad_rows) as f32 * theme::ROW).max(0.);
        if spare > 1.
            && ui
                .allocate_exact_size(vec2(width, spare), Sense::click())
                .1
                .clicked()
            && !marquee_active
        {
            out.push(Op::ClearSelection);
        }
    });
    marquee::handle_list_marquee(
        ui,
        ListMarqueeSpec {
            id: scroll_id,
            viewport: output.inner_rect,
            scroll_offset: output.state.offset.y,
            row_h: theme::ROW,
            total_rows,
            drag_behavior: view.drag_behavior,
        },
        true,
        out,
    );
    let page_rows = ((output.inner_rect.height() / theme::ROW).floor() as usize).max(1);
    ScrollMetrics {
        offset: output.state.offset.y,
        viewport: output.inner_rect.height(),
        rect: output.inner_rect,
    }
    .store(ui.ctx(), metrics_id);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(TREE_PAGE_ROWS_KEY), page_rows));
}
fn paint_disclosure(
    ui: &mut Ui,
    toggle: Rect,
    dir: bool,
    root: bool,
    expanded: bool,
    id: Id,
    out: &mut Vec<Op>,
) {
    let pal = palette(ui.ctx());
    if dir {
        c::rotated_icon_at(
            ui,
            toggle,
            ("tree-chevron", id),
            expanded,
            c::Icon::ChevronRight,
            pal.subtext,
            std::f32::consts::FRAC_PI_2,
        );
        if !root
            && ui
                .interact(toggle, ui.id().with(("expand", id)), Sense::click())
                .clicked()
        {
            if ui.ctx().input(|i| i.modifiers.alt) {
                out.push(Op::ExpandSubtree(id));
            } else {
                out.push(Op::Expand(id));
            }
        }
    }
    let glyph_rect = Rect::from_center_size(
        egui::pos2(toggle.right() + 9., toggle.center().y),
        egui::Vec2::splat(theme::ICON),
    );
    c::icon_at(
        ui,
        glyph_rect,
        if dir { c::Icon::Folder } else { c::Icon::File },
        if dir { pal.blue } else { pal.overlay },
    );
}
fn row(
    view: &View,
    ui: &mut Ui,
    out: &mut Vec<Op>,
    i: usize,
    width: f32,
    is_primary: bool,
    marquee_active: bool,
) {
    let model = view.model;
    let catalog = view.catalog.expect("ready");
    let disk = model.disk.as_ref().expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    let palette_values = palette(ui.ctx());
    let (object, depth) = catalog.disk.tree[i];
    let id = object.id;
    let key = Key {
        volume: disk.volume,
        entry: id,
    };
    let (rect, _response) = ui.allocate_exact_size(vec2(width, theme::ROW), Sense::hover());
    if !object.current(index) {
        return;
    }
    let mut cols = columns(rect);
    let root = id == disk.root.id;
    let x = rect.left() + 4. + (depth as f32 * theme::INDENT).min(cols[0].width() * 0.55);
    let toggle = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(20., theme::ROW));
    let mut hit = rect;
    hit.min.x = toggle.right();
    let res = ui.interact(hit, ui.id().with(("entry", id)), Sense::click_and_drag());
    let list_active =
        view.focus.active_panel == Some(Panel::Tree) && view.focus.tree == TreeFocus::List;
    let selected = model.selected.contains(key);
    row_overlay(
        ui,
        rect,
        selected && !is_primary,
        (res.hovered() || model.hover == Some(key)) && !selected,
        list_active,
    );
    let dir = index.is_dir(id);
    let expanded = root || disk.expanded.contains(&Object::new(index, id));
    paint_disclosure(ui, toggle, dir, root, expanded, id, out);
    cols[0].min.x = toggle.right() + 9. + theme::ICON / 2. + 2.;
    cell(ui, cols[0], name(index, id), palette_values.text, false);
    let totals = index.totals(id);
    let parent = if root { id } else { index.parent(id) };
    let ratio = fraction(
        disk.metric.bytes(index, id),
        disk.metric.bytes(index, parent),
    );
    percentage(ui, ui.id().with(("tree-pct", id)), cols[1], ratio);
    numbers(ui, &cols[2..], totals, index.modified(id));
    if !marquee_active {
        handle_row_interactions(view, &res, key, i, dir, out);
    }
    if res.hovered() && !egui::Popup::is_any_open(ui.ctx()) {
        c::tooltip(
            res,
            format!(
                "{} · {} {} · {} {} · {}",
                name(index, id),
                grouped(totals.files as usize),
                view.strings.files,
                grouped(totals.dirs as usize),
                view.strings.folders,
                date(index.modified(id))
            ),
        );
        out.push(Op::Hover(Some(key)));
    }
}
fn handle_row_interactions(
    view: &View,
    res: &egui::Response,
    key: Key,
    i: usize,
    dir: bool,
    out: &mut Vec<Op>,
) {
    if res.secondary_clicked() && !view.model.selected.contains(key) {
        out.push(Op::SelectTree(key, Some(i), egui::Modifiers::NONE));
    }
    if res.clicked() {
        out.push(Op::SelectTree(
            key,
            Some(i),
            res.ctx.input(|inp| inp.modifiers),
        ));
    }
    if res.drag_started_by(egui::PointerButton::Primary)
        && view
            .drag_behavior
            .wants_file_drag(res.ctx.input(|inp| inp.modifiers.ctrl))
    {
        out.push(Op::DragFiles(key));
    }
    if res.middle_clicked() {
        if dir {
            out.push(Op::Drill(key.entry));
        } else {
            out.push(Op::MiddleClickFile(key));
        }
    }
    view.menu(crate::commands::Panel::Tree, res, key, out);
    if res.double_clicked() {
        if res.ctx.input(|inp| inp.modifiers.command) {
            out.push(Op::Context(key, Command::Reveal));
        } else if dir {
            out.push(Op::Drill(key.entry));
        } else {
            out.push(Op::Context(key, Command::OpenItem));
        }
    }
}
fn toolbar(
    ui: &mut Ui,
    view: &View,
    catalog: &crate::engine::Catalog,
    disk: &crate::disk::Request,
    index: &fs_index::VolumeIndex,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    // Pin metric toggle on the left and volume picker on the right on one exact vertical axis
    // (`theme::BUTTON`); the bottom status bar already owns the interactive path breadcrumbs.
    let row_h = (theme::BUTTON)
        .max(ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, true).ceil() + 8.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), row_h),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::Space::XS;
            let tb_slot = |slot: u8| {
                view.focus.active_panel == Some(Panel::Tree)
                    && view.focus.tree == TreeFocus::Toolbar(slot)
            };
            let back_res = c::icon_button_enabled(
                ui,
                c::Icon::ChevronLeft,
                strings.disk_back,
                view.model.history.can_back(),
            );
            let back_f = tb_slot(0);
            c::paint_focus_ring_if(ui, back_res.rect, theme::Radius::CONTROL, back_f);
            if back_res.clicked()
                || (back_f && view.focus.activate && view.model.history.can_back())
            {
                out.push(Op::DiskBack);
            }
            let fwd_res = c::icon_button_enabled(
                ui,
                c::Icon::ChevronRight,
                strings.disk_forward,
                view.model.history.can_forward(),
            );
            let fwd_f = tb_slot(1);
            c::paint_focus_ring_if(ui, fwd_res.rect, theme::Radius::CONTROL, fwd_f);
            if fwd_res.clicked()
                || (fwd_f && view.focus.activate && view.model.history.can_forward())
            {
                out.push(Op::DiskForward);
            }
            ui.add_space(theme::Space::XS);
            ui.spacing_mut().item_spacing.x = theme::Space::SM;
            let mut mode = disk.metric;
            let seg_start = ui.cursor().min;
            let seg_changed = c::segmented(
                ui,
                &mut mode,
                &[
                    (Metric::Logical, strings.logical),
                    (Metric::Allocated, strings.allocated),
                ],
            );
            let seg_rect = Rect::from_min_max(
                egui::pos2(seg_start.x, ui.min_rect().top()),
                egui::pos2(
                    ui.cursor().left() - ui.spacing().item_spacing.x,
                    ui.min_rect().bottom(),
                ),
            );
            let seg_f = tb_slot(2);
            c::paint_focus_ring_if(ui, seg_rect, theme::Radius::CONTROL, seg_f);
            if seg_changed {
                out.push(Op::Metric(mode));
            } else if seg_f && view.focus.activate {
                let toggled = if disk.metric == Metric::Allocated {
                    Metric::Logical
                } else {
                    Metric::Allocated
                };
                out.push(Op::Metric(toggled));
            }

            let path = index.volume.mount.display().to_string();
            let volume_name = index
                .volume
                .mount
                .file_name()
                .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            toolbar_volume_picker(ui, view, catalog, &volume_name, &path, tb_slot(3), out);
        },
    );
}

fn toolbar_volume_picker(
    ui: &mut Ui,
    view: &View,
    catalog: &crate::engine::Catalog,
    volume_name: &str,
    path: &str,
    vol_focused: bool,
    out: &mut Vec<Op>,
) {
    let disk = view.model.disk.as_ref().expect("published request");
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let button = c::tooltip(
            c::button(
                ui,
                volume_name,
                c::ButtonSpec {
                    icon: Some(c::Icon::HardDrive),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::default()
                },
            ),
            path,
        );
        c::paint_focus_ring_if(ui, button.rect, theme::Radius::CONTROL, vol_focused);
        if vol_focused && view.focus.activate && catalog.volumes.len() > 1 {
            let ids: Vec<_> = catalog.volumes.keys().copied().collect();
            let pos = ids.iter().position(|&id| id == disk.volume).unwrap_or(0);
            out.push(Op::Choose(ids[(pos + 1) % ids.len()]));
        }
        egui::Popup::menu(&button).show(|ui| {
            ui.spacing_mut().item_spacing.y = theme::Space::XS;
            for (&id, volume) in &catalog.volumes {
                if c::pill(
                    ui,
                    volume.index().volume.mount.display().to_string(),
                    id == disk.volume,
                )
                .clicked()
                {
                    out.push(Op::Choose(id));
                    ui.close();
                }
            }
        });
    });
}

fn numbers(ui: &Ui, columns: &[Rect], totals: fs_index::Totals, modified: i64) {
    let palette_values = palette(ui.ctx());
    for (rect, text) in columns.iter().zip([
        bytes(totals.logical),
        bytes(totals.allocated),
        compact_count(u64::from(totals.files) + u64::from(totals.dirs)),
        compact_count(u64::from(totals.files)),
        compact_count(u64::from(totals.dirs)),
        date(modified),
    ]) {
        if rect.is_positive() {
            c::cell_role(
                ui,
                *rect,
                text,
                palette_values.subtext,
                true,
                theme::TextRole::MonoSmall,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
        browser::{Model, Op},
        disk::Request,
        engine::Engine,
        i18n::Locale,
        panels::{View, events::View as EventsView},
    };
    use egui::{Context, Event, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};
    use fs_index::{EntryId, VolumeId};
    use std::time::{Duration, Instant};

    struct DiskHarness {
        ctx: Context,
        engine: Engine,
        model: Model,
        settings: crate::preferences::Settings,
        focus: PanelFocus,
        sharing: Sharing,
        monitor: Monitor,
        pal: ui_kit::theme::Palette,
    }

    impl DiskHarness {
        fn step(&mut self, t: f64, events: Vec<Event>) -> egui::FullOutput {
            let strings = Locale::default().strings();
            let mut actions = vec![];
            let c = self.engine.catalog.read().unwrap();
            self.focus.active_panel = self.settings.tiles.focused();
            let table = crate::commands::table(
                self.settings.locale.resolve(),
                &self.settings.tiles,
                &self.settings.shortcuts,
                self.model.selected.primary.is_some(),
            );
            let view = crate::shell::View {
                s: strings,
                table: &table,
                panels: View {
                    sharing: &self.sharing,
                    events: EventsView {
                        monitor: &self.monitor,
                        store: None,
                        drops: 0,
                        exporting: false,
                        strings,
                        focused: false,
                    },
                    model: &self.model,
                    widths: theme::COLUMNS,
                    catalog: Some(&c),
                    strings,
                    table: &table,
                    fda: false,
                    focus: self.focus,
                    drag_behavior: self.settings.general.drag_behavior,
                },
                unread: false,
                workspace: self.settings.tiles.current(),
                modal_open: false,
                split_path_bar: self.settings.split_path_bar,
            };
            let out = self.ctx.run(
                RawInput {
                    time: Some(t),
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1680., 860.))),
                    viewports: std::iter::once((
                        egui::ViewportId::ROOT,
                        egui::ViewportInfo {
                            native_pixels_per_point: Some(2.0),
                            ..Default::default()
                        },
                    ))
                    .collect(),
                    ..RawInput::default()
                },
                |ctx| actions = view.draw(ctx, 72., &mut self.settings),
            );
            drop(c);
            self.apply_actions(actions);
            out
        }

        fn apply_actions(&mut self, actions: Vec<crate::shell::Action>) {
            let mut hover = None;
            for action in actions {
                let crate::shell::Action::Browse(op) = action else {
                    continue;
                };
                match op {
                    Op::Hover(key) => hover = key,
                    Op::TreeScrolled => {
                        self.model.selected.scroll_tree = false;
                        self.model.selected.scroll_tree_row = None;
                    }
                    Op::Select(key, row, mods, reveal) => {
                        let c = self.engine.catalog.read().unwrap();
                        self.model.selected.select(&c, key, row, mods);
                        if reveal {
                            let v = c.index(key.volume).unwrap();
                            let d = self.model.disk.as_mut().unwrap();
                            let parents = crate::browser::chain(v, key.entry);
                            let root_pos = parents.iter().position(|&pid| pid == d.root.id);
                            let start = if let Some(pos) = root_pos {
                                pos + 1
                            } else {
                                d.root = Object::new(v, EntryId::ROOT);
                                1
                            };
                            let end = parents.len().saturating_sub(1);
                            let old = d.expanded.len();
                            if start < end {
                                for &pid in &parents[start..end] {
                                    d.expanded.insert(Object::new(v, pid));
                                }
                            }
                            self.model.selected.scroll_tree = true;
                            if root_pos.is_none()
                                || old != d.expanded.len()
                                || !tree_request_matches(&c, d)
                            {
                                self.engine.disk(Some(d.clone())).unwrap();
                            }
                        }
                    }
                    Op::MapSize(sz) => {
                        if let Some(d) = self.model.disk.as_mut() {
                            d.size = sz;
                            self.engine.disk(Some(d.clone())).unwrap();
                        }
                    }
                    _ => {}
                }
            }
            self.model.hover = hover;
        }

        fn click_and_settle(&mut self, t: &mut f64, pos: egui::Pos2) -> egui::FullOutput {
            *t += 0.02;
            let _ = self.step(*t, vec![Event::PointerMoved(pos)]);
            *t += 0.02;
            let _ = self.step(
                *t,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            *t += 0.02;
            let mut out = self.step(
                *t,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            let mut step = 0;
            while step < 120 {
                if out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
                    >= Duration::from_secs(1)
                    && step > 5
                {
                    break;
                }
                *t += 0.016;
                step += 1;
                out = self.step(*t, vec![]);
            }
            out
        }
    }

    fn build_disk_harness(root: &std::path::Path, home: &std::path::Path) -> (DiskHarness, Id) {
        let ctx = Context::default();
        ui_kit::fonts::install(&ctx, true).unwrap();
        let pal = ui_kit::theme::Palette::new(false, ui_kit::theme::Accent::Monochrome);
        ui_kit::theme::apply(&ctx, ui_kit::theme::Look::default(), pal);

        let id = VolumeId(1);
        let mut engine = Engine::new(&ctx, home, vec![root.to_path_buf()]).unwrap();
        let mount = fs_macos::volumes::inspect(root).unwrap();
        engine.load(id, mount, false).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if engine.catalog.read().unwrap().index(id).is_some() {
                break;
            }
            let _ = engine.notices.recv_timeout(Duration::from_millis(20));
        }

        let (model, deps_id) = {
            let catalog = engine.catalog.read().unwrap();
            let index = catalog.index(id).unwrap();
            let dir_a = index.child(EntryId::ROOT, b"a").unwrap();
            let dir_b = index.child(dir_a, b"b").unwrap();
            let deps_id = index.child(dir_b, b"deps").unwrap();
            let model = Model {
                disk: Some(Request::new(index)),
                ..Default::default()
            };
            (model, deps_id)
        };
        engine.panels(false, true, false).unwrap();
        engine.disk(model.disk.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !engine.catalog.read().unwrap().disk.tree.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let mut settings = crate::preferences::Settings::default();
        settings.tiles.switch(1);
        (
            DiskHarness {
                ctx,
                engine,
                model,
                settings,
                focus: PanelFocus::default(),
                sharing: Sharing::new(),
                monitor: Monitor::default(),
                pal,
            },
            deps_id,
        )
    }

    #[test]
    fn treemap_select_paints_selection_pill_in_disk_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let root = home.join("scope");
        let deps = root.join("a/b/deps");
        std::fs::create_dir_all(&deps).unwrap();
        for i in 0..400 {
            std::fs::write(
                deps.join(format!("libwgpu-{i:04}.rlib")),
                vec![b'x'; 5000 - i * 10],
            )
            .unwrap();
        }
        let (mut harness, deps_id) = build_disk_harness(&root, &home);
        let mut time = 0.0;
        let _ = harness.step(time, vec![]);
        std::thread::sleep(Duration::from_millis(80));
        time += 0.5;
        let _ = harness.step(time, vec![]);

        {
            let catalog = harness.engine.catalog.read().unwrap();
            let index = catalog.index(VolumeId(1)).unwrap();
            let disk = harness.model.disk.as_mut().unwrap();
            disk.root = Object::new(index, deps_id);
            disk.expanded.clear();
        }
        harness.engine.disk(harness.model.disk.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if harness.engine.catalog.read().unwrap().disk.tree.len() == 401 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        time += 0.1;
        let _ = harness.step(time, vec![]);
        std::thread::sleep(Duration::from_millis(80));
        time += 0.1;
        let out_probe = harness.step(time, vec![]);

        let blocks = harness
            .ctx
            .data(|d| {
                d.get_temp::<std::sync::Arc<Vec<crate::map::Block>>>(egui::Id::new(
                    crate::app::navigation::TREEMAP_BLOCKS_KEY,
                ))
            })
            .expect("treemap blocks");
        let leaf_blocks: Vec<_> = blocks
            .iter()
            .copied()
            .filter(|b| !b.aggregate && b.id != deps_id)
            .collect();
        let map_origin = out_probe
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if m.vertices.len() > 400 => Some(pos2(
                    m.vertices
                        .iter()
                        .map(|v| v.pos.x)
                        .fold(f32::INFINITY, f32::min),
                    m.vertices
                        .iter()
                        .map(|v| v.pos.y)
                        .fold(f32::INFINITY, f32::min),
                )),
                _ => None,
            })
            .expect("treemap mesh");

        for &pick_i in &[179usize, 320] {
            let block = leaf_blocks[pick_i.min(leaf_blocks.len() - 1)];
            let click_pos = map_origin + block.rect.center().to_vec2();
            let out = harness.click_and_settle(&mut time, click_pos);
            assert_eq!(
                harness.model.selected.primary.map(|k| k.entry),
                Some(block.id)
            );
            assert!(harness.model.disk.as_ref().unwrap().expanded.is_empty());
            let fill = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Rect(r)
                        if r.stroke.width >= 1.2
                            && r.rect.width() > 300.
                            && (r.rect.height() - (theme::ROW - 2.)).abs() < 2.
                            && r.rect.center().y < map_origin.y =>
                    {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing disk tree pill for pick={pick_i}"));
            assert_ne!(fill, harness.pal.mantle);
            assert_ne!(fill, harness.pal.base);
        }
        harness.engine.shutdown().unwrap();
    }
}
