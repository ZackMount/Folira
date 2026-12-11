use super::super::shift_horiz_delta;
use crate::{
    browser::{Op, name},
    disk::{Metric, Object, Request, TreeSort},
    preferences::TreeNameWidth,
};
use egui::{Context, Id, Rect, Sense, Ui, pos2, vec2};
use fs_index::{VolumeIndex, sort::SortOrder};
use ui_kit::{
    components as c,
    motion::ScalarTrack,
    theme::{self, palette},
};

/// Fixed horizontal chrome before the filename cell: left margin + chevron + icon + gap.
pub(super) const TREE_PREFIX_W: f32 = 4. + 20. + 9. + theme::ICON * 0.5 + 2.;
/// Minimum width allowed for the Disk Tree `Name` column.
pub(super) const MIN_NAME_WIDTH: f32 = 120.;
/// Pane resize distance (pt) over which a custom `Name` width smoothly relaxes back to
/// `auto_name_w` so shrinking never truncates trailing columns and widening leaves no dead gap.
const RESIZE_ADAPT_SPAN: f32 = 80.;
/// Magnetic snap margin (pt) around `auto_name_w` while dragging the `Name` column divider.
pub(super) const AUTO_SNAP_MARGIN: f32 = 8.;

#[derive(Clone, Copy, Debug)]
pub(super) struct TableSpec {
    pub widths: [f32; 9],
    pub table_w: f32,
    pub avail_w: f32,
    pub auto_name_w: f32,
    pub auto_active: bool,
}

#[derive(Clone, Copy)]
pub(super) struct NamePanState {
    /// Horizontal pan offset (pt) inside the Name column (`0..=max_pan`).
    pub offset: f32,
    /// Widest visible row width (pt) measured in the Name column's local space.
    pub content_w: f32,
    /// Visible screen rect of the Name column body from the previous frame.
    pub body_rect: Rect,
    /// Highlight the slim overlay scrollbar while actively panning via wheel/trackpad.
    pub active: bool,
}

impl Default for NamePanState {
    fn default() -> Self {
        Self {
            offset: 0.,
            content_w: 0.,
            body_rect: Rect::NOTHING,
            active: false,
        }
    }
}

pub(super) fn indent_step(name_col_w: f32) -> f32 {
    if name_col_w < 180. {
        11.
    } else {
        theme::INDENT
    }
}

