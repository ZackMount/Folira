use super::{Command, Op, View};
use crate::{
    app::sharing::{Action as A, Mode},
    browser::bytes,
};
use egui::{Align, Id, Layout, Rect, ScrollArea, Sense, Ui, vec2};
use ui_kit::{
    components as c,
    motion::{Presence, Spring},
    theme::{self, palette},
    tokens::{Space, TextRole, Tone},
};

fn edit(
    ui: &mut Ui,
    value: &str,
    secret: bool,
    action: impl FnOnce(String) -> A,
    out: &mut Vec<Op>,
) {
    let mut text = value.to_owned();
    if c::text_input(
        ui,
        &mut text,
        c::TextInputSpec {
            password: secret,
            monospace: true,
            ..c::TextInputSpec::new(ui.next_auto_id())
        },
    )
    .changed()
    {
        out.push(Op::Share(action(text)));
    }
}
fn qr(ui: &mut Ui, width: usize, modules: &[bool], scale_anim: f32, opacity: f32) {
    let scale = ui.ctx().pixels_per_point();
    let side = (width + 8) as f32;
    let cell = ((ui.available_width().min(210.) * scale / side)
        .floor()
        .max(1.))
        / scale;
    let full = side * cell;
    let (slot, _response) = ui.allocate_exact_size(egui::Vec2::splat(full), egui::Sense::hover());
    let drawn = egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(full * scale_anim));
    let scaled_cell = cell * scale_anim;
    let paint = ui.painter();
    paint.rect_filled(
        drawn,
        theme::Radius::CARD,
        theme::QR_PAPER.gamma_multiply(opacity),
    );
    let ink = theme::QR_INK.gamma_multiply(opacity);
    for (i, dark) in modules.iter().enumerate() {
        if *dark {
            let pos = drawn.min
                + egui::vec2((4 + i % width) as f32, (4 + i / width) as f32) * scaled_cell;
            paint.rect_filled(
                egui::Rect::from_min_size(pos, egui::Vec2::splat(scaled_cell)),
                0.,
                ink,
            );
        }
    }
}

#[derive(Clone)]
struct CachedShareSession {
    url: String,
    width: usize,
    modules: Vec<bool>,
}

