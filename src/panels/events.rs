use crate::{
    app::events::{Action, Monitor},
    browser::{Op, grouped},
    commands::Command,
    i18n::Strings,
};
use egui::{Align, Id, Mesh, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2};
use fs_events::{EventKind as Kind, EventStore, LiveEvent, Origin, Source};
use std::sync::atomic::Ordering::Relaxed;
use ui_kit::{
    components::{self as c, pill},
    motion::{Presence, ScalarTrack},
    text,
    theme::{self, look, palette},
    tokens::{Space, TextRole, Tone},
};

pub struct View<'a> {
    pub monitor: &'a Monitor,
    pub store: Option<&'a EventStore>,
    pub drops: u64,
    pub exporting: bool,
    pub strings: &'static Strings,
}
fn send(out: &mut Vec<Op>, action: Action) {
    out.push(Op::Event(action));
}
fn title(s: &Strings, kind: Kind) -> &'static str {
    match kind {
        Kind::Created => s.create,
        Kind::Modified => s.modify,
        Kind::Renamed | Kind::IoRename => s.rename,
        Kind::Removed | Kind::IoUnlink => s.remove,
        Kind::Metadata => s.metadata,
        Kind::Cloned => s.clone_event,
        Kind::DirCreated => s.create_dir,
        Kind::DirRemoved => s.remove_dir,
        Kind::IoRead => s.read_io,
        Kind::IoWrite => s.write_io,
        Kind::IoOpen => s.open,
        Kind::IoClose => s.close_io,
        Kind::IoStat => s.stat_io,
        Kind::IoFsync => s.sync_io,
        Kind::Rescan => s.rescan_event,
    }
}
fn tone(kind: Kind) -> Tone {
    match kind {
        Kind::Created | Kind::DirCreated => Tone::Success,
        Kind::Removed | Kind::DirRemoved | Kind::IoUnlink => Tone::Danger,
        Kind::Renamed | Kind::IoRename | Kind::Modified | Kind::IoWrite | Kind::Rescan => {
            Tone::Warning
        }
        Kind::Cloned | Kind::IoOpen | Kind::IoRead => Tone::Info,
        _ => Tone::Neutral,
    }
}

fn paint_spark_series(
    ctx: &egui::Context,
    paint: &egui::Painter,
    chart_id: Id,
    graph: Rect,
    rates: &[u64],
    smooth_peak: f32,
) -> Vec<Pos2> {
    let pal = palette(ctx);
    let step = graph.width() / 60.;
    let mut curve_pts = Vec::with_capacity(60);
    let mut area_mesh = Mesh::default();
    let fill_top = pal.accent[0].gamma_multiply(if pal.dark { 0.24 } else { 0.18 });
    let fill_bot = pal.accent[0].gamma_multiply(0.0);

    for (idx, &value) in rates.iter().enumerate() {
        let ratio = (value as f32 / smooth_peak).clamp(0., 1.);
        let anim = ScalarTrack::smooth(ctx, chart_id.with(idx), ratio);
        let left = graph.left() + idx as f32 * step;
        let bar_h = graph.height() * anim;
        let bar_rect = Rect::from_min_max(
            Pos2::new(left, graph.bottom() - bar_h.max(1.5)),
            Pos2::new(left + (step - 1.5).max(1.), graph.bottom()),
        );
        paint.rect_filled(
            bar_rect,
            1.5,
            if value == 0 && anim < 0.02 {
                pal.surface0
            } else {
                theme::mix(pal.surface1, pal.accent[0], 0.32 + 0.45 * anim)
            },
        );
        curve_pts.push(pos2(left + step * 0.45, graph.bottom() - bar_h.max(1.0)));
    }

    for pair in curve_pts.windows(2) {
        let start = pair[0];
        let end = pair[1];
        let base = area_mesh.vertices.len() as u32;
        area_mesh.colored_vertex(start, fill_top);
        area_mesh.colored_vertex(end, fill_top);
        area_mesh.colored_vertex(pos2(end.x, graph.bottom()), fill_bot);
        area_mesh.colored_vertex(pos2(start.x, graph.bottom()), fill_bot);
        area_mesh.add_triangle(base, base + 1, base + 2);
        area_mesh.add_triangle(base, base + 2, base + 3);
    }
    paint.add(Shape::mesh(area_mesh));
    paint.add(Shape::line(
        curve_pts.clone(),
        Stroke::new(1.5_f32, pal.accent[0]),
    ));
    curve_pts
}

