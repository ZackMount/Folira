use super::super::View;
use crate::{
    browser::{Op, bytes, created_date, date, ext, name, path},
    engine::Catalog,
};
use egui::{Rect, Sense, Ui, vec2};
use fs_index::sort::{SortColumn as Col, SortOrder};
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, palette},
};

#[derive(Clone, Copy)]
pub(super) struct SearchColumnSpec {
    pub col: Col,
    pub right: bool,
    pub width: f32,
    /// `Some(i)` maps to `Op::Width(i, w)` in `view.widths`; `None` maps to `Op::CreatedWidth(w)`.
    pub width_slot: Option<usize>,
}

fn show_created(view: &View<'_>) -> bool {
    view.show_created_column
        || matches!(
            view.model.filter.state.sort,
            fs_query::SearchSort::Column(Col::Created, _)
        )
}

pub(super) fn total_width(view: &View<'_>) -> f32 {
    let base: f32 = view.widths.iter().sum();
    if show_created(view) {
        base + view.created_width
    } else {
        base
    }
}

pub(super) fn column_specs(view: &View<'_>) -> ([SearchColumnSpec; 7], usize) {
    let w = view.widths;
    let specs = if show_created(view) {
        [
            SearchColumnSpec {
                col: Col::Name,
                right: false,
                width: w[0],
                width_slot: Some(0),
            },
            SearchColumnSpec {
                col: Col::Path,
                right: false,
                width: w[1],
                width_slot: Some(1),
            },
            SearchColumnSpec {
                col: Col::LogicalSize,
                right: true,
                width: w[2],
                width_slot: Some(2),
            },
            SearchColumnSpec {
                col: Col::AllocSize,
                right: true,
                width: w[3],
                width_slot: Some(3),
            },
            SearchColumnSpec {
                col: Col::Created,
                right: true,
                width: view.created_width,
                width_slot: None,
            },
            SearchColumnSpec {
                col: Col::Modified,
                right: true,
                width: w[4],
                width_slot: Some(4),
            },
            SearchColumnSpec {
                col: Col::Extension,
                right: false,
                width: w[5],
                width_slot: Some(5),
            },
        ]
    } else {
        [
            SearchColumnSpec {
                col: Col::Name,
                right: false,
                width: w[0],
                width_slot: Some(0),
            },
            SearchColumnSpec {
                col: Col::Path,
                right: false,
                width: w[1],
                width_slot: Some(1),
            },
            SearchColumnSpec {
                col: Col::LogicalSize,
                right: true,
                width: w[2],
                width_slot: Some(2),
            },
            SearchColumnSpec {
                col: Col::AllocSize,
                right: true,
                width: w[3],
                width_slot: Some(3),
            },
            SearchColumnSpec {
                col: Col::Modified,
                right: true,
                width: w[4],
                width_slot: Some(4),
            },
            SearchColumnSpec {
                col: Col::Extension,
                right: false,
                width: w[5],
                width_slot: Some(5),
            },
            SearchColumnSpec {
                col: Col::Created,
                right: true,
                width: 0.,
                width_slot: None,
            },
        ]
    };
    (specs, if show_created(view) { 7 } else { 6 })
}

fn col_label(col: Col, strings: &crate::i18n::Strings) -> &'static str {
    match col {
        Col::Name => strings.name,
        Col::Path => strings.path,
        Col::LogicalSize => strings.logical,
        Col::AllocSize => strings.allocated,
        Col::Created => strings.created,
        Col::Modified => strings.modified,
        Col::Extension => strings.extension,
    }
}

