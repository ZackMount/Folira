use super::{BlurSpec, Z, area, blur_layer_range, transform};
use crate::{
    motion::{Presence, Spring},
    tokens::{Radius, Space, palette},
};
use egui::{Context, Id, Rect, Ui, Vec2, pos2, vec2};

/// Apply unified Apple-style scale, opacity, and GPU optical fade-blur entry to any `egui::Popup`.
pub fn animate_popup<R>(ctx: &Context, popup_id: Id, shown: Option<&egui::InnerResponse<R>>) {
    let anim_id = popup_id.with("popup-blur-enter");
    let Some(ir) = shown else {
        Presence::forget(ctx, anim_id);
        return;
    };
    let frame = Presence::overlay(ctx, anim_id, true, Spring::Snappy, 4.);
    if frame.progress < 0.999 {
        let layer = ir.response.layer_id;
        let rect = ir.response.rect;
        let xform = transform(rect.center(), frame.scale, vec2(0., -frame.slide_y));
        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        blur_layer_range(
            ctx,
            layer,
            egui::layers::ShapeIdx(0),
            end,
            BlurSpec::new(Rect::EVERYTHING, frame.blur_radius, frame.opacity).with_transform(xform),
        );
    }
}

/// Anchored non-focus-stealing floating card (e.g. search syntax autocomplete) with
/// critically-damped appear/disappear slide, blur, and opacity transitions.
pub fn popover(
    ctx: &Context,
    id: Id,
    anchor: Rect,
    width: f32,
    visible: bool,
    body: impl FnOnce(&mut Ui),
) {
    let frame = Presence::overlay(ctx, id.with("presence"), visible, Spring::Snappy, 4.);
    if !frame.alive {
        return;
    }
    let screen = ctx.content_rect();
    let w = width.min((screen.width() - 16.).max(180.));
    let x = anchor.left().clamp(
        screen.left() + 8.,
        (screen.right() - w - 8.).max(screen.left() + 8.),
    );
    let y = anchor.bottom() + 4. + frame.slide_y;
    let p = palette(ctx);
    let layer = egui::LayerId::new(Z::OverlayHost.order(), id);
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let resp = area(id, Z::OverlayHost)
        .interactable(visible)
        .fixed_pos(pos2(x, y))
        .show(ctx, |ui| {
            ui.set_width(w);
            ui.set_max_width(w);
            egui::Frame::new()
                .fill(p.base)
                .stroke((1., p.surface1))
                .corner_radius(Radius::CARD)
                .shadow(ui.visuals().popup_shadow)
                .inner_margin(Space::XS)
                .show(ui, |ui| {
                    ui.set_width((w - Space::XS * 2.).max(1.));
                    body(ui);
                });
        });
    let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let xform = transform(resp.response.rect.center(), frame.scale, Vec2::ZERO);
    blur_layer_range(
        ctx,
        resp.response.layer_id,
        start,
        end,
        BlurSpec::new(screen, frame.blur_radius, frame.opacity).with_transform(xform),
    );
}