fn spark(ui: &mut Ui, store: &EventStore, strings: &Strings) {
    let ctx = ui.ctx().clone();
    let rates = store.rates();
    let raw_peak = (*rates.iter().max().expect("60 buckets")).max(1);
    let chart_id = ui.id().with("event-spark");
    let smooth_peak = ScalarTrack::smooth(&ctx, chart_id.with("peak"), raw_peak as f32).max(1.0);
    let pal = palette(&ctx);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
    let paint = ui.painter_at(rect);
    paint.rect_filled(rect, look(&ctx).rounding, pal.mantle);

    let graph = Rect::from_min_max(rect.min + vec2(114., 8.), rect.max - vec2(10., 8.));
    let step = graph.width() / 60.;
    let curve_pts = paint_spark_series(&ctx, &paint, chart_id, graph, &rates, smooth_peak);

    let hovered_bucket = response
        .hover_pos()
        .filter(|pos| graph.contains(*pos))
        .map(|pos| (((pos.x - graph.left()) / step).floor() as usize).min(59));
    let hover_alpha = ScalarTrack::hover(&ctx, chart_id.with("hover-on"), hovered_bucket.is_some());
    let focus_idx = hovered_bucket.unwrap_or(59);
    let focus_pt = curve_pts[focus_idx];
    if hover_alpha > 0.01 {
        let hx = ScalarTrack::smooth(&ctx, chart_id.with("hover-x"), focus_pt.x);
        let hy = ScalarTrack::smooth(&ctx, chart_id.with("hover-y"), focus_pt.y);
        paint.line_segment(
            [pos2(hx, graph.top()), pos2(hx, graph.bottom())],
            (1., pal.accent[0].gamma_multiply(0.55 * hover_alpha)),
        );
        paint.circle_filled(pos2(hx, hy), 3.5, pal.accent[0].gamma_multiply(hover_alpha));
    } else if let Some(&last) = curve_pts.last() {
        paint.circle_filled(last, 2.5, pal.accent[0]);
    }

    let shown_rate = rates[focus_idx];
    let left_col = Rect::from_min_max(
        rect.min + vec2(10., 8.),
        pos2(rect.left() + 110., rect.bottom() - 8.),
    );
    let (top_r, bot_r) = left_col.split_top_bottom_at_y(left_col.center().y);
    text::paint_line_sized(
        &paint,
        top_r,
        Align::Min,
        &format!("{} {}", grouped(shown_rate as usize), strings.rate),
        text::SizedSpec {
            size: look(&ctx).text_size + 1.5,
            mono: true,
            strong: true,
            truncate_width: Some(top_r.width()),
        },
        pal.text,
    );
    let sub_text = if let Some(idx) = hovered_bucket {
        format!(
            "-{}s · {} {}",
            59 - idx,
            strings.peak,
            grouped(raw_peak as usize)
        )
    } else {
        format!("{} {}", strings.peak, grouped(raw_peak as usize))
    };
    text::paint_truncated(
        &paint,
        bot_r,
        Align::Min,
        &sub_text,
        TextRole::MonoSmall,
        false,
        pal.subtext,
    );
    c::tooltip(response, strings.event_help);
}

