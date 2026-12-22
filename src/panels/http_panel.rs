mod live;
mod log;

pub(super) use log::log;

use super::{Command, Op, View};
use crate::{
    app::{
        navigation::{ControlSlots, panel_control_slots_key},
        sharing::{Action as A, Mode, ShareLimit},
    },
    commands::Panel,
};
use egui::{Rect, ScrollArea, Ui, vec2};
use live::{live_share_reveal, pin_controls};
use std::time::Duration;
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::{Space, Tone},
};

fn format_remaining(rem: Duration) -> String {
    let secs = rem.as_secs();
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{s:02}")
    } else {
        format!("{mins:02}:{s:02}")
    }
}

fn edit(
    ui: &mut Ui,
    value: &str,
    secret: bool,
    action: impl FnOnce(String) -> A,
    out: &mut Vec<Op>,
) -> egui::Response {
    let mut text = value.to_owned();
    let res = c::text_input(
        ui,
        &mut text,
        c::TextInputSpec {
            password: secret,
            monospace: true,
            ..c::TextInputSpec::new(ui.next_auto_id())
        },
    );
    if res.changed() {
        out.push(Op::Share(action(text)));
    }
    res
}

pub(super) fn server(v: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let running = h.server.is_some();
    let panel_w = (ui.available_width() - 10.).floor().max(1.);
    let mut slots = ControlSlots::default();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                .show(ui, |ui| {
                    ui.set_width(panel_w);
                    ui.set_max_width(panel_w);
                    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                        ui.set_width(ui.available_width());
                        c::banner(ui, Tone::Warning, s.plain_http, None, false);
                        c::animated_reveal(ui, "http-no-auth-banner", h.mode == Mode::None, |ui| {
                            c::banner(ui, Tone::Danger, s.no_auth, None, false);
                        });
                        ui.horizontal(|ui| {
                            let can_toggle = h.pending.is_none() && !h.starting;
                            let toggle_btn = c::button(
                                ui,
                                if running { s.stop_http } else { s.start_http },
                                c::ButtonSpec {
                                    enabled: can_toggle,
                                    ..c::ButtonSpec::variant(if running {
                                        c::Variant::Danger
                                    } else {
                                        c::Variant::Primary
                                    })
                                },
                            );
                            let act = v.control_slot(
                                ui,
                                Panel::Server,
                                &mut slots,
                                toggle_btn.rect,
                                theme::Radius::CONTROL,
                            );
                            if can_toggle && (toggle_btn.clicked() || act) {
                                out.push(Op::Run(Command::ToggleHttpServer));
                            }
                            if let Some(rem) = h.remaining() {
                                let tone = if rem.as_secs() <= 60 {
                                    Tone::Warning
                                } else {
                                    Tone::Info
                                };
                                c::badge(ui, format_remaining(rem), tone);
                            }
                            pin_controls(v, ui, &mut slots, out);
                        });
                        live_share_reveal(v, ui, &mut slots, out);
                    });
                    ui.add_enabled_ui(!running, |ui| {
                        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                            connection(v, ui, &mut slots, !running, out);
                        });
                        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                            folders(v, ui, &mut slots, !running, out);
                        });
                    });
                });
        });
    ui.ctx()
        .data_mut(|d| d.insert_temp(panel_control_slots_key(Panel::Server), slots));
}

const DURATION_OPTIONS: [ShareLimit; 5] = [
    ShareLimit::Minutes10,
    ShareLimit::Minutes30,
    ShareLimit::Minutes60,
    ShareLimit::Custom,
    ShareLimit::Unlimited,
];

fn duration_label(limit: ShareLimit, s: &crate::i18n::Strings) -> String {
    match limit {
        ShareLimit::Minutes10 => format!("10 {}", s.share_minutes_short),
        ShareLimit::Minutes30 => format!("30 {}", s.share_minutes_short),
        ShareLimit::Minutes60 => format!("60 {}", s.share_minutes_short),
        ShareLimit::Custom => s.share_duration_custom.to_owned(),
        ShareLimit::Unlimited => s.share_duration_unlimited.to_owned(),
    }
}

