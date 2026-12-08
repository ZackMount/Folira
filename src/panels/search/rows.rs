use super::super::{
    View, cell, entry_presence_key,
    list_exit::{self, ListExitSync, TrackedRow},
    marquee, row_selection_overlay,
    tooltip::{EntryTooltip, entry_tooltip},
};
use super::{SearchRowsLayout, search_context_hash, search_data_rev};
use crate::{
    app::navigation::SearchFocus,
    browser::{Op, bytes, date, ext, name, path},
    commands::{Command, Panel},
    disk::Metric,
    engine::Catalog,
};
use egui::{Rect, Sense, Ui, vec2};
use fs_index::sort::{SortColumn as Col, SortOrder};
use ui_kit::{
    components::{self as c, Icon},
    motion::{SelectionPresence, SelectionPresenceSample},
    theme::{self, palette},
};

const COLS: [Col; 6] = [
    Col::Name,
    Col::Path,
    Col::LogicalSize,
    Col::AllocSize,
    Col::Modified,
    Col::Extension,
];
const RIGHT: [bool; 6] = [false, false, true, true, true, false];

fn cells(rect: Rect, widths: &[f32; 6]) -> [Rect; 6] {
    let mut left = rect.left();
    let total: f32 = widths.iter().sum();
    let spare = (rect.width() - total).max(0.);
    let actual = [
        widths[0],
        widths[1] + spare,
        widths[2],
        widths[3],
        widths[4],
        widths[5],
    ];
    actual.map(|w| {
        let cell = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
        cell
    })
}

