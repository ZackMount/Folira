mod captures;
mod diff;
mod text_diff;

use super::{Rect, ScalarTrack, Ui, Vec2, pos2, vec2};
use crate::{
    layers::{
        BlurSpec, blur_cached_shapes, blur_layer_range, blur_shapes, pin_shape_textures,
        resolve_captured_shapes,
    },
    motion::{Crossfade, DurationPreset, Presence, PresenceFrame, Spring, fade_blur_radius},
    text::{TextQuadMeta, begin_text_record},
    tokens::{FOCUS_RING_BLEED, look},
};
use diff::{FadePartition, FadeSnapshot, diff_fade_shapes, partition_frame_shapes};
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
    let id = ui.make_persistent_id(id_salt);
    let frame = Presence::reveal(ui.ctx(), id.with("presence"), visible, Spring::Layout, 6.);
    reveal_body(ui, id, frame, visible, visible, body)
}

/// A keyed section keeps its layout position and contents until its exit finishes.
/// Partially clipped controls must not intercept input intended for adjacent rows.
pub fn animated_section(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    visible: bool,
    animate: bool,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let id = ui.make_persistent_id(salt);
    let frame = Presence::section(ui.ctx(), id.with("presence"), visible, animate);
    reveal_body(
        ui,
        id,
        frame,
        visible,
        visible && frame.progress >= 0.999,
        body,
    );
    frame.alive
}

/// Keep the leading field available to the keyboard as soon as the user opens
/// the form. The callback receives whether the remaining controls are exposed.
pub fn animated_editor(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    visible: bool,
    animate: bool,
    body: impl FnOnce(&mut Ui, bool),
) {
    let id = ui.make_persistent_id(salt);
    let frame = Presence::section(ui.ctx(), id.with("presence"), visible, animate);
    reveal_body(ui, id, frame, visible, visible, |ui| {
        body(ui, visible && frame.progress >= 0.999);
    });
}

