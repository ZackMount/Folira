mod paint;

use super::viewport::{CameraView, MinimapCameraOp, apply_minimap_op};
use crate::i18n::Strings;
use egui::{
    CursorIcon, Event, Id, Mesh, MouseWheelUnit, PointerButton, Pos2, Rect, Ui, Vec2, pos2, vec2,
};
use paint::{PaintCard, paint_minimap_card};
use std::sync::Arc;
use ui_kit::{
    layers::suppress_tooltips,
    motion::{Glide2D, Presence, SoftClock, Spring, clamp_center, request_repaint_if_visible},
    theme,
};

const EDGE_MARGIN: f32 = 12.0;
const EDGE_MAGNET: f32 = 16.0;
const PILL_H: f32 = 16.0;
const COMPACT_MIN_W: f32 = 240.0;
const COMPACT_MIN_H: f32 = 160.0;
const DOUBLE_CLICK_SECS: f64 = 0.32;
const DRAG_EPS: f32 = 3.0;
const WHEEL_LOG_PER_LINE: f32 = 0.24;

#[derive(Clone, Copy)]
enum MinimapDrag {
    ScrubView {
        start_pos: Pos2,
        grab_offset_norm: Vec2,
        moved: bool,
    },
    MoveCard {
        button: PointerButton,
        origin_pos: Pos2,
        grab_offset: Vec2,
        last_pos: Pos2,
        last_time: f64,
        vel: Vec2,
        moved: bool,
        compact_reset_on_click: bool,
    },
}

#[derive(Clone)]
struct MinimapState {
    /// User-chosen resting anchor in `[0..1]^2` across the legal inset frame (default bottom-right).
    anchor_uv: Pos2,
    pos: Glide2D,
    was_alive: bool,
    last_click: Option<(Pos2, f64)>,
    last_card_rect: Option<Rect>,
    drag: Option<MinimapDrag>,
}

impl Default for MinimapState {
    fn default() -> Self {
        Self {
            anchor_uv: pos2(1.0, 1.0),
            pos: Glide2D::default(),
            was_alive: false,
            last_click: None,
            last_card_rect: None,
            drag: None,
        }
    }
}

/// Snapshot read before canvas input runs so minimap clicks, drags, and hover never bleed through.
#[derive(Clone, Copy, Default)]
pub(super) struct MinimapPeek {
    pub pointer_over: bool,
    pub captured: bool,
}

fn state_key(ui: &Ui) -> Id {
    ui.id().with("treemap-minimap-state")
}

/// Inspect live minimap bounds and drag ownership before Treemap canvas input runs.
pub(super) fn peek_state(ui: &Ui, bounds: Rect) -> MinimapPeek {
    let pointer = ui
        .ctx()
        .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()));
    let Some(state) = ui.ctx().data(|d| d.get_temp::<MinimapState>(state_key(ui))) else {
        return MinimapPeek::default();
    };
    let rect = state
        .last_card_rect
        .filter(|r| r.is_positive() && r.intersects(bounds));
    let pointer_over = rect.is_some_and(|r| pointer.is_some_and(|p| r.contains(p)));
    MinimapPeek {
        pointer_over,
        captured: state.drag.is_some(),
    }
}

/// Inputs for rendering and interacting with the Treemap minimap overlay.
pub(super) struct MinimapInput<'a> {
    pub show: bool,
    pub camera: CameraView,
    pub static_mesh: &'a Arc<Mesh>,
    pub animate: bool,
    pub any_popup_open: bool,
    pub strings: &'a Strings,
}