pub(super) fn header(
    view: &View<'_>,
    catalog: &Catalog,
    visible_range: std::ops::Range<usize>,
    ui: &mut Ui,
    width: f32,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    let palette_values = palette(ui.ctx());
    let model = view.model;
    let (rect, _response) =
        ui.allocate_exact_size(vec2(width, theme::header_height(ui.ctx())), Sense::hover());
    c::table_header(ui, rect);
    for (i, (cell_rect, label)) in cells(rect, &view.widths)
        .into_iter()
        .zip([
            strings.name,
            strings.path,
            strings.logical,
            strings.allocated,
            strings.modified,
            strings.extension,
        ])
        .enumerate()
    {
        let active = model.filter.column == COLS[i];
        let right = RIGHT[i];
        let mut label_rect = cell_rect;
        if active {
            label_rect.max.x -= 18.;
            let arrow = Rect::from_center_size(
                cell_rect.right_center() - vec2(11., 0.),
                egui::Vec2::splat(14.),
            );
            c::rotated_icon_at(
                ui,
                arrow,
                ("search-sort-arrow", i),
                model.filter.order == SortOrder::Asc,
                Icon::ChevronDown,
                palette_values.accent[0],
                std::f32::consts::PI,
            );
        }
        c::heading_cell(ui, label_rect, label, right);
        let mut hit = cell_rect;
        hit.max.x -= 4.;
        hit.min.x += 4.;
        if ui
            .interact(hit, ui.id().with(("sort", i)), Sense::click())
            .clicked()
        {
            out.push(Op::Sort(COLS[i]));
        }
        if i < 5 {
            let edge =
                Rect::from_center_size(cell_rect.right_center(), vec2(8., cell_rect.height()));
            let res = ui
                .interact(edge, ui.id().with(("width", i)), Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            c::column_edge(ui, cell_rect, res.hovered() || res.dragged());
            if res.double_clicked() {
                let fitted = auto_fit_width(ui.ctx(), catalog, &visible_range, i, strings);
                out.push(Op::Width(i, fitted));
            } else if res.dragged()
                && let Some(pos) = res.interact_pointer_pos()
            {
                out.push(Op::Width(
                    i,
                    (pos.x - cell_rect.left()).clamp(theme::COLUMN_MIN, theme::COLUMN_MAX),
                ));
            }
        }
    }
}

fn auto_fit_width(
    ctx: &egui::Context,
    catalog: &Catalog,
    range: &std::ops::Range<usize>,
    col: usize,
    strings: &crate::i18n::Strings,
) -> f32 {
    let mut best = 84.0_f32;
    let role = if RIGHT[col] {
        theme::TextRole::Mono
    } else {
        theme::TextRole::Body
    };
    let end = range.end.min(catalog.rows.len());
    let start = range.start.min(end);
    for key in catalog.page(start..end) {
        if !catalog.live(key) {
            continue;
        }
        let index = catalog.volumes[&key.volume].index();
        let id = key.entry;
        let text = match col {
            0 => name(index, id).into_owned(),
            1 => path(index, id).to_string_lossy().into_owned(),
            2 => bytes(index.logical(id)),
            3 => bytes(index.allocated(id)),
            4 => date(index.modified(id)),
            _ => ext(index, index.ext(id), strings),
        };
        let extra = if col == 0 {
            theme::ICON + theme::PAD * 2. + 10.
        } else {
            18.
        };
        let w = ui_kit::text::measure_line(ctx, &text, role, false)
            .width_pt
            .ceil()
            + extra;
        best = best.max(w);
    }
    best.clamp(theme::COLUMN_MIN, theme::COLUMN_MAX)
}

fn highlighted(ui: &Ui, catalog: &Catalog, rect: Rect, text: &str, is_path: bool, in_trash: bool) {
    let palette_values = palette(ui.ctx());
    let normal = if in_trash && !is_path {
        palette_values.red
    } else if is_path {
        palette_values.subtext
    } else {
        palette_values.text
    };
    let ranges = catalog.highlights.ranges(text, is_path);
    if ranges.is_empty() {
        if in_trash && !is_path {
            c::table_cell_strikethrough(ui, rect, text, palette_values.red, false);
        } else {
            cell(ui, rect, text, normal, false);
        }
        return;
    }
    let strike = in_trash && !is_path;
    c::highlighted_cell_styled(
        ui,
        rect,
        text,
        &ranges,
        strike.then_some(palette_values.red),
        strike,
    );
}

#[derive(Clone, Copy)]
struct RowPlace {
    index: usize,
    is_single_primary: bool,
    marquee_active: bool,
    selection: SelectionPresenceSample,
    enter_alpha: f32,
    enter_dy: f32,
    width: f32,
    scroll_id: egui::Id,
}

struct VisibleSearchRow {
    key: fs_index::GlobalEntryId,
    dir: bool,
    in_trash: bool,
    enter_alpha: f32,
    full_path: std::path::PathBuf,
    icon_rect: Rect,
    cols: [Rect; 6],
}

fn prepare_search_row(
    view: &View<'_>,
    ui: &mut Ui,
    catalog: &Catalog,
    place: RowPlace,
    key: fs_index::GlobalEntryId,
    out: &mut Vec<Op>,
) -> Option<VisibleSearchRow> {
    let row_h = theme::row_height(ui.ctx());
    let (rect, res) = ui.allocate_exact_size(vec2(place.width, row_h), Sense::click_and_drag());
    if !catalog.live(key) {
        return None;
    }
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    let list_active =
        view.focus.active_panel == Some(Panel::Search) && view.focus.search == SearchFocus::Results;
    row_selection_overlay(
        ui,
        rect,
        place.selection,
        !place.marquee_active && res.hovered() && !place.is_single_primary,
        list_active,
    );
    let mut cols = cells(rect, &view.widths);
    if place.enter_dy.abs() > 0.05 {
        for c_rect in &mut cols {
            *c_rect = c_rect.translate(vec2(0., place.enter_dy));
        }
    }
    let center = cols[0].left_center() + vec2(theme::PAD, 0.);
    let icon_rect = Rect::from_center_size(center, egui::Vec2::splat(theme::ICON));
    let dir = index.is_dir(id);
    let in_trash = crate::browser::is_in_trash(index, id);
    let full_path = path(index, id);
    cols[0].min.x += theme::ICON + 4.;
    handle_search_row_interactions(view, &res, place, index, key, dir, out);
    Some(VisibleSearchRow {
        key,
        dir,
        in_trash,
        enter_alpha: place.enter_alpha,
        full_path,
        icon_rect,
        cols,
    })
}

fn paint_search_row_text(
    view: &View<'_>,
    ui: &Ui,
    catalog: &Catalog,
    row: &VisibleSearchRow,
    palette_values: ui_kit::tokens::Palette,
) {
    let index = catalog.volumes[&row.key.volume].index();
    let id = row.key.entry;
    let path_text = row.full_path.to_string_lossy();
    highlighted(
        ui,
        catalog,
        row.cols[0],
        &name(index, id),
        false,
        row.in_trash,
    );
    highlighted(ui, catalog, row.cols[1], &path_text, true, false);
    cell(
        ui,
        row.cols[2],
        bytes(index.logical(id)),
        palette_values.text,
        true,
    );
    cell(
        ui,
        row.cols[3],
        bytes(index.allocated(id)),
        palette_values.text,
        true,
    );
    cell(
        ui,
        row.cols[4],
        date(index.modified(id)),
        palette_values.subtext,
        true,
    );
    if index.ext(id) != 0 {
        cell(
            ui,
            row.cols[5],
            ext(index, index.ext(id), view.strings),
            palette_values.subtext,
            false,
        );
    }
}

fn handle_search_row_interactions(
    view: &View<'_>,
    res: &egui::Response,
    place: RowPlace,
    index: &fs_index::VolumeIndex,
    key: fs_index::GlobalEntryId,
    dir: bool,
    out: &mut Vec<Op>,
) {
    if !marquee::is_list_marquee_active(&res.ctx, place.scroll_id) {
        view.select(Panel::Search, res, key, Some(place.index), true, out);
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
            out.push(Op::Context(key, Command::Analyze));
        } else {
            out.push(Op::MiddleClickFile(key));
        }
    }
    if res.double_clicked() {
        let cmd = if res.ctx.input(|inp| inp.modifiers.command) {
            Command::Reveal
        } else {
            Command::OpenItem
        };
        out.push(Op::Context(key, cmd));
    }
    entry_tooltip(
        res.clone(),
        EntryTooltip {
            index,
            key,
            selected: &view.model.selected,
            strings: view.strings,
            metric: Metric::Allocated,
            aggregate_weight: None,
        },
    );
}