impl View<'_> {
    pub fn show(&self, ui: &mut Ui, out: &mut Vec<Op>) {
        let s = self.strings;
        let Some(store) = self.store else {
            c::empty_state(ui, c::Icon::Pulse, s.events, s.updating, None);
            if self.monitor.active()
                && !self.monitor.stopping
                && c::secondary(ui, s.stop_io).clicked()
            {
                send(out, Action::Run(Command::Deep));
            }
            return;
        };
        let p = palette(ui.ctx());
        if !ui_kit::macos::is_hidden() && store.rates().iter().any(|&r| r > 0) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        c::surface(ui, c::SurfaceKind::Canvas, Space::SM, |ui| {
            let width = ui.available_width();
            if width >= 650. {
                ui.horizontal_top(|ui| {
                    let chart = (width * 0.29).clamp(240., 304.);
                    ui.allocate_ui_with_layout(
                        vec2(chart, 88.),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                                spark(ui, store, s);
                            });
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 88.),
                        egui::Layout::top_down(Align::Min),
                        |ui| self.controls(ui, store, out),
                    );
                });
            } else {
                c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                    spark(ui, store, s);
                });
                self.controls(ui, store, out);
            }
        });
        ui.separator();
        if let Some(error) = &self.monitor.invalid {
            c::surface(ui, c::SurfaceKind::Canvas, Space::MD, |ui| {
                c::colored_label(ui, p.red, error);
            });
            return;
        }
        if store.is_empty() {
            c::empty_state(ui, c::Icon::Pulse, s.no_events, s.event_help, None);
            return;
        }
        self.table(ui, store, out);
    }
    fn controls(&self, ui: &mut Ui, store: &EventStore, out: &mut Vec<Op>) {
        let s = self.strings;
        ui.spacing_mut().item_spacing.x = Space::XS;
        self.toolbar(ui, store, out);
        self.filters(ui, out);
        ui.horizontal_wrapped(|ui| {
            c::caption(
                ui,
                format!(
                    "{} {} · {} {} · {} {}",
                    grouped(store.len()),
                    s.results,
                    grouped(store.total()),
                    s.retained,
                    grouped(store.evicted as usize),
                    s.evicted
                ),
                true,
            );
            if store.paused() {
                c::badge(
                    ui,
                    format!("{} {}", grouped(store.pending() as usize), s.pending),
                    Tone::Warning,
                );
            }
            if self.drops > 0 {
                c::badge(
                    ui,
                    format!("{} {}", grouped(self.drops as usize), s.dropped),
                    Tone::Danger,
                );
            }
            if self.deep_controls() {
                let info = c::icon_button(ui, c::Icon::Info, s.event_help, false);
                egui::Popup::menu(&info).show(|ui| self.stats(ui));
            }
        });
    }
    fn toolbar(&self, ui: &mut Ui, store: &EventStore, out: &mut Vec<Op>) {
        let s = self.strings;
        let m = self.monitor;
        ui.horizontal_wrapped(|ui| {
            if pill(
                ui,
                if store.paused() { s.resume } else { s.pause },
                store.paused(),
            )
            .clicked()
            {
                send(out, Action::Run(Command::EventPause));
            }
            if pill(ui, s.follow, m.follow).clicked() {
                send(out, Action::Run(Command::EventFollow));
            }
            if c::tooltip(c::secondary(ui, s.clear), s.clear_events).clicked() {
                send(out, Action::Run(Command::EventClear));
            }
            for (label, cmd) in [
                (s.export_csv, Command::ExportCsv),
                (s.export_json, Command::ExportJson),
            ] {
                if c::button(
                    ui,
                    label,
                    c::ButtonSpec {
                        enabled: !self.exporting && m.invalid.is_none(),
                        ..Default::default()
                    },
                )
                .clicked()
                {
                    send(out, Action::Run(cmd));
                }
            }
            if c::button(
                ui,
                if m.active() { s.stop_io } else { s.deep_short },
                c::ButtonSpec {
                    variant: if m.active() {
                        c::Variant::Danger
                    } else {
                        c::Variant::Secondary
                    },
                    enabled: !m.stopping,
                    ..Default::default()
                },
            )
            .clicked()
            {
                send(out, Action::Run(Command::Deep));
            }
            if m.active() {
                c::badge(
                    ui,
                    if m.stopping {
                        s.stopping
                    } else if m.running() {
                        s.io_on
                    } else {
                        s.authorizing
                    },
                    Tone::Warning,
                );
            }
        });
    }
    fn deep_controls(&self) -> bool {
        self.monitor.active() || self.monitor.stats.tracer.load(Relaxed) != 0
    }
    fn filters(&self, ui: &mut Ui, out: &mut Vec<Op>) {
        let s = self.strings;
        let mut f = self.monitor.criteria.clone();
        ui.horizontal_wrapped(|ui| {
            let options = [
                (Source::Both, s.all),
                (Source::Journal, "FSEvents"),
                (Source::Deep, "fs_usage"),
            ];
            c::segmented(
                ui,
                &mut f.source,
                &options[..if self.deep_controls() { 3 } else { 2 }],
            );
            c::text_input(
                ui,
                &mut f.path,
                c::TextInputSpec {
                    width: 215.,
                    placeholder: s.event_path,
                    leading_icon: Some(c::Icon::Search),
                    clearable: true,
                    ..c::TextInputSpec::new("path-filter")
                },
            );
            if c::tooltip(c::mono_pill(ui, ".*", f.regex), s.regex).clicked() {
                f.regex = !f.regex;
            }
            if self.deep_controls() {
                c::text_input(
                    ui,
                    &mut f.process,
                    c::TextInputSpec {
                        width: 156.,
                        placeholder: s.process_filter,
                        clearable: true,
                        ..c::TextInputSpec::new("process-filter")
                    },
                );
            }
            let filter = c::icon_button(ui, c::Icon::Filter, s.event_type, f.mask != 0);
            egui::Popup::menu(&filter)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_width(300.);
                    ui.horizontal_wrapped(|ui| {
                        if pill(ui, s.all, f.mask == 0).clicked() {
                            f.mask = 0;
                        }
                        for kind in Kind::ALL {
                            if !self.deep_controls()
                                && matches!(
                                    kind,
                                    Kind::IoRead
                                        | Kind::IoWrite
                                        | Kind::IoOpen
                                        | Kind::IoClose
                                        | Kind::IoStat
                                        | Kind::IoFsync
                                        | Kind::IoRename
                                        | Kind::IoUnlink
                                )
                            {
                                continue;
                            }
                            let label = match kind {
                                Kind::IoRename => "rename",
                                Kind::IoUnlink => "unlink",
                                _ => title(s, kind),
                            };
                            if pill(ui, label, f.mask & kind.bit() != 0).clicked() {
                                f.mask ^= kind.bit();
                            }
                        }
                    });
                });
        });
        if f != self.monitor.criteria {
            send(out, Action::Filter(f));
        }
    }
    fn stats(&self, ui: &mut Ui) {
        let s = self.strings;
        let stats = &self.monitor.stats;
        ui.horizontal_wrapped(|ui| {
            for (label, value) in [
                (s.skipped, &stats.invalid),
                (s.unsupported, &stats.unsupported),
                (s.unresolved, &stats.unresolved),
                (s.inaccessible, &stats.inaccessible),
                (s.excluded, &stats.excluded),
            ] {
                c::small(
                    ui,
                    format!("{label} {}", grouped(value.load(Relaxed) as usize)),
                );
            }
        });
    }
    fn table(&self, ui: &mut Ui, store: &EventStore, out: &mut Vec<Op>) {
        const RIGHT_COL: [bool; 8] = [false, false, false, false, true, false, true, true];
        let s = self.strings;
        let deep = self.deep_controls();
        let width = ui.available_width().max(if deep { 1120. } else { 690. });
        let max_seq = if store.is_empty() {
            0
        } else {
            store.row(store.len() - 1).0
        };
        let baseline_id = Id::new("event-table-initial-seq");
        let initial_seq = ui
            .ctx()
            .data_mut(|d| *d.get_temp_mut_or(baseline_id, max_seq));
        let animate_from = initial_seq.max(max_seq.saturating_sub(32));
        // Evict expired per-event enter springs so long-running sessions stay bounded in memory.
        let prev_id = Id::new("event-table-prev-animate-from");
        let prev_from = ui.ctx().data_mut(|d| {
            let slot = d.get_temp_mut_or(prev_id, animate_from);
            let old = *slot;
            *slot = animate_from;
            old
        });
        if animate_from > prev_from {
            let start = prev_from.max(animate_from.saturating_sub(64));
            for expired in start..=animate_from {
                Presence::forget(ui.ctx(), Id::new(("event-enter", expired)));
            }
        }

        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let h_scroll = width > avail_w + 1.;
        let v_height = (avail_h - theme::HEADER - if h_scroll { 12. } else { 0. }).max(theme::ROW);
        let total = store.len();
        let pad_rows = usize::from((total as f32 * theme::ROW) > v_height - theme::ROW);
        ScrollArea::horizontal()
            .id_salt("event-columns")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                let (r, _response) =
                    ui.allocate_exact_size(vec2(width, theme::HEADER), Sense::hover());
                c::table_header(ui, r);
                for (idx, (rect, label)) in columns(r, deep)
                    .into_iter()
                    .take(if deep { 8 } else { 5 })
                    .zip([
                        s.time,
                        s.source,
                        s.event_type,
                        s.path,
                        s.delta,
                        s.process,
                        s.requested,
                        s.elapsed,
                    ])
                    .enumerate()
                {
                    c::heading_cell(ui, rect, label, RIGHT_COL[idx]);
                }
                let follow =
                    self.monitor.follow && !store.paused() && !egui::Popup::is_any_open(ui.ctx());
                ScrollArea::vertical()
                    .id_salt("event-rows")
                    .max_height(v_height)
                    .auto_shrink([false, false])
                    .stick_to_bottom(follow)
                    .show_rows(ui, theme::ROW, total + pad_rows, |ui, range| {
                        for index in range {
                            if index >= total {
                                ui.allocate_exact_size(vec2(width, theme::ROW), Sense::hover());
                                continue;
                            }
                            let (seq, event) = store.row(index);
                            let spec = RowSpec {
                                strings: s,
                                seq,
                                event,
                                index,
                                width,
                                deep,
                                is_new: seq > animate_from,
                            };
                            ui.push_id(seq, |ui| row(ui, spec, out));
                        }
                    });
            });
    }
}
fn columns(r: Rect, deep: bool) -> [Rect; 8] {
    let mut x = r.left();
    [
        128.,
        92.,
        118.,
        r.width() - if deep { 803. } else { 453. },
        115.,
        170.,
        96.,
        84.,
    ]
    .map(|width| {
        let rect = Rect::from_min_size(Pos2::new(x, r.top()), vec2(width, r.height()));
        x += width;
        rect
    })
}

