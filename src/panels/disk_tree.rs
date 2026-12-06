use super::{View, cell, keep_row_visible, percentage, row_bg, shift_horiz_delta};
use crate::{
    app::navigation::{TREE_PAGE_ROWS_KEY, TreeFocus},
    browser::{Op, bytes, chain, compact_count, date, fraction, grouped, name},
    commands::{Command, Panel},
    disk::{Metric, Object, Request, TreeSort},
};
use egui::{Rect, ScrollArea, Sense, Ui, vec2};
use fs_index::{EntryId as Id, GlobalEntryId as Key, sort::SortOrder};
use ui_kit::{
    components as c,
    motion::{Presence, ScalarTrack, Spring},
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
fn tree_rows(
    view: &View<'_>,
    catalog: &crate::engine::Catalog,
    ui: &mut Ui,
    width: f32,
    v_height: f32,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let scroll_id = ui.id().with("disk-tree-scroll");
    let spring_id = scroll_id.with("scroll-spring");
    let metrics_id = scroll_id.with("metrics");
    let (last_offset, last_viewport) = ui
        .ctx()
        .data(|d| d.get_temp::<(f32, f32)>(metrics_id))
        .unwrap_or((0., v_height.max(theme::ROW * 6.)));
    if ui
        .ctx()
        .input(|i| i.smooth_scroll_delta.y.abs() > 0.5 || i.raw_scroll_delta.y.abs() > 0.5)
    {
        ScalarTrack::cancel_scroll_spring(ui.ctx(), spring_id);
    }
    let total_rows = catalog.disk.tree.len();
    let pad_rows = usize::from((total_rows as f32 * theme::ROW) > v_height - theme::ROW);
    let mut keep_visible_offset = None;
    if model.selected.scroll_tree {
        if let Some(k) = model.selected.primary
            && let Some(row_idx) = catalog.disk.tree.iter().position(|x| x.0.id == k.entry)
        {
            let content_h = (total_rows + pad_rows) as f32 * theme::ROW;
            let max_scroll = (content_h - last_viewport).max(0.);
            let target_y = (row_idx as f32 * theme::ROW - last_viewport / 3.).clamp(0., max_scroll);
            ScalarTrack::start_scroll_spring(ui.ctx(), spring_id, last_offset, target_y);
        }
        out.push(Op::TreeScrolled);
    } else if let Some(row_idx) = model.selected.scroll_tree_row {
        ScalarTrack::cancel_scroll_spring(ui.ctx(), spring_id);
        let next = keep_row_visible(last_offset, last_viewport, row_idx, theme::ROW);
        if (next - last_offset).abs() > 0.5 {
            keep_visible_offset = Some(next);
        }
        out.push(Op::TreeScrolled);
    }
    let mut scroll = ScrollArea::vertical()
        .id_salt("disk-tree-rows")
        .max_height(v_height)
        .auto_shrink([false, false]);
    if let Some(offset) =
        keep_visible_offset.or_else(|| ScalarTrack::step_scroll_spring(ui.ctx(), spring_id))
    {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    let selected_idx = model
        .selected
        .primary
        .and_then(|k| catalog.disk.tree.iter().position(|x| x.0.id == k.entry));
    let output = scroll.show_rows(ui, theme::ROW, total_rows + pad_rows, |ui, range| {
        let list_top = ui.cursor().top() - range.start as f32 * theme::ROW;
        for i in range {
            if i < total_rows {
                row(
                    view,
                    ui,
                    out,
                    i,
                    width,
                    selected_idx == Some(i),
                    model.selected.jump_serial,
                );
            } else if ui
                .allocate_exact_size(vec2(width, theme::ROW), Sense::click())
                .1
                .clicked()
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
        {
            out.push(Op::ClearSelection);
        }
        if let Some(idx) = selected_idx {
            paint_selection_bar(ui, scroll_id, list_top, idx);
        }
    });
    let page_rows = ((output.inner_rect.height() / theme::ROW).floor() as usize).max(1);
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            metrics_id,
            (output.state.offset.y, output.inner_rect.height()),
        );
        d.insert_temp(egui::Id::new(TREE_PAGE_ROWS_KEY), page_rows);
    });
}
fn paint_selection_bar(ui: &Ui, scroll_id: egui::Id, list_top: f32, idx: usize) {
    let animated_y = ScalarTrack::spring(
        ui.ctx(),
        scroll_id.with("sel-indicator"),
        idx as f32 * theme::ROW,
        Spring::Snappy,
    );
    let bar = Rect::from_min_size(
        egui::pos2(ui.min_rect().left(), list_top + animated_y),
        vec2(3., theme::ROW),
    );
    ui.painter()
        .rect_filled(bar, 0., palette(ui.ctx()).accent[0]);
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
    jump_serial: u64,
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
    row_bg(
        ui,
        rect,
        i,
        model.selected.items.contains_key(&key),
        res.hovered() || model.hover == Some(key),
        list_active,
    );
    if is_primary && jump_serial > 0 {
        let pulse_key = ui.id().with(("tree-jump-pulse", jump_serial, id));
        let last_key = egui::Id::new("tree-jump-pulse-last");
        let prev = ui.ctx().data_mut(|d| {
            let slot = d.get_temp_mut_or(last_key, pulse_key);
            let old = *slot;
            *slot = pulse_key;
            old
        });
        if prev != pulse_key {
            Presence::forget(ui.ctx(), prev);
        }
        let pulse = Presence::item_enter(ui.ctx(), pulse_key, true, 0.);
        if pulse.flash() > 0.01 {
            ui.painter().rect_filled(
                rect,
                0.,
                palette_values.accent[0].gamma_multiply(0.22 * pulse.flash()),
            );
        }
    }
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
    handle_row_interactions(view, &res, key, i, dir, out);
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
    if res.secondary_clicked() && !view.model.selected.items.contains_key(&key) {
        out.push(Op::SelectTree(key, Some(i), egui::Modifiers::NONE));
    }
    if res.clicked() {
        out.push(Op::SelectTree(
            key,
            Some(i),
            res.ctx.input(|inp| inp.modifiers),
        ));
    }
    if res.drag_started() {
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
    // Pin metric toggle on the left and volume picker on the right so changing volume names
    // never shifts the Logical / Allocated switch position.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::Space::XS;
        let tb_slot = |slot: u8| {
            view.focus.active_panel == Some(Panel::Tree)
                && view.focus.tree == TreeFocus::Toolbar(slot)
        };
        let back_res = ui
            .add_enabled_ui(view.model.history.can_back(), |ui| {
                c::icon_button(ui, c::Icon::ChevronLeft, strings.disk_back, false)
            })
            .inner;
        let back_f = tb_slot(0);
        c::paint_focus_ring_if(ui, back_res.rect, theme::Radius::CONTROL, back_f);
        if back_res.clicked() || (back_f && view.focus.activate && view.model.history.can_back()) {
            out.push(Op::DiskBack);
        }
        let fwd_res = ui
            .add_enabled_ui(view.model.history.can_forward(), |ui| {
                c::icon_button(ui, c::Icon::ChevronRight, strings.disk_forward, false)
            })
            .inner;
        let fwd_f = tb_slot(1);
        c::paint_focus_ring_if(ui, fwd_res.rect, theme::Radius::CONTROL, fwd_f);
        if fwd_res.clicked() || (fwd_f && view.focus.activate && view.model.history.can_forward()) {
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
            seg_start,
            egui::pos2(
                ui.cursor().left() - ui.spacing().item_spacing.x,
                seg_start.y + theme::BUTTON,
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
        let vol_reserve =
            ui_kit::text::measure_line(ui.ctx(), &volume_name, theme::TextRole::Body, false)
                .width_pt
                .ceil()
                + 52.;
        let crumb_max = (ui.available_width() - vol_reserve).max(48.);
        let ancestors = chain(index, disk.root.id);
        if ancestors.len() > 1 {
            let labels: Vec<(String, bool)> = ancestors
                .iter()
                .enumerate()
                .map(|(idx, &id)| {
                    let label = if idx == 0 {
                        path.clone()
                    } else {
                        name(index, id).into_owned()
                    };
                    (label, true)
                })
                .collect();
            let refs: Vec<(&str, bool)> = labels
                .iter()
                .map(|(label, is_dir)| (label.as_str(), *is_dir))
                .collect();
            if let Some(clicked) = c::path_breadcrumbs(ui, &refs, crumb_max, "") {
                out.push(Op::Drill(ancestors[clicked]));
            }
        }

        toolbar_volume_picker(ui, view, catalog, &volume_name, &path, tb_slot(3), out);
    });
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
