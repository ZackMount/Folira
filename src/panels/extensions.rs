mod transitions;
use super::{
    View, list_exit, percentage_bar, percentage_label, percentage_split, percentage_val_width,
    prepare_list_scroll,
};
use crate::{
    app::navigation::{EXT_PAGE_ROWS_KEY, ExtensionsFocus},
    app::search::{self, Action, ExportKind},
    browser::{Op, bytes, compact_count, fraction, grouped},
    commands::Panel,
    disk::{ExtSort, Metric},
    unified::{Amount, ExtensionRow, Origin},
};
use egui::{Rect, Sense, Ui, Vec2, vec2};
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

pub(crate) enum Distribution<'a> {
    Ready(&'a [ExtensionRow]),
    Projected(&'a fs_index::VolumeIndex, &'a [u32]),
}
impl Distribution<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Ready(rows) => rows.len(),
            Self::Projected(_, ids) => ids.len(),
        }
    }
    pub(crate) fn value(&self, i: usize) -> &[u8] {
        match self {
            Self::Ready(rows) => &rows[i].value,
            Self::Projected(v, ids) => v.extension(ids[i]),
        }
    }
    fn position(&self, value: &[u8], previous: Option<usize>) -> Option<usize> {
        previous
            .filter(|&i| i < self.len() && self.value(i) == value)
            .or_else(|| (0..self.len()).find(|&i| self.value(i) == value))
    }
    fn amount(&self, i: usize) -> Amount {
        match self {
            Self::Ready(rows) => rows[i].amount,
            Self::Projected(v, ids) => v.extension_stats()[ids[i] as usize].into(),
        }
    }
}
pub(crate) fn distribution<'a>(
    model: &'a crate::browser::Model,
    c: &'a crate::engine::Catalog,
) -> Option<(Distribution<'a>, u64)> {
    let d = model.disk.as_ref()?;
    let report = model.insights.extensions();
    if model.insights.origin == Origin::Volume {
        let v = c.index(d.volume)?;
        if !c.disk.matches(v, d) {
            return None;
        }
        // A completed report can lag a removal. The compacted projection already
        // excludes empty extensions and uses the same order as keyboard navigation.
        if !report.is_some_and(|r| {
            r.snapshot
                .revisions
                .iter()
                .any(|stamp| stamp.volume == d.volume && stamp.index == v.revision())
        }) {
            return Some((
                Distribution::Projected(v, &c.disk.extensions),
                d.metric.bytes(v, fs_index::EntryId::ROOT),
            ));
        }
    }
    let stats = report?;
    Some((
        Distribution::Ready(&stats.rows),
        stats.summary.direct.bytes(d.metric),
    ))
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let model = view.model;
    let disk = model.disk.as_ref().expect("ready");
    ui.spacing_mut().item_spacing.y = 0.;
    source_picker(view, ui, out);
    let stage = ui.available_rect_before_wrap();
    c::animated_list(ui, ui.id().with("extensions-stage"), stage, |ui| {
        let Some((report, total)) = distribution(model, view.catalog.expect("ready")) else {
            let status = if let Some(e) = model.insights.error.as_ref() {
                search::error_text(e, strings)
            } else if let Some(reason) = view.catalog.and_then(|c| c.resolution.unavailable) {
                search::unavailable(reason, strings)
            } else if view.catalog.is_some_and(|c| c.query_error.is_some()) {
                strings.query_syntax_error_title
            } else {
                strings.updating
            };
            c::small(ui, status);
            return (egui::Id::new(status).value(), ());
        };
        controls(view, ui, out);
        if report.len() == 0 {
            list_exit::forget(ui.ctx(), ui.id().with("ext-rows-scroll"));
            c::empty_state(ui, c::Icon::Stack, strings.no_files, "", None);
            return (1, ());
        }
        draw_table(view, ui, out, &report, total, disk);
        (
            egui::Id::new((
                disk.volume,
                disk.root,
                disk.ext_sort,
                disk.ext_order,
                disk.metric,
            ))
            .value(),
            (),
        )
    });
}

