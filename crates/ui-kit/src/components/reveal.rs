use super::{Rect, ScalarTrack, Ui, Vec2, pos2, vec2};
use crate::{
    motion::{DurationPreset, Presence, Spring},
    tokens::look,
};
use egui::{
    Color32, Id,
    emath::TSTransform,
    epaint::{ClippedShape, shape_transform},
    layers::ShapeIdx,
};
use std::sync::Arc;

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

/// Smoothly animates vertical height transitions when dynamic content changes size (such as
/// wrapped headings or dynamic cards pushing sibling widgets below), with critically-damped,
/// velocity-preserving interruption and zero alpha-dimming of visible content. Pass `animate =
/// false` during live window or split-divider resizes for 1:1 immediate sizing.
pub fn animated_flow_height<R>(
    ui: &mut Ui,
    id: egui::Id,
    animate: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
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
        ScalarTrack::spring_tracked_if(&ctx, id, natural_h, natural_h, Spring::Layout, animate);

    if !settled || (anim_h - natural_h).abs() > 0.5 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - 2., origin.y - 2.),
            vec2(width + 4., (anim_h + 2.).max(0.)),
        ));
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end_idx = list.next_idx().0;
            for i in start_idx..end_idx {
                list.mutate_shape(egui::layers::ShapeIdx(i), |item| {
                    item.clip_rect = item.clip_rect.intersect(clip_rect);
                });
            }
        });
    }

    if anim_h > 0.5 || natural_h > 0.5 {
        ui.allocate_space(vec2(width, anim_h.max(0.)));
    }
    result
}

/// Clear a cached [`animated_flow_height`] spring so the next render snaps cleanly.
pub fn clear_flow_height(ctx: &egui::Context, id: egui::Id) {
    ScalarTrack::clear_spring(ctx, id);
}

/// Smoothly animates vertical height transitions when dynamic content expands or collapses.
pub fn animated_height<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    animated_height_measured(ui, id_salt, body).0
}

/// Smoothly reveals and collapses a dynamic bar with critically-damped height, vertical slide,
/// and opacity transitions — keeping exiting content visible (non-interactive) until fully closed.
/// Returns the allocated animated height (`0.0` when hidden and settled).
pub fn animated_reveal(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    visible: bool,
    body: impl FnOnce(&mut Ui),
) -> f32 {
    let ctx = ui.ctx().clone();
    let id = ui.make_persistent_id(id_salt);
    let frame = Presence::appear(&ctx, id.with("presence"), visible, Spring::Layout, 6.);
    if !frame.alive {
        return 0.;
    }
    let origin = ui.cursor().min;
    let width = ui.available_width().max(1.);
    let layer = ui.layer_id();
    let start_idx = ctx.graphics_mut(|g| g.entry(layer).next_idx().0);
    let child_origin = pos2(origin.x, origin.y - frame.slide_y);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("content"))
            .max_rect(Rect::from_min_size(child_origin, vec2(width, 10_000.)))
            .layout(*ui.layout()),
    );
    if !visible {
        // Keep exiting shapes at full visual fidelity before the reveal fade multiplier below.
        let opacity = child.opacity();
        child.disable();
        child.set_opacity(opacity);
    }
    body(&mut child);
    let natural_h = (child.min_rect().max.y - child_origin.y).max(0.);
    let shown_h = (natural_h * frame.progress).max(0.);

    if !visible || frame.progress < 0.999 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - 4., origin.y),
            vec2(width + 8., shown_h),
        ));
        let alpha = frame.opacity;
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let end_idx = list.next_idx().0;
            for i in start_idx..end_idx {
                list.mutate_shape(egui::layers::ShapeIdx(i), |item| {
                    item.clip_rect = item.clip_rect.intersect(clip_rect);
                    if alpha < 0.999 {
                        egui::epaint::shape_transform::adjust_colors(
                            &mut item.shape,
                            move |color| {
                                if *color != Color32::PLACEHOLDER {
                                    *color = color.gamma_multiply(alpha);
                                }
                            },
                        );
                    }
                });
            }
        });
    }

    if shown_h > 0. {
        ui.allocate_space(vec2(width, shown_h));
    }
    shown_h
}

/// Axis along which [`animated_page_switch`] slides departing and arriving pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone)]
struct PageGhost {
    shapes: Arc<[ClippedShape]>,
    origin_min: egui::Pos2,
    id: Id,
    travel: Vec2,
}

#[derive(Clone, Default)]
struct PageSwitchState {
    last_page: Option<usize>,
    last_origin: egui::Pos2,
    last_shapes: Arc<[ClippedShape]>,
    ghost: Option<PageGhost>,
    arrival: Option<(Id, Vec2)>,
    epoch: u64,
}

fn replay_page_ghost(ui: &Ui, stage: Rect, ghost: &PageGhost) -> bool {
    let frame = Presence::depart(ui.ctx(), ghost.id, DurationPreset::Fast, 1.0, 1.0);
    if !frame.alive {
        return false;
    }
    let shift = (stage.min - ghost.origin_min) + ghost.travel * frame.slide_y;
    let xform = TSTransform::from_translation(shift);
    for original in ghost.shapes.iter() {
        let mut shape = original.clone();
        shape.transform(xform);
        shape_transform::adjust_colors(&mut shape.shape, move |color| {
            if *color != Color32::PLACEHOLDER {
                *color = color.gamma_multiply(frame.opacity);
            }
        });
        let clip = stage.intersect(shape.clip_rect);
        if clip.is_positive() {
            ui.painter().with_clip_rect(clip).add(shape.shape);
        }
    }
    true
}

