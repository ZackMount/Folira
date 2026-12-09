use super::{
    CameraInput, CameraView, DirectSource, PanDrag, PanPhase, TrackpadMomentum, ViewportState,
};
use egui::{Context, Event, MouseWheelUnit, PointerButton, Pos2, Rect, Vec2, vec2};
use ui_kit::motion::{ScalarTrack, request_repaint_if_visible};

const PAN_DRAG_THRESHOLD: f32 = 3.5;
const VELOCITY_STALE_SECS: f64 = 0.075;
const PEAK_WINDOW_SECS: f64 = 0.045;
const WHEEL_LOG_PER_LINE: f32 = 0.24;

pub(super) fn handle_pinch_and_wheel(
    ctx: &Context,
    state: &mut ViewportState,
    input: &CameraInput<'_>,
    now: f64,
    animate: bool,
) -> bool {
    let pointer = ctx.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()));
    let Some(pos) = pointer.filter(|p| input.bounds.contains(*p)) else {
        return false;
    };
    let screen_u = CameraView::identity(input.bounds).screen_to_norm(pos);
    let (pinch_factor, line_y, point_delta) = ctx.input(|i| {
        let mut pinch = 1.0_f32;
        let mut line_y = 0.0_f32;
        let mut point = Vec2::ZERO;
        for ev in &i.events {
            match *ev {
                Event::Zoom(f) if f.is_finite() && f > 0. => pinch *= f,
                Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta,
                    ..
                } => line_y += delta.y,
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta,
                    ..
                } => point += delta,
                _ => {}
            }
        }
        (pinch, line_y, point)
    });

    let mut acted = false;
    if (pinch_factor - 1.0).abs() > 1e-5 {
        state.pan_drag = None;
        state.trackpad.rebounding = false;
        state.motion.apply_direct_pinch(pinch_factor, screen_u);
        state.direct_source = Some(DirectSource::Pinch);
        state.last_direct_time = now;
        acted = true;
    } else if line_y.abs() > 1e-4 && !input.minimap.pointer_over {
        let factor = (line_y * WHEEL_LOG_PER_LINE).exp();
        state.direct_source = None;
        state.trackpad.rebounding = false;
        state.motion.zoom_by_anchored(factor, screen_u, animate);
        acted = true;
    } else if point_delta.length_sq() > 0.04
        && state.motion.is_zoomed()
        && !input.minimap.pointer_over
    {
        acted = handle_trackpad_pan(state, input.bounds, point_delta, now, animate);
    }
    if acted {
        request_repaint_if_visible(ctx);
    }
    acted
}