#[derive(Clone, Copy)]
pub(super) struct CardLayout {
    pub compact: bool,
    pub card_size: Vec2,
    pub pill_rel: Rect,
    pub preview_rel: Option<Rect>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct InteractFlags {
    pub pill_hovered: bool,
    pub dragging_card: bool,
}

#[derive(Clone, Copy)]
struct InputEnv {
    layout: CardLayout,
    card_rect: Rect,
    bounds: Rect,
    now: f64,
    animate: bool,
}

#[derive(Clone, Copy)]
struct DragCtx {
    env: InputEnv,
    preview_rect: Option<Rect>,
    primary_down: bool,
    secondary_down: bool,
    middle_down: bool,
    pos: Option<Pos2>,
}

pub(super) fn format_zoom_label(zoom: f64) -> String {
    if zoom >= 999_500.0 {
        format!("{:.1}M×", zoom / 1_000_000.0)
    } else if zoom >= 9_950.0 {
        format!("{:.0}K×", zoom / 1_000.0)
    } else if zoom >= 999.5 {
        format!("{:.1}K×", zoom / 1_000.0)
    } else if zoom >= 9.95 {
        format!("{zoom:.0}×")
    } else {
        format!("{zoom:.1}×")
    }
}

fn zoom_tag_width(zoom: f64) -> f32 {
    let chars = format_zoom_label(zoom).chars().count() as f32;
    (chars * 6.0 + 10.0).clamp(30.0, 58.0)
}

fn compute_layout(bounds: Rect, zoom: f64) -> CardLayout {
    let pill_w = zoom_tag_width(zoom);
    if bounds.width() < COMPACT_MIN_W || bounds.height() < COMPACT_MIN_H {
        let card_size = vec2((pill_w + 6.0).max(40.0), 20.0);
        let full = Rect::from_min_size(Pos2::ZERO, card_size);
        return CardLayout {
            compact: true,
            card_size,
            pill_rel: full,
            preview_rel: None,
        };
    }
    let max_w = (bounds.width() * 0.22).clamp(120.0, 192.0);
    let max_h = (bounds.height() * 0.24).clamp(74.0, 122.0);
    let aspect = (bounds.width() / bounds.height().max(1.0)).clamp(0.45, 3.0);
    let (pw, ph) = if max_w / max_h > aspect {
        (max_h * aspect, max_h)
    } else {
        (max_w, max_w / aspect)
    };
    let preview_size = vec2(pw.round().max(68.0), ph.round().max(48.0));
    let full = Rect::from_min_size(Pos2::ZERO, preview_size);
    let tag_w = pill_w.min(preview_size.x * 0.55);
    let pill_rel = Rect::from_min_size(
        pos2(full.right() - tag_w - 1.0, full.bottom() - PILL_H - 1.0),
        vec2(tag_w, PILL_H),
    );
    CardLayout {
        compact: false,
        card_size: preview_size,
        pill_rel,
        preview_rel: Some(full),
    }
}

fn travel_span(bounds_size: Vec2, card_size: Vec2) -> (Pos2, Pos2) {
    let min_x = EDGE_MARGIN;
    let min_y = EDGE_MARGIN;
    let max_x = (bounds_size.x - card_size.x - EDGE_MARGIN).max(min_x);
    let max_y = (bounds_size.y - card_size.y - EDGE_MARGIN).max(min_y);
    (pos2(min_x, min_y), pos2(max_x, max_y))
}

fn origin_from_anchor(anchor_uv: Pos2, bounds_size: Vec2, card_size: Vec2) -> Pos2 {
    let (min_p, max_p) = travel_span(bounds_size, card_size);
    pos2(
        min_p.x + (max_p.x - min_p.x) * anchor_uv.x.clamp(0.0, 1.0),
        min_p.y + (max_p.y - min_p.y) * anchor_uv.y.clamp(0.0, 1.0),
    )
}

fn anchor_from_origin(origin: Pos2, bounds_size: Vec2, card_size: Vec2) -> Pos2 {
    let (min_p, max_p) = travel_span(bounds_size, card_size);
    let span_x = max_p.x - min_p.x;
    let span_y = max_p.y - min_p.y;
    let u = if span_x > 1.0 {
        ((origin.x - min_p.x) / span_x).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let v = if span_y > 1.0 {
        ((origin.y - min_p.y) / span_y).clamp(0.0, 1.0)
    } else {
        1.0
    };
    pos2(u, v)
}

fn magnetize_origin(raw: Pos2, bounds_size: Vec2, card_size: Vec2) -> Pos2 {
    let (min_p, max_p) = travel_span(bounds_size, card_size);
    let snap = |val: f32, lo: f32, hi: f32| {
        let clamped = val.clamp(lo, hi);
        if clamped - lo <= EDGE_MAGNET {
            lo
        } else if hi - clamped <= EDGE_MAGNET {
            hi
        } else {
            clamped
        }
    };
    pos2(snap(raw.x, min_p.x, max_p.x), snap(raw.y, min_p.y, max_p.y))
}

/// Update and paint the crisp rectangular Treemap minimap: left-click/drag navigates the camera,
/// right-drag (or middle-drag) relocates the minimap anywhere inside the canvas.
pub(super) fn show(ui: &Ui, input: &MinimapInput<'_>) {
    let ctx = ui.ctx();
    let bounds = input.camera.bounds;
    let look = theme::look(ctx);
    let animate = input.animate && look.motion.treemap.enabled && !look.reduce_motion;
    let presence = Presence::overlay(
        ctx,
        ui.id().with("treemap-minimap-presence"),
        input.show,
        Spring::Smooth,
        6.0,
    );
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<MinimapState>(state_key(ui))));
    if !presence.alive {
        state.was_alive = false;
        state.last_card_rect = None;
        state.drag = None;
        ctx.data_mut(|d| d.insert_temp(state_key(ui), state));
        return;
    }

