use super::{View, cell, row_bg};
use crate::{
    browser::{Op, bytes, date, ext, name, path},
    commands::Command,
    engine::Catalog,
};
use egui::{Rect, ScrollArea, Sense, Ui, vec2};
use fs_index::sort::{SortColumn as Col, SortOrder};
use ui_kit::{
    components::{self as c, Icon, icon_button},
    theme::{self, palette},
    tokens::Tone,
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

fn input(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut text = model.filter.text.clone();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::Space::XS;
        ui.spacing_mut().interact_size.y = theme::BUTTON;
        let avail = ui.available_width();
        let width = (avail - 246.).max(avail.min(120.)).max(1.);
        let edit = c::text_input(
            ui,
            &mut text,
            c::TextInputSpec {
                width,
                placeholder: "",
                leading_icon: Some(Icon::Search),
                clearable: true,
                ..c::TextInputSpec::new("query")
            },
        );
        if model.focus_input {
            edit.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), edit.id).expect("rendered input");
            let range = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            );
            state.cursor.set_char_range(Some(range));
            state.store(ui.ctx(), edit.id);
            out.push(Op::Focused);
        }
        if edit.changed() {
            out.push(Op::Text(text));
        }
        let mut options = model.filter.options;
        if c::tooltip(c::mono_pill(ui, "Aa", options.case), strings.case_sensitive).clicked() {
            options.case = !options.case;
        }
        if c::tooltip(c::mono_pill(ui, ".*", options.regex), strings.regex).clicked() {
            options.regex = !options.regex;
        }
        for (dir, label) in [(false, strings.files), (true, strings.folders)] {
            let active = options.directories == Some(dir);
            if c::pill(ui, label, active).clicked() {
                options.directories = (!active).then_some(dir);
            }
        }
        if options != model.filter.options {
            out.push(Op::Options(options));
        }
        let help = icon_button(ui, Icon::Help, "", false);
        c::tooltip_card(help, 1, || {
            (
                strings.help_title.to_owned(),
                None,
                vec![
                    (strings.help_glob_v.into(), strings.help_glob_k.into()),
                    (strings.help_logic_v.into(), strings.help_logic_k.into()),
                    (strings.help_ext_v.into(), strings.help_ext_k.into()),
                    (strings.help_size_v.into(), strings.help_size_k.into()),
                    (strings.help_path_v.into(), strings.help_path_k.into()),
                ],
            )
        });
    });
    if !view.fda && !model.fda_dismissed {
        let (guide, dismiss) = c::banner(
            ui,
            Tone::Warning,
            strings.incomplete,
            Some(strings.fda_guide_title),
            true,
        );
        if guide {
            out.push(Op::Run(Command::PermissionGuide));
        }
        if dismiss {
            out.push(Op::HideFda);
        }
    }
}
fn cells(rect: Rect, widths: &[f32; 6]) -> [Rect; 6] {
    let mut left = rect.left();
    let fixed: f32 = widths[..5].iter().sum();
    let last_w = (rect.width() - fixed).max(widths[5]);
    let actual = [
        widths[0], widths[1], widths[2], widths[3], widths[4], last_w,
    ];
    actual.map(|w| {
        let cell = Rect::from_min_size(egui::pos2(left, rect.top()), vec2(w, rect.height()));
        left += w;
        cell
    })
}
fn header(view: &View<'_>, ui: &mut Ui, width: f32, out: &mut Vec<Op>) {
    let strings = view.strings;
    let palette_values = palette(ui.ctx());
    let model = view.model;
    let (rect, _response) = ui.allocate_exact_size(vec2(width, theme::HEADER), Sense::hover());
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
                .interact(edge, ui.id().with(("width", i)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            c::column_edge(ui, cell_rect, res.hovered() || res.dragged());
            if res.dragged()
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
fn highlighted(ui: &Ui, catalog: &Catalog, rect: Rect, text: &str, is_path: bool) {
    let palette_values = palette(ui.ctx());
    let normal = if is_path {
        palette_values.subtext
    } else {
        palette_values.text
    };
    let ranges = catalog.highlights.ranges(text, is_path);
    if ranges.is_empty() {
        cell(ui, rect, text, normal, false);
        return;
    }
    c::highlighted_cell(ui, rect, text, &ranges);
}
fn row(
    view: &View<'_>,
    ui: &mut Ui,
    catalog: &Catalog,
    i: usize,
    key: fs_index::GlobalEntryId,
    width: f32,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let palette_values = palette(ui.ctx());

    let (rect, res) = ui.allocate_exact_size(vec2(width, theme::ROW), Sense::click());
    if !catalog.live(key) {
        return;
    }
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    let full = path(index, id);
    let path_text = full.to_string_lossy();
    row_bg(
        ui,
        rect,
        i,
        model.selected.items.contains_key(&key),
        res.hovered(),
    );
    let mut cols = cells(rect, &view.widths);
    let center = cols[0].left_center() + vec2(theme::PAD, 0.);
    let dir = index.is_dir(id);
    c::icon_at(
        ui,
        Rect::from_center_size(center, egui::Vec2::splat(theme::ICON)),
        if dir { Icon::Folder } else { Icon::File },
        if dir {
            palette_values.blue
        } else {
            palette_values.overlay
        },
    );
    cols[0].min.x += theme::ICON + 4.;
    highlighted(ui, catalog, cols[0], &name(index, id), false);
    highlighted(ui, catalog, cols[1], &path_text, true);
    cell(
        ui,
        cols[2],
        bytes(index.logical(id)),
        palette_values.text,
        true,
    );
    cell(
        ui,
        cols[3],
        bytes(index.allocated(id)),
        palette_values.text,
        true,
    );
    cell(
        ui,
        cols[4],
        date(index.modified(id)),
        palette_values.subtext,
        true,
    );
    if index.ext(id) != 0 {
        cell(
            ui,
            cols[5],
            ext(index, index.ext(id), view.strings),
            palette_values.subtext,
            false,
        );
    }
    view.select(
        crate::commands::Panel::Search,
        &res,
        key,
        Some(i),
        true,
        out,
    );
    if res.double_clicked() {
        out.push(Op::Context(key, Command::OpenItem));
    }
    c::tooltip(res, path_text.as_ref());
}
pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
        input(view, ui, out);
    });
    let current = view.catalog.filter(|c| !c.rows_pending);
    ui_kit::layers::retained(ui, "search-rows", current.is_some(), |ui| {
        results(view, ui, out, current);
    });
    view.keep_open_menu(ui.ctx(), crate::commands::Panel::Search, out);
}
fn results(view: &View, ui: &mut Ui, out: &mut Vec<Op>, current: Option<&Catalog>) {
    let strings = view.strings;
    let Some(catalog) = current else {
        if view.scanning_count().is_some() {
            c::empty_state(
                ui,
                Icon::HardDrive,
                strings.indexing_title,
                strings.indexing_hint,
                None,
            );
        } else {
            c::badge(ui, strings.updating, theme::Tone::Neutral);
        }
        return;
    };
    if let Some(e) = &catalog.query_error {
        c::surface(ui, c::SurfaceKind::Canvas, theme::Space::MD, |ui| {
            c::colored_label(ui, palette(ui.ctx()).red, e.to_string());
        });
        return;
    }

    if catalog.rows.is_empty() {
        if view.scanning_count().is_some() && catalog.volumes.is_empty() {
            c::empty_state(
                ui,
                Icon::HardDrive,
                strings.indexing_title,
                strings.indexing_hint,
                None,
            );
            return;
        }
        c::empty_state(ui, Icon::Search, strings.no_files, "", None);
        return;
    }
    let avail_w = ui.available_width();
    let avail_h = ui.available_height();
    let width = view.widths.iter().sum::<f32>().max(avail_w);
    let h_scroll = width > avail_w + 1.;
    let v_height = (avail_h - theme::HEADER - if h_scroll { 12. } else { 0. }).max(theme::ROW);
    let total = catalog.rows.len();
    // Reserve bottom clearance rows so the final entry always scrolls cleanly above the
    // horizontal scrollbar and f32 offset quantization at multi-million row counts.
    let pad_rows = if (total as f32 * theme::ROW) > v_height - theme::ROW {
        2
    } else {
        0
    };
    ScrollArea::horizontal()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            header(view, ui, width, out);
            let mut scroll = ScrollArea::vertical()
                .max_height(v_height)
                .auto_shrink([false, false]);
            if view.model.reset_scroll && catalog.ticket == view.model.ticket {
                scroll = scroll.vertical_scroll_offset(0.);
                out.push(Op::Scrolled);
            }
            scroll.show_rows(ui, theme::ROW, total + pad_rows, |ui, range| {
                let real_end = range.end.min(total);
                if range.start < real_end {
                    let real = range.start..real_end;
                    for (i, key) in real.clone().zip(catalog.page(real)) {
                        row(view, ui, catalog, i, key, width, out);
                    }
                }
                for _ in real_end..range.end {
                    ui.allocate_exact_size(vec2(width, theme::ROW), Sense::hover());
                }
            });
        });
}
