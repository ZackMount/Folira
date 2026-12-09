use super::{Rect, ScalarTrack, Ui, Vec2, pos2, vec2};
use crate::{
    layers::{
        BlurSpec, blur_cached_shapes, blur_layer_range, pin_shape_textures, resolve_captured_shapes,
    },
    motion::{DurationPreset, Presence, Spring, fade_blur_radius},
    tokens::{FOCUS_RING_BLEED, look},
};
use egui::{Id, emath::TSTransform, epaint::ClippedShape, layers::ShapeIdx};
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
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("content"))
            .max_rect(Rect::from_min_size(origin, vec2(width, 10_000.)))
            .layout(*ui.layout()),
    );
    let result = body(&mut child);
    let natural_h = (child.min_rect().max.y - origin.y).max(0.);
    let l = look(&ctx);
    let (anim_h, settled) = ScalarTrack::spring_tracked_if(
        &ctx,
        id,
        natural_h,
        natural_h,
        Spring::Scroll,
        l.motion.pages.reveals,
    );

    if !settled || (anim_h - natural_h).abs() > 0.5 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - FOCUS_RING_BLEED, origin.y - FOCUS_RING_BLEED),
            vec2(
                width + 2. * FOCUS_RING_BLEED,
                (anim_h + FOCUS_RING_BLEED).max(0.),
            ),
        ));
        let fade = if natural_h > 1. {
            (anim_h / natural_h.min(36.)).clamp(0., 1.)
        } else {
            1.
        };
        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        let blur = if natural_h < anim_h {
            fade_blur_radius(l, fade)
        } else {
            0.
        };
        blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            BlurSpec::new(clip_rect, blur, fade),
        );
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
    let (anim_h, settled) = ScalarTrack::spring_tracked_if(
        &ctx,
        id,
        natural_h,
        natural_h,
        Spring::Layout,
        animate && look(&ctx).motion.pages.reveals,
    );

    if !settled || (anim_h - natural_h).abs() > 0.5 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - FOCUS_RING_BLEED, origin.y - FOCUS_RING_BLEED),
            vec2(
                width + 2. * FOCUS_RING_BLEED,
                (anim_h + FOCUS_RING_BLEED).max(0.),
            ),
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
    let frame = Presence::reveal(&ctx, id.with("presence"), visible, Spring::Layout, 6.);
    if !frame.alive {
        return 0.;
    }
    let origin = ui.cursor().min;
    // Containers like `CentralPanel` pre-expand `min_rect` to fill the viewport; clamp to
    // `origin.y` so `top_y` never jumps below the live cursor.
    let prev_min_y = ui.min_rect().max.y.min(origin.y);
    let gap_above = (origin.y - prev_min_y).max(0.);
    let p = frame.progress.clamp(0., 1.);
    let top_y = prev_min_y + gap_above * p;
    let width = ui.available_width().max(1.);
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let child_origin = pos2(origin.x, top_y - frame.slide_y);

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
    let shown_h = (natural_h * p).max(0.);

    if !visible || p < 0.999 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - FOCUS_RING_BLEED, top_y),
            vec2(width + 2. * FOCUS_RING_BLEED, shown_h),
        ));
        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            BlurSpec::new(clip_rect, frame.blur_radius, frame.opacity),
        );
    }

    // Scale `item_spacing` alongside `gap_above` so both `min_rect.max.y` and the next sibling's
    // `cursor.min.y` land continuously at the exact hidden/visible endpoints (zero `item_spacing`
    // snap when `frame.alive` transitions).
    if natural_h > 0. && (shown_h > 0. || gap_above * p > 0.) {
        let alloc = Rect::from_min_size(pos2(origin.x, top_y), vec2(width, shown_h));
        let saved_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = gap_above + (saved_spacing - gap_above) * p;
        ui.advance_cursor_after_rect(alloc);
        ui.spacing_mut().item_spacing.y = saved_spacing;
    }
    shown_h
}

/// Axis along which [`animated_page_switch`] slides departing and arriving pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAxis {
    Horizontal,
    Vertical,
    Fade,
}

