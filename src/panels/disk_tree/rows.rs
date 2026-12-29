use super::super::{
    View, entry_presence_key,
    list_exit::{self, ListExitSync, TrackedRow},
    percentage_bar, percentage_label, percentage_split, percentage_val_width,
    tooltip::{EntryTooltip, entry_tooltip},
};
use super::{layout, values};
use crate::{
    app::navigation::TreeFocus,
    browser::{Op, bytes, compact_count, created_date, date, name, path},
    commands::{Command, Panel},
    disk::{Object, Request},
    engine::Catalog,
};
use egui::{Rect, Sense, Ui, pos2, vec2};
use fs_index::{EntryId as Id, GlobalEntryId as Key};
use std::hash::{Hash, Hasher};
use ui_kit::{
    components as c,
    motion::{SelectionPresence, SelectionPresenceSample},
    theme::{self, palette},
};

fn clear_tree_blank_click(ui: &mut Ui, size: egui::Vec2, marquee_active: bool, out: &mut Vec<Op>) {
    if ui.allocate_exact_size(size, Sense::click()).1.clicked() && !marquee_active {
        out.push(Op::ClearSelection);
    }
}

pub(super) fn tree_context_hash(disk: &Request) -> u64 {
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

#[derive(Clone, Copy)]
struct NameShift {
    base_depth: f32,
    indent_step: f32,
    pan_offset: f32,
}

fn sync_tree_exit(
    ctx: &egui::Context,
    catalog: &Catalog,
    disk: &Request,
    pass: &VisibleTreePass,
    visible: &std::ops::Range<usize>,
    shift: NameShift,
) -> list_exit::ListExitFrame {
    let index = catalog.volumes[&disk.volume].index();
    let name_col_w = pass.widths[0];
    list_exit::sync(
        ctx,
        ListExitSync {
            id: pass.scroll_id,
            context_hash: tree_context_hash(
                catalog.disk.request.as_ref().expect("published request"),
            ),
            data_rev: egui::Id::new((catalog.disk.revision, pass.total_rows)).value(),
            scroll_row: visible.start,
            visible_len: visible.len(),
            total_rows: pass.total_rows,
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
                    let indent = (layout::row_toggle_x(
                        0.,
                        depth,
                        shift.base_depth,
                        shift.indent_step,
                        shift.pan_offset,
                    ) + 20.)
                        .clamp(4., name_col_w);
                    Some(TrackedRow {
                        row_index,
                        key: list_exit::Key::Entry(Key {
                            volume: disk.volume,
                            entry: id,
                        }),
                        name: name(index, id).into_owned(),
                        icon: list_exit::RowIcon::File(path(index, id), index.is_dir(id)),
                        in_trash: crate::browser::is_in_trash(index, id),
                        indent_x: indent,
                    })
                })
                .collect()
        },
        Some(&|key| key.gone(catalog)),
    )
}