fn live_share_reveal(
    ui: &mut Ui,
    server: Option<&fs_http::Server>,
    copy_tip: &str,
    out: &mut Vec<Op>,
) {
    let ctx = ui.ctx().clone();
    let cache_id = ui.id().with("http-qr-cache");
    if let Some(live) = server {
        ctx.data_mut(|d| {
            d.insert_temp(
                cache_id,
                CachedShareSession {
                    url: format!("http://{}/", live.address),
                    width: live.qr.width,
                    modules: live.qr.modules.clone(),
                },
            );
        });
    }
    let frame = Presence::appear_80(
        &ctx,
        ui.id().with("http-qr-presence"),
        server.is_some(),
        Spring::Smooth,
        10.,
    );
    if !frame.alive {
        if server.is_none() {
            ctx.data_mut(|d| d.remove::<CachedShareSession>(cache_id));
        }
        return;
    }
    let Some(cached) = ctx.data(|d| d.get_temp::<CachedShareSession>(cache_id)) else {
        return;
    };
    let qr_side = {
        let scale = ctx.pixels_per_point();
        let side = (cached.width + 8) as f32;
        let cell = ((ui.available_width().min(210.) * scale / side)
            .floor()
            .max(1.))
            / scale;
        side * cell
    };
    let full_h = Space::SM + theme::BUTTON + Space::SM + qr_side + Space::MD;
    let slot_h = (full_h * frame.progress).max(1.);
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), slot_h), Sense::hover());
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("http-qr-inner")
            .max_rect(
                Rect::from_min_size(slot.min, vec2(slot.width(), full_h))
                    .translate(vec2(0., frame.slide_y)),
            )
            .layout(Layout::top_down(Align::Min)),
    );
    let clip = if frame.progress < 0.999 {
        slot.intersect(ui.clip_rect())
    } else {
        ui.clip_rect()
    };
    inner.set_clip_rect(clip);
    inner.spacing_mut().item_spacing.y = Space::SM;
    inner.multiply_opacity(frame.opacity);
    if server.is_none() {
        let op = inner.opacity();
        inner.disable();
        inner.set_opacity(op);
    }
    inner.add_space(Space::SM);
    let url_color = palette(inner.ctx()).text;
    inner.horizontal(|ui| {
        ui.set_max_width(slot.width());
        if c::icon_button(ui, c::Icon::Copy, copy_tip, false).clicked() {
            out.push(Op::Share(A::Copy));
        }
        c::tooltip(c::truncate_mono(ui, &cached.url, url_color), &cached.url);
    });
    inner.vertical_centered(|ui| {
        qr(
            ui,
            cached.width,
            &cached.modules,
            frame.scale,
            frame.opacity,
        );
    });
}
pub(super) fn server(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let running = h.server.is_some();
    let panel_w = (ui.available_width() - 2.).floor().max(1.);
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(panel_w);
            ui.set_max_width(panel_w);
            c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                ui.set_width(ui.available_width());
                c::banner(ui, Tone::Warning, s.plain_http, None, false);
                if h.mode == Mode::None {
                    c::banner(ui, Tone::Danger, s.no_auth, None, false);
                }
                ui.horizontal(|ui| {
                    if c::button(
                        ui,
                        if running { s.stop_http } else { s.start_http },
                        c::ButtonSpec {
                            enabled: h.pending.is_none(),
                            ..c::ButtonSpec::variant(if running {
                                c::Variant::Danger
                            } else {
                                c::Variant::Primary
                            })
                        },
                    )
                    .clicked()
                    {
                        out.push(Op::Run(Command::ToggleHttpServer));
                    }
                    if h.mode == Mode::Pin {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !running
                                && c::icon_button(ui, c::Icon::Refresh, s.rotate, false).clicked()
                            {
                                out.push(Op::Share(A::Rotate));
                            }
                            c::badge(ui, format!("PIN  {}", h.pin), Tone::Accent);
                        });
                    }
                });
                live_share_reveal(ui, h.server.as_ref(), s.copy_url, out);
            });
            ui.add_enabled_ui(!running, |ui| {
                c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                    connection(v, ui, out);
                });
                c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                    folders(v, ui, out);
                });
            });
        });
}
fn connection(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    ui.set_width(ui.available_width());
    c::section_header(ui, s.network_auth, |ui| {
        if c::ghost(ui, s.detect).clicked() {
            out.push(Op::Share(A::Detect));
        }
    });
    c::key_value_row(ui, s.address, |ui| {
        edit(ui, &h.address, false, A::Address, out);
    });
    c::key_value_row(ui, s.port, |ui| {
        let mut port = u32::from(h.port);
        if c::numeric_input(ui, "http-port", &mut port, 1..=65535, 110.) {
            out.push(Op::Share(A::Port(port as u16)));
        }
    });
    let mut mode = h.mode;
    if c::segmented(
        ui,
        &mut mode,
        &[
            (Mode::Pin, "PIN"),
            (Mode::Basic, "Basic Auth"),
            (Mode::None, s.anonymous),
        ],
    ) {
        out.push(Op::Share(A::Mode(mode)));
    }
    if h.mode == Mode::Basic {
        c::key_value_row(ui, s.user_name, |ui| edit(ui, &h.user, false, A::User, out));
        c::key_value_row(ui, s.secret, |ui| {
            edit(ui, &h.password, true, A::Password, out);
        });
    }
}
fn folders(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let p = palette(ui.ctx());
    ui.set_width(ui.available_width());
    c::section_header(ui, s.shared_folders, |ui| {
        if c::secondary(ui, s.add_folder).clicked() {
            out.push(Op::Share(A::Pick));
        }
    });
    c::wrap_caption(ui, s.readonly_help, p.subtext);
    let mut enabled = h.upload;
    if c::switch(ui, &mut enabled, s.allow_writes).changed() {
        out.push(Op::Share(A::Upload(enabled)));
    }
    if enabled {
        c::key_value_row(ui, s.upload_cap, |ui| {
            let mut cap = h.cap;
            if c::numeric_input(ui, "http-cap", &mut cap, 1..=1_048_576, 120.) {
                out.push(Op::Share(A::Cap(cap)));
            }
        });
    }
    for (i, root) in h.roots.iter().enumerate() {
        let enter = Presence::item_enter(ui.ctx(), Id::new(("share-root", root.id)), true, 6.);
        ui.push_id(root.id, |ui| {
            ui.scope(|ui| {
                ui.multiply_opacity(enter.opacity);
                c::surface(ui, c::SurfaceKind::Card, Space::SM, |ui| {
                    let path = root.path().display().to_string();
                    c::tooltip(c::truncate_label(ui, &path, p.text), path);
                    edit(ui, &root.alias, false, |value| A::Alias(i, value), out);
                    ui.horizontal_wrapped(|ui| {
                        let mut write = root.allow_upload;
                        if c::switch(ui, &mut write, s.allow_writes).changed() {
                            out.push(Op::Share(A::Write(i, write)));
                        }
                        if c::button(ui, s.unshare, c::ButtonSpec::variant(c::Variant::Danger))
                            .clicked()
                        {
                            out.push(Op::Share(A::Remove(i)));
                        }
                    });
                });
            });
        });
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
pub(super) fn log(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = v.strings;
    let (active, count) = v.sharing.log.active();
    c::surface(ui, c::SurfaceKind::Canvas, Space::MD, |ui| {
        c::section_header(ui, s.live_transfers, |ui| {
            c::badge(ui, crate::browser::grouped(active.len()), Tone::Neutral);
        });
        if !active.is_empty() {
            let list_w = ui.available_width().max(1.);
            let text_color = palette(ui.ctx()).text;
            ScrollArea::vertical()
                .id_salt("active")
                .auto_shrink([false, false])
                .max_height(ui.available_height() * 0.36)
                .show(ui, |ui| {
                    ui.set_width(list_w);
                    ui.set_max_width(list_w);
                    for row in active {
                        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                            let inner_w = (list_w - Space::SM * 2. - 2.).max(1.);
                            ui.set_width(inner_w);
                            ui.set_max_width(inner_w);
                            let line = format!("{}  {}  {}", row.client_ip, row.method, row.path);
                            c::tooltip(c::truncate_mono(ui, &line, text_color), &line);
                            let n = row.bytes();
                            let speed = row.bytes_per_second() / 1e6;
                            let total = row
                                .total
                                .map_or_else(String::new, |t| format!(" / {}", bytes(t)));
                            let fraction = row.total.map_or(0., |t| crate::browser::fraction(n, t));
                            c::share_bar(
                                ui,
                                fraction,
                                22.,
                                Some(&format!("{}{total} · {speed:.2} MB/s", bytes(n))),
                            );
                        });
                    }
                });
        }
        ui.add_space(Space::XS);
        ui.separator();
        ui.add_space(Space::XS);
        c::section_header(ui, s.access_log, |ui| {
            if c::ghost(ui, s.clear).clicked() {
                out.push(Op::Share(A::Clear));
            }
        });
    });
    if count == 0 {
        c::empty_state(
            ui,
            c::Icon::Share,
            s.no_transfers,
            s.no_transfers_hint,
            None,
        );
        return;
    }
    history(v, ui, count);
}
fn history(v: &View, ui: &mut Ui, count: usize) {
    const RIGHT_COL: [bool; 6] = [false, false, false, false, true, false];
    let s = v.strings;
    let p = palette(ui.ctx());
    let width = ui.available_width().max(720.);
    ScrollArea::horizontal()
        .id_salt("log-columns")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            let (header, _response) =
                ui.allocate_exact_size(vec2(width, theme::HEADER), Sense::hover());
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
            ScrollArea::vertical()
                .id_salt("history")
                .auto_shrink([false, false])
                .show_rows(ui, theme::ROW, count, |ui, range| {
                    for (i, row) in range.clone().zip(v.sharing.log.recent(range)) {
                        let (r, res) =
                            ui.allocate_exact_size(vec2(width, theme::ROW), Sense::hover());
                        c::table_row(ui, r, i, res.hovered(), false);
                        let cols = columns(r);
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
                        let interrupted = row.outcome == fs_http::Outcome::Interrupted;
                        let tone = if interrupted || row.status >= 400 {
                            Tone::Danger
                        } else {
                            Tone::Success
                        };
                        let status = if interrupted {
                            s.interrupted.to_owned()
                        } else {
                            row.status.to_string()
                        };
                        c::badge_compact_at(ui, cols[3], &status, tone);
                        c::table_cell(ui, cols[4], bytes(row.bytes()), p.text, true);
                        c::table_cell(ui, cols[5], &row.path, p.text, false);
                        c::tooltip(
                            res,
                            format!("{} · {} · {} B", row.path, row.status, row.bytes()),
                        );
                    }
                });
        });
}