    let layout = compute_layout(bounds, input.camera.zoom_f64());
    let now = ctx.input(|i| i.time);
    let dt = SoftClock::tick(ctx, ui.id().with("treemap-minimap-clock")).unwrap_or(0.0);

    if !state.was_alive || !state.pos.is_initialized() {
        state.pos.snap(origin_from_anchor(
            state.anchor_uv,
            bounds.size(),
            layout.card_size,
        ));
        state.was_alive = true;
    }

    let card_rect = Rect::from_min_size(bounds.min + state.pos.pos().to_vec2(), layout.card_size);
    let mut live_cam = input.camera;

    let interact = if input.show && !input.any_popup_open {
        handle_minimap_input(
            ui,
            &mut state,
            InputEnv {
                layout,
                card_rect,
                bounds,
                now,
                animate,
            },
            &mut live_cam,
        )
    } else {
        state.drag = None;
        InteractFlags::default()
    };

    if state.drag.is_none() {
        let target = origin_from_anchor(state.anchor_uv, bounds.size(), layout.card_size);
        if animate {
            if state.pos.step(target, dt, Spring::Smooth, look) {
                request_repaint_if_visible(ctx);
            }
        } else {
            state.pos.snap(target);
        }
    }

    let final_card = Rect::from_min_size(bounds.min + state.pos.pos().to_vec2(), layout.card_size);
    state.last_card_rect = Some(final_card);
    paint_minimap_card(
        ui,
        PaintCard {
            bounds,
            card_rect: final_card,
            layout,
            cam: live_cam,
            static_mesh: input.static_mesh,
            presence,
            interact,
            strings: input.strings,
        },
    );
    ctx.data_mut(|d| d.insert_temp(state_key(ui), state));
}

fn preview_norm(preview_rect: Rect, pos: Pos2) -> Pos2 {
    pos2(
        ((pos.x - preview_rect.left()) / preview_rect.width().max(1.0)).clamp(0.0, 1.0),
        ((pos.y - preview_rect.top()) / preview_rect.height().max(1.0)).clamp(0.0, 1.0),
    )
}

fn begin_minimap_press(
    ui: &Ui,
    state: &mut MinimapState,
    env: InputEnv,
    p: Pos2,
    button: PointerButton,
    live_cam: CameraView,
) -> bool {
    if !env.card_rect.contains(p) {
        return false;
    }
    // Right-drag or middle-drag anywhere on the minimap relocates it directly.
    if button != PointerButton::Primary {
        state.drag = Some(MinimapDrag::MoveCard {
            button,
            origin_pos: p,
            grab_offset: p - env.card_rect.min,
            last_pos: p,
            last_time: env.now,
            vel: Vec2::ZERO,
            moved: false,
            compact_reset_on_click: false,
        });
        return false;
    }

    if env.layout.compact {
        state.drag = Some(MinimapDrag::MoveCard {
            button: PointerButton::Primary,
            origin_pos: p,
            grab_offset: p - env.card_rect.min,
            last_pos: p,
            last_time: env.now,
            vel: Vec2::ZERO,
            moved: false,
            compact_reset_on_click: true,
        });
        return false;
    }

    let pill_rect = env.layout.pill_rel.translate(env.card_rect.min.to_vec2());
    if pill_rect.contains(p) {
        apply_minimap_op(ui, MinimapCameraOp::Reset, env.animate);
        state.drag = None;
        return true;
    }
    let preview_rect = env
        .layout
        .preview_rel
        .map(|r| r.translate(env.card_rect.min.to_vec2()));
    if let Some(pr) = preview_rect
        && pr.contains(p)
    {
        let norm = preview_norm(pr, p);
        let grab_offset_norm = if live_cam.view_rect_norm().contains(norm) {
            live_cam.center - norm
        } else {
            Vec2::ZERO
        };
        state.drag = Some(MinimapDrag::ScrubView {
            start_pos: p,
            grab_offset_norm,
            moved: false,
        });
    }
    false
}

