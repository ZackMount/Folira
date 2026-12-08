use super::{is_recently_copied, mark_copied};
use crate::{
    app::{
        navigation::ControlSlots,
        sharing::{Action as A, Mode},
    },
    commands::Panel,
    panels::{Op, View},
};
use egui::{Align, Layout, Rect, Sense, Ui, vec2};
use ui_kit::{
    components as c,
    motion::{Presence, Spring},
    theme::{self, palette},
    tokens::{Space, TextRole, Tone},
};

#[derive(Clone)]
struct CachedShareSession {
    url: String,
    width: usize,
    modules: Vec<bool>,
    has_pin: bool,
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

pub(super) fn live_share_reveal(
    v: &View<'_>,
    ui: &mut Ui,
    server: Option<&fs_http::Server>,
    slots: &mut ControlSlots,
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
                    has_pin: v.sharing.mode == Mode::Pin,
                },
            );
        });
    }
    let frame = Presence::reveal(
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
    let url_h =
        (ui_kit::text::line_height(&ctx, TextRole::Mono, false).ceil() + 6.).max(theme::BUTTON);
    let full_h = Space::SM + url_h + Space::SM + qr_side + Space::MD;
    let slot_h = (full_h * frame.progress).max(1.);
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), slot_h), Sense::hover());
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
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
        slot.expand2(vec2(theme::FOCUS_RING_BLEED, 0.))
            .intersect(ui.clip_rect())
    } else {
        ui.clip_rect()
    };
    inner.set_clip_rect(clip);
    inner.spacing_mut().item_spacing.y = Space::SM;
    if server.is_none() {
        let op = inner.opacity();
        inner.disable();
        inner.set_opacity(op);
    }
    inner.add_space(Space::SM);
    live_share_url_row(
        v,
        &mut inner,
        slot.width(),
        &cached,
        server.is_some(),
        slots,
        out,
    );
    inner.vertical_centered(|ui| {
        qr(ui, cached.width, &cached.modules, frame.scale, 1.0);
    });
    if frame.progress < 0.999 {
        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        ui_kit::layers::blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            ui_kit::layers::BlurSpec::new(clip, frame.blur_radius, frame.opacity),
        );
    }
}

fn live_share_url_row(
    v: &View<'_>,
    ui: &mut Ui,
    max_w: f32,
    cached: &CachedShareSession,
    running: bool,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let s = v.strings;
    let url_color = palette(ui.ctx()).text;
    let url_copy_id = ui.id().with("url-copied");
    let bundle_copy_id = ui.id().with("bundle-copied");
    ui.horizontal(|ui| {
        ui.set_max_width(max_w);
        let url_copied = is_recently_copied(ui.ctx(), url_copy_id);
        let copy_btn = c::icon_button(
            ui,
            if url_copied {
                c::Icon::Check
            } else {
                c::Icon::Copy
            },
            if url_copied { s.copied } else { s.copy_url },
            url_copied,
        );
        let act = running
            && v.control_slot(
                ui,
                Panel::Server,
                slots,
                copy_btn.rect,
                theme::Radius::CONTROL,
            );
        if copy_btn.clicked() || act {
            mark_copied(ui.ctx(), url_copy_id);
            out.push(Op::Share(A::Copy));
        }
        if cached.has_pin {
            let bundle_copied = is_recently_copied(ui.ctx(), bundle_copy_id);
            let bundle_btn = c::button(
                ui,
                if bundle_copied {
                    s.copied
                } else {
                    s.copy_url_pin
                },
                c::ButtonSpec {
                    icon: Some(if bundle_copied {
                        c::Icon::Check
                    } else {
                        c::Icon::Copy
                    }),
                    size: c::Size::Sm,
                    variant: c::Variant::Secondary,
                    enabled: running,
                    ..Default::default()
                },
            );
            let b_act = running
                && v.control_slot(
                    ui,
                    Panel::Server,
                    slots,
                    bundle_btn.rect,
                    theme::Radius::CONTROL,
                );
            if bundle_btn.clicked() || b_act {
                mark_copied(ui.ctx(), bundle_copy_id);
                out.push(Op::Share(A::CopyBundle));
            }
        }
        c::tooltip(c::truncate_mono(ui, &cached.url, url_color), &cached.url);
    });
}

pub(super) fn pin_controls(v: &View<'_>, ui: &mut Ui, slots: &mut ControlSlots, out: &mut Vec<Op>) {
    let h = v.sharing;
    let s = v.strings;
    let running = h.server.is_some();
    let pin_frame = Presence::appear(
        ui.ctx(),
        ui.id().with("http-pin-controls"),
        h.mode == Mode::Pin,
        Spring::Layout,
        6.,
    );
    if !pin_frame.alive {
        return;
    }
    let rot_frame = Presence::appear(
        ui.ctx(),
        ui.id().with("http-pin-rotate"),
        !running,
        Spring::Snappy,
        4.,
    );
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    let pin_start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if h.mode != Mode::Pin {
            let op = ui.opacity();
            ui.disable();
            ui.set_opacity(op);
        }
        if rot_frame.alive {
            let rot_start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
            ui.scope(|ui| {
                if running {
                    let op = ui.opacity();
                    ui.disable();
                    ui.set_opacity(op);
                }
                let rot = c::icon_button(ui, c::Icon::Refresh, s.rotate, false);
                let act = !running
                    && h.mode == Mode::Pin
                    && v.control_slot(ui, Panel::Server, slots, rot.rect, theme::Radius::CONTROL);
                if rot.clicked() || act {
                    out.push(Op::Share(A::Rotate));
                }
            });
            if rot_frame.opacity < 0.999 && pin_frame.opacity >= 0.999 {
                let rot_end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                ui_kit::layers::blur_layer_range(
                    &ctx,
                    layer,
                    rot_start,
                    rot_end,
                    ui_kit::layers::BlurSpec::new(
                        ui.clip_rect(),
                        rot_frame.blur_radius,
                        rot_frame.opacity,
                    ),
                );
            }
        }
        let pin_copy_id = ui.id().with("pin-copied");
        let copied = is_recently_copied(ui.ctx(), pin_copy_id);
        let pin_btn = c::badge_button(
            ui,
            format!("PIN  {}", h.pin),
            Some(if copied {
                c::Icon::Check
            } else {
                c::Icon::Copy
            }),
            if copied { Tone::Success } else { Tone::Accent },
        );
        let tip = if copied { s.copied } else { s.copy_pin };
        let pin_btn = c::tooltip(pin_btn, tip);
        let pin_act = h.mode == Mode::Pin
            && v.control_slot(
                ui,
                Panel::Server,
                slots,
                pin_btn.rect,
                pin_btn.rect.height() * 0.5,
            );
        if pin_btn.clicked() || pin_act {
            mark_copied(ui.ctx(), pin_copy_id);
            out.push(Op::Share(A::CopyPin));
        }
    });
    if pin_frame.opacity < 0.999 {
        let pin_end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        ui_kit::layers::blur_layer_range(
            &ctx,
            layer,
            pin_start,
            pin_end,
            ui_kit::layers::BlurSpec::new(ui.clip_rect(), pin_frame.blur_radius, pin_frame.opacity),
        );
    }
}