fn duration_controls(
    v: &View<'_>,
    ui: &mut Ui,
    slots: &mut ControlSlots,
    editable: bool,
    out: &mut Vec<Op>,
) {
    let h = v.sharing;
    let s = v.strings;
    let popup_id = ui.make_persistent_id("http-duration-popup");
    let is_open = editable && egui::Popup::is_id_open(ui.ctx(), popup_id);
    if !editable && egui::Popup::is_id_open(ui.ctx(), popup_id) {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    let current_label = duration_label(h.limit, s);

    c::key_value_row(ui, s.share_duration, |ui| {
        let button = c::select_button(ui, &current_label, is_open, 124.);
        let act = editable
            && v.control_slot(
                ui,
                Panel::Server,
                slots,
                button.rect,
                theme::Radius::CONTROL,
            );
        if editable {
            let (chosen, _) = c::select_popup(
                ui,
                &button,
                popup_id,
                act,
                Some(DURATION_OPTIONS.len() - 1),
                || {
                    DURATION_OPTIONS
                        .into_iter()
                        .map(|option| (option, duration_label(option, s), Some(h.limit == option)))
                        .collect()
                },
            );
            if let Some(limit) = chosen {
                out.push(Op::Share(A::Limit(limit)));
            }
        }
    });
    c::animated_reveal(
        ui,
        "http-custom-duration",
        h.limit == ShareLimit::Custom,
        |ui| {
            c::key_value_row(ui, s.share_duration_minutes, |ui| {
                let mut mins = h.custom_minutes;
                let (res, mins_changed) =
                    c::numeric_input_response(ui, "http-duration-mins", &mut mins, 1..=1440, 110.);
                if mins_changed {
                    out.push(Op::Share(A::CustomMinutes(mins)));
                }
                if editable && h.limit == ShareLimit::Custom {
                    v.control_text_slot(ui, Panel::Server, slots, &res);
                }
            });
        },
    );
}

fn connection(
    v: &View<'_>,
    ui: &mut Ui,
    slots: &mut ControlSlots,
    editable: bool,
    out: &mut Vec<Op>,
) {
    let h = v.sharing;
    let s = v.strings;
    ui.set_width(ui.available_width());
    c::section_header(ui, s.network_auth, |ui| {
        let det = c::ghost(ui, s.detect);
        let det_act =
            editable && v.control_slot(ui, Panel::Server, slots, det.rect, theme::Radius::CONTROL);
        if det.clicked() || det_act {
            out.push(Op::Share(A::Detect));
        }
    });
    c::key_value_row(ui, s.address, |ui| {
        let res = edit(ui, &h.address, false, A::Address, out);
        if editable {
            v.control_text_slot(ui, Panel::Server, slots, &res);
        }
    });
    c::key_value_row(ui, s.port, |ui| {
        let mut port = u32::from(h.port);
        let (res, changed) = c::numeric_input_response(ui, "http-port", &mut port, 1..=65535, 110.);
        if changed {
            out.push(Op::Share(A::Port(port as u16)));
        }
        if editable {
            v.control_text_slot(ui, Panel::Server, slots, &res);
        }
    });
    duration_controls(v, ui, slots, editable, out);
    let mut mode = h.mode;
    let seg_start = ui.cursor().min;
    let seg_changed = c::segmented(
        ui,
        &mut mode,
        &[
            (Mode::Pin, "PIN"),
            (Mode::Basic, "Basic Auth"),
            (Mode::None, s.anonymous),
        ],
    );
    let seg_h = (ui.cursor().top() - seg_start.y - ui.spacing().item_spacing.y).max(theme::BUTTON);
    let seg_rect = Rect::from_min_size(seg_start, vec2(ui.available_width(), seg_h));
    let seg_act =
        editable && v.control_slot(ui, Panel::Server, slots, seg_rect, theme::Radius::CONTROL);
    if seg_changed {
        out.push(Op::Share(A::Mode(mode)));
    } else if seg_act {
        let next = match h.mode {
            Mode::Pin => Mode::Basic,
            Mode::Basic => Mode::None,
            Mode::None => Mode::Pin,
        };
        out.push(Op::Share(A::Mode(next)));
    }
    c::animated_reveal(ui, "http-basic-auth-fields", h.mode == Mode::Basic, |ui| {
        c::key_value_row(ui, s.user_name, |ui| {
            let res = edit(ui, &h.user, false, A::User, out);
            if editable && h.mode == Mode::Basic {
                v.control_text_slot(ui, Panel::Server, slots, &res);
            }
        });
        c::key_value_row(ui, s.secret, |ui| {
            let res = edit(ui, &h.password, true, A::Password, out);
            if editable && h.mode == Mode::Basic {
                v.control_text_slot(ui, Panel::Server, slots, &res);
            }
        });
    });
}

fn render_folder_card(
    v: &View<'_>,
    ui: &mut Ui,
    active_idx: Option<usize>,
    entry: &fs_http::SharedRoot,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let s = v.strings;
    let p = palette(ui.ctx());
    ui.push_id(entry.id, |ui| {
        c::surface(ui, c::SurfaceKind::Card, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            let path = entry.path().display().to_string();
            c::tooltip(c::truncate_label(ui, &path, p.text), &path);
            let mut alias_text = entry.alias.clone();
            let alias_res = c::text_input(
                ui,
                &mut alias_text,
                c::TextInputSpec {
                    monospace: true,
                    ..c::TextInputSpec::new(ui.next_auto_id())
                },
            );
            if let Some(i) = active_idx {
                if alias_res.changed() {
                    out.push(Op::Share(A::Alias(i, alias_text)));
                }
                v.control_text_slot(ui, Panel::Server, slots, &alias_res);
            }
            ui.horizontal_wrapped(|ui| {
                let mut write = entry.allow_upload;
                let sw = c::switch(ui, &mut write, s.allow_writes);
                let rm = c::button(ui, s.unshare, c::ButtonSpec::variant(c::Variant::Danger));
                if let Some(i) = active_idx {
                    let sw_act =
                        v.control_slot(ui, Panel::Server, slots, sw.rect, theme::Radius::CONTROL);
                    if sw.changed() {
                        out.push(Op::Share(A::Write(i, write)));
                    } else if sw_act {
                        out.push(Op::Share(A::Write(i, !write)));
                    }
                    let rm_act =
                        v.control_slot(ui, Panel::Server, slots, rm.rect, theme::Radius::CONTROL);
                    if rm.clicked() || rm_act {
                        out.push(Op::Share(A::Remove(i)));
                    }
                }
            });
        });
    });
}