#[derive(Clone)]
struct PageGhost {
    shapes: Arc<[ClippedShape]>,
    _textures: Arc<[egui::TextureHandle]>,
    origin_min: egui::Pos2,
    id: Id,
    travel: Vec2,
}

#[derive(Clone, Default)]
struct PageSwitchState {
    last_page: Option<u64>,
    last_origin: egui::Pos2,
    last_shapes: Arc<[ClippedShape]>,
    last_textures: Arc<[egui::TextureHandle]>,
    last_switch_time: f64,
    ghost: Option<PageGhost>,
    arrival: Option<(Id, Vec2)>,
    epoch: u64,
}

fn replay_page_ghost(ui: &Ui, stage_origin: egui::Pos2, clip: Rect, ghost: &PageGhost) -> bool {
    let frame = Presence::crossfade_depart(ui.ctx(), ghost.id, DurationPreset::Normal, 1.0, 1.0);
    if !frame.alive {
        return false;
    }
    // Anchor translation to `stage_origin` (never the bleed-expanded `clip.min`), so cross-axis
    // focus-ring expansion cannot shift the departing page left or upward by `FOCUS_RING_BLEED`.
    let shift = (stage_origin - ghost.origin_min) + ghost.travel * frame.slide_y;
    blur_cached_shapes(
        ui,
        &ghost.shapes,
        BlurSpec::new(clip, frame.blur_radius, frame.opacity)
            .with_transform(TSTransform::from_translation(shift)),
    );
    true
}

fn page_clip_rect(outer: Rect, stage: Rect, axis: PageAxis, settled: bool) -> Rect {
    let expanded = if settled || axis == PageAxis::Fade {
        stage.expand(FOCUS_RING_BLEED)
    } else {
        match axis {
            PageAxis::Horizontal => stage.expand2(vec2(0., FOCUS_RING_BLEED)),
            PageAxis::Vertical => stage.expand2(vec2(FOCUS_RING_BLEED, 0.)),
            PageAxis::Fade => stage.expand(FOCUS_RING_BLEED),
        }
    };
    outer.intersect(expanded)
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
    animated_switch_keyed(ui, id, page_index as u64, axis, stage_rect, body)
}

/// Low-cost state crossfade for empty <-> content, filter switches, and Inspector target changes:
/// the departing content fades out with optical blur (1 cached GPU pass, coalesced during rapid
/// key-repeat switches) while arriving content enters sharply with a subtle vertical lift.
pub fn animated_content_fade<R>(
    ui: &mut Ui,
    id: Id,
    state_key: u64,
    stage_rect: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    animated_switch_keyed(ui, id, state_key, PageAxis::Fade, stage_rect, body)
}

