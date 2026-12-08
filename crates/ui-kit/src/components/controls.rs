use super::{ink, tooltip};
use crate::{
    motion::{DurationPreset, Easing, KeyedFade, RectTrack, ScalarTrack, Spring},
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, Rect, Response, Sense, StrokeKind, Ui, Vec2, vec2};

pub fn pill(ui: &mut Ui, label: impl AsRef<str>, selected: bool) -> Response {
    chip(ui, label.as_ref(), selected, TextRole::Body, None)
}

pub fn mono_pill(ui: &mut Ui, label: &str, selected: bool) -> Response {
    chip(ui, label, selected, TextRole::Mono, None)
}

pub fn accent_pill(ui: &mut Ui, label: &str, colors: [Color32; 2], selected: bool) -> Response {
    chip(ui, label, selected, TextRole::Body, Some(colors))
}

/// Fixed-width multi-state pill button that smoothly slides/crossfades between `labels[active]`
/// without ever shifting adjacent toolbar layout.
pub fn cycle_pill(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    labels: &[&str],
    active: usize,
    emphasized: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let tone = p.tone(Tone::Accent);
    let role = TextRole::Body;
    let max_text_w = labels
        .iter()
        .map(|lbl| {
            let reg = text::measure_line(&ctx, lbl, role, false).width_pt;
            let bold = text::measure_line(&ctx, lbl, role, true).width_pt;
            reg.max(bold)
        })
        .fold(0.0_f32, f32::max);
    let w = (max_text_w.ceil() + 20.).min(ui.max_rect().width());
    let h = (text::line_height(&ctx, role, true).ceil() + 8.).max(tokens::BUTTON);
    let id = ui.make_persistent_id(id_salt);
    let (r, res) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let on = ScalarTrack::hover(&ctx, id.with("selected"), emphasized);
    let hover = ScalarTrack::hover(&ctx, id.with("hover"), res.hovered());
    let press = ScalarTrack::hover(&ctx, id.with("press"), res.is_pointer_button_down_on());
    let paint = ui.painter();
    let radius = r.height() / 2.;
    let idle = mix(p.surface0, p.surface1, hover);
    paint.rect_filled(
        r,
        radius,
        mix(mix(idle, tone.bg, on), p.surface2, press * 0.2),
    );
    paint.rect_stroke(
        r,
        radius,
        (1., tone.border.gamma_multiply(on)),
        StrokeKind::Inside,
    );
    let fg_base = mix(p.subtext, tone.fg, on);
    let samples = KeyedFade::step(
        &ctx,
        id.with("cycle-label"),
        Some((active as u64, r)),
        true,
        Spring::Snappy,
        Spring::Snappy,
    );
    let clipped = paint.with_clip_rect(r.shrink(1.).intersect(paint.clip_rect()));
    for sample in samples {
        let Some(&lbl) = labels.get(sample.key as usize) else {
            continue;
        };
        let dy = if sample.active {
            (1.0 - sample.alpha) * 7.0
        } else {
            -(1.0 - sample.alpha) * 7.0
        };
        let label_rect = r.translate(vec2(0., dy));
        let fg = fg_base.gamma_multiply(sample.alpha);
        ink(
            &clipped,
            label_rect,
            Align::Center,
            lbl,
            role,
            emphasized,
            fg,
        );
    }
    res
}

