use super::{
    Align, Radius, Rect, Response, ScalarTrack, Sense, Space, TextInputSpec, TextRole, Ui, Vec2,
    ink, mix, palette, text, text_input, tokens, vec2,
};
use egui::{StrokeKind, pos2};

#[derive(Clone, Copy)]
pub enum Unit {
    Points,
    Percent,
    Speed,
    Seconds,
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
            Self::Speed | Self::Seconds => (1., 0.05_f32),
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
        Unit::Seconds => (1., 2, " s", 0.05_f32),
    };
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);
    let text_str = format!("{:.precision$}{suffix}", *value * scale);
    let sample_min = format!("{:.precision$}{suffix}", min * scale);
    let sample_max = format!("{:.precision$}{suffix}", max * scale);
    // Include a uniform 7-glyph reference so sibling sliders (e.g. `18.0 pt`, `2.0 pt`, `0%`)
    // share the exact same aligned badge width across all font sizes without overflowing.
    let max_text_w = ["88.8 pt", &text_str, &sample_min, &sample_max]
        .into_iter()
        .map(|s| {
            text::measure_line(ui.ctx(), s, TextRole::MonoSmall, false)
                .width_pt
                .ceil()
        })
        .fold(0_f32, f32::max);
    let mono_h = text::line_height(ui.ctx(), TextRole::MonoSmall, false).ceil();
    let pill_h = (mono_h + 6.).max(tokens::BUTTON - 2.);
    let row_h = (pill_h + 2.).max(tokens::BUTTON);
    let value_w = (max_text_w + 14.).max(60.);
    let gap = Space::SM;
    let total_w = ui.available_width().max(value_w + 64.);
    let track_w = (total_w - value_w - gap).max(48.);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let (r, res) = ui.allocate_exact_size(vec2(track_w, row_h), Sense::click_and_drag());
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
        paint_slider_value_pill(ui, value_w, pill_h, &text_str, p);
    })
    .response
    .rect
}

fn paint_slider_value_pill(
    ui: &mut Ui,
    value_w: f32,
    pill_h: f32,
    text_str: &str,
    p: tokens::Palette,
) {
    let (vr, _) = ui.allocate_exact_size(vec2(value_w, pill_h), Sense::hover());
    let paint = ui.painter();
    paint.rect(
        vr,
        Radius::CONTROL,
        p.base,
        (1., p.surface0),
        StrokeKind::Inside,
    );
    let value_paint = paint.with_clip_rect(vr.shrink(1.).intersect(paint.clip_rect()));
    ink(
        &value_paint,
        vr.shrink2(vec2(6., 0.)),
        Align::Max,
        text_str,
        TextRole::MonoSmall,
        false,
        p.text,
    );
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
    let h = text::measure_sized(ui.ctx(), chosen, size, true, false)
        .height_pt
        .ceil()
        .max(18.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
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
