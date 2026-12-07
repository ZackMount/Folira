use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, chase_row_scroll, percentage, row_overlay,
};
use crate::{
    app::navigation::{EXT_PAGE_ROWS_KEY, ExtensionsFocus},
    browser::{Op, bytes, color, compact_count, ext, fraction, grouped},
    commands::Panel,
    disk::{ExtSort, Metric},
};
use egui::{Rect, ScrollArea, Sense, Ui, Vec2, vec2};
use fs_index::sort::SortOrder;
use ui_kit::{
    components as c,
    motion::ScalarTrack,
    theme::{self, palette},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Density {
    Narrow,
    Medium,
    Wide,
}

impl Density {
    fn from_width(width: f32) -> Self {
        if width < 224. {
            Self::Narrow
        } else if width < 316. {
            Self::Medium
        } else {
            Self::Wide
        }
    }
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let p = palette(ui.ctx());
    let model = view.model;
    let catalog = view.catalog.expect("ready");
    let disk = model.disk.as_ref().expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    controls(view, ui, out);
    let total = disk.metric.bytes(index, fs_index::EntryId::ROOT);
    let width = ui.available_width();
    let density = Density::from_width(width);
    header_row(ui, width, density, disk, strings, p, out);
    ui.spacing_mut().item_spacing.y = 0.;
    let scroll_id = ui.id().with("ext-rows-scroll");
    let spring_id = scroll_id.with("scroll-spring");
    let metrics_key = scroll_id.with("metrics");
    let metrics = ScrollMetrics::load(ui.ctx(), metrics_key, ui.available_height().max(theme::ROW));
    cancel_scroll_on_manual_input(
        ui.ctx(),
        spring_id,
        metrics.rect,
        model.selected.scroll_ext.is_some(),
    );
    if let Some(target_row) = model.selected.scroll_ext {
        chase_row_scroll(ui.ctx(), spring_id, metrics, target_row, theme::ROW);
        out.push(Op::ExtScrolled);
    }
    let mut scroll = ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false]);
    if let Some(off) = ScalarTrack::step_scroll_spring(ui.ctx(), spring_id) {
        scroll = scroll.vertical_scroll_offset(off);
    }
    let layout = ExtLayout {
        width,
        density,
        total,
    };
    let selected_idx = model
        .extension
        .and_then(|id| catalog.disk.extensions.iter().position(|&x| x == id));
    let active_focus = view.focus.active_panel == Some(Panel::Extensions);
    let output = scroll.show_rows(
        ui,
        theme::ROW,
        catalog.disk.extensions.len(),
        |ui, range| {
            let list_top = ui.cursor().top() - range.start as f32 * theme::ROW;
            c::list_backdrop(
                ui,
                scroll_id,
                &c::ListBackdrop {
                    left: ui.cursor().left(),
                    top: list_top,
                    width,
                    row_h: theme::ROW,
                    visible: range.clone(),
                    primary: selected_idx,
                    active_focus,
                },
            );
            for i in range {
                ext_row(view, ui, index, catalog.disk.extensions[i], layout, out);
            }
        },
    );
    let page_rows = ((output.inner_rect.height() / theme::ROW).floor() as usize).max(1);
    ScrollMetrics {
        offset: output.state.offset.y,
        viewport: output.inner_rect.height(),
        rect: output.inner_rect,
    }
    .store(ui.ctx(), metrics_key);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(EXT_PAGE_ROWS_KEY), page_rows));
}

#[derive(Clone, Copy)]
struct ExtLayout {
    width: f32,
    density: Density,
    total: u64,
}

fn ext_row(
    view: &View<'_>,
    ui: &mut Ui,
    index: &fs_index::VolumeIndex,
    id: u16,
    layout: ExtLayout,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    let p = palette(ui.ctx());
    let model = view.model;
    let disk = model.disk.as_ref().expect("ready");
    let stats = index.extension_stats()[id as usize];
    let (row, res) = ui.allocate_exact_size(vec2(layout.width, theme::ROW), Sense::click());
    if stats.files == 0 {
        return;
    }
    let n = if disk.metric == Metric::Allocated {
        stats.allocated
    } else {
        stats.logical
    };
    let selected = model.extension == Some(id);
    row_overlay(
        ui,
        row,
        false,
        res.hovered() && !selected,
        view.focus.active_panel == Some(Panel::Extensions),
    );
    let cols = columns(row, layout.density);
    let name = ext(index, id, strings);
    let label = if id == 0 { strings.no_ext_short } else { &name };
    extension_cell(ui, cols[0], color(p, index.extension(id)), label);
    if cols[1].is_positive() {
        percentage(
            ui,
            ui.id().with(("ext-pct", id)),
            cols[1],
            fraction(n, layout.total),
        );
    }
    c::compact_cell(ui, cols[2], &bytes(n), p.text, true);
    if cols[3].is_positive() {
        c::compact_cell(
            ui,
            cols[3],
            &compact_count(u64::from(stats.files)),
            p.subtext,
            true,
        );
    }
    if res.clicked() {
        out.push(Op::Extension((!selected).then_some(id)));
    }
    if res.double_clicked() {
        out.push(Op::FindExtension(id));
    }
    let res = c::tooltip(
        res,
        format!(
            "{} · {} ({:.1}%) · {} {}",
            name,
            bytes(n),
            fraction(n, layout.total) * 100.,
            grouped(stats.files as usize),
            strings.files
        ),
    );
    view.extension_menu(&res, id, out);
}

