use super::super::{
    View, cell, entry_presence_key,
    list_exit::{self, ListExitSync, TrackedRow},
    marquee,
    tooltip::{EntryTooltip, entry_tooltip},
};
use super::columns::{SearchColumnSpec, cells, column_specs};
use super::{SearchRowsLayout, search_context_hash, search_data_rev};
use crate::{
    app::navigation::SearchFocus,
    browser::{Op, bytes, created_date, date, ext, name, path},
    commands::{Command, Panel},
    disk::Metric,
    engine::Catalog,
};
use egui::{Rect, Sense, Ui, vec2};
use fs_index::sort::SortColumn as Col;
use ui_kit::{
    components as c,
    motion::{SelectionPresence, SelectionPresenceSample},
    theme::{self, palette},
};

fn highlighted(
    ui: &Ui,
    ranges: &[std::ops::Range<usize>],
    rect: Rect,
    text: &str,
    is_path: bool,
    in_trash: bool,
    has_background: bool,
) {
    let palette_values = palette(ui.ctx());
    let normal = if in_trash && !is_path {
        palette_values.red
    } else if is_path {
        palette_values.subtext
    } else {
        palette_values.text
    };
    if ranges.is_empty() {
        if in_trash && !is_path {
            c::table_cell_strikethrough(ui, rect, text, palette_values.red, false);
        } else {
            cell(ui, rect, text, normal, false);
        }
        return;
    }
    let strike = in_trash && !is_path;
    if !has_background {
        c::highlight_background(ui, rect, text, ranges);
    }
    c::highlighted_cell_ink(ui, rect, text, strike.then_some(palette_values.red), strike);
}

#[derive(Clone, Copy)]
struct RowPlace {
    index: usize,
    is_single_primary: bool,
    marquee_active: bool,
    selection: SelectionPresenceSample,
    enter_alpha: f32,
    enter_dy: f32,
    size: egui::Vec2,
    scroll_id: egui::Id,
}

struct VisibleSearchRow {
    stationary: bool,
    key: fs_index::GlobalEntryId,
    dir: bool,
    in_trash: bool,
    enter_alpha: f32,
    full_path: std::path::PathBuf,
    name_hits: Vec<std::ops::Range<usize>>,
    path_hits: Vec<std::ops::Range<usize>>,
    icon_rect: Rect,
    cols: [Rect; 7],
    selection_stroke: Option<c::SelectionStroke>,
}

fn prepare_search_row(
    view: &View<'_>,
    ui: &mut Ui,
    catalog: &Catalog,
    place: RowPlace,
    key: fs_index::GlobalEntryId,
    specs: &[SearchColumnSpec],
    out: &mut Vec<Op>,
) -> Option<VisibleSearchRow> {
    if !catalog.live(key) {
        return None;
    }
    let rect = list_exit::allocate_row(ui, place.size);
    #[cfg(test)]
    list_exit::record_row(ui.ctx(), key, rect);
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    // A release must not activate a different file that slid under the pointer.
    let hit_id = ui.id().with((
        "entry",
        index.revision().0,
        crate::disk::Object::new(index, id),
    ));
    let res = ui.interact(rect, hit_id, Sense::click_and_drag());
    let list_active =
        view.focus.active_panel == Some(Panel::Search) && view.focus.search == SearchFocus::Results;
    let selection_stroke = c::table_row_selection_overlay(
        ui,
        rect,
        !place.marquee_active && res.hovered() && !place.is_single_primary,
        place.selection,
        list_active,
    );
    let mut cols = cells(rect, specs);
    if place.enter_dy.abs() > 0.05 {
        for c_rect in &mut cols[..specs.len()] {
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
        stationary: place.enter_dy.abs() <= 0.05 && place.enter_alpha >= 1.,
        key,
        dir,
        in_trash,
        enter_alpha: place.enter_alpha,
        name_hits: if ui.is_rect_visible(cols[0]) {
            catalog.highlights.ranges(&name(index, id), false)
        } else {
            Vec::new()
        },
        path_hits: if ui.is_rect_visible(cols[1]) {
            catalog
                .highlights
                .ranges(&full_path.to_string_lossy(), true)
        } else {
            Vec::new()
        },
        full_path,
        icon_rect,
        cols,
        selection_stroke,
    })
}

