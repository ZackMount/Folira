use super::super::{Op, ScrollMetrics, View};
use crate::{app::sharing::Action as A, browser::bytes, commands::Panel};
use egui::{Rect, ScrollArea, Sense, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::{Space, TextRole, Tone},
};

#[derive(Clone, Copy)]
struct LogViewState {
    follow: bool,
    follow_jump: bool,
    selected_id: Option<u64>,
}

impl Default for LogViewState {
    fn default() -> Self {
        Self {
            follow: true,
            follow_jump: true,
            selected_id: None,
        }
    }
}

fn columns(rect: Rect) -> [Rect; 6] {
    let mut x = rect.left();
    [82., 140., 78., 104., 117., rect.width() - 521.].map(|w| {
        let cell = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height()));
        x += w;
        cell
    })
}

pub(in crate::panels) fn log(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = v.strings;
    let (active, count) = v.sharing.log.active();
    let state_id = ui.id().with("http-log-view-state");
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<LogViewState>(state_id))
        .unwrap_or_default();

    c::surface(ui, c::SurfaceKind::Canvas, Space::MD, |ui| {
        c::section_header(ui, s.live_transfers, |ui| {
            c::badge(ui, crate::browser::grouped(active.len()), Tone::Neutral);
        });
        let list_w = ui.available_width().max(1.);
        let text_color = palette(ui.ctx()).text;
        ScrollArea::vertical()
            .id_salt("active")
            .auto_shrink([false, true])
            .max_height((ui.available_height() * 0.36).max(80.))
            .show(ui, |ui| {
                ui.set_width(list_w);
                c::animated_rows(
                    ui,
                    "active-rows",
                    active.iter().map(|row| row.id),
                    true,
                    |ui, index| {
                        let row = &active[index];
                        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                            let inner_w = (list_w - Space::SM * 2. - 2.).max(1.);
                            ui.set_width(inner_w);
                            ui.set_max_width(inner_w);
                            let line = format!("{}  {}  {}", row.client_ip, row.method, row.path);
                            c::tooltip(c::truncate_mono(ui, &line, text_color), &line);
                            let n = row.bytes();
                            let speed = bytes(row.bytes_per_second().round().max(0.) as u64);
                            let total = row
                                .total
                                .map_or_else(String::new, |t| format!(" / {}", bytes(t)));
                            let fraction = row.total.map_or(0., |t| crate::browser::fraction(n, t));
                            c::share_bar(
                                ui,
                                fraction,
                                22.,
                                Some(&format!("{}{total} · {speed}/s", bytes(n))),
                            );
                        });
                    },
                );
            });
        ui.add_space(Space::XS);
        ui.separator();
        ui.add_space(Space::XS);
        c::section_header(ui, s.access_log, |ui| {
            if c::ghost(ui, s.clear).clicked() {
                state.selected_id = None;
                out.push(Op::Share(A::Clear));
            }
            if c::pill(ui, s.follow, state.follow).clicked() {
                state.follow = !state.follow;
                state.follow_jump = state.follow;
                if state.follow {
                    state.selected_id = None;
                }
            }
        });
    });

    let bounds = ui.available_rect_before_wrap();
    c::animated_list(ui, ui.id().with("log-body-stage"), bounds, |ui| {
        if count == 0 {
            state.selected_id = None;
            c::empty_state(
                ui,
                c::Icon::Share,
                s.no_transfers,
                s.no_transfers_hint,
                None,
            );
        } else {
            let focused = v.focus.active_panel == Some(Panel::Transfers);
            history(v, ui, count, focused, &mut state);
        }
        (u64::from(count > 0), ())
    });
    ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
}

fn history(v: &View, ui: &mut Ui, count: usize, focused: bool, state: &mut LogViewState) {
    const RIGHT_COL: [bool; 6] = [false, false, false, false, true, false];
    let s = v.strings;
    let latest_id = v.sharing.log.recent(0..1).first().map_or(0, |r| r.id);
    let arrivals = c::RowArrivals::new(ui.ctx(), ui.id().with("log-arrivals"), latest_id);

    let table = c::TableViewport::new(ui, "log-columns", 720.);
    let width = table.width;
    let header_h = theme::header_height(ui.ctx());
    table.show(ui, 0., true, |ui| {
        let (header, _response) = ui.allocate_exact_size(vec2(width, header_h), Sense::hover());
        c::table_header(ui, header);
        for (idx, (r, label)) in columns(header)
            .into_iter()
            .zip([
                s.time,
                s.client,
                s.method,
                s.response_code,
                s.transferred,
                s.path,
            ])
            .enumerate()
        {
            c::heading_cell(ui, r, label, RIGHT_COL[idx]);
        }
        history_rows(
            v,
            ui,
            count,
            (width, table.body_height),
            arrivals,
            focused,
            state,
        );
    });
}