pub(super) fn cells(rect: Rect, specs: &[SearchColumnSpec; 7], count: usize) -> [Rect; 7] {
    let mut left = rect.left();
    let total: f32 = specs[..count].iter().map(|s| s.width).sum();
    let spare = (rect.width() - total).max(0.);
    let mut out = [Rect::NOTHING; 7];
    for (i, spec) in specs[..count].iter().enumerate() {
        let w = if i == 1 {
            spec.width + spare
        } else {
            spec.width
        };
        out[i] = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
    }
    out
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
    let (specs, count) = column_specs(view);
    let (rect, header_res) =
        ui.allocate_exact_size(vec2(width, theme::header_height(ui.ctx())), Sense::click());
    c::table_header(ui, rect);
    let header_menu = |ui: &mut Ui, out: &mut Vec<Op>| {
        let is_rel = model.filter.state.sort == fs_query::SearchSort::Relevance;
        if c::menu_item(
            ui,
            strings.sort_by_relevance,
            c::MenuItemSpec {
                checked: Some(is_rel),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(Op::SortRelevance);
            ui.close();
        }
        c::menu_divider(ui);
        let created_on = view.show_created_column;
        if c::menu_item(
            ui,
            strings.col_show_created,
            c::MenuItemSpec {
                checked: Some(created_on),
                ..Default::default()
            },
        )
        .clicked()
        {
            out.push(Op::ToggleCreatedColumn(!created_on));
            ui.close();
        }
    };
    header_res.context_menu(|ui| header_menu(ui, out));
    let cell_rects = cells(rect, &specs, count);
    for (i, (&cell_rect, &spec)) in cell_rects[..count].iter().zip(&specs[..count]).enumerate() {
        let active_order = match model.filter.state.sort {
            fs_query::SearchSort::Column(col, ord) if col == spec.col => Some(ord),
            _ => None,
        };
        let mut label_rect = cell_rect;
        if let Some(ord) = active_order {
            label_rect.max.x -= 18.;
            let arrow = Rect::from_center_size(
                cell_rect.right_center() - vec2(11., 0.),
                egui::Vec2::splat(14.),
            );
            c::rotated_icon_at(
                ui,
                arrow,
                ("search-sort-arrow", spec.col as u8),
                ord == SortOrder::Asc,
                Icon::ChevronDown,
                palette_values.accent[0],
                std::f32::consts::PI,
            );
        }
        c::heading_cell(ui, label_rect, col_label(spec.col, strings), spec.right);
        let mut hit = cell_rect;
        hit.max.x -= 4.;
        hit.min.x += 4.;
        let hit_res = ui.interact(hit, ui.id().with(("sort", spec.col as u8)), Sense::click());
        if hit_res.clicked() {
            out.push(Op::Sort(spec.col));
        }
        hit_res.context_menu(|ui| header_menu(ui, out));
        if i + 1 < count {
            let edge =
                Rect::from_center_size(cell_rect.right_center(), vec2(8., cell_rect.height()));
            let res = ui
                .interact(
                    edge,
                    ui.id().with(("width", spec.col as u8)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            c::column_edge(ui, cell_rect, res.hovered() || res.dragged());
            let emit_width = |w: f32, out: &mut Vec<Op>| match spec.width_slot {
                Some(slot) => out.push(Op::Width(slot, w)),
                None => out.push(Op::CreatedWidth(w)),
            };
            if res.double_clicked() {
                let fitted = auto_fit_width(ui.ctx(), catalog, &visible_range, spec, strings);
                emit_width(fitted, out);
            } else if res.dragged()
                && let Some(pos) = res.interact_pointer_pos()
            {
                emit_width(
                    (pos.x - cell_rect.left()).clamp(theme::COLUMN_MIN, theme::COLUMN_MAX),
                    out,
                );
            }
        }
    }
}

fn auto_fit_width(
    ctx: &egui::Context,
    catalog: &Catalog,
    range: &std::ops::Range<usize>,
    spec: SearchColumnSpec,
    strings: &crate::i18n::Strings,
) -> f32 {
    let mut best = 84.0_f32;
    let role = if spec.right {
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
        let text = match spec.col {
            Col::Name => name(index, id).into_owned(),
            Col::Path => path(index, id).to_string_lossy().into_owned(),
            Col::LogicalSize => bytes(index.logical(id)),
            Col::AllocSize => bytes(index.allocated(id)),
            Col::Created => created_date(index.created_raw(id), strings),
            Col::Modified => date(index.modified(id)),
            Col::Extension => ext(index, index.ext(id), strings),
        };
        let extra = if spec.col == Col::Name {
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
