use super::{Icon, icon, icon_transformed, tooltip};
use crate::{
    motion::{ScalarTrack, Spring},
    tokens::{self, Radius, Tone, mix, palette},
};
use egui::{Id, Rect, Response, Sense, Ui, Vec2, vec2};

#[derive(Clone, Copy)]
enum Face {
    Static(Icon),
    Disclosure(bool),
    Morph {
        id: Id,
        active: bool,
        off: Icon,
        on: Icon,
    },
}
pub fn icon_button(ui: &mut Ui, which: Icon, label: &str, dot: bool) -> Response {
    icon_button_styled(ui, Face::Static(which), label, dot, false, true)
}

pub fn icon_button_enabled(ui: &mut Ui, which: Icon, label: &str, enabled: bool) -> Response {
    icon_button_styled(ui, Face::Static(which), label, false, false, enabled)
}

pub fn icon_button_danger(ui: &mut Ui, which: Icon, label: &str) -> Response {
    icon_button_styled(ui, Face::Static(which), label, false, true, true)
}

fn icon_button_styled(
    ui: &mut Ui,
    face: Face,
    label: &str,
    dot: bool,
    danger_hover: bool,
    enabled: bool,
) -> Response {
    let p = palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, res) = ui.allocate_exact_size(Vec2::splat(tokens::BUTTON), sense);
    let hover = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("icon"),
        enabled && (res.hovered() || res.has_focus()),
    );
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        enabled && res.is_pointer_button_down_on(),
    );
    let (bg_hot, fg_hot) = if danger_hover {
        let d = p.tone(Tone::Danger);
        (d.bg, d.fg)
    } else {
        (p.surface0, p.text)
    };
    let mut paint = ui.painter().clone();
    if !enabled {
        paint.multiply_opacity(0.45);
    }
    paint.rect_filled(
        r,
        Radius::CONTROL,
        mix(bg_hot, p.surface1, press * 0.35).gamma_multiply(hover),
    );
    let fg = mix(p.subtext, fg_hot, hover);
    let box_rect = Rect::from_center_size(r.center(), Vec2::splat(tokens::ICON));
    match face {
        Face::Static(which) => icon(&paint, box_rect, which, fg),
        Face::Disclosure(open) => {
            disclosure_chevron(&paint, res.id.with("arrow"), box_rect, open, fg);
        }
        Face::Morph {
            id,
            active,
            off,
            on,
        } => {
            let morph =
                ScalarTrack::spring(ui.ctx(), id, f32::from(active), Spring::Snappy).clamp(0., 1.);
            if morph < 0.99 {
                icon_transformed(
                    &paint,
                    box_rect,
                    off,
                    fg.gamma_multiply(1. - morph),
                    1. - 0.38 * morph,
                    -0.55 * morph,
                );
            }
            if morph > 0.01 {
                icon_transformed(
                    &paint,
                    box_rect,
                    on,
                    fg.gamma_multiply(morph),
                    0.62 + 0.38 * morph,
                    0.55 * (1. - morph),
                );
            }
        }
    }
    if dot {
        paint.circle_filled(r.right_top() + vec2(-4., 4.), 3., p.red);
    }
    tooltip(res, label)
}

/// State-to-state icon button that morphs between `icon_off` and `icon_on` via a 0%->100% spring.
pub fn morph_icon_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    active: bool,
    icon_off: Icon,
    icon_on: Icon,
    label: &str,
    dot: bool,
) -> Response {
    let id = ui.make_persistent_id(id_salt).with("morph");
    icon_button_styled(
        ui,
        Face::Morph {
            id,
            active,
            off: icon_off,
            on: icon_on,
        },
        label,
        dot,
        false,
        true,
    )
}

/// Only the caller knows whether the clipboard operation was authorized and succeeded.
pub fn copy_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    copied: bool,
    enabled: bool,
    label: &str,
    confirmation: &str,
) -> Response {
    let face = Face::Morph {
        id: ui.make_persistent_id(id_salt),
        active: copied,
        off: Icon::Copy,
        on: Icon::Check,
    };
    icon_button_styled(
        ui,
        face,
        if copied { confirmation } else { label },
        false,
        false,
        enabled,
    )
}

pub fn disclosure_chevron(
    painter: &egui::Painter,
    id: Id,
    rect: Rect,
    expanded: bool,
    color: egui::Color32,
) {
    super::rotated_icon_on(
        painter,
        id,
        rect,
        expanded,
        Icon::ChevronRight,
        color,
        std::f32::consts::FRAC_PI_2,
    );
}

pub fn disclosure_button(ui: &mut Ui, expanded: bool, label: &str) -> Response {
    icon_button_styled(ui, Face::Disclosure(expanded), label, false, false, true)
}