fn chip(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    role: TextRole,
    colors: Option<[Color32; 2]>,
) -> Response {
    let p = palette(ui.ctx());
    let tone = p.tone(Tone::Accent);
    let text_w = text::measure_line(ui.ctx(), label, role, selected).width_pt;
    let lead = if colors.is_some() { 16. } else { 0. };
    let w = (text_w.ceil() + 18. + lead).min(ui.max_rect().width());
    let h = (text::line_height(ui.ctx(), role, selected).ceil() + 8.).max(tokens::BUTTON);
    let (r, res) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let on = ScalarTrack::hover(ui.ctx(), res.id.with("selected"), selected);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        res.is_pointer_button_down_on(),
    );
    let paint = ui.painter();
    let radius = r.height() / 2.;
    let idle = mix(p.surface0, p.surface1, hover);
    paint.rect_filled(
        r,
        radius,
        mix(mix(idle, tone.bg, on), p.surface2, press * 0.2),
    );
    let mut text_rect = r;
    if let Some(pair) = colors {
        let dot = Rect::from_center_size(r.left_center() + vec2(14., 0.), Vec2::splat(10.));
        tokens::rounded_gradient(paint, dot, 5., pair);
        paint.rect_stroke(
            dot,
            5.,
            (0.75, p.overlay.gamma_multiply(0.45)),
            StrokeKind::Inside,
        );
        tokens::gradient_border(
            paint,
            r,
            radius,
            1.5,
            pair.map(|v| v.gamma_multiply(on)),
            0.,
        );
        text_rect.min.x += lead;
    } else {
        paint.rect_stroke(
            r,
            radius,
            (1., tone.border.gamma_multiply(on)),
            StrokeKind::Inside,
        );
    }
    let fg_color = mix(p.subtext, tone.fg, on);
    let inner = text_rect.shrink2(vec2(6., 0.));
    if text_w > inner.width() {
        let clipped = paint.with_clip_rect(inner.intersect(paint.clip_rect()));
        text::paint_truncated(&clipped, inner, Align::Min, label, role, selected, fg_color);
        tooltip(res, label)
    } else {
        ink(
            paint,
            text_rect,
            Align::Center,
            label,
            role,
            selected,
            fg_color,
        );
        res
    }
}

pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui.ctx());
    let mut changed = false;
    let group_id = ui.make_persistent_id(options.iter().fold(0x9e37_79b9_u64, |acc, (_, lbl)| {
        acc.wrapping_mul(31).wrapping_add(lbl.len() as u64)
    }));
    egui::Frame::new()
        .inner_margin(2.)
        .corner_radius(10.)
        .fill(p.mantle)
        .stroke((1., p.surface0))
        .show(ui, |ui| {
            let origin = ui.cursor().min;
            let mut rects = Vec::with_capacity(options.len());
            let mut hovers = Vec::with_capacity(options.len());
            let mut active_idx = 0usize;
            let opt_h = (tokens::BUTTON - 4.)
                .max(text::line_height(ui.ctx(), TextRole::Body, true).ceil() + 4.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                for (i, &(value, label)) in options.iter().enumerate() {
                    let w = text::measure_line(ui.ctx(), label, TextRole::Body, true)
                        .width_pt
                        .ceil()
                        + 22.;
                    let (r, res) = ui.allocate_exact_size(vec2(w, opt_h), Sense::click());
                    if res.clicked() && *current != value {
                        *current = value;
                        changed = true;
                    }
                    if *current == value {
                        active_idx = i;
                    }
                    let h = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
                    rects.push((r, value, label));
                    hovers.push(h);
                }
            });
            if rects.is_empty() {
                return;
            }
            let paint = ui.painter();
            for (i, &(r, value, _)) in rects.iter().enumerate() {
                if *current != value && hovers[i] > 0.001 {
                    paint.rect_filled(
                        r,
                        Radius::CONTROL,
                        p.surface0.gamma_multiply(0.55 * hovers[i]),
                    );
                }
            }
            // Track active thumb in container-local coordinates so outer modal/tile motion never lags it.
            let target_local = rects[active_idx].0.translate(-origin.to_vec2());
            let tracked = RectTrack::spring(
                ui.ctx(),
                group_id.with("thumb"),
                target_local,
                true,
                Spring::Smooth,
            )
            .translate(origin.to_vec2());
            if !p.dark {
                paint.add(
                    egui::epaint::Shadow {
                        offset: [0, 1],
                        blur: 4,
                        spread: 0,
                        color: p.shadow,
                    }
                    .as_shape(tracked, Radius::CONTROL),
                );
            }
            paint.rect(
                tracked,
                Radius::CONTROL,
                p.elevated_control,
                (1., if p.dark { p.surface2 } else { p.surface0 }),
                StrokeKind::Inside,
            );
            for &(r, value, label) in &rects {
                let selected = *current == value;
                let on = ScalarTrack::hover(ui.ctx(), group_id.with(("seg", label)), selected);
                let fg = mix(p.subtext, p.text, on);
                ink(paint, r, Align::Center, label, TextRole::Body, selected, fg);
            }
        });
    changed
}

