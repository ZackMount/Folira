use super::super::{
    View, cell, entry_presence_key,
    list_exit::{self, ListExitSync, TrackedRow},
    percentage_bar, percentage_label, percentage_split, percentage_val_width,
    row_selection_overlay,
    tooltip::{EntryTooltip, entry_tooltip},
};
use crate::{
    app::navigation::TreeFocus,
    browser::{Op, bytes, compact_count, date, fraction, name},
    commands::{Command, Panel},
    disk::{Metric, Object, Request, TreeSort},
    engine::Catalog,
};
use egui::{Rect, Sense, Ui, vec2};
use fs_index::{EntryId as Id, GlobalEntryId as Key, sort::SortOrder};
use std::hash::{Hash, Hasher};
use ui_kit::{
    components as c,
    motion::{SelectionPresence, SelectionPresenceSample},
    theme::{self, palette},
};

pub(super) fn col_metrics(ctx: &egui::Context) -> (f32, f32, f32) {
    let size_col = (ui_kit::text::measure_line(ctx, "999.9 GB", theme::TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 14.)
        .max(92.);
    let count_col = (ui_kit::text::measure_line(ctx, "999.9K", theme::TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 14.)
        .max(72.);
    let date_col =
        (ui_kit::text::measure_line(ctx, "2026-12-31 23:59", theme::TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + 14.)
            .max(154.);
    (size_col, count_col, date_col)
}

pub(super) fn min_table_width(ctx: &egui::Context) -> f32 {
    let (size_col, _, _) = col_metrics(ctx);
    // Core columns: Name (>= 120) + Share (96) + Logical + Allocated.
    (120. + 96. + 2. * size_col).ceil()
}

pub(super) fn columns(ctx: &egui::Context, rect: Rect) -> [Rect; 8] {
    columns_with_metrics(col_metrics(ctx), rect)
}

pub(super) fn columns_with_metrics(metrics: (f32, f32, f32), rect: Rect) -> [Rect; 8] {
    let mut left = rect.left();
    let width = rect.width();
    let (size_col, count_col, date_col) = metrics;
    let share = (width * 0.16).clamp(96., 144.);
    // Admit optional columns strictly from remaining room above a comfortable Name budget so
    // the column sum never exceeds `width` at any pane width or font size.
    let mut rem = (width - share - 2. * size_col - 192.).max(0.);
    let items = if rem >= count_col {
        rem -= count_col;
        count_col
    } else {
        0.
    };
    let counts = if rem >= 2. * count_col {
        rem -= 2. * count_col;
        count_col
    } else {
        0.
    };
    let modified = if rem >= date_col { date_col } else { 0. };
    let name = (width - share - 2. * size_col - items - 2. * counts - modified).max(0.);
    [
        name, share, size_col, size_col, items, counts, counts, modified,
    ]
    .map(|w| {
        let cell = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
        cell
    })
}

pub(super) fn draw_header(
    ui: &mut Ui,
    width: f32,
    disk: &Request,
    strings: &crate::i18n::Strings,
    out: &mut Vec<Op>,
) {
    let p = palette(ui.ctx());
    let (header, _response) =
        ui.allocate_exact_size(vec2(width, theme::header_height(ui.ctx())), Sense::hover());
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
    for (i, (rect, (label, sort_col))) in
        columns(ui.ctx(), header).into_iter().zip(cols).enumerate()
    {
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

fn clear_tree_blank_click(ui: &mut Ui, size: egui::Vec2, marquee_active: bool, out: &mut Vec<Op>) {
    if ui.allocate_exact_size(size, Sense::click()).1.clicked() && !marquee_active {
        out.push(Op::ClearSelection);
    }
}

fn tree_context_hash(disk: &Request) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    disk.volume.0.hash(&mut h);
    disk.root.id.0.hash(&mut h);
    disk.root.inode.hash(&mut h);
    (disk.tree_sort as u8).hash(&mut h);
    (disk.tree_order as u8).hash(&mut h);
    disk.expanded.len().hash(&mut h);
    let mut exp_xor = 0_u64;
    for obj in &disk.expanded {
        exp_xor ^= u64::from(obj.id.0).rotate_left(13) ^ obj.inode;
    }
    exp_xor.hash(&mut h);
    h.finish()
}

fn tree_data_rev(index: &fs_index::VolumeIndex, total_rows: usize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    index.revision().hash(&mut h);
    total_rows.hash(&mut h);
    h.finish()
}

fn sync_tree_exit(
    ctx: &egui::Context,
    catalog: &Catalog,
    disk: &Request,
    scroll_id: egui::Id,
    visible: &std::ops::Range<usize>,
    name_col_w: f32,
) -> list_exit::ListExitFrame {
    let index = catalog.volumes[&disk.volume].index();
    let total_rows = catalog.disk.tree.len();
    list_exit::sync(
        ctx,
        ListExitSync {
            id: scroll_id,
            context_hash: tree_context_hash(disk),
            data_rev: tree_data_rev(index, total_rows),
            scroll_row: visible.start,
            visible_len: visible.len(),
            total_rows,
        },
        || {
            visible
                .clone()
                .filter_map(|row_index| {
                    let (object, depth) = catalog.disk.tree[row_index];
                    if !object.current(index) {
                        return None;
                    }
                    let id = object.id;
                    let indent = 4. + (depth as f32 * theme::INDENT).min(name_col_w * 0.55) + 20.;
                    Some(TrackedRow {
                        row_index,
                        key: Key {
                            volume: disk.volume,
                            entry: id,
                        },
                        name: name(index, id).into_owned(),
                        dir: index.is_dir(id),
                        in_trash: crate::browser::is_in_trash(index, id),
                        indent_x: indent,
                    })
                })
                .collect()
        },
        |k| {
            !catalog.live(k)
                || k.volume != disk.volume
                || !catalog.disk.tree.iter().any(|x| x.0.id == k.entry)
        },
    )
}

pub(super) struct VisibleTreePass {
    pub scroll_id: egui::Id,
    pub width: f32,
    pub v_height: f32,
    pub row_h: f32,
    pub total_rows: usize,
    pub pad_rows: usize,
    pub list_active: bool,
    pub marquee_active: bool,
    pub per_row_mode: bool,
    pub backdrop_primary: Option<usize>,
    pub single_primary_key: Option<u64>,
}

pub(super) fn render_visible_tree_rows(
    view: &View<'_>,
    catalog: &Catalog,
    ui: &mut Ui,
    range: std::ops::Range<usize>,
    pass: &VisibleTreePass,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    let real_end = range.end.min(pass.total_rows);
    let visible = range.start.min(real_end)..real_end;
    let col_m = col_metrics(ui.ctx());
    let name_col_w = columns_with_metrics(
        col_m,
        Rect::from_min_size(egui::Pos2::ZERO, vec2(pass.width, pass.row_h)),
    )[0]
    .width();
    let index = catalog.volumes[&disk.volume].index();
    let exit = sync_tree_exit(
        ui.ctx(),
        catalog,
        disk,
        pass.scroll_id,
        &visible,
        name_col_w,
    );
    let mut presence = SelectionPresence::begin(
        ui.ctx(),
        pass.scroll_id,
        model.selected.revision(),
        pass.single_primary_key,
    );
    let primary_y_offset = pass
        .backdrop_primary
        .map_or(0., |row| exit.offset_above_row(row, pass.row_h));
    c::list_backdrop_with_offset(
        ui,
        pass.scroll_id,
        &c::ListBackdrop {
            left: ui.cursor().left(),
            first_row_top: ui.cursor().top(),
            first_row_index: range.start,
            width: pass.width,
            row_h: pass.row_h,
            visible: visible.clone(),
            primary: pass.backdrop_primary,
            active_focus: pass.list_active,
        },
        primary_y_offset,
    );
    let pct_val_w = percentage_val_width(ui.ctx());
    let mut batched = Vec::with_capacity(visible.len());
    for i in range {
        if i < pass.total_rows {
            exit.paint_before_row(ui, i, pass.width, pass.row_h, name_col_w);
            let (object, _) = catalog.disk.tree[i];
            if !object.current(index) && exit.is_active() {
                continue;
            }
            let key = Key {
                volume: disk.volume,
                entry: object.id,
            };
            let is_single_primary = !pass.per_row_mode && pass.backdrop_primary == Some(i);
            let selection = if is_single_primary {
                SelectionPresenceSample::INACTIVE
            } else {
                presence.sample(entry_presence_key(key), model.selected.contains(key))
            };
            if let Some(prepared) = prepare_tree_row(
                view,
                ui,
                out,
                TreeRowSpec {
                    index: i,
                    width: pass.width,
                    is_single_primary,
                    marquee_active: pass.marquee_active,
                    selection,
                    col_m,
                    pct_val_w,
                },
            ) {
                batched.push(prepared);
            }
        } else {
            clear_tree_blank_click(ui, vec2(pass.width, pass.row_h), pass.marquee_active, out);
        }
    }
    exit.paint_trailing(ui, real_end, pass.width, pass.row_h, name_col_w);
    exit.finish(ui.ctx());
    paint_batched_tree_rows(ui, index, &batched);
    presence.finish();
    let spare = (pass.v_height - (pass.total_rows + pass.pad_rows) as f32 * pass.row_h).max(0.);
    if spare > 1. {
        clear_tree_blank_click(ui, vec2(pass.width, spare), pass.marquee_active, out);
    }
}

#[derive(Clone, Copy)]
struct TreeRowSpec {
    index: usize,
    width: f32,
    is_single_primary: bool,
    marquee_active: bool,
    selection: SelectionPresenceSample,
    col_m: (f32, f32, f32),
    pct_val_w: f32,
}

struct VisibleTreeRow {
    id: Id,
    dir: bool,
    in_trash: bool,
    expanded: bool,
    toggle: Rect,
    glyph_rect: Rect,
    cols: [Rect; 8],
    pct_value: Rect,
    ratio: f32,
}

fn paint_batched_tree_rows(ui: &Ui, index: &fs_index::VolumeIndex, batched: &[VisibleTreeRow]) {
    let pal = palette(ui.ctx());
    // Pass 2: batch all disclosure chevrons and folder/file SF Symbols into one texture run.
    for row in batched {
        if row.dir {
            c::rotated_icon_at(
                ui,
                row.toggle,
                ("tree-chevron", row.id),
                row.expanded,
                c::Icon::ChevronRight,
                pal.subtext,
                std::f32::consts::FRAC_PI_2,
            );
        }
        let icon_color = if row.in_trash {
            pal.red
        } else if row.dir {
            pal.blue
        } else {
            pal.overlay
        };
        c::icon_at(
            ui,
            row.glyph_rect,
            if row.dir {
                c::Icon::Folder
            } else {
                c::Icon::File
            },
            icon_color,
        );
    }
    // Pass 3: batch all CoreText cells into one texture run.
    for row in batched {
        if row.in_trash {
            c::table_cell_strikethrough(ui, row.cols[0], name(index, row.id), pal.red, false);
        } else {
            cell(ui, row.cols[0], name(index, row.id), pal.text, false);
        }
        percentage_label(ui, row.pct_value, row.ratio);
        numbers(
            ui,
            &row.cols[2..],
            index.totals(row.id),
            index.modified(row.id),
        );
    }
}

fn prepare_tree_row(
    view: &View,
    ui: &mut Ui,
    out: &mut Vec<Op>,
    spec: TreeRowSpec,
) -> Option<VisibleTreeRow> {
    let model = view.model;
    let catalog = view.catalog.expect("ready");
    let disk = model.disk.as_ref().expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    let (object, depth) = catalog.disk.tree[spec.index];
    let id = object.id;
    let key = Key {
        volume: disk.volume,
        entry: id,
    };
    let row_h = theme::row_height(ui.ctx());
    let (rect, _response) = ui.allocate_exact_size(vec2(spec.width, row_h), Sense::hover());
    if !object.current(index) {
        return None;
    }
    let mut cols = columns_with_metrics(spec.col_m, rect);
    let root = id == disk.root.id;
    let x = rect.left() + 4. + (depth as f32 * theme::INDENT).min(cols[0].width() * 0.55);
    let toggle = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(20., row_h));
    let mut hit = rect;
    hit.min.x = toggle.right();
    let res = ui.interact(hit, ui.id().with(("entry", id)), Sense::click_and_drag());
    let list_active =
        view.focus.active_panel == Some(Panel::Tree) && view.focus.tree == TreeFocus::List;
    row_selection_overlay(
        ui,
        rect,
        spec.selection,
        !spec.marquee_active
            && (res.hovered() || model.hover == Some(key))
            && !spec.is_single_primary,
        list_active,
    );
    let dir = index.is_dir(id);
    let expanded = root || disk.expanded.contains(&Object::new(index, id));
    if dir
        && !root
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
    let glyph_rect = Rect::from_center_size(
        egui::pos2(toggle.right() + 9., toggle.center().y),
        egui::Vec2::splat(theme::ICON),
    );
    cols[0].min.x = toggle.right() + 9. + theme::ICON / 2. + 2.;
    let parent = if root { id } else { index.parent(id) };
    let ratio = fraction(
        disk.metric.bytes(index, id),
        disk.metric.bytes(index, parent),
    );
    let (pct_track, pct_value) = percentage_split(cols[1], spec.pct_val_w);
    percentage_bar(ui, ui.id().with(("tree-pct", id)), pct_track, ratio);
    if !spec.marquee_active {
        handle_row_interactions(view, &res, key, spec.index, dir, out);
    }
    if res.hovered() && !egui::Popup::is_any_open(ui.ctx()) {
        entry_tooltip(
            res,
            EntryTooltip {
                index,
                key,
                selected: &model.selected,
                strings: view.strings,
                metric: disk.metric,
                aggregate_weight: None,
            },
        );
        out.push(Op::Hover(Some(key)));
    }
    Some(VisibleTreeRow {
        id,
        dir,
        in_trash: crate::browser::is_in_trash(index, id),
        expanded,
        toggle,
        glyph_rect,
        cols,
        pct_value,
        ratio,
    })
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
            .drag
            .wants_file_drag(res.ctx.input(|inp| inp.modifiers))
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
    view.menu(Panel::Tree, res, key, out);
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