fn reveal_body(
    ui: &mut Ui,
    id: Id,
    frame: PresenceFrame,
    visible: bool,
    interactive: bool,
    body: impl FnOnce(&mut Ui),
) -> f32 {
    if !frame.alive {
        return 0.;
    }
    let ctx = ui.ctx().clone();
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
    if !interactive {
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
    clock: Crossfade,
    travel: Vec2,
}

#[derive(Clone, Default)]
struct PageSwitchState {
    last_page: Option<u64>,
    last_origin: egui::Pos2,
    last_shapes: Arc<[ClippedShape]>,
    last_textures: Arc<[egui::TextureHandle]>,
    ghost: Option<PageGhost>,
    arrival: Option<(Crossfade, Vec2)>,
    redirect: bool,
}

#[derive(Clone)]
struct FadeArrival {
    clock: Crossfade,
    travel: Vec2,
    partition: Option<Arc<FadePartition>>,
}

#[derive(Clone, Default)]
struct FadeSwitchState {
    last_page: Option<u64>,
    last_origin: egui::Pos2,
    last_clip: Option<Rect>,
    last_shapes: Arc<[ClippedShape]>,
    last_texts: Arc<[TextQuadMeta]>,
    last_textures: Arc<[egui::TextureHandle]>,
    last_switch_time: f64,
    ghost: Option<PageGhost>,
    arrival: Option<FadeArrival>,
}

fn replay_page_ghost(ui: &Ui, stage_origin: egui::Pos2, clip: Rect, ghost: &PageGhost) -> bool {
    let frame = ghost.clock.depart(ui.ctx(), 1., 1.);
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

/// A reopened native window has no outgoing page or inline content.
pub fn clear_transition(ctx: &egui::Context, id: Id) {
    captures::clear::<PageSwitchState>(ctx, id);
    captures::clear::<FadeSwitchState>(ctx, id);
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
    if axis == PageAxis::Fade {
        return animated_content_fade(ui, id, page_index as u64, stage_rect, body);
    }
    animated_slide_switch(ui, id, page_index as u64, axis, stage_rect, body)
}

/// Diff-aware state crossfade for empty <-> content, filter switches, and Inspector/Detail changes:
/// compares departing and arriving shapes by content and position so unchanged labels, icons,
/// borders, and layout chrome stay razor-sharp while only genuinely changed parts blur-crossfade.
pub fn animated_content_fade<R>(
    ui: &mut Ui,
    id: Id,
    state_key: u64,
    stage_rect: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let clip_stage = page_clip_rect(ui.clip_rect(), stage_rect, PageAxis::Fade, true);
    fade_content(ui, id, state_key, stage_rect.min, clip_stage, |ui| {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(id.with(("page-body", state_key)))
                .max_rect(stage_rect)
                .layout(*ui.layout()),
        );
        child.set_clip_rect(clip_stage);
        let result = body(&mut child);
        ui.advance_cursor_after_rect(child.min_rect());
        result
    })
}

/// Animate only the changed paint in a flow layout. Leave space allocation, widget
/// identities and hit testing with the caller so popup anchors remain stable.
pub fn animated_inline<R>(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    value: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let id = ui.make_persistent_id(salt);
    let key = Id::new(value).value();
    let clip = ui.clip_rect();
    let origin = ui.available_rect_before_wrap().min;
    fade_content(ui, id, key, origin, clip, body)
}

fn fade_content<R>(
    ui: &mut Ui,
    id: Id,
    state_key: u64,
    origin: egui::Pos2,
    clip_stage: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    let l = look(&ctx);
    if l.reduce_motion || !l.motion.pages.page_transitions {
        captures::clear::<FadeSwitchState>(&ctx, id);
        return body(ui);
    }
    let now = ctx.input(|i| i.time);
    let mut state = captures::take::<FadeSwitchState>(&ctx, id);
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let text_guard = begin_text_record();
    let result = body(ui);
    let curr_texts: Arc<[TextQuadMeta]> = text_guard.finish().into();
    let (end, raw_captured): (ShapeIdx, Vec<ClippedShape>) = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        let captured = list.all_entries().skip(start.0).cloned().collect();
        (end, captured)
    });
    let captured = resolve_captured_shapes(&ctx, raw_captured);

    let frame_ctx = FadeFrame {
        layer,
        start,
        end,
        origin,
        clip: clip_stage,
    };
    if let Some(prev) = state.last_page
        && prev != state_key
    {
        begin_diff_fade(&ctx, now, &mut state, &captured, &curr_texts, frame_ctx);
    }
    state.last_page = Some(state_key);

    apply_diffed_fade(ui, frame_ctx, &captured, &mut state);

    state.last_origin = origin;
    state.last_clip = Some(clip_stage);
    state.last_textures = pin_shape_textures(&ctx, &captured);
    state.last_shapes = captured;
    state.last_texts = curr_texts;
    captures::save(&ctx, id, state);
    result
}

#[derive(Clone, Copy)]
struct FadeFrame {
    layer: egui::LayerId,
    start: ShapeIdx,
    end: ShapeIdx,
    origin: egui::Pos2,
    clip: Rect,
}

fn begin_diff_fade(
    ctx: &egui::Context,
    now: f64,
    state: &mut FadeSwitchState,
    captured: &[ClippedShape],
    curr_texts: &[TextQuadMeta],
    frame: FadeFrame,
) {
    let l = look(ctx);
    let instant = l.reduce_motion || !l.motion.pages.page_transitions;
    let rapid_fade = (now - state.last_switch_time) < 0.085;
    state.last_switch_time = now;
    if instant || rapid_fade {
        state.ghost = None;
        state.arrival = None;
        return;
    }
    let prev_clip = state.last_clip.unwrap_or(frame.clip);
    let diff = diff_fade_shapes(
        FadeSnapshot {
            shapes: &state.last_shapes,
            texts: &state.last_texts,
            origin: state.last_origin,
            clip: prev_clip,
        },
        FadeSnapshot {
            shapes: captured,
            texts: curr_texts,
            origin: frame.origin,
            clip: frame.clip,
        },
    );
    if diff.departing.is_empty() && !diff.has_arriving {
        state.ghost = None;
        state.arrival = None;
        return;
    }
    let clock = Crossfade::new(ctx, DurationPreset::Normal);
    let travel = vec2(0., 7. * l.motion.pages.page_travel);
    state.ghost = if diff.departing.is_empty() {
        None
    } else {
        let shapes: Arc<[ClippedShape]> = diff.departing.into();
        let textures = pin_shape_textures(ctx, &shapes);
        Some(PageGhost {
            shapes,
            _textures: textures,
            origin_min: state.last_origin,
            clock,
            travel: -travel,
        })
    };
    state.arrival = if diff.has_arriving {
        let partition = diff
            .partition
            .has_static()
            .then(|| Arc::new(diff.partition));
        Some(FadeArrival {
            clock,
            travel,
            partition,
        })
    } else {
        None
    };
}