/// Apply macOS 2-finger trackpad scroll deltas while handing decaying momentum tails cleanly
/// into `ViewportMotion`'s symmetric boundary spring once the viewport crosses a canvas wall.
fn handle_trackpad_pan(
    state: &mut ViewportState,
    bounds: Rect,
    point_delta: Vec2,
    now: f64,
    animate: bool,
) -> bool {
    let z = state.motion.zoom().max(1.0);
    let canvas_delta = vec2(
        -point_delta.x / (bounds.width().max(1.) * z),
        -point_delta.y / (bounds.height().max(1.) * z),
    );
    let dt = (now - state.trackpad.last_time) as f32;
    let fresh_stream = dt > 0.085 || dt <= 0.0;
    let speed_px = point_delta.length();
    let inst_vel = if !fresh_stream && dt > 1e-4 {
        canvas_delta / dt.clamp(1.0 / 240.0, 0.05)
    } else {
        canvas_delta / (1.0 / 60.0)
    };

    if state.trackpad.rebounding {
        // Ignore decaying macOS momentum tail pushing into the same wall so the symmetric
        // boundary spring can glide out & return smoothly; resume immediately on a fresh touch
        // (sharp speed increase, direction reversal, or pause gap).
        let same_dir = canvas_delta.dot(state.trackpad.rebound_dir) > 0.0;
        let decaying = speed_px <= state.trackpad.last_speed_px * 1.12 + 0.5;
        if !fresh_stream && same_dir && decaying {
            state.trackpad.last_time = now;
            state.trackpad.last_speed_px = speed_px;
            return false;
        }
        state.trackpad.rebounding = false;
    }

    let vel_canvas = if fresh_stream {
        inst_vel
    } else {
        state.trackpad.vel_canvas * 0.45 + inst_vel * 0.55
    };
    let prev_over = state.motion.overscroll();
    let prev_speed = state.trackpad.last_speed_px;
    state.trackpad = TrackpadMomentum {
        last_time: now,
        last_speed_px: speed_px,
        vel_canvas,
        rebounding: false,
        rebound_dir: Vec2::ZERO,
    };

    // Detect when macOS momentum carries the viewport past a canvas boundary: hand off the
    // exact impact velocity into `Spring::Boundary` instead of stalling along the rubber band.
    let pushing_past_x =
        (prev_over.x < -1e-5 && canvas_delta.x < 0.) || (prev_over.x > 1e-5 && canvas_delta.x > 0.);
    let pushing_past_y =
        (prev_over.y < -1e-5 && canvas_delta.y < 0.) || (prev_over.y > 1e-5 && canvas_delta.y > 0.);
    let overscroll_view = prev_over.length() * z;
    let is_momentum_decay = !fresh_stream && speed_px < prev_speed * 0.96;
    if animate
        && (pushing_past_x || pushing_past_y)
        && ((overscroll_view > 0.015 && is_momentum_decay) || overscroll_view > 0.16)
    {
        state.direct_source = None;
        state.trackpad.rebounding = true;
        state.trackpad.rebound_dir = canvas_delta.normalized();
        state.motion.release_with_velocity(vel_canvas, true);
        return true;
    }

    state.motion.apply_direct_pan(canvas_delta, true);
    state.direct_source = Some(DirectSource::TrackpadPan);
    state.last_direct_time = now;
    true
}

pub(super) fn handle_pointer_pan(
    ctx: &Context,
    state: &mut ViewportState,
    input: &CameraInput<'_>,
    now: f64,
    animate: bool,
) -> PanPhase {
    if input.any_popup_open || input.minimap.captured {
        state.pan_drag = None;
        return PanPhase::Idle;
    }
    let (sec_pressed, sec_down, mid_pressed, mid_down, pos) = ctx.input(|i| {
        (
            i.pointer.secondary_pressed(),
            i.pointer.secondary_down(),
            i.pointer.button_pressed(PointerButton::Middle),
            i.pointer.button_down(PointerButton::Middle),
            i.pointer.latest_pos(),
        )
    });

    if state.pan_drag.is_none()
        && state.motion.is_zoomed()
        && !input.minimap.pointer_over
        && let Some(p) = pos.filter(|p| input.bounds.contains(*p))
    {
        let button = if sec_pressed {
            Some(PointerButton::Secondary)
        } else if mid_pressed {
            Some(PointerButton::Middle)
        } else {
            None
        };
        if let Some(button) = button {
            state.pan_drag = Some(PanDrag::Pending {
                button,
                origin: p,
                start_time: now,
            });
        }
    }

    let Some(drag) = state.pan_drag else {
        return PanPhase::Idle;
    };
    let still_down = match drag {
        PanDrag::Pending { button, .. } | PanDrag::Active { button, .. } => match button {
            PointerButton::Secondary => sec_down,
            PointerButton::Middle => mid_down,
            _ => false,
        },
    };
    if !still_down {
        return finish_pointer_pan(ctx, state, drag, now, animate);
    }
    let Some(cur) = pos else {
        return if matches!(drag, PanDrag::Active { .. }) {
            PanPhase::Active
        } else {
            PanPhase::Idle
        };
    };
    advance_pointer_pan(ctx, state, drag, cur, input.bounds, now)
}

