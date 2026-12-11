use super::{
    ScrollMetrics, View, cancel_scroll_on_manual_input, chase_row_scroll, percentage_bar,
    percentage_label, percentage_split, percentage_val_width, row_hover, step_row_scroll,
};
use crate::{
    app::navigation::{EXT_PAGE_ROWS_KEY, ExtensionsFocus},
    browser::{Op, bytes, compact_count, ext, fraction, grouped},
    commands::Panel,
    disk::{ExtSort, Metric},
};
use egui::{Rect, ScrollArea, Sense, Ui, Vec2, vec2};
use fs_index::sort::SortOrder;
use ui_kit::{
    components as c,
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

fn prepare_ext_scroll(
    ui: &Ui,
    scroll_id: egui::Id,
    row_h: f32,
    total_rows: usize,
    scroll_ext: Option<usize>,
    selected_idx: Option<usize>,
    out: &mut Vec<Op>,
) -> (ScrollArea, Option<f64>) {
    let spring_id = scroll_id.with("scroll-spring");
    let metrics = ScrollMetrics::load(
        ui.ctx(),
        scroll_id.with("metrics"),
        ui.available_height().max(row_h),
    );
    cancel_scroll_on_manual_input(ui.ctx(), spring_id, metrics.rect, scroll_ext.is_some());
    if let Some(target_row) = scroll_ext {
        chase_row_scroll(ui.ctx(), scroll_id, spring_id, metrics, target_row, row_h);
        out.push(Op::ExtScrolled);
    }
    let scroll = ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false]);
    let max_scroll = (total_rows as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
    let explicit = step_row_scroll(
        ui.ctx(),
        scroll_id,
        spring_id,
        scroll_ext.or(selected_idx),
        row_h,
        metrics.viewport,
        max_scroll,
    );
    (scroll, explicit)
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let p = palette(ui.ctx());
    let model = view.model;
    let catalog = view.catalog.expect("ready");
    let disk = model.disk.as_ref().expect("ready");
    let index = catalog.volumes[&disk.volume].index();
    ui.spacing_mut().item_spacing.y = 0.;
    controls(view, ui, out);
    let total = disk.metric.bytes(index, fs_index::EntryId::ROOT);
    let width = ui.available_width();
    let density = Density::from_width(width);
    header_row(ui, width, density, disk, strings, p, out);
    let scroll_id = ui.id().with("ext-rows-scroll");
    let metrics_key = scroll_id.with("metrics");
    let row_h = theme::row_height(ui.ctx());
    let selected_idx = model
        .extension
        .and_then(|id| catalog.disk.extensions.iter().position(|&x| x == id));
    let (scroll, explicit_offset) = prepare_ext_scroll(
        ui,
        scroll_id,
        row_h,
        catalog.disk.extensions.len(),
        model.selected.scroll_ext,
        selected_idx,
        out,
    );
    let pct_val_w = percentage_val_width(ui.ctx());
    let layout = ExtLayout {
        width,
        density,
        total,
        pct_val_w,
    };
    let active_focus = view.focus.active_panel == Some(Panel::Extensions);
    let output = c::show_virtual_rows(
        scroll,
        ui,
        scroll_id,
        row_h,
        catalog.disk.extensions.len(),
        explicit_offset,
        |ui, range| {
            let backdrop_stroke = c::list_backdrop(
                ui,
                scroll_id,
                &c::ListBackdrop {
                    left: ui.cursor().left(),
                    first_row_top: ui.cursor().top(),
                    first_row_index: range.start,
                    width,
                    row_h,
                    visible: range.clone(),
                    primary: selected_idx,
                    active_focus,
                },
            );
            let color_table = theme::treemap_color_table(ui.ctx());
            let mut batched = Vec::with_capacity(range.len());
            // Pass 1: allocate rows, paint untextured hover overlays, swatches, and share bars.
            for i in range {
                if let Some(prepared) = prepare_ext_row(
                    view,
                    ui,
                    index,
                    catalog.disk.extensions[i],
                    layout,
                    &color_table,
                    out,
                ) {
                    batched.push(prepared);
                }
            }
            paint_batched_ext_rows(ui, index, strings, p, &batched);
            if let Some(stroke) = backdrop_stroke {
                stroke.paint(ui.painter());
            }
        },
    );
    let page_rows = ((output.inner_rect.height() / row_h).floor() as usize).max(1);
    ScrollMetrics {
        offset: output.offset,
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
    pct_val_w: f32,
}

struct VisibleExtRow {
    id: u16,
    name_col: Rect,
    pct_value: Option<Rect>,
    size_col: Rect,
    files_col: Rect,
    ratio: f32,
    bytes: u64,
    files: u32,
}

fn paint_batched_ext_rows(
    ui: &Ui,
    index: &fs_index::VolumeIndex,
    strings: &'static crate::i18n::Strings,
    p: ui_kit::tokens::Palette,
    batched: &[VisibleExtRow],
) {
    // Pass 2: batch all CoreText extension names, percentages, sizes, and counts.
    for row in batched {
        let label = if row.id == 0 {
            strings.no_ext_short.to_owned()
        } else {
            ext(index, row.id, strings)
        };
        c::compact_cell(ui, row.name_col, &label, p.text, false);
        if let Some(pct_rect) = row.pct_value {
            percentage_label(ui, pct_rect, row.ratio);
        }
        c::compact_cell(ui, row.size_col, &bytes(row.bytes), p.text, true);
        if row.files_col.is_positive() {
            c::compact_cell(
                ui,
                row.files_col,
                &compact_count(u64::from(row.files)),
                p.subtext,
                true,
            );
        }
    }
}

fn prepare_ext_row(
    view: &View<'_>,
    ui: &mut Ui,
    index: &fs_index::VolumeIndex,
    id: u16,
    layout: ExtLayout,
    color_table: &ui_kit::tokens::TreemapColorTable,
    out: &mut Vec<Op>,
) -> Option<VisibleExtRow> {
    let strings = view.strings;
    let model = view.model;
    let disk = model.disk.as_ref().expect("ready");
    let stats = index.extension_stats()[id as usize];
    let row_h = theme::row_height(ui.ctx());
    let (row, res) = ui.allocate_exact_size(vec2(layout.width, row_h), Sense::click());
    if stats.files == 0 {
        return None;
    }
    let n = if disk.metric == Metric::Allocated {
        stats.allocated
    } else {
        stats.logical
    };
    let selected = model.extension == Some(id);
    row_hover(ui, row, res.hovered() && !selected);
    let cols = columns(row, layout.density);
    c::swatch(
        ui,
        Rect::from_center_size(
            cols[0].left_center() + vec2(theme::SWATCH, 0.),
            Vec2::splat(theme::SWATCH),
        ),
        color_table.color_for(index.extension(id)),
    );
    let mut name_col = cols[0];
    name_col.min.x += theme::ICON + 2.;
    let ratio = fraction(n, layout.total);
    let pct_value = if cols[1].is_positive() {
        let (track, value) = percentage_split(cols[1], layout.pct_val_w);
        percentage_bar(ui, ui.id().with(("ext-pct", id)), track, ratio);
        Some(value)
    } else {
        None
    };
    if res.clicked() {
        out.push(Op::Extension((!selected).then_some(id)));
    }
    if res.double_clicked() {
        out.push(Op::FindExtension(id));
    }
    if res.hovered() {
        let name = ext(index, id, strings);
        let res = c::tooltip(
            res,
            format!(
                "{} · {} ({:.1}%) · {} {}",
                name,
                bytes(n),
                ratio * 100.,
                grouped(stats.files as usize),
                strings.files
            ),
        );
        view.extension_menu(&res, id, out);
    } else {
        view.extension_menu(&res, id, out);
    }
    Some(VisibleExtRow {
        id,
        name_col,
        pct_value,
        size_col: cols[2],
        files_col: cols[3],
        ratio,
        bytes: n,
        files: stats.files,
    })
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
    let (header, _) =
        ui.allocate_exact_size(vec2(width, theme::header_height(ui.ctx())), Sense::hover());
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
    let selected = view.model.extension;
    c::animated_reveal(ui, "ext-controls", selected.is_some(), |ui| {
        c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = theme::Space::XS;
                let active_ext =
                    selected.is_some() && view.focus.active_panel == Some(Panel::Extensions);
                let find_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(0);
                let find_btn = c::secondary(ui, strings.find_ext);
                c::paint_focus_ring_if(ui, find_btn.rect, theme::Radius::CONTROL, find_f);
                if let Some(id) = selected
                    && (find_btn.clicked() || (find_f && view.focus.activate))
                {
                    out.push(Op::FindExtension(id));
                }
                let clear_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(1);
                let clear_btn = c::ghost(ui, strings.clear);
                c::paint_focus_ring_if(ui, clear_btn.rect, theme::Radius::CONTROL, clear_f);
                if selected.is_some() && (clear_btn.clicked() || (clear_f && view.focus.activate)) {
                    out.push(Op::Extension(None));
                }
            });
        });
    });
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
