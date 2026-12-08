use super::{
    ButtonSpec, Icon, Radius, ScalarTrack, Space, SurfaceKind, TextInputSpec, TextRole, Variant,
    button, mix, palette, surface, text, text_input,
};
use crate::tokens::HexColor;
use egui::{
    Align, Color32, CursorIcon, Layout, Mesh, Pos2, Rect, Response, Sense, Shape, StrokeKind, Ui,
    Vec2, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorEdit {
    None,
    Changed(HexColor),
    Reset,
}

/// Horizontal rounded swatch bar previewing a Treemap color palette.
pub fn palette_strip(ui: &mut Ui, colors: &[Color32]) {
    if colors.is_empty() {
        return;
    }
    let p = palette(ui.ctx());
    let w = (ui.available_width() - 2.).floor().max(80.);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 16.), Sense::hover());
    let paint = ui.painter_at(rect.expand(1.));
    let seg_w = rect.width() / colors.len() as f32;
    for (i, &c) in colors.iter().enumerate() {
        let x0 = rect.left() + i as f32 * seg_w;
        let x1 = if i + 1 == colors.len() {
            rect.right()
        } else {
            x0 + seg_w
        };
        let seg = Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom()));
        let corner = egui::CornerRadius {
            nw: if i == 0 { 6 } else { 0 },
            sw: if i == 0 { 6 } else { 0 },
            ne: if i + 1 == colors.len() { 6 } else { 0 },
            se: if i + 1 == colors.len() { 6 } else { 0 },
        };
        paint.rect_filled(seg, corner, c);
    }
    paint.rect_stroke(
        rect.shrink(0.5),
        6.,
        (1., p.surface1.gamma_multiply(0.75)),
        StrokeKind::Inside,
    );
}

/// Compact macOS color swatch button displaying a rounded swatch dot and `#RRGGBB` mono label.
pub fn color_swatch_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    color: Color32,
    selected: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let hex = HexColor::from_color32(color).to_hex();
    let hex_m = text::measure_line(&ctx, "#FFFFFF", TextRole::MonoSmall, false);
    let w = (24. + hex_m.width_pt.ceil() + 8.).max(96.);
    let h = (hex_m.height_pt.ceil() + 6.).max(24.);
    let (r, res) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let id = ui.id().with(id_salt);
    let hover = ScalarTrack::hover(&ctx, id.with("hot"), res.hovered());
    let active = ScalarTrack::hover(&ctx, id.with("sel"), selected);
    let bg = mix(mix(p.mantle, p.surface0, hover * 0.75), p.surface0, active);
    let edge = mix(mix(p.surface0, p.surface1, hover), p.accent[0], active);
    let paint = ui.painter_at(r.expand(1.));
    paint.rect(
        r.shrink(0.5),
        Radius::CONTROL,
        bg,
        (1. + 0.5 * active, edge),
        StrokeKind::Inside,
    );
    let sw = Rect::from_center_size(pos2(r.left() + 13., r.center().y), Vec2::splat(13.));
    paint.rect(
        sw,
        4.,
        color,
        (1., p.text.gamma_multiply(0.24)),
        StrokeKind::Inside,
    );
    let text_rect = Rect::from_min_max(
        pos2(r.left() + 24., r.top()),
        pos2(r.right() - 5., r.bottom()),
    );
    text::paint_line(
        &paint,
        text_rect,
        Align::Min,
        &hex,
        TextRole::MonoSmall,
        false,
        mix(p.subtext, p.text, hover.max(active)),
    );
    res
}

#[derive(Clone, Copy)]
struct SidebarSpec<'a> {
    id: egui::Id,
    current: Color32,
    reset_label: &'a str,
    can_reset: bool,
}

/// Pure GPU-rendered inline macOS HSV color editor (no `egui::Window` / raw color picker).
pub fn color_picker_inline(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current: Color32,
    reset_label: &str,
    can_reset: bool,
) -> ColorEdit {
    color_picker_inline_with_nav(
        ui,
        id_salt,
        current,
        reset_label,
        can_reset,
        &mut |_, _, _| false,
    )
}

/// Same as [`color_picker_inline`], notifying `on_slot(ui, res, is_text)` for each keyboard-focusable
/// control (hex input, reset button, and quick swatches); return `true` when keyboard-activated.
pub fn color_picker_inline_with_nav(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current: Color32,
    reset_label: &str,
    can_reset: bool,
    on_slot: &mut dyn FnMut(&Ui, &Response, bool) -> bool,
) -> ColorEdit {
    let ctx = ui.ctx().clone();
    let id = ui.id().with(id_salt);
    let hsv_id = id.with("hsv");
    let mut result = ColorEdit::None;

    let mut hsv = ctx
        .data(|d| d.get_temp::<[f32; 3]>(hsv_id))
        .filter(|&[h, s, v]| hsv_to_color32(h, s, v) == current)
        .unwrap_or_else(|| color32_to_hsv(current));

    surface(ui, SurfaceKind::Inset, Space::MD, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = Space::MD;
            // 1. Saturation-Value 2D square
            if sv_square(ui, &mut hsv) {
                result = ColorEdit::Changed(HexColor::from_color32(hsv_to_color32(
                    hsv[0], hsv[1], hsv[2],
                )));
            }
            // 2. Vertical Hue spectrum bar
            if hue_bar(ui, &mut hsv[0]) {
                result = ColorEdit::Changed(HexColor::from_color32(hsv_to_color32(
                    hsv[0], hsv[1], hsv[2],
                )));
            }
            // 3. Hex input, live preview swatch, quick swatches, and reset button
            picker_sidebar(
                ui,
                SidebarSpec {
                    id,
                    current,
                    reset_label,
                    can_reset,
                },
                &mut hsv,
                &mut result,
                on_slot,
            );
        });
    });

    ctx.data_mut(|d| d.insert_temp(hsv_id, hsv));
    result
}