fn draw_table(
    view: &View<'_>,
    ui: &mut Ui,
    out: &mut Vec<Op>,
    report: &Distribution<'_>,
    total: u64,
    disk: &crate::disk::Request,
) {
    let strings = view.strings;
    let model = view.model;
    let p = palette(ui.ctx());
    let width = ui.available_width();
    let density = Density::from_width(width);
    header_row(ui, width, density, disk, strings, out);
    let scroll_id = ui.id().with("ext-rows-scroll");
    let metrics_key = scroll_id.with("metrics");
    let row_h = theme::row_height(ui.ctx());
    let selected_idx = model
        .insights
        .picked
        .as_deref()
        .and_then(|value| transitions::picked_row(ui, scroll_id, report, value));
    let (scroll, explicit_offset) = prepare_list_scroll(
        ui,
        scroll_id,
        row_h,
        report.len(),
        model.selected.scroll_ext,
        selected_idx,
    );
    if model.selected.scroll_ext.is_some() {
        out.push(Op::ExtScrolled);
    }
    let pct_val_w = percentage_val_width(ui.ctx());
    let layout = ExtLayout {
        enter: (1., 0.),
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
        report.len(),
        explicit_offset,
        |ui, range| {
            let color_table = theme::treemap_color_table(ui.ctx());
            let exit = transitions::sync(view, ui, scroll_id, report, &range, &color_table);
            let offset = selected_idx.map_or(0., |i| exit.offset_above_row(i, row_h));
            let backdrop_stroke = c::list_backdrop_with_offset(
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
                offset,
            );
            let mut batched = Vec::with_capacity(range.len());
            let end = range.end;
            let name_width = columns(
                Rect::from_min_size(ui.cursor().min, vec2(width, row_h)),
                density,
            )[0]
            .width();
            for i in range {
                exit.paint_before_row(ui, i, width, row_h, name_width);
                let layout = ExtLayout {
                    enter: exit.enter_sample(transitions::key(report, i)),
                    ..layout
                };
                c::paint_row_batch(
                    ui,
                    &[layout],
                    |l| l.enter.0,
                    |ui, &l| {
                        if let Some(row) =
                            prepare_ext_row(view, ui, report, i, l, &color_table, out)
                        {
                            batched.push(row);
                        }
                    },
                );
            }
            exit.paint_trailing(ui, end, width, row_h, name_width);
            exit.finish(ui.ctx());
            paint_batched_ext_rows(ui, report, strings, p, &batched);
            if let Some(stroke) = backdrop_stroke {
                stroke.paint(ui.painter());
            }
        },
    );
    let page_rows = ((output.inner_rect.height() / row_h).floor() as usize).max(1);
    output.store_metrics(ui.ctx(), metrics_key);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(EXT_PAGE_ROWS_KEY), page_rows));
}

#[derive(Clone, Copy)]
struct ExtLayout {
    enter: (f32, f32),
    width: f32,
    density: Density,
    total: u64,
    pct_val_w: f32,
}

struct VisibleExtRow {
    alpha: f32,
    id: usize,
    name_col: Rect,
    pct_value: Option<Rect>,
    size_col: Rect,
    files_col: Rect,
    ratio: f32,
    bytes: u64,
    files: u64,
}

fn paint_batched_ext_rows(
    ui: &mut Ui,
    report: &Distribution<'_>,
    strings: &'static crate::i18n::Strings,
    p: ui_kit::tokens::Palette,
    batched: &[VisibleExtRow],
) {
    // Pass 2: batch all CoreText extension names, percentages, sizes, and counts.
    c::paint_row_batch(
        ui,
        batched,
        |r| r.alpha,
        |ui, row| {
            let label = if report.value(row.id).is_empty() {
                strings.no_ext_short.to_owned()
            } else {
                search::extension_label(report.value(row.id), strings)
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
                    &compact_count(row.files),
                    p.subtext,
                    true,
                );
            }
        },
    );
}