/// Directional, interruptible page transition matching the main workspace stage:
/// the departing page replays as a clipped non-interactive ghost sliding out along `-axis`,
/// while the arriving page glides in from `+axis` with smooth opacity cross-dissolve.
pub fn animated_page_switch<R>(
    ui: &mut Ui,
    id: Id,
    page_index: usize,
    axis: PageAxis,
    stage_rect: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<PageSwitchState>(id)));
    let reduced = look(&ctx).reduce_motion;

    if let Some(prev) = state.last_page
        && prev != page_index
    {
        if reduced {
            state.ghost = None;
            state.arrival = None;
        } else {
            let dir = if page_index > prev { 1.0 } else { -1.0 };
            let travel = match axis {
                PageAxis::Horizontal => vec2((stage_rect.width() * 0.14).clamp(28., 76.) * dir, 0.),
                PageAxis::Vertical => vec2(0., (stage_rect.height() * 0.085).clamp(22., 48.) * dir),
            };
            state.epoch += 1;
            if !state.last_shapes.is_empty() {
                state.ghost = Some(PageGhost {
                    shapes: state.last_shapes.clone(),
                    origin_min: state.last_origin,
                    id: id.with(("page-ghost", state.epoch)),
                    travel: -travel,
                });
            }
            state.arrival = Some((id.with(("page-enter", state.epoch)), travel));
        }
    }
    state.last_page = Some(page_index);

    let clip_stage = ui.clip_rect().intersect(stage_rect);
    if let Some(ghost) = &state.ghost
        && !replay_page_ghost(ui, clip_stage, ghost)
    {
        state.ghost = None;
    }

    let (arrive_offset, arrive_opacity) = if let Some((enter_id, travel)) = state.arrival {
        let frame = Presence::sample(
            &ctx,
            enter_id,
            true,
            DurationPreset::Normal,
            DurationPreset::Normal,
            1.0,
            1.0,
        );
        if frame.progress >= 1.0 {
            state.arrival = None;
            (Vec2::ZERO, 1.0)
        } else {
            (travel * frame.slide_y, frame.opacity)
        }
    } else {
        (Vec2::ZERO, 1.0)
    };

    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with(("page-body", page_index)))
            .max_rect(stage_rect)
            .layout(*ui.layout()),
    );
    child.set_clip_rect(clip_stage);
    let result = body(&mut child);
    ui.advance_cursor_after_rect(child.min_rect());

    let captured: Arc<[ClippedShape]> = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        if arrive_offset != Vec2::ZERO {
            list.transform_range(start, end, TSTransform::from_translation(arrive_offset));
        }
        if arrive_offset != Vec2::ZERO || arrive_opacity < 0.999 {
            for i in start.0..end.0 {
                list.mutate_shape(ShapeIdx(i), |item| {
                    item.clip_rect = item.clip_rect.intersect(clip_stage);
                    if arrive_opacity < 0.999 {
                        shape_transform::adjust_colors(&mut item.shape, move |color| {
                            if *color != Color32::PLACEHOLDER {
                                *color = color.gamma_multiply(arrive_opacity);
                            }
                        });
                    }
                });
            }
        }
        list.all_entries().skip(start.0).cloned().collect()
    });

    state.last_origin = stage_rect.min;
    state.last_shapes = captured;
    ctx.data_mut(|d| d.insert_temp(id, state));
    result
}

#[cfg(test)]
mod tests {
    use super::{PageAxis, animated_page_switch};
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn page_switch_animates_vertically_and_horizontally_and_handles_interruption() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let stage = Rect::from_min_size(Pos2::ZERO, vec2(400., 320.));

        let run = |t: f64, page: usize, axis: PageAxis, salt: &str| {
            let out = ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(stage),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        animated_page_switch(ui, egui::Id::new(salt), page, axis, stage, |ui| {
                            ui.painter().rect_filled(
                                Rect::from_min_size(egui::pos2(20., 20.), vec2(120., 40.)),
                                4.,
                                egui::Color32::WHITE,
                            );
                        });
                    });
                },
            );
            out.shapes
        };

        // Steady frame on page 0.
        let s0 = run(1.0, 0, PageAxis::Vertical, "v-test");
        // Switch downward to page 1: ghost + arriving shapes both present during transition.
        let s1 = run(1.02, 1, PageAxis::Vertical, "v-test");
        assert!(
            s1.len() > s0.len(),
            "expected departing ghost + arriving page during transition"
        );
        // Interrupt mid-flight to page 2: still transitions cleanly without panicking.
        let s2 = run(1.05, 2, PageAxis::Vertical, "v-test");
        assert!(s2.len() > s0.len());
        // Settled frame drops ghost cleanly.
        let s_done = run(2.0, 2, PageAxis::Vertical, "v-test");
        assert_eq!(s_done.len(), s0.len());

        // Horizontal switch also emits ghost + arriving shapes and settles.
        let h0 = run(3.0, 0, PageAxis::Horizontal, "h-test");
        let h1 = run(3.02, 1, PageAxis::Horizontal, "h-test");
        assert!(h1.len() > h0.len());
        let h_done = run(4.0, 1, PageAxis::Horizontal, "h-test");
        assert_eq!(h_done.len(), h0.len());
    }
}