fn finish_pointer_pan(
    ctx: &Context,
    state: &mut ViewportState,
    drag: PanDrag,
    now: f64,
    animate: bool,
) -> PanPhase {
    state.pan_drag = None;
    let PanDrag::Active {
        vel,
        peak_vel,
        peak_time,
        last_move_time,
        ..
    } = drag
    else {
        return PanPhase::Idle;
    };
    let release_vel = if now - last_move_time <= VELOCITY_STALE_SECS {
        if now - peak_time <= PEAK_WINDOW_SECS
            && peak_vel.length_sq() > vel.length_sq()
            && peak_vel.dot(vel) > 0.0
        {
            vel * 0.4 + peak_vel * 0.6
        } else {
            vel
        }
    } else {
        Vec2::ZERO
    };
    state.direct_source = None;
    state.trackpad.rebounding = false;
    state.motion.release_with_velocity(release_vel, animate);
    request_repaint_if_visible(ctx);
    PanPhase::JustEnded
}

fn advance_pointer_pan(
    ctx: &Context,
    state: &mut ViewportState,
    drag: PanDrag,
    cur: Pos2,
    bounds: Rect,
    now: f64,
) -> PanPhase {
    match drag {
        PanDrag::Pending {
            button,
            origin,
            start_time,
        } => {
            if (cur - origin).length() < PAN_DRAG_THRESHOLD {
                return PanPhase::Idle;
            }
            let z = state.motion.zoom().max(1.0);
            let delta = vec2(
                -(cur.x - origin.x) / (bounds.width().max(1.) * z),
                -(cur.y - origin.y) / (bounds.height().max(1.) * z),
            );
            let dt = ((now - start_time) as f32).clamp(1.0 / 240.0, 0.05);
            let init_vel = delta / dt;
            state.direct_source = None;
            state.trackpad.rebounding = false;
            state.motion.apply_direct_pan(delta, true);
            state.pan_drag = Some(PanDrag::Active {
                button,
                last_pos: cur,
                last_time: now,
                last_move_time: now,
                vel: init_vel,
                peak_vel: init_vel,
                peak_time: now,
            });
            request_repaint_if_visible(ctx);
            PanPhase::Active
        }
        PanDrag::Active {
            button,
            last_pos,
            last_time,
            mut last_move_time,
            mut vel,
            mut peak_vel,
            mut peak_time,
        } => {
            let move_px = cur - last_pos;
            let dt = (now - last_time) as f32;
            if move_px.length_sq() > 1e-4 {
                let z = state.motion.zoom().max(1.0);
                let delta = vec2(
                    -move_px.x / (bounds.width().max(1.) * z),
                    -move_px.y / (bounds.height().max(1.) * z),
                );
                state.motion.apply_direct_pan(delta, true);
                if dt > 1e-4 {
                    let inst = delta / dt;
                    vel = if vel == Vec2::ZERO {
                        inst
                    } else {
                        vel * 0.42 + inst * 0.58
                    };
                    if now - peak_time > PEAK_WINDOW_SECS
                        || inst.length_sq() >= peak_vel.length_sq()
                        || inst.dot(peak_vel) < 0.0
                    {
                        peak_vel = inst;
                        peak_time = now;
                    }
                }
                last_move_time = now;
                request_repaint_if_visible(ctx);
            } else if now - last_move_time > VELOCITY_STALE_SECS {
                vel = Vec2::ZERO;
                peak_vel = Vec2::ZERO;
            }
            state.pan_drag = Some(PanDrag::Active {
                button,
                last_pos: cur,
                last_time: now,
                last_move_time,
                vel,
                peak_vel,
                peak_time,
            });
            PanPhase::Active
        }
    }
}

pub(super) fn apply_marquee_edge_pan(ctx: &Context, state: &mut ViewportState, bounds: Rect) {
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let dx = ScalarTrack::edge_auto_scroll_delta(ctx, bounds.left(), bounds.right(), pos.x);
    let dy = ScalarTrack::edge_auto_scroll_delta(ctx, bounds.top(), bounds.bottom(), pos.y);
    if dx.abs() <= 1e-4 && dy.abs() <= 1e-4 {
        return;
    }
    let z = state.motion.zoom().max(1.0);
    let canvas_delta = vec2(
        dx / (bounds.width().max(1.) * z),
        dy / (bounds.height().max(1.) * z),
    );
    state.direct_source = None;
    state.trackpad.rebounding = false;
    state.motion.apply_direct_pan(canvas_delta, false);
    request_repaint_if_visible(ctx);
}