fn picker_sidebar(
    ui: &mut Ui,
    spec: SidebarSpec<'_>,
    hsv: &mut [f32; 3],
    result: &mut ColorEdit,
    on_slot: &mut dyn FnMut(&Ui, &Response, bool) -> bool,
) {
    let SidebarSpec {
        id,
        current,
        reset_label,
        can_reset,
    } = spec;
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let hex_id = id.with("hex");
    let side_w = ui.available_width().max(180.);
    ui.allocate_ui_with_layout(vec2(side_w, 0.), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = Space::SM;
        let preview_color = match *result {
            ColorEdit::Changed(c) => c.to_color32(),
            _ => current,
        };
        let target_hex = HexColor::from_color32(preview_color).to_hex();
        let (mut draft, synced) = ctx
            .data(|d| d.get_temp::<(String, String)>(hex_id))
            .unwrap_or_else(|| (target_hex.clone(), target_hex.clone()));
        if synced != target_hex {
            draft.clone_from(&target_hex);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            let (sw, _) = ui.allocate_exact_size(vec2(26., 26.), Sense::hover());
            ui.painter().rect(
                sw,
                Radius::CONTROL,
                preview_color,
                (1., p.surface1),
                StrokeKind::Inside,
            );
            let hex_w = (text::measure_line(&ctx, "#FFFFFF", TextRole::Mono, false)
                .width_pt
                .ceil()
                + 22.)
                .max(92.);
            let edit = text_input(
                ui,
                &mut draft,
                TextInputSpec {
                    width: hex_w,
                    monospace: true,
                    placeholder: "#RRGGBB",
                    ..TextInputSpec::new(id.with("hex-input"))
                },
            );
            let _ = on_slot(ui, &edit, true);
            if edit.changed()
                && let Some(parsed) = HexColor::parse_hex(&draft)
            {
                *hsv = color32_to_hsv(parsed.to_color32());
                *result = ColorEdit::Changed(parsed);
            }
            ctx.data_mut(|d| d.insert_temp(hex_id, (draft, target_hex)));
            // Always reserve the reset control in the top row so card geometry stays identical
            // whether a slot is customized or at its default value.
            let reset_btn = button(
                ui,
                reset_label,
                ButtonSpec {
                    icon: Some(Icon::Refresh),
                    size: super::Size::Sm,
                    enabled: can_reset,
                    ..ButtonSpec::variant(Variant::Secondary)
                },
            );
            if reset_btn.clicked() || (can_reset && on_slot(ui, &reset_btn, false)) {
                *result = ColorEdit::Reset;
            }
        });

        ui.add_space(Space::XS);
        picker_quick_swatches(ui, p, preview_color, hsv, result, on_slot);
    });
}

fn picker_quick_swatches(
    ui: &mut Ui,
    p: crate::tokens::Palette,
    preview_color: Color32,
    hsv: &mut [f32; 3],
    result: &mut ColorEdit,
    on_slot: &mut dyn FnMut(&Ui, &Response, bool) -> bool,
) {
    let ring = p.extension_ring();
    for row in 0..2 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            for col in 0..6 {
                let swatch = ring[row * 6 + col];
                let (r, res) = ui.allocate_exact_size(Vec2::splat(26.), Sense::click());
                let res = res.on_hover_cursor(CursorIcon::PointingHand);
                let active =
                    HexColor::from_color32(swatch) == HexColor::from_color32(preview_color);
                ui.painter().rect(
                    r.shrink(0.5),
                    6.,
                    swatch,
                    (
                        if active { 1.5 } else { 1. },
                        if active {
                            p.text
                        } else {
                            p.text.gamma_multiply(0.22)
                        },
                    ),
                    StrokeKind::Inside,
                );
                if res.clicked() || on_slot(ui, &res, false) {
                    *hsv = color32_to_hsv(swatch);
                    *result = ColorEdit::Changed(HexColor::from_color32(swatch));
                }
            }
        });
    }
}

