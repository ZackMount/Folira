use super::{Rect, ScalarTrack, Ui, pos2, vec2};
use crate::motion::Spring;
use egui::Color32;

/// Smoothly animates vertical height transitions when dynamic content expands or collapses,
/// returning `(body_result, natural_height)` so callers can synchronize outer layouts on frame 0.
pub fn animated_height_measured<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> R,
) -> (R, f32) {
    let ctx = ui.ctx().clone();
    let id = ui.make_persistent_id(id_salt);
    let origin = ui.cursor().min;
    let width = ui.available_width().max(1.);
    let layer = ui.layer_id();
    let start_idx = ctx.graphics_mut(|g| g.entry(layer).next_idx().0);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("content"))
            .max_rect(Rect::from_min_size(origin, vec2(width, 10_000.)))
            .layout(*ui.layout()),
    );
    let result = body(&mut child);
    let natural_h = (child.min_rect().max.y - origin.y).max(0.);
    let (anim_h, settled) =
        ScalarTrack::spring_tracked(&ctx, id, natural_h, natural_h, Spring::Scroll);

    if !settled || (anim_h - natural_h).abs() > 0.5 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - 2., origin.y - 2.),
            vec2(width + 4., (anim_h + 2.).max(0.)),
        ));
        let fade = if natural_h > 1. {
            (anim_h / natural_h.min(36.)).clamp(0., 1.)
        } else {
            1.
        };
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end_idx = list.next_idx().0;
            for i in start_idx..end_idx {
                list.mutate_shape(egui::layers::ShapeIdx(i), |item| {
                    item.clip_rect = item.clip_rect.intersect(clip_rect);
                    if fade < 0.999 {
                        egui::epaint::shape_transform::adjust_colors(
                            &mut item.shape,
                            move |color| {
                                if *color != Color32::PLACEHOLDER {
                                    *color = color.gamma_multiply(fade);
                                }
                            },
                        );
                    }
                });
            }
        });
    }

    if anim_h > 0.5 || natural_h > 0.5 {
        ui.allocate_space(vec2(width, anim_h.max(0.)));
    }
    (result, natural_h)
}

/// Smoothly animates vertical height transitions when dynamic content expands or collapses.
pub fn animated_height<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    animated_height_measured(ui, id_salt, body).0
}