pub(super) fn col_metrics(ctx: &Context) -> (f32, f32, f32) {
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

#[cfg(test)]
pub(super) fn min_table_width(ctx: &Context) -> f32 {
    let (size_col, _, _) = col_metrics(ctx);
    // Core columns: Name (>= 120) + Share (96) + Logical + Allocated.
    (MIN_NAME_WIDTH + 96. + 2. * size_col).ceil()
}

fn layout_columns(
    metrics: (f32, f32, f32),
    avail_w: f32,
    force_created: bool,
) -> ([f32; 8], f32, f32) {
    let (size_col, count_col, date_col) = metrics;
    let base_w = avail_w.max((MIN_NAME_WIDTH + 96. + 2. * size_col).ceil());
    let share = (base_w * 0.16).clamp(96., 144.);
    // Admit optional columns strictly from remaining room above a comfortable Name budget so
    // the default column sum never exceeds `base_w` at any pane width or font size.
    let mut rem = (base_w - share - 2. * size_col - 192.).max(0.);
    let created = if force_created {
        rem = (rem - date_col).max(0.);
        date_col
    } else {
        0.
    };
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
    let modified = if rem >= date_col {
        rem -= date_col;
        date_col
    } else {
        0.
    };
    let created = if created > 0. {
        created
    } else if rem >= date_col {
        date_col
    } else {
        0.
    };
    let right = [
        share, size_col, size_col, items, counts, counts, created, modified,
    ];
    let right_sum: f32 = right.iter().sum();
    let auto_name_w = (base_w - right_sum).max(MIN_NAME_WIDTH);
    (right, right_sum, auto_name_w)
}

fn resolve_name_width(
    metrics: (f32, f32, f32),
    avail_w: f32,
    auto_name_w: f32,
    custom_name: Option<TreeNameWidth>,
    force_created: bool,
) -> (f32, bool) {
    let Some(pref) = custom_name else {
        return (auto_name_w, true);
    };
    let width = pref.width.clamp(MIN_NAME_WIDTH, theme::COLUMN_MAX);
    let delta = avail_w - pref.anchor_w;
    if delta.abs() <= 0.5 {
        return (width, (width - auto_name_w).abs() <= 0.5);
    }
    let (_, _, anchor_auto) = layout_columns(metrics, pref.anchor_w, force_created);
    let t = (delta.abs() / RESIZE_ADAPT_SPAN).clamp(0., 1.);
    let effective = if width > anchor_auto {
        if delta > 0. {
            // Widened override + growing pane: drain overflow cleanly, then expand with auto.
            width.max(auto_name_w)
        } else {
            // Widened override + shrinking pane: relax toward auto so trailing columns never clip.
            width + (auto_name_w - width) * t
        }
    } else if delta < 0. {
        // Narrowed override + shrinking pane: drain trailing gap, then shrink 1:1 with auto.
        width.min(auto_name_w)
    } else {
        // Narrowed override + growing pane: relax toward auto so maximizing fills edge-to-edge.
        width + (auto_name_w - width) * t
    };
    let effective = effective.clamp(MIN_NAME_WIDTH, theme::COLUMN_MAX);
    (effective, (effective - auto_name_w).abs() <= 0.5)
}

pub(super) fn table_spec_with_metrics(
    metrics: (f32, f32, f32),
    avail_w: f32,
    custom_name: Option<TreeNameWidth>,
    force_created: bool,
) -> TableSpec {
    let (right, right_sum, auto_name_w) = layout_columns(metrics, avail_w, force_created);
    let (name_w, auto_active) =
        resolve_name_width(metrics, avail_w, auto_name_w, custom_name, force_created);
    let widths = [
        name_w, right[0], right[1], right[2], right[3], right[4], right[5], right[6], right[7],
    ];
    let table_w = (name_w + right_sum).max(avail_w);
    TableSpec {
        widths,
        table_w,
        avail_w,
        auto_name_w,
        auto_active,
    }
}

pub(super) fn table_spec(
    ctx: &Context,
    avail_w: f32,
    custom_name: Option<TreeNameWidth>,
    force_created: bool,
) -> TableSpec {
    table_spec_with_metrics(col_metrics(ctx), avail_w, custom_name, force_created)
}

pub(super) fn column_rects(widths: &[f32; 9], rect: Rect) -> [Rect; 9] {
    let mut left = rect.left();
    widths.map(|w| {
        let cell = Rect::from_min_size(pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
        cell
    })
}

#[cfg(test)]
pub(super) fn columns(ctx: &Context, rect: Rect) -> [Rect; 9] {
    let spec = table_spec(ctx, rect.width(), None, false);
    column_rects(&spec.widths, rect)
}

pub(super) fn load_pan(ctx: &Context, pan_id: Id) -> NamePanState {
    ctx.data(|d| d.get_temp::<NamePanState>(pan_id))
        .unwrap_or_default()
}

pub(super) fn store_pan(ctx: &Context, pan_id: Id, state: NamePanState) {
    ctx.data_mut(|d| d.insert_temp(pan_id, state));
}

pub(super) fn reset_pan_and_depth(ctx: &Context, pan_id: Id, scroll_id: Id) {
    let prev = load_pan(ctx, pan_id);
    store_pan(
        ctx,
        pan_id,
        NamePanState {
            offset: 0.,
            content_w: 0.,
            body_rect: prev.body_rect,
            active: false,
        },
    );
    let _ = ScalarTrack::snap(ctx, scroll_id.with("tree-base-depth"), 0.);
}

/// Apply trackpad / Shift+wheel horizontal scrolling to the `Name` column with native scroll
/// chaining: consumes horizontal input while the `Name` column can pan in that direction and
/// releases to the outer table `ScrollArea` once hitting either end (or hovering right columns).
pub(super) fn consume_name_wheel(
    ctx: &Context,
    pan_id: Id,
    name_col_w: f32,
    outer_rect: Option<Rect>,
    outer_h_scroll: bool,
) -> bool {
    let mut state = load_pan(ctx, pan_id);
    state.active = false;
    let max_pan = (state.content_w - name_col_w).max(0.);
    if max_pan <= 1. {
        if state.offset != 0. {
            state.offset = 0.;
        }
        store_pan(ctx, pan_id, state);
        return false;
    }
    state.offset = state.offset.clamp(0., max_pan);
    let hit_rect = if outer_h_scroll {
        state.body_rect.is_positive().then_some(state.body_rect)
    } else {
        outer_rect.or_else(|| state.body_rect.is_positive().then_some(state.body_rect))
    };
    let Some(hit) = hit_rect else {
        store_pan(ctx, pan_id, state);
        return false;
    };
    let hovered = ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| hit.contains(p)));
    if !hovered {
        store_pan(ctx, pan_id, state);
        return false;
    }
    let (smooth_x, smooth_y) = ctx.input(|i| (-i.smooth_scroll_delta.x, i.smooth_scroll_delta.y));
    let shift_dx = shift_horiz_delta(ctx, Some(hit));
    let dx = if shift_dx.abs() > 0.1 {
        shift_dx
    } else if smooth_x.abs() > 0.5 && smooth_x.abs() >= smooth_y.abs() * 0.75 {
        smooth_x
    } else {
        0.
    };
    if dx.abs() <= 0.1 {
        store_pan(ctx, pan_id, state);
        return false;
    }
    let can_pan = (dx > 0. && state.offset < max_pan - 0.5) || (dx < 0. && state.offset > 0.5);
    if !can_pan && outer_h_scroll {
        store_pan(ctx, pan_id, state);
        return false;
    }
    state.offset = (state.offset + dx).clamp(0., max_pan);
    state.active = true;
    store_pan(ctx, pan_id, state);
    true
}

