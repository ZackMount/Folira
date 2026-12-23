use crate::{
    layers::{BlurSpec, PaintRange},
    motion::{Presence, PresenceFrame, ScalarTrack, Spring},
    tokens::{FOCUS_RING_BLEED, look},
};
use egui::{Id, Rect, Ui, Vec2, pos2, vec2};

/// Smoothly animates vertical height transitions when dynamic content expands or collapses,
/// returning `(body_result, natural_height)` so callers can synchronize outer layouts on frame 0.
pub fn animated_height_measured<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    body: impl FnOnce(&mut Ui) -> R,
) -> (R, f32) {
    measured_flow(ui, ui.make_persistent_id(id_salt), true, body)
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
    measured_flow(ui, id, animate, body).0
}

// A size change clips only the moving edge. Toggling a section uses
// reveal_body for opacity and blur, never a second fade on its parent.
fn measured_flow<R>(
    ui: &mut Ui,
    id: Id,
    animate: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> (R, f32) {
    let ctx = ui.ctx().clone();
    let origin = ui.cursor().min;
    let width = ui.available_width().max(1.);
    let paint = PaintRange::begin(ui);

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
        Spring::Layout,
        animate && l.motion.pages.reveals,
    );

    if !settled || (anim_h - natural_h).abs() > 0.5 {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - FOCUS_RING_BLEED, origin.y - FOCUS_RING_BLEED),
            vec2(
                width + 2. * FOCUS_RING_BLEED,
                (anim_h + FOCUS_RING_BLEED).max(0.),
            ),
        ));
        paint.apply(&ctx, BlurSpec::new(clip_rect, 0., 1.));
    }

    if anim_h > 0.5 || natural_h > 0.5 {
        ui.allocate_space(vec2(width, anim_h.max(0.)));
    }
    (result, natural_h)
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
    // A newly selected page already owns the entrance. Measure expanded
    // settings immediately so the outer window gets its final height once.
    let standalone = !ui
        .stack()
        .iter()
        .any(|s| s.tags().contains(super::ENTERING_PAGE));
    let frame = Presence::section(ui.ctx(), id.with("presence"), visible, standalone);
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
    measured_section(ui, salt, visible, animate, None, body)
}

pub(super) fn measured_section(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    visible: bool,
    animate: bool,
    last_height: Option<f32>,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let id = ui.make_persistent_id(salt);
    let frame = Presence::section(ui.ctx(), id.with("presence"), visible, animate);
    // Waiting for the entire spring tail leaves a fully visible button inert.
    // Accept input once only the trailing bleed remains and the scaled edges
    // are within one point. Keep the interactive clip inside the painted row.
    let exposed = last_height.filter(|h| {
        h * (1. - frame.progress) <= FOCUS_RING_BLEED
            && frame.slide_y.abs() <= 1.
            && (1. - frame.scale).abs() * ui.available_width() <= 2.
    });
    let settled = frame.progress >= 0.999;
    reveal_body(
        ui,
        id,
        frame,
        visible,
        visible && (settled || exposed.is_some()),
        |ui| {
            if !settled && let Some(height) = exposed {
                let mut clip = ui.clip_rect();
                let top = ui.cursor().top() + frame.slide_y;
                clip.min.y = clip.min.y.max(top);
                clip.max.y = clip.max.y.min(top + height * frame.progress);
                ui.set_clip_rect(clip);
            }
            body(ui);
        },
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
    let paint = (!visible || p < 0.999).then(|| PaintRange::begin(ui));
    let child_origin = pos2(origin.x, top_y - frame.slide_y);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("content"))
            .max_rect(Rect::from_min_size(child_origin, vec2(width, 10_000.)))
            .layout(*ui.layout()),
    );
    if !interactive {
        // Keep exiting shapes at full visual fidelity before the reveal fade multiplier below.
        crate::layers::freeze(&mut child);
    }
    body(&mut child);
    let natural_h = (child.min_rect().max.y - child_origin.y).max(0.);
    let shown_h = (natural_h * p).max(0.);

    if let Some(paint) = paint {
        let clip_rect = ui.clip_rect().intersect(Rect::from_min_size(
            pos2(origin.x - FOCUS_RING_BLEED, top_y),
            vec2(width + 2. * FOCUS_RING_BLEED, shown_h),
        ));
        paint.present(
            &ctx,
            clip_rect,
            frame,
            pos2(origin.x + width * 0.5, top_y),
            Vec2::ZERO,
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
