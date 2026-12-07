use super::{
    Align, Icon, Radius, Rect, Response, ScalarTrack, Sense, Space, SurfaceKind, TextInputSpec,
    TextRole, Tone, Ui, Vec2, ghost, glyph, icon, icon_button, icon_button_danger, ink, mix,
    palette, secondary, surface, text, text_input, tokens, vec2,
};
use crate::motion::{RectTrack, Spring};
use egui::{StrokeKind, pos2};

pub fn section_header(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
    let color = palette(ui.ctx()).text;
    if ui.available_width() < 240. {
        text::label_role(ui, title, TextRole::Title, true, color);
        right(ui);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        text::label_role(ui, title, TextRole::Title, true, color);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}
pub fn key_value_row<T>(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui) -> T) -> T {
    let w = ui.available_width();
    let color = palette(ui.ctx()).subtext;
    if w < 260. {
        text::label_role(ui, label, TextRole::Body, false, color);
        return control(ui);
    }
    ui.horizontal(|ui| {
        let label_width = (w * 0.34 - ui.spacing().item_spacing.x).max(1.);
        ui.allocate_ui_with_layout(
            vec2(label_width, tokens::BUTTON),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(label_width);
                text::truncate_label_role(ui, label, TextRole::Body, false, color);
            },
        );
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), tokens::BUTTON),
            egui::Layout::top_down(egui::Align::Min),
            control,
        )
        .inner
    })
    .inner
}
fn banner_controls_width(
    ctx: &egui::Context,
    action: Option<&str>,
    dismissible: bool,
    gap: f32,
) -> f32 {
    let action_w = action.map(|a| {
        text::measure_line(ctx, a, TextRole::Body, false)
            .width_pt
            .ceil()
            + 20.
    });
    match (action_w, dismissible) {
        (Some(aw), true) => aw + gap + tokens::BUTTON,
        (Some(aw), false) => aw,
        (None, true) => tokens::BUTTON,
        (None, false) => 0.,
    }
}

fn paint_banner_message(
    ui: &Ui,
    text_slot: Rect,
    text_w: f32,
    text_h: f32,
    lines: usize,
    message: &str,
    fg: egui::Color32,
) {
    if lines <= 1 {
        text::paint_line(
            &ui.painter_at(text_slot.expand(1.)),
            text_slot,
            Align::Min,
            message,
            TextRole::Body,
            false,
            fg,
        );
    } else {
        let text_rect = Rect::from_center_size(text_slot.center(), vec2(text_w, text_h));
        text::paint_wrapped(
            &ui.painter_at(text_rect.expand(1.)),
            text_rect,
            Align::Min,
            message,
            TextRole::Body,
            false,
            fg,
        );
    }
}