fn clear_on_blank_click(ui: &mut Ui, size: egui::Vec2, marquee_active: bool, out: &mut Vec<Op>) {
    if ui.allocate_exact_size(size, Sense::click()).1.clicked() && !marquee_active {
        out.push(Op::ClearSelection);
    }
}

fn sync_search_exit(
    ctx: &egui::Context,
    view: &View,
    catalog: &Catalog,
    v_id: egui::Id,
    visible: &std::ops::Range<usize>,
) -> list_exit::ListExitFrame {
    list_exit::sync(
        ctx,
        ListExitSync {
            id: v_id,
            context_hash: search_context_hash(&view.model.filter),
            data_rev: search_data_rev(catalog),
            scroll_row: visible.start,
            visible_len: visible.len(),
            total_rows: catalog.rows.len(),
        },
        || {
            visible
                .clone()
                .zip(catalog.page(visible.clone()))
                .filter(|(_, key)| catalog.live(*key))
                .map(|(row_index, key)| {
                    let index = catalog.volumes[&key.volume].index();
                    let id = key.entry;
                    TrackedRow {
                        row_index,
                        key,
                        name: name(index, id).into_owned(),
                        path: path(index, id),
                        dir: index.is_dir(id),
                        in_trash: crate::browser::is_in_trash(index, id),
                        indent_x: 0.,
                    }
                })
                .collect()
        },
        |k| !catalog.live(k),
    )
}

fn paint_batched_search_rows(
    view: &View,
    ui: &mut Ui,
    catalog: &Catalog,
    batched: &[VisibleSearchRow],
) {
    let palette_values = palette(ui.ctx());
    let base_opacity = ui.opacity();
    // Pass 2: batch all entry icons into one contiguous atlas texture run.
    for row in batched {
        if row.enter_alpha < 0.999 {
            ui.set_opacity(base_opacity * row.enter_alpha);
        } else if (ui.opacity() - base_opacity).abs() > 1e-4 {
            ui.set_opacity(base_opacity);
        }
        c::paint_entry_icon(
            ui.painter(),
            row.icon_rect,
            &row.full_path,
            row.dir,
            row.in_trash,
        );
    }
    // Pass 3: batch all CoreText labels into one contiguous texture run.
    for row in batched {
        if row.enter_alpha < 0.999 {
            ui.set_opacity(base_opacity * row.enter_alpha);
        } else if (ui.opacity() - base_opacity).abs() > 1e-4 {
            ui.set_opacity(base_opacity);
        }
        paint_search_row_text(view, ui, catalog, row, palette_values);
    }
    ui.set_opacity(base_opacity);
}