fn header_row(
    ui: &mut Ui,
    width: f32,
    density: Density,
    disk: &crate::disk::Request,
    strings: &crate::i18n::Strings,
    p: ui_kit::tokens::Palette,
    out: &mut Vec<Op>,
) {
    let (header, _) = ui.allocate_exact_size(vec2(width, theme::HEADER), Sense::hover());
    c::table_header(ui, header);
    let size_label = if disk.metric == Metric::Allocated {
        strings.allocated
    } else {
        strings.logical
    };
    let cols = columns(header, density);
    let specs: [(usize, &str, ExtSort, bool); 4] = [
        (0, strings.ext_short, ExtSort::Name, false),
        (1, "%", ExtSort::Size, true),
        (2, size_label, ExtSort::Size, true),
        (3, strings.files, ExtSort::Files, true),
    ];
    for (idx, label, sort_col, right) in specs {
        let rect = cols[idx];
        if !rect.is_positive() {
            continue;
        }
        let active = disk.ext_sort == sort_col && idx != 1;
        let mut label_rect = rect;
        if active {
            label_rect.max.x -= 15.;
            let arrow =
                Rect::from_center_size(rect.right_center() - vec2(9., 0.), Vec2::splat(13.));
            c::rotated_icon_at(
                ui,
                arrow,
                ("ext-sort-arrow", idx),
                disk.ext_order == SortOrder::Asc,
                c::Icon::ChevronDown,
                p.accent[0],
                std::f32::consts::PI,
            );
        }
        c::heading_cell(ui, label_rect, label, right);
        if ui
            .interact(rect, ui.id().with(("ext-sort", idx)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            out.push(Op::ExtSort(sort_col));
        }
    }
}

fn controls(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    if let Some(id) = model.extension {
        c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
            ui.horizontal_wrapped(|ui| {
                let active_ext = view.focus.active_panel == Some(Panel::Extensions);
                let find_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(0);
                let find_btn = c::secondary(ui, strings.find_ext);
                c::paint_focus_ring_if(ui, find_btn.rect, theme::Radius::CONTROL, find_f);
                if find_btn.clicked() || (find_f && view.focus.activate) {
                    out.push(Op::FindExtension(id));
                }
                let clear_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(1);
                let clear_btn = c::ghost(ui, strings.clear);
                c::paint_focus_ring_if(ui, clear_btn.rect, theme::Radius::CONTROL, clear_f);
                if clear_btn.clicked() || (clear_f && view.focus.activate) {
                    out.push(Op::Extension(None));
                }
            });
        });
    }
}

fn columns(rect: Rect, density: Density) -> [Rect; 4] {
    let w = rect.width().max(120.);
    let widths = match density {
        Density::Narrow => {
            let size_w = (w * 0.42).clamp(68., 88.);
            [(w - size_w).max(52.), 0., size_w, 0.]
        }
        Density::Medium => {
            let size_w = 78.;
            let pct_w = (w * 0.30).clamp(64., 96.);
            [(w - size_w - pct_w).max(60.), pct_w, size_w, 0.]
        }
        Density::Wide => {
            let spare = (w - 316.).max(0.);
            [
                84. + spare * 0.28,
                84. + spare * 0.44,
                82. + spare * 0.16,
                66. + spare * 0.12,
            ]
        }
    };
    let mut x = rect.left();
    widths.map(|col_w| {
        let r = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(col_w, rect.height()));
        x += col_w;
        r
    })
}

fn extension_cell(ui: &Ui, mut col: Rect, swatch_color: egui::Color32, name: &str) {
    c::swatch(
        ui,
        Rect::from_center_size(
            col.left_center() + vec2(theme::SWATCH, 0.),
            Vec2::splat(theme::SWATCH),
        ),
        swatch_color,
    );
    col.min.x += theme::ICON + 2.;
    c::compact_cell(ui, col, name, palette(ui.ctx()).text, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responsive_single_row_columns_never_overlap_at_any_width() {
        for (width, want_visible) in [(180., 2usize), (260., 3usize), (360., 4usize)] {
            let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, theme::ROW));
            let cols = columns(rect, Density::from_width(width));
            let visible: Vec<_> = cols.iter().filter(|r| r.is_positive()).collect();
            assert_eq!(visible.len(), want_visible, "width={width}");
            let total_w: f32 = visible.iter().map(|r| r.width()).sum();
            assert!((total_w - width).abs() < 0.5, "width={width}");
        }
    }
}