pub fn banner(
    ui: &mut Ui,
    tone: Tone,
    message: &str,
    action: Option<&str>,
    dismissible: bool,
) -> (bool, bool) {
    let t = palette(ui.ctx()).tone(tone);
    let outer_w = ui.available_width().max(60.);
    ui.allocate_ui_with_layout(
        vec2(outer_w, 0.),
        egui::Layout::top_down(Align::Min),
        |ui| {
            surface(ui, SurfaceKind::Tinted(tone), Space::SM, |ui| {
                let gap = ui.spacing().item_spacing.x;
                let inner_w = ui.available_width().max(40.);
                ui.set_width(inner_w);
                ui.set_max_width(inner_w);
                let controls_w = banner_controls_width(ui.ctx(), action, dismissible, gap);
                let has_controls = controls_w > 0.;
                let reserved = if has_controls { controls_w + gap } else { 0. };
                let room = (inner_w - tokens::ICON - gap).max(40.);
                let stacked = has_controls && room - reserved < 100.;
                let controls = |ui: &mut Ui| {
                    let clicked = action.is_some_and(|a| ghost(ui, a).clicked());
                    let dismissed =
                        dismissible && icon_button(ui, Icon::Close, "×", false).clicked();
                    (clicked, dismissed)
                };
                let text_w = if stacked {
                    room
                } else {
                    (room - reserved).max(40.)
                };
                let measured = text::measure_wrap(ui.ctx(), message, TextRole::Body, false, text_w);
                let text_h = measured.height_pt.ceil().max(tokens::ICON);
                let row_h = if stacked {
                    text_h
                } else {
                    text_h.max(tokens::BUTTON)
                };
                let result = ui
                    .horizontal_top(|ui| {
                        let (icon_slot, _) =
                            ui.allocate_exact_size(vec2(tokens::ICON, row_h), Sense::hover());
                        let icon_y = if measured.lines <= 1 {
                            icon_slot.center().y
                        } else {
                            icon_slot.top() + tokens::ICON * 0.65
                        };
                        icon(
                            ui.painter(),
                            Rect::from_center_size(
                                pos2(icon_slot.center().x, icon_y),
                                Vec2::splat(tokens::ICON),
                            ),
                            Icon::Info,
                            t.fg,
                        );
                        let (text_slot, _) =
                            ui.allocate_exact_size(vec2(text_w, row_h), Sense::hover());
                        paint_banner_message(
                            ui,
                            text_slot,
                            text_w,
                            text_h,
                            measured.lines,
                            message,
                            t.fg,
                        );
                        if !has_controls {
                            Some((false, false))
                        } else if stacked {
                            None
                        } else {
                            Some(
                                ui.allocate_ui_with_layout(
                                    vec2(controls_w, row_h),
                                    egui::Layout::right_to_left(Align::Center),
                                    |ui| {
                                        let dismissed = dismissible
                                            && icon_button(ui, Icon::Close, "×", false).clicked();
                                        let clicked =
                                            action.is_some_and(|a| ghost(ui, a).clicked());
                                        (clicked, dismissed)
                                    },
                                )
                                .inner,
                            )
                        }
                    })
                    .inner;
                result.unwrap_or_else(|| ui.horizontal_wrapped(controls).inner)
            })
            .inner
        },
    )
    .inner
}
pub fn empty_state(ui: &mut Ui, g: Icon, title: &str, hint: &str, action: Option<&str>) -> bool {
    let p = palette(ui.ctx());
    let area = ui.available_rect_before_wrap();
    let width = (area.width() - 2. * Space::LG).clamp(40., 340.);
    let title_m = text::measure_wrap(ui.ctx(), title, TextRole::Title, true, width);
    let hint_m = if hint.is_empty() {
        None
    } else {
        Some(text::measure_wrap(
            ui.ctx(),
            hint,
            TextRole::Caption,
            false,
            width,
        ))
    };
    let height = 28.
        + title_m.height_pt
        + Space::SM
        + hint_m.map_or(0., |m| m.height_pt + Space::SM)
        + if action.is_some() {
            Space::MD + 28.
        } else {
            0.
        };
    let mut y = area.center().y - height / 2.;
    let mut row = |h| {
        let r = Rect::from_center_size(pos2(area.center().x, y + h / 2.), vec2(width, h));
        y += h + Space::SM;
        r
    };
    icon(
        ui.painter(),
        Rect::from_center_size(row(28.).center(), Vec2::splat(28.)),
        g,
        p.overlay,
    );
    text::paint_wrapped(
        ui.painter(),
        row(title_m.height_pt),
        Align::Center,
        title,
        TextRole::Title,
        true,
        p.text,
    );
    if let Some(m) = hint_m {
        text::paint_wrapped(
            ui.painter(),
            row(m.height_pt),
            Align::Center,
            hint,
            TextRole::Caption,
            false,
            p.overlay,
        );
    }
    action.is_some_and(|a| {
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(row(28.))
                .layout(egui::Layout::top_down(Align::Center)),
            |ui| secondary(ui, a).clicked(),
        )
        .inner
    })
}
pub fn overlay_header(ui: &mut Ui, glyph_icon: Icon, title: &str, dismiss_tip: &str) -> Response {
    let p = palette(ui.ctx());
    let gap = ui.spacing().item_spacing.x;
    let total_w = ui.available_width().max(1.);
    let title_w = (total_w - tokens::ICON - tokens::BUTTON - gap * 2.).max(40.);
    let m = text::measure_wrap(ui.ctx(), title, TextRole::Title, true, title_w);
    let row_h = m.height_pt.max(tokens::BUTTON);
    let response = ui
        .allocate_ui_with_layout(
            vec2(total_w, row_h),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                glyph(ui, glyph_icon, p.accent[0]);
                let (rect, _) = ui.allocate_exact_size(vec2(title_w, row_h), Sense::hover());
                if m.lines <= 1 {
                    text::paint_line(
                        &ui.painter_at(rect),
                        rect,
                        Align::Min,
                        title,
                        TextRole::Title,
                        true,
                        p.text,
                    );
                } else {
                    text::paint_wrapped(
                        &ui.painter_at(rect.expand(1.)),
                        rect,
                        Align::Min,
                        title,
                        TextRole::Title,
                        true,
                        p.text,
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    icon_button_danger(ui, Icon::Close, dismiss_tip)
                })
                .inner
            },
        )
        .inner;
    let (line, _response) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().rect_filled(line, 0., p.surface0);
    response
}
pub fn navigation_list<T: Copy + PartialEq>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current: &mut T,
    items: &[(T, Icon, &str)],
) -> bool {
    navigation_list_focused(ui, id_salt, current, items, false)
}