fn replay_crisp_shapes(ui: &Ui, shapes: Vec<ClippedShape>, clip_stage: Rect) {
    for item in shapes {
        let clip = item.clip_rect.intersect(clip_stage);
        if clip.is_positive() {
            ui.painter().with_clip_rect(clip).add(item.shape);
        }
    }
}

fn apply_diffed_fade(
    ui: &Ui,
    frame: FadeFrame,
    captured: &[ClippedShape],
    state: &mut FadeSwitchState,
) {
    let ctx = ui.ctx();
    let active_arrival = state.arrival.clone().and_then(|arr| {
        let sample = arr.clock.enter(ctx, 1.);
        if sample.progress >= 1.0 {
            state.arrival = None;
            None
        } else {
            Some((
                arr.travel * sample.slide_y,
                sample.opacity,
                sample.blur_radius,
                arr.partition,
            ))
        }
    });

    if state.ghost.is_none() && active_arrival.is_none() {
        return;
    }

    let Some((arrive_offset, arrive_opacity, arrive_blur, partition)) = active_arrival else {
        // Arrival settled (or only shapes were removed): keep current shapes crisp and replay ghost.
        if let Some(ghost) = &state.ghost
            && !replay_page_ghost(ui, frame.origin, frame.clip, ghost)
        {
            state.ghost = None;
        }
        return;
    };

    let arrive_spec = BlurSpec::new(frame.clip, arrive_blur, arrive_opacity)
        .with_transform(TSTransform::from_translation(arrive_offset));

    // Clear raw `body` slots so we can composite in exact z-order:
    // crisp `static_under` -> departing `ghost` -> fading `arriving` -> crisp `static_over`.
    ctx.graphics_mut(|g| {
        let list = g.entry(frame.layer);
        for i in frame.start.0..frame.end.0 {
            list.reset_shape(ShapeIdx(i));
        }
    });

    if let Some(part_rules) = partition {
        let part = partition_frame_shapes(captured, frame.origin, frame.clip, &part_rules);
        replay_crisp_shapes(ui, part.static_under, frame.clip);
        if let Some(ghost) = &state.ghost
            && !replay_page_ghost(ui, frame.origin, frame.clip, ghost)
        {
            state.ghost = None;
        }
        if !part.arriving.is_empty() {
            blur_shapes(ui, &part.arriving, arrive_spec);
        }
        replay_crisp_shapes(ui, part.static_over, frame.clip);
    } else {
        if let Some(ghost) = &state.ghost
            && !replay_page_ghost(ui, frame.origin, frame.clip, ghost)
        {
            state.ghost = None;
        }
        blur_shapes(ui, captured, arrive_spec);
    }
}

impl PageSwitchState {
    fn arrival_frame(&mut self, ctx: &egui::Context) -> (Vec2, f32, f32) {
        if let Some((clock, travel)) = self.arrival {
            let frame = clock.enter(ctx, 1.);
            if frame.progress < 1. {
                return (travel * frame.slide_y, frame.opacity, frame.blur_radius);
            }
            self.arrival = None;
        }
        (Vec2::ZERO, 1., 0.)
    }
}