/// Minimum depth across currently visible rows and the widest visible row's width inside the
/// `Name` column (measured relative to `min_depth`, in O(visible) with CoreText measure cache).
pub(super) fn measure_visible_name_span(
    ctx: &Context,
    index: &VolumeIndex,
    tree: &[(Object, u32)],
    visible: &std::ops::Range<usize>,
    name_col_w: f32,
) -> (u32, f32) {
    let mut min_depth = u32::MAX;
    for i in visible.clone() {
        let (object, depth) = tree[i];
        if object.current(index) {
            min_depth = min_depth.min(depth);
        }
    }
    if min_depth == u32::MAX {
        return (0, 0.);
    }
    let step = indent_step(name_col_w);
    let mut content_w = 0.0_f32;
    for i in visible.clone() {
        let (object, depth) = tree[i];
        if !object.current(index) {
            continue;
        }
        let rel_indent = (depth.saturating_sub(min_depth) as f32) * step;
        let text_w =
            ui_kit::text::measure_line(ctx, &name(index, object.id), theme::TextRole::Body, false)
                .width_pt
                .ceil();
        content_w = content_w.max(TREE_PREFIX_W + rel_indent + text_w + 14.);
    }
    (min_depth, content_w)
}

/// Smoothly track the shallowest visible depth so deep subtrees glide smoothly back toward the
/// left edge, reclaiming dead whitespace while preserving relative parent-child indentation.
pub(super) fn sample_base_depth(ctx: &Context, scroll_id: Id, min_depth: u32) -> f32 {
    ScalarTrack::smooth(ctx, scroll_id.with("tree-base-depth"), min_depth as f32)
}