pub fn navigation_list_focused<T: Copy + PartialEq>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current: &mut T,
    items: &[(T, Icon, &str)],
    focused: bool,
) -> bool {
    let p = palette(ui.ctx());
    let group_id = ui.make_persistent_id(id_salt);
    let origin = ui.cursor().min;
    let mut changed = false;
    let mut rows = Vec::with_capacity(items.len());
    let mut active_idx = 0usize;
    for (i, &(value, g, label)) in items.iter().enumerate() {
        let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::click());
        if res.clicked() && *current != value {
            *current = value;
            changed = true;
        }
        if *current == value {
            active_idx = i;
        }
        let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
        rows.push((r, value, g, label, hover));
    }
    if rows.is_empty() {
        return false;
    }
    let paint = ui.painter();
    for &(r, value, _, _, hover) in &rows {
        if *current != value && hover > 0.001 {
            paint.rect_filled(r, Radius::CONTROL, p.surface0.gamma_multiply(hover * 0.65));
        }
    }
    let target_local = rows[active_idx].0.translate(-origin.to_vec2());
    let tracked = RectTrack::spring(
        ui.ctx(),
        group_id.with("active"),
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
        tracked.shrink(0.5),
        Radius::CONTROL,
        p.elevated_control,
        (1., if p.dark { p.surface2 } else { p.surface0 }),
        StrokeKind::Inside,
    );
    let accent_bar = Rect::from_center_size(
        pos2(tracked.left() + 4.5, tracked.center().y),
        vec2(3., 16.),
    );
    paint.rect_filled(accent_bar, 1.5, p.accent[0]);
    super::paint_focus_ring_if(ui, tracked.shrink(0.5), Radius::CONTROL, focused);
    for &(r, value, g, label, _) in &rows {
        let selected = *current == value;
        let on = ScalarTrack::hover(ui.ctx(), group_id.with(("nav", label)), selected);
        let fg = mix(p.subtext, p.text, on);
        let icon_fg = mix(p.subtext, p.accent[0], on);
        icon(
            paint,
            Rect::from_center_size(r.left_center() + vec2(20., 0.), Vec2::splat(tokens::ICON)),
            g,
            icon_fg,
        );
        let mut label_r = r;
        label_r.min.x += 34.;
        ink(
            paint,
            label_r,
            Align::Min,
            label,
            TextRole::Body,
            selected,
            fg,
        );
    }
    changed
}
#[derive(Clone, Copy)]
pub enum Unit {
    Points,
    Percent,
    Speed,
}
impl Unit {
    /// Adjust `value` by `steps` discrete slider increments (`i8::MIN` / `i8::MAX` jump to min/max).
    pub fn step_value(self, value: &mut f32, range: std::ops::RangeInclusive<f32>, steps: i8) {
        let min = *range.start();
        let max = *range.end();
        if steps == i8::MIN {
            *value = min;
            return;
        }
        if steps == i8::MAX {
            *value = max;
            return;
        }
        let (scale, step) = match self {
            Self::Points => (1., 0.5_f32),
            Self::Percent => (100., 1.0_f32),
            Self::Speed => (1., 0.05_f32),
        };
        let next = (*value * scale / step).round() * step + f32::from(steps) * step;
        *value = (next / scale).clamp(min, max);
    }
}
pub fn setting_slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    unit: Unit,
) -> Rect {
    let p = palette(ui.ctx());
    let (scale, precision, suffix, step) = match unit {
        Unit::Points => (1., 1, " pt", 0.5_f32),
        Unit::Percent => (100., 0, "%", 1.0_f32),
        Unit::Speed => (1., 2, "×", 0.05_f32),
    };
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);
    let value_w = 60.;
    let gap = Space::SM;
    let total_w = ui.available_width().max(value_w + 64.);
    let track_w = (total_w - value_w - gap).max(48.);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let (r, res) =
            ui.allocate_exact_size(vec2(track_w, tokens::BUTTON), Sense::click_and_drag());
        let pad = 8.;
        let bar_left = r.left() + pad;
        let bar_right = r.right() - pad;
        let bar_w = (bar_right - bar_left).max(1.);
        if (res.dragged() || res.clicked())
            && let Some(pos) = res.interact_pointer_pos()
        {
            let frac = ((pos.x - bar_left) / bar_w).clamp(0., 1.);
            let raw = (min + frac * span) * scale;
            let snapped = (raw / step).round() * step;
            *value = (snapped / scale).clamp(min, max);
        }
        let target_frac = ((*value - min) / span).clamp(0., 1.);
        let shown_frac = if res.dragged() {
            ScalarTrack::snap(ui.ctx(), res.id.with("frac"), target_frac)
        } else {
            ScalarTrack::smooth(ui.ctx(), res.id.with("frac"), target_frac)
        };
        let hot = ScalarTrack::hover(ui.ctx(), res.id.with("hot"), res.hovered() || res.dragged());
        let paint = ui.painter();
        let track_rect = Rect::from_min_max(
            pos2(bar_left, r.center().y - 2.5),
            pos2(bar_right, r.center().y + 2.5),
        );
        paint.rect_filled(track_rect, 2.5, p.surface0);
        let fill_rect = Rect::from_min_max(
            track_rect.min,
            pos2(bar_left + bar_w * shown_frac, track_rect.bottom()),
        );
        if fill_rect.width() > 0.5 {
            tokens::rounded_gradient(paint, fill_rect, 2.5, p.accent);
        }
        let cx = bar_left + bar_w * shown_frac;
        let radius = 6.5 + 1.0 * hot;
        let knob_pos = pos2(cx, r.center().y);
        if !p.dark {
            paint.add(
                egui::epaint::Shadow {
                    offset: [0, 1],
                    blur: 4,
                    spread: 0,
                    color: p.shadow,
                }
                .as_shape(
                    Rect::from_center_size(knob_pos, Vec2::splat(radius * 2.)),
                    radius,
                ),
            );
        }
        paint.circle(
            knob_pos,
            radius,
            p.elevated_control,
            (1.25, mix(p.surface2, p.accent[0], 0.35 + 0.65 * hot)),
        );

        let text_str = format!("{:.precision$}{suffix}", *value * scale);
        let (vr, _) = ui.allocate_exact_size(vec2(value_w, tokens::BUTTON - 2.), Sense::hover());
        let paint = ui.painter();
        paint.rect(
            vr,
            Radius::CONTROL,
            p.base,
            (1., p.surface0),
            StrokeKind::Inside,
        );
        ink(
            paint,
            vr.shrink2(vec2(6., 0.)),
            Align::Max,
            &text_str,
            TextRole::MonoSmall,
            false,
            p.text,
        );
    })
    .response
    .rect
}