fn sv_square(ui: &mut Ui, hsv: &mut [f32; 3]) -> bool {
    let size = vec2(176., 116.);
    let (rect, res) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let res = res.on_hover_cursor(CursorIcon::Crosshair);
    let mut changed = false;
    if (res.clicked() || res.dragged())
        && let Some(pos) = res.interact_pointer_pos()
    {
        hsv[1] = ((pos.x - rect.left()) / rect.width()).clamp(0., 1.);
        hsv[2] = (1. - (pos.y - rect.top()) / rect.height()).clamp(0., 1.);
        changed = true;
    }
    let hue_color = hsv_to_color32(hsv[0], 1., 1.);
    let mut mesh = Mesh::default();
    let cols = 12usize;
    let rows = 12usize;
    for r in 0..=rows {
        let v = 1. - r as f32 / rows as f32;
        for c in 0..=cols {
            let s = c as f32 / cols as f32;
            let x = rect.left() + s * rect.width();
            let y = rect.top() + (1. - v) * rect.height();
            let top = mix(Color32::WHITE, hue_color, s);
            let px = mix(Color32::BLACK, top, v);
            mesh.colored_vertex(pos2(x, y), px);
        }
    }
    let stride = (cols + 1) as u32;
    for r in 0..rows as u32 {
        for c in 0..cols as u32 {
            let i = r * stride + c;
            mesh.add_triangle(i, i + 1, i + stride);
            mesh.add_triangle(i + 1, i + stride + 1, i + stride);
        }
    }
    let paint = ui.painter();
    paint.add(Shape::mesh(mesh));
    paint.rect_stroke(
        rect,
        4.,
        (1., palette(ui.ctx()).surface1),
        StrokeKind::Inside,
    );
    let cursor = pos2(
        rect.left() + hsv[1] * rect.width(),
        rect.top() + (1. - hsv[2]) * rect.height(),
    );
    paint.circle_stroke(cursor, 6., (2., Color32::WHITE));
    paint.circle_stroke(cursor, 7., (1., Color32::from_black_alpha(150)));
    changed
}

fn hue_bar(ui: &mut Ui, hue: &mut f32) -> bool {
    let size = vec2(18., 116.);
    let (rect, res) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let res = res.on_hover_cursor(CursorIcon::ResizeVertical);
    let mut changed = false;
    if (res.clicked() || res.dragged())
        && let Some(pos) = res.interact_pointer_pos()
    {
        *hue = ((pos.y - rect.top()) / rect.height()).clamp(0., 1.);
        changed = true;
    }
    let stops = [
        Color32::from_rgb(255, 0, 0),
        Color32::from_rgb(255, 255, 0),
        Color32::from_rgb(0, 255, 0),
        Color32::from_rgb(0, 255, 255),
        Color32::from_rgb(0, 0, 255),
        Color32::from_rgb(255, 0, 255),
        Color32::from_rgb(255, 0, 0),
    ];
    let mut mesh = Mesh::default();
    let seg_h = rect.height() / 6.;
    for (i, &c) in stops.iter().enumerate() {
        let y = rect.top() + i as f32 * seg_h;
        mesh.colored_vertex(pos2(rect.left(), y), c);
        mesh.colored_vertex(pos2(rect.right(), y), c);
    }
    for i in 0..6u32 {
        let b = i * 2;
        mesh.add_triangle(b, b + 1, b + 2);
        mesh.add_triangle(b + 1, b + 3, b + 2);
    }
    let paint = ui.painter();
    paint.add(Shape::mesh(mesh));
    paint.rect_stroke(
        rect,
        4.,
        (1., palette(ui.ctx()).surface1),
        StrokeKind::Inside,
    );
    let y = rect.top() + (*hue).clamp(0., 1.) * rect.height();
    let thumb = Rect::from_center_size(Pos2::new(rect.center().x, y), vec2(rect.width() + 2., 6.));
    paint.rect(
        thumb,
        3.,
        Color32::WHITE,
        (1., Color32::from_black_alpha(160)),
        StrokeKind::Inside,
    );
    changed
}

fn color32_to_hsv(color: Color32) -> [f32; 3] {
    let red = f32::from(color.r()) / 255.;
    let green = f32::from(color.g()) / 255.;
    let blue = f32::from(color.b()) / 255.;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    let hue = if delta < 1e-5 {
        0.
    } else if (max - red).abs() < 1e-5 {
        ((green - blue) / delta).rem_euclid(6.) / 6.
    } else if (max - green).abs() < 1e-5 {
        ((blue - red) / delta + 2.) / 6.
    } else {
        ((red - green) / delta + 4.) / 6.
    };
    let sat = if max < 1e-5 { 0. } else { delta / max };
    [hue, sat, max]
}

fn hsv_to_color32(hue: f32, sat: f32, val: f32) -> Color32 {
    let scaled = hue.rem_euclid(1.) * 6.;
    let sector = scaled.floor() as i32;
    let frac = scaled - sector as f32;
    let low = val * (1. - sat);
    let fall = val * (1. - frac * sat);
    let rise = val * (1. - (1. - frac) * sat);
    let (red, green, blue) = match sector.rem_euclid(6) {
        0 => (val, rise, low),
        1 => (fall, val, low),
        2 => (low, val, rise),
        3 => (low, fall, val),
        4 => (rise, low, val),
        _ => (val, low, fall),
    };
    Color32::from_rgb(
        (red * 255.).round() as u8,
        (green * 255.).round() as u8,
        (blue * 255.).round() as u8,
    )
}