fn folders(v: &View<'_>, ui: &mut Ui, slots: &mut ControlSlots, editable: bool, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let p = palette(ui.ctx());
    ui.set_width(ui.available_width());
    c::section_header(ui, s.shared_folders, |ui| {
        let add = c::secondary(ui, s.add_folder);
        let act =
            editable && v.control_slot(ui, Panel::Server, slots, add.rect, theme::Radius::CONTROL);
        if add.clicked() || act {
            out.push(Op::Share(A::Pick));
        }
    });
    c::wrap_caption(ui, s.readonly_help, p.subtext);
    let mut enabled = h.upload;
    let up_sw = c::switch(ui, &mut enabled, s.allow_writes);
    let up_act =
        editable && v.control_slot(ui, Panel::Server, slots, up_sw.rect, theme::Radius::CONTROL);
    if up_sw.changed() {
        out.push(Op::Share(A::Upload(enabled)));
    } else if up_act {
        out.push(Op::Share(A::Upload(!enabled)));
    }
    c::animated_reveal(ui, "http-upload-cap", enabled, |ui| {
        c::key_value_row(ui, s.upload_cap, |ui| {
            let mut cap = h.cap;
            let (res, changed) =
                c::numeric_input_response(ui, "http-cap", &mut cap, 1..=1_048_576, 120.);
            if changed {
                out.push(Op::Share(A::Cap(cap)));
            }
            if editable && enabled {
                v.control_text_slot(ui, Panel::Server, slots, &res);
            }
        });
    });
    let gap = ui.spacing().item_spacing.y;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        c::animated_rows(
            ui,
            "share-roots",
            h.roots.iter().map(|r| r.id),
            true,
            |ui, i| {
                ui.add_space(Space::SM);
                ui.spacing_mut().item_spacing.y = gap;
                let active = (editable && ui.is_enabled()).then_some(i);
                render_folder_card(v, ui, active, &h.roots[i], slots, out);
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput};

    #[test]
    fn folder_list_animates_add_and_remove_and_evicts_ghosts() {
        let dir = std::env::temp_dir().join(format!("folira-share-anim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root_a = fs_http::SharedRoot::new(1, "alpha".into(), &dir, false, false).unwrap();
        let root_b = fs_http::SharedRoot::new(2, "beta".into(), &dir, false, false).unwrap();

        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::tokens::Palette::new(false, look.accent));
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(420., 600.));

        let run_frame = |t: f64, roots: &[fs_http::SharedRoot]| -> (f32, usize) {
            let mut total_h = 0.;
            let mut cached_len = 0;
            let _ = ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(screen),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let start = ui.cursor().top();
                        cached_len = c::animated_rows(
                            ui,
                            "share-roots",
                            roots.iter().map(|r| r.id),
                            true,
                            |ui, _| {
                                ui.add_space(Space::SM);
                                ui.allocate_space(vec2(ui.available_width(), 64.));
                            },
                        );
                        total_h = ui.cursor().top() - start;
                    });
                },
            );
            (total_h, cached_len)
        };

        // Add alpha + beta: starts collapsed on frame 0 and expands smoothly to full height.
        let both = [root_a.clone(), root_b];
        let (h0, c0) = run_frame(0.0, &both);
        assert_eq!(c0, 2);
        let (h_mid, _) = run_frame(0.06, &both);
        let (h_full, _) = run_frame(1.5, &both);
        assert!(
            h_mid > h0 && h_mid < h_full,
            "add expands: {h0} < {h_mid} < {h_full}"
        );

        // Remove beta: stays cached while collapsing smoothly, then evicts cleanly.
        let one = [root_a];
        let (h_exit_mid, c_exit_mid) = run_frame(1.56, &one);
        assert_eq!(c_exit_mid, 2, "removed folder stays alive as exiting card");
        assert!(
            h_exit_mid < h_full && h_exit_mid > h_full * 0.5,
            "remove collapses smoothly: {h_exit_mid} vs {h_full}"
        );
        let mut t = 1.62;
        let mut final_c = c_exit_mid;
        let mut final_h = h_exit_mid;
        for _ in 0..90 {
            let (h, c) = run_frame(t, &one);
            final_h = h;
            final_c = c;
            if c == 1 {
                break;
            }
            t += 1. / 60.;
        }
        assert_eq!(final_c, 1, "exiting ghost evicted cleanly after collapse");
        assert!(
            (final_h - h_full * 0.5).abs() < 1.5,
            "settled height matches remaining folder: {final_h} vs {}",
            h_full * 0.5
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