pub(super) struct VisibleTreePass {
    pub scroll_id: egui::Id,
    pub pan_id: egui::Id,
    pub widths: [f32; 9],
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

fn update_name_shift(
    ctx: &egui::Context,
    index: &fs_index::VolumeIndex,
    tree: &[(Object, u32)],
    visible: &std::ops::Range<usize>,
    pass: &VisibleTreePass,
) -> NameShift {
    let name_col_w = pass.widths[0];
    let (min_depth, content_w) =
        layout::measure_visible_name_span(ctx, index, tree, visible, name_col_w);
    let base_depth = layout::sample_base_depth(ctx, pass.scroll_id, min_depth);
    let mut pan = layout::load_pan(ctx, pass.pan_id);
    pan.content_w = content_w;
    pan.offset = pan.offset.clamp(0., (content_w - name_col_w).max(0.));
    layout::store_pan(ctx, pass.pan_id, pan);
    NameShift {
        base_depth,
        indent_step: layout::indent_step(name_col_w),
        pan_offset: pan.offset,
    }
}

pub(super) fn render_visible_tree_rows(
    view: &View<'_>,
    catalog: &Catalog,
    ui: &mut Ui,
    range: std::ops::Range<usize>,
    pass: &VisibleTreePass,
    out: &mut Vec<Op>,
) -> f32 {
    let model = view.model;
    let disk = model.disk.as_ref().expect("published request");
    let real_end = range.end.min(pass.total_rows);
    let visible = range.start.min(real_end)..real_end;
    let name_col_w = pass.widths[0];
    let index = catalog.volumes[&disk.volume].index();
    let shift = update_name_shift(ui.ctx(), index, &catalog.disk.tree, &visible, pass);
    let base_depth = shift.base_depth;
    let exit = sync_tree_exit(ui.ctx(), catalog, disk, pass, &visible, shift);
    let mut presence = SelectionPresence::begin(
        ui.ctx(),
        pass.scroll_id,
        model.selected.revision(),
        pass.single_primary_key,
    );
    let primary_y_offset = pass
        .backdrop_primary
        .map_or(0., |row| exit.offset_above_row(row, pass.row_h));
    let left_edge = ui.cursor().left();
    let backdrop = c::ListBackdrop {
        left: left_edge,
        first_row_top: ui.cursor().top(),
        first_row_index: range.start,
        width: pass.width,
        row_h: pass.row_h,
        visible: visible.clone(),
        primary: pass.backdrop_primary,
        active_focus: pass.list_active,
    };
    let backdrop_stroke =
        c::list_backdrop_with_offset(ui, pass.scroll_id, &backdrop, primary_y_offset);
    let pct_val_w = percentage_val_width(ui.ctx());
    let values = values::visible(ui.ctx(), pass.scroll_id, &catalog.disk, index, &visible);
    let mut batched = Vec::with_capacity(visible.len());
    for i in visible.clone() {
        exit.paint_before_row(ui, i, pass.width, pass.row_h, name_col_w);
        let (object, _) = catalog.disk.tree[i];
        let Some(values) = values[i - visible.start].filter(|_| object.current(index)) else {
            continue;
        };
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
        let (enter_alpha, enter_dy) = exit.enter_sample(list_exit::Key::Entry(key));
        let row_spec = TreeRowSpec {
            index: i,
            values,
            widths: pass.widths,
            width: pass.width,
            is_single_primary,
            marquee_active: pass.marquee_active,
            selection,
            enter_alpha,
            enter_dy,
            shift,
            pct_val_w,
        };
        batched.push(prepare_tree_row(view, ui, out, row_spec));
    }
    exit.paint_trailing(ui, real_end, pass.width, pass.row_h, name_col_w);
    exit.finish(ui.ctx());
    paint_batched_tree_rows(
        ui,
        index,
        view.strings,
        (left_edge, left_edge + name_col_w),
        &batched,
    );
    c::paint_selection_strokes(
        ui.painter(),
        backdrop_stroke,
        batched.iter().filter_map(|row| row.selection_stroke),
    );
    presence.finish();
    // A deleted last row collapses against its surviving neighbour. Reserving
    // scrollbar clearance earlier would push the exit below the viewport.
    for _ in real_end..range.end {
        clear_tree_blank_click(ui, vec2(pass.width, pass.row_h), pass.marquee_active, out);
    }
    let spare = (pass.v_height - (pass.total_rows + pass.pad_rows) as f32 * pass.row_h).max(0.);
    if spare > 1. {
        clear_tree_blank_click(ui, vec2(pass.width, spare), pass.marquee_active, out);
    }
    base_depth
}

#[derive(Clone, Copy)]
struct TreeRowSpec {
    index: usize,
    values: values::Values,
    widths: [f32; 9],
    width: f32,
    is_single_primary: bool,
    marquee_active: bool,
    selection: SelectionPresenceSample,
    enter_alpha: f32,
    enter_dy: f32,
    shift: NameShift,
    pct_val_w: f32,
}

struct VisibleTreeRow {
    id: Id,
    dir: bool,
    in_trash: bool,
    expanded: bool,
    enter_alpha: f32,
    toggle: Rect,
    glyph_rect: Rect,
    label_rect: Rect,
    cols: [Rect; 9],
    pct_value: Rect,
    values: values::Values,
    selection_stroke: Option<c::SelectionStroke>,
}

fn paint_batched_tree_rows(
    ui: &mut Ui,
    index: &fs_index::VolumeIndex,
    strings: &'static crate::i18n::Strings,
    name_x: (f32, f32),
    batched: &[VisibleTreeRow],
) {
    let pal = palette(ui.ctx());
    let clip = ui.clip_rect();
    // Reserve a 3 pt gutter inside the right edge so panned/clipped glyphs stay crisp next to
    // the Name column separator hairline without breaking single-batch GPU rendering.
    let name_clip = clip.intersect(Rect::from_min_max(
        pos2(name_x.0, clip.top()),
        pos2((name_x.1 - 3.).max(name_x.0), clip.bottom()),
    ));
    // Pass 2a: batch disclosure chevrons (SF Symbol atlas), then Pass 2b: entry icons (single
    // native RGBA atlas or SF Symbol atlas) so GPU texture binds stay minimal.
    if name_clip.is_positive() {
        c::paint_row_batch(
            ui,
            batched,
            |row| row.enter_alpha,
            |ui, row| {
                if row.dir
                    && row.toggle.max.x >= name_clip.left()
                    && row.toggle.min.x <= name_clip.right()
                {
                    let name_painter = ui.painter().with_clip_rect(name_clip);
                    c::disclosure_chevron(
                        &name_painter,
                        ui.id().with(("tree-chevron", row.id)),
                        row.toggle,
                        row.expanded,
                        pal.subtext,
                    );
                }
            },
        );
        c::paint_row_batch(
            ui,
            batched,
            |row| row.enter_alpha,
            |ui, row| {
                if row.glyph_rect.max.x >= name_clip.left()
                    && row.glyph_rect.min.x <= name_clip.right()
                {
                    let name_painter = ui.painter().with_clip_rect(name_clip);
                    let full_path = path(index, row.id);
                    c::paint_entry_icon(
                        &name_painter,
                        Rect::from_center_size(
                            row.glyph_rect.center(),
                            egui::Vec2::splat(theme::ICON),
                        ),
                        &full_path,
                        row.dir,
                        row.in_trash,
                    );
                }
            },
        );
        // Pass 3a: batch all Name column CoreText cells under the shared column clip rect so
        // horizontal panning never re-rasterizes glyphs or breaks GPU draw-call batching.
        c::paint_row_batch(
            ui,
            batched,
            |row| row.enter_alpha,
            |ui, row| {
                if row.label_rect.left() < name_clip.right() {
                    let name_painter = ui.painter().with_clip_rect(name_clip);
                    let color = if row.in_trash { pal.red } else { pal.text };
                    c::table_cell_untruncated(
                        &name_painter,
                        row.label_rect,
                        &name(index, row.id),
                        color,
                        row.in_trash,
                    );
                }
            },
        );
    }
    // Pass 3b: batch all pinned metric CoreText cells into one texture run.
    c::paint_row_batch(
        ui,
        batched,
        |row| row.enter_alpha,
        |ui, row| {
            if ui.is_rect_visible(row.pct_value) {
                percentage_label(ui, row.pct_value, row.values.ratio);
            }
            numbers(ui, row, index, strings, pal.subtext);
        },
    );
}

struct RowNameGeo {
    toggle: Rect,
    toggle_hit: Rect,
    glyph_rect: Rect,
    label_rect: Rect,
}

fn row_name_geometry(name_col: Rect, rect: Rect, depth: u32, shift: NameShift) -> RowNameGeo {
    let x = layout::row_toggle_x(
        name_col.left(),
        depth,
        shift.base_depth,
        shift.indent_step,
        shift.pan_offset,
    );
    let toggle = Rect::from_min_size(pos2(x, rect.top()), vec2(20., rect.height()));
    let toggle_hit = toggle.intersect(name_col);
    let glyph_rect = Rect::from_center_size(
        pos2(toggle.right() + 9., toggle.center().y),
        egui::Vec2::splat(theme::ICON),
    );
    let label_left = toggle.right() + 9. + theme::ICON / 2. + 2.;
    let label_rect = Rect::from_min_max(
        pos2(label_left, rect.top()),
        pos2(name_col.right().max(label_left + 1.), rect.bottom()),
    );
    RowNameGeo {
        toggle,
        toggle_hit,
        glyph_rect,
        label_rect,
    }
}

fn prepare_tree_row(
    view: &View,
    ui: &mut Ui,
    out: &mut Vec<Op>,
    spec: TreeRowSpec,
) -> VisibleTreeRow {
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
    #[cfg(test)]
    list_exit::record_row(ui.ctx(), key, rect);
    let shift_y = vec2(0., spec.enter_dy);
    let cols = layout::column_rects(&spec.widths, rect.translate(shift_y));
    let root = id == disk.root.id;
    let geo = row_name_geometry(cols[0], rect.translate(shift_y), depth, spec.shift);
    let mut hit = rect;
    if geo.toggle_hit.is_positive() {
        hit.min.x = geo.toggle_hit.right();
    }
    let identity = (disk.instance, object);
    let res = ui.interact(
        hit,
        ui.id().with(("entry", identity)),
        Sense::click_and_drag(),
    );
    let list_active =
        view.focus.active_panel == Some(Panel::Tree) && view.focus.tree == TreeFocus::List;
    let selection_stroke = c::table_row_selection_overlay(
        ui,
        rect,
        !spec.marquee_active
            && (res.hovered() || model.hover == Some(key))
            && !spec.is_single_primary,
        spec.selection,
        list_active,
    );
    let dir = index.is_dir(id);
    let expanded = root || disk.expanded.contains(&object);
    if dir
        && !root
        && geo.toggle_hit.is_positive()
        && ui
            .interact(
                geo.toggle_hit,
                ui.id().with(("expand", identity)),
                Sense::click(),
            )
            .clicked()
    {
        if ui.ctx().input(|i| i.modifiers.alt) {
            out.push(Op::ExpandSubtree(id));
        } else {
            out.push(Op::Expand(id));
        }
    }
    let ratio = spec.values.ratio;
    let (pct_track, pct_value) = percentage_split(cols[1], spec.pct_val_w);
    percentage_bar(ui, ui.id().with(("tree-pct", identity)), pct_track, ratio);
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
    VisibleTreeRow {
        id,
        dir,
        in_trash: crate::browser::is_in_trash(index, id),
        expanded,
        enter_alpha: spec.enter_alpha,
        toggle: geo.toggle,
        glyph_rect: geo.glyph_rect,
        label_rect: geo.label_rect,
        cols,
        pct_value,
        values: spec.values,
        selection_stroke,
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

fn numbers(
    ui: &Ui,
    row: &VisibleTreeRow,
    index: &fs_index::VolumeIndex,
    strings: &crate::i18n::Strings,
    color: egui::Color32,
) {
    let totals = row.values.totals;
    // Optional columns have zero width on narrow panes. Cull them before
    // doing time-zone conversion and string formatting for every visible row.
    for (i, &rect) in row.cols.iter().enumerate().skip(2) {
        if !rect.is_positive() || !ui.is_rect_visible(rect) {
            continue;
        }
        let text = match i {
            2 => bytes(totals.logical),
            3 => bytes(totals.allocated),
            4 => compact_count(u64::from(totals.files) + u64::from(totals.dirs)),
            5 => compact_count(u64::from(totals.files)),
            6 => compact_count(u64::from(totals.dirs)),
            7 => created_date(index.created_raw(row.id), strings),
            8 => date(row.values.modified),
            _ => unreachable!(),
        };
        c::cell_role(ui, rect, text, color, true, theme::TextRole::MonoSmall);
    }
}