fn paint_toggle_label(
    paint: &egui::Painter,
    r: Rect,
    ctrl_w: f32,
    text_w: f32,
    label: &str,
    color: Color32,
) {
    let mut label_rect = r;
    label_rect.min.x += ctrl_w + Space::SM;
    if text_w > label_rect.width() {
        let clipped = paint.with_clip_rect(label_rect.intersect(paint.clip_rect()));
        text::paint_truncated(
            &clipped,
            label_rect,
            Align::Min,
            label,
            TextRole::Body,
            false,
            color,
        );
    } else {
        ink(
            paint,
            label_rect,
            Align::Min,
            label,
            TextRole::Body,
            false,
            color,
        );
    }
}

pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = palette(ui.ctx());
    let ctrl_w = 34.0_f32;
    let text_w = if label.is_empty() {
        0.
    } else {
        text::measure_line(ui.ctx(), label, TextRole::Body, false)
            .width_pt
            .ceil()
    };
    let width = ctrl_w
        + if label.is_empty() {
            0.
        } else {
            text_w + Space::SM + 4.
        };
    let row_h = if label.is_empty() {
        22.
    } else {
        text::line_height(ui.ctx(), TextRole::Body, false)
            .ceil()
            .max(22.)
    };
    let (r, mut res) =
        ui.allocate_exact_size(vec2(width.min(ui.available_width()), row_h), Sense::click());
    if res.clicked() {
        *on = !*on;
        res.mark_changed();
    }
    let t = ScalarTrack::hover(ui.ctx(), res.id.with("on"), *on);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let track = Rect::from_center_size(r.left_center() + vec2(ctrl_w / 2., 0.), vec2(ctrl_w, 18.));
    let paint = ui.painter();
    let active_fill = p.accent[0];
    let idle_fill = if p.dark {
        mix(p.surface0, p.surface1, hover * 0.55)
    } else {
        mix(p.surface1, p.surface2, hover * 0.5)
    };
    paint.rect_filled(track, 9., mix(idle_fill, active_fill, t));
    if p.dark && t < 0.999 {
        paint.rect_stroke(
            track,
            9.,
            (1., p.surface1.gamma_multiply(1. - t)),
            StrokeKind::Inside,
        );
    }
    let stretch = (1. - (2. * t - 1.).abs()) * 3.0;
    let knob_w = 14. + stretch;
    let cx = track.left() + 9. + 16. * t;
    let knob = Rect::from_center_size(egui::pos2(cx, track.center().y), vec2(knob_w, 14.));
    paint.add(
        egui::epaint::Shadow {
            offset: [0, 1],
            blur: 3,
            spread: 0,
            color: p.shadow,
        }
        .as_shape(knob, 7.),
    );
    // On very bright active tracks (e.g. pure-white high-contrast monochrome or pastel pink
    // in dark mode), glide the knob toward `on_accent` so it stays high-contrast in both states.
    let knob_fill = if egui::Rgba::from(active_fill).intensity() > 0.60 {
        mix(p.switch_knob, p.on_accent, t)
    } else {
        p.switch_knob
    };
    paint.rect_filled(knob, 7., knob_fill);
    if !label.is_empty() {
        paint_toggle_label(paint, r, ctrl_w, text_w, label, p.text);
    }
    if label.is_empty() {
        res
    } else {
        tooltip(res, label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Unchecked,
    Indeterminate,
    Checked,
}

/// Native macOS-style checkbox supporting `Unchecked`, `Indeterminate`, and `Checked` states
/// with crisp border framing in both light and dark modes and smooth spring-animated fill.
pub fn checkbox_tristate(ui: &mut Ui, state: CheckState, label: &str) -> Response {
    let p = palette(ui.ctx());
    let box_size = 16.0_f32;
    let text_w = if label.is_empty() {
        0.
    } else {
        text::measure_line(ui.ctx(), label, TextRole::Body, false)
            .width_pt
            .ceil()
    };
    let width = box_size
        + if label.is_empty() {
            0.
        } else {
            text_w + Space::SM + 4.
        };
    let row_h = if label.is_empty() {
        22.
    } else {
        text::line_height(ui.ctx(), TextRole::Body, false)
            .ceil()
            .max(22.)
    };
    let (r, res) =
        ui.allocate_exact_size(vec2(width.min(ui.available_width()), row_h), Sense::click());
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    let active = state != CheckState::Unchecked;
    let t = ScalarTrack::spring(
        ui.ctx(),
        res.id.with("on"),
        f32::from(active),
        Spring::Snappy,
    )
    .clamp(0., 1.);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let box_r = Rect::from_center_size(
        r.left_center() + vec2(box_size * 0.5, 0.),
        Vec2::splat(box_size),
    );
    let radius = 4.5_f32;
    let paint = ui.painter();
    let idle_fill = if p.dark {
        mix(p.crust, p.surface0, 0.55 + hover * 0.35)
    } else {
        mix(p.elevated_control, p.mantle, hover * 0.35)
    };
    let idle_stroke = if p.dark {
        mix(p.surface2, p.accent[0], hover * 0.55)
    } else {
        mix(p.surface2, p.accent[0], 0.12 + hover * 0.65)
    };
    if !p.dark {
        paint.add(
            egui::epaint::Shadow {
                offset: [0, 1],
                blur: 2,
                spread: 0,
                color: p.shadow.gamma_multiply(0.55),
            }
            .as_shape(box_r, radius),
        );
    }
    paint.rect_filled(box_r, radius, mix(idle_fill, p.accent[0], t));
    if t < 0.999 {
        paint.rect_stroke(
            box_r,
            radius,
            (1.25, idle_stroke.gamma_multiply(1. - t)),
            StrokeKind::Inside,
        );
    }
    if t > 0.01 {
        let fg = p.on_accent.gamma_multiply(t);
        let scale = 0.72 + 0.28 * t;
        let center = box_r.center();
        match state {
            CheckState::Indeterminate => {
                paint.rect_filled(
                    Rect::from_center_size(center, vec2(8.0 * scale, 1.9)),
                    0.95,
                    fg,
                );
            }
            CheckState::Checked | CheckState::Unchecked => {
                let pts = vec![
                    center + vec2(-3.6, 0.1) * scale,
                    center + vec2(-1.0, 2.7) * scale,
                    center + vec2(3.8, -2.5) * scale,
                ];
                paint.add(egui::Shape::line(pts, egui::Stroke::new(1.9_f32, fg)));
            }
        }
    }
    if !label.is_empty() {
        paint_toggle_label(paint, r, box_size, text_w, label, p.text);
    }
    if label.is_empty() {
        res
    } else {
        tooltip(res, label)
    }
}

pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let state = if *on {
        CheckState::Checked
    } else {
        CheckState::Unchecked
    };
    let mut res = checkbox_tristate(ui, state, label);
    if res.clicked() {
        *on = !*on;
        res.mark_changed();
    }
    res
}