#[derive(Clone, Copy)]
struct RowSpec<'a> {
    strings: &'a Strings,
    seq: u64,
    event: &'a LiveEvent,
    index: usize,
    width: f32,
    deep: bool,
    is_new: bool,
}

fn paint_origin_cells(
    ui: &mut Ui,
    strings: &Strings,
    event: &LiveEvent,
    cols: &[Rect; 8],
) -> String {
    let pal = palette(ui.ctx());
    match &event.origin {
        Origin::Journal {
            volume,
            id,
            flags,
            replay,
            before,
            after,
            ..
        } => {
            super::cell(
                ui,
                cols[1],
                if *replay { strings.replay } else { "FSEvents" },
                pal.overlay,
                false,
            );
            if let Some(delta) = event.size_delta() {
                super::cell(
                    ui,
                    cols[4],
                    crate::browser::journal_bytes(delta),
                    match delta.cmp(&0) {
                        std::cmp::Ordering::Less => pal.red,
                        std::cmp::Ordering::Greater => pal.green,
                        std::cmp::Ordering::Equal => pal.overlay,
                    },
                    true,
                );
            }
            let size = |n: Option<u64>| n.map_or_else(|| "—".into(), |n| format!("{n} B"));
            format!(
                "FSEvents · {volume} · #{id} · {flags:#x}\n{} → {}",
                size(*before),
                size(*after)
            )
        }
        Origin::Deep(process) => {
            super::cell(ui, cols[1], "fs_usage", pal.overlay, false);
            let pid = process.pid.map_or_else(|| "?".into(), |id| id.to_string());
            let label = format!("{} ({pid})", process.name);
            c::cell_role(ui, cols[5], &label, pal.text, false, TextRole::Mono);
            if let Some(bytes) = process.io_bytes {
                super::cell(ui, cols[6], crate::browser::bytes(bytes), pal.subtext, true);
            }
            super::cell(
                ui,
                cols[7],
                format!("{} µs", process.elapsed_us),
                pal.subtext,
                true,
            );
            format!(
                "{} · {label} · TID {} · errno {} {}",
                process.syscall,
                process.thread_id,
                process.errno.map_or_else(|| "—".into(), |e| e.to_string()),
                if process.waited { "W" } else { "" }
            )
        }
    }
}