fn prepare_ext_row(
    view: &View<'_>,
    ui: &mut Ui,
    data: &Distribution<'_>,
    id: usize,
    layout: ExtLayout,
    color_table: &ui_kit::tokens::TreemapColorTable,
    out: &mut Vec<Op>,
) -> Option<VisibleExtRow> {
    let strings = view.strings;
    let model = view.model;
    let disk = model.disk.as_ref().expect("ready");
    let stats = data.amount(id);
    let value = data.value(id);
    let row_h = theme::row_height(ui.ctx());
    if stats.files == 0 {
        return None;
    }
    let (row, _) = ui.allocate_exact_size(vec2(layout.width, row_h), Sense::hover());
    let res = ui.interact(row, ui.id().with(("extension", value)), Sense::click());
    let n = if disk.metric == Metric::Allocated {
        stats.allocated
    } else {
        stats.logical
    };
    let selected = model.insights.picked.as_deref() == Some(value);
    c::table_row_hover(ui, row, res.hovered() && !selected);
    let cols = columns(row.translate(vec2(0., layout.enter.1)), layout.density);
    c::swatch(
        ui,
        Rect::from_center_size(
            cols[0].left_center() + vec2(theme::SWATCH, 0.),
            Vec2::splat(theme::SWATCH),
        ),
        color_table.color_for(value),
    );
    let mut name_col = cols[0];
    name_col.min.x += theme::ICON + 2.;
    let ratio = fraction(n, layout.total);
    let pct_value = if cols[1].is_positive() {
        let (track, pct) = percentage_split(cols[1], layout.pct_val_w);
        percentage_bar(ui, ui.id().with(("ext-pct", value)), track, ratio);
        Some(pct)
    } else {
        None
    };
    if res.clicked() {
        out.push(Op::Extension((!selected).then(|| value.to_vec())));
    }
    if res.double_clicked() {
        out.push(Action::FindExtension(value.to_vec()).op());
    }
    if res.hovered() {
        let name = search::extension_label(value, strings);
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
        view.extension_menu(&res, value, out);
    } else {
        view.extension_menu(&res, value, out);
    }
    Some(VisibleExtRow {
        alpha: layout.enter.0,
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
        c::sort_heading(
            ui,
            idx,
            rect,
            label,
            right,
            active.then_some(disk.ext_order == SortOrder::Asc),
        );
        if ui
            .interact(rect, ui.id().with(("ext-sort", idx)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            out.push(Op::ExtSort(sort_col));
        }
    }
}

fn source_picker(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let data = &view.model.insights;
    let options = [
        (Origin::Volume, s.source_volume),
        (Origin::Folder, s.source_folder),
        (Origin::Results, s.source_results),
    ];
    c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
        ui.spacing_mut().item_spacing.y = theme::Space::XS;
        let capacity = ui.available_width();
        ui.horizontal(|ui| {
            let active = view.focus.active_panel == Some(Panel::Extensions);
            let focused = active && view.focus.extensions == ExtensionsFocus::Control(0);
            let button = ui
                .scope(|ui| {
                    let mut selected = data.origin;
                    if c::segmented_or_menu(
                        ui,
                        "ext-source",
                        &mut selected,
                        &options,
                        (capacity - 40.).max(theme::BUTTON),
                    ) {
                        out.push(Action::Origin(selected).op());
                    }
                })
                .response;
            c::paint_focus_ring_if(ui, button.rect, theme::Radius::CONTROL, focused);
            if focused && view.focus.activate {
                let next = match data.origin {
                    Origin::Volume => Origin::Folder,
                    Origin::Folder => Origin::Results,
                    Origin::Results => Origin::Volume,
                };
                out.push(Action::Origin(next).op());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let export = c::icon_button(ui, c::Icon::Export, s.export_list, false);
                let focused = active && view.focus.extensions == ExtensionsFocus::Control(1);
                c::paint_focus_ring_if(ui, export.rect, theme::Radius::CONTROL, focused);
                if export.clicked() || focused && view.focus.activate {
                    out.push(Action::Export(ExportKind::Extensions).op());
                }
            });
        });
        let stats = data.extensions();
        let description = stats.map(|v| search::description(&v.base, s));
        c::animated_inline(ui, "extension-source", (data.origin, &description), |ui| {
            if let (Some(stats), Some(name)) = (stats, description.as_deref()) {
                source_summary(ui, stats, s, name);
            } else {
                source_line(ui, "—", "", false, s);
            }
        });
    });
}