#[must_use]
pub fn workspace_pill_height(ctx: &egui::Context) -> f32 {
    (text::line_height(ctx, TextRole::Body, true).ceil() + 6.).max(tokens::BUTTON)
}

pub fn workspace_pill(ui: &mut Ui, index: usize, name: &str, selected: bool) -> Response {
    let p = palette(ui.ctx());
    let progress = ScalarTrack::sample(
        ui.ctx(),
        ui.id().with(("workspace", index)),
        f32::from(selected),
        DurationPreset::Smooth,
        Easing::EaseOutQuint,
    );
    let pill_h = workspace_pill_height(ui.ctx());
    let num_str = (index + 1).to_string();
    let num_min = (text::measure_line(ui.ctx(), &num_str, TextRole::Mono, selected)
        .width_pt
        .ceil()
        + 10.)
        .max(pill_h);
    let name_w = text::measure_line(ui.ctx(), name, TextRole::Body, true)
        .width_pt
        .ceil();
    let (r, res) = ui.allocate_exact_size(
        vec2(num_min + progress * (name_w + 10.), pill_h),
        Sense::click(),
    );
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let paint = if progress < 0.995 {
        ui.painter_at(r)
    } else {
        ui.painter().clone()
    };
    paint.rect_filled(
        r,
        pill_h / 2.,
        mix(mix(p.surface0, p.surface1, hover), p.accent[0], progress),
    );
    let fg = mix(p.subtext, p.on_accent, progress);
    let num_w = num_min - 4. * progress;
    let mut number = r;
    number.set_width(num_w);
    ink(
        &paint,
        number,
        Align::Center,
        &num_str,
        TextRole::Mono,
        selected,
        fg,
    );
    if progress > 0.01 {
        let mut label = r;
        label.min.x += num_w + 2.;
        ink(
            &paint,
            label,
            Align::Min,
            name,
            TextRole::Body,
            true,
            fg.gamma_multiply(progress),
        );
    }
    res
}