fn row(ui: &mut Ui, spec: RowSpec<'_>, out: &mut Vec<Op>) {
    let pal = palette(ui.ctx());
    let (rect, res) = ui.allocate_exact_size(vec2(spec.width, theme::ROW), Sense::click());
    let enter = Presence::item_enter(
        ui.ctx(),
        Id::new(("event-enter", spec.seq)),
        spec.is_new,
        10.,
    );
    super::row_bg(ui, rect, spec.index, false, res.hovered());
    if enter.flash() > 0.01 {
        let tint = pal.tone(tone(spec.event.kind)).bg;
        ui.painter()
            .rect_filled(rect, 0., tint.gamma_multiply(0.55 * enter.flash()));
    }
    let cols = columns(rect.translate(vec2(enter.slide_y, 0.)), spec.deep);
    let prev_opacity = ui.opacity();
    if enter.opacity < 0.999 {
        ui.multiply_opacity(enter.opacity);
    }
    let time = chrono::DateTime::from_timestamp_micros(spec.event.timestamp_us)
        .expect("native timestamp")
        .with_timezone(&chrono::Local);
    c::cell_role(
        ui,
        cols[0],
        time.format("%H:%M:%S%.6f"),
        pal.subtext,
        false,
        TextRole::MonoSmall,
    );
    c::badge_compact_at(
        ui,
        cols[2],
        title(spec.strings, spec.event.kind),
        tone(spec.event.kind),
    );
    let has_path = !spec.event.path.as_os_str().is_empty();
    let path = spec.event.path.to_string_lossy();
    let display = display_path(spec.event, spec.strings, &path);
    super::cell(ui, cols[3], display.as_ref(), pal.text, false);
    let detail = paint_origin_cells(ui, spec.strings, spec.event, &cols);
    ui.set_opacity(prev_opacity);
    if has_path {
        let open = super::show_context_popup(&res, |ui| {
            menu_body(ui, spec.strings, &spec.event.path, out);
        });
        super::record_context_menu(crate::commands::Panel::Events, &res, open, || {
            super::OpenContextTarget::Event(spec.event.path.clone())
        });
    }
    let exact = spec
        .event
        .size_delta()
        .map(|n| format!(" · {n:+} B"))
        .or_else(|| spec.event.process()?.io_bytes.map(|n| format!(" · {n} B")))
        .unwrap_or_default();
    c::tooltip(res, format!("{time}\n{path}\n{detail}{exact}"));
}

