use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, cell, chase_row_scroll,
    marquee::{self, ListMarqueeSpec},
    row_overlay, shift_horiz_delta,
};
use crate::{
    app::navigation::{SEARCH_INPUT_ID_KEY, SEARCH_PAGE_ROWS_KEY, SearchFocus},
    browser::{Op, bytes, date, ext, name, path},
    commands::{Command, Panel},
    engine::Catalog,
};
use egui::{Rect, ScrollArea, Sense, Ui, vec2};
use fs_index::sort::{SortColumn as Col, SortOrder};
use ui_kit::{
    components::{self as c, Icon, icon_button},
    motion::ScalarTrack,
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
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_INPUT_ID_KEY), edit.id));
        match model.input_focus {
            crate::browser::InputFocus::Blur => {
                edit.surrender_focus();
                out.push(Op::InputBlurred);
            }
            crate::browser::InputFocus::Focus => {
                edit.request_focus();
                let mut state =
                    egui::TextEdit::load_state(ui.ctx(), edit.id).expect("rendered input");
                let range = egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(text.chars().count()),
                );
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), edit.id);
                out.push(Op::Focused);
            }
            crate::browser::InputFocus::FocusEnd => {
                edit.request_focus();
                let mut state =
                    egui::TextEdit::load_state(ui.ctx(), edit.id).expect("rendered input");
                let end = egui::text::CCursor::new(text.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), edit.id);
                out.push(Op::Focused);
            }
            crate::browser::InputFocus::Idle => {}
        }
        if edit.changed() {
            out.push(Op::Text(text));
        }
        filter_pills(view, ui, out);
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