pub fn numeric_input_response(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    width: f32,
) -> (Response, bool) {
    let id = ui.make_persistent_id(id_salt);
    let buf_id = id.with("buf");
    let focused = ui.memory(|m| m.has_focus(id));
    let mut text_buf = if focused {
        ui.ctx()
            .data(|d| d.get_temp::<String>(buf_id))
            .unwrap_or_else(|| value.to_string())
    } else {
        value.to_string()
    };
    let res = text_input(
        ui,
        &mut text_buf,
        TextInputSpec {
            id,
            monospace: true,
            width,
            ..TextInputSpec::new(id)
        },
    );
    text_buf.retain(|c| c.is_ascii_digit());
    let mut changed = false;
    if res.changed()
        && let Ok(parsed) = text_buf.parse::<u32>()
    {
        let clamped = parsed.clamp(*range.start(), *range.end());
        if clamped != *value {
            *value = clamped;
            changed = true;
        }
    }
    if res.has_focus() {
        ui.ctx().data_mut(|d| d.insert_temp(buf_id, text_buf));
    } else {
        ui.ctx().data_mut(|d| d.remove::<String>(buf_id));
    }
    (res, changed)
}

pub fn numeric_input(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    width: f32,
) -> bool {
    numeric_input_response(ui, id_salt, value, range, width).1
}

pub fn single_line_value(ui: &mut Ui, full: &str, short: &str) {
    let color = palette(ui.ctx()).subtext;
    let width = ui.available_width().max(1.);
    let base_size = TextRole::MonoSmall.id(ui.ctx()).size;
    let full_m = text::measure_sized(ui.ctx(), full, base_size, true, false);
    let (chosen, size) = if full_m.width_pt <= width {
        (full, base_size)
    } else {
        let short_m = text::measure_sized(ui.ctx(), short, base_size, true, false);
        let scaled = if short_m.width_pt > width && short_m.width_pt > 0. {
            (base_size * width / short_m.width_pt).max(8.)
        } else {
            base_size
        };
        (short, scaled)
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 18.), Sense::hover());
    text::paint_line_sized(
        &ui.painter_at(rect),
        rect,
        Align::Min,
        chosen,
        text::SizedSpec {
            size,
            mono: true,
            strong: false,
            truncate_width: None,
        },
        color,
    );
    super::tooltip(response, full);
}
