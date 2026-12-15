use super::ink;
use crate::{
    motion::{RectTrack, ScalarTrack, Spring},
    text,
    tokens::{self, Radius, TextRole, mix, palette},
};
use egui::{Align, Sense, StrokeKind, Ui, vec2};

fn segment_width(ui: &Ui, label: &str) -> f32 {
    text::measure_line(ui.ctx(), label, TextRole::Body, true)
        .width_pt
        .ceil()
        + 22.
}

/// Switch to a menu when the localized segments would overflow the row.
/// # Panics
/// The current value must be one of the options.
pub fn segmented_or_menu<T: Copy + PartialEq>(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    current: &mut T,
    options: &[(T, &str)],
    width: f32,
) -> bool {
    let needed = options
        .iter()
        .map(|(_, label)| segment_width(ui, label) + 2.)
        .sum::<f32>()
        + 2.;
    if needed <= width {
        return segmented(ui, current, options);
    }
    let id = ui.make_persistent_id(salt);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    let label = options
        .iter()
        .find(|(value, _)| value == current)
        .expect("current segment")
        .1;
    let button = ui
        .allocate_ui_with_layout(
            vec2(width, tokens::BUTTON),
            egui::Layout::left_to_right(Align::Center),
            |ui| super::select_button(ui, label, open, width),
        )
        .inner;
    let mut changed = false;
    let shown = egui::Popup::menu(&button).id(id).show(|ui| {
        ui.set_width(204.);
        for &(value, name) in options {
            if super::menu_item(
                ui,
                name,
                super::MenuItemSpec {
                    checked: Some(*current == value),
                    ..Default::default()
                },
            )
            .clicked()
            {
                changed = *current != value;
                *current = value;
                ui.close();
            }
        }
    });
    crate::layers::animate_popup(ui.ctx(), id, shown.as_ref());
    changed
}

pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui.ctx());
    let mut changed = false;
    let group_id = ui.make_persistent_id(options.iter().fold(0x9e37_79b9_u64, |acc, (_, lbl)| {
        acc.wrapping_mul(31).wrapping_add(lbl.len() as u64)
    }));
    let opt_h =
        (tokens::BUTTON - 4.).max(text::line_height(ui.ctx(), TextRole::Body, true).ceil() + 4.);
    let widths: Vec<f32> = options
        .iter()
        .map(|&(_, label)| segment_width(ui, label))
        .collect();
    let inner_w = widths.iter().sum::<f32>() + (options.len().saturating_sub(1) as f32) * 2.;
    let (frame_rect, _) = ui.allocate_exact_size(vec2(inner_w + 4., opt_h + 4.), Sense::hover());
    ui.painter().rect(
        frame_rect,
        10.,
        p.mantle,
        (1., p.surface0),
        StrokeKind::Inside,
    );
    let inner_rect = frame_rect.shrink(2.);
    let origin = inner_rect.min;
    let mut seg_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(group_id.with("items"))
            .max_rect(inner_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    seg_ui.spacing_mut().item_spacing.x = 2.;
    let mut rects = Vec::with_capacity(options.len());
    let mut hovers = Vec::with_capacity(options.len());
    let mut active_idx = 0usize;
    for (i, (&(value, label), &w)) in options.iter().zip(&widths).enumerate() {
        let (r, res) = seg_ui.allocate_exact_size(vec2(w, opt_h), Sense::click());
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
    if rects.is_empty() {
        return changed;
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
    changed
}
