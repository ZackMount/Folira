use super::super::{Op, ScrollMetrics, View, row_overlay, shift_horiz_delta};
use crate::{app::sharing::Action as A, browser::bytes, commands::Panel};
use egui::{Id, Rect, ScrollArea, Sense, Ui, vec2};
use ui_kit::{
    components as c,
    motion::{Presence, ScalarTrack},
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
        c::animated_reveal(ui, "http-active-transfers", !active.is_empty(), |ui| {
            let list_w = ui.available_width().max(1.);
            let text_color = palette(ui.ctx()).text;
            ScrollArea::vertical()
                .id_salt("active")
                .auto_shrink([false, false])
                .max_height((ui.available_height() * 0.36).max(80.))
                .show(ui, |ui| {
                    ui.set_width(list_w);
                    ui.set_max_width(list_w);
                    for row in &active {
                        let enter = Presence::item_enter(
                            ui.ctx(),
                            Id::new(("http-active-enter", row.id)),
                            true,
                            6.,
                        );
                        ui.push_id(row.id, |ui| {
                            ui.scope(|ui| {
                                ui.multiply_opacity(enter.opacity);
                                c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                                    let inner_w = (list_w - Space::SM * 2. - 2.).max(1.);
                                    ui.set_width(inner_w);
                                    ui.set_max_width(inner_w);
                                    let line =
                                        format!("{}  {}  {}", row.client_ip, row.method, row.path);
                                    c::tooltip(c::truncate_mono(ui, &line, text_color), &line);
                                    let n = row.bytes();
                                    let speed =
                                        bytes(row.bytes_per_second().round().max(0.) as u64);
                                    let total = row
                                        .total
                                        .map_or_else(String::new, |t| format!(" / {}", bytes(t)));
                                    let fraction =
                                        row.total.map_or(0., |t| crate::browser::fraction(n, t));
                                    c::share_bar(
                                        ui,
                                        fraction,
                                        22.,
                                        Some(&format!("{}{total} · {speed}/s", bytes(n))),
                                    );
                                });
                            });
                        });
                    }
                });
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

    if count == 0 {
        state.selected_id = None;
        ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
        c::empty_state(
            ui,
            c::Icon::Share,
            s.no_transfers,
            s.no_transfers_hint,
            None,
        );
        return;
    }

    let focused = v.focus.active_panel == Some(Panel::Transfers);
    history(v, ui, count, focused, &mut state);
    ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
}

fn history(v: &View, ui: &mut Ui, count: usize, focused: bool, state: &mut LogViewState) {
    const RIGHT_COL: [bool; 6] = [false, false, false, false, true, false];
    let s = v.strings;
    let latest_id = v.sharing.log.recent(0..1).first().map_or(0, |r| r.id);
    let animate_from = track_log_animation_window(ui.ctx(), latest_id);

    let avail_w = ui.available_width().floor().max(1.);
    let avail_h = ui.available_height();
    let width = avail_w.max(720.);
    let h_scroll = width > avail_w + 1.;
    let header_h = theme::header_height(ui.ctx());
    let row_h = theme::row_height(ui.ctx());
    let v_height = (avail_h - header_h - if h_scroll { 12. } else { 0. }).max(row_h);
    let h_id = ui.id().with("log-columns");
    let h_rect_key = h_id.with("rect");
    let prev_h_rect = ui.ctx().data(|d| d.get_temp::<Rect>(h_rect_key));
    let shift_dx = shift_horiz_delta(ui.ctx(), prev_h_rect);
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
        h_area =
            h_area.horizontal_scroll_offset((st.offset.x + shift_dx).clamp(0., width - avail_w));
    }
    let h_out = h_area.show(ui, |ui| {
        ui.set_min_width(width);
        ui.spacing_mut().item_spacing.y = 0.;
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
            (width, v_height),
            animate_from,
            focused,
            state,
        );
    });
    ui.ctx()
        .data_mut(|d| d.insert_temp(h_rect_key, h_out.inner_rect));
}

fn track_log_animation_window(ctx: &egui::Context, latest_id: u64) -> u64 {
    let baseline_id = Id::new("http-log-initial-id");
    let initial_id = ctx.data_mut(|d| *d.get_temp_mut_or(baseline_id, latest_id));
    let animate_from = initial_id.max(latest_id.saturating_sub(32));
    let prev_id = Id::new("http-log-prev-animate-from");
    let prev_from = ctx.data_mut(|d| {
        let slot = d.get_temp_mut_or(prev_id, animate_from);
        let old = *slot;
        *slot = animate_from;
        old
    });
    if animate_from > prev_from {
        let start = prev_from.max(animate_from.saturating_sub(64));
        for expired in start..=animate_from {
            Presence::forget(ctx, Id::new(("http-log-enter", expired)));
        }
    }
    animate_from
}