fn filter_pills(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let mut options = model.filter.options;
    let filter_slot = |slot: u8| {
        view.focus.active_panel == Some(Panel::Search)
            && view.focus.search == SearchFocus::Filter(slot)
    };
    let case_res = c::tooltip(c::mono_pill(ui, "Aa", options.case), strings.case_sensitive);
    let case_f = filter_slot(0);
    c::paint_focus_ring_if(ui, case_res.rect, theme::BUTTON / 2., case_f);
    if case_res.clicked() || (case_f && view.focus.activate) {
        options.case = !options.case;
    }
    let rx_res = c::tooltip(c::mono_pill(ui, ".*", options.regex), strings.regex);
    let rx_f = filter_slot(1);
    c::paint_focus_ring_if(ui, rx_res.rect, theme::BUTTON / 2., rx_f);
    if rx_res.clicked() || (rx_f && view.focus.activate) {
        options.regex = !options.regex;
    }
    for (slot, (dir, label)) in [(false, strings.files), (true, strings.folders)]
        .into_iter()
        .enumerate()
    {
        let active = options.directories == Some(dir);
        let res = c::pill(ui, label, active);
        let focused = filter_slot(2 + slot as u8);
        c::paint_focus_ring_if(ui, res.rect, theme::BUTTON / 2., focused);
        if res.clicked() || (focused && view.focus.activate) {
            options.directories = (!active).then_some(dir);
        }
    }
    if options != model.filter.options {
        out.push(Op::Options(options));
    }
}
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
fn header(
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
#[derive(Clone, Copy)]
struct RowPlace {
    index: usize,
    is_primary: bool,
    width: f32,
    scroll_id: egui::Id,
}

fn row(
    view: &View<'_>,
    ui: &mut Ui,
    catalog: &Catalog,
    place: RowPlace,
    key: fs_index::GlobalEntryId,
    out: &mut Vec<Op>,
) {
    let model = view.model;
    let palette_values = palette(ui.ctx());

    let (rect, res) =
        ui.allocate_exact_size(vec2(place.width, theme::ROW), Sense::click_and_drag());
    if !catalog.live(key) {
        return;
    }
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    let full = path(index, id);
    let path_text = full.to_string_lossy();
    let list_active =
        view.focus.active_panel == Some(Panel::Search) && view.focus.search == SearchFocus::Results;
    let selected = model.selected.contains(key);
    row_overlay(
        ui,
        rect,
        selected && !place.is_primary,
        res.hovered() && !selected,
        list_active,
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
    handle_search_row_interactions(view, &res, place, key, dir, path_text.as_ref(), out);
}

fn handle_search_row_interactions(
    view: &View<'_>,
    res: &egui::Response,
    place: RowPlace,
    key: fs_index::GlobalEntryId,
    dir: bool,
    path_text: &str,
    out: &mut Vec<Op>,
) {
    if !marquee::is_list_marquee_active(&res.ctx, place.scroll_id) {
        view.select(
            crate::commands::Panel::Search,
            res,
            key,
            Some(place.index),
            true,
            out,
        );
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
    c::tooltip(res.clone(), path_text);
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
fn prepare_h_scroll(
    ui: &Ui,
    h_id: egui::Id,
    prev_h_rect: Option<Rect>,
    avail_w: f32,
    width: f32,
    key_dx: f32,
) -> ScrollArea {
    let h_spring_id = h_id.with("h-spring");
    let shift_dx = shift_horiz_delta(ui.ctx(), prev_h_rect);
    if shift_dx.abs() > 0.1
        || ui
            .ctx()
            .input(|i| i.smooth_scroll_delta.x.abs() > 0.5 || i.raw_scroll_delta.x.abs() > 0.5)
    {
        ScalarTrack::cancel_scroll_spring(ui.ctx(), h_spring_id);
    }
    let h_scroll = width > avail_w + 1.;
    let mut h_area = ScrollArea::horizontal()
        .id_salt(h_id)
        .auto_shrink([false, false])
        .scroll_bar_visibility(if h_scroll {
            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
        } else {
            egui::scroll_area::ScrollBarVisibility::AlwaysHidden
        });
    let max_h_scroll = (width - avail_w).max(0.);
    if let Some(st) = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(h_id)) {
        if shift_dx.abs() > 0.1 {
            h_area =
                h_area.horizontal_scroll_offset((st.offset.x + shift_dx).clamp(0., max_h_scroll));
        } else if key_dx.abs() > 0.1 {
            let anchor =
                ScalarTrack::scroll_spring_target(ui.ctx(), h_spring_id).unwrap_or(st.offset.x);
            let next = (anchor + key_dx).clamp(0., max_h_scroll);
            ScalarTrack::chase_scroll(
                ui.ctx(),
                h_spring_id,
                st.offset.x,
                next,
                (avail_w * 2.).max(320.),
            );
        }
    }
    if shift_dx.abs() <= 0.1
        && let Some(off) = ScalarTrack::step_scroll_spring(ui.ctx(), h_spring_id)
    {
        h_area = h_area.horizontal_scroll_offset(off.clamp(0., max_h_scroll));
    }
    h_area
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
    let h_id = ui.id().with("search-h-scroll");
    let v_id = ui.id().with("search-v-scroll");
    let h_rect_key = h_id.with("rect");
    let v_metrics_key = v_id.with("metrics");
    let range_key = v_id.with("visible-range");
    let prev_h_rect = ui.ctx().data(|d| d.get_temp::<Rect>(h_rect_key));
    let prev_range = ui
        .ctx()
        .data(|d| d.get_temp::<std::ops::Range<usize>>(range_key))
        .unwrap_or(0..total.min(40));
    let v_metrics = ScrollMetrics::load(ui.ctx(), v_metrics_key, v_height);
    let key_dx = view.model.selected.search_horiz_delta;
    let h_area = prepare_h_scroll(ui, h_id, prev_h_rect, avail_w, width, key_dx);
    let h_out = h_area.show(ui, |ui| {
        ui.set_min_width(width);
        ui.spacing_mut().item_spacing.y = 0.;
        header(view, catalog, prev_range, ui, width, out);
        search_rows(
            view,
            catalog,
            ui,
            SearchRowsLayout {
                v_id,
                v_metrics_key,
                range_key,
                width,
                v_height,
                pad_rows,
                v_metrics,
                key_dx,
            },
            out,
        );
    });
    ui.ctx()
        .data_mut(|d| d.insert_temp(h_rect_key, h_out.inner_rect));
}

#[derive(Clone, Copy)]
struct SearchRowsLayout {
    v_id: egui::Id,
    v_metrics_key: egui::Id,
    range_key: egui::Id,
    width: f32,
    v_height: f32,
    pad_rows: usize,
    v_metrics: ScrollMetrics,
    key_dx: f32,
}

fn prepare_v_scroll(
    view: &View,
    catalog: &Catalog,
    ui: &Ui,
    l: SearchRowsLayout,
    out: &mut Vec<Op>,
) -> ScrollArea {
    let v_spring_id = l.v_id.with("v-spring");
    let reset = view.model.reset_scroll && catalog.ticket == view.model.ticket;
    cancel_scroll_on_manual_input(
        ui.ctx(),
        v_spring_id,
        l.v_metrics.rect,
        reset || view.model.selected.scroll_search.is_some(),
    );
    let mut scroll = ScrollArea::vertical()
        .id_salt(l.v_id)
        .max_height(l.v_height)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: false,
            ..egui::scroll_area::ScrollSource::ALL
        })
        .auto_shrink([false, false]);
    let max_scroll =
        ((catalog.rows.len() + l.pad_rows) as f32 * theme::ROW - l.v_metrics.viewport).max(0.);
    if reset {
        ScalarTrack::cancel_scroll_spring(ui.ctx(), v_spring_id);
        c::forget_list_selection(ui.ctx(), l.v_id);
        scroll = scroll.vertical_scroll_offset(0.);
        out.push(Op::Scrolled);
    } else if let Some(off) = marquee::list_auto_scroll_offset(
        ui.ctx(),
        l.v_id,
        v_spring_id,
        l.v_metrics.offset,
        max_scroll,
        l.v_metrics.rect,
    ) {
        scroll = scroll.vertical_scroll_offset(off);
    } else {
        if let Some(target_row) = view.model.selected.scroll_search {
            chase_row_scroll(ui.ctx(), v_spring_id, l.v_metrics, target_row, theme::ROW);
            out.push(Op::SearchScrolled);
        } else if l.key_dx.abs() > 0.1 {
            out.push(Op::SearchScrolled);
        }
        if let Some(off) = ScalarTrack::step_scroll_spring(ui.ctx(), v_spring_id) {
            scroll = scroll.vertical_scroll_offset(off);
        }
    }
    scroll
}

fn search_rows(
    view: &View,
    catalog: &Catalog,
    ui: &mut Ui,
    l: SearchRowsLayout,
    out: &mut Vec<Op>,
) {
    let total = catalog.rows.len();
    let scroll = prepare_v_scroll(view, catalog, ui, l, out);
    let list_active =
        view.focus.active_panel == Some(Panel::Search) && view.focus.search == SearchFocus::Results;
    let cursor_primary = view
        .model
        .selected
        .search_cursor
        .filter(|&row| row < total && view.model.selected.primary == Some(catalog.at(row)));
    let mut shown_range = 0..0;
    let v_out = scroll.show_rows(ui, theme::ROW, total + l.pad_rows, |ui, range| {
        let real_end = range.end.min(total);
        shown_range = range.start..real_end;
        let primary_row = cursor_primary.or_else(|| {
            let primary = view.model.selected.primary?;
            (range.start..real_end).find(|&i| catalog.at(i) == primary)
        });
        let list_top = ui.cursor().top() - range.start as f32 * theme::ROW;
        c::list_backdrop(
            ui,
            l.v_id,
            &c::ListBackdrop {
                left: ui.cursor().left(),
                top: list_top,
                width: l.width,
                row_h: theme::ROW,
                visible: range.start..real_end,
                primary: primary_row,
                active_focus: list_active,
            },
        );
        if range.start < real_end {
            let real = range.start..real_end;
            for (i, key) in real.clone().zip(catalog.page(real)) {
                let place = RowPlace {
                    index: i,
                    is_primary: primary_row == Some(i),
                    width: l.width,
                    scroll_id: l.v_id,
                };
                row(view, ui, catalog, place, key, out);
            }
        }
        let marquee_active = marquee::is_list_marquee_active(ui.ctx(), l.v_id);
        for _ in real_end..range.end {
            if ui
                .allocate_exact_size(vec2(l.width, theme::ROW), Sense::click())
                .1
                .clicked()
                && !marquee_active
            {
                out.push(Op::ClearSelection);
            }
        }
        let spare = (l.v_height - (total + l.pad_rows) as f32 * theme::ROW).max(0.);
        if spare > 1.
            && ui
                .allocate_exact_size(vec2(l.width, spare), Sense::click())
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
            id: l.v_id,
            viewport: v_out.inner_rect,
            scroll_offset: v_out.state.offset.y,
            row_h: theme::ROW,
            total_rows: total,
            drag_behavior: view.drag_behavior,
        },
        false,
        out,
    );
    let page_rows = ((v_out.inner_rect.height() / theme::ROW).floor() as usize).max(1);
    ScrollMetrics {
        offset: v_out.state.offset.y,
        viewport: v_out.inner_rect.height(),
        rect: v_out.inner_rect,
    }
    .store(ui.ctx(), l.v_metrics_key);
    ui.ctx().data_mut(|d| {
        d.insert_temp(l.range_key, shown_range);
        d.insert_temp(egui::Id::new(SEARCH_PAGE_ROWS_KEY), page_rows);
    });
}