fn animated_switch_keyed<R>(
    ui: &mut Ui,
    id: Id,
    page_index: u64,
    axis: PageAxis,
    stage_rect: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<PageSwitchState>(id)));
    let l = look(&ctx);
    let instant = l.reduce_motion || !l.motion.pages.page_transitions;

    if let Some(prev) = state.last_page
        && prev != page_index
    {
        let rapid_fade = axis == PageAxis::Fade && (now - state.last_switch_time) < 0.085;
        state.last_switch_time = now;
        if instant || rapid_fade {
            state.ghost = None;
            state.arrival = None;
        } else {
            let dir = if page_index > prev { 1.0 } else { -1.0 };
            let scale = l.motion.pages.page_travel;
            let travel = match axis {
                PageAxis::Horizontal => vec2(
                    (stage_rect.width() * 0.14).clamp(28., 76.) * dir * scale,
                    0.,
                ),
                PageAxis::Vertical => vec2(
                    0.,
                    (stage_rect.height() * 0.085).clamp(22., 48.) * dir * scale,
                ),
                PageAxis::Fade => vec2(0., 7. * scale),
            };
            state.epoch += 1;
            if !state.last_shapes.is_empty() {
                state.ghost = Some(PageGhost {
                    shapes: state.last_shapes.clone(),
                    _textures: state.last_textures.clone(),
                    origin_min: state.last_origin,
                    id: id.with(("page-ghost", state.epoch)),
                    travel: -travel,
                });
            }
            state.arrival = Some((id.with(("page-enter", state.epoch)), travel));
        }
    }
    state.last_page = Some(page_index);

    // Clip strictly along the travel axis while sliding so pages vanish cleanly behind dividers,
    // while preserving `FOCUS_RING_BLEED` cross-axis (and on all 4 edges once settled).
    let slide_clip = page_clip_rect(ui.clip_rect(), stage_rect, axis, false);
    if let Some(ghost) = &state.ghost
        && !replay_page_ghost(ui, stage_rect.min, slide_clip, ghost)
    {
        state.ghost = None;
    }

    let (arrive_offset, arrive_opacity, arrive_blur) =
        if let Some((enter_id, travel)) = state.arrival {
            let frame = Presence::crossfade_enter(&ctx, enter_id, DurationPreset::Normal, 1.0);
            if frame.progress >= 1.0 {
                state.arrival = None;
                (Vec2::ZERO, 1.0, 0.0)
            } else {
                (travel * frame.slide_y, frame.opacity, frame.blur_radius)
            }
        } else {
            (Vec2::ZERO, 1.0, 0.0)
        };

    let settled = state.ghost.is_none() && state.arrival.is_none();
    let clip_stage = page_clip_rect(ui.clip_rect(), stage_rect, axis, settled);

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

    let (end, raw_captured): (ShapeIdx, Vec<ClippedShape>) = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        let captured = list.all_entries().skip(start.0).cloned().collect();
        (end, captured)
    });
    let captured = resolve_captured_shapes(&ctx, raw_captured);
    if arrive_offset != Vec2::ZERO || arrive_opacity < 0.999 {
        blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            BlurSpec::new(clip_stage, arrive_blur, arrive_opacity)
                .with_transform(TSTransform::from_translation(arrive_offset)),
        );
    }

    state.last_origin = stage_rect.min;
    state.last_textures = pin_shape_textures(&ctx, &captured);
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

    #[test]
    fn page_switch_preserves_focus_ring_bleed_when_settled() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        crate::components::set_keyboard_focus_visible(&ctx, true);

        let outer = Rect::from_min_size(Pos2::ZERO, vec2(400., 320.));
        let stage = Rect::from_min_size(egui::pos2(20., 20.), vec2(300., 200.));
        let mut btn_rect = Rect::NOTHING;

        let out = ctx.run(
            RawInput {
                time: Some(1.0),
                screen_rect: Some(outer),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    animated_page_switch(
                        ui,
                        egui::Id::new("focus-bleed-test"),
                        0,
                        PageAxis::Horizontal,
                        stage,
                        |ui| {
                            let res = crate::components::secondary(ui, "Export");
                            btn_rect = res.rect;
                            crate::components::paint_focus_ring_if(
                                ui,
                                res.rect,
                                crate::tokens::Radius::CONTROL,
                                true,
                            );
                        },
                    );
                });
            },
        );

        let expected_ring = btn_rect.expand(2.5);
        let mut found = false;
        for clipped in &out.shapes {
            if let egui::Shape::Rect(shape) = &clipped.shape
                && (shape.rect.min - expected_ring.min).length() <= 0.1
                && (shape.rect.max - expected_ring.max).length() <= 0.1
            {
                found = true;
                assert!(
                    clipped.clip_rect.left() <= expected_ring.left() - 1.0
                        && clipped.clip_rect.top() <= expected_ring.top() - 1.0
                        && clipped.clip_rect.right() >= expected_ring.right() + 1.0
                        && clipped.clip_rect.bottom() >= expected_ring.bottom() + 1.0,
                    "focus ring {expected_ring:?} clipped by {:?}",
                    clipped.clip_rect
                );
            }
        }
        assert!(
            found,
            "expected focus ring rect {expected_ring:?} in output"
        );
    }
}
