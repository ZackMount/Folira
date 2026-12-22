use crate::{
    app::{
        navigation::ControlSlots,
        sharing::{Action as A, CopyTarget, Mode},
    },
    commands::Panel,
    panels::{Op, View},
};
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::{Space, Tone},
};

pub(super) fn live_share_reveal(
    v: &View<'_>,
    ui: &mut Ui,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let server = v.sharing.server.as_slice();
    c::animated_rows(
        ui,
        "http-session",
        server.iter().map(|s| s.address),
        true,
        |ui, i| {
            let live = &server[i];
            ui.spacing_mut().item_spacing.y = Space::SM;
            ui.add_space(Space::SM);
            let url = format!("http://{}/", live.address);
            ui.horizontal(|ui| {
                let s = v.strings;
                let copied = v.sharing.copied(ui.ctx(), CopyTarget::Url);
                let copy = c::copy_button(ui, "url-copy", copied, true, s.copy_url, s.copied);
                if activated(v, ui, slots, &copy) {
                    out.push(Op::Share(A::Copy(CopyTarget::Url)));
                }
                if v.sharing.mode == Mode::Pin {
                    let copied = v.sharing.copied(ui.ctx(), CopyTarget::Bundle);
                    let bundle = c::animated_inline(ui, "bundle-copy", copied, |ui| {
                        c::button(
                            ui,
                            if copied { s.copied } else { s.copy_url_pin },
                            c::ButtonSpec {
                                icon: Some(if copied {
                                    c::Icon::Check
                                } else {
                                    c::Icon::Copy
                                }),
                                size: c::Size::Sm,
                                variant: c::Variant::Secondary,
                                ..Default::default()
                            },
                        )
                    });
                    if activated(v, ui, slots, &bundle) {
                        out.push(Op::Share(A::Copy(CopyTarget::Bundle)));
                    }
                }
                c::tooltip(c::truncate_mono(ui, &url, palette(ui.ctx()).text), &url);
            });
            ui.vertical_centered(|ui| c::qr_matrix(ui, live.qr.width, &live.qr.modules));
            ui.add_space(Space::MD);
        },
    );
}

fn activated(v: &View<'_>, ui: &Ui, slots: &mut ControlSlots, response: &egui::Response) -> bool {
    if !ui.is_enabled() {
        return false;
    }
    v.control_slot(
        ui,
        Panel::Server,
        slots,
        response.rect,
        theme::Radius::CONTROL,
    ) || response.clicked()
}

pub(super) fn pin_controls(v: &View<'_>, ui: &mut Ui, slots: &mut ControlSlots, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let visible = h.mode == Mode::Pin;
    c::animated_inline(ui, "http-pin", visible, |ui| {
        if !visible {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let rotate = h.server.is_none();
            c::animated_inline(ui, "http-rotate", rotate, |ui| {
                if rotate {
                    let button = c::icon_button(ui, c::Icon::Refresh, s.rotate, false);
                    if activated(v, ui, slots, &button) {
                        out.push(Op::Share(A::Rotate));
                    }
                }
            });
            let copied = h.copied(ui.ctx(), CopyTarget::Pin);
            let pin = c::animated_inline(ui, "http-pin-value", (&h.pin, copied), |ui| {
                let badge = c::badge_button(
                    ui,
                    format!("PIN  {}", h.pin),
                    Some(if copied {
                        c::Icon::Check
                    } else {
                        c::Icon::Copy
                    }),
                    if copied { Tone::Success } else { Tone::Accent },
                );
                c::tooltip(badge, if copied { s.copied } else { s.copy_pin })
            });
            if activated(v, ui, slots, &pin) {
                out.push(Op::Share(A::Copy(CopyTarget::Pin)));
            }
        });
    });
}
