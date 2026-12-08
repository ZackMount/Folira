use super::{Action, View, send, title, tone};
use crate::{app::navigation::EVENTS_PAGE_ROWS_KEY, browser::Op, i18n::Strings};
use egui::{Id, Pos2, Rect, ScrollArea, Sense, Ui, vec2};
use fs_events::{EventStore, LiveEvent, Origin};
use ui_kit::{
    components as c,
    motion::{Presence, ScalarTrack},
    theme::{self, palette},
    tokens::TextRole,
};
impl View<'_> {
    pub(super) fn table(&self, ui: &mut Ui, store: &EventStore, out: &mut Vec<Op>) {
        const RIGHT_COL: [bool; 8] = [false, false, false, false, true, false, true, true];
        let s = self.strings;
        let deep = self.deep_controls();
        let avail_w = ui.available_width().floor().max(1.);
        let width = avail_w.max(if deep { 1120. } else { 690. });
        let max_seq = if store.is_empty() {
            0
        } else {
            store.sequence(store.len() - 1)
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

        let avail_h = ui.available_height();
        let h_scroll = width > avail_w + 1.;
        let row_h = theme::row_height(ui.ctx());
        let header_h = theme::header_height(ui.ctx());
        let v_height = (avail_h - header_h - if h_scroll { 12. } else { 0. }).max(row_h);
        let h_id = ui.id().with("event-columns");
        let h_rect_key = h_id.with("rect");
        let prev_h_rect = ui.ctx().data(|d| d.get_temp::<Rect>(h_rect_key));
        let shift_dx = super::super::shift_horiz_delta(ui.ctx(), prev_h_rect);
        let mut h_area = ScrollArea::horizontal()
            .id_salt(h_id)
            .auto_shrink([false, false])
            .scroll_bar_visibility(if h_scroll {
                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
            } else {
                egui::scroll_area::ScrollBarVisibility::AlwaysHidden
            });
        if !h_scroll {
            h_area = h_area.horizontal_scroll_offset(0.);
        } else if shift_dx.abs() > 0.1
            && let Some(st) = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(h_id))
        {
            h_area = h_area
                .horizontal_scroll_offset((st.offset.x + shift_dx).clamp(0., width - avail_w));
        }
        let h_out = h_area.show(ui, |ui| {
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            let (r, _response) = ui.allocate_exact_size(vec2(width, header_h), Sense::hover());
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
            self.event_rows(ui, store, (width, v_height), deep, animate_from, out);
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(h_rect_key, h_out.inner_rect));
    }
    fn event_rows(
        &self,
        ui: &mut Ui,
        store: &EventStore,
        (width, v_height): (f32, f32),
        deep: bool,
        animate_from: u64,
        out: &mut Vec<Op>,
    ) {
        let row_h = theme::row_height(ui.ctx());
        let total = store.len();
        let pad_rows = usize::from((total as f32 * row_h) > v_height - row_h);
        let follow = self.monitor.follow && !store.paused() && !egui::Popup::is_any_open(ui.ctx());
        let v_id = ui.id().with("event-rows");
        let spring_id = v_id.with("scroll-spring");
        let v_metrics_key = v_id.with("metrics");
        let metrics = super::super::ScrollMetrics::load(ui.ctx(), v_metrics_key, v_height);
        if follow {
            ScalarTrack::cancel_scroll_spring(ui.ctx(), spring_id);
        } else {
            super::super::cancel_scroll_on_manual_input(
                ui.ctx(),
                spring_id,
                metrics.rect,
                self.monitor.scroll_row.is_some(),
            );
        }
        let selected_idx = find_seq_index(store, self.monitor.selected_seq);
        if let Some(target_row) = self.monitor.scroll_row {
            super::super::chase_row_scroll(ui.ctx(), v_id, spring_id, metrics, target_row, row_h);
            send(out, Action::Scrolled);
        }
        let mut v_area = ScrollArea::vertical()
            .id_salt(v_id)
            .max_height(v_height)
            .auto_shrink([false, false])
            .stick_to_bottom(follow);
        let max_scroll = ((total + pad_rows) as f32 * row_h - metrics.viewport).max(0.);
        if !follow
            && let Some(off) = super::super::step_row_scroll(
                ui.ctx(),
                v_id,
                spring_id,
                self.monitor.scroll_row.or(selected_idx),
                row_h,
                metrics.viewport,
                max_scroll,
            )
        {
            v_area = v_area.vertical_scroll_offset(off);
        }
        let v_out = v_area.show_rows(ui, row_h, total + pad_rows, |ui, range| {
            let real_end = range.end.min(total);
            let visible = range.start.min(real_end)..real_end;
            c::list_backdrop(
                ui,
                v_id,
                &c::ListBackdrop {
                    left: ui.cursor().left(),
                    first_row_top: ui.cursor().top(),
                    first_row_index: range.start,
                    width,
                    row_h,
                    visible,
                    primary: selected_idx,
                    active_focus: self.focused,
                },
            );
            for index in range {
                if index >= total {
                    if ui
                        .allocate_exact_size(vec2(width, row_h), Sense::click())
                        .1
                        .clicked()
                    {
                        send(out, Action::Select(None));
                    }
                    continue;
                }
                let (seq, event) = store.row(index);
                let spec = RowSpec {
                    strings: self.strings,
                    seq,
                    event: &event,
                    width,
                    deep,
                    is_new: seq > animate_from,
                    selection: if self.monitor.selected_seq == Some(seq) {
                        if self.focused {
                            RowSelection::Active
                        } else {
                            RowSelection::Muted
                        }
                    } else {
                        RowSelection::None
                    },
                };
                ui.push_id(seq, |ui| row(ui, spec, out));
            }
        });
        let page_rows = ((v_out.inner_rect.height() / row_h).floor() as usize).max(1);
        super::super::ScrollMetrics {
            offset: v_out.state.offset.y,
            viewport: v_out.inner_rect.height(),
            rect: v_out.inner_rect,
        }
        .store(ui.ctx(), v_metrics_key);
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::new(EVENTS_PAGE_ROWS_KEY), page_rows));
    }
}