fn handle_minimap_input(
    ui: &Ui,
    state: &mut MinimapState,
    env: InputEnv,
    live_cam: &mut CameraView,
) -> InteractFlags {
    let ctx = ui.ctx();
    let (pri_pressed, sec_pressed, mid_pressed, pri_down, sec_down, mid_down, pos, wheel_y) = ctx
        .input(|i| {
            let mut wy = 0.0_f32;
            for ev in &i.events {
                if let Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta,
                    ..
                } = *ev
                {
                    wy += delta.y;
                }
            }
            (
                i.pointer.primary_pressed(),
                i.pointer.secondary_pressed(),
                i.pointer.button_pressed(PointerButton::Middle),
                i.pointer.primary_down(),
                i.pointer.secondary_down(),
                i.pointer.button_down(PointerButton::Middle),
                i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()),
                wy,
            )
        });

    let pill_rect = env.layout.pill_rel.translate(env.card_rect.min.to_vec2());
    let preview_rect = env
        .layout
        .preview_rel
        .map(|r| r.translate(env.card_rect.min.to_vec2()));
    let over_card = pos.is_some_and(|p| env.card_rect.contains(p));
    let pill_hovered = pos.is_some_and(|p| pill_rect.contains(p)) && state.drag.is_none();
    let preview_hovered = preview_rect.is_some_and(|r| pos.is_some_and(|p| r.contains(p)))
        && !pill_hovered
        && state.drag.is_none();

    if over_card {
        if !pill_hovered || state.drag.is_some() {
            suppress_tooltips(ctx);
        }
        if wheel_y.abs() > 1e-4 {
            let factor = (wheel_y * WHEEL_LOG_PER_LINE).exp();
            apply_minimap_op(
                ui,
                MinimapCameraOp::ZoomAnchored(factor, pos2(0.5, 0.5)),
                env.animate,
            );
        }
    }

    let pressed_button = if pri_pressed {
        Some(PointerButton::Primary)
    } else if sec_pressed {
        Some(PointerButton::Secondary)
    } else if mid_pressed {
        Some(PointerButton::Middle)
    } else {
        None
    };
    if let Some(button) = pressed_button
        && let Some(p) = pos
        && begin_minimap_press(ui, state, env, p, button, *live_cam)
    {
        return InteractFlags {
            pill_hovered: true,
            dragging_card: false,
        };
    }

    let drag_ctx = DragCtx {
        env,
        preview_rect,
        primary_down: pri_down,
        secondary_down: sec_down,
        middle_down: mid_down,
        pos,
    };
    match state.drag {
        Some(MinimapDrag::ScrubView { .. }) => step_scrub_drag(ui, state, drag_ctx, live_cam),
        Some(MinimapDrag::MoveCard { .. }) => step_move_card_drag(ui, state, drag_ctx),
        None => {}
    }

    let dragging_card = matches!(state.drag, Some(MinimapDrag::MoveCard { moved: true, .. }));
    if dragging_card || matches!(state.drag, Some(MinimapDrag::ScrubView { moved: true, .. })) {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    } else if pill_hovered || preview_hovered {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }

    InteractFlags {
        pill_hovered,
        dragging_card,
    }
}