pub(super) fn render_visible_search_rows(
    view: &View,
    catalog: &Catalog,
    ui: &mut Ui,
    l: SearchRowsLayout,
    range: std::ops::Range<usize>,
    out: &mut Vec<Op>,
) -> std::ops::Range<usize> {
    let total = catalog.rows.len();
    let row_h = theme::row_height(ui.ctx());
    let marquee_active = marquee::is_list_marquee_active(ui.ctx(), l.v_id);
    let cursor_primary = view
        .model
        .selected
        .search_cursor
        .filter(|&row| row < total && view.model.selected.primary == Some(catalog.at(row)));
    let list_active =
        view.focus.active_panel == Some(Panel::Search) && view.focus.search == SearchFocus::Results;
    // In marquee or multi-select mode, per-row animated pills own every selected row (including
    // the drag edge) so the single-row gliding pill never chases or collides across row borders.
    let per_row_mode = marquee_active || view.model.selected.len() > 1;
    let real_end = range.end.min(total);
    let visible = range.start.min(real_end)..real_end;
    let primary_row = (!per_row_mode)
        .then(|| {
            cursor_primary.or_else(|| {
                let primary = view.model.selected.primary?;
                visible.clone().find(|&i| catalog.at(i) == primary)
            })
        })
        .flatten();
    let single_primary_key = (!per_row_mode)
        .then_some(view.model.selected.primary)
        .flatten()
        .map(entry_presence_key);
    let mut presence = SelectionPresence::begin(
        ui.ctx(),
        l.v_id,
        view.model.selected.revision(),
        single_primary_key,
    );
    let exit = sync_search_exit(ui.ctx(), view, catalog, l.v_id, &visible);
    let primary_y_offset = primary_row.map_or(0., |row| exit.offset_above_row(row, row_h));
    c::list_backdrop_with_offset(
        ui,
        l.v_id,
        &c::ListBackdrop {
            left: ui.cursor().left(),
            first_row_top: ui.cursor().top(),
            first_row_index: range.start,
            width: l.width,
            row_h,
            visible: visible.clone(),
            primary: primary_row,
            active_focus: list_active,
        },
        primary_y_offset,
    );
    if range.start < real_end {
        let real = range.start..real_end;
        let mut batched = Vec::with_capacity(real.len());
        // Pass 1: allocate rows, paint untextured selection/hover overlays, handle input.
        for (i, key) in real.clone().zip(catalog.page(real)) {
            exit.paint_before_row(ui, i, l.width, row_h, view.widths[0]);
            if !catalog.live(key) && exit.is_active() {
                continue;
            }
            let is_single_primary = !per_row_mode && primary_row == Some(i);
            let selection = if is_single_primary {
                SelectionPresenceSample::INACTIVE
            } else {
                presence.sample(entry_presence_key(key), view.model.selected.contains(key))
            };
            let (enter_alpha, enter_dy) = exit.enter_sample(key);
            if let Some(prepared) = prepare_search_row(
                view,
                ui,
                catalog,
                RowPlace {
                    index: i,
                    is_single_primary,
                    marquee_active,
                    selection,
                    enter_alpha,
                    enter_dy,
                    width: l.width,
                    scroll_id: l.v_id,
                },
                key,
                out,
            ) {
                batched.push(prepared);
            }
        }
        paint_batched_search_rows(view, ui, catalog, &batched);
    }
    exit.paint_trailing(ui, real_end, l.width, row_h, view.widths[0]);
    exit.finish(ui.ctx());
    presence.finish();
    for _ in real_end..range.end {
        clear_on_blank_click(ui, vec2(l.width, row_h), marquee_active, out);
    }
    let spare = (l.v_height - (total + l.pad_rows) as f32 * row_h).max(0.);
    if spare > 1. {
        clear_on_blank_click(ui, vec2(l.width, spare), marquee_active, out);
    }
    visible
}