pub(super) fn menu_body(ui: &mut Ui, s: &Strings, path: &std::path::Path, out: &mut Vec<Op>) {
    ui.set_width(196.);
    ui.spacing_mut().item_spacing.y = 2.;
    for (icon, label, enabled, action) in [
        (
            c::Icon::Folder,
            s.reveal,
            path.is_absolute(),
            Action::Reveal as fn(_) -> _,
        ),
        (c::Icon::Search, s.search_path, true, Action::Search),
        (c::Icon::Copy, s.copy_event, true, Action::Copy),
    ] {
        if c::menu_item(
            ui,
            label,
            c::MenuItemSpec {
                icon: Some(icon),
                enabled,
                ..Default::default()
            },
        )
        .clicked()
        {
            send(out, action(path.to_owned()));
            ui.close();
        }
    }
}

#[cfg(all(test, not(debug_assertions)))]
#[test]
fn release_virtual_event_frames() {
    use std::{hint::black_box, time::Instant};
    let ctx = egui::Context::default();
    let look = theme::Look::default();
    ui_kit::fonts::install(&ctx, true).unwrap();
    theme::apply(&ctx, look, theme::Palette::new(true, look.accent));
    let mut store = EventStore::default();
    for id in 0..100_000 {
        store.push(LiveEvent {
            timestamp_us: 1_800_000_000_000_000 + id,
            kind: Kind::Modified,
            path: format!("/Users/fixture/目录 {}/sample {id}.txt", id % 37).into(),
            origin: Origin::Journal {
                volume: 1,
                id: id.cast_unsigned(),
                flags: 0x1000,
                replay: false,
                ext_id: 1,
                before: Some(2048),
                after: Some(4096),
            },
        });
    }
    let mut monitor = Monitor::default();
    monitor.follow = false;
    let view = View {
        monitor: &monitor,
        store: Some(&store),
        drops: 0,
        exporting: false,
        strings: &crate::i18n::EN,
    };
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(1240., 800.));
    let mut samples = vec![];
    for i in 0..121 {
        let input = egui::RawInput {
            screen_rect: Some(rect),
            time: Some(f64::from(i) / 120.),
            events: vec![
                egui::Event::PointerMoved(Pos2::new(420., 580.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -180.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..egui::RawInput::default()
        };
        let start = Instant::now();
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| view.show(ui, &mut vec![]));
        });
        let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
        assert!(black_box(jobs.len()) > 0);
        if i > 0 {
            samples.push(start.elapsed());
        }
    }
    samples.sort_unstable();
    println!(
        "100k event panel egui + tessellation n=120 median {:?} p95 {:?}",
        (samples[59] + samples[60]) / 2,
        samples[113]
    );
}
fn display_path<'a>(event: &LiveEvent, s: &Strings, path: &'a str) -> std::borrow::Cow<'a, str> {
    if !path.is_empty() {
        return path.into();
    }
    event.process().and_then(|p| p.descriptor).map_or_else(
        || std::borrow::Cow::Borrowed(s.no_path),
        |fd| std::borrow::Cow::Owned(format!("FD {fd} · {}", s.no_path)),
    )
}