fn history_rows(
    v: &View,
    ui: &mut Ui,
    count: usize,
    (width, v_height): (f32, f32),
    arrivals: c::RowArrivals,
    focused: bool,
    state: &mut LogViewState,
) {
    let row_h = theme::row_height(ui.ctx());
    let v_id = ui.id().with("history");
    let metrics_key = v_id.with("metrics");
    let metrics = ScrollMetrics::load(ui.ctx(), metrics_key, v_height);
    let max_scroll = (count as f64 * f64::from(row_h) - f64::from(metrics.viewport)).max(0.);
    let tracking = metrics.follow(
        ui.ctx(),
        v_id,
        state.follow.then_some(c::FollowEdge::Top),
        state.follow_jump,
        max_scroll,
        row_h,
    );
    if tracking.stopped {
        state.follow = false;
    }
    if tracking.stopped || tracking.reached {
        state.follow_jump = false;
    }
    let v_area = ScrollArea::vertical()
        .id_salt(v_id)
        .max_height(v_height)
        .auto_shrink([false, false]);
    let explicit_offset = tracking.offset;
    let v_out = c::show_virtual_rows(
        v_area,
        ui,
        v_id,
        row_h,
        count,
        explicit_offset,
        |ui, range| {
            let rows = v.sharing.log.recent(range.clone());
            let selected_idx = state.selected_id.and_then(|sel| {
                rows.iter()
                    .position(|r| r.id == sel)
                    .map(|o| range.start + o)
            });
            let backdrop_stroke = c::list_backdrop(
                ui,
                v_id,
                &c::ListBackdrop {
                    left: ui.cursor().left(),
                    first_row_top: ui.cursor().top(),
                    first_row_index: range.start,
                    width,
                    row_h,
                    visible: range.clone(),
                    primary: selected_idx,
                    active_focus: focused,
                },
            );
            for (idx, row) in range.zip(rows) {
                paint_log_row(
                    ui,
                    LogRowSpec {
                        strings: v.strings,
                        row: &row,
                        width,
                        row_h,
                        arrivals,
                        selected: selected_idx == Some(idx),
                    },
                    state,
                );
            }
            if let Some(stroke) = backdrop_stroke {
                stroke.paint(ui.painter());
            }
        },
    );
    v_out.store_metrics(ui.ctx(), metrics_key);
}

#[derive(Clone, Copy)]
struct LogRowSpec<'a> {
    strings: &'a crate::i18n::Strings,
    row: &'a fs_http::Record,
    width: f32,
    row_h: f32,
    arrivals: c::RowArrivals,
    selected: bool,
}

fn paint_log_row(ui: &mut Ui, spec: LogRowSpec<'_>, state: &mut LogViewState) {
    let LogRowSpec {
        strings: s,
        row,
        width,
        row_h,
        arrivals,
        selected,
    } = spec;
    let p = palette(ui.ctx());
    let (_, res) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
    if res.clicked() {
        state.selected_id = Some(row.id);
        state.follow = false;
        state.follow_jump = false;
    }
    let interrupted = row.outcome == fs_http::Outcome::Interrupted;
    let tone = if interrupted || row.status >= 400 {
        Tone::Danger
    } else {
        Tone::Success
    };
    arrivals.show(ui, row.id, &res, selected, tone, |ui, rect| {
        let cols = columns(rect);
        let time: chrono::DateTime<chrono::Local> = row.started_at.into();
        c::cell_role(
            ui,
            cols[0],
            time.format("%H:%M:%S").to_string(),
            p.subtext,
            false,
            TextRole::Mono,
        );
        c::cell_role(
            ui,
            cols[1],
            row.client_ip.to_string(),
            p.text,
            false,
            TextRole::Mono,
        );
        c::cell_role(
            ui,
            cols[2],
            &row.method,
            p.subtext,
            false,
            TextRole::MonoSmall,
        );
        let status = if interrupted {
            s.interrupted.to_owned()
        } else {
            row.status.to_string()
        };
        c::badge_compact_at(ui, cols[3], &status, tone);
        c::table_cell(ui, cols[4], bytes(row.bytes()), p.text, true);
        c::table_cell(ui, cols[5], &row.path, p.text, false);
    });
    c::tooltip(
        res,
        format!("{} · {} · {} B", row.path, row.status, row.bytes()),
    );
}