fn step_scrub_drag(ui: &Ui, state: &mut MinimapState, ctx: DragCtx, live_cam: &mut CameraView) {
    let Some(MinimapDrag::ScrubView {
        start_pos,
        grab_offset_norm,
        mut moved,
    }) = state.drag
    else {
        return;
    };
    let Some(pr) = ctx.preview_rect else {
        state.drag = None;
        return;
    };
    if !ctx.primary_down {
        state.drag = None;
        if !moved && let Some(p) = ctx.pos.or(Some(start_pos)) {
            let is_double = state.last_click.is_some_and(|(lp, lt)| {
                ctx.env.now - lt <= DOUBLE_CLICK_SECS && (p - lp).length() <= 6.0
            });
            if is_double {
                state.last_click = None;
                apply_minimap_op(ui, MinimapCameraOp::Reset, ctx.env.animate);
            } else {
                state.last_click = Some((p, ctx.env.now));
                apply_minimap_op(
                    ui,
                    MinimapCameraOp::FlyCenter(preview_norm(pr, p)),
                    ctx.env.animate,
                );
            }
        }
        return;
    }
    if let Some(p) = ctx.pos {
        if !moved && (p - start_pos).length() >= DRAG_EPS {
            moved = true;
        }
        if moved {
            let clamped = clamp_center(
                preview_norm(pr, p) + grab_offset_norm,
                live_cam.zoom.max(1.0),
            );
            *live_cam = live_cam.with_center(clamped);
            apply_minimap_op(ui, MinimapCameraOp::ScrubCenter(clamped), ctx.env.animate);
        }
    }
    state.drag = Some(MinimapDrag::ScrubView {
        start_pos,
        grab_offset_norm,
        moved,
    });
}

fn step_move_card_drag(ui: &Ui, state: &mut MinimapState, ctx: DragCtx) {
    let Some(MinimapDrag::MoveCard {
        button,
        origin_pos,
        grab_offset,
        last_pos,
        last_time,
        mut vel,
        mut moved,
        compact_reset_on_click,
    }) = state.drag
    else {
        return;
    };
    let still_down = match button {
        PointerButton::Primary => ctx.primary_down,
        PointerButton::Secondary => ctx.secondary_down,
        PointerButton::Middle => ctx.middle_down,
        _ => false,
    };
    let bounds = ctx.env.bounds;
    let card_size = ctx.env.layout.card_size;
    let max_x = (bounds.width() - card_size.x - 4.0).max(4.0);
    let max_y = (bounds.height() - card_size.y - 4.0).max(4.0);
    if !still_down {
        state.drag = None;
        if !moved && compact_reset_on_click {
            apply_minimap_op(ui, MinimapCameraOp::Reset, ctx.env.animate);
            return;
        }
        if !moved {
            return;
        }
        let cur_local = state.pos.pos();
        let projected = pos2(cur_local.x + vel.x * 0.065, cur_local.y + vel.y * 0.065);
        let settled = magnetize_origin(projected, bounds.size(), card_size);
        state.anchor_uv = anchor_from_origin(settled, bounds.size(), card_size);
        state.pos.set_with_velocity(cur_local, vel);
        request_repaint_if_visible(ui.ctx());
        return;
    }
    if let Some(p) = ctx.pos {
        if !moved && (p - origin_pos).length() >= DRAG_EPS {
            moved = true;
        }
        let raw_local = (p - grab_offset) - bounds.min.to_vec2();
        let clamped = pos2(raw_local.x.clamp(4.0, max_x), raw_local.y.clamp(4.0, max_y));
        let dt = (ctx.env.now - last_time) as f32;
        let step_px = p - last_pos;
        if dt > 1e-4 && step_px.length_sq() > 1e-4 {
            let inst = step_px / dt;
            vel = if vel == Vec2::ZERO {
                inst
            } else {
                vel * 0.55 + inst * 0.45
            };
        } else if dt > 0.05 {
            vel = Vec2::ZERO;
        }
        if moved {
            state.pos.snap(clamped);
        }
        state.drag = Some(MinimapDrag::MoveCard {
            button,
            origin_pos,
            grab_offset,
            last_pos: p,
            last_time: ctx.env.now,
            vel,
            moved,
            compact_reset_on_click,
        });
        request_repaint_if_visible(ui.ctx());
    }
}

#[cfg(test)]
pub(super) fn probe_rect(ui: &Ui) -> Option<(Pos2, Rect)> {
    ui.ctx()
        .data(|d| d.get_temp::<MinimapState>(state_key(ui)))
        .and_then(|s| s.last_card_rect.map(|r| (s.anchor_uv, r)))
}