/// Screen X of the disclosure chevron for a row at `depth`, shifted rigidly by `base_depth`
/// and the `Name` column's horizontal pan offset.
pub(super) fn row_toggle_x(
    col_left: f32,
    depth: u32,
    base_depth: f32,
    step: f32,
    pan_offset: f32,
) -> f32 {
    col_left + 4. + (depth as f32 - base_depth) * step - pan_offset
}

fn draw_header_menu(
    ui: &mut Ui,
    disk: &Request,
    auto_name: bool,
    strings: &crate::i18n::Strings,
    out: &mut Vec<Op>,
) {
    for (lbl, col) in [
        (strings.name, TreeSort::Name),
        (strings.logical, TreeSort::Logical),
        (strings.allocated, TreeSort::Allocated),
        (strings.items, TreeSort::Items),
        (strings.created, TreeSort::Created),
        (strings.modified, TreeSort::Modified),
    ] {
        if c::menu_item(
            ui,
            lbl,
            c::MenuItemSpec {
                checked: Some(disk.tree_sort == col),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(Op::TreeSort(col));
            ui.close();
        }
    }
    c::menu_divider(ui);
    if c::menu_item(
        ui,
        strings.col_auto_name_width,
        c::MenuItemSpec {
            checked: Some(auto_name),
            ..Default::default()
        },
    )
    .clicked()
    {
        out.push(Op::TreeNameWidth(None));
        ui.close();
    }
}

pub(super) fn draw_header(
    ui: &mut Ui,
    spec: &TableSpec,
    pan_id: Id,
    custom_name: Option<TreeNameWidth>,
    disk: &Request,
    strings: &crate::i18n::Strings,
    out: &mut Vec<Op>,
) {
    let p = palette(ui.ctx());
    let (header, header_res) = ui.allocate_exact_size(
        vec2(spec.table_w, theme::header_height(ui.ctx())),
        Sense::click(),
    );
    c::table_header(ui, header);
    header_res.context_menu(|ui| draw_header_menu(ui, disk, spec.auto_active, strings, out));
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
        (strings.created, TreeSort::Created),
        (strings.modified, TreeSort::Modified),
    ];
    for (i, (rect, (label, sort_col))) in column_rects(&spec.widths, header)
        .into_iter()
        .zip(cols)
        .enumerate()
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
        let mut hit = rect;
        if i == 0 {
            hit.max.x -= 4.;
        }
        let hit_res = ui
            .interact(hit, ui.id().with(("tree-sort", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit_res.clicked() {
            out.push(Op::TreeSort(sort_col));
        }
        hit_res.context_menu(|ui| draw_header_menu(ui, disk, spec.auto_active, strings, out));
        if i == 0 {
            let edge = Rect::from_center_size(rect.right_center(), vec2(8., rect.height()));
            let res = ui
                .interact(
                    edge,
                    ui.id().with("tree-name-width"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            c::column_edge(ui, rect, res.hovered() || res.dragged());
            if res.double_clicked() {
                let next = if custom_name.is_some() && !spec.auto_active {
                    // Already customized away from auto width: double-click immediately restores
                    // responsive auto-fit so users are never trapped in a fixed width.
                    None
                } else {
                    let pan = load_pan(ui.ctx(), pan_id);
                    let fitted = pan.content_w.clamp(MIN_NAME_WIDTH, theme::COLUMN_MAX);
                    if fitted > MIN_NAME_WIDTH + 1. && (fitted - spec.auto_name_w).abs() > 2. {
                        Some(TreeNameWidth::new(fitted, spec.avail_w))
                    } else {
                        None
                    }
                };
                out.push(Op::TreeNameWidth(next));
            } else if res.dragged()
                && let Some(pos) = res.interact_pointer_pos()
            {
                let next = (pos.x - rect.left()).clamp(MIN_NAME_WIDTH, theme::COLUMN_MAX);
                let pref = if (next - spec.auto_name_w).abs() <= AUTO_SNAP_MARGIN {
                    None
                } else {
                    Some(TreeNameWidth::new(next, spec.avail_w))
                };
                out.push(Op::TreeNameWidth(pref));
            }
        }
    }
}