fn animated_slide_switch<R>(
    ui: &mut Ui,
    id: Id,
    page_index: u64,
    axis: PageAxis,
    stage_rect: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    let mut state = captures::take::<PageSwitchState>(&ctx, id);
    let l = look(&ctx);
    let instant = l.reduce_motion || !l.motion.pages.page_transitions;

    if let Some(prev) = state.last_page
        && prev != page_index
        && !state.redirect
    {
        if instant {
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
            let clock = Crossfade::new(&ctx, DurationPreset::Normal);
            if !state.last_shapes.is_empty() {
                state.ghost = Some(PageGhost {
                    shapes: state.last_shapes.clone(),
                    _textures: state.last_textures.clone(),
                    origin_min: state.last_origin,
                    clock,
                    travel: -travel,
                });
            }
            state.arrival = Some((clock, travel));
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

    let (arrive_offset, arrive_opacity, arrive_blur) = state.arrival_frame(&ctx);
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

    // A fast second navigation can arrive before the new page is visible.
    // Keep the dominant outgoing image and redirect its existing transition
    // rather than replaying a still-transparent page at full opacity.
    state.redirect = state.ghost.is_some() && arrive_opacity < 0.5;
    let (end, raw_captured) = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        let captured = (!instant && !state.redirect).then(|| {
            list.all_entries()
                .skip(start.0)
                .cloned()
                .collect::<Vec<_>>()
        });
        (end, captured)
    });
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

    if !instant {
        if let Some(shapes) = raw_captured {
            let captured = resolve_captured_shapes(&ctx, shapes);
            state.last_origin = stage_rect.min;
            state.last_textures = pin_shape_textures(&ctx, &captured);
            state.last_shapes = captured;
        }
        captures::save(&ctx, id, state);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{PageAxis, animated_page_switch};
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn interrupted_slide_cannot_flash_a_page_that_never_became_visible() {
        use egui::{Color32, Shape};
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let area = Rect::from_min_size(Pos2::ZERO, vec2(400., 300.));
        let frame = |time, page, color| {
            ctx.run(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(area),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        animated_page_switch(
                            ui,
                            egui::Id::new("rapid"),
                            page,
                            PageAxis::Vertical,
                            area,
                            |ui| {
                                ui.painter().rect_filled(area.shrink(30.), 0., color);
                            },
                        );
                    });
                },
            )
            .shapes
        };
        drop(frame(1., 0, Color32::RED));
        drop(frame(1.3, 1, Color32::GREEN));
        let third = frame(1.308, 2, Color32::BLUE);
        assert!(
            third
                .iter()
                .any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill.r() > 180 && r.fill.g() < 10))
        );
        assert!(
            !third
                .iter()
                .any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill.g() > 180 && r.fill.r() < 10))
        );
    }

    #[test]
    fn interrupted_page_changes_do_not_accumulate_animation_tracks() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let area = Rect::from_min_size(Pos2::ZERO, vec2(320., 240.));
        let draw = |i: usize, time: f64| {
            let output = ctx.run(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(area),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        animated_page_switch(
                            ui,
                            egui::Id::new("repeated"),
                            i % 2,
                            PageAxis::Horizontal,
                            area,
                            |ui| {
                                ui.painter().rect_filled(area, 2., egui::Color32::WHITE);
                            },
                        );
                    });
                },
            );
            assert_ne!(output.shapes.len(), 0);
        };
        draw(0, 1.);
        let before = ctx.data(egui::util::IdTypeMap::count::<super::ScalarTrack>);
        for i in 1..=256 {
            draw(i, 1. + i as f64 / 30.);
        }
        draw(256, 15.);
        let after = ctx.data(egui::util::IdTypeMap::count::<super::ScalarTrack>);
        assert_eq!(after, before);
    }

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

    #[test]
    fn content_fade_blurs_only_changed_shapes_and_keeps_static_shapes_stationary() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let stage = Rect::from_min_size(Pos2::ZERO, vec2(400., 320.));
        let static_rect = Rect::from_min_size(egui::pos2(20., 20.), vec2(140., 24.));
        let dynamic_rect = Rect::from_min_size(egui::pos2(20., 80.), vec2(180., 24.));
        let static_col = egui::Color32::from_rgb(40, 40, 40);
        let col_a = egui::Color32::from_rgb(30, 120, 240);
        let col_b = egui::Color32::from_rgb(230, 80, 60);

        let run = |t: f64, state_key: u64, dyn_col: egui::Color32| {
            ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(stage),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            super::animated_content_fade(
                                ui,
                                egui::Id::new("diff-fade-test"),
                                state_key,
                                stage,
                                |ui| {
                                    ui.painter().rect_filled(static_rect, 2., static_col);
                                    ui.painter().rect_filled(dynamic_rect, 2., dyn_col);
                                },
                            );
                        });
                },
            )
            .shapes
        };

        let _ = run(1.0, 1, col_a);
        // Switch state_key 1 -> 2, sample mid-transition (+60ms).
        let _ = run(1.02, 2, col_b);
        let mid = run(1.08, 2, col_b);

        let static_hits: Vec<&egui::epaint::RectShape> = mid
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Rect(r) if r.rect.width() < 150. && r.rect.height() > 20. => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(
            static_hits.len(),
            1,
            "unchanged static shape must appear exactly once with zero ghost: {static_hits:?}"
        );
        assert!(
            (static_hits[0].rect.min - static_rect.min).length() < 0.01,
            "unchanged static shape must not translate during transition: {:?}",
            static_hits[0].rect
        );
        assert_eq!(
            static_hits[0].fill, static_col,
            "unchanged static shape must keep full opacity"
        );

        let dyn_hits: Vec<&egui::epaint::RectShape> = mid
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Rect(r)
                    if (r.rect.width() - 180.).abs() < 1.0 && r.rect.height() > 20. =>
                {
                    Some(r)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            dyn_hits.len(),
            2,
            "changed shape should emit both departing ghost and arriving shape: {dyn_hits:?}"
        );
        assert!(
            dyn_hits[0].rect.min.y < dynamic_rect.min.y,
            "departing ghost should drift upward: {:?}",
            dyn_hits[0].rect
        );
        assert!(
            dyn_hits[1].rect.min.y > dynamic_rect.min.y,
            "arriving shape should lift from below: {:?}",
            dyn_hits[1].rect
        );
    }

    #[test]
    fn content_fade_skips_animation_entirely_when_visual_output_is_identical() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let stage = Rect::from_min_size(Pos2::ZERO, vec2(400., 320.));
        let box_rect = Rect::from_min_size(egui::pos2(24., 24.), vec2(120., 32.));

        let run = |t: f64, state_key: u64| {
            ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(stage),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            super::animated_content_fade(
                                ui,
                                egui::Id::new("identical-fade-test"),
                                state_key,
                                stage,
                                |ui| {
                                    ui.painter().rect_filled(
                                        box_rect,
                                        4.,
                                        egui::Color32::from_rgb(80, 140, 220),
                                    );
                                },
                            );
                        });
                },
            )
        };

        let s1 = run(1.0, 1);
        let s2 = run(1.2, 2);
        assert_eq!(
            s2.shapes.len(),
            s1.shapes.len(),
            "identical shapes across state keys must not emit ghost copies"
        );
        assert!(
            s2.viewport_output
                .values()
                .all(|v| v.repaint_delay.as_secs_f32() > 0.5),
            "identical shapes must not trigger fade repaint loop"
        );
    }

    #[test]
    fn content_fade_preserves_z_order_for_static_shape_over_changing_background() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let stage = Rect::from_min_size(Pos2::ZERO, vec2(400., 320.));
        let bg_rect = Rect::from_min_size(egui::pos2(20., 20.), vec2(120., 36.));
        let fg_rect = Rect::from_min_size(egui::pos2(36., 28.), vec2(40., 20.));
        let fg_col = egui::Color32::WHITE;

        let run = |t: f64, state_key: u64, bg_col: egui::Color32| {
            ctx.run(
                RawInput {
                    time: Some(t),
                    screen_rect: Some(stage),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            super::animated_content_fade(
                                ui,
                                egui::Id::new("z-order-fade-test"),
                                state_key,
                                stage,
                                |ui| {
                                    ui.painter().rect_filled(bg_rect, 4., bg_col);
                                    ui.painter().rect_filled(fg_rect, 2., fg_col);
                                },
                            );
                        });
                },
            )
            .shapes
        };

        let _ = run(1.0, 1, egui::Color32::from_rgb(200, 60, 60));
        let _ = run(1.02, 2, egui::Color32::from_rgb(60, 180, 90));
        let mid = run(1.08, 2, egui::Color32::from_rgb(60, 180, 90));

        let fg_indices: Vec<usize> = mid
            .iter()
            .enumerate()
            .filter_map(|(i, cs)| match &cs.shape {
                egui::Shape::Rect(r) if r.fill == fg_col && (r.rect.width() - 40.).abs() < 0.5 => {
                    Some(i)
                }
                _ => None,
            })
            .collect();
        let bg_max_idx = mid
            .iter()
            .enumerate()
            .filter_map(|(i, cs)| match &cs.shape {
                egui::Shape::Rect(r) if (r.rect.width() - 120.).abs() < 0.5 => Some(i),
                _ => None,
            })
            .max()
            .expect("changing background rects");
        assert_eq!(fg_indices.len(), 1, "static foreground must stay unblurred");
        assert!(
            fg_indices[0] > bg_max_idx,
            "static foreground ({}) must paint above changing background ({bg_max_idx})",
            fg_indices[0]
        );
    }

    fn mesh_bounds(m: &egui::epaint::Mesh) -> (Rect, u8) {
        let mut r = Rect::NOTHING;
        for v in &m.vertices {
            r.extend_with(v.pos);
        }
        (r, m.vertices[0].color.a())
    }

    fn run_fade_text(
        ctx: &egui::Context,
        salt: &str,
        t: f64,
        state_key: u64,
        wrapped: bool,
        rect: Rect,
        label: &str,
    ) -> Vec<(Rect, u8)> {
        let stage = Rect::from_min_size(Pos2::ZERO, vec2(480., 320.));
        ctx.run(
            RawInput {
                time: Some(t),
                screen_rect: Some(stage),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        super::animated_content_fade(
                            ui,
                            egui::Id::new(salt),
                            state_key,
                            stage,
                            |ui| {
                                if wrapped {
                                    crate::text::paint_wrapped(
                                        ui.painter(),
                                        rect,
                                        egui::Align::Min,
                                        label,
                                        crate::tokens::TextRole::Mono,
                                        false,
                                        egui::Color32::from_rgb(30, 30, 30),
                                    );
                                } else {
                                    crate::text::paint_line(
                                        ui.painter(),
                                        rect,
                                        egui::Align::Min,
                                        label,
                                        crate::tokens::TextRole::Mono,
                                        false,
                                        egui::Color32::from_rgb(30, 30, 30),
                                    );
                                }
                            },
                        );
                    });
            },
        )
        .shapes
        .iter()
        .filter_map(|cs| match &cs.shape {
            egui::Shape::Mesh(m) => Some(mesh_bounds(m)),
            _ => None,
        })
        .collect()
    }

    #[test]
    fn content_fade_diffs_single_line_text_by_character() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let rect = Rect::from_min_size(egui::pos2(20., 24.), vec2(440., 22.));

        // 1. Prefix match: `/System/Library/postfix/trace` -> `/System/Library/postfix/saved`.
        let base = run_fade_text(
            &ctx,
            "char-prefix",
            1.0,
            1,
            false,
            rect,
            "/System/Library/postfix/trace",
        )[0]
        .0;
        let _ = run_fade_text(
            &ctx,
            "char-prefix",
            1.02,
            2,
            false,
            rect,
            "/System/Library/postfix/saved",
        );
        let meshes = run_fade_text(
            &ctx,
            "char-prefix",
            1.08,
            2,
            false,
            rect,
            "/System/Library/postfix/saved",
        );
        assert_eq!(
            meshes.len(),
            3,
            "expected static + departing + arriving slices: {meshes:?}"
        );
        let stat: Vec<_> = meshes
            .iter()
            .filter(|(r, a)| *a == 255 && (r.min.y - base.min.y).abs() < 0.05)
            .collect();
        let dep: Vec<_> = meshes
            .iter()
            .filter(|(r, _)| r.min.y < base.min.y - 0.1)
            .collect();
        let arr: Vec<_> = meshes
            .iter()
            .filter(|(r, _)| r.min.y > base.min.y + 0.1)
            .collect();
        assert_eq!(
            (stat.len(), dep.len(), arr.len()),
            (1, 1, 1),
            "slices={meshes:?}"
        );
        assert!(
            stat[0].0.width() > base.width() * 0.7,
            "prefix={:?} base={base:?}",
            stat[0].0
        );
        assert!(
            dep[0].0.left() >= stat[0].0.right() - 0.5
                && arr[0].0.left() >= stat[0].0.right() - 0.5
        );

        // Unrelated strings sharing only a space must NOT split on whitespace.
        let _ = run_fade_text(&ctx, "char-unrel", 3.0, 1, false, rect, "alpha beta");
        let _ = run_fade_text(&ctx, "char-unrel", 3.02, 2, false, rect, "zzzzz yyyy");
        let unrel = run_fade_text(&ctx, "char-unrel", 3.08, 2, false, rect, "zzzzz yyyy");
        assert_eq!(unrel.len(), 2, "whole-quad crossfade expected: {unrel:?}");
        assert!(
            unrel.iter().all(|(_, a)| *a < 255),
            "no static slice expected: {unrel:?}"
        );
    }

    #[test]
    fn content_fade_diffs_middle_digits_by_character() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let rect = Rect::from_min_size(egui::pos2(20., 24.), vec2(440., 22.));

        let mid_base = run_fade_text(
            &ctx,
            "char-mid",
            2.0,
            1,
            false,
            rect,
            "uid 501 · 0755 · 17:34",
        )[0]
        .0;
        let _ = run_fade_text(
            &ctx,
            "char-mid",
            2.02,
            2,
            false,
            rect,
            "uid 501 · 0700 · 17:34",
        );
        let mid_meshes = run_fade_text(
            &ctx,
            "char-mid",
            2.08,
            2,
            false,
            rect,
            "uid 501 · 0700 · 17:34",
        );
        let mid_stat = mid_meshes
            .iter()
            .filter(|(r, a)| *a == 255 && (r.min.y - mid_base.min.y).abs() < 0.05)
            .count();
        let mid_mov: Vec<_> = mid_meshes
            .iter()
            .filter(|(r, _)| (r.min.y - mid_base.min.y).abs() > 0.1)
            .collect();
        assert_eq!((mid_stat, mid_mov.len()), (2, 2), "mid={mid_meshes:?}");
        assert!(
            mid_mov[0].0.width() < mid_base.width() * 0.25,
            "narrow diff={:?}",
            mid_mov[0].0
        );
    }

    #[test]
    fn content_fade_diffs_wrapped_multiline_text_by_character() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let rect = Rect::from_min_size(egui::pos2(20., 40.), vec2(220., 80.));

        let base = run_fade_text(
            &ctx,
            "char-wrap",
            4.0,
            1,
            true,
            rect,
            "/System/Library/Templates/Data\n/var/spool/postfix/trace",
        )[0]
        .0;
        let _ = run_fade_text(
            &ctx,
            "char-wrap",
            4.02,
            2,
            true,
            rect,
            "/System/Library/Templates/Data\n/var/spool/postfix/saved",
        );
        let meshes = run_fade_text(
            &ctx,
            "char-wrap",
            4.08,
            2,
            true,
            rect,
            "/System/Library/Templates/Data\n/var/spool/postfix/saved",
        );
        let stat: Vec<_> = meshes.iter().filter(|(_, a)| *a == 255).collect();
        let mov: Vec<_> = meshes.iter().filter(|(_, a)| *a < 255).collect();
        // Line 0 soft-wraps onto 2 lines + line 2's static prefix -> 3 static slices;
        // only line 2's changed suffix ("trace" -> "saved") departs and arrives (2 moving slices).
        assert_eq!((stat.len(), mov.len()), (3, 2), "wrap slices={meshes:?}");
        assert!(
            mov.iter()
                .all(|(r, _)| r.min.y > base.top() + 20.0 && r.width() < 55.0),
            "animated slices must cover only the bottom-line suffix: {meshes:?}"
        );
    }
}