fn find_seq_index(store: &EventStore, target: Option<u64>) -> Option<usize> {
    let seq = target?;
    let mut lo = 0usize;
    let mut hi = store.len();
    while lo < hi {
        let mid = usize::midpoint(lo, hi);
        match store.sequence(mid).cmp(&seq) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Some(mid),
        }
    }
    None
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowSelection {
    None,
    Muted,
    Active,
}

#[derive(Clone, Copy)]
struct RowSpec<'a> {
    strings: &'a Strings,
    seq: u64,
    event: &'a LiveEvent,
    width: f32,
    deep: bool,
    is_new: bool,
    selection: RowSelection,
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
            super::super::cell(
                ui,
                cols[1],
                if *replay { strings.replay } else { "FSEvents" },
                pal.overlay,
                false,
            );
            if let Some(delta) = event.size_delta() {
                super::super::cell(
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
            super::super::cell(ui, cols[1], "fs_usage", pal.overlay, false);
            let pid = process.pid.map_or_else(|| "?".into(), |id| id.to_string());
            let label = format!("{} ({pid})", process.name);
            c::cell_role(ui, cols[5], &label, pal.text, false, TextRole::Mono);
            if let Some(bytes) = process.io_bytes {
                super::super::cell(ui, cols[6], crate::browser::bytes(bytes), pal.subtext, true);
            }
            super::super::cell(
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
    let row_h = theme::row_height(ui.ctx());
    let (rect, res) = ui.allocate_exact_size(vec2(spec.width, row_h), Sense::click());
    let enter = Presence::item_enter(
        ui.ctx(),
        Id::new(("event-enter", spec.seq)),
        spec.is_new,
        10.,
    );
    super::super::row_overlay(
        ui,
        rect,
        false,
        res.hovered() && spec.selection == RowSelection::None,
        spec.selection == RowSelection::Active,
    );
    if res.clicked() {
        send(out, Action::Select(Some(spec.seq)));
    }
    if res.double_clicked() && spec.event.path.is_absolute() {
        send(out, Action::Reveal(spec.event.path.clone()));
    }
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
    super::super::cell(ui, cols[3], display.as_ref(), pal.text, false);
    let detail = paint_origin_cells(ui, spec.strings, spec.event, &cols);
    ui.set_opacity(prev_opacity);
    if has_path {
        let open = super::super::show_context_popup(&res, |ui| {
            menu_body(ui, spec.strings, &spec.event.path, out);
        });
        super::super::record_context_menu(crate::commands::Panel::Events, &res, open, || {
            super::super::OpenContextTarget::Event(spec.event.path.clone())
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

pub(in crate::panels) fn menu_body(
    ui: &mut Ui,
    s: &Strings,
    path: &std::path::Path,
    out: &mut Vec<Op>,
) {
    let menu_w = [s.reveal, s.search_path, s.copy_event]
        .into_iter()
        .map(|lbl| {
            ui_kit::text::measure_line(ui.ctx(), lbl, TextRole::Body, false)
                .width_pt
                .ceil()
                + 48.
        })
        .fold(196_f32, f32::max)
        .min(320.);
    ui.set_width(menu_w);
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
    use super::{Kind, Monitor, PanelFocus};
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
        focused: false,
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
            egui::CentralPanel::default()
                .show(ctx, |ui| view.show(ui, PanelFocus::default(), &mut vec![]));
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
