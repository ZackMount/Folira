use super::{View, percentage, row_bg};
use crate::{
    browser::{Op, bytes, color, compact_count, ext, fraction, grouped},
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
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(
            ui,
            theme::ROW,
            catalog.disk.extensions.len(),
            |ui, range| {
                for i in range {
                    let id = catalog.disk.extensions[i];
                    let stats = index.extension_stats()[id as usize];
                    let (row, res) =
                        ui.allocate_exact_size(vec2(width, theme::ROW), Sense::click());
                    if stats.files == 0 {
                        continue;
                    }
                    let n = if disk.metric == Metric::Allocated {
                        stats.allocated
                    } else {
                        stats.logical
                    };
                    let selected = model.extension == Some(id);
                    row_bg(ui, row, i, selected, res.hovered());
                    let cols = columns(row, density);
                    let name = ext(index, id, strings);
                    let label = if id == 0 { strings.no_ext_short } else { &name };
                    extension_cell(ui, cols[0], color(p, index.extension(id)), label);
                    if cols[1].is_positive() {
                        percentage(
                            ui,
                            ui.id().with(("ext-pct", id)),
                            cols[1],
                            fraction(n, total),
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
                    c::tooltip(
                        res,
                        format!(
                            "{} · {} ({:.1}%) · {} {}",
                            name,
                            bytes(n),
                            fraction(n, total) * 100.,
                            grouped(stats.files as usize),
                            strings.files
                        ),
                    )
                    .context_menu(|ui| {
                        ui.set_width(216.);
                        ui.spacing_mut().item_spacing.y = 2.;
                        if c::menu_item(
                            ui,
                            strings.find_ext,
                            c::MenuItemSpec {
                                icon: Some(c::Icon::Search),
                                ..Default::default()
                            },
                        )
                        .clicked()
                        {
                            out.push(Op::FindExtension(id));
                            ui.close();
                        }
                    });
                }
            },
        );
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
                if c::secondary(ui, strings.find_ext).clicked() {
                    out.push(Op::FindExtension(id));
                }
                if c::ghost(ui, strings.clear).clicked() {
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