fn controls(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let selected = view.model.insights.picked.as_ref();
    c::animated_reveal(ui, "ext-controls", selected.is_some(), |ui| {
        c::surface(ui, c::SurfaceKind::Canvas, theme::Space::SM, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = theme::Space::XS;
                let active_ext =
                    selected.is_some() && view.focus.active_panel == Some(Panel::Extensions);
                let find_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(2);
                let find_btn = c::secondary(ui, strings.find_ext);
                c::paint_focus_ring_if(ui, find_btn.rect, theme::Radius::CONTROL, find_f);
                if let Some(id) = selected
                    && (find_btn.clicked() || (find_f && view.focus.activate))
                {
                    out.push(Action::FindExtension(id.clone()).op());
                }
                let clear_f = active_ext && view.focus.extensions == ExtensionsFocus::Control(3);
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

fn source_summary(
    ui: &mut Ui,
    stats: &crate::unified::Stats,
    s: &crate::i18n::Strings,
    name: &str,
) {
    let amount = stats.summary.direct;
    let tip = format!(
        "{} · {} {} · {} {} · {} {}",
        name,
        grouped(amount.files as usize),
        s.files,
        bytes(amount.logical),
        s.logical,
        bytes(amount.allocated),
        s.allocated
    );
    let label = format!("{}  ·  {name}", bytes(amount.bytes(stats.order.metric)));
    source_line(ui, &label, &tip, stats.snapshot.incomplete, s);
}

fn source_line(ui: &mut Ui, label: &str, tip: &str, partial: bool, s: &crate::i18n::Strings) {
    // The index can finish catching up between two frames. Keep the table anchored.
    let height = c::badge_size(ui.ctx(), "!")
        .y
        .max(ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if partial {
                c::tooltip(c::badge(ui, "!", theme::Tone::Warning), s.partial_index);
            }
            c::tooltip(c::truncate_label(ui, label, palette(ui.ctx()).subtext), tip);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_row_hint_is_verified_after_resorting_and_compaction() {
        let row = |name: &[u8]| ExtensionRow {
            value: name.to_vec(),
            amount: Amount::default(),
        };
        let rows = [row(b"rs"), row(b"swift")];
        let original = Distribution::Ready(&rows);
        assert_eq!(original.position(b"swift", Some(1)), Some(1));
        assert_eq!(original.position(b"rs", Some(1)), Some(0));
        let compact = Distribution::Ready(&rows[1..]);
        assert_eq!(compact.position(b"swift", Some(1)), Some(0));
        assert_eq!(compact.position(b"rs", Some(0)), None);
        assert_eq!(Distribution::Ready(&[]).position(b"rs", Some(0)), None);
    }

    #[test]
    fn wide_projection_and_multi_volume_statistics_follow_names_after_reuse() -> anyhow::Result<()>
    {
        use crate::{
            browser::{Model, ext},
            disk::{Ordering, Projection, Request, seed_wide_extensions},
            engine::{Catalog, Loaded},
            unified::{Summary, VolumeTotals, merge_volumes},
        };
        use fs_index::{EntryId, Metadata, VolumeId};
        use std::{collections::BTreeMap, sync::Arc};

        let tmp = tempfile::tempdir()?;
        let mut catalog = Catalog::default();
        let (a, b) = (VolumeId(14), VolumeId(15));
        for vol in [a, b] {
            let root = tmp.path().canonicalize()?.join(vol.0.to_string());
            std::fs::create_dir(&root)?;
            let co = fs_macos::coordinator::IndexCoordinator::rescan_volume(
                fs_macos::apfs::volume(vol, &root)?,
                &fs_macos::scanner::ScanProgress::default(),
            )?;
            catalog
                .volumes
                .insert(vol, Loaded::for_test(co, root.join("info.idx")));
        }
        let v = &mut catalog.volumes.get_mut(&a).unwrap().coordinator.index;
        let high = seed_wide_extensions(v)?;
        let slot = v.ext(high);
        assert_eq!(ext(v, slot, &crate::i18n::EN), ".swift");
        let request = Request::new(v);
        let mut projection = Projection::default();
        projection.build(v, &request, &mut Ordering::default());
        catalog.disk = Arc::new(projection);
        let mut model = Model {
            disk: Some(request),
            ..Model::default()
        };
        model.insights.pick(Some(b"swift".to_vec()));
        assert_eq!(model.insights.picked_extension(v), Some(slot));
        let mut part = VolumeTotals::new(v);
        part.observe(v, high, &mut Summary::default(), false);
        let other = &mut catalog.volumes.get_mut(&b).unwrap().coordinator.index;
        other.insert(
            EntryId::ROOT,
            b"App.swift",
            Metadata {
                logical: 57,
                allocated: 8192,
                ..Metadata::default()
            },
        )?;
        assert_ne!(other.extension_id(b"swift"), Some(slot));
        let totals = BTreeMap::from([(a, part), (b, VolumeTotals::whole(other))]);
        let mut merged = BTreeMap::new();
        merge_volumes(&catalog, totals, &mut merged);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[b"swift".as_slice()],
            Amount {
                files: 2,
                logical: 185,
                allocated: 12_288
            }
        );
        let (rows, _) = distribution(&model, &catalog).unwrap();
        assert_eq!(rows.len(), 65_536);
        assert_eq!(rows.value(0), b"swift");
        assert_eq!(rows.amount(0).allocated, 4096);

        let v = &mut catalog.volumes.get_mut(&a).unwrap().coordinator.index;
        v.move_entry(high, EntryId::ROOT, b"kernel.metal")?;
        assert_eq!(v.ext(high), slot);
        assert_eq!(model.insights.picked_extension(v), None);
        model.insights.origin = Origin::Results;
        model.insights.reconcile_pick(v);
        assert_eq!(model.insights.picked.as_deref(), Some(b"swift".as_slice()));
        model.insights.origin = Origin::Volume;
        model.insights.reconcile_pick(v);
        assert!(model.insights.picked.is_none());
        Ok(())
    }

    #[test]
    fn extension_rows_stay_anchored_while_index_coverage_changes() {
        for text_size in [11., 13., 18.] {
            let ctx = egui::Context::default();
            let look = theme::Look {
                text_size,
                ..Default::default()
            };
            theme::apply(&ctx, look, theme::Palette::new(false, look.accent));
            let mut positions = vec![];
            for (partial, label) in [(false, "—"), (true, "36 GB"), (false, "36 GB")] {
                drop(ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        source_line(ui, label, "", partial, &crate::i18n::EN);
                        positions.push(ui.cursor().top());
                    });
                }));
            }
            assert!(
                positions.windows(2).all(|p| (p[1] - p[0]).abs() < 0.01),
                "{positions:?}"
            );
        }
    }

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