fn paint_search_row_text(
    view: &View<'_>,
    ui: &Ui,
    catalog: &Catalog,
    row: &VisibleSearchRow,
    specs: &[SearchColumnSpec],
    palette_values: ui_kit::tokens::Palette,
    has_background: bool,
) {
    let index = catalog.volumes[&row.key.volume].index();
    let id = row.key.entry;
    for (&rect, spec) in row.cols.iter().zip(specs) {
        if !ui.is_rect_visible(rect) {
            continue;
        }
        match spec.col {
            Col::Name => highlighted(
                ui,
                &row.name_hits,
                rect,
                &name(index, id),
                false,
                row.in_trash,
                has_background,
            ),
            Col::Path => {
                let mut path = rect;
                if let Some(issue) = view.model.issue_for(row.key) {
                    let label = crate::app::inspection::issue_label(issue, view.strings);
                    let space = c::badge_size(ui.ctx(), label).x + theme::Space::SM;
                    c::badge_compact_at(ui, rect, label, theme::Tone::Warning);
                    path.min.x += space;
                }
                if path.is_positive() {
                    highlighted(
                        ui,
                        &row.path_hits,
                        path,
                        &row.full_path.to_string_lossy(),
                        true,
                        false,
                        has_background,
                    );
                }
            }
            Col::LogicalSize => cell(
                ui,
                rect,
                bytes(index.logical(id)),
                palette_values.text,
                true,
            ),
            Col::AllocSize => cell(
                ui,
                rect,
                bytes(index.allocated(id)),
                palette_values.text,
                true,
            ),
            Col::Created => cell(
                ui,
                rect,
                created_date(index.created_raw(id), view.strings),
                palette_values.subtext,
                true,
            ),
            Col::Modified => cell(
                ui,
                rect,
                date(index.modified(id)),
                palette_values.subtext,
                true,
            ),
            Col::Extension => {
                let extension = index.ext(id);
                if extension != 0 {
                    cell(
                        ui,
                        rect,
                        ext(index, extension, view.strings),
                        palette_values.subtext,
                        false,
                    );
                }
            }
        }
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
                        key: list_exit::Key::Entry(key),
                        name: name(index, id).into_owned(),
                        icon: list_exit::RowIcon::File(path(index, id), index.is_dir(id)),
                        in_trash: crate::browser::is_in_trash(index, id),
                        indent_x: 0.,
                    }
                })
                .collect()
        },
        Some(&|k| k.gone(catalog)),
    )
}

fn paint_batched_search_rows(
    view: &View,
    ui: &mut Ui,
    catalog: &Catalog,
    batched: &[VisibleSearchRow],
    specs: &[SearchColumnSpec],
) {
    let palette_values = palette(ui.ctx());
    // Pass 2: batch all entry icons into one contiguous atlas texture run.
    c::paint_row_batch(
        ui,
        batched,
        |row| row.enter_alpha,
        |ui, row| {
            if !ui.is_rect_visible(row.icon_rect) {
                return;
            }
            c::paint_entry_icon(
                ui.painter(),
                row.icon_rect,
                &row.full_path,
                row.dir,
                row.in_trash,
            );
        },
    );
    c::prepare_table_matches(
        ui.ctx(),
        batched.iter().flat_map(|row| {
            let idx = catalog.volumes[&row.key.volume].index();
            let title = match name(idx, row.key.entry) {
                std::borrow::Cow::Borrowed(s) if !row.in_trash => Some(s),
                _ => None,
            };
            [
                (title, row.cols[0], row.name_hits.as_slice()),
                (
                    row.full_path.to_str(),
                    row.cols[1],
                    row.path_hits.as_slice(),
                ),
            ]
            .into_iter()
            .filter_map(|(label, rect, hits)| {
                label
                    .filter(|_| ui.is_rect_visible(rect))
                    .map(|s| (s, Some(rect), hits))
            })
        }),
    );
    // Keep the original interleaving for animated rows and status badges.
    // Otherwise draw untextured hits together before the glyph atlas pass.
    let backgrounds = batched
        .iter()
        .any(|r| !r.name_hits.is_empty() || !r.path_hits.is_empty())
        && batched
            .iter()
            .all(|r| r.stationary && view.model.issue_for(r.key).is_none());
    if backgrounds {
        for row in batched {
            if !row.name_hits.is_empty() {
                let index = catalog.volumes[&row.key.volume].index();
                c::highlight_background(
                    ui,
                    row.cols[0],
                    &name(index, row.key.entry),
                    &row.name_hits,
                );
            }
            if !row.path_hits.is_empty() {
                c::highlight_background(
                    ui,
                    row.cols[1],
                    &row.full_path.to_string_lossy(),
                    &row.path_hits,
                );
            }
        }
    }
    // Pass 3: batch all CoreText labels into one contiguous texture run.
    c::paint_row_batch(
        ui,
        batched,
        |row| row.enter_alpha,
        |ui, row| {
            paint_search_row_text(view, ui, catalog, row, specs, palette_values, backgrounds);
        },
    );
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
    let backdrop_stroke = c::list_backdrop_with_offset(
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
    let mut row_strokes = Vec::new();
    if range.start < real_end {
        let real = range.start..real_end;
        let mut batched = Vec::with_capacity(real.len());
        let (columns, count) = column_specs(view);
        let specs = &columns[..count];
        // Pass 1: allocate rows, paint untextured selection/hover fills, handle input.
        for (i, key) in real.clone().zip(catalog.page(real)) {
            exit.paint_before_row(ui, i, l.width, row_h, view.widths[0]);
            let is_single_primary = !per_row_mode && primary_row == Some(i);
            let selection = if is_single_primary {
                SelectionPresenceSample::INACTIVE
            } else {
                presence.sample(entry_presence_key(key), view.model.selected.contains(key))
            };
            let (enter_alpha, enter_dy) = exit.enter_sample(list_exit::Key::Entry(key));
            let place = RowPlace {
                index: i,
                is_single_primary,
                marquee_active,
                selection,
                enter_alpha,
                enter_dy,
                size: vec2(l.width, row_h),
                scroll_id: l.v_id,
            };
            if let Some(prepared) = prepare_search_row(view, ui, catalog, place, key, specs, out) {
                row_strokes.extend(prepared.selection_stroke);
                batched.push(prepared);
            }
        }
        paint_batched_search_rows(view, ui, catalog, &batched, specs);
    }
    exit.paint_trailing(ui, real_end, l.width, row_h, view.widths[0]);
    c::paint_selection_strokes(ui.painter(), backdrop_stroke, row_strokes);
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