fn prepare_history_scroll(
    ui: &Ui,
    v_id: Id,
    v_height: f32,
    state: &mut LogViewState,
) -> (ScrollArea, Option<f64>) {
    let row_h = theme::row_height(ui.ctx());
    let spring_id = v_id.with("scroll-spring");
    let metrics = ScrollMetrics::load(ui.ctx(), v_id.with("metrics"), v_height);
    let user_scrolled_down = state.follow
        && metrics.rect.is_positive()
        && ui.ctx().input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| metrics.rect.contains(p))
                && (i.smooth_scroll_delta.y < -0.5 || i.raw_scroll_delta.y < -0.5)
        });
    if user_scrolled_down {
        state.follow = false;
        state.follow_jump = false;
        ScalarTrack::cancel_scroll_spring(ui.ctx(), spring_id);
    }
    let v_area = ScrollArea::vertical()
        .id_salt(v_id)
        .max_height(v_height)
        .auto_shrink([false, false]);
    let mut explicit_offset = None;
    if state.follow {
        if state.follow_jump {
            if metrics.offset <= 1. {
                ScalarTrack::cancel_scroll_spring(ui.ctx(), spring_id);
                explicit_offset = Some(0.);
                state.follow_jump = false;
            } else {
                if ScalarTrack::scroll_spring_target(ui.ctx(), spring_id)
                    .is_none_or(|t| t.abs() > 0.5)
                {
                    ScalarTrack::chase_scroll(
                        ui.ctx(),
                        spring_id,
                        metrics.offset,
                        0.,
                        f64::from((metrics.viewport * 2.5).max(row_h * 20.)),
                    );
                }
                if let Some(off) = ScalarTrack::step_scroll_spring(ui.ctx(), spring_id) {
                    let clamped = off.max(0.);
                    explicit_offset = Some(clamped);
                    if clamped <= 1. {
                        state.follow_jump = false;
                    }
                } else {
                    explicit_offset = Some(0.);
                    state.follow_jump = false;
                }
            }
        } else if metrics.offset > 2. {
            if ui.ctx().input(|i| i.pointer.primary_down()) {
                state.follow = false;
            } else {
                explicit_offset = Some(0.);
            }
        }
    }
    (v_area, explicit_offset)
}

fn history_rows(
    v: &View,
    ui: &mut Ui,
    count: usize,
    (width, v_height): (f32, f32),
    animate_from: u64,
    focused: bool,
    state: &mut LogViewState,
) {
    let row_h = theme::row_height(ui.ctx());
    let v_id = ui.id().with("history");
    let metrics_key = v_id.with("metrics");
    let (v_area, explicit_offset) = prepare_history_scroll(ui, v_id, v_height, state);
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
            c::list_backdrop(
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
                        is_new: row.id > animate_from,
                        selected: selected_idx == Some(idx),
                        focused,
                    },
                    state,
                );
            }
        },
    );
    ScrollMetrics {
        offset: v_out.offset,
        viewport: v_out.inner_rect.height(),
        rect: v_out.inner_rect,
    }
    .store(ui.ctx(), metrics_key);
}

#[derive(Clone, Copy)]
struct LogRowSpec<'a> {
    strings: &'a crate::i18n::Strings,
    row: &'a fs_http::Record,
    width: f32,
    row_h: f32,
    is_new: bool,
    selected: bool,
    focused: bool,
}

fn paint_log_row(ui: &mut Ui, spec: LogRowSpec<'_>, state: &mut LogViewState) {
    let LogRowSpec {
        strings: s,
        row,
        width,
        row_h,
        is_new,
        selected,
        focused,
    } = spec;
    let p = palette(ui.ctx());
    let (r, res) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
    let enter = Presence::item_enter(ui.ctx(), Id::new(("http-log-enter", row.id)), is_new, 10.);
    row_overlay(
        ui,
        r,
        false,
        res.hovered() && !selected,
        selected && focused,
    );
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
    if enter.flash() > 0.01 {
        let tint = p.tone(tone).bg;
        ui.painter()
            .rect_filled(r, 0., tint.gamma_multiply(0.55 * enter.flash()));
    }
    let cols = columns(r.translate(vec2(enter.slide_y, 0.)));
    let prev_opacity = ui.opacity();
    if enter.opacity < 0.999 {
        ui.multiply_opacity(enter.opacity);
    }
    let time: chrono::DateTime<chrono::Local> = row.started_at.into();
    c::cell_role(
        ui,
        cols[0],
        time.format("%H:%M:%S"),
        p.subtext,
        false,
        TextRole::Mono,
    );
    c::cell_role(ui, cols[1], row.client_ip, p.text, false, TextRole::Mono);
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
    ui.set_opacity(prev_opacity);
    c::tooltip(
        res,
        format!("{} · {} · {} B", row.path, row.status, row.bytes()),
    );
}
